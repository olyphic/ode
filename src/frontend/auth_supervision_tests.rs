//! Real HTTP refresh/cancellation regressions; all credentials and profiles are disposable.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::{SessionMeta, SessionTokens};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use super::*;

const PASSPHRASE: &str = "synthetic-supervision-storage-passphrase";
const OLD_TOKEN: &str = "synthetic-supervision-old-access";
const NEW_TOKEN: &str = "synthetic-supervision-new-access";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    FailWhoami,
    HoldRefresh,
    FailSync,
    HoldLogin,
    DifferentDevice,
    HoldKeysQuery,
}

struct Server {
    url: String,
    task: JoinHandle<()>,
    started: Arc<Semaphore>,
    release: Arc<Semaphore>,
    refreshes: Arc<AtomicUsize>,
    logouts: Arc<AtomicUsize>,
    device_keys: Arc<std::sync::Mutex<Option<serde_json::Value>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn new(mode: Mode) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let started = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let refreshes = Arc::new(AtomicUsize::new(0));
        let logouts = Arc::new(AtomicUsize::new(0));
        let device_keys = Arc::new(std::sync::Mutex::new(None::<serde_json::Value>));
        let published_keys = device_keys.clone();
        let (notify, gate, rotated, revoked) =
            (started.clone(), release.clone(), refreshes.clone(), logouts.clone());
        let task = tokio::spawn(async move {
            let mut jobs = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let (notify, gate, rotated, revoked) =
                            (notify.clone(), gate.clone(), rotated.clone(), revoked.clone());
                        let device_keys = device_keys.clone();
                        jobs.spawn(async move {
                            let request = tokio::time::timeout(Duration::from_secs(10), async {
                                let mut bytes = Vec::new();
                                let mut buffer = [0; 4096];
                                let (end, length) = loop {
                                    let n = socket.read(&mut buffer).await.ok()?;
                                    if n == 0 || bytes.len() + n > 128 * 1024 { return None; }
                                    bytes.extend_from_slice(&buffer[..n]);
                                    if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                                        let length = String::from_utf8_lossy(&bytes[..end]).lines()
                                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok())
                                            .unwrap_or(0);
                                        break (end + 4, length);
                                    }
                                };
                                if length > 128 * 1024 { return None; }
                                while bytes.len() < end + length {
                                    let n = socket.read(&mut buffer).await.ok()?;
                                    if n == 0 { return None; }
                                    bytes.extend_from_slice(&buffer[..n]);
                                }
                                Some(String::from_utf8_lossy(&bytes).into_owned())
                            }).await.ok().flatten();
                            let Some(request) = request else { return };
                            let first = request.lines().next().unwrap_or_default();
                            let old = request.contains(OLD_TOKEN);
                            let (status, body) = if first.contains("/refresh ") {
                                rotated.fetch_add(1, Ordering::SeqCst);
                                if mode == Mode::HoldRefresh {
                                    notify.add_permits(1);
                                    let _permit = gate.acquire().await.unwrap();
                                }
                                ("200 OK", json!({"access_token":NEW_TOKEN,"refresh_token":"synthetic-supervision-new-refresh"}))
                            } else if first.contains("/login ") {
                                notify.add_permits(1);
                                if mode == Mode::HoldLogin {
                                    let _permit = gate.acquire().await.unwrap();
                                }
                                ("200 OK", json!({"user_id":"@user:example.com","device_id":if mode == Mode::DifferentDevice {"DIFFERENT"} else {"SUPERVISION"},"access_token":NEW_TOKEN}))
                            } else if first.contains("/logout ") {
                                revoked.fetch_add(1, Ordering::SeqCst);
                                ("200 OK", json!({}))
                            } else if first.contains("/account/whoami ") {
                                if old && matches!(mode, Mode::FailWhoami | Mode::HoldRefresh) {
                                    ("401 Unauthorized", json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic expiry"}))
                                } else if mode == Mode::FailWhoami {
                                    ("403 Forbidden", json!({"errcode":"M_FORBIDDEN","error":"synthetic post-refresh failure"}))
                                } else {
                                    ("200 OK", json!({"user_id":"@user:example.com","device_id":"SUPERVISION"}))
                                }
                            } else if first.contains("/sync?") {
                                if old && mode == Mode::FailSync {
                                    ("401 Unauthorized", json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic sync expiry"}))
                                } else if mode == Mode::FailSync {
                                    ("403 Forbidden", json!({"errcode":"M_FORBIDDEN","error":"synthetic sync failure"}))
                                } else {
                                    ("200 OK", json!({"next_batch":"supervision","rooms":{"join":{}},"to_device":{"events":[]},"account_data":{"events":[]},"device_lists":{"changed":[],"left":[]},"device_one_time_keys_count":{"signed_curve25519":50}}))
                                }
                            } else if first.contains("/versions ") {
                                ("200 OK", json!({"versions":["v1.11"]}))
                            } else if first.contains("/keys/upload ") {
                                let payload: serde_json::Value = serde_json::from_str(
                                    request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("{}")
                                ).unwrap();
                                if let Some(identity) = payload.get("device_keys") {
                                    *device_keys.lock().unwrap() = Some(identity.clone());
                                }
                                ("200 OK", json!({"one_time_key_counts":{"signed_curve25519":50}}))
                            } else if first.contains("/keys/query ") {
                                if mode == Mode::HoldKeysQuery {
                                    notify.add_permits(1);
                                    let _permit = gate.acquire().await.unwrap();
                                }
                                let identity = device_keys.lock().unwrap().clone();
                                let keys = identity.map(|identity| {
                                    let user = identity["user_id"].as_str().unwrap().to_owned();
                                    let device = identity["device_id"].as_str().unwrap().to_owned();
                                    json!({(user):{(device):identity}})
                                }).unwrap_or_else(|| json!({}));
                                ("200 OK", json!({"device_keys":keys,"failures":{}}))
                            } else if first.starts_with("GET ") && (first.contains("/account_data/") || first.contains("/room_keys/version")) {
                                ("404 Not Found", json!({"errcode":"M_NOT_FOUND","error":"no synthetic state"}))
                            } else { ("200 OK", json!({})) };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = socket.write_all(response.as_bytes()).await;
                        });
                    },
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                }
            }
        });
        Self {
            url,
            task,
            started,
            release,
            refreshes,
            logouts,
            device_keys: published_keys,
        }
    }

    async fn wait_started(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.started.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
    }

    fn settings(&self, root: &std::path::Path, saved: bool) -> ApplicationSettings {
        let mut settings = crate::tests::mock_settings();
        settings.profile_name = "supervision".into();
        settings.profile.url = Some(Url::parse(&self.url).unwrap());
        let profile = root.join("profile");
        settings.session_json = profile.join("session.json");
        settings.device_json = profile.join("device.json");
        settings.sqlite_dir = profile.join("sqlite");
        settings.sqlite_cache_dir = root.join("cache");
        settings.unlocked = None;
        settings.tunables.security.provider = crate::config::SecretProvider::Passphrase;
        settings.tunables.request_timeout = 5;
        if saved {
            settings.unlocked = Some(
                secrets::unlock(
                    settings.secret_context().unwrap(),
                    UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())),
                )
                .unwrap(),
            );
            settings
                .write_session(MatrixSession {
                    meta: SessionMeta {
                        user_id: settings.user_id.clone(),
                        device_id: "SUPERVISION".into(),
                    },
                    tokens: SessionTokens {
                        access_token: OLD_TOKEN.into(),
                        refresh_token: Some("synthetic-supervision-old-refresh".into()),
                    },
                })
                .unwrap();
        }
        settings
    }
}

