//! Real SDK cache lifecycle tests with isolated synthetic SQLite state and HTTP gates.
use std::sync::atomic::{AtomicBool, Ordering};

use matrix_sdk::config::RequestConfig;
use matrix_sdk::event_cache::EventFocusThreadMode;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{event_id, room_id, user_id};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use super::*;

struct Gates {
    context: AtomicBool,
    context_failure: AtomicBool,
    page: AtomicBool,
    context_seen: Semaphore,
    context_release: Semaphore,
    page_seen: Semaphore,
    page_release: Semaphore,
    page_requests: std::sync::Mutex<Vec<String>>,
    context_body: std::sync::Mutex<Value>,
    relations_body: std::sync::Mutex<Value>,
}

struct Fixture {
    client: Client,
    sync: tokio::sync::mpsc::Sender<Value>,
    gates: Arc<Gates>,
    server: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn event(id: &str, ts: u64, body: &str) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":"@remote:example.org","origin_server_ts":ts,"content":{"msgtype":"m.text","body":body}})
}

fn joined(events: Vec<Value>, first: bool) -> Value {
    let state = if first {
        json!([
            {"type":"m.room.create","event_id":"$create","state_key":"","sender":"@user:example.org","origin_server_ts":1,"content":{"creator":"@user:example.org","room_version":"10"}},
            {"type":"m.room.member","event_id":"$self","state_key":"@user:example.org","sender":"@user:example.org","origin_server_ts":2,"content":{"membership":"join"}}
        ])
    } else {
        json!([])
    };
    json!({"state":{"events":state},"timeline":{"events":events,"limited":false,"prev_batch":"old"}})
}

impl Fixture {
    async fn new() -> Self {
        Self::with_threading(false).await
    }

