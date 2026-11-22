//! Production worker teardown against held real SDK refresh responses and disposable profile locks.
use std::sync::atomic::{AtomicUsize, Ordering};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{room_id, user_id};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::*;
use crate::secrets::{SecretContext, SecretError, UnlockInput};
use crate::session_persistence::SessionSupervisor;

const USER: &str = "@teardown:example.org";
const ROOM: &str = "!teardown:example.org";
const PASSPHRASE: &str = "synthetic teardown storage passphrase";

#[derive(Clone, Copy, PartialEq)]
enum HeldRequest {
    Sync,
    Members,
    Send,
    Idle,
    Pagination,
    StalledPagination,
}

fn unlock(context: SecretContext) -> Result<Arc<crate::secrets::UnlockedAccount>, SecretError> {
    crate::secrets::unlock(context, UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())))
}

struct Fixture {
    client: Client,
    settings: ApplicationSettings,
    supervisor: SessionSupervisor,
    context: SecretContext,
    refresh_seen: UnboundedReceiver<()>,
    release_refresh: Arc<Semaphore>,
    send_attempts: Arc<AtomicUsize>,
    logouts: Arc<AtomicUsize>,
    pagination_attempts: Arc<AtomicUsize>,
    _server: TestTask,
    _directory: tempfile::TempDir,
}

