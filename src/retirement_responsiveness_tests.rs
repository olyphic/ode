//! Independent retirement timing and lease regressions against held real SDK HTTP requests.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{room_id, user_id};
use matrix_sdk::{Client, SessionMeta, SessionTokens};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use super::{ClientWorker, MIN_MSG_LOAD, TestTask, WorkerGuard};
use crate::config::ApplicationSettings;
use crate::prelude::AsyncProgramStore;
use crate::secrets::{SecretContext, SecretError, UnlockInput};
use crate::session_persistence::SessionSupervisor;

const USER: &str = "@retirement:example.org";
const ROOM: &str = "!retirement:example.org";
const PASSPHRASE: &str = "synthetic retirement timing passphrase";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Sync,
    LateUnauthorized,
    RefreshThenRetry,
    Media,
    MediaRefresh,
    Logout,
}

fn unlock(context: SecretContext) -> Result<Arc<crate::secrets::UnlockedAccount>, SecretError> {
    crate::secrets::unlock(context, UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())))
}

struct Fixture {
    client: Client,
    settings: Option<ApplicationSettings>,
    supervisor: SessionSupervisor,
    context: SecretContext,
    path: std::path::PathBuf,
    request_seen: Arc<Semaphore>,
    release_request: Arc<Semaphore>,
    response_attempted: Arc<Semaphore>,
    refresh_seen: Arc<Semaphore>,
    release_refresh: Arc<Semaphore>,
    retry_seen: Arc<Semaphore>,
    release_retry: Arc<Semaphore>,
    logout_seen: Arc<Semaphore>,
    release_logout: Arc<Semaphore>,
    sync_requests: Arc<AtomicUsize>,
    refresh_requests: Arc<AtomicUsize>,
    _server: TestTask,
    _directory: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_mode(Mode::Sync).await
    }

    async fn with_mode(mode: Mode) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let request_seen = Arc::new(Semaphore::new(0));
        let release_request = Arc::new(Semaphore::new(0));
        let sync_requests = Arc::new(AtomicUsize::new(0));
        let response_attempted = Arc::new(Semaphore::new(0));
        let refresh_seen = Arc::new(Semaphore::new(0));
        let release_refresh = Arc::new(Semaphore::new(0));
        let retry_seen = Arc::new(Semaphore::new(0));
        let release_retry = Arc::new(Semaphore::new(0));
        let logout_seen = Arc::new(Semaphore::new(0));
        let release_logout = Arc::new(Semaphore::new(0));
        let refresh_requests = Arc::new(AtomicUsize::new(0));
        let seen = request_seen.clone();
        let release = release_request.clone();
        let count = sync_requests.clone();
        let responded = response_attempted.clone();
        let refreshed = refresh_seen.clone();
        let refresh_release = release_refresh.clone();
        let retried = retry_seen.clone();
        let retry_release = release_retry.clone();
        let logged_out = logout_seen.clone();
        let logout_release = release_logout.clone();
        let refresh_count = refresh_requests.clone();
        let member = json!({"type":"m.room.member","state_key":USER,"event_id":"$member",
            "sender":USER,"origin_server_ts":2,"content":{"membership":"join"}});
        let events: Vec<_> = (0..MIN_MSG_LOAD)
            .map(|index| {
                json!({"type":"m.room.message","event_id":format!("$retirement-{index}"),
                "sender":USER,"origin_server_ts":index as u64+10,
                "content":{"msgtype":"m.text","body":"synthetic retained message"}})
            })
            .collect();
        let initial = json!({"next_batch":"initial","rooms":{"join":{ROOM:{
            "state":{"events":[
                {"type":"m.room.create","state_key":"","event_id":"$create","sender":USER,
                    "origin_server_ts":1,"content":{"creator":USER,"room_version":"10"}},
                member,
                {"type":"m.room.name","state_key":"","event_id":"$name","sender":USER,
                    "origin_server_ts":3,"content":{"name":"Retirement fixture"}}
            ]},"timeline":{"events":events,"limited":false,"prev_batch":"earlier"}
        }}}});
        let server = TestTask(tokio::spawn(async move {
            let mut jobs = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { return };
                        let seen = seen.clone();
                        let release = release.clone();
                        let count = count.clone();
                        let responded = responded.clone();
                        let refreshed = refreshed.clone();
                        let refresh_release = refresh_release.clone();
                        let retried = retried.clone();
                        let retry_release = retry_release.clone();
                        let logged_out = logged_out.clone();
                        let logout_release = logout_release.clone();
                        let refresh_count = refresh_count.clone();
                        let member = member.clone();
                        let initial = initial.clone();
                        jobs.spawn(async move {
                            let mut header = Vec::new();
                            let mut buffer = [0;4096];
                            while !header.windows(4).any(|part| part == b"\r\n\r\n") {
                                let size = stream.read(&mut buffer).await.unwrap_or(0);
                                if size == 0 || header.len() + size > 64*1024 { return; }
                                header.extend_from_slice(&buffer[..size]);
                            }
                            let header = String::from_utf8_lossy(&header);
                            let first = header.lines().next().unwrap_or("");
                            let old = header.to_ascii_lowercase().contains("bearer retirement-before");
                            let sync = first.starts_with("GET /_matrix/client/v3/sync?");
                            let media = first.contains("/_matrix/client/v1/media/");
                            let refresh = first.starts_with("POST /_matrix/client/v3/refresh ");
                            let first_sync = sync && count.fetch_add(1, Ordering::SeqCst) == 0;
                            let held_sync = sync && !first_sync && matches!(mode, Mode::Sync | Mode::LateUnauthorized | Mode::Logout);
                            let held_media = media && mode == Mode::Media;
                            let needs_refresh = (sync && !first_sync && mode == Mode::RefreshThenRetry)
                                || (media && mode == Mode::MediaRefresh);
                            let (status, body) = if first.starts_with("POST /_matrix/client/v3/logout ") {
                                logged_out.add_permits(1);
                                logout_release.acquire().await.unwrap().forget();
                                ("200 OK",json!({}))
                            } else if refresh {
                                refresh_count.fetch_add(1, Ordering::SeqCst);
                                refreshed.add_permits(1);
                                refresh_release.acquire().await.unwrap().forget();
                                ("200 OK",json!({"access_token":"retirement-after","refresh_token":"retirement-refresh-after"}))
                            } else if first_sync {
                                ("200 OK",initial)
                            } else if held_sync || held_media {
                                seen.add_permits(1);
                                release.acquire().await.unwrap().forget();
                                if mode == Mode::LateUnauthorized {
                                    ("401 Unauthorized",json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic late unauthorized response"}))
                                } else {
                                    ("200 OK",json!({"next_batch":"later","rooms":{}}))
                                }
                            } else if needs_refresh && old {
                                seen.add_permits(1);
                                ("401 Unauthorized",json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic expired token"}))
                            } else if needs_refresh {
                                retried.add_permits(1);
                                retry_release.acquire().await.unwrap().forget();
                                ("200 OK",json!({"next_batch":"later","rooms":{}}))
                            } else if sync {
                                ("200 OK",json!({"next_batch":"later","rooms":{}}))
                            } else if first.contains("/members") {
                                ("200 OK",json!({"chunk":[member]}))
                            } else if first.contains("/keys/upload") {
                                ("200 OK",json!({"one_time_key_counts":{}}))
                            } else if first.contains("/keys/query") {
                                ("200 OK",json!({"device_keys":{},"failures":{}}))
                            } else if first.contains("/state/m.room.encryption") {
                                ("404 Not Found",json!({"errcode":"M_NOT_FOUND","error":"unencrypted fixture"}))
                            } else if first.contains("/messages?") {
                                ("200 OK",json!({"chunk":[],"start":"earlier","end":"earlier"}))
                            } else if first.contains("/account/whoami") {
                                ("200 OK",json!({"user_id":USER,"device_id":"RETIREMENT"}))
                            } else {
                                ("200 OK",json!({}))
                            };
                            let body = body.to_string();
                            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            let _ = stream.write_all(reply.as_bytes()).await;
                            if held_sync || held_media { responded.add_permits(1); }
                        });
                    },
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(&url)
            .server_versions([MatrixVersion::V1_11])
            .handle_refresh_tokens()
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(5)))
            .build()
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.user_id = user_id!("@retirement:example.org").to_owned();
        settings.profile.user_id = Some(settings.user_id.clone());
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
                meta: SessionMeta {
                    user_id: settings.user_id.clone(),
                    device_id: "RETIREMENT".into(),
                },
                tokens: SessionTokens {
                    access_token: "retirement-before".into(),
                    refresh_token: Some("retirement-refresh-before".into()),
                },
            })
            .await
            .unwrap();
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            client,
            context,
            path: settings.session_json.clone(),
            settings: Some(settings),
            supervisor,
            request_seen,
            release_request,
            response_attempted,
            refresh_seen,
            release_refresh,
            retry_seen,
            release_retry,
            logout_seen,
            release_logout,
            sync_requests,
            refresh_requests,
            _server: server,
            _directory: directory,
        }
    }

    async fn start(&mut self) -> (AsyncProgramStore, WorkerGuard) {
        let (store, worker) = self.start_dormant().await;
        {
            let mut locked = store.lock().await;
            locked
                .application
                .select_history_view(room_id!("!retirement:example.org").to_owned(), None);
            locked.application.worker.activate().unwrap();
        }
        wait(&self.request_seen).await;
        (store, worker)
    }

    async fn start_dormant(&mut self) -> (AsyncProgramStore, WorkerGuard) {
        ClientWorker::spawn_authenticated(self.client.clone(), self.settings.take().unwrap())
            .await
            .unwrap()
    }

    fn saved_access_token(&self) -> String {
        let account = unlock(self.context.clone()).expect("retirement must release the profile");
        let saved: MatrixSession =
            match matrix_sdk::AuthSession::from(account.read_session(&self.path).unwrap()) {
                matrix_sdk::AuthSession::Matrix(session) => session,
                _ => panic!("Matrix fixture session"),
            };
        let raw = std::fs::read_to_string(&self.path).unwrap();
        assert!(!raw.contains("retirement-before") && !raw.contains("retirement-after"));
        assert!(!raw.contains("retirement-refresh"));
        let expected_refresh = if saved.tokens.access_token == "retirement-after" {
            "retirement-refresh-after"
        } else {
            "retirement-refresh-before"
        };
        assert_eq!(saved.tokens.refresh_token.as_deref(), Some(expected_refresh));
        saved.tokens.access_token
    }

    async fn drain_promptly(&self, label: &str) {
        let started = Instant::now();
        tokio::time::timeout(Duration::from_secs(1), self.supervisor.drain())
            .await
            .expect("retirement waited for an otherwise cancel-safe HTTP response");
        eprintln!(
            "WAVE6_RETIREMENT {label} drain_ms={:.3}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

async fn wait(semaphore: &Semaphore) {
    tokio::time::timeout(Duration::from_secs(5), semaphore.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
}

#[tokio::test]
#[ignore = "opt-in controlled retirement latency measurement; run before and after lifecycle changes"]
async fn held_sync_retirement_latency_measurement() {
    let mut fixture = Fixture::new().await;
    let (store, worker) = fixture.start().await;
    assert_eq!(fixture.sync_requests.load(Ordering::SeqCst), 2);
    let release = fixture.release_request.clone();
    let release_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        release.add_permits(1);
    });
    let started = Instant::now();
    drop(worker);
    drop(store);
    let guard_drop = started.elapsed();
    assert!(guard_drop < Duration::from_millis(200), "UI guard drop waited for network");
    tokio::time::timeout(Duration::from_secs(5), fixture.supervisor.drain())
        .await
        .expect("measurement fixture must settle after its finite held response");
    let drained = started.elapsed();
    let reopened = unlock(fixture.context.clone()).unwrap();
    let reopened_at = started.elapsed();
    let saved: MatrixSession =
        match matrix_sdk::AuthSession::from(reopened.read_session(&fixture.path).unwrap()) {
            matrix_sdk::AuthSession::Matrix(session) => session,
            _ => panic!("Matrix fixture session"),
        };
    assert_eq!(saved.tokens.access_token, "retirement-before");
    eprintln!(
        "WAVE6_RETIREMENT held_sync guard_drop_ms={:.3} drain_ms={:.3} profile_reopen_ms={:.3}",
        guard_drop.as_secs_f64() * 1000.0,
        drained.as_secs_f64() * 1000.0,
        reopened_at.as_secs_f64() * 1000.0,
    );
    release_task.abort();
    let _ = release_task.await;
}

#[tokio::test]
async fn held_raw_sync_retires_before_response_and_allows_immediate_profile_reopen() {
    let mut fixture = Fixture::new().await;
    let (store, worker) = fixture.start().await;
    drop(worker);
    drop(store);
    fixture.drain_promptly("held_raw_sync").await;
    assert_eq!(fixture.release_request.available_permits(), 0);
    assert_eq!(fixture.sync_requests.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.saved_access_token(), "retirement-before");
}

#[tokio::test]
async fn a_late_unauthorized_sync_response_cannot_refresh_a_retired_account() {
    let mut fixture = Fixture::with_mode(Mode::LateUnauthorized).await;
    let (store, worker) = fixture.start().await;
    drop(worker);
    drop(store);
    fixture.drain_promptly("late_unauthorized_sync").await;
    assert_eq!(fixture.saved_access_token(), "retirement-before");
    fixture.release_request.add_permits(1);
    wait(&fixture.response_attempted).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fixture.refresh_requests.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.client.access_token().as_deref(), Some("retirement-before"));
}

