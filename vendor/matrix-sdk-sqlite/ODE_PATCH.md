# Ode encrypted-store boundaries

This is crates.io `matrix-sdk-sqlite` 0.19.1 under Apache-2.0. The complete
source/manifest delta is in `../matrix-sdk-sqlite.patch`; `../patches.json`
records the pinned archive and modified files. No SDK version upgrade is bundled.

The opt-in `ode-encrypted-store` feature supplies:

- `crypto_guard.rs`: read-only protected-store probing and guarded private-crypto
  opening, authenticating the saved raw key and expected Matrix account before
  any cache conversion. Existing nonempty plaintext private-crypto databases are
  rejected unchanged. Session/crypto key derivations remain unchanged.
- `cache_conversion`: closed, plaintext state v16 / event v18 / media v2 stores
  can be copied into fresh encrypted destinations using exact schema/codecs.
  Source connections are read-only and include committed WAL state. Destinations
  never copy plaintext pages/freelists. Unknown/altered schemas, keyed sources,
  unsupported metadata, keys and corrupt records fail closed. ROWIDs, chunk
  topology, queue dependencies and protection/retention metadata are preserved.
- Read-only cache cipher/format/schema/record authentication before the app calls
  SDK constructors, which otherwise can migrate schemas before key validation.
- State custom-value APIs use the record codec under this feature, including
  decode-before-mutation for previous values. Other feature combinations retain
  upstream behavior. This is for fresh Ode generations, not an in-place upgrade
  of arbitrary preexisting SDK-keyed custom-value formats.

Ode's `crates/matrix-store` owns separate account-derived keys, both-root locks,
source stability checks, staged-generation publication, plaintext-source cleanup
and missing-vault protection. Its manifest authenticates account/generation,
not absolute paths, so intact relocated stores remain usable with their keys.
The sole user's one-time conversion is scheduled for removal after their retained
profiles are verified; see `../../docs/cache-converter-retirement.md`.

This is SDK record encryption and keyed lookups, not SQLCipher/full-file
protection. Operational SQLite metadata, file sizes, some ordering/retention
fields, user exports, logs and active decoder inputs remain outside the encrypted
record boundary. See `../../docs/cache-privacy-policy.md` and
`../../docs/secrets.md`. Plaintext deletion is not forensic erasure.

Coverage includes SDK state/event/media roundtrips and corruption/unknown-schema
checks, plus the app's generation interruption, committed-WAL, partial-cleanup,
wrong-key/root, lost-vault, relocation, actual profile-lock ownership and normal
terminal restoration cases. The SDK's two upstream test-vector database fixtures
are absent from the published crate, so broad local/CI SDK tests explicitly skip
only `crypto_store::tests::test_open_test_vector_store` and
`crypto_store::tests::test_open_test_vector_encrypted_store`.