impl Fixture {
    async fn new(held: HeldRequest) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (refresh_tx, refresh_seen) = unbounded_channel();
        let release_refresh = Arc::new(Semaphore::new(0));
        let send_attempts = Arc::new(AtomicUsize::new(0));
        let logouts = Arc::new(AtomicUsize::new(0));
        let pagination_attempts = Arc::new(AtomicUsize::new(0));
        let server_pagination = pagination_attempts.clone();
        let server_logouts = logouts.clone();
        let server_release = release_refresh.clone();
        let server_sends = send_attempts.clone();
        let sync_count = Arc::new(AtomicUsize::new(0));
        let initial_events =
            if matches!(held, HeldRequest::Pagination | HeldRequest::StalledPagination) {
                1
            } else {
                MIN_MSG_LOAD
            };
        let events: Vec<_> = (0..initial_events)
            .map(|index| {
                json!({
                    "type":"m.room.message", "event_id":format!("$teardown-{index}"),
                    "sender":USER,"origin_server_ts":index as u64+10,
                    "content":{"msgtype":"m.text","body":"synthetic cached message"}
                })
            })
            .collect();
        let member = json!({"type":"m.room.member","state_key":USER,"event_id":"$member",
            "sender":USER,"origin_server_ts":2,"content":{"membership":"join"}});
        let initial = json!({"next_batch":"initial","rooms":{"join":{ROOM:{
            "state":{"events":[
                {"type":"m.room.create","state_key":"","event_id":"$create","sender":USER,"origin_server_ts":1,"content":{"creator":USER,"room_version":"10"}},
                member,
                {"type":"m.room.name","state_key":"","event_id":"$name","sender":USER,"origin_server_ts":3,"content":{"name":"Teardown fixture"}}
            ]},
            "timeline":{"events":events,"limited":false,"prev_batch":"earlier"}
        }}}});
        let server = TestTask(tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let refresh_tx = refresh_tx.clone();
                        let release = server_release.clone();
                        let send_attempts = server_sends.clone();
                        let logouts = server_logouts.clone();
                        let pagination_attempts = server_pagination.clone();
                        let sync_count = sync_count.clone();
                        let initial = initial.clone();
                        let member = member.clone();
                        requests.spawn(async move {
                            let mut bytes = Vec::new();
                            let mut buffer = [0;4096];
                            while !bytes.windows(4).any(|value| value == b"\r\n\r\n") {
                                let count = stream.read(&mut buffer).await.unwrap_or(0);
                                if count == 0 || bytes.len()+count > 64*1024 { return; }
                                bytes.extend_from_slice(&buffer[..count]);
                            }
                            let header = String::from_utf8_lossy(&bytes);
                            let first = header.lines().next().unwrap_or("");
                            let old = header.to_ascii_lowercase().contains("bearer teardown-before");
                            let sync = first.starts_with("GET /_matrix/client/v3/sync?");
                            let initial_sync = sync && sync_count.fetch_add(1, Ordering::SeqCst) == 0;
                            let sending = first.starts_with("PUT ") && first.contains("/send/");
                            let paginating = first.starts_with("GET ") && first.contains("/messages?");
                            if paginating { pagination_attempts.fetch_add(1,Ordering::SeqCst); }
                            if sending { send_attempts.fetch_add(1, Ordering::SeqCst); }
                            let targeted = match held {
                                HeldRequest::Sync => sync && !initial_sync,
                                HeldRequest::Members => first.starts_with("GET ") && first.contains("/members"),
                                HeldRequest::Send => sending,
                                HeldRequest::Pagination => paginating,
                                HeldRequest::Idle | HeldRequest::StalledPagination => false,
                            };
                            let (status, body) = if first.starts_with("POST /_matrix/client/v3/logout ") {
                                logouts.fetch_add(1, Ordering::SeqCst);
                                ("200 OK",json!({}))
                            } else if first.starts_with("POST /_matrix/client/v3/refresh ") {
                                let _ = refresh_tx.send(());
                                release.acquire().await.unwrap().forget();
                                ("200 OK", json!({"access_token":"teardown-after","refresh_token":"teardown-refresh-after"}))
                            } else if targeted && old {
                                ("401 Unauthorized", json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic expired token"}))
                            } else if initial_sync {
                                ("200 OK", initial)
                            } else if sync {
                                ("200 OK", json!({"next_batch":"later","rooms":{}}))
                            } else if first.contains("/members") {
                                ("200 OK", json!({"chunk":[member]}))
                            } else if sending {
                                ("200 OK", json!({"event_id":"$delivered"}))
                            } else if first.contains("/keys/upload") {
                                ("200 OK",json!({"one_time_key_counts":{}}))
                            } else if first.contains("/keys/query") {
                                ("200 OK",json!({"device_keys":{},"failures":{}}))
                            } else if first.contains("/state/m.room.encryption") {
                                ("404 Not Found",json!({"errcode":"M_NOT_FOUND","error":"unencrypted fixture"}))
                            } else if first.contains("/messages?") {
                                ("200 OK",json!({"chunk":[],"start":"earlier","end":"earlier"}))
                            } else if first.contains("/account/whoami") {
                                ("200 OK",json!({"user_id":USER,"device_id":"TEARDOWN"}))
                            } else {
                                ("200 OK",json!({}))
                            };
                            let body = body.to_string();
                            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            let _ = stream.write_all(reply.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(&url)
            .server_versions([MatrixVersion::V1_11])
            .handle_refresh_tokens()
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(3)))
            .build()
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.user_id = user_id!("@teardown:example.org").to_owned();
        settings.profile.url = Some(url.parse().unwrap());
        settings.session_json = directory.path().join("profile/session.json");
        settings.device_json = directory.path().join("profile/device.json");
        settings.sqlite_dir = directory.path().join("profile/sqlite");
        settings.sqlite_cache_dir = directory.path().join("cache");
        let context = settings.secret_context().unwrap();
        settings.unlocked = Some(unlock(context.clone()).unwrap());
        let supervisor = SessionSupervisor::default();
        supervisor.install(&mut settings, &client).unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: settings.user_id.clone(),
                    device_id: "TEARDOWN".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "teardown-before".into(),
                    refresh_token: Some("teardown-refresh-before".into()),
                },
            })
            .await
            .unwrap();
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            client,
            settings,
            supervisor,
            context,
            refresh_seen,
            release_refresh,
            send_attempts,
            logouts,
            pagination_attempts,
            _server: server,
            _directory: directory,
        }
    }
}