#[tokio::test]
async fn an_issued_sync_refresh_keeps_the_lease_until_rotation_is_durable_without_a_retry_response()
{
    let mut fixture = Fixture::with_mode(Mode::RefreshThenRetry).await;
    let (store, worker) = fixture.start().await;
    wait(&fixture.refresh_seen).await;
    drop(worker);
    drop(store);
    assert!(matches!(unlock(fixture.context.clone()), Err(SecretError::AccountBusy)));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.supervisor.drain())
            .await
            .is_err(),
        "retirement released the credential owner before its admitted refresh settled"
    );
    fixture.release_refresh.add_permits(1);
    fixture.drain_promptly("released_sync_refresh").await;
    assert_eq!(fixture.release_retry.available_permits(), 0);
    assert_eq!(fixture.refresh_requests.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.saved_access_token(), "retirement-after");
}

#[tokio::test]
async fn a_held_sync_retry_after_successful_rotation_is_cancelled_without_losing_credentials() {
    let mut fixture = Fixture::with_mode(Mode::RefreshThenRetry).await;
    let (store, worker) = fixture.start().await;
    wait(&fixture.refresh_seen).await;
    fixture.release_refresh.add_permits(1);
    wait(&fixture.retry_seen).await;
    assert_eq!(fixture.client.access_token().as_deref(), Some("retirement-after"));
    drop(worker);
    drop(store);
    fixture.drain_promptly("held_refreshed_sync_retry").await;
    assert_eq!(fixture.release_retry.available_permits(), 0);
    assert_eq!(fixture.sync_requests.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.saved_access_token(), "retirement-after");
}

