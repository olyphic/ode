//! Durable local relation identity and untrusted-network ingress through the real SDK.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use matrix_sdk::event_cache::{EventFocusThreadMode, retained_relation};
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{event_id, room_id, user_id};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

const FIELD: &str = "org.ode.retained_relation";
fn room_id() -> &'static RoomId {
    room_id!("!hints:example.org")
}

fn message(id: &str, content: Value) -> Value {
    json!({"type":"m.room.message","event_id":id,"room_id":room_id(),
        "sender":"@remote:example.org","origin_server_ts":10,"content":content})
}

fn redaction(id: &str, target: &str) -> Value {
    json!({"type":"m.room.redaction","event_id":id,"sender":"@remote:example.org",
        "origin_server_ts":20,"redacts":target,"content":{}})
}

fn canonical(id: &str, kind: &str) -> Value {
    json!({"type":kind,"event_id":id,"room_id":room_id(),"sender":"@remote:example.org",
        "origin_server_ts":10,"content":{},"unsigned":{"redacted_because":redaction(&format!("$redact-{id}"),id)}})
}

fn forged(id: &str, relation: &str) -> Value {
    let mut value = canonical(id, "m.room.message");
    value["unsigned"][FIELD] = json!({"rel_type":relation,"event_id":"$root"});
    value
}