async fn drain(supervisor: &SessionSupervisor) {
    tokio::time::timeout(Duration::from_secs(30), supervisor.drain())
        .await
        .expect("owned authentication and credential work must settle");
}

fn assert_saved_and_released(mut settings: ApplicationSettings) {
    // A fresh unlock proves the cancelled/failed job released its exclusive profile lock.
    settings.unlocked = Some(
        secrets::unlock(
            settings.secret_context().unwrap(),
            UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())),
        )
        .unwrap(),
    );
    let session: matrix_sdk::AuthSession =
        settings.read_session(&settings.session_json).unwrap().into();
    let matrix_sdk::AuthSession::Matrix(session) = session else {
        panic!("Matrix fixture")
    };
    assert_eq!(session.tokens.access_token, NEW_TOKEN);
    assert_eq!(session.tokens.refresh_token.as_deref(), Some("synthetic-supervision-new-refresh"));
    let bytes = std::fs::read(&settings.session_json).unwrap();
    assert!(!bytes.windows(NEW_TOKEN.len()).any(|value| value == NEW_TOKEN.as_bytes()));
}

#[tokio::test]
async fn refreshed_restore_credentials_survive_a_failed_retried_whoami() {
    let server = Server::new(Mode::FailWhoami).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), true);
    let mut observer = settings.clone();
    observer.unlocked = None;
    let app = opentui::testing::TestApp::new(60, 20);
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest { attempt: 1, settings, method: AuthMethod::Restore },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    drain(&supervisor).await;
    assert_eq!(server.refreshes.load(Ordering::SeqCst), 1);
    assert!(!observer.sqlite_dir.exists());
    drop(task);
    assert_saved_and_released(observer);
}

