//! Shared error and key utilities for the vault and native provider tests.
#[cfg(test)]
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error("This account is busy in ode. Wait a moment or close another ode process, then retry.")]
    AccountBusy,
    #[error("The account's secure files could not be accessed.")]
    Storage,
    #[error("The account's secure files are invalid or damaged.")]
    InvalidData,
    #[error("This account uses an unsupported secure-file version.")]
    UnsupportedVersion,
    #[error("The saved key belongs to a different Matrix account or homeserver.")]
    IdentityMismatch,
    #[error("Use the unlock method already configured for this account.")]
    ProviderMismatch,
    #[error("The system keyring could not be accessed. Unlock it and try again.")]
    KeyringUnavailable,
    #[error("The saved account key could not be found in the system keyring.")]
    MissingKey,
    #[error("The account could not be unlocked. Check the passphrase and try again.")]
    UnlockFailed,
    #[error("Use at least 12 characters for the account's local passphrase.")]
    WeakPassphrase,
    #[error("Secure random data could not be generated.")]
    Random,
    #[error("No saved session was found.")]
    SessionMissing,
    #[error("The saved session changed during this operation. Try again.")]
    SessionChanged,
}

pub(super) fn hex(bytes: &[u8]) -> String {
    const CHARS: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        value.push(CHARS[(byte >> 4) as usize] as char);
        value.push(CHARS[(byte & 15) as usize] as char);
    }
    value
}
#[cfg(test)]
pub(super) fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, SecretError> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(bytes.as_mut()).map_err(|_| SecretError::Random)?;
    Ok(bytes)
}