    async fn with_threading(threaded: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sync, responses) = tokio::sync::mpsc::channel::<Value>(8);
        let responses = Arc::new(tokio::sync::Mutex::new(responses));
        let gates = Arc::new(Gates {
            context: AtomicBool::new(false),
            context_failure: AtomicBool::new(false),
            page: AtomicBool::new(false),
            context_seen: Semaphore::new(0),
            context_release: Semaphore::new(0),
            page_seen: Semaphore::new(0),
            page_release: Semaphore::new(0),
            page_requests: std::sync::Mutex::new(Vec::new()),
            context_body: std::sync::Mutex::new(
                json!({"event":event("$a",10,"anchor"),"events_before":[],"events_after":[],"start":"back","end":"forward","state":[]}),
            ),
            relations_body: std::sync::Mutex::new(json!({"chunk":[event("$older",5,"older")]})),
        });
        let server = tokio::spawn({
            let gates = gates.clone();
            async move {
                let mut requests = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let Ok((mut socket, _)) = accepted else { return };
                            let responses = responses.clone(); let gates = gates.clone();
                            requests.spawn(async move {
                                let mut header = Vec::new(); let mut bytes = [0; 4096];
                                while !header.windows(4).any(|part| part == b"\r\n\r\n") {
                                    let count = socket.read(&mut bytes).await.unwrap_or(0);
                                    if count == 0 || header.len() + count > 65_536 { return; }
                                    header.extend_from_slice(&bytes[..count]);
                                }
                                let line = String::from_utf8_lossy(&header);
                                let body = if line.starts_with("GET /_matrix/client/v3/sync?") {
                                    let Some(body) = responses.lock().await.recv().await else { return }; body
                                } else if line.contains("/context/") {
                                    if gates.context.load(Ordering::SeqCst) {
                                        gates.context_seen.add_permits(1);
                                        gates.context_release.acquire().await.unwrap().forget();
                                    }
                                    gates.context_body.lock().unwrap().clone()
                                } else if line.contains("/messages?") || line.contains("/relations/") {
                                    {
                                        let mut seen = gates.page_requests.lock().unwrap();
                                        if seen.len() < 32 { seen.push(line.lines().next().unwrap_or("").to_owned()); }
                                    }
                                    if gates.page.load(Ordering::SeqCst) {
                                        gates.page_seen.add_permits(1);
                                        gates.page_release.acquire().await.unwrap().forget();
                                    }
                                    if line.contains("/relations/") { gates.relations_body.lock().unwrap().clone() }
                                    else { json!({"chunk":[event("$older",5,"older")],"start":"back","state":[]}) }
                                } else if line.contains("/send/") { json!({"event_id":"$queued-sent"}) }
                                else if line.contains("/state/m.room.encryption") { json!({"errcode":"M_NOT_FOUND","error":"synthetic unencrypted room"}) }
                                else if line.contains("/keys/upload") { json!({"one_time_key_counts":{}}) }
                                else if line.contains("/keys/query") { json!({"device_keys":{},"failures":{}}) }
                                else { json!({}) }.to_string();
                                let status = if line.contains("/context/") && gates.context_failure.load(Ordering::SeqCst) { "503 Service Unavailable" } else if line.contains("/state/m.room.encryption") { "404 Not Found" } else { "200 OK" };
                                let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                                let _ = socket.write_all(reply.as_bytes()).await;
                            });
                        },
                        _ = requests.join_next(), if !requests.is_empty() => {},
                    }
                }
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let client = Client::builder()
            .homeserver_url(url)
            .with_threading_support(if threaded {
                matrix_sdk::ThreadingSupport::Enabled { with_subscriptions: false }
            } else {
                matrix_sdk::ThreadingSupport::Disabled
            })
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(5)))
            .sqlite_store_with_cache_path(
                directory.path().join("state"),
                directory.path().join("cache"),
                Some("synthetic retention key"),
            )
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: user_id!("@user:example.org").to_owned(),
                    device_id: "RETENTION".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "synthetic-retention-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client.event_cache().subscribe().unwrap();
        Self { client, sync, gates, server, _directory: directory }
    }

    async fn sync(&self, label: &str, a: Vec<Value>, b: Vec<Value>, first: bool) {
        self.sync
            .send(json!({"next_batch":label,"rooms":{"join":{
                "!a:example.org":joined(a, first),"!b:example.org":joined(b, first)
            }}}))
            .await
            .unwrap();
        let settings = if first {
            SyncSettings::default()
        } else {
            SyncSettings::default().token("previous".to_owned())
        };
        self.client.sync_once(settings.timeout(Duration::ZERO)).await.unwrap();
    }

    async fn wait_event(&self, room: &RoomId, event: &EventId) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (cache, _) = self.client.event_cache().room(room).await.unwrap();
                if cache
                    .events()
                    .await
                    .unwrap()
                    .iter()
                    .any(|e| e.event_id().as_deref() == Some(event))
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn compaction_refuses_a_pagination_pin_and_memory_release_keeps_durable_history() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..1_000)
                .map(|i| event(&format!("$m{i}"), i, "durable history"))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$m999")).await;
    let (cache, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    let (_, subscriber) = cache.subscribe().await.unwrap();
    let (_, pin) = cache.subscribe().await.unwrap();
    assert!(!cache.compact_live_cache(256).await.unwrap());
    assert!(
        !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
    );
    drop(pin);
    assert!(cache.compact_live_cache(256).await.unwrap());
    let count = cache.events().await.unwrap().len();
    assert!((256..=383).contains(&count));
    assert!(
        cache.find_event(event_id!("$m0")).await.unwrap().is_some(),
        "disk history was deleted by compaction"
    );
    drop(subscriber);
    drop(cache);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("dropped observers and admitted auto-shrink work must eventually release");
    let (cache, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    assert!(cache.find_event(event_id!("$m0")).await.unwrap().is_some());
    let (_, _pin) = cache.subscribe().await.unwrap();
    assert!(!cache.pagination().run_backwards_once(50).await.unwrap().events.is_empty());
}

#[tokio::test]
async fn held_context_does_not_block_another_rooms_sync_and_cannot_be_evicted() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            vec![event("$cached", 10, "other cached event")],
            vec![event("$b", 10, "other")],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$cached")).await;
    fixture.gates.context.store(true, Ordering::SeqCst);
    let task = tokio::spawn({
        let client = fixture.client.clone();
        async move {
            client
                .event_cache()
                .event_focused(
                    room_id!("!a:example.org"),
                    event_id!("$a"),
                    EventFocusThreadMode::Automatic,
                    256,
                )
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), fixture.gates.context_seen.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_focused(room_id!("!a:example.org"))
            .await
            .unwrap(),
        0
    );
    assert!(
        !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        fixture.sync("second", vec![], vec![event("$new-b", 11, "other still live")], false),
    )
    .await
    .unwrap();
    fixture.wait_event(room_id!("!b:example.org"), event_id!("$new-b")).await;
    fixture.gates.context_release.add_permits(1);
    let (focus, _) = task.await.unwrap().unwrap();
    let (_, receiver) = focus.subscribe().await.unwrap();
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_focused(room_id!("!a:example.org"))
            .await
            .unwrap(),
        0
    );
    drop(focus);
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_focused(room_id!("!a:example.org"))
            .await
            .unwrap(),
        0,
        "receiver still owns observable state"
    );
    drop(receiver);
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_focused(room_id!("!a:example.org"))
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn a_focused_edit_can_advance_while_held_pagination_rejects_its_stale_commit() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$cached", 10, "other cached event")], vec![], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$cached")).await;
    let (focus, _) = fixture
        .client
        .event_cache()
        .event_focused(
            room_id!("!a:example.org"),
            event_id!("$a"),
            EventFocusThreadMode::Automatic,
            256,
        )
        .await
        .unwrap();
    fixture.gates.page.store(true, Ordering::SeqCst);
    let task = tokio::spawn({
        let focus = focus.clone();
        async move { focus.paginate_backwards(50).await }
    });
    tokio::time::timeout(Duration::from_secs(5), fixture.gates.page_seen.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_focused(room_id!("!a:example.org"))
            .await
            .unwrap(),
        0
    );
    let mut edit = event("$edit", 11, "* edited");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"edited"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$a"});
    fixture.sync("second", vec![edit.clone()], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !focus
            .events()
            .await
            .unwrap()
            .iter()
            .any(|e| e.event_id().as_deref() == Some(event_id!("$edit")))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    fixture.gates.page_release.add_permits(1);
    assert!(matches!(
        task.await.unwrap(),
        Err(matrix_sdk::event_cache::EventCacheError::FocusChangedDuringRequest)
    ));
    assert!(
        !focus
            .events()
            .await
            .unwrap()
            .iter()
            .any(|e| e.event_id().as_deref() == Some(event_id!("$older")))
    );
    let redaction = json!({"type":"m.room.redaction","event_id":"$redact","sender":"@remote:example.org","origin_server_ts":12,"redacts":"$edit","content":{}});
    fixture.sync("third", vec![redaction], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if focus
                .events()
                .await
                .unwrap()
                .iter()
                .find(|e| e.event_id().as_deref() == Some(event_id!("$edit")))
                .is_some_and(|e| {
                    e.raw()
                        .get_field::<Value>("unsigned")
                        .ok()
                        .flatten()
                        .is_some_and(|u| u.get("redacted_because").is_some())
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    fixture.sync("stale-duplicate", vec![edit], vec![], false).await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$redact")).await;
    let values = focus.events().await.unwrap();
    let erased = values
        .iter()
        .find(|event| event.event_id().as_deref() == Some(event_id!("$edit")))
        .unwrap();
    assert!(
        erased
            .raw()
            .get_field::<Value>("unsigned")
            .unwrap()
            .unwrap()
            .get("redacted_because")
            .is_some(),
        "stale relation delivery restored erased content"
    );
}

#[tokio::test]
async fn known_thread_root_survives_a_redacted_focus_anchor() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$cached", 10, "other cached event")], vec![], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$cached")).await;
    let mut erased = event("$a", 10, "erased");
    erased["content"] = json!({});
    erased["unsigned"] = json!({"redacted_because":{"type":"m.room.redaction","event_id":"$r","sender":"@remote:example.org","origin_server_ts":11,"content":{}}});
    *fixture.gates.context_body.lock().unwrap() = json!({"event":erased,"events_before":[],"events_after":[],"start":"back","end":"forward","state":[]});
    let (focus, _) = fixture
        .client
        .event_cache()
        .event_focused_in_thread(
            room_id!("!a:example.org"),
            event_id!("$a"),
            event_id!("$known-root"),
            256,
        )
        .await
        .unwrap();
    assert_eq!(focus.thread_root().await.unwrap().as_deref(), Some(event_id!("$known-root")));
    assert!(
        focus
            .events()
            .await
            .unwrap()
            .iter()
            .any(|event| event.event_id().as_deref() == Some(event_id!("$a"))),
        "redacted known reply disappeared from its thread"
    );
}

