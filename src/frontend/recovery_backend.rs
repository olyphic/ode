//! Existing-key recovery only: this module never creates, rotates, or resets encryption secrets.
use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use matrix_sdk::Client;
use matrix_sdk::encryption::recovery::RecoveryState;
use opentui::app::AppProxy;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};

use super::backend::deliver;
use super::model::{BackendEvent, RecoveryKey, RecoveryStatus};

const INITIALIZATION_TIMEOUT: Duration = Duration::from_secs(8);
const STATUS_TIMEOUT: Duration = Duration::from_secs(8);
const RECOVER_TIMEOUT: Duration = Duration::from_secs(120);
const CHECK_FAILED: &str =
    "Could not check encryption recovery. Check your connection and try again.";
const RECOVER_FAILED: &str = "Could not recover encryption. Check your recovery key or passphrase and your connection, then try again.";
const RECOVER_INCOMPLETE: &str = "Some encryption secrets are still missing. Try recovery again or verify this session from another device.";

enum Command {
    Check(bool),
    Recover(RecoveryKey),
}

#[derive(Clone, Copy)]
enum Job {
    Check { generation: u64 },
    Recover,
}

enum Outcome {
    Check(RecoveryStatus),
    Recover { status: RecoveryStatus, result: Result<(), String> },
}

/// Owns the recovery actor and every in-flight status/import request for one connected account.
pub(super) struct Service {
    tx: mpsc::UnboundedSender<Command>,
    task: JoinHandle<()>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Service {
    pub(super) fn start(client: Client, proxy: AppProxy) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(15));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut pending = JoinSet::new();
            let mut jobs = HashMap::new();
            let mut generation = 0u64;
            let mut checking = false;
            let mut recovering = false;
            let mut first_check = true;
            let mut last_status = None;
            let mut force_response = false;
            let mut queued_check = false;
            let mut stream_open = true;
            let mut last_sdk_state = client.encryption().recovery().state();
            let mut state_updates = Box::pin(client.encryption().recovery().state_stream());
            loop {
                let command = tokio::select! {
                    _ = async {}, if queued_check && !checking && !recovering => {
                        queued_check = false;
                        Some(Command::Check(false))
                    },
                    _ = interval.tick() => Some(Command::Check(false)),
                    state = state_updates.next(), if stream_open => match state {
                        Some(state) if state != last_sdk_state => {
                            last_sdk_state = state;
                            Some(Command::Check(false))
                        },
                        Some(_) => continue,
                        None => { stream_open = false; continue; },
                    },
                    command = rx.recv() => command,
                    completed = pending.join_next_with_id(), if !pending.is_empty() => {
                        match completed {
                            Some(Ok((id, outcome))) => {
                                let Some(job) = jobs.remove(&id) else { continue; };
                                match (job, outcome) {
                                    (Job::Check { generation: checked }, Outcome::Check(status)) => {
                                        checking = false;
                                        if checked == generation && !recovering && (force_response || last_status.as_ref() != Some(&status)) {
                                            force_response = false;
                                            last_status = Some(status.clone());
                                            if !deliver(&proxy, BackendEvent::RecoveryStatus(status)).await { return; }
                                        }
                                    },
                                    (Job::Recover, Outcome::Recover { status, result }) => {
                                        recovering = false;
                                        last_status = Some(status.clone());
                                        if !deliver(&proxy, BackendEvent::RecoveryStatus(status)).await { return; }
                                        if !deliver(&proxy, BackendEvent::RecoveryFinished(result)).await { return; }
                                    },
                                    _ => {},
                                }
                            },
                            Some(Err(error)) => {
                                // Never format a recovery task's panic payload: it may contain key material.
                                match jobs.remove(&error.id()) {
                                    Some(Job::Recover) => {
                                        recovering = false;
                                        if !deliver(&proxy, BackendEvent::RecoveryFinished(Err(RECOVER_FAILED.into()))).await { return; }
                                    },
                                    Some(Job::Check { .. }) => {
                                        checking = false;
                                        if !recovering {
                                            let status = RecoveryStatus::Unavailable(CHECK_FAILED.into());
                                            last_status = Some(status.clone());
                                            if !deliver(&proxy, BackendEvent::RecoveryStatus(status)).await { return; }
                                        }
                                    },
                                    None => {},
                                }
                            },
                            None => {},
                        }
                        continue;
                    },
                };
                match command {
                    Some(Command::Check(force)) if !recovering => {
                        if force {
                            force_response = true;
                        }
                        if (first_check || force) &&
                            !deliver(
                                &proxy,
                                BackendEvent::RecoveryStatus(RecoveryStatus::Checking),
                            )
                            .await
                        {
                            return;
                        }
                        if checking {
                            queued_check = true;
                            continue;
                        }
                        checking = true;
                        let wait_for_initialization = first_check;
                        first_check = false;
                        let client = client.clone();
                        let task = pending.spawn(async move {
                            Outcome::Check(check(&client, wait_for_initialization).await)
                        });
                        jobs.insert(task.id(), Job::Check { generation });
                    },
                    Some(Command::Recover(key)) if !recovering => {
                        recovering = true;
                        generation = generation.wrapping_add(1);
                        if !deliver(&proxy, BackendEvent::RecoveryStarted).await {
                            return;
                        }
                        let client = client.clone();
                        let task = pending.spawn(async move {
                            let (status, result) = recover(&client, key.as_str()).await;
                            // RecoveryKey drops here (and on cancellation), clearing the input allocation.
                            Outcome::Recover { status, result }
                        });
                        jobs.insert(task.id(), Job::Recover);
                    },
                    Some(_) => {}, // A duplicate import must not clear the first import's busy state.
                    None => return,
                }
            }
        });
        Self { tx, task }
    }

    pub(super) fn check(&self) -> Result<(), ()> {
        self.tx.send(Command::Check(true)).map_err(|_| ())
    }

    pub(super) fn recover(&self, key: RecoveryKey) -> Result<(), ()> {
        self.tx.send(Command::Recover(key)).map_err(|_| ())
    }
}

