//! Account-scoped keys and authenticated session files. No token or key is stored in plaintext.
mod types;

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use ode_credential_store as provider;
use serde::{Deserialize, Serialize};
use sha2_11::{Digest, Sha256};
pub use types::SecretError;
use types::{hex, random};
use zeroize::Zeroizing;

use crate::config::{SecretProvider, Session};

const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const VAULT_FILE: &str = "vault.json";
const SESSION_FORMAT: &str = "ode-session";
const VAULT_FORMAT: &str = "ode-vault";
const CHECK_VALUE: &[u8] = b"ode account master key verification v1";
const ARGON_MEMORY_KIB: u32 = 65536;
const ARGON_ITERATIONS: u32 = 3;
const ARGON_LANES: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretContext {
    pub directory: PathBuf,
    pub cache_directory: Option<PathBuf>,
    pub user_id: String,
    pub homeserver: String,
}

pub enum UnlockInput {
    Keyring,
    Passphrase(Zeroizing<String>),
}
impl fmt::Debug for UnlockInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keyring => "Keyring",
            Self::Passphrase(_) => "Passphrase([REDACTED])",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultInfo {
    pub provider: SecretProvider,
    pub key_id: String,
}

/// The Arc keeps the exclusive profile lock alive for every SDK/session writer using these keys.
pub struct UnlockedAccount {
    context: SecretContext,
    owner: String,
    key_id: String,
    master: Zeroizing<[u8; 32]>,
    _profile_lock: Option<File>,
    io: Mutex<()>,
}
impl fmt::Debug for UnlockedAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockedAccount")
            .field("key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WrappedKey {
    salt: Vec<u8>,
    memory_kib: u32,
    iterations: u32,
    lanes: u32,
    sealed: Sealed,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Vault {
    format: String,
    version: u32,
    provider: SecretProvider,
    owner: String,
    key_id: String,
    check: Sealed,
    wrapped_key: Option<WrappedKey>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionEnvelope {
    format: String,
    version: u32,
    key_id: String,
    sealed: Sealed,
}

fn normalize(mut context: SecretContext) -> Result<SecretContext, SecretError> {
    if matrix_sdk::ruma::UserId::parse(&context.user_id).is_err() {
        return Err(SecretError::IdentityMismatch);
    }
    let home = url::Url::parse(&context.homeserver).map_err(|_| SecretError::IdentityMismatch)?;
    if !matches!(home.scheme(), "http" | "https") ||
        home.host_str().is_none() ||
        !home.username().is_empty() ||
        home.password().is_some() ||
        home.query().is_some() ||
        home.fragment().is_some()
    {
        return Err(SecretError::IdentityMismatch);
    }
    context.homeserver = home.as_str().trim_end_matches('/').to_owned();
    Ok(context)
}

fn owner(context: &SecretContext) -> String {
    // Length-delimited JSON avoids ambiguous concatenation of user and homeserver strings.
    let binding = serde_json::to_vec(&("ode-account-v1", &context.user_id, &context.homeserver))
        .expect("strings serialize");
    hex(&Sha256::digest(binding))
}
fn derive(master: &[u8; 32], owner: &str, label: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(owner.as_bytes()), master)
        .expand(label, key.as_mut())
        .expect("32 bytes fit HKDF");
    key
}
fn aad(owner: &str, key_id: &str, domain: &str) -> Vec<u8> {
    serde_json::to_vec(&(VERSION, owner, key_id, domain)).expect("strings serialize")
}
fn seal(key: &[u8; 32], value: &[u8], aad: &[u8]) -> Result<Sealed, SecretError> {
    let nonce = random::<24>()?;
    let aead_nonce = XNonce::try_from(nonce.as_slice()).map_err(|_| SecretError::InvalidData)?;
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(&aead_nonce, Payload { msg: value, aad })
        .map_err(|_| SecretError::InvalidData)?;
    Ok(Sealed { nonce: nonce.to_vec(), ciphertext })
}
fn unseal(key: &[u8; 32], value: &Sealed, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretError> {
    if value.nonce.len() != 24 || value.ciphertext.len() < 16 {
        return Err(SecretError::InvalidData);
    }
    let nonce = XNonce::try_from(value.nonce.as_slice()).map_err(|_| SecretError::InvalidData)?;
    XChaCha20Poly1305::new(key.into())
        .decrypt(&nonce, Payload { msg: &value.ciphertext, aad })
        .map(Zeroizing::new)
        .map_err(|_| SecretError::UnlockFailed)
}
fn wrapping_key(
    passphrase: &str,
    wrapped: &WrappedKey,
) -> Result<Zeroizing<[u8; 32]>, SecretError> {
    // Manifest-controlled KDF parameters must not permit downgrade or unbounded memory/CPU use.
    if wrapped.salt.len() != 16 ||
        wrapped.memory_kib != ARGON_MEMORY_KIB ||
        wrapped.iterations != ARGON_ITERATIONS ||
        wrapped.lanes != ARGON_LANES
    {
        return Err(SecretError::InvalidData);
    }
    let params = Params::new(wrapped.memory_kib, wrapped.iterations, wrapped.lanes, Some(32))
        .map_err(|_| SecretError::InvalidData)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), &wrapped.salt, key.as_mut())
        .map_err(|_| SecretError::InvalidData)?;
    Ok(key)
}