#[tokio::test]
async fn failed_rotation_storage_keeps_retirement_busy_and_retryable_until_repaired() {
    let mut fixture = Fixture::with_mode(Mode::RefreshThenRetry).await;
    let (store, worker) = fixture.start().await;
    wait(&fixture.refresh_seen).await;
    std::fs::remove_file(&fixture.path).unwrap();
    std::fs::create_dir(&fixture.path).unwrap();
    fixture.release_refresh.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.supervisor.status().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the actual rotated-token write failure must be observable");
    assert!(fixture.supervisor.status().unwrap().contains("Could not securely save"));
    drop(worker);
    drop(store);
    for _ in 0..2 {
        assert!(
            tokio::time::timeout(Duration::from_millis(75), fixture.supervisor.drain())
                .await
                .is_err()
        );
        assert!(matches!(unlock(fixture.context.clone()), Err(SecretError::AccountBusy)));
    }
    std::fs::remove_dir(&fixture.path).unwrap();
    fixture.drain_promptly("repaired_rotation_storage").await;
    assert!(fixture.supervisor.status().is_none());
    assert_eq!(fixture.saved_access_token(), "retirement-after");
}

fn start_media(client: Client, app: &opentui::testing::TestApp) -> crate::backend::media::Service {
    use matrix_sdk::ruma::events::room::MediaSource;

    let service = crate::backend::media::Service::start(client, app.proxy().into());
    service
        .load_full(
            crate::backend::model::ImageTarget {
                room: ROOM.into(),
                event: "$held-media".into(),
                item: None,
            },
            crate::backend::media::ImageAttachment {
                source: MediaSource::Plain("mxc://example.org/held-retirement-image".into()),
                width: None,
                height: None,
                mime: Some("image/png".into()),
                size: None,
            },
        )
        .unwrap();
    service
}

