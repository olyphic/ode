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
    sync_requests: Arc<AtomicUsize>,
    _server: TestTask,
    _directory: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let request_seen = Arc::new(Semaphore::new(0));
        let release_request = Arc::new(Semaphore::new(0));
        let sync_requests = Arc::new(AtomicUsize::new(0));
        let seen = request_seen.clone();
        let release = release_request.clone();
        let count = sync_requests.clone();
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
                            let sync = first.starts_with("GET /_matrix/client/v3/sync?");
                            let first_sync = sync && count.fetch_add(1, Ordering::SeqCst) == 0;
                            let (status, body) = if first_sync {
                                ("200 OK",initial)
                            } else if sync {
                                seen.add_permits(1);
                                release.acquire().await.unwrap().forget();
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
            sync_requests,
            _server: server,
            _directory: directory,
        }
    }

    async fn start(&mut self) -> (AsyncProgramStore, WorkerGuard) {
        let (store, worker) =
            ClientWorker::spawn_authenticated(self.client.clone(), self.settings.take().unwrap())
                .await
                .unwrap();
        {
            let mut locked = store.lock().await;
            locked
                .application
                .select_history_view(room_id!("!retirement:example.org").to_owned(), None);
            locked.application.worker.activate().unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), self.request_seen.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        (store, worker)
    }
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