fn regular_file(path: &Path) -> Result<Option<fs::Metadata>, SecretError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(Some(meta)),
        Ok(_) => Err(SecretError::Storage),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(SecretError::Storage),
    }
}
fn read_bytes(path: &Path) -> Result<Zeroizing<Vec<u8>>, SecretError> {
    let meta = regular_file(path)?.ok_or(SecretError::SessionMissing)?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(SecretError::InvalidData);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|_| SecretError::Storage)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SecretError::Storage)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(SecretError::InvalidData);
    }
    Ok(bytes)
}

/// Bounded, non-symlink snapshots let revocation detect changes without exposing tokens.
pub fn session_snapshot(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, SecretError> {
    if regular_file(path)?.is_none() {
        return Ok(None);
    }
    read_bytes(path).map(Some)
}
fn atomic_file(path: &Path, bytes: &[u8], create_only: bool) -> Result<(), SecretError> {
    regular_file(path)?;
    let parent = path.parent().ok_or(SecretError::Storage)?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| SecretError::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| SecretError::Storage)?;
    }
    temporary
        .write_all(bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|_| SecretError::Storage)?;
    if create_only {
        temporary.persist_noclobber(path).map_err(|_| SecretError::Storage)?;
    } else {
        temporary.persist(path).map_err(|_| SecretError::Storage)?;
    }
    sync_directory(parent)
}
fn sync_directory(path: &Path) -> Result<(), SecretError> {
    #[cfg(unix)]
    {
        File::open(path)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| SecretError::Storage)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn profile_lock(context: &SecretContext) -> Result<File, SecretError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder
            .recursive(true)
            .mode(0o700)
            .create(&context.directory)
            .map_err(|_| SecretError::Storage)?;
        if fs::symlink_metadata(&context.directory)
            .map_err(|_| SecretError::Storage)?
            .file_type()
            .is_symlink()
        {
            return Err(SecretError::Storage);
        }
        fs::set_permissions(&context.directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| SecretError::Storage)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(context.directory.join(".ode-profile.lock"))
            .map_err(|_| SecretError::Storage)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| SecretError::Storage)?;
        file.try_lock().map_err(|_| SecretError::AccountBusy)?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(&context.directory).map_err(|_| SecretError::Storage)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(context.directory.join(".ode-profile.lock"))
            .map_err(|_| SecretError::Storage)?;
        file.try_lock().map_err(|_| SecretError::AccountBusy)?;
        Ok(file)
    }
}
fn read_vault(context: &SecretContext) -> Result<Option<Vault>, SecretError> {
    let path = context.directory.join(VAULT_FILE);
    if regular_file(&path)?.is_none() {
        return Ok(None);
    }
    let vault: Vault =
        serde_json::from_slice(&read_bytes(&path)?).map_err(|_| SecretError::InvalidData)?;
    if vault.format != VAULT_FORMAT {
        return Err(SecretError::InvalidData);
    }
    if vault.version != VERSION {
        return Err(SecretError::UnsupportedVersion);
    }
    if vault.key_id.len() != 32 || !vault.key_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(SecretError::InvalidData);
    }
    if vault.owner != owner(context) {
        return Err(SecretError::IdentityMismatch);
    }
    if (vault.provider == SecretProvider::Passphrase) != vault.wrapped_key.is_some() {
        return Err(SecretError::InvalidData);
    }
    Ok(Some(vault))
}

fn check_missing_vault(context: &SecretContext) -> Result<(), SecretError> {
    let session = context.directory.join("session.json");
    if regular_file(&session)?.is_some() {
        return Err(SecretError::MissingKey);
    }
    if crate::secure_store::has_encrypted_account_data(
        &context.directory,
        context.cache_directory.as_deref(),
    )
    .map_err(|_| SecretError::Storage)?
    {
        return Err(SecretError::MissingKey);
    }
    Ok(())
}