async fn held_refresh_finishes_after_guard_drop(held: HeldRequest) {
    let Fixture {
        client,
        settings,
        supervisor,
        context,
        mut refresh_seen,
        release_refresh,
        send_attempts,
        logouts: _,
        pagination_attempts,
        _server,
        _directory,
    } = Fixture::new(held).await;
    let path = settings.session_json.clone();
    let (store, worker) =
        ClientWorker::spawn_authenticated(client.clone(), settings).await.unwrap();
    {
        let mut locked = store.lock().await;
        locked
            .application
            .select_history_view(room_id!("!teardown:example.org").to_owned(), None);
        if matches!(held, HeldRequest::Pagination | HeldRequest::StalledPagination) {
            locked
                .application
                .need_load
                .need_messages(room_id!("!teardown:example.org").to_owned());
        }
        locked.application.worker.activate().unwrap();
    }
    if held == HeldRequest::Send {
        let queue = client.get_room(room_id!("!teardown:example.org")).unwrap().send_queue();
        queue
            .send(
                matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(
                    "first queued fixture message",
                )
                .into(),
            )
            .await
            .unwrap();
        queue
            .send(
                matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(
                    "second remains queued",
                )
                .into(),
            )
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        if held == HeldRequest::Members {
            // NeedLoad uses notify_waiters. Keep the intent pending until activation's listener
            // observes it; do not depend on a scheduler ordering between activation and this test.
            let mut retry = tokio::time::interval(Duration::from_millis(10));
            loop {
                tokio::select! {
                    seen = refresh_seen.recv() => { seen.unwrap(); break; },
                    _ = retry.tick() => store.lock().await.application.need_load.need_members(room_id!("!teardown:example.org").to_owned()),
                }
            }
        } else if matches!(held, HeldRequest::Pagination | HeldRequest::StalledPagination) {
            let mut retry = tokio::time::interval(Duration::from_millis(10));
            loop {
                tokio::select! {
                    seen = refresh_seen.recv() => { seen.unwrap(); break; },
                    _ = retry.tick() => store.lock().await.application.need_load.need_messages(room_id!("!teardown:example.org").to_owned()),
                }
            }
        } else {
            refresh_seen.recv().await.unwrap();
        }
    }).await.unwrap();
    let started = Instant::now();
    drop(worker);
    drop(store);
    assert!(started.elapsed() < Duration::from_millis(200), "UI guard drop waits for network");
    assert!(
        matches!(unlock(context.clone()), Err(SecretError::AccountBusy)),
        "the worker must own the real profile lock while refresh is held"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), supervisor.drain())
            .await
            .is_err(),
        "app drain completed before issued refresh"
    );
    release_refresh.add_permits(1);
    tokio::time::timeout(Duration::from_secs(10), supervisor.drain())
        .await
        .expect("worker failed to settle after refresh response");
    let reopened = unlock(context)
        .expect("drained worker must release profile even if unused SDK clone exists");
    let saved: MatrixSession =
        match matrix_sdk::AuthSession::from(reopened.read_session(&path).unwrap()) {
            matrix_sdk::AuthSession::Matrix(session) => session,
            _ => panic!("Matrix fixture"),
        };
    assert_eq!(saved.tokens.access_token, "teardown-after");
    assert_eq!(saved.tokens.refresh_token.as_deref(), Some("teardown-refresh-after"));
    let disk = std::fs::read_to_string(&path).unwrap();
    assert!(!disk.contains("teardown-after"));
    assert!(!disk.contains("teardown-refresh-after"));
    if held == HeldRequest::Send {
        assert_eq!(
            send_attempts.load(Ordering::SeqCst),
            2,
            "disabled queue must finish only the admitted event's original request and refresh retry"
        );
        assert!(!client.send_queue().is_enabled());
    }
    if held == HeldRequest::Pagination {
        assert_eq!(
            pagination_attempts.load(Ordering::SeqCst),
            2,
            "stop must prevent a third page after the admitted page refresh/retry"
        );
    }
    // An otherwise retained SDK handle does not retain the profile lease. Its callback is weak.
    assert_eq!(client.whoami().await.unwrap().user_id.as_str(), USER);
    drop(reopened);
    drop(_server);
    drop(_directory);
}

#[tokio::test]
async fn switching_accounts_retains_issued_sync_refresh_and_profile_lease_until_final_drain() {
    held_refresh_finishes_after_guard_drop(HeldRequest::Sync).await;
}

#[tokio::test]
async fn quitting_retains_issued_member_load_refresh_and_profile_lease_until_final_drain() {
    held_refresh_finishes_after_guard_drop(HeldRequest::Members).await;
}

#[tokio::test]
async fn queued_send_refresh_settles_and_next_event_stays_queued_when_worker_is_dropped() {
    held_refresh_finishes_after_guard_drop(HeldRequest::Send).await;
}

