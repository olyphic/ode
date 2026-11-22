use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;

#[derive(Default)]
struct MemoryProvider {
    keys: Mutex<HashMap<String, Zeroizing<[u8; 32]>>>,
    unavailable: AtomicBool,
    writes: AtomicUsize,
}
impl provider::Provider for MemoryProvider {
    fn load(&self, owner: &str, id: &str) -> Result<Zeroizing<[u8; 32]>, SecretError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SecretError::KeyringUnavailable);
        }
        self.keys
            .lock()
            .unwrap()
            .get(&format!("{owner}/{id}"))
            .cloned()
            .ok_or(SecretError::MissingKey)
    }
    fn store(&self, owner: &str, id: &str, key: &[u8; 32]) -> Result<(), SecretError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SecretError::KeyringUnavailable);
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.keys
            .lock()
            .unwrap()
            .insert(format!("{owner}/{id}"), Zeroizing::new(*key));
        Ok(())
    }
}
fn context(root: &Path) -> SecretContext {
    SecretContext {
        cache_directory: None,
        directory: root.join("profile"),
        user_id: "@alice:example.org".into(),
        homeserver: "https://matrix.example.org/".into(),
    }
}
fn session(user: &str, token: &str) -> Session {
    serde_json::from_value(serde_json::json!({"user_id":user,"device_id":"TESTDEVICE","access_token":token,"refresh_token":format!("refresh-{token}")})).unwrap()
}
fn passphrase(value: &str) -> UnlockInput {
    UnlockInput::Passphrase(Zeroizing::new(value.into()))
}

#[test]
fn encrypted_session_roundtrip_nonce_separation_and_permissions() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let path = ctx.directory.join("session.json");
    let value = session(&ctx.user_id, "synthetic-access-token-private");
    account.write_session(&path, &value).unwrap();
    let first = fs::read(&path).unwrap();
    account.write_session(&path, &value).unwrap();
    assert_ne!(first, fs::read(&path).unwrap(), "every write uses a fresh nonce");
    assert!(!String::from_utf8_lossy(&first).contains("synthetic-access-token-private"));
    assert_eq!(account.read_session(&path).unwrap(), value);
    assert!(account.sdk_key().as_ref() != account.session_key().as_ref());
    assert!(format!("{account:?}").contains("REDACTED"));
    assert!(!format!("{account:?}").contains("synthetic-access-token-private"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(ctx.directory.join(VAULT_FILE)).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::metadata(&ctx.directory).unwrap().permissions().mode() & 0o777, 0o700);
    }
    drop(account);
    let restored = unlock_with_provider(ctx, UnlockInput::Keyring, &provider).unwrap();
    assert_eq!(restored.read_session(&path).unwrap(), value);
    assert_eq!(provider.writes.load(Ordering::SeqCst), 1);
}

#[test]
fn missing_key_or_vault_never_regenerates_over_existing_encrypted_data() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    account
        .write_session(&ctx.directory.join("session.json"), &session(&ctx.user_id, "private-token"))
        .unwrap();
    drop(account);
    let manifest = fs::read(ctx.directory.join(VAULT_FILE)).unwrap();
    provider.keys.lock().unwrap().clear();
    assert_eq!(
        unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::MissingKey
    );
    assert_eq!(fs::read(ctx.directory.join(VAULT_FILE)).unwrap(), manifest);
    assert_eq!(provider.writes.load(Ordering::SeqCst), 1);
    fs::remove_file(ctx.directory.join(VAULT_FILE)).unwrap();
    assert_eq!(inspect(&ctx).unwrap_err(), SecretError::MissingKey);
    assert_eq!(
        unlock_with_provider(ctx, UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::MissingKey
    );
    assert_eq!(provider.writes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn missing_vault_with_logged_out_encrypted_crypto_never_creates_a_new_key() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let database = ctx.directory.join("sqlite");
    let store = matrix_sdk_sqlite::SqliteCryptoStore::open_encrypted(
        &database,
        &[9; 32],
        matrix_sdk::ruma::user_id!("@alice:example.org"),
    )
    .await
    .unwrap();
    use matrix_sdk_crypto::store::CryptoStore;
    store.close().await.unwrap();
    drop(store);
    assert!(
        crate::secure_store::has_encrypted_account_data(
            &ctx.directory,
            ctx.cache_directory.as_deref()
        )
        .unwrap()
    );
    assert!(!ctx.directory.join("session.json").exists());
    let provider = MemoryProvider::default();
    assert_eq!(inspect(&ctx).unwrap_err(), SecretError::MissingKey);
    assert_eq!(
        unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::MissingKey
    );
    assert_eq!(provider.writes.load(Ordering::SeqCst), 0);
    assert!(!ctx.directory.join(VAULT_FILE).exists());
}

#[test]
fn clearing_sessions_validates_every_encrypted_file_before_deleting_any_token_file() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let encrypted = ctx.directory.join("session.json");
    let second = ctx.directory.join("second.json");
    let absent = ctx.directory.join("absent.json");
    let value = session(&ctx.user_id, "new-token");
    account.write_session(&encrypted, &value).unwrap();
    let other_root = tempfile::tempdir().unwrap();
    let other =
        unlock_with_provider(context(other_root.path()), UnlockInput::Keyring, &provider).unwrap();
    other.write_session(&second, &value).unwrap();
    let before = fs::read(&encrypted).unwrap();
    let other_before = fs::read(&second).unwrap();
    assert_eq!(
        account.clear_sessions(&[&encrypted, &second]).unwrap_err(),
        SecretError::IdentityMismatch
    );
    assert_eq!(fs::read(&encrypted).unwrap(), before);
    assert_eq!(fs::read(&second).unwrap(), other_before);
    fs::remove_file(&second).unwrap();
    account.write_session(&second, &value).unwrap();
    account
        .clear_sessions(&[&encrypted, &second, &encrypted, &absent])
        .unwrap();
    assert!(!encrypted.exists());
    assert!(!second.exists());
    assert!(ctx.directory.join(VAULT_FILE).is_file(), "logout retains the encryption master key");
    account.clear_sessions(&[&encrypted, &second]).unwrap();
}