pub fn inspect(context: &SecretContext) -> Result<Option<VaultInfo>, SecretError> {
    let context = normalize(context.clone())?;
    let vault = read_vault(&context)?;
    if vault.is_none() {
        check_missing_vault(&context)?;
    }
    Ok(vault.map(|vault| VaultInfo { provider: vault.provider, key_id: vault.key_id }))
}

pub fn unlock(
    context: SecretContext,
    input: UnlockInput,
) -> Result<Arc<UnlockedAccount>, SecretError> {
    unlock_with_provider(context, input, &provider::NativeProvider)
}

fn unlock_with_provider(
    context: SecretContext,
    input: UnlockInput,
    provider: &dyn provider::Provider,
) -> Result<Arc<UnlockedAccount>, SecretError> {
    let context = normalize(context)?;
    let lock = profile_lock(&context)?;
    let existing = read_vault(&context)?;
    if existing.is_none() {
        check_missing_vault(&context)?;
    }
    let requested = match &input {
        UnlockInput::Keyring => SecretProvider::Keyring,
        UnlockInput::Passphrase(_) => SecretProvider::Passphrase,
    };
    let owner = owner(&context);
    let vault = if let Some(vault) = existing {
        if vault.provider != requested {
            return Err(SecretError::ProviderMismatch);
        }
        vault
    } else {
        let key_id = hex(random::<16>()?.as_ref());
        let master = random::<32>()?;
        let check_key = derive(&master, &owner, b"ode/master-check/v1");
        let check = seal(&check_key, CHECK_VALUE, &aad(&owner, &key_id, "master-check"))?;
        let wrapped_key = match &input {
            UnlockInput::Keyring => {
                provider.store(&owner, &key_id, &master)?;
                let readback = provider.load(&owner, &key_id)?;
                let readback_key = derive(&readback, &owner, b"ode/master-check/v1");
                unseal(&readback_key, &check, &aad(&owner, &key_id, "master-check"))?;
                None
            },
            UnlockInput::Passphrase(passphrase) => {
                if passphrase.chars().count() < 12 {
                    return Err(SecretError::WeakPassphrase);
                }
                let mut wrapped = WrappedKey {
                    salt: random::<16>()?.to_vec(),
                    memory_kib: ARGON_MEMORY_KIB,
                    iterations: ARGON_ITERATIONS,
                    lanes: ARGON_LANES,
                    sealed: Sealed { nonce: Vec::new(), ciphertext: Vec::new() },
                };
                let key = wrapping_key(passphrase, &wrapped)?;
                wrapped.sealed = seal(&key, master.as_ref(), &aad(&owner, &key_id, "master-wrap"))?;
                Some(wrapped)
            },
        };
        let vault = Vault {
            format: VAULT_FORMAT.into(),
            version: VERSION,
            provider: requested,
            owner: owner.clone(),
            key_id,
            check,
            wrapped_key,
        };
        atomic_file(
            &context.directory.join(VAULT_FILE),
            &serde_json::to_vec(&vault).map_err(|_| SecretError::InvalidData)?,
            true,
        )?;
        read_vault(&context)?.ok_or(SecretError::InvalidData)?
    };
    let master = match &input {
        UnlockInput::Keyring => provider.load(&owner, &vault.key_id)?,
        UnlockInput::Passphrase(passphrase) => {
            let wrapped = vault.wrapped_key.as_ref().ok_or(SecretError::InvalidData)?;
            let key = wrapping_key(passphrase, wrapped)?;
            let plaintext =
                unseal(&key, &wrapped.sealed, &aad(&owner, &vault.key_id, "master-wrap"))?;
            let mut master = Zeroizing::new([0; 32]);
            if plaintext.len() != 32 {
                return Err(SecretError::InvalidData);
            }
            master.copy_from_slice(&plaintext);
            master
        },
    };
    let check_key = derive(&master, &owner, b"ode/master-check/v1");
    let check = unseal(&check_key, &vault.check, &aad(&owner, &vault.key_id, "master-check"))?;
    if check.as_slice() != CHECK_VALUE {
        return Err(SecretError::InvalidData);
    }
    Ok(Arc::new(UnlockedAccount {
        context,
        owner,
        key_id: vault.key_id,
        master,
        _profile_lock: Some(lock),
        io: Mutex::new(()),
    }))
}