#[tokio::test]
async fn dropping_an_unactivated_worker_stops_idle_tasks_without_an_extra_sync() {
    let Fixture {
        client,
        settings,
        supervisor,
        context,
        _server,
        _directory,
        ..
    } = Fixture::new(HeldRequest::Idle).await;
    let (store, worker) =
        ClientWorker::spawn_authenticated(client.clone(), settings).await.unwrap();
    drop(worker);
    drop(store);
    tokio::time::timeout(Duration::from_secs(2), supervisor.drain())
        .await
        .unwrap();
    assert!(unlock(context).is_ok());
    assert!(!client.send_queue().is_enabled());
    drop(_server);
    drop(_directory);
}

#[tokio::test]
async fn cancelling_a_drain_preserves_worker_ownership_for_the_next_drain() {
    let supervisor = SessionSupervisor::default();
    let release = Arc::new(Semaphore::new(0));
    let pending = release.clone();
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completion = finished.clone();
    supervisor.spawn(async move {
        pending.acquire().await.unwrap().forget();
        completion.store(true, Ordering::SeqCst);
    });
    for _ in 0..2 {
        assert!(
            tokio::time::timeout(Duration::from_millis(10), supervisor.drain())
                .await
                .is_err()
        );
        assert!(!finished.load(Ordering::SeqCst));
    }
    release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(1), supervisor.drain())
        .await
        .unwrap();
    assert!(finished.load(Ordering::SeqCst));
}

#[tokio::test]
async fn signed_out_command_worker_can_retry_local_cleanup_without_remote_logout_again() {
    let Fixture {
        client,
        settings,
        supervisor,
        logouts,
        _server,
        _directory,
        ..
    } = Fixture::new(HeldRequest::Idle).await;
    let path = settings.session_json.clone();
    let (store, worker) =
        ClientWorker::spawn_authenticated(client.clone(), settings).await.unwrap();
    let requester = store.lock().await.application.worker.clone();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let first = requester.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || first.logout(USER.into())),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(result.is_err());
    assert_eq!(logouts.load(Ordering::SeqCst), 1);
    assert!(!client.send_queue().is_enabled());
    std::fs::remove_dir(&path).unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || requester.logout(USER.into())),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(result.is_ok(), "signed-out worker must accept a local-cleanup retry");
    assert_eq!(logouts.load(Ordering::SeqCst), 1);
    assert!(!path.exists());
    drop(worker);
    drop(store);
    tokio::time::timeout(Duration::from_secs(5), supervisor.drain())
        .await
        .unwrap();
    drop(_server);
    drop(_directory);
}

#[tokio::test]
async fn quitting_during_pagination_refresh_stops_before_another_nonprogressing_page() {
    held_refresh_finishes_after_guard_drop(HeldRequest::Pagination).await;
}

#[tokio::test]
async fn empty_repeated_pagination_tokens_cannot_make_worker_shutdown_endless() {
    let Fixture {
        client,
        settings,
        supervisor,
        pagination_attempts,
        context,
        _server,
        _directory,
        ..
    } = Fixture::new(HeldRequest::StalledPagination).await;
    let (store, worker) =
        ClientWorker::spawn_authenticated(client.clone(), settings).await.unwrap();
    let room = client.get_room(room_id!("!teardown:example.org")).unwrap();
    let reached_start =
        tokio::time::timeout(Duration::from_secs(3), load_older_one(&room, &WorkerStop::default()))
            .await
            .expect("nonprogressing pagination must have a bounded pass")
            .unwrap();
    assert!(!reached_start, "an empty nonprogressing page is not proof of the start of history");
    let attempts = pagination_attempts.load(Ordering::SeqCst);
    assert!(attempts > 0 && attempts <= 16, "per-pass page budget was not respected");
    drop(worker);
    drop(store);
    tokio::time::timeout(Duration::from_secs(3), supervisor.drain())
        .await
        .expect("nonprogressing pagination must stop at the current page boundary");
    assert_eq!(pagination_attempts.load(Ordering::SeqCst), attempts);
    assert!(unlock(context).is_ok());
    drop(_server);
    drop(_directory);
}