#[test]
fn unavailable_keyring_requires_explicit_fresh_passphrase_and_existing_provider_is_authoritative() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    provider.unavailable.store(true, Ordering::SeqCst);
    assert_eq!(
        unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::KeyringUnavailable
    );
    assert_eq!(inspect(&ctx).unwrap(), None);
    let account =
        unlock_with_provider(ctx.clone(), passphrase("correct horse battery staple"), &provider)
            .unwrap();
    let info = inspect(&ctx).unwrap().unwrap();
    assert_eq!(info.provider, SecretProvider::Passphrase);
    assert!(
        !fs::read_to_string(ctx.directory.join(VAULT_FILE))
            .unwrap()
            .contains("correct horse")
    );
    let expected = account.sdk_key();
    drop(account);
    let manifest = fs::read(ctx.directory.join(VAULT_FILE)).unwrap();
    assert_eq!(
        unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::ProviderMismatch
    );
    assert_eq!(
        unlock_with_provider(ctx.clone(), passphrase("incorrect local passphrase"), &provider)
            .unwrap_err(),
        SecretError::UnlockFailed
    );
    assert_eq!(fs::read(ctx.directory.join(VAULT_FILE)).unwrap(), manifest);
    let restored =
        unlock_with_provider(ctx.clone(), passphrase("correct horse battery staple"), &provider)
            .unwrap();
    assert!(restored.sdk_key().as_ref() == expected.as_ref());
    drop(restored);
    let mut vault: Vault = serde_json::from_slice(&manifest).unwrap();
    vault.wrapped_key.as_mut().unwrap().memory_kib = u32::MAX;
    fs::write(ctx.directory.join(VAULT_FILE), serde_json::to_vec(&vault).unwrap()).unwrap();
    assert_eq!(
        unlock_with_provider(ctx, passphrase("correct horse battery staple"), &provider)
            .unwrap_err(),
        SecretError::InvalidData
    );
}

#[test]
fn ciphertext_is_bound_to_account_key_user_server_and_version_without_plaintext_fallback() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let path = ctx.directory.join("session.json");
    account
        .write_session(&path, &session(&ctx.user_id, "one-account-token"))
        .unwrap();
    let original = fs::read(&path).unwrap();
    let other_root = tempfile::tempdir().unwrap();
    let other =
        unlock_with_provider(context(other_root.path()), UnlockInput::Keyring, &provider).unwrap();
    assert_eq!(other.decode_session(&original).unwrap_err(), SecretError::IdentityMismatch);
    assert_eq!(
        other
            .write_session(&path, &session(&ctx.user_id, "wrong-profile-token"))
            .unwrap_err(),
        SecretError::IdentityMismatch
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    let mut envelope: SessionEnvelope = serde_json::from_slice(&original).unwrap();
    envelope.sealed.ciphertext[0] ^= 1;
    fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert_eq!(account.read_session(&path).unwrap_err(), SecretError::UnlockFailed);
    envelope.version += 1;
    fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert_eq!(account.read_session(&path).unwrap_err(), SecretError::UnsupportedVersion);
    let mut wrong = ctx.clone();
    wrong.user_id = "@bob:example.org".into();
    assert_eq!(inspect(&wrong).unwrap_err(), SecretError::IdentityMismatch);
    wrong = ctx;
    wrong.homeserver = "https://another.example.org".into();
    assert_eq!(inspect(&wrong).unwrap_err(), SecretError::IdentityMismatch);
}