#[tokio::test]
async fn cancelled_restore_finishes_a_held_refresh_without_late_connection_or_store_open() {
    let server = Server::new(Mode::HoldRefresh).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), true);
    let mut observer = settings.clone();
    observer.unlocked = None;
    let app = opentui::testing::TestApp::new(60, 20);
    let connected = Arc::new(AtomicBool::new(false));
    let seen = connected.clone();
    app.on_message(move |_, message: &AuthMessage| {
        if matches!(message.event, AuthEvent::Connected(_)) {
            seen.store(true, Ordering::SeqCst);
        }
    });
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest { attempt: 2, settings, method: AuthMethod::Restore },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    server.wait_started().await;
    app.advance(Duration::ZERO);
    drop(task);
    let pending = supervisor.drain();
    tokio::pin!(pending);
    assert!(
        futures::poll!(&mut pending).is_pending(),
        "cancellation must not discard an issued refresh"
    );
    server.release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(30), pending).await.unwrap();
    app.advance(Duration::ZERO);
    assert!(!connected.load(Ordering::SeqCst));
    assert!(!observer.sqlite_dir.exists());
    assert_saved_and_released(observer);
}

#[tokio::test]
async fn refreshed_credentials_survive_initial_sync_failure() {
    let server = Server::new(Mode::FailSync).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), true);
    let mut observer = settings.clone();
    observer.unlocked = None;
    let app = opentui::testing::TestApp::new(60, 20);
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest { attempt: 3, settings, method: AuthMethod::Restore },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    drain(&supervisor).await;
    assert_eq!(server.refreshes.load(Ordering::SeqCst), 1);
    assert!(observer.sqlite_dir.exists());
    drop(task);
    assert_saved_and_released(observer);
}

#[tokio::test]
async fn cancelled_fresh_login_revokes_only_its_unregistered_session() {
    let server = Server::new(Mode::HoldLogin).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), false);
    let profile = settings.session_json.parent().unwrap().to_owned();
    let app = opentui::testing::TestApp::new(60, 20);
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest {
            attempt: 4,
            settings,
            method: AuthMethod::Password(Zeroizing::new("synthetic-password".into())),
        },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    server.wait_started().await;
    drop(task);
    server.release.add_permits(1);
    drain(&supervisor).await;
    assert_eq!(server.logouts.load(Ordering::SeqCst), 1);
    assert!(!profile.exists(), "cancelled fresh authentication must not create a vault or profile");
}

#[tokio::test]
async fn cancelled_fresh_login_for_an_existing_profile_does_not_revoke_its_device() {
    let server = Server::new(Mode::HoldLogin).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), false);
    let profile = settings.session_json.parent().unwrap().to_owned();
    std::fs::create_dir_all(&profile).unwrap();
    settings
        .write_saved_device(matrix_sdk::ruma::device_id!("SUPERVISION"), None)
        .unwrap();
    let device_before = std::fs::read(&settings.device_json).unwrap();
    let app = opentui::testing::TestApp::new(60, 20);
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest {
            attempt: 5,
            settings: settings.clone(),
            method: AuthMethod::Password(Zeroizing::new("synthetic-password".into())),
        },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    server.wait_started().await;
    drop(task);
    server.release.add_permits(1);
    drain(&supervisor).await;
    assert_eq!(server.logouts.load(Ordering::SeqCst), 0, "a reused device is not disposable");
    assert_eq!(std::fs::read(&settings.device_json).unwrap(), device_before);
    assert!(!settings.session_json.exists());
}

