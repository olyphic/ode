use std::sync::atomic::AtomicUsize;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::user_id;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

#[tokio::test]
async fn auth_admission_stays_bounded_through_cancellation_without_blocking_repairs() {
    let supervisor = SessionSupervisor::default();
    let started = Arc::new(AtomicUsize::new(0));
    let cancelled = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicUsize::new(0));
    let rejected_ran = Arc::new(AtomicUsize::new(0));
    let mut releases = Vec::new();
    let (cancel, cancellation) = watch::channel(false);
    for _ in 0..AUTH_LIMIT {
        let (release, held) = tokio::sync::oneshot::channel();
        releases.push(release);
        let started = started.clone();
        let cancelled = cancelled.clone();
        let finished = finished.clone();
        let mut cancellation = cancellation.clone();
        supervisor
            .try_spawn_auth(async move {
                started.fetch_add(1, Ordering::SeqCst);
                cancellation.changed().await.unwrap();
                cancelled.fetch_add(1, Ordering::SeqCst);
                // Model an already issued authenticated request: cancellation suppresses the UI,
                // but its response still needs to settle before credentials and the slot can release.
                held.await.unwrap();
                finished.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();
    }
    let rejected = rejected_ran.clone();
    assert!(
        supervisor
            .try_spawn_auth(async move {
                rejected.fetch_add(1, Ordering::SeqCst);
            })
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while started.load(Ordering::SeqCst) != AUTH_LIMIT {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while cancelled.load(Ordering::SeqCst) != AUTH_LIMIT {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let rejected = rejected_ran.clone();
    assert!(
        supervisor
            .try_spawn_auth(async move {
                rejected.fetch_add(1, Ordering::SeqCst);
            })
            .is_err(),
        "UI cancellation cannot free a still-owned request's slot"
    );
    // Repair ownership is never rejected just because all authentication slots are occupied.
    let repair = Arc::new(AtomicUsize::new(0));
    let repaired = repair.clone();
    supervisor.spawn(async move {
        repaired.store(1, Ordering::SeqCst);
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while repair.load(Ordering::SeqCst) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    releases.remove(0).send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while finished.load(Ordering::SeqCst) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    supervisor.try_spawn_auth(async {}).unwrap();
    for release in releases {
        release.send(()).unwrap();
    }
    supervisor.drain().await;
    assert_eq!(finished.load(Ordering::SeqCst), AUTH_LIMIT);
    assert_eq!(rejected_ran.load(Ordering::SeqCst), 0);
}

struct Fixture {
    _directory: tempfile::TempDir,
    settings: ApplicationSettings,
    client: Client,
    supervisor: SessionSupervisor,
    server: JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn initial_session(oauth: bool) -> AuthSession {
    let mut value = json!({
        "user_id":"@user:example.com","device_id":"PERSISTENCE_DEVICE",
        "access_token":"synthetic-initial-access","refresh_token":"synthetic-initial-refresh"
    });
    if oauth {
        value["client_id"] = json!("synthetic-client");
    }
    let session: Session = serde_json::from_value(value).unwrap();
    session.into()
}

impl Fixture {
    async fn new(oauth: bool, real_lock: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let issuer = url.clone();
        let count = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let issuer = issuer.clone();
                        let count = count.clone();
                        requests.spawn(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(5), async {
                                let mut request = [0; 8192];
                                let size = socket.read(&mut request).await.unwrap_or(0);
                                let request = String::from_utf8_lossy(&request[..size]);
                                let body = if request.starts_with("POST /_matrix/client/v3/refresh ") ||
                                    request.starts_with("POST /oauth2/token ")
                                {
                                    let index = count.fetch_add(1, Ordering::SeqCst) + 1;
                                    json!({"access_token":format!("synthetic-rotated-access-{index}"),
                                        "refresh_token":format!("synthetic-rotated-refresh-{index}"),
                                        "token_type":"Bearer","expires_in":3600})
                                } else if request.contains("auth_metadata") {
                                    json!({
                                        "issuer":issuer,"authorization_endpoint":format!("{issuer}oauth2/authorize"),
                                        "token_endpoint":format!("{issuer}oauth2/token"),
                                        "response_types_supported":["code"],"response_modes_supported":["query","fragment"],
                                        "grant_types_supported":["authorization_code","refresh_token"],
                                        "code_challenge_methods_supported":["S256"],
                                        "revocation_endpoint":format!("{issuer}oauth2/revoke")
                                    })
                                } else if request.contains("/versions") {
                                    json!({"versions":["v1.11"]})
                                } else if request.contains("/.well-known/matrix/client") {
                                    json!({"m.homeserver":{"base_url":issuer}})
                                } else {
                                    json!({})
                                }.to_string();
                                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                                let _ = socket.write_all(response.as_bytes()).await;
                            }).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(&url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0))
            .build()
            .await
            .unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.profile.url = Some(url.parse().unwrap());
        settings.user_id = user_id!("@user:example.com").to_owned();
        settings.session_json = directory.path().join("profile/session.json");
        settings.device_json = directory.path().join("profile/device.json");
        std::fs::create_dir_all(settings.session_json.parent().unwrap()).unwrap();
        if real_lock {
            settings.unlocked = Some(
                crate::secrets::unlock(settings.secret_context().unwrap(), passphrase()).unwrap(),
            );
        } else {
            settings.unlock_for_test();
        }
        let supervisor = SessionSupervisor::default();
        // Register before restoration, as required by the production auth path.
        supervisor.install(&mut settings, &client).unwrap();
        client.restore_session(initial_session(oauth)).await.unwrap();
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            _directory: directory,
            settings,
            client,
            supervisor,
            server,
        }
    }

    async fn refresh(&self, oauth: bool) {
        if oauth {
            self.client.oauth().refresh_access_token().await.unwrap();
        } else {
            self.client.matrix_auth().refresh_access_token().await.unwrap();
        }
    }

    fn assert_saved(&self) {
        let saved = self.settings.read_session(&self.settings.session_json).unwrap();
        assert_eq!(saved, local_session(self.client.session().unwrap()).unwrap());
        let bytes = std::fs::read(&self.settings.session_json).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-rotated"));
        assert!(!self.settings.persistence.as_ref().unwrap().is_dirty());
    }
}

fn passphrase() -> crate::secrets::UnlockInput {
    crate::secrets::UnlockInput::Passphrase(Zeroizing::new("synthetic-long-passphrase".into()))
}

#[tokio::test]
async fn matrix_and_oauth_refresh_are_encrypted_on_disk_before_broadcast_delivery() {
    for oauth in [false, true] {
        let fixture = Fixture::new(oauth, false).await;
        let mut changes = fixture.client.subscribe_to_session_changes();
        fixture.refresh(oauth).await;
        assert_eq!(changes.try_recv().unwrap(), matrix_sdk::SessionChange::TokensRefreshed);
        fixture.assert_saved();
        fixture.supervisor.drain().await;
    }
}

#[tokio::test]
async fn failed_writes_retry_latest_tokens_and_retain_the_real_profile_lock() {
    let mut fixture = Fixture::new(false, true).await;
    let context = fixture.settings.secret_context().unwrap();
    let account = Arc::downgrade(fixture.settings.unlocked.as_ref().unwrap());
    std::fs::remove_file(&fixture.settings.session_json).unwrap();
    std::fs::create_dir(&fixture.settings.session_json).unwrap();
    let mut status = fixture.supervisor.subscribe_status();
    fixture.refresh(false).await;
    assert!(status.has_changed().unwrap());
    status.borrow_and_update();
    fixture.refresh(false).await;
    assert!(
        !status.has_changed().unwrap(),
        "the same failure does not repeatedly interrupt the UI"
    );
    assert!(fixture.supervisor.status().is_some());
    assert!(fixture.settings.persistence.as_ref().unwrap().is_dirty());
    assert_eq!(
        fixture.settings.persistence.as_ref().unwrap().reload_tokens().unwrap(),
        fixture.client.session_tokens().unwrap(),
        "reload uses the newest unsaved SDK credentials"
    );
    fixture.settings.persistence.take();
    fixture.settings.unlocked.take();
    assert_eq!(
        crate::secrets::unlock(context.clone(), passphrase()).unwrap_err(),
        crate::secrets::SecretError::AccountBusy
    );
    assert!(account.upgrade().is_some());
    std::fs::remove_dir(&fixture.settings.session_json).unwrap();
    tokio::time::timeout(Duration::from_secs(5), fixture.supervisor.drain())
        .await
        .unwrap();
    assert!(fixture.supervisor.status().is_none());
    assert!(status.has_changed().unwrap());
    assert!(status.borrow_and_update().is_none());
    assert!(account.upgrade().is_none(), "completed jobs and stale SDK clones release the profile");
    let reopened = crate::secrets::unlock(context, passphrase()).unwrap();
    let saved: Session = reopened.read_session(&fixture.settings.session_json).unwrap();
    assert_eq!(MatrixSession::from(saved).tokens, fixture.client.session_tokens().unwrap());
}

#[tokio::test]
async fn terminal_logout_rejects_callbacks_and_retries_failed_local_deletion() {
    let fixture = Fixture::new(false, false).await;
    std::fs::remove_file(&fixture.settings.session_json).unwrap();
    std::fs::create_dir(&fixture.settings.session_json).unwrap();
    assert!(fixture.settings.clear_session().is_err());
    assert!(fixture.supervisor.status().unwrap().contains("could not be removed"));
    // Even a delayed SDK callback cannot replace the pending deletion with a new save.
    fixture.refresh(false).await;
    assert!(fixture.settings.persistence.as_ref().unwrap().is_dirty());
    assert!(fixture.settings.persistence.as_ref().unwrap().reload_tokens().is_err());
    std::fs::remove_dir(&fixture.settings.session_json).unwrap();
    tokio::time::timeout(Duration::from_secs(5), fixture.supervisor.drain())
        .await
        .unwrap();
    assert!(!fixture.settings.session_json.exists());
    assert!(fixture.supervisor.status().is_none());
    assert!(
        fixture
            .settings
            .persistence
            .as_ref()
            .unwrap()
            .checkpoint(&fixture.client)
            .is_err()
    );
}

#[tokio::test]
async fn rebinding_rejects_old_generation_saves_and_failed_registration_preserves_the_writer() {
    let mut fixture = Fixture::new(false, false).await;
    let original = fixture.settings.persistence.clone().unwrap();
    assert!(
        SessionSupervisor::default()
            .install(&mut fixture.settings, &fixture.client)
            .is_err()
    );
    assert!(fixture.supervisor.install(&mut fixture.settings, &fixture.client).is_err());
    original.checkpoint(&fixture.client).unwrap();
    let replacement = Client::builder()
        .homeserver_url(fixture.client.homeserver())
        .server_versions([MatrixVersion::V1_11])
        .build()
        .await
        .unwrap();
    fixture.supervisor.install(&mut fixture.settings, &replacement).unwrap();
    replacement
        .restore_session(fixture.client.session().unwrap())
        .await
        .unwrap();
    assert!(original.checkpoint(&fixture.client).is_err());
    assert!(original.revoke().is_err());
    fixture
        .settings
        .persistence
        .as_ref()
        .unwrap()
        .checkpoint(&replacement)
        .unwrap();
    replacement.matrix_auth().refresh_access_token().await.unwrap();
    let saved: Session = fixture.settings.read_session(&fixture.settings.session_json).unwrap();
    assert_eq!(MatrixSession::from(saved).tokens, replacement.session_tokens().unwrap());
    fixture.supervisor.drain().await;
}
