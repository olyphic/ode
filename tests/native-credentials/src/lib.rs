//! Native tests compile the production provider and its error/key helpers directly.
//! No Matrix SDK, OpenTUI, mock credential store, or test-only provider is involved.
#![cfg(test)]

#[path = "../../../src/secrets/provider.rs"]
mod provider;
#[path = "../../../src/secrets/types.rs"]
mod types;

pub use types::SecretError;
use types::{hex, random};
