# Ode encrypted-store boundaries

This is crates.io `matrix-sdk-sqlite` 0.19.1 under Apache-2.0. The complete
source/manifest delta is in `../matrix-sdk-sqlite.patch`; `../patches.json`
records the pinned archive and modified files. No SDK version upgrade is bundled.

The opt-in `ode-encrypted-store` feature supplies:

- `crypto_guard.rs`: read-only protected-store probing and guarded private-crypto
  opening, authenticating the saved raw key and expected Matrix account before
  persistent cache opening. Existing nonempty plaintext private-crypto databases
  are rejected unchanged. Session/crypto key derivations remain unchanged.
- `encrypted_cache`: canonical state v16 / event v18 / media v2 schemas for fresh
  encrypted initialization and read-only existing-store validation. The initializer
  accepts only a new destination and rejects existing files or SQLite sidecars;
  it has no source/import argument, plaintext parser, row copier or transformation
  path. Unknown/altered schemas, missing format markers, wrong keys and corrupt
  protected records fail closed before SDK constructors can migrate schemas.
- The permanent encrypted format remains unchanged: the same `ode_cache_format`
  value, SDK cipher export and encoded payloads, schema, and key domains continue
  to open already secured profiles. Removing the one-time converter does not
  reinterpret or reset their records.
- State custom-value APIs use the record codec under this feature, including
  decode-before-mutation for previous values. Other feature combinations retain
  upstream behavior. This is for fresh Ode generations, not an in-place upgrade
  of arbitrary preexisting SDK-keyed custom-value formats.

Ode's `crates/matrix-store` owns separate account-derived keys, both-root locks,
encrypted-generation publication, cleanup of owned incomplete initialization,
and missing-vault protection. Its manifest authenticates account/generation,
not absolute paths, so intact relocated stores remain usable with their keys.
The sole user's retained profile was converted and verified before retiring the
one-time plaintext converter; the completed operational gate and removal record
belong to `../../docs/history/results/cache-converter-retirement.md` and the hardening results.
Ordinary upstream SDK schema migrations remain dependency behavior; they are
not removed with Ode's retired plaintext-to-encrypted conversion path.

This is SDK record encryption and keyed lookups, not SQLCipher/full-file
protection. Operational SQLite metadata, file sizes, some ordering/retention
fields, user exports, logs and active decoder inputs remain outside the encrypted
record boundary. See `../../docs/architecture/cache-privacy-policy.md` and
`../../docs/guides/accounts-and-security.md`. Plaintext deletion is not forensic erasure.

Coverage includes fresh initialization, encrypted state/event/media reopening,
queue/dependent-request and protected-media restoration, wrong keys, malformed
schema/format/payload rejection, and existing-destination/sidecar refusal.
Historical conversion-specific parity coverage is retired with that converter;
its pre-removal results remain in the hardening record. App regressions retain
encrypted-generation interruption, account isolation, lost-vault protection,
relocation, profile-lock ownership and normal terminal restoration cases.
The SDK's two upstream test-vector database fixtures are absent from the published
crate, so broad local/CI SDK tests explicitly skip only
`crypto_store::tests::test_open_test_vector_store` and
`crypto_store::tests::test_open_test_vector_encrypted_store`.