struct Fixture {
    client: Client,
    sync: tokio::sync::mpsc::Sender<Value>,
    context: Arc<std::sync::Mutex<Value>>,
    offline: Arc<AtomicBool>,
    history_requests: Arc<AtomicUsize>,
    server: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sync, receive) = tokio::sync::mpsc::channel::<Value>(8);
        let receive = Arc::new(tokio::sync::Mutex::new(receive));
        let context = Arc::new(std::sync::Mutex::new(json!({"event":null,
            "events_before":[],"events_after":[],"state":[]})));
        let offline = Arc::new(AtomicBool::new(false));
        let history_requests = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn({
            let context = context.clone();
            let offline = offline.clone();
            let history_requests = history_requests.clone();
            async move {
                let mut requests = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let Ok((mut stream, _)) = accepted else { return; };
                            let receive = receive.clone();
                            let context = context.clone();
                            let offline = offline.clone();
                            let history_requests = history_requests.clone();
                            requests.spawn(async move {
                                let mut header = Vec::new();
                                let mut bytes = [0; 4096];
                                while !header.windows(4).any(|part| part == b"\r\n\r\n") {
                                    let count = stream.read(&mut bytes).await.unwrap_or(0);
                                    if count == 0 || header.len() + count > 65_536 { return; }
                                    header.extend_from_slice(&bytes[..count]);
                                }
                                let request = String::from_utf8_lossy(&header);
                                let history = request.contains("/context/") || request.contains("/messages?") || request.contains("/event/") || request.contains("/relations/");
                                if history { history_requests.fetch_add(1, Ordering::SeqCst); }
                                let (status, body) = if offline.load(Ordering::SeqCst) {
                                    ("503 Unavailable", json!({"errcode":"M_UNAVAILABLE","error":"Synthetic offline fixture"}))
                                } else if request.starts_with("GET /_matrix/client/v3/sync?") {
                                    let Some(response) = receive.lock().await.recv().await else { return; };
                                    ("200 OK", response)
                                } else if request.contains("/context/") {
                                    ("200 OK", context.lock().unwrap().clone())
                                } else if request.contains("/keys/upload") {
                                    ("200 OK", json!({"one_time_key_counts":{}}))
                                } else if request.contains("/keys/query") {
                                    ("200 OK", json!({"device_keys":{},"failures":{}}))
                                } else { ("200 OK", json!({})) };
                                let body = body.to_string();
                                let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                                let _ = stream.write_all(reply.as_bytes()).await;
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
            .server_versions([MatrixVersion::V1_11])
            .with_threading_support(matrix_sdk::ThreadingSupport::Enabled {
                with_subscriptions: false,
            })
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(2)))
            .sqlite_store_with_cache_path(
                directory.path().join("state"),
                directory.path().join("cache"),
                Some("synthetic hint storage key"),
            )
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: user_id!("@user:example.org").to_owned(),
                    device_id: "HINTS".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "synthetic-hint-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client.event_cache().subscribe().unwrap();
        Self {
            client,
            sync,
            context,
            offline,
            history_requests,
            server,
            _directory: directory,
        }
    }

    async fn sync(&self, batch: &str, events: Vec<Value>, first: bool) {
        let state = if first {
            json!([
                {"type":"m.room.create","event_id":"$create","state_key":"","sender":"@user:example.org","origin_server_ts":1,"content":{"creator":"@user:example.org","room_version":"10"}},
                {"type":"m.room.member","event_id":"$self","state_key":"@user:example.org","sender":"@user:example.org","origin_server_ts":2,"content":{"membership":"join"}}
            ])
        } else {
            json!([])
        };
        self.sync.send(json!({"next_batch":batch,"rooms":{"join":{room_id().as_str():{
            "state":{"events":state},"timeline":{"events":events,"limited":false,"prev_batch":"old"}
        }}}})).await.unwrap();
        let settings = if first {
            SyncSettings::default()
        } else {
            SyncSettings::default().token("prior".to_owned())
        };
        self.client.sync_once(settings.timeout(Duration::ZERO)).await.unwrap();
    }

    async fn events_when(
        &self,
        condition: impl Fn(&[TimelineEvent]) -> bool,
    ) -> Vec<TimelineEvent> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (cache, _) = self.client.event_cache().room(room_id()).await.unwrap();
                let events = cache.events().await.unwrap();
                if condition(&events) {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("real SDK cache did not reach the expected hint state")
    }

    async fn project(&self, events: Vec<TimelineEvent>) -> AsyncProgramStore {
        let mut program = crate::tests::mock_store().await;
        program.application.rooms.clear();
        program.application.settings.tunables.state_event_display = false;
        let store = Arc::new(crate::store::StateStore::new(program));
        let room = self.client.get_room(room_id()).unwrap();
        project_cached_timeline(&room, &store, events).await;
        store
    }
}

fn assert_identity_only(event: &TimelineEvent, kind: &str) {
    let hint =
        retained_relation(event).expect("known canonical redaction lost local relation identity");
    assert_eq!(hint.relation_type, kind);
    assert_eq!(hint.target, event_id!("$root"));
    let unsigned = event.raw().get_field::<Value>("unsigned").unwrap().unwrap();
    assert_eq!(unsigned[FIELD], json!({"rel_type":kind,"event_id":"$root"}));
    assert_eq!(event.raw().get_field::<Value>("content").unwrap().unwrap(), json!({}));
    assert!(!event.raw().json().get().contains("ERASED_CANARY"));
}

#[tokio::test]
async fn known_redacted_relation_identity_survives_release_and_offline_room_reopen() {
    let fixture = Fixture::new().await;
    let root = message("$root", json!({"msgtype":"m.text","body":"Root retained"}));
    let reply = message(
        "$reply",
        json!({"msgtype":"m.text","body":"ERASED_CANARY_REPLY",
        "m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true,"m.in_reply_to":{"event_id":"$root"}}}),
    );
    let edit = message(
        "$edit",
        json!({"msgtype":"m.text","body":"ERASED_CANARY_EDIT",
        "m.new_content":{"msgtype":"m.text","body":"ERASED_CANARY_REPLACEMENT"},
        "m.relates_to":{"rel_type":"m.replace","event_id":"$root"}}),
    );
    let reaction = json!({"type":"m.reaction","event_id":"$reaction","sender":"@remote:example.org","origin_server_ts":11,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$root","key":"ERASED_CANARY_EMOJI"}}});
    fixture.sync("known", vec![root, reply, edit, reaction], true).await;
    fixture
        .events_when(|events| {
            events
                .iter()
                .any(|event| event.event_id().as_deref() == Some(event_id!("$reaction")))
        })
        .await;
    fixture
        .sync(
            "redacted",
            vec![
                redaction("$redact-reply", "$reply"),
                redaction("$redact-edit", "$edit"),
                redaction("$redact-reaction", "$reaction"),
            ],
            false,
        )
        .await;
    let known = fixture
        .events_when(|events| {
            events.iter().filter(|event| retained_relation(event).is_some()).count() == 3
        })
        .await;
    for (id, kind) in [
        ("$reply", "m.thread"),
        ("$edit", "m.replace"),
        ("$reaction", "m.annotation"),
    ] {
        assert_identity_only(
            known
                .iter()
                .find(|event| event.event_id().as_deref().is_some_and(|event| event.as_str() == id))
                .unwrap(),
            kind,
        );
    }
    // A new server canonical copy carries no trusted field. It must not erase the locally learned identity.
    fixture
        .sync(
            "canonical-again",
            vec![
                canonical("$reply", "m.room.message"),
                canonical("$edit", "m.room.message"),
                canonical("$reaction", "m.reaction"),
                message("$after", json!({"msgtype":"m.text","body":"after canonical copies"})),
            ],
            false,
        )
        .await;
    fixture
        .events_when(|events| {
            events
                .iter()
                .any(|event| event.event_id().as_deref() == Some(event_id!("$after")))
        })
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fixture.client.event_cache().release_room_memory(room_id()).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("known relation test leaked an SDK observer");
    fixture.offline.store(true, Ordering::SeqCst);
    let reads = fixture.history_requests.load(Ordering::SeqCst);
    let (cache, _) = fixture.client.event_cache().room(room_id()).await.unwrap();
    let reopened = cache.events().await.unwrap();
    for (id, kind) in [
        ("$reply", "m.thread"),
        ("$edit", "m.replace"),
        ("$reaction", "m.annotation"),
    ] {
        assert_identity_only(
            reopened
                .iter()
                .find(|event| event.event_id().as_deref().is_some_and(|event| event.as_str() == id))
                .unwrap(),
            kind,
        );
    }
    let store = fixture.project(reopened).await;
    let locked = store.lock().await;
    let info = &locked.application.rooms[room_id()];
    assert_eq!(
        info.timeline_scopes.get(event_id!("$reply")),
        Some(&ReceiptThread::Thread(event_id!("$root").to_owned()))
    );
    assert!(
        info.hidden_relations.contains(event_id!("$edit")) &&
            info.hidden_relations.contains(event_id!("$reaction"))
    );
    assert!(
        info.get_thread(Some(event_id!("$root")))
            .unwrap()
            .values()
            .any(|message| message.event.event_id() == Some(event_id!("$reply")))
    );
    assert!(!info.get_thread(None).unwrap().values().any(|message| {
        matches!(
            message.event.event_id().map(EventId::as_str),
            Some("$reply" | "$edit" | "$reaction")
        )
    }));
    assert_eq!(
        fixture.history_requests.load(Ordering::SeqCst),
        reads,
        "offline rehydration must use encrypted durable cache, not refetch erased content"
    );
}

#[tokio::test]
async fn reserved_relation_hints_are_stripped_from_sync_and_all_context_positions() {
    let fixture = Fixture::new().await;
    let mut bundled = message("$bundled-root", json!({"msgtype":"m.text","body":"Bundled root"}));
    bundled["unsigned"]["m.relations"]["m.thread"] = json!({
        "latest_event":forged("$bundled-forged-reply","m.thread"),
        "count":1,"current_user_participated":false
    });
    fixture
        .sync(
            "forged-sync",
            vec![
                forged("$sync-thread", "m.thread"),
                forged("$sync-edit", "m.replace"),
                bundled,
            ],
            true,
        )
        .await;
    let sync_events = fixture
        .events_when(|events| {
            events
                .iter()
                .any(|event| event.event_id().as_deref() == Some(event_id!("$sync-edit")))
        })
        .await;
    assert!(sync_events.iter().all(|event| retained_relation(event).is_none()));
    let (cache, _) = fixture.client.event_cache().room(room_id()).await.unwrap();
    // SDK post-processing extracts and persists the bundled latest reply separately from its root.
    let bundled = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(event) = cache.find_event(event_id!("$bundled-forged-reply")).await.unwrap()
            {
                break event;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the real SDK must actually persist the bundled latest reply");
    assert!(
        retained_relation(&bundled).is_none(),
        "a nested bundled event bypassed ingress sanitization"
    );
    let unsigned = bundled.raw().get_field::<Value>("unsigned").unwrap().unwrap();
    assert!(unsigned.get(FIELD).is_none());
    *fixture.context.lock().unwrap() = json!({"event":forged("$context-target","m.thread"),
        "events_before":[forged("$context-before","m.replace")],
        "events_after":[forged("$context-after","m.annotation")],"state":[]});
    let room = fixture.client.get_room(room_id()).unwrap();
    let context = room
        .event_with_context(event_id!("$context-target"), false, 16u32.into(), None)
        .await
        .unwrap();
    let direct: Vec<_> = context
        .events_before
        .into_iter()
        .chain(context.event)
        .chain(context.events_after)
        .collect();
    assert_eq!(direct.len(), 3);
    for event in &direct {
        assert!(
            retained_relation(event).is_none(),
            "direct context trusted a server-supplied local hint"
        );
        let unsigned = event.raw().get_field::<Value>("unsigned").unwrap().unwrap();
        assert!(unsigned.get(FIELD).is_none());
    }
    let (focused, _) = fixture
        .client
        .event_cache()
        .event_focused(
            room_id(),
            event_id!("$context-target"),
            EventFocusThreadMode::Automatic,
            256,
        )
        .await
        .unwrap();
    let focused = focused.events().await.unwrap();
    assert_eq!(focused.len(), 3);
    assert!(focused.iter().all(|event| retained_relation(event).is_none()));
    let store = fixture.project(sync_events.into_iter().chain(focused).collect()).await;
    let locked = store.lock().await;
    let info = &locked.application.rooms[room_id()];
    assert!(
        info.timeline_scopes
            .values()
            .all(|scope| !matches!(scope, ReceiptThread::Thread(_))),
        "unknown redacted messages must never acquire an invented thread role"
    );
    assert!(
        info.hidden_relations.is_empty(),
        "unknown redacted messages must never become invented edits or reactions"
    );
}
