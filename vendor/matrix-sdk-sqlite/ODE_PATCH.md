# Ode encrypted crypto-store guard

This is the crates.io `matrix-sdk-sqlite` 0.19.1 source, retained under its Apache-2.0 license.
The complete source/manifest delta is recorded in
[`../matrix-sdk-sqlite.patch`](../matrix-sdk-sqlite.patch). The checksum-pinned
inventory and Rust reproduction check are documented in [`../README.md`](../README.md).
The opt-in `ode-encrypted-store` feature adds `crypto_guard.rs` and two public helpers:

- `SqliteCryptoStore::has_encrypted_store(directory)` probes existing cipher metadata read-only.
- `SqliteCryptoStore::open_encrypted(directory, key, expected_user)` opens a fresh or already keyed
  store, checking the saved key and account identity. Existing nonempty plaintext stores are
  rejected unchanged before the SDK can add a cipher. This build contains no migration path.

The wrapping key must already be durably stored in the account vault, and callers must hold the
account guard. Initialization uses a private file and a short-lived file lock. Metadata reads
allow a bounded wait for SQLite handles that finish closing asynchronously.

State, event-cache and media stores remain separate and unencrypted. This is record encryption
of private SDK crypto material, not SQLCipher or full-filesystem encryption.

Regression coverage in `crypto_guard.rs` and Ode's `src/secure_store.rs` checks encrypted reopen,
real Olm sessions, private cross-signing seeds, Megolm room-key decryption, wrong keys/accounts,
plaintext rejection, malformed metadata, symlinks and compatibility with existing media caches.