#[test]
fn plaintext_and_corrupt_sessions_are_never_read_replaced_or_deleted() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let path = ctx.directory.join("session.json");
    let good = ctx.directory.join("other.json");
    let value = session(&ctx.user_id, "replacement-token");
    account.write_session(&good, &value).unwrap();
    let good_before = fs::read(&good).unwrap();
    for bytes in [
        serde_json::to_vec(&session(&ctx.user_id, "plaintext-token")).unwrap(),
        b"{\"format\":\"ode-session\",\"sealed\":".to_vec(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert_eq!(account.read_session(&path).unwrap_err(), SecretError::InvalidData);
        assert_eq!(account.write_session(&path, &value).unwrap_err(), SecretError::InvalidData);
        assert_eq!(account.clear_sessions(&[&good, &path]).unwrap_err(), SecretError::InvalidData);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&good).unwrap(), good_before);
    }
    // Authenticated encryption is checked before refreshing an existing token file too.
    let mut envelope: SessionEnvelope = serde_json::from_slice(&good_before).unwrap();
    envelope.sealed.ciphertext[0] ^= 1;
    let damaged = serde_json::to_vec(&envelope).unwrap();
    fs::write(&path, &damaged).unwrap();
    assert_eq!(account.write_session(&path, &value).unwrap_err(), SecretError::UnlockFailed);
    assert_eq!(fs::read(&path).unwrap(), damaged);
}

#[test]
fn any_existing_session_without_a_vault_refuses_new_master_generation() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    fs::create_dir_all(&ctx.directory).unwrap();
    let path = ctx.directory.join("session.json");
    let provider = MemoryProvider::default();
    for bytes in [
        serde_json::to_vec(&session(&ctx.user_id, "plaintext-token")).unwrap(),
        b"damaged session file".to_vec(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert_eq!(inspect(&ctx).unwrap_err(), SecretError::MissingKey);
        assert_eq!(
            unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
            SecretError::MissingKey
        );
        assert_eq!(provider.writes.load(Ordering::SeqCst), 0);
        assert!(!ctx.directory.join(VAULT_FILE).exists());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn lock_is_retained_until_the_last_account_owner_drops() {
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let retained = account.clone();
    drop(account);
    assert_eq!(
        unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap_err(),
        SecretError::AccountBusy
    );
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "secrets::tests::profile_lock_child"])
        .env("ODE_TEST_LOCK_PROFILE", &ctx.directory)
        .output()
        .unwrap();
    assert!(child.status.success(), "an independent process must observe the profile lock");
    drop(retained);
    assert!(unlock_with_provider(ctx, UnlockInput::Keyring, &provider).is_ok());
}

#[test]
fn profile_lock_child() {
    let Some(directory) = std::env::var_os("ODE_TEST_LOCK_PROFILE") else {
        return;
    };
    let ctx = SecretContext {
        cache_directory: None,
        directory: PathBuf::from(directory),
        user_id: "@alice:example.org".into(),
        homeserver: "https://matrix.example.org".into(),
    };
    assert_eq!(
        unlock_with_provider(ctx, UnlockInput::Keyring, &MemoryProvider::default()).unwrap_err(),
        SecretError::AccountBusy
    );
}

#[cfg(unix)]
#[test]
fn secure_writes_refuse_symlinks_without_touching_their_targets() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let ctx = context(root.path());
    let provider = MemoryProvider::default();
    let account = unlock_with_provider(ctx.clone(), UnlockInput::Keyring, &provider).unwrap();
    let target = root.path().join("untouched");
    fs::write(&target, "sentinel").unwrap();
    let path = ctx.directory.join("session.json");
    symlink(&target, &path).unwrap();
    assert_eq!(
        account
            .write_session(&path, &session(&ctx.user_id, "secret-token"))
            .unwrap_err(),
        SecretError::Storage
    );
    assert_eq!(fs::read_to_string(target).unwrap(), "sentinel");
    assert!(
        fs::read_dir(&ctx.directory)
            .unwrap()
            .all(|entry| !entry.unwrap().file_name().to_string_lossy().starts_with(".tmp"))
    );
}

#[test]
fn unlock_inputs_and_errors_are_redacted() {
    assert!(!format!("{:?}", passphrase("sensitive-password")).contains("sensitive-password"));
    assert_eq!(
        format!("{}", SecretError::UnlockFailed),
        "The account could not be unlocked. Check the passphrase and try again."
    );
}

#[test]
fn cache_only_encrypted_survivors_never_authorize_a_replacement_vault() {
    let root = tempfile::tempdir().unwrap();
    let mut ctx = context(root.path());
    let cache = root.path().join("separate-cache");
    std::fs::create_dir_all(cache.join("ode-cache-v1-0123456789abcdef0123456789abcdef")).unwrap();
    ctx.cache_directory = Some(cache);
    assert_eq!(
        unlock_with_provider(
            ctx.clone(),
            passphrase("replacement-must-not-be-created"),
            &MemoryProvider::default()
        )
        .unwrap_err(),
        SecretError::MissingKey
    );
    assert!(!ctx.directory.join(VAULT_FILE).exists());
    assert!(!ctx.directory.join("sqlite/matrix-sdk-crypto.sqlite3").exists());
}
