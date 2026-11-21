use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::user_id;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::session_persistence::SessionSupervisor;

struct Fixture {
    client: Client,
    settings: ApplicationSettings,
    supervisor: SessionSupervisor,
    syncs: UnboundedReceiver<()>,
    background_response: Arc<tokio::sync::Semaphore>,
    _server: TestTask,
    _directory: tempfile::TempDir,
}

impl Fixture {
    async fn new(fail_after_refresh: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sync_tx, syncs) = unbounded_channel();
        let sync_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let background_response = Arc::new(tokio::sync::Semaphore::new(0));
        let background_response_for_server = background_response.clone();
        let server = TestTask(tokio::spawn(async move {
            let background_response = background_response_for_server;
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let sync_tx = sync_tx.clone();
                        let sync_count = sync_count.clone();
                        let background_response = background_response.clone();
                        requests.spawn(async move {
                            let mut header = Vec::new();
                            let mut buffer = [0; 4096];
                            while !header.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                                let size = stream.read(&mut buffer).await.unwrap_or(0);
                                if size == 0 || header.len() + size > 64 * 1024 { return; }
                                header.extend_from_slice(&buffer[..size]);
                            }
                            let header = String::from_utf8_lossy(&header);
                            let (status, body) = if header.starts_with("GET /_matrix/client/v3/sync?") {
                                let index = sync_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                let _ = sync_tx.send(());
                                // Hold the active background request so repeated activation cannot
                                // be confused with one loop legitimately issuing its next poll.
                                if !fail_after_refresh && index > 0 {
                                    let _permit = background_response.acquire().await.unwrap();
                                }
                                if fail_after_refresh && header.to_ascii_lowercase().contains("bearer startup-before") {
                                    ("401 Unauthorized", json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic expired session"}))
                                } else if fail_after_refresh {
                                    ("500 Internal Server Error", json!({"errcode":"M_UNKNOWN","error":"synthetic startup failure"}))
                                } else {
                                    ("200 OK", json!({"next_batch":"ready","rooms":{}}))
                                }
                            } else if header.starts_with("POST /_matrix/client/v3/refresh ") {
                                ("200 OK", json!({"access_token":"startup-after","refresh_token":"refresh-after"}))
                            } else if header.contains("/keys/upload") {
                                ("200 OK", json!({"one_time_key_counts":{}}))
                            } else if header.contains("/keys/query") {
                                ("200 OK", json!({"device_keys":{},"failures":{}}))
                            } else {
                                ("200 OK", json!({}))
                            };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            let _ = stream.write_all(response.as_bytes()).await;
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
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(2)))
            .build()
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.user_id = user_id!("@startup:example.org").to_owned();
        settings.profile.url = Some(url.parse().unwrap());
        settings.session_json = directory.path().join("session.json");
        settings.device_json = directory.path().join("device.json");
        settings.sqlite_dir = directory.path().join("sqlite");
        settings.sqlite_cache_dir = directory.path().join("cache");
        settings.tunables.sync_retry_delay_ms = 1000;
        settings.unlock_for_test();
        let supervisor = SessionSupervisor::default();
        supervisor.install(&mut settings, &client).unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: settings.user_id.clone(),
                    device_id: "STARTUP".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "startup-before".into(),
                    refresh_token: Some("refresh-before".into()),
                },
            })
            .await
            .unwrap();
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            client,
            settings,
            supervisor,
            syncs,
            background_response,
            _server: server,
            _directory: directory,
        }
    }
}

#[tokio::test]
async fn failed_initial_sync_preserves_rotated_credentials_without_worker_loop() {
    let fixture = Fixture::new(true).await;
    assert!(
        ClientWorker::spawn_authenticated(fixture.client.clone(), fixture.settings.clone())
            .await
            .is_err()
    );
    fixture.client.encryption().wait_for_e2ee_initialization_tasks().await;
    fixture.supervisor.drain().await;
    let saved = fixture.settings.read_session(&fixture.settings.session_json).unwrap();
    let matrix_sdk::AuthSession::Matrix(saved) = saved.into() else {
        panic!("Matrix fixture session");
    };
    assert_eq!(saved.tokens.access_token, "startup-after");
    assert_eq!(saved.tokens.refresh_token.as_deref(), Some("refresh-after"));
    let disk = std::fs::read_to_string(&fixture.settings.session_json).unwrap();
    assert!(!disk.contains("startup-after"));
    assert!(!disk.contains("refresh-after"));
}

#[tokio::test]
async fn background_sync_waits_for_frontend_activation_and_activation_is_idempotent() {
    let mut fixture = Fixture::new(false).await;
    let (store, worker) =
        ClientWorker::spawn_authenticated(fixture.client.clone(), fixture.settings.clone())
            .await
            .unwrap();
    fixture.syncs.recv().await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.syncs.recv())
            .await
            .is_err()
    );
    let requester = store.lock().await.application.worker.clone();
    requester.activate().unwrap();
    requester.activate().unwrap();
    tokio::time::timeout(Duration::from_secs(3), fixture.syncs.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.syncs.recv())
            .await
            .is_err(),
        "repeated activation must not start a second sync loop"
    );
    drop(worker);
    drop(store);
    fixture.background_response.add_permits(1);
    fixture.client.encryption().wait_for_e2ee_initialization_tasks().await;
    fixture.supervisor.drain().await;
}