#[tokio::test]
async fn an_unfinished_authenticated_media_download_does_not_hold_the_profile_open() {
    let mut fixture = Fixture::with_mode(Mode::Media).await;
    let (store, worker) = fixture.start_dormant().await;
    let app = opentui::testing::TestApp::new(40, 5);
    let media = start_media(fixture.client.clone(), &app);
    wait(&fixture.request_seen).await;
    drop(media);
    drop(worker);
    drop(store);
    fixture.drain_promptly("held_authenticated_media").await;
    assert_eq!(fixture.release_request.available_permits(), 0);
    assert_eq!(fixture.saved_access_token(), "retirement-before");
}

#[tokio::test]
async fn cancelling_media_with_an_issued_refresh_keeps_the_lease_and_persists_rotation() {
    let mut fixture = Fixture::with_mode(Mode::MediaRefresh).await;
    let (store, worker) = fixture.start_dormant().await;
    let app = opentui::testing::TestApp::new(40, 5);
    let media = start_media(fixture.client.clone(), &app);
    wait(&fixture.refresh_seen).await;
    drop(media);
    drop(worker);
    drop(store);
    assert!(matches!(unlock(fixture.context.clone()), Err(SecretError::AccountBusy)));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.supervisor.drain())
            .await
            .is_err()
    );
    fixture.release_refresh.add_permits(1);
    fixture.drain_promptly("released_media_refresh").await;
    assert_eq!(fixture.refresh_requests.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.saved_access_token(), "retirement-after");
}