#[tokio::test]
async fn a_fresh_different_device_cannot_replace_an_existing_profiles_credentials() {
    let server = Server::new(Mode::DifferentDevice).await;
    let directory = tempfile::tempdir().unwrap();
    let settings = server.settings(directory.path(), true);
    let old = settings.read_session(&settings.session_json).unwrap();
    settings.write_saved_device(old.device_id(), None).unwrap();
    let client = crate::worker::try_create_client(&settings).await.unwrap();
    client.restore_session(old.clone()).await.unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    drop(client);
    let original = std::fs::read(&settings.session_json).unwrap();
    let saved_device = std::fs::read(&settings.device_json).unwrap();
    let app = opentui::testing::TestApp::new(60, 20);
    let supervisor = SessionSupervisor::default();
    let connected = Arc::new(AtomicBool::new(false));
    let seen = connected.clone();
    app.on_message(move |_, message: &AuthMessage| {
        if matches!(message.event, AuthEvent::Connected(_)) {
            seen.store(true, Ordering::SeqCst);
        }
    });
    let task = start(
        AuthRequest {
            attempt: 6,
            settings: settings.clone(),
            method: AuthMethod::Password(Zeroizing::new("synthetic-password".into())),
        },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    drain(&supervisor).await;
    app.advance(Duration::ZERO);
    drop(task);
    assert!(!connected.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(&settings.session_json).unwrap(), original);
    assert_eq!(std::fs::read(&settings.device_json).unwrap(), saved_device);
    // The encrypted store must still accept the original device after rejecting the new one.
    let client = crate::worker::try_create_client(&settings).await.unwrap();
    client.restore_session(old).await.unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
}

#[tokio::test]
async fn cancelled_device_reconciliation_keeps_bound_credentials_for_restore_retry() {
    let server = Server::new(Mode::HoldKeysQuery).await;
    let directory = tempfile::tempdir().unwrap();
    let mut settings = server.settings(directory.path(), false);
    settings.unlocked = Some(
        secrets::unlock(
            settings.secret_context().unwrap(),
            UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())),
        )
        .unwrap(),
    );
    let mut observer = settings.clone();
    observer.unlocked = None;
    let app = opentui::testing::TestApp::new(60, 20);
    let connected = Arc::new(AtomicBool::new(false));
    let seen = connected.clone();
    app.on_message(move |_, message: &AuthMessage| {
        if matches!(message.event, AuthEvent::Connected(_)) {
            seen.store(true, Ordering::SeqCst);
        }
    });
    let supervisor = SessionSupervisor::default();
    let task = start(
        AuthRequest {
            attempt: 7,
            settings,
            method: AuthMethod::Password(Zeroizing::new("synthetic-password".into())),
        },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    server.wait_started().await; // Password login.
    server.wait_started().await; // Persistent-client key query held in flight.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !observer.session_json.is_file() || observer.read_saved_device().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("binding the persistent store must save credentials before key reconciliation");
    assert!(observer.sqlite_dir.exists());
    drop(task);
    server.release.add_permits(100);
    drain(&supervisor).await;
    app.advance(Duration::ZERO);
    assert!(!connected.load(Ordering::SeqCst));
    assert_eq!(server.logouts.load(Ordering::SeqCst), 0);
    observer.unlocked = Some(
        secrets::unlock(
            observer.secret_context().unwrap(),
            UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())),
        )
        .unwrap(),
    );
    let session = observer.read_session(&observer.session_json).unwrap();
    assert_eq!(session.device_id().as_str(), "SUPERVISION");
    assert_eq!(observer.read_saved_device().unwrap().device_id(), session.device_id());
    let client = crate::worker::try_create_client(&observer).await.unwrap();
    client.restore_session(session).await.unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    let identity = client
        .encryption()
        .get_own_device()
        .await
        .unwrap()
        .unwrap()
        .as_device_keys()
        .clone();
    drop(client);
    let task = start(
        AuthRequest {
            attempt: 8,
            settings: observer,
            method: AuthMethod::Restore,
        },
        app.proxy(),
        supervisor.clone(),
    )
    .unwrap();
    drain(&supervisor).await;
    app.advance(Duration::ZERO);
    assert!(connected.load(Ordering::SeqCst), "retry must restore the already-bound device");
    assert_eq!(identity.device_id.as_str(), "SUPERVISION");
    let published = server.device_keys.lock().unwrap().clone().unwrap();
    assert_eq!(published["keys"], serde_json::to_value(&identity).unwrap()["keys"]);
    assert_eq!(published["device_id"], "SUPERVISION");
    drop(task);
}

#[test]
fn persistence_recovery_clears_its_own_status_without_overwriting_a_newer_notice() {
    let app = opentui::testing::TestApp::new(100, 30);
    let ui = crate::frontend::ui::ClientUi::build(&app, "@user:example.com", None, true);
    let message = "Retrying credential storage";
    ui.persistence_status(&app, Some(message), None);
    assert!(app.render().text().contains(message));
    ui.persistence_status(&app, None, Some(message));
    assert!(!app.render().text().contains(message));
    ui.persistence_status(&app, Some(message), None);
    ui.receive(&app, crate::frontend::model::BackendEvent::Notice("A newer notice".into()));
    ui.persistence_status(&app, None, Some(message));
    assert!(app.render().text().contains("A newer notice"));
}
