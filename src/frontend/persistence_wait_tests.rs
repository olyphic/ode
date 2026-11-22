//! Reauthentication must report a blocked credential repair without releasing its account lease.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::ruma::api::MatrixVersion;
use zeroize::Zeroizing;

use super::drain_account_requests;
use crate::config::Session;
use crate::secrets::{SecretError, UnlockInput};
use crate::session_persistence::SessionSupervisor;

fn passphrase() -> UnlockInput {
    UnlockInput::Passphrase(Zeroizing::new("synthetic-drain-test-passphrase".into()))
}

#[tokio::test]
async fn reauthentication_reports_dirty_repair_and_waits_for_storage_before_releasing_the_lease() {
    let directory = tempfile::tempdir().unwrap();
    let mut settings = crate::tests::mock_settings();
    settings.profile.url = Some("http://127.0.0.1:9/".parse().unwrap());
    settings.session_json = directory.path().join("profile/session.json");
    settings.device_json = directory.path().join("profile/device.json");
    std::fs::create_dir_all(settings.session_json.parent().unwrap()).unwrap();
    let context = settings.secret_context().unwrap();
    settings.unlocked = Some(crate::secrets::unlock(context.clone(), passphrase()).unwrap());
    let account = Arc::downgrade(settings.unlocked.as_ref().unwrap());
    let client = matrix_sdk::Client::builder()
        .homeserver_url("http://127.0.0.1:9/")
        .server_versions([MatrixVersion::V1_11])
        .build()
        .await
        .unwrap();
    let supervisor = SessionSupervisor::default();
    supervisor.install(&mut settings, &client).unwrap();
    let session: Session = serde_json::from_value(serde_json::json!({
        "user_id":"@user:example.com", "device_id":"DRAIN_TEST_DEVICE",
        "access_token":"synthetic-drain-token"
    }))
    .unwrap();
    // A directory at the destination is a real atomic credential-write failure.
    std::fs::create_dir(&settings.session_json).unwrap();
    assert!(settings.persistence.as_ref().unwrap().save(session.clone()).is_err());
    assert!(settings.persistence.as_ref().unwrap().is_dirty());
    settings.persistence.take();
    settings.unlocked.take();

    let messages = Rc::new(RefCell::new(Vec::new()));
    let observed = messages.clone();
    let drain = drain_account_requests(
        &supervisor,
        "Finishing before signing in again…",
        move |message| {
            observed.borrow_mut().push(message.to_owned());
        },
    );
    tokio::pin!(drain);
    assert!(
        tokio::time::timeout(Duration::from_millis(1100), &mut drain)
            .await
            .is_err()
    );
    assert!(
        messages
            .borrow()
            .iter()
            .any(|message| message.contains("Could not securely save"))
    );
    assert!(
        messages
            .borrow()
            .iter()
            .any(|message| message.contains("before signing in again"))
    );
    assert!(account.upgrade().is_some(), "waiting must retain the dirty account");
    assert_eq!(
        crate::secrets::unlock(context.clone(), passphrase()).unwrap_err(),
        SecretError::AccountBusy,
        "a new sign-in must not open this account before its repair settles"
    );

    std::fs::remove_dir(&settings.session_json).unwrap();
    tokio::time::timeout(Duration::from_secs(5), &mut drain).await.unwrap();
    assert!(supervisor.status().is_none());
    assert!(account.upgrade().is_none(), "durable cleanup releases the old account");
    let reopened = crate::secrets::unlock(context, passphrase()).unwrap();
    let saved: Session = reopened.read_session(&settings.session_json).unwrap();
    assert_eq!(saved, session);
}
