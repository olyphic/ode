//! Explicit target-native credential stores; never use keyring-core's insecure test default.
use keyring_core::Entry;
use keyring_core::api::CredentialStoreApi;
use zeroize::{Zeroize, Zeroizing};

use super::{SecretError, hex};

/// Account-scoped wrapping-key access, including duplicate-write protection.
pub trait Provider {
    fn load(&self, owner: &str, key_id: &str) -> Result<Zeroizing<[u8; 32]>, SecretError>;
    fn store(&self, owner: &str, key_id: &str, key: &[u8; 32]) -> Result<(), SecretError>;
}

/// The explicit platform-native provider; unavailable stores fail closed.
pub struct NativeProvider;
const SERVICE: &str = "org.ode.matrix.account-vault.v1";

fn read_error(mut error: keyring_core::Error) -> SecretError {
    if let keyring_core::Error::BadEncoding(bytes) = &mut error {
        bytes.zeroize();
    }
    if matches!(error, keyring_core::Error::NoEntry) {
        SecretError::MissingKey
    } else {
        SecretError::KeyringUnavailable
    }
}

fn entry(owner: &str, key_id: &str) -> Result<Entry, SecretError> {
    let user = format!("{owner}:{key_id}");
    #[cfg(target_os = "macos")]
    return apple_native_keyring_store::keychain::Store::new()
        .and_then(|store| store.build(SERVICE, &user, None))
        .map_err(|_| SecretError::KeyringUnavailable);
    #[cfg(target_os = "windows")]
    return windows_native_keyring_store::Store::new()
        .and_then(|store| {
            store.build(
                SERVICE,
                &user,
                Some(&std::collections::HashMap::from([("persistence", "Local")])),
            )
        })
        .map_err(|_| SecretError::KeyringUnavailable);
    #[cfg(target_os = "linux")]
    return dbus_secret_service_keyring_store::Store::new()
        .and_then(|store| store.build(SERVICE, &user, None))
        .map_err(|_| SecretError::KeyringUnavailable);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = user;
        Err(SecretError::KeyringUnavailable)
    }
}

impl Provider for NativeProvider {
    fn load(&self, owner: &str, key_id: &str) -> Result<Zeroizing<[u8; 32]>, SecretError> {
        let password = entry(owner, key_id)?
            .get_password()
            .map(Zeroizing::new)
            .map_err(read_error)?;
        if password.len() != 64 {
            return Err(SecretError::InvalidData);
        }
        let mut key = Zeroizing::new([0; 32]);
        for (index, pair) in password.as_bytes().chunks_exact(2).enumerate() {
            let high = (pair[0] as char).to_digit(16).ok_or(SecretError::InvalidData)?;
            let low = (pair[1] as char).to_digit(16).ok_or(SecretError::InvalidData)?;
            key[index] = ((high << 4) | low) as u8;
        }
        Ok(key)
    }

    fn store(&self, owner: &str, key_id: &str, key: &[u8; 32]) -> Result<(), SecretError> {
        let entry = entry(owner, key_id)?;
        match entry.get_password() {
            Err(keyring_core::Error::NoEntry) => {},
            Ok(mut password) => {
                password.zeroize();
                return Err(SecretError::InvalidData);
            },
            Err(error) => return Err(read_error(error)),
        }
        // UTF-8 encoding is necessary for Secret Service implementations backed by KDE Wallet.
        let password = Zeroizing::new(hex(key));
        entry
            .set_password(password.as_str())
            .map_err(|_| SecretError::KeyringUnavailable)
    }
}

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