async fn check(client: &Client, wait_for_initialization: bool) -> RecoveryStatus {
    if wait_for_initialization {
        // SDK initialization can wait on a homeserver. Keep the chat usable even if it stalls.
        let _ = tokio::time::timeout(
            INITIALIZATION_TIMEOUT,
            client.encryption().wait_for_e2ee_initialization_tasks(),
        )
        .await;
    }
    tokio::time::timeout(STATUS_TIMEOUT, inspect(client))
        .await
        .unwrap_or_else(|_| RecoveryStatus::Unavailable(CHECK_FAILED.into()))
}

async fn inspect(client: &Client) -> RecoveryStatus {
    let encryption = client.encryption();
    let state = encryption.recovery().state();
    let signing = encryption.cross_signing_status().await.map(|status| status.is_complete());
    let storage = encryption.secret_storage().is_enabled().await.map_err(|_| ());
    classify(state, storage, signing)
}

fn classify(
    state: RecoveryState,
    secret_storage: Result<bool, ()>,
    signing_complete: Option<bool>,
) -> RecoveryStatus {
    if secret_storage == Ok(false) {
        return RecoveryStatus::NotConfigured;
    }
    if secret_storage == Ok(true) && signing_complete == Some(false) {
        return RecoveryStatus::Needed;
    }
    match state {
        RecoveryState::Enabled if signing_complete == Some(true) => RecoveryStatus::Ready,
        RecoveryState::Incomplete => RecoveryStatus::Needed,
        // During an initialization failure a fresh read can confirm missing secrets, but Unknown
        // must never turn green merely because a network probe or a partial key import succeeded.
        RecoveryState::Unknown | RecoveryState::Disabled | RecoveryState::Enabled => {
            RecoveryStatus::Unavailable(CHECK_FAILED.into())
        },
    }
}

async fn recover(client: &Client, key: &str) -> (RecoveryStatus, Result<(), String>) {
    if key.trim().is_empty() {
        return (RecoveryStatus::Needed, Err("Enter your recovery key or passphrase.".into()));
    }
    // SDK recover imports existing secrets and signs this device. Deliberately never call its
    // recover_and_reset, recover_and_fix_backup, enable, reset, or create-secret-store operations.
    let result =
        tokio::time::timeout(RECOVER_TIMEOUT, client.encryption().recovery().recover(key)).await;
    if !matches!(result, Ok(Ok(()))) {
        // Raw SDK errors may mention malformed key text. Do not display or log them.
        return (check(client, false).await, Err(RECOVER_FAILED.into()));
    }
    let status = check(client, false).await;
    let result = completion(&status);
    (status, result)
}