#[tokio::test]
async fn cancellation_after_sync_response_acceptance_does_not_abort_processing_or_handlers() {
    use std::sync::atomic::AtomicBool;

    use matrix_sdk::config::SyncSettings;
    use matrix_sdk::ruma::events::room::message::OriginalSyncRoomMessageEvent;

    let mut fixture = Fixture::new().await;
    let entered = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let completed = Arc::new(AtomicBool::new(false));
    let handler_entered = entered.clone();
    let handler_release = release.clone();
    let handler_completed = completed.clone();
    fixture
        .client
        .add_event_handler(move |event: OriginalSyncRoomMessageEvent| {
            let entered = handler_entered.clone();
            let release = handler_release.clone();
            let completed = handler_completed.clone();
            async move {
                if event.event_id.as_str() == "$retirement-0" {
                    entered.add_permits(1);
                    release.acquire().await.unwrap().forget();
                    completed.store(true, Ordering::SeqCst);
                }
            }
        });
    let cancellation = Arc::new(Semaphore::new(0));
    let cancelled = cancellation.clone();
    let client = fixture.client.clone();
    let mut sync = tokio::spawn(async move {
        client
            .sync_once_with_cancelled(SyncSettings::default(), async move {
                cancelled.acquire().await.unwrap().forget();
            })
            .await
    });
    wait(&entered).await;
    cancellation.add_permits(1);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut sync).await.is_err(),
        "cancellation escaped the typed HTTP boundary and interrupted process_sync"
    );
    assert!(!completed.load(Ordering::SeqCst));
    release.add_permits(1);
    let response = tokio::time::timeout(Duration::from_secs(3), sync)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .expect("an accepted sync response must finish processing despite cancellation");
    assert_eq!(response.next_batch, "initial");
    assert!(completed.load(Ordering::SeqCst));
    let token = fixture
        .client
        .state_store()
        .get_kv_data(matrix_sdk_base::StateStoreDataKey::SyncToken)
        .await
        .unwrap();
    assert!(
        matches!(token, Some(matrix_sdk_base::StateStoreDataValue::SyncToken(token)) if token == "initial")
    );
    assert!(fixture.client.get_room(room_id!("!retirement:example.org")).is_some());
    fixture.client.encryption().wait_for_e2ee_initialization_tasks().await;
    fixture.client.close_refresh_admission().await;
    let settings = fixture.settings.take().unwrap();
    settings.persistence.as_ref().unwrap().checkpoint(&fixture.client).unwrap();
    drop(settings);
    fixture.drain_promptly("accepted_sync_processing").await;
    assert_eq!(fixture.saved_access_token(), "retirement-before");
}

#[tokio::test]
async fn dropping_guard_stops_sync_while_inline_logout_keeps_its_issued_write_and_profile_lease() {
    let mut fixture = Fixture::with_mode(Mode::Logout).await;
    let (store, worker) = fixture.start().await;
    let requester = store.lock().await.application.worker.clone();
    let mut status = requester.connection_status.clone();
    assert_ne!(*status.borrow(), super::SyncConnectionState::Disconnected);
    let logout = tokio::task::spawn_blocking(move || requester.logout(USER.into()));
    wait(&fixture.logout_seen).await;
    drop(worker);
    drop(store);
    tokio::time::timeout(Duration::from_secs(1), async {
        while *status.borrow_and_update() != super::SyncConnectionState::Disconnected {
            status.changed().await.unwrap();
        }
    })
    .await
    .expect("guard drop must stop sync even while the worker command loop awaits logout");
    assert!(matches!(unlock(fixture.context.clone()), Err(SecretError::AccountBusy)));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.supervisor.drain())
            .await
            .is_err(),
        "the admitted logout POST and its credential owner must survive guard drop"
    );
    assert_eq!(fixture.release_request.available_permits(), 0);
    fixture.release_logout.add_permits(1);
    assert!(
        tokio::time::timeout(Duration::from_secs(3), logout)
            .await
            .unwrap()
            .unwrap()
            .is_ok()
    );
    fixture.drain_promptly("released_inline_logout").await;
    let _reopened = unlock(fixture.context.clone()).unwrap();
    assert!(!fixture.path.exists(), "successful logout must durably remove local credentials");
}
