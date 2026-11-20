//! Cancellable, asynchronous authentication for the native sign-in widgets.
//! Passwords and callback tokens are never formatted, logged, or stored by this module.
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use matrix_sdk::AuthApi;
use matrix_sdk::utils::local_server::LocalServerBuilder;
use opentui::app::{AppProxy, ProxyError};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::prelude::{ApplicationSettings, AsyncProgramStore, Client, Url};
use crate::secrets::{self, SecretContext, UnlockInput};
use crate::worker::{ClientWorker, WorkerGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockPromptKind {
    CreatePassphrase,
    UnlockPassphrase,
    KeyringUnavailable { can_create_passphrase: bool },
}

#[derive(Clone)]
pub struct UnlockPrompt {
    pub kind: UnlockPromptKind,
    pub error: Option<String>,
}

pub enum AuthMethod {
    Password(Zeroizing<String>),
    Sso,
    OAuth,
    Restore,
}

pub struct AuthRequest {
    pub attempt: u64,
    pub settings: ApplicationSettings,
    pub method: AuthMethod,
}

/// Keep this value alive throughout chat. Its last clone stopping cancels the account's worker.
#[derive(Clone)]
pub struct Connection {
    pub settings: ApplicationSettings,
    pub store: AsyncProgramStore,
    _worker: Arc<WorkerGuard>,
}

#[derive(Clone)]
pub enum AuthEvent {
    Progress(String),
    BrowserUrl(String),
    Unlock(UnlockPrompt),
    Removed(Result<(), String>),
    Connected(Arc<std::sync::Mutex<Option<Connection>>>),
    Error(String),
}

#[derive(Clone)]
pub struct AuthMessage {
    pub attempt: u64,
    pub event: AuthEvent,
}

struct Publisher {
    proxy: AppProxy,
    attempt: u64,
}

pub struct AuthTask {
    task: JoinHandle<()>,
    redirects: mpsc::UnboundedSender<String>,
    unlocks: mpsc::UnboundedSender<UnlockInput>,
}

impl AuthTask {
    pub fn unlock(&self, input: UnlockInput) -> Result<(), String> {
        self.unlocks
            .send(input)
            .map_err(|_| "This sign-in attempt is no longer active.".into())
    }

    pub fn redirect(&self, url: String) -> Result<(), String> {
        crate::oauth::parse_native_redirect(&url)?;
        self.redirects
            .send(url)
            .map_err(|_| "This sign-in attempt is no longer active.".into())
    }
}

impl Drop for AuthTask {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn start(request: AuthRequest, proxy: AppProxy) -> AuthTask {
    let (redirects, mut redirect_rx) = mpsc::unbounded_channel();
    let (unlocks, mut unlock_rx) = mpsc::unbounded_channel();
    let proxy = Publisher { proxy, attempt: request.attempt };
    let task = tokio::spawn(async move {
        let result = std::panic::AssertUnwindSafe(connect(
            request,
            &proxy,
            &mut redirect_rx,
            &mut unlock_rx,
        ))
        .catch_unwind()
        .await;
        let event = match result {
            Ok(Ok(connection)) => {
                AuthEvent::Connected(Arc::new(std::sync::Mutex::new(Some(connection))))
            },
            Ok(Err(error)) => AuthEvent::Error(error),
            // Never include panic payloads: third-party errors can contain request data.
            Err(_) => AuthEvent::Error("Sign-in failed unexpectedly. Please try again.".into()),
        };
        deliver(&proxy, event).await;
    });
    AuthTask { task, redirects, unlocks }
}

pub fn start_removal(attempt: u64, mut settings: ApplicationSettings, proxy: AppProxy) -> AuthTask {
    let (redirects, _redirect_rx) = mpsc::unbounded_channel();
    let (unlocks, mut unlock_rx) = mpsc::unbounded_channel();
    let publisher = Publisher { proxy, attempt };
    let task = tokio::spawn(async move {
        let result = std::panic::AssertUnwindSafe(async {
            if settings.has_saved_session() {
                let client = crate::worker::try_create_auth_client(&settings).await?;
                unlock_account(&mut settings, &client, &publisher, &mut unlock_rx).await?;
            }
            revoke_saved_session(&settings).await
        })
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Err("Account removal failed unexpectedly. Please try again.".into()));
        deliver(&publisher, AuthEvent::Removed(result)).await;
    });
    AuthTask { task, redirects, unlocks }
}

async fn deliver(proxy: &Publisher, event: AuthEvent) -> bool {
    loop {
        match proxy
            .proxy
            .send(AuthMessage { attempt: proxy.attempt, event: event.clone() })
        {
            Ok(()) => return true,
            Err(ProxyError::Closed) => return false,
            Err(ProxyError::Full) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

async fn progress(proxy: &Publisher, message: &str) -> Result<(), String> {
    if deliver(proxy, AuthEvent::Progress(message.into())).await {
        Ok(())
    } else {
        Err("Sign-in cancelled.".into())
    }
}

async fn browser(proxy: &Publisher, url: String) {
    if !deliver(proxy, AuthEvent::BrowserUrl(url.clone())).await {
        return;
    }
    match tokio::task::spawn_blocking(move || open::that_detached(url)).await {
        Ok(Ok(())) => {},
        _ => {
            deliver(proxy, AuthEvent::Progress("Could not open a browser automatically. Use the browser link, then paste its redirect if needed.".into())).await;
        },
    }
}

async fn connect(
    request: AuthRequest,
    proxy: &Publisher,
    redirects: &mut mpsc::UnboundedReceiver<String>,
    unlocks: &mut mpsc::UnboundedReceiver<UnlockInput>,
) -> Result<Connection, String> {
    let AuthRequest { mut settings, method, .. } = request;
    progress(proxy, "Connecting to your homeserver…").await?;
    let client = crate::worker::try_create_auth_client(&settings).await?;
    let restored = matches!(&method, AuthMethod::Restore);
    match method {
        AuthMethod::Password(password) => {
            progress(proxy, "Signing in…").await?;
            password_login(&client, &settings, password).await?;
        },
        AuthMethod::Sso => {
            progress(proxy, "Preparing browser sign-in…").await?;
            sso_login(&client, &settings, proxy, redirects).await?;
        },
        AuthMethod::OAuth => {
            progress(proxy, "Preparing OAuth sign-in…").await?;
            crate::oauth::oauth_login_native(
                client.clone(),
                &settings.user_id,
                settings.read_saved_device(),
                redirects,
                |url| browser(proxy, url),
            )
            .await?;
        },
        AuthMethod::Restore => {
            unlock_account(&mut settings, &client, proxy, unlocks).await?;
            progress(proxy, "Restoring your saved session…").await?;
            if !settings.session_json.is_file() {
                return Err("No saved session was found. Choose a sign-in method.".into());
            }
            let session = settings
                .read_session(&settings.session_json)
                .map_err(|error| error.to_string())?;
            client.restore_session(session).await.map_err(|_| {
                "Could not restore the saved session. Sign in again if it has expired.".to_owned()
            })?;
        },
    }
    let user = client
        .whoami()
        .await
        .map_err(|_| {
            if restored {
                "The saved session could not be restored. Check your connection or sign in again."
                    .to_owned()
            } else {
                "Could not confirm the signed-in account. Check your connection and try again."
                    .to_owned()
            }
        })?
        .user_id;
    ensure_identity(&settings, &user)?;
    let session = client.session().ok_or("The homeserver did not create a session.")?;
    // Fresh credentials are confirmed on an in-memory client before creating a vault
    // or opening this profile's persistent SDK stores.
    unlock_account(&mut settings, &client, proxy, unlocks).await?;
    prepare_directories(&settings)?;
    settings.profile.url = Some(client.homeserver());
    drop(client);
    let client = crate::worker::try_create_client(&settings).await?;
    client.restore_session(session).await.map_err(|_| {
        "Could not open the authenticated account with its existing encryption store.".to_owned()
    })?;
    save_session(&client, &settings)?;
    progress(proxy, "Loading rooms and encrypted messages…").await?;
    let (store, worker) = ClientWorker::spawn_authenticated(client, settings.clone())
        .await
        .map_err(|error| error.to_string())?;
    Ok(Connection { settings, store, _worker: Arc::new(worker) })
}

async fn inspect_vault(context: SecretContext) -> Result<Option<secrets::VaultInfo>, String> {
    tokio::task::spawn_blocking(move || secrets::inspect(&context))
        .await
        .map_err(|_| "Could not inspect this account's secure storage.".to_owned())?
        .map_err(|error| error.to_string())
}

/// Prompt/retry over a separate channel; OS keychain and KDF work never block the TUI.
async fn unlock_account(
    settings: &mut ApplicationSettings,
    client: &Client,
    proxy: &Publisher,
    replies: &mut mpsc::UnboundedReceiver<UnlockInput>,
) -> Result<(), String> {
    if settings.unlocked.is_some() {
        return Ok(());
    }
    settings.profile.url = Some(client.homeserver());
    let context = settings.secret_context()?;
    let mut info = inspect_vault(context.clone()).await?;
    let mut provider = info
        .as_ref()
        .map(|info| info.provider)
        .unwrap_or(settings.tunables.security.provider);
    let mut next = match provider {
        crate::config::SecretProvider::Keyring => Some(UnlockInput::Keyring),
        crate::config::SecretProvider::Passphrase => None,
    };
    let mut error = None;
    loop {
        if let Some(input) = next.take() {
            progress(proxy, "Unlocking secure account storage…").await?;
            if info.is_none() && matches!(&input, UnlockInput::Passphrase(_)) {
                provider = crate::config::SecretProvider::Passphrase;
            }
            let attempt_context = context.clone();
            let result =
                tokio::task::spawn_blocking(move || secrets::unlock(attempt_context, input))
                    .await
                    .map_err(|_| "Could not unlock secure account storage.".to_owned())?;
            match result {
                Ok(account) => {
                    settings.unlocked = Some(account);
                    return Ok(());
                },
                Err(failure) => {
                    error = Some(failure.to_string());
                    // Another process may have created a vault since the first inspection.
                    info = inspect_vault(context.clone()).await?;
                },
            }
        }
        let current_provider = info.as_ref().map(|info| info.provider).unwrap_or(provider);
        let kind = match current_provider {
            crate::config::SecretProvider::Passphrase if info.is_none() => {
                UnlockPromptKind::CreatePassphrase
            },
            crate::config::SecretProvider::Passphrase => UnlockPromptKind::UnlockPassphrase,
            crate::config::SecretProvider::Keyring => {
                UnlockPromptKind::KeyringUnavailable { can_create_passphrase: info.is_none() }
            },
        };
        if !deliver(proxy, AuthEvent::Unlock(UnlockPrompt { kind, error: error.take() })).await {
            return Err("Sign-in cancelled.".into());
        }
        next = Some(replies.recv().await.ok_or("Unlock cancelled.")?);
    }
}

fn ensure_identity(
    settings: &ApplicationSettings,
    actual: &matrix_sdk::ruma::UserId,
) -> Result<(), String> {
    if actual == settings.user_id {
        Ok(())
    } else {
        Err(format!(
            "The browser signed in as {actual}; this account is {}. Sign out in the browser or add that user as a separate account.",
            settings.user_id
        ))
    }
}

fn prepare_directories(settings: &ApplicationSettings) -> Result<(), String> {
    for directory in [&settings.sqlite_dir, &settings.sqlite_cache_dir] {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    if let Some(directory) = settings.session_json.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn password_login(
    client: &Client,
    settings: &ApplicationSettings,
    password: Zeroizing<String>,
) -> Result<(), String> {
    let mut login = client
        .matrix_auth()
        .login_username(&settings.user_id, password.as_str())
        .initial_device_display_name("ode — terminal Matrix client");
    if let Some(device) = settings.read_saved_device() {
        login = login.device_id(device.device_id().as_str());
    }
    login.send().await.map_err(|_| {
        "Could not sign in. Check your Matrix ID, password, and homeserver.".to_owned()
    })?;
    Ok(())
}

async fn sso_login(
    client: &Client,
    settings: &ApplicationSettings,
    proxy: &Publisher,
    redirects: &mut mpsc::UnboundedReceiver<String>,
) -> Result<(), String> {
    let (redirect_uri, listener) = LocalServerBuilder::new()
        .spawn()
        .await
        .map_err(|error| error.to_string())?;
    let url = client
        .matrix_auth()
        .get_sso_login_url(redirect_uri.as_str(), None)
        .await
        .map_err(|error| error.to_string())?;
    browser(proxy, url).await;
    let response = crate::oauth::wait_native_redirect(listener, redirects).await?;
    let query = response.query().ok_or("The redirect did not contain a login token.")?;
    let token = Zeroizing::new(
        Url::parse(&format!("http://localhost/?{query}"))
            .map_err(|_| "The redirect query is invalid.")?
            .query_pairs()
            .find(|(name, _)| name == "loginToken")
            .map(|(_, token)| token.into_owned())
            .filter(|token| !token.is_empty())
            .ok_or("The redirect did not contain a login token.")?,
    );
    let mut login = client
        .matrix_auth()
        .login_token(token.as_str())
        .initial_device_display_name("ode — terminal Matrix client");
    if let Some(device) = settings.read_saved_device() {
        login = login.device_id(device.device_id().as_str());
    }
    login
        .send()
        .await
        .map_err(|_| "Browser sign-in failed. Please try again.".to_owned())?;
    Ok(())
}

fn save_session(client: &Client, settings: &ApplicationSettings) -> Result<(), String> {
    let result = match client.auth_api().ok_or("The homeserver did not create a session.")? {
        AuthApi::Matrix(matrix) => {
            settings.write_session(matrix.session().ok_or("The password session is incomplete.")?)
        },
        AuthApi::OAuth(oauth) => {
            settings.write_session(oauth.full_session().ok_or("The OAuth session is incomplete.")?)
        },
        _ => return Err("The server selected an unsupported sign-in method.".into()),
    }
    .map_err(|error| error.to_string());
    result?;
    if let Some(device) = client.device_id() {
        settings
            .write_saved_device(device, client.oauth().client_id().cloned())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Revoke an inactive saved account's current-device session without opening its crypto stores.
/// Active accounts must use their existing worker's logout so token persistence is serialized.
pub(super) async fn revoke_saved_session(settings: &ApplicationSettings) -> Result<(), String> {
    const FAILED: &str = "Could not sign out this account. Check your connection and try again.";
    let path = &settings.session_json;
    let Some(original) = read_token_file(path).map_err(|_| FAILED.to_owned())? else {
        return Ok(());
    };
    let session = settings.read_session(path).map_err(|_| FAILED)?;
    let session: matrix_sdk::AuthSession = session.into();
    if session.meta().user_id != settings.user_id {
        return Err("A saved session belongs to another user. This account was not changed.".into());
    }
    let device = session.meta().device_id.clone();
    let client_id = match &session {
        matrix_sdk::AuthSession::OAuth(session) => Some(session.client_id.clone()),
        _ => None,
    };
    let client = crate::worker::try_create_auth_client(settings).await.map_err(|_| FAILED)?;
    client.restore_session(session).await.map_err(|_| FAILED)?;
    let already_revoked = match client.whoami().await {
        Ok(identity) => {
            if identity.user_id != settings.user_id {
                return Err(
                    "The server returned another user. This account was not changed.".into()
                );
            }
            false
        },
        Err(error)
            if matches!(
                error.client_api_error_kind(),
                Some(matrix_sdk::ruma::api::error::ErrorKind::UnknownToken { .. })
            ) =>
        {
            true
        },
        // SDK refresh failures follow an M_UNKNOWN_TOKEN response. OAuth revocation can
        // still succeed for an expired access token; require that confirmation before cleanup.
        Err(matrix_sdk::HttpError::RefreshToken(_)) => false,
        Err(_) => return Err(FAILED.into()),
    };
    if !already_revoked {
        match client.logout().await {
            Ok(()) => {},
            Err(error)
                if matches!(
                    error.client_api_error_kind(),
                    Some(matrix_sdk::ruma::api::error::ErrorKind::UnknownToken { .. })
                ) => {},
            Err(_) => return Err(FAILED.into()),
        }
    }
    // Refuse cleanup if another sign-in/refresh has already replaced the saved token.
    let current = read_token_file(path).map_err(|_| FAILED)?;
    if current.as_deref().map(Vec::as_slice) != Some(original.as_slice()) {
        return Err(
            "The saved session changed while signing out. Try removing the account again.".into()
        );
    }
    settings.write_saved_device(&device, client_id).map_err(|_| FAILED)?;
    settings.clear_session().map_err(|_| FAILED)?;
    Ok(())
}

fn read_token_file(
    path: &std::path::Path,
) -> Result<Option<Zeroizing<Vec<u8>>>, secrets::SecretError> {
    secrets::session_snapshot(path)
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::api::MatrixVersion;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    struct MatrixServer {
        url: String,
        task: JoinHandle<()>,
        logins: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl Drop for MatrixServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn matrix_server() -> MatrixServer {
        matrix_server_with(RemovalReply::Success).await
    }

    #[derive(Clone, Copy)]
    enum RemovalReply {
        Success,
        Expired,
        Denied,
        WrongUser,
    }

    async fn matrix_server_with(removal: RemovalReply) -> MatrixServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let logins = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = logins.clone();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            'connections: while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                let (header_end, length) = loop {
                    let count = stream.read(&mut chunk).await.unwrap_or(0);
                    if count == 0 {
                        continue 'connections;
                    }
                    request.extend_from_slice(&chunk[..count]);
                    if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|length| length.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (end + 4, length);
                    }
                };
                while request.len() < header_end + length {
                    let count = stream.read(&mut chunk).await.unwrap_or(0);
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..count]);
                }
                let first = String::from_utf8_lossy(&request[..header_end]);
                recorded.lock().unwrap().push(first.lines().next().unwrap().to_owned());
                let mut status = "200 OK";
                let body = if first.starts_with("POST /_matrix/client/v3/login ") {
                    captured.lock().unwrap().push(
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap(),
                    );
                    r#"{"user_id":"@user:example.com","device_id":"TESTDEVICE","access_token":"fixture-access-token"}"#
                } else if first.contains("/account/whoami ") {
                    match removal {
                        RemovalReply::Expired => {
                            status = "401 Unauthorized";
                            r#"{"errcode":"M_UNKNOWN_TOKEN","error":"fixture expired"}"#
                        },
                        RemovalReply::WrongUser => {
                            r#"{"user_id":"@other:example.com","device_id":"TESTDEVICE"}"#
                        },
                        _ => r#"{"user_id":"@user:example.com","device_id":"TESTDEVICE"}"#,
                    }
                } else if first.contains("/logout ") && matches!(removal, RemovalReply::Denied) {
                    status = "403 Forbidden";
                    r#"{"errcode":"M_FORBIDDEN","error":"fixture denied"}"#
                } else if first.contains("/versions ") {
                    r#"{"versions":["v1.11"]}"#
                } else if first.starts_with("GET /_matrix/client/v3/sync?") {
                    r#"{"next_batch":"auth-fixture","rooms":{"join":{}},"account_data":{"events":[]},"to_device":{"events":[]},"device_lists":{"changed":[],"left":[]},"device_one_time_keys_count":{"signed_curve25519":50}}"#
                } else if first.contains("/keys/upload ") {
                    r#"{"one_time_key_counts":{"signed_curve25519":50}}"#
                } else if first.contains("/keys/query ") {
                    r#"{"device_keys":{},"failures":{}}"#
                } else if first.contains("/filter ") {
                    r#"{"filter_id":"0"}"#
                } else if first.starts_with("GET ") &&
                    (first.contains("/account_data/") || first.contains("/room_keys/version"))
                {
                    status = "404 Not Found";
                    r#"{"errcode":"M_NOT_FOUND","error":"No synthetic account data"}"#
                } else {
                    r#"{}"#
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        MatrixServer { url, task, logins, requests }
    }

    async fn test_client(server: &MatrixServer) -> Client {
        Client::builder()
            .homeserver_url(&server.url)
            .server_versions([MatrixVersion::V1_11])
            .disable_ssl_verification()
            .build()
            .await
            .unwrap()
    }

    fn unlock_fixture(settings: &mut ApplicationSettings, server: &MatrixServer) {
        settings.profile.url = Some(Url::parse(&server.url).unwrap());
        settings.tunables.security.provider = crate::config::SecretProvider::Passphrase;
        settings.unlocked = Some(
            secrets::unlock(
                SecretContext {
                    directory: settings.session_json.parent().unwrap().to_owned(),
                    user_id: settings.user_id.to_string(),
                    homeserver: Url::parse(&server.url).unwrap().to_string(),
                },
                UnlockInput::Passphrase(Zeroizing::new("fixture-local-storage-passphrase".into())),
            )
            .unwrap(),
        );
    }

    #[tokio::test]
    async fn passphrase_unlock_waits_for_ui_and_reuses_the_persisted_provider_on_retry() {
        let server = matrix_server().await;
        let client = test_client(&server).await;
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("profile");
        let mut settings = crate::tests::mock_settings();
        settings.unlocked = None;
        settings.session_json = profile.join("session.json");
        settings.tunables.security.provider = crate::config::SecretProvider::Passphrase;
        let app = opentui::testing::TestApp::new(50, 12);
        let publisher = Publisher { proxy: app.proxy(), attempt: 10 };
        let (replies, mut receiver) = mpsc::unbounded_channel();
        let mut pending =
            Box::pin(unlock_account(&mut settings, &client, &publisher, &mut receiver));
        assert!(
            tokio::time::timeout(Duration::from_millis(40), &mut pending)
                .await
                .is_err()
        );
        assert!(!profile.exists(), "asking for a passphrase must not create a vault");
        replies
            .send(UnlockInput::Passphrase(Zeroizing::new(
                "fixture-local-storage-passphrase".into(),
            )))
            .unwrap();
        pending.await.unwrap();
        assert!(profile.join("vault.json").is_file());
        settings.unlocked.take();
        // The manifest wins over the default keychain setting. A wrong passphrase retries
        // through the UI channel without contacting the keychain or replacing the vault.
        settings.tunables.security.provider = crate::config::SecretProvider::Keyring;
        let before = std::fs::read(profile.join("vault.json")).unwrap();
        let (replies, mut receiver) = mpsc::unbounded_channel();
        replies
            .send(UnlockInput::Passphrase(Zeroizing::new(
                "an-incorrect-synthetic-passphrase".into(),
            )))
            .unwrap();
        replies
            .send(UnlockInput::Passphrase(Zeroizing::new(
                "fixture-local-storage-passphrase".into(),
            )))
            .unwrap();
        unlock_account(&mut settings, &client, &publisher, &mut receiver)
            .await
            .unwrap();
        assert_eq!(std::fs::read(profile.join("vault.json")).unwrap(), before);
        assert!(settings.unlocked.is_some());
        assert!(server.logins.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancelling_a_passphrase_prompt_creates_no_vault_or_session() {
        let server = matrix_server().await;
        let client = test_client(&server).await;
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("profile");
        let mut settings = crate::tests::mock_settings();
        settings.unlocked = None;
        settings.session_json = profile.join("session.json");
        settings.tunables.security.provider = crate::config::SecretProvider::Passphrase;
        let app = opentui::testing::TestApp::new(50, 12);
        let publisher = Publisher { proxy: app.proxy(), attempt: 11 };
        let (replies, mut receiver) = mpsc::unbounded_channel();
        drop(replies);
        assert!(
            unlock_account(&mut settings, &client, &publisher, &mut receiver)
                .await
                .is_err()
        );
        assert!(!profile.exists());
        assert!(settings.unlocked.is_none());
    }

    #[tokio::test]
    async fn password_sign_in_saves_only_session_and_restores_without_the_password() {
        let server = matrix_server().await;
        let client = test_client(&server).await;
        let mut settings = crate::tests::mock_settings();
        let directory = std::env::temp_dir().join(format!(
            "ode-auth-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        settings.session_json = directory.join("session.json");
        settings.device_json = directory.join("device.json");
        password_login(&client, &settings, Zeroizing::new("fixture-password-never-saved".into()))
            .await
            .unwrap();
        unlock_fixture(&mut settings, &server);
        save_session(&client, &settings).unwrap();
        let saved = std::fs::read_to_string(&settings.session_json).unwrap();
        assert!(!saved.contains("fixture-password-never-saved"));
        assert!(!saved.contains("fixture-access-token"));
        let restored = test_client(&server).await;
        let session = settings.read_session(&settings.session_json).unwrap();
        restored.restore_session(session).await.unwrap();
        assert_eq!(restored.whoami().await.unwrap().user_id, settings.user_id);
        let logins = server.logins.lock().unwrap();
        assert_eq!(logins.len(), 1, "restoring a session must not perform another password login");
        assert_eq!(logins[0]["type"], "m.login.password");
        assert_eq!(logins[0]["identifier"]["user"], "@user:example.com");
        drop(logins);
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[tokio::test]
    async fn another_browser_identity_is_rejected_before_profile_files_are_opened() {
        let server = matrix_server().await;
        let mut settings = crate::tests::mock_settings();
        settings.user_id = "@other:example.com".try_into().unwrap();
        settings.profile.user_id = Some(settings.user_id.clone());
        settings.profile.url = Some(Url::parse(&server.url).unwrap());
        let directory = std::env::temp_dir().join(format!(
            "ode-auth-isolation-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        settings.sqlite_dir = directory.join("sqlite");
        settings.sqlite_cache_dir = directory.join("cache");
        settings.session_json = directory.join("session.json");
        let app = opentui::testing::TestApp::new(40, 8);
        let publisher = Publisher { proxy: app.proxy(), attempt: 7 };
        let (_tx, mut rx) = mpsc::unbounded_channel();
        let (_unlock_tx, mut unlock_rx) = mpsc::unbounded_channel();
        let result = connect(
            AuthRequest {
                attempt: 7,
                settings,
                method: AuthMethod::Password(Zeroizing::new("fixture-password".into())),
            },
            &publisher,
            &mut rx,
            &mut unlock_rx,
        )
        .await;
        let error = match result {
            Ok(_) => panic!("another user's response must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("@user:example.com"));
        assert!(error.contains("@other:example.com"));
        assert!(
            !directory.exists(),
            "rejected identities must not create any selected-profile files"
        );
    }
    fn restore_settings(server: &MatrixServer, directory: &std::path::Path) -> ApplicationSettings {
        let mut settings = crate::tests::mock_settings();
        let profile = directory.join("data/profiles/restore");
        settings.profile_name = "restore".into();
        settings.profile.url = Some(Url::parse(&server.url).unwrap());
        settings.session_json = profile.join("session.json");
        settings.device_json = profile.join("device.json");
        settings.sqlite_dir = profile.join("sqlite");
        settings.sqlite_cache_dir = directory.join("cache/profiles/restore/sqlite");
        settings.unlocked = None;
        settings.tunables.security.provider = crate::config::SecretProvider::Passphrase;
        settings.tunables.request_timeout = 2;
        settings
    }

    fn fixture_session(user_id: matrix_sdk::ruma::OwnedUserId) -> crate::config::Session {
        matrix_sdk::authentication::matrix::MatrixSession {
            meta: matrix_sdk::SessionMeta { user_id, device_id: "TESTDEVICE".into() },
            tokens: matrix_sdk::SessionTokens {
                access_token: "fixture-access-token".into(),
                refresh_token: None,
            },
        }
        .into()
    }

    async fn restore_fixture(
        settings: ApplicationSettings,
        app: &opentui::testing::TestApp,
    ) -> Result<Connection, String> {
        let publisher = Publisher { proxy: app.proxy(), attempt: 20 };
        let (_redirects, mut redirect_rx) = mpsc::unbounded_channel();
        let (unlocks, mut unlock_rx) = mpsc::unbounded_channel();
        unlocks
            .send(UnlockInput::Passphrase(Zeroizing::new(
                "fixture-local-storage-passphrase".into(),
            )))
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(30),
            connect(
                AuthRequest { attempt: 20, settings, method: AuthMethod::Restore },
                &publisher,
                &mut redirect_rx,
                &mut unlock_rx,
            ),
        )
        .await
        .map_err(|_| "Synthetic encrypted restore timed out".to_owned())?
    }

    #[tokio::test]
    async fn plaintext_current_session_is_rejected_unchanged_before_server_access() {
        let server = matrix_server().await;
        let directory = tempfile::tempdir().unwrap();
        let mut settings = restore_settings(&server, directory.path());
        unlock_fixture(&mut settings, &server);
        // Deliberately poison a disposable profile: plaintext is never a supported read path.
        let plaintext = serde_json::to_vec(&fixture_session(settings.user_id.clone())).unwrap();
        std::fs::write(&settings.session_json, &plaintext).unwrap();
        let app = opentui::testing::TestApp::new(50, 12);
        assert!(restore_fixture(settings.clone(), &app).await.is_err());
        assert_eq!(std::fs::read(&settings.session_json).unwrap(), plaintext);
        assert!(!settings.sqlite_dir.exists());
        assert!(!settings.sqlite_cache_dir.exists());
        assert!(server.logins.lock().unwrap().is_empty());
        assert!(
            !server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.contains("/account/whoami "))
        );
    }

    #[tokio::test]
    async fn encrypted_saved_session_restores_without_another_password_login() {
        let server = matrix_server().await;
        let directory = tempfile::tempdir().unwrap();
        let mut settings = restore_settings(&server, directory.path());
        unlock_fixture(&mut settings, &server);
        let expected = fixture_session(settings.user_id.clone());
        settings.write_session(expected.clone()).unwrap();
        settings.unlocked.take();
        let app = opentui::testing::TestApp::new(50, 12);
        let connection = restore_fixture(settings.clone(), &app)
            .await
            .unwrap_or_else(|error| panic!("encrypted restore failed: {error}"));
        let encrypted = std::fs::read(&settings.session_json).unwrap();
        assert!(
            !encrypted
                .windows(b"fixture-access-token".len())
                .any(|bytes| bytes == b"fixture-access-token")
        );
        let envelope: serde_json::Value = serde_json::from_slice(&encrypted).unwrap();
        assert_eq!(envelope["format"], "ode-session");
        assert!(envelope.get("access_token").is_none());
        assert_eq!(connection.settings.read_session(&settings.session_json).unwrap(), expected);
        assert!(settings.sqlite_dir.is_dir());
        assert!(settings.sqlite_cache_dir.is_dir());
        assert!(
            server.logins.lock().unwrap().is_empty(),
            "encrypted restore must reuse the saved session"
        );
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.contains("/account/whoami "))
        );
        drop(connection);
        tokio::task::yield_now().await;
    }

    #[tokio::test]
    async fn corrupted_encrypted_session_is_not_replaced_or_reauthenticated() {
        let server = matrix_server().await;
        let directory = tempfile::tempdir().unwrap();
        let mut settings = restore_settings(&server, directory.path());
        unlock_fixture(&mut settings, &server);
        settings.write_session(fixture_session(settings.user_id.clone())).unwrap();
        let mut damaged: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&settings.session_json).unwrap()).unwrap();
        damaged["sealed"]["ciphertext"][0] =
            ((damaged["sealed"]["ciphertext"][0].as_u64().unwrap() + 1) % 256).into();
        let damaged = serde_json::to_vec(&damaged).unwrap();
        std::fs::write(&settings.session_json, &damaged).unwrap();
        let app = opentui::testing::TestApp::new(50, 12);
        assert!(restore_fixture(settings.clone(), &app).await.is_err());
        assert_eq!(std::fs::read(&settings.session_json).unwrap(), damaged);
        assert!(!settings.sqlite_dir.exists());
        assert!(
            !server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.contains("/account/whoami "))
        );
        assert!(server.logins.lock().unwrap().is_empty());
    }

    fn removal_settings(server: &MatrixServer) -> (ApplicationSettings, std::path::PathBuf) {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::ruma::owned_device_id;
        use matrix_sdk::{SessionMeta, SessionTokens};
        let mut settings = crate::tests::mock_settings();
        let directory = std::env::temp_dir().join(format!(
            "ode-remove-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        settings.profile.url = Some(Url::parse(&server.url).unwrap());
        settings.session_json = directory.join("session.json");
        settings.device_json = directory.join("device.json");
        settings.sqlite_dir = directory.join("sqlite");
        settings.sqlite_cache_dir = directory.join("cache");
        unlock_fixture(&mut settings, server);
        settings
            .write_session(MatrixSession {
                meta: SessionMeta {
                    user_id: settings.user_id.clone(),
                    device_id: owned_device_id!("TESTDEVICE"),
                },
                tokens: SessionTokens {
                    access_token: "fixture-access-token".into(),
                    refresh_token: None,
                },
            })
            .unwrap();
        (settings, directory)
    }

    #[tokio::test]
    async fn removing_an_inactive_account_revokes_its_session_without_opening_crypto_stores() {
        let server = matrix_server_with(RemovalReply::Success).await;
        let (settings, directory) = removal_settings(&server);
        revoke_saved_session(&settings).await.unwrap();
        assert!(!settings.session_json.exists());
        assert!(!settings.sqlite_dir.exists());
        assert!(!settings.sqlite_cache_dir.exists());
        assert_eq!(settings.read_saved_device().unwrap().device_id().as_str(), "TESTDEVICE");
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.iter().filter(|request| request.contains("/logout ")).count(), 1);
        assert!(
            !requests
                .iter()
                .any(|request| request.starts_with("POST ") && request.contains("/login "))
        );
        drop(requests);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn an_already_revoked_inactive_session_is_removed_locally() {
        let server = matrix_server_with(RemovalReply::Expired).await;
        let (settings, directory) = removal_settings(&server);
        revoke_saved_session(&settings).await.unwrap();
        assert!(!settings.session_json.exists());
        assert!(!settings.sqlite_dir.exists());
        assert!(
            !server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.contains("/logout "))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn failed_inactive_revocation_preserves_session_files_for_retry() {
        let server = matrix_server_with(RemovalReply::Denied).await;
        let (settings, directory) = removal_settings(&server);
        let before = std::fs::read(&settings.session_json).unwrap();
        let error = revoke_saved_session(&settings).await.unwrap_err();
        assert!(!error.contains("fixture-access-token"));
        assert_eq!(std::fs::read(&settings.session_json).unwrap(), before);
        assert!(!settings.sqlite_dir.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn inactive_removal_checks_server_identity_before_revocation() {
        let server = matrix_server_with(RemovalReply::WrongUser).await;
        let (settings, directory) = removal_settings(&server);
        assert!(revoke_saved_session(&settings).await.is_err());
        assert!(settings.session_json.exists());
        assert!(!settings.sqlite_dir.exists());
        assert!(
            !server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.contains("/logout "))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn inactive_removal_rejects_another_users_saved_token_before_contacting_the_server() {
        let server = matrix_server().await;
        let (mut settings, directory) = removal_settings(&server);
        settings.user_id = "@other:example.com".try_into().unwrap();
        assert!(revoke_saved_session(&settings).await.is_err());
        assert!(settings.session_json.exists());
        assert!(server.requests.lock().unwrap().is_empty());
        assert!(!settings.sqlite_dir.exists());
        settings.user_id = "@user:example.com".try_into().unwrap();
        let original = std::fs::read(&settings.session_json).unwrap();
        let mut other = restore_settings(&server, &directory.join("other-account"));
        other.user_id = "@other:example.com".try_into().unwrap();
        other.profile.user_id = Some(other.user_id.clone());
        unlock_fixture(&mut other, &server);
        other.write_session(fixture_session(other.user_id.clone())).unwrap();
        let foreign = std::fs::read(&other.session_json).unwrap();
        assert_ne!(foreign, original);
        std::fs::write(&settings.session_json, &foreign).unwrap();
        assert!(revoke_saved_session(&settings).await.is_err());
        assert_eq!(std::fs::read(&settings.session_json).unwrap(), foreign);
        assert!(server.requests.lock().unwrap().is_empty());
        assert!(!settings.sqlite_dir.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
