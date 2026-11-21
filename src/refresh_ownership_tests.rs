//! Cancelled frontend requests must not discard an already-issued token rotation.
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::user_id;
use matrix_sdk::{Client, SessionMeta, SessionTokens};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::config::ApplicationSettings;
use crate::session_persistence::SessionSupervisor;

struct Fixture {
    client: Client,
    settings: ApplicationSettings,
    supervisor: SessionSupervisor,
    admitted: Arc<Semaphore>,
    release: Arc<Semaphore>,
    server: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}

impl Fixture {
    async fn new(success: bool) -> Self {
        Self::new_auth(success, false).await
    }

    async fn new_auth(success: bool, oauth: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let admitted = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let server_admitted = admitted.clone();
        let server_release = release.clone();
        let issuer = format!("{url}/");
        let server = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let admitted = server_admitted.clone();
                        let release = server_release.clone();
                        let issuer = issuer.clone();
                        requests.spawn(async move {
                            let mut header = Vec::new();
                            let mut buffer = [0; 4096];
                            while !header.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                                let size = stream.read(&mut buffer).await.unwrap_or(0);
                                if size == 0 || header.len() + size > 64 * 1024 { return; }
                                header.extend_from_slice(&buffer[..size]);
                            }
                            let refresh = header.starts_with(b"POST /_matrix/client/v3/refresh ") || header.starts_with(b"POST /oauth2/token ");
                            let (status, body) = if refresh {
                                admitted.add_permits(1);
                                release.acquire().await.unwrap().forget();
                                if success {
                                    ("200 OK", json!({"access_token":"owned-after","refresh_token":"owned-refresh-after","token_type":"Bearer","expires_in":3600}))
                                } else {
                                    ("400 Bad Request", json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic failure"}))
                                }
                            } else if String::from_utf8_lossy(&header).contains("auth_metadata") {
                                ("200 OK", json!({"issuer":issuer,"authorization_endpoint":format!("{issuer}oauth2/authorize"),
                                "token_endpoint":format!("{issuer}oauth2/token"),"response_types_supported":["code"],"response_modes_supported":["query","fragment"],
                                "grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"revocation_endpoint":format!("{issuer}oauth2/revoke")}))
                            } else if header.windows(12).any(|part| part == b"/keys/upload") {
                                ("200 OK", json!({"one_time_key_counts":{}}))
                            } else {
                                ("200 OK", json!({}))
                            };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = stream.write_all(response.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(2)))
            .build()
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.user_id = user_id!("@owned:example.org").to_owned();
        settings.profile.user_id = Some(settings.user_id.clone());
        settings.profile.url = Some(client.homeserver());
        settings.session_json = directory.path().join("session.json");
        settings.device_json = directory.path().join("device.json");
        settings.sqlite_dir = directory.path().join("sqlite");
        settings.sqlite_cache_dir = directory.path().join("cache");
        settings.unlock_for_test();
        let supervisor = SessionSupervisor::default();
        supervisor.install(&mut settings, &client).unwrap();
        if oauth {
            let session: crate::config::Session = serde_json::from_value(json!({
                "user_id":settings.user_id.as_str(),"device_id":"OWNED","access_token":"owned-before",
                "refresh_token":"owned-refresh-before","client_id":"owned-client"
            })).unwrap();
            client
                .restore_session(matrix_sdk::AuthSession::from(session))
                .await
                .unwrap();
        } else {
            client
                .restore_session(MatrixSession {
                    meta: SessionMeta {
                        user_id: settings.user_id.clone(),
                        device_id: "OWNED".into(),
                    },
                    tokens: SessionTokens {
                        access_token: "owned-before".into(),
                        refresh_token: Some("owned-refresh-before".into()),
                    },
                })
                .await
                .unwrap();
        }
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            client,
            settings,
            supervisor,
            admitted,
            release,
            server,
            _directory: directory,
        }
    }

    async fn cancelled_refresh(&self) {
        let client = self.client.clone();
        let caller = tokio::spawn(async move { client.refresh_access_token().await });
        tokio::time::timeout(Duration::from_secs(3), self.admitted.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(
            tokio::time::timeout(Duration::from_millis(30), self.client.wait_for_pending_refresh())
                .await
                .is_err(),
            "an issued refresh must retain the quiescence barrier after its caller is cancelled"
        );
    }

    async fn finish(&self) {
        let seal = self.client.close_refresh_admission();
        tokio::pin!(seal);
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut seal).await.is_err());
        self.release.add_permits(1);
        tokio::time::timeout(Duration::from_secs(3), &mut seal).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), self.client.wait_for_pending_refresh())
            .await
            .unwrap();
        self.supervisor.drain().await;
        assert!(self.client.refresh_access_token().await.is_err());
        assert_eq!(self.admitted.available_permits(), 0, "sealed client issued another refresh");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[tokio::test]
async fn cancelled_matrix_refresh_still_installs_and_persists_rotated_tokens() {
    let fixture = Fixture::new(true).await;
    fixture.cancelled_refresh().await;
    fixture.finish().await;
    assert_eq!(fixture.client.access_token().as_deref(), Some("owned-after"));
    let saved: matrix_sdk::AuthSession = fixture
        .settings
        .read_session(&fixture.settings.session_json)
        .unwrap()
        .into();
    let matrix_sdk::AuthSession::Matrix(saved) = saved else {
        panic!("Matrix fixture session")
    };
    assert_eq!(saved.tokens.access_token, "owned-after");
    assert_eq!(saved.tokens.refresh_token.as_deref(), Some("owned-refresh-after"));
    let disk = std::fs::read_to_string(&fixture.settings.session_json).unwrap();
    assert!(!disk.contains("owned-after"));
    assert!(!disk.contains("owned-refresh-after"));
}

#[tokio::test]
async fn failed_cancelled_refresh_releases_barrier_without_replacing_saved_tokens() {
    let fixture = Fixture::new(false).await;
    let before = std::fs::read(&fixture.settings.session_json).unwrap();
    fixture.cancelled_refresh().await;
    fixture.finish().await;
    assert_eq!(fixture.client.access_token().as_deref(), Some("owned-before"));
    assert_eq!(std::fs::read(&fixture.settings.session_json).unwrap(), before);
}

#[tokio::test]
async fn refresh_callers_queued_behind_a_seal_are_rejected_for_matrix_and_oauth() {
    for oauth in [false, true] {
        let fixture = Fixture::new_auth(true, oauth).await;
        fixture.cancelled_refresh().await;
        let seal = fixture.client.close_refresh_admission();
        tokio::pin!(seal);
        assert!(futures::poll!(&mut seal).is_pending());
        let waiter = fixture.client.refresh_access_token();
        tokio::pin!(waiter);
        assert!(futures::poll!(&mut waiter).is_pending());
        fixture.release.add_permits(1);
        tokio::time::timeout(Duration::from_secs(3), &mut seal).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), &mut waiter)
                .await
                .unwrap()
                .is_err()
        );
        assert!(fixture.client.refresh_access_token().await.is_err());
        assert_eq!(fixture.client.access_token().as_deref(), Some("owned-after"));
        assert_eq!(fixture.admitted.available_permits(), 0);
        fixture.supervisor.drain().await;
    }
}