impl UnlockedAccount {
    pub fn context(&self) -> &SecretContext {
        &self.context
    }
    pub fn sdk_key(&self) -> Zeroizing<[u8; 32]> {
        derive(&self.master, &self.owner, b"ode/sdk-store/v1")
    }
    fn session_key(&self) -> Zeroizing<[u8; 32]> {
        derive(&self.master, &self.owner, b"ode/session-file/v1")
    }
    fn validate(&self, session: &Session) -> Result<(), SecretError> {
        if session.user_id().as_str() != self.context.user_id {
            return Err(SecretError::IdentityMismatch);
        }
        Ok(())
    }
    pub fn read_session(&self, path: &Path) -> Result<Session, SecretError> {
        self.decode_session(&read_bytes(path)?)
    }
    fn decode_session(&self, bytes: &[u8]) -> Result<Session, SecretError> {
        let envelope: SessionEnvelope =
            serde_json::from_slice(bytes).map_err(|_| SecretError::InvalidData)?;
        if envelope.format != SESSION_FORMAT {
            return Err(SecretError::InvalidData);
        }
        if envelope.version != VERSION {
            return Err(SecretError::UnsupportedVersion);
        }
        if envelope.key_id != self.key_id {
            return Err(SecretError::IdentityMismatch);
        }
        let plaintext = unseal(
            &self.session_key(),
            &envelope.sealed,
            &aad(&self.owner, &self.key_id, "session"),
        )?;
        let session = serde_json::from_slice(&plaintext).map_err(|_| SecretError::InvalidData)?;
        self.validate(&session)?;
        Ok(session)
    }
    fn encoded_session(&self, session: &Session) -> Result<Vec<u8>, SecretError> {
        self.validate(session)?;
        let plaintext =
            Zeroizing::new(serde_json::to_vec(session).map_err(|_| SecretError::InvalidData)?);
        let envelope = SessionEnvelope {
            format: SESSION_FORMAT.into(),
            version: VERSION,
            key_id: self.key_id.clone(),
            sealed: seal(
                &self.session_key(),
                &plaintext,
                &aad(&self.owner, &self.key_id, "session"),
            )?,
        };
        let encoded = serde_json::to_vec(&envelope).map_err(|_| SecretError::InvalidData)?;
        if encoded.len() as u64 > MAX_FILE_BYTES {
            return Err(SecretError::InvalidData);
        }
        Ok(encoded)
    }
    pub fn write_session(&self, path: &Path, session: &Session) -> Result<(), SecretError> {
        let _guard = self.io.lock().map_err(|_| SecretError::Storage)?;
        let original = if regular_file(path)?.is_some() {
            let bytes = read_bytes(path)?;
            self.decode_session(&bytes)?;
            Some(bytes)
        } else {
            None
        };
        let encoded = self.encoded_session(session)?;
        match &original {
            Some(bytes) if read_bytes(path)?.as_slice() != bytes.as_slice() => {
                return Err(SecretError::SessionChanged);
            },
            None if regular_file(path)?.is_some() => return Err(SecretError::SessionChanged),
            _ => {},
        }
        atomic_file(path, &encoded, original.is_none())?;
        if self.read_session(path)? != *session {
            return Err(SecretError::InvalidData);
        }
        Ok(())
    }
    /// Validate the entire account's token-file set before deleting any file.
    pub fn clear_sessions(&self, paths: &[&Path]) -> Result<(), SecretError> {
        let _guard = self.io.lock().map_err(|_| SecretError::Storage)?;
        let mut existing = std::collections::BTreeMap::new();
        for &path in paths {
            if existing.contains_key(path) || regular_file(path)?.is_none() {
                continue;
            }
            let bytes = read_bytes(path)?;
            self.decode_session(&bytes)?;
            existing.insert(path.to_path_buf(), bytes);
        }
        // Cooperating writers hold io; detect manual changes before beginning deletion as well.
        for (path, original) in &existing {
            if read_bytes(path)?.as_slice() != original.as_slice() {
                return Err(SecretError::SessionChanged);
            }
        }
        let mut parents = std::collections::BTreeSet::new();
        for path in existing.keys() {
            match fs::remove_file(path) {
                Ok(()) => {},
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                Err(_) => return Err(SecretError::Storage),
            }
            parents.insert(path.parent().ok_or(SecretError::Storage)?);
        }
        for parent in parents {
            sync_directory(parent)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn for_test(context: SecretContext) -> Arc<Self> {
        let context = normalize(context).expect("valid test account context");
        let binding = owner(&context);
        let mut hasher = Sha256::new();
        hasher.update(b"test-only-unlocked-account");
        hasher.update(binding.as_bytes());
        hasher.update(context.directory.to_string_lossy().as_bytes());
        let mut master = Zeroizing::new([0; 32]);
        master.copy_from_slice(&hasher.finalize());
        Arc::new(Self {
            owner: binding,
            context,
            key_id: hex(&master[..16]),
            master,
            _profile_lock: None,
            io: Mutex::new(()),
        })
    }
}

#[cfg(test)]
mod tests;
