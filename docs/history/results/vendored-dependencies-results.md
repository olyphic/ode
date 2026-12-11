---
kind: result
status: current
---

# Vendored dependency workflow acceptance

Validated on macOS ARM64 on 2026-11-28. This work changes maintenance tooling,
patch organization and documentation. Matrix SDK/SQLite remain 0.19.1; OpenTUI
Rust remains at `3a7a56cbfac57de0fa302d2379ea09ed3ae5fe80` and native remains
0.9.2. The maintained source trees, application Cargo requirements/lockfile,
native release hashes and header fingerprint are unchanged.

## Delivered workflow

- `cargo vendor-tool status` reports source/native pins and ordered patch IDs.
- `verify --fetch` acquires exact pinned public inputs and reproduces all three
  source trees byte for byte. CI uses the same command and no duplicate pins.
- `prepare` creates an isolated candidate, upstream change summary/diff and
  conflict report. Old/new pristine inputs are acquired for default comparisons.
- `replay` rebuilds candidate sources from ported ordered patches and retains
  the previous candidate snapshot for manual-edit recovery.
- `refresh` validates staged patches, inventories and sources before activating
  the new candidate tree and metadata together. Residual patches require actual
  rationale, removal conditions and test references before import.
- `import` checks the original active generation, obtains a writer lock, verifies
  staged sources again and replaces source/patch/manifest paths with rollback.
  Failed rollback retains recovery files. OpenTUI native metadata participates in
  the same import; native binary installation remains an explicit separate step.
- Nine purpose-oriented patches replace three combined patch files. Each records
  why it exists, upstream status, removal criteria and relevant behavior tests.
- `vendor/opentui-native.json` is the single native artifact inventory. The
  installer derives constants from it; tooling validates all supported platform
  digests, version and generated-header compatibility.

## Validation

| Check | Outcome |
| --- | --- |
| `cargo test -p ode-test-driver -p ode-opentui-setup --locked --quiet` | 72 passed; full-source round trip intentionally ignored here and run explicitly below; two unrelated Docker lifecycle fixtures ignored |
| `cargo test -p ode-test-driver --locked --lib vendor_tool::tests::pinned_sources_prepare_replay_refresh_import_roundtrip -- --ignored --exact` | Exactly one full-source test passed; both dependency families prepared, replayed, refreshed, imported and verified in a disposable checkout |
| `cargo vendor-tool verify --fetch` | Matrix SDK, SQLite and OpenTUI reproduce completely; native metadata and root binding requirement agree |
| Offline verification using Cargo's published archives and an OpenTUI checkout with a different HEAD | Passed; pinned committed source is independent of HEAD/dirty working files |
| Actual relative `target/...` candidates at current pins, for Matrix and OpenTUI | Prepare, replay and refresh passed; active dependency sources unchanged |
| `cargo clippy -p ode-test-driver -p ode-opentui-setup --all-targets --locked -- -D warnings` | Passed |
| Pinned rustfmt check, `git diff --check`, unchanged source/Cargo diff checks | Passed |

The source round trip compares every maintained source and patch byte and compares
manifest JSON semantically. It uses only pinned public source inputs, temporary
directories and Git; no account, homeserver, credential store or native install
is accessed. CI explicitly executes this test after fetching the pinned sources.

Fixture regressions cover patch order/conflicts, metadata validation, unsafe
archives, tree/inventory drift, refresh failure preservation, native pin errors,
binary/add/delete diffs, replay recovery, stale imports, writer locking and
partial-activation rollback. Existing test-driver subprocess safety tests also pass.

## Review corrections and limits

An independent agent reviewed source verification, native consistency, acquisition,
candidate operations and recovery. Corrections include writer serialization,
generation capture before preparation, staged import re-verification, attempt-all
rollback with retained backups, preservation of reviewed patch metadata and
portable Git diff capture. A final review correction stages `candidate.json`
alongside the refreshed source tree, avoiding partial activation on metadata errors.

Real-source checks found Git could silently skip patches when a candidate lived
inside the checkout: relative ceilings were ignored, and a ceiling equal to the
current directory did not stop parent repository discovery. Git commands now use
a canonical absolute working directory and its parent as the discovery ceiling.
A regression includes an actual `diff --git` header and a relative candidate path.

Automatic acquisition currently requires Linux/macOS subprocess ownership.
Windows uses supplied archives/checkouts for offline operation; this work does
not claim native Windows execution validation. Linux execution is configured in
CI and was not rerun locally. Upstream API/behavior changes still require human
review and the documented runtime regression matrix. Header/version checks alone
do not prove ABI compatibility. No upstream SDK/OpenTUI upgrade, application
release rebuild or new application/widget/PTY runtime validation is claimed:
their maintained source and native artifacts did not change.

See the [operator guide](../../guides/vendored-dependencies.md) for current commands
and the [completed plan](../../planning/vendored-dependencies.md) for scope.
