//! Shared error and key utilities for the vault and native provider tests.
pub use ode_credential_store::SecretError;
use zeroize::Zeroizing;

pub(super) fn hex(bytes: &[u8]) -> String {
    const CHARS: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        value.push(CHARS[(byte >> 4) as usize] as char);
        value.push(CHARS[(byte & 15) as usize] as char);
    }
    value
}
pub(super) fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, SecretError> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(bytes.as_mut()).map_err(|_| SecretError::Random)?;
    Ok(bytes)
}
