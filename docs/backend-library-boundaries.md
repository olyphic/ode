# Backend library boundaries

Wave 4 is split into independently validated changes. The first slice, **4A.1**,
replaces external production-source inclusion with reusable production libraries.
It does not complete the later command/event and UI-publishing extraction.

Status: **4A.1 complete**, production revision `e1571e9`, validated locally on
2026-11-21. No gallery rendering behavior or trust/account UI is changed.

## Shared credential provider

`crates/credential-store` is the production `ode-credential-store` library. The
application uses its `NativeProvider`, `Provider` contract, and `SecretError`.
Provider implementation and disposable native tests now compile in one canonical
crate. The former `tests/native-credentials` source adapter is removed; that
directory retains only the isolated Linux fixture infrastructure.

The public contract preserves missing-key and unavailable-store distinctions,
zeroized key handling, existing OS service/key naming, and refusal to overwrite
an existing credential. Vault-file encoding, key derivation, passphrase handling,
profile locks, and session persistence remain application responsibilities.
Private hex/random helpers are not public API.

This library has no Matrix SDK or OpenTUI dependency. Its native test names remain
`provider::tests::*`; Linux and Windows drivers still verify exact test execution
and bounded cleanup. Moving the implementation must not turn credential-store CI
into an application/UI build or duplicate native tests in the application crate.

## Shared Matrix store opener

`crates/matrix-store` is the production `ode-matrix-store` library. Its public
surface is `StorePaths`, `open`, and `has_encrypted_crypto`. `StorePaths` supplies
the real account ID and existing database locations, without depending on
`ApplicationSettings`. The application converts its settings at the worker
boundary; Tuwunel tests construct the same real API value directly. They no longer
declare a shadow settings type or compile an included application source file.

The opener still validates encrypted crypto first, before opening state, event,
or media caches. Existing cache schema/encryption policy and the SDK's
single-process configuration are preserved. The caller must durably save the
vault key and retain the exclusive account/profile lease; extraction does not
change those ownership requirements. Existing crypto/store tests move with the
implementation. A public-API regression also verifies that wrong keys or account
IDs cannot mutate a saved identity or initialize other caches.

This library depends on the pinned workspace Matrix SDK and SQLite patches,
without introducing OpenTUI. It can be built/tested with the real-server scenarios
independently of terminal setup.

## Remaining command and publishing boundary (4A.2)

The current `frontend/model.rs` values and `frontend/backend.rs` operations remain
in the frontend. Moving the whole module graph into a library would not by itself
remove the direct `AppProxy` dependency. Image/video/recovery services, command
admission, and the terminal bell also cross that boundary and need explicit
ownership.

The next extraction should establish typed commands/events and a bounded event
sink with distinct full/closed outcomes. Keep the existing retry behavior,
latest-value coalescing, ordered operations, shutdown/refresh ownership, and
snapshot reuse under backpressure. A frontend adapter can translate published
events and bell requests into OpenTUI operations. An unbounded forwarding queue
would weaken the resource limits established in earlier waves.

Agree on that interface before moving consumers. Keep internal room/message
state private where possible, and do not expose UI implementation details through
configuration. Validate ordering, backpressure, cancellation, and account/store
lifetime with the existing production and terminal regressions.

## Deferred compatibility report

[Element X gallery rendering](gallery-rendering-followup.md) is recorded separately.
Its receiving/rendering implementation is not part of these library extractions.

## Validation record

- Workspace: **762 passed, zero failed, 54 ignored**. All five original store tests
  moved with the implementation; the public opener boundary test adds one case.
  The six duplicate native-provider cases formerly compiled in the app are gone;
  their canonical ignored cases remain in the credential library.
- Strict workspace Clippy, pinned-nightly formatting, and the existing headless
  build pass. Cargo.lock changes only first-party package/dependency edges.
- All **seven** account/config terminal scenarios pass against the rebuilt app:
  onboarding, account switch/logout/removal, recovery, vault restart/locking,
  XDG config discovery, and macOS config layering.
- The disposable real Tuwunel scenario passes (5.979 seconds), including encrypted
  store restart and historical decryption, using the compiled store library.
- All **nine** real Linux Secret Service checks pass in the isolated unprivileged
  Docker fixture. Its summary confirms the existing locked-key check, removal of
  the persisted disposable item, fixture cleanup, and a successful child exit.
  The reused local fixture image had a retired shell entrypoint; this run
  explicitly invoked the current Rust driver instead.
- Dependency trees confirm no Matrix/OpenTUI dependency in `ode-credential-store`
  and no OpenTUI dependency in `ode-matrix-store`. No external test source-file
  inclusion remains.

Local logs/artifacts are under `target/wave4a1-*`, including workspace/Clippy/
headless checks, the seven terminal records, Tuwunel records, dependency trees,
and the sanitized Linux proof. Windows workflow/script package references were
updated and reviewed; native Windows execution and hosted CI were not performed.
The release executable remains the Wave 3 build; this slice rebuilt and validated
the debug application.