#[tokio::test]
async fn sync_redaction_during_initial_context_is_applied_before_first_snapshot() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$cached", 10, "other cached event")], vec![], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$cached")).await;
    fixture.gates.context.store(true, Ordering::SeqCst);
    let task = tokio::spawn({
        let client = fixture.client.clone();
        async move {
            client
                .event_cache()
                .event_focused(
                    room_id!("!a:example.org"),
                    event_id!("$a"),
                    EventFocusThreadMode::Automatic,
                    256,
                )
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), fixture.gates.context_seen.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    fixture.sync("redact", vec![json!({"type":"m.room.redaction","event_id":"$erase-anchor","sender":"@remote:example.org","origin_server_ts":12,"redacts":"$a","content":{}})], vec![], false).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$erase-anchor"))
        .await;
    fixture.gates.context_release.add_permits(1);
    let (focus, _) = task.await.unwrap().unwrap();
    let values = focus.events().await.unwrap();
    let anchor = values
        .iter()
        .find(|event| event.event_id().as_deref() == Some(event_id!("$a")))
        .unwrap();
    assert!(
        anchor
            .raw()
            .get_field::<Value>("unsigned")
            .unwrap()
            .unwrap()
            .get("redacted_because")
            .is_some()
    );
}

mod local_tests {
    include!("retention_local_tests.rs");
}

mod controller_tests {
    include!("retention_controller_tests.rs");
}
