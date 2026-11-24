---
kind: architecture
status: current
---

# Backend library boundaries

Wave 4 is split into independently validated changes. **4A.1** replaces external
production-source inclusion with reusable production libraries. **4A.2** moves
commands/events and chat services outside the frontend behind a publication seam.

Status: **4A.1 complete**, production revision `e1571e9`, validated locally on
2026-11-21. No gallery rendering behavior or trust/account UI is changed.

Status: **4A.2 complete**, production revision `406c6e9`, validated locally on
2026-11-21. Test-readiness correction `eb7d84f` does not change application
behavior. This slice keeps the existing queue and shutdown policies.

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

## Command and publishing boundary (4A.2)

`src/backend` owns commands/events and projected values (`model`), command
admission (`command_queue`), the Matrix command/snapshot runtime (`runtime`),
image/video/poster/cache/recovery services, logout, and upload limits. These
modules remain crate-private in the application; the seam supports direct backend
tests and future extraction without making internal room state public API.

`Publisher` shares an `Arc<dyn EventSink>`. The sink accepts typed `BackendEvent`
values and reports `PublishError::Full` or `Closed`; bells are an explicit sink
operation. `frontend/publisher.rs` adapts these operations directly to the existing
OpenTUI `AppProxy.send` and `post` calls. There is no second queue or forwarding
task. Backend producers retain command outcomes while retrying a full sink every
20 ms; a closed sink ends delivery, and dropping the future cancels its retry.
The original queue capacities, coalescing, ordering, and task ownership remain.

Snapshot construction still follows store revisions and explicit typing expiry.
Full-mailbox retries reuse the pending snapshot without rebuilding it. Bells stay
best effort, matching the previous runtime's behavior. Backend shutdown still
aborts owned observers and drains command/service ownership before releasing
account resources.

Native image widgets live in `frontend/media.rs`; authenticated fetching, decoding,
normalization, validation, and cache policy stay in `backend/media.rs`. Production
backend modules have no OpenTUI imports. Existing native integration tests retain
explicit `TestApp` use under `cfg(test)`, alongside five new renderer-free transport
tests. Private frontend imports refer to the canonical backend modules rather than
compiling duplicate definitions.

## Deferred compatibility report

[Element X gallery rendering](../history/results/gallery-rendering-followup.md) is recorded separately.
Its receiving/rendering implementation is not part of these library extractions.

## 4A.1 validation record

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

## 4A.2 validation record

- Workspace: **767 passed, zero failed, 54 ignored**. Five new renderer-free
  transport tests cover the consumer's bound, shared publisher clones, retained
  send outcomes under backpressure, closure, cancellation, and bell outcomes.
  Existing queue ordering/coalescing, snapshot construction counters, typing
  deadlines, native adapter/backpressure, and service cleanup tests remain.
- Strict workspace Clippy, pinned-nightly formatting, and the existing headless
  check pass. The debug app was rebuilt from the integrated source.
- All **37 unique terminal scenarios** were validated against that app. The
  initial full run passed 36 and exposed a readiness race in upload preflight:
  after Escape, the draft visible behind the closing modal could satisfy the
  test before the modal disappeared. The test now explicitly waits for closure;
  its rejection, no-upload/no-send, draft, and no-queued-file assertions remain.
  The corrected scenario passed three consecutive isolated driver runs. Original
  failure artifacts remain separate from the successful rechecks.
- Real Tuwunel integration passes (5.934 seconds), with disposable server cleanup.
- Production backend modules no longer import OpenTUI; frontend publication uses
  its existing mailbox directly. There are no new forwarding buffers/tasks,
  configuration keys, dependency changes, SDK patches, or gallery features.

Local artifacts are under `target/wave4a2-*`; `wave4a2-final-validation.json`
records the initial 36/37 result and the three corrected preflight runs explicitly.
The full-suite and focused-run JSON records retain exact names and cleanup
outcomes. Hosted CI and native Windows execution were not performed. The native
credential-provider implementation is unchanged from 4A.1; its Linux checks were
not repeated in this slice. Release remains the Wave 3 executable; validation here
used the fresh debug app.

At the 4A.2 checkpoint, trust/account UX (4B) and broader portability validation
(4C) had not started. Both are now implemented; the
[hardening plan](../history/results/backend-hardening-plan.md#wave-4-core-boundaries-trust-ux-and-portability)
and [platform record](../history/results/wave4-platform-validation.md) retain their later results.
No additional performance tuning was included in 4A.2.
