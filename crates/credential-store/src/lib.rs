//! Target-native storage for account-vault wrapping keys.
//!
//! The application and disposable native tests use this same implementation.
//! This crate does not depend on the Matrix SDK or terminal UI.
mod provider;
mod types;

pub use provider::{NativeProvider, Provider};
pub use types::SecretError;
use types::hex;
#[cfg(test)]
use types::random;