fn completion(status: &RecoveryStatus) -> Result<(), String> {
    if *status == RecoveryStatus::Ready {
        Ok(())
    } else {
        Err(RECOVER_INCOMPLETE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_partial_initialization_never_claim_recovery_is_ready() {
        for signing in [None, Some(false), Some(true)] {
            assert_ne!(classify(RecoveryState::Unknown, Ok(true), signing), RecoveryStatus::Ready);
        }
        assert_eq!(classify(RecoveryState::Unknown, Ok(true), Some(false)), RecoveryStatus::Needed);
        assert!(matches!(
            classify(RecoveryState::Unknown, Err(()), None),
            RecoveryStatus::Unavailable(_)
        ));
    }

    #[test]
    fn secret_storage_and_private_keys_are_distinguished_from_unconfigured_recovery() {
        assert_eq!(
            classify(RecoveryState::Disabled, Ok(false), Some(false)),
            RecoveryStatus::NotConfigured
        );
        assert_eq!(
            classify(RecoveryState::Incomplete, Ok(true), Some(false)),
            RecoveryStatus::Needed
        );
        assert_eq!(classify(RecoveryState::Enabled, Ok(true), Some(true)), RecoveryStatus::Ready);
        assert_ne!(classify(RecoveryState::Enabled, Ok(true), Some(false)), RecoveryStatus::Ready);
        assert_ne!(classify(RecoveryState::Enabled, Ok(true), None), RecoveryStatus::Ready);
    }

    #[test]
    fn successful_import_is_not_complete_until_local_secrets_are_confirmed() {
        assert!(completion(&RecoveryStatus::Ready).is_ok());
        for status in [
            RecoveryStatus::Needed,
            RecoveryStatus::Checking,
            RecoveryStatus::NotConfigured,
            RecoveryStatus::Unavailable("network".into()),
        ] {
            let error = completion(&status).unwrap_err();
            assert!(!error.contains("network"));
            assert_eq!(error, RECOVER_INCOMPLETE);
        }
    }

    #[tokio::test]
    async fn empty_recovery_input_does_not_attempt_network_or_modify_the_client() {
        let client = Client::builder()
            .homeserver_url("https://localhost")
            .disable_ssl_verification()
            .build()
            .await
            .unwrap();
        let (status, result) = recover(&client, "  \n\t").await;
        assert_eq!(status, RecoveryStatus::Needed);
        assert_eq!(result, Err("Enter your recovery key or passphrase.".into()));
        assert!(client.user_id().is_none());
    }
    struct CryptoFixture {
        client: Client,
        key: RecoveryKey,
        requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        server: JoinHandle<()>,
    }

    impl Drop for CryptoFixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    async fn crypto_fixture() -> CryptoFixture {
        use std::sync::{Arc, Mutex};

        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::RequestConfig;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::ruma::events::secret::request::SecretName;
        use matrix_sdk::ruma::{owned_device_id, user_id};
        use matrix_sdk::{SessionMeta, SessionTokens};
        use matrix_sdk_crypto::OlmMachine;
        use matrix_sdk_crypto::secret_storage::SecretStorageKey;
        use serde_json::json;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let user = user_id!("@recovery:example.org");
        // Pure in-memory fixture generation: no server is contacted and no account keys are reset.
        let source = OlmMachine::new(user, &owned_device_id!("SOURCE")).await;
        let bootstrap = source.bootstrap_cross_signing(false).await.unwrap();
        let mut private = source.export_cross_signing_keys().await.unwrap().unwrap();
        let secret_key = SecretStorageKey::new();
        let key_id = secret_key.key_id().to_owned();
        let mut account_data = HashMap::new();
        account_data.insert("m.secret_storage.default_key".to_owned(), json!({"key": key_id}));
        account_data.insert(
            format!("m.secret_storage.key.{key_id}"),
            serde_json::to_value(secret_key.event_content()).unwrap(),
        );
        account_data.insert("m.key_backup".to_owned(), json!({"enabled": false}));
        for (name, value) in [
            (SecretName::CrossSigningMasterKey, private.master_key.take().unwrap()),
            (SecretName::CrossSigningSelfSigningKey, private.self_signing_key.take().unwrap()),
            (SecretName::CrossSigningUserSigningKey, private.user_signing_key.take().unwrap()),
        ] {
            let encrypted = secret_key.encrypt(value.into_bytes(), &name);
            account_data.insert(name.to_string(), json!({"encrypted": {&key_id: encrypted}}));
        }
        let keys = bootstrap.upload_signing_keys_req;
        let public = json!({
            "device_keys": {},
            "master_keys": {user.as_str(): keys.master_key.unwrap()},
            "self_signing_keys": {user.as_str(): keys.self_signing_key.unwrap()},
            "user_signing_keys": {user.as_str(): keys.user_signing_key.unwrap()},
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let server = tokio::spawn(async move {
            'connections: while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0u8; 8192];
                let (header_end, length) = loop {
                    let count = stream.read(&mut buffer).await.unwrap_or(0);
                    if count == 0 {
                        continue 'connections;
                    }
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let length = String::from_utf8_lossy(&request[..end])
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|length| length.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        break (end + 4, length);
                    }
                };
                while request.len() < header_end + length {
                    let count = stream.read(&mut buffer).await.unwrap_or(0);
                    if count == 0 {
                        continue 'connections;
                    }
                    request.extend_from_slice(&buffer[..count]);
                }
                let first = String::from_utf8_lossy(&request[..header_end])
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                let path = first.split_whitespace().nth(1).unwrap();
                recorded.lock().unwrap().push(first.clone());
                let response = if path.contains("/account_data/") && first.starts_with("GET ") {
                    path.split("/account_data/")
                        .nth(1)
                        .and_then(|name| account_data.get(name))
                        .cloned()
                } else if path.ends_with("/keys/query") {
                    Some(public.clone())
                } else if path.ends_with("/keys/upload") {
                    Some(json!({"one_time_key_counts": {"signed_curve25519": 50}}))
                } else if path.ends_with("/keys/signatures/upload") {
                    Some(json!({"failures": {}}))
                } else {
                    None
                };
                let (status, body) = match response {
                    Some(body) => ("200 OK", body.to_string()),
                    None => {
                        (
                            "404 Not Found",
                            json!({"errcode":"M_NOT_FOUND","error":"Fixture data absent"})
                                .to_string(),
                        )
                    },
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder()
            .homeserver_url(format!("http://{address}"))
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().disable_retry().timeout(Duration::from_secs(2)))
            .disable_ssl_verification()
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: user.into(),
                    device_id: owned_device_id!("TARGET"),
                },
                tokens: SessionTokens {
                    access_token: "fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        CryptoFixture {
            client,
            key: RecoveryKey::new(secret_key.to_base58()),
            requests,
            server,
        }
    }

    #[tokio::test]
    async fn existing_encrypted_secret_store_is_recovered_through_the_real_sdk() {
        let fixture = crypto_fixture().await;
        assert_eq!(check(&fixture.client, true).await, RecoveryStatus::Needed);
        let (status, result) = recover(&fixture.client, fixture.key.as_str()).await;
        assert!(result.is_ok(), "the SDK should import the fixture's encrypted signing keys");
        assert_eq!(status, RecoveryStatus::Ready);
        assert!(
            fixture
                .client
                .encryption()
                .cross_signing_status()
                .await
                .unwrap()
                .is_complete()
        );
        let requests = fixture.requests.lock().unwrap();
        assert!(
            requests
                .iter()
                .any(|request| request.contains("account_data/m.cross_signing.master"))
        );
        assert!(
            !requests.iter().any(|request| request.starts_with("PUT ")),
            "recovering existing secrets must not create or replace account data"
        );
        assert!(
            !requests
                .iter()
                .any(|request| request.contains("/keys/device_signing/upload"))
        );
    }

    #[tokio::test]
    async fn sdk_rejects_a_wrong_recovery_key_without_exposing_it_or_changing_the_store() {
        let fixture = crypto_fixture().await;
        let wrong = "incorrect-key-with-sensitive-text";
        let (status, result) = recover(&fixture.client, wrong).await;
        assert_eq!(status, RecoveryStatus::Needed);
        let error = result.unwrap_err();
        assert_eq!(error, RECOVER_FAILED);
        assert!(!error.contains(wrong));
        assert!(
            !fixture
                .client
                .encryption()
                .cross_signing_status()
                .await
                .unwrap()
                .is_complete()
        );
        assert!(
            !fixture
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.starts_with("PUT "))
        );
    }
}
