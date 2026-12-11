---
kind: guide
status: current
---

# Maintaining vendored dependencies

Run these commands from the repository root. The Rust helper builds without the
application or an installed OpenTUI native library; Git and curl provide source
acquisition. Preparing or verifying a dependency reads upstream code as data. It
does not build downloaded sources or run upstream scripts.

Automatic acquisition currently runs on macOS/Linux, where the driver can own
and clean up subprocess descendants. On Windows, supply downloaded archives
with `--archives` and an existing Git checkout with `--source`; offline source
verification, candidate preparation, replay and refresh use portable Git operations.

## Everyday commands

```sh
cargo vendor-tool status
cargo vendor-tool verify --fetch
```

`status` lists the maintained dependencies and their ordered patches. `verify`
reproduces their sources from the pinned upstream inputs and compares every
maintained file, including unchanged files. `--fetch` acquires the exact inputs
in `target/vendor-cache`; subsequent checks can reuse that cache. It does not
choose newer dependency versions.

For explicitly supplied, offline inputs:

```sh
cargo vendor-tool verify matrix --archives /absolute/path/to/crate-archives
cargo vendor-tool verify opentui --source /absolute/path/to/opentui-checkout
```

The archives must match the checksums in `vendor/patches.json`. The OpenTUI
checkout must contain the exact pinned revision; verification reads committed
Git objects rather than its working tree. Checksum failures, patch conflicts,
missing files, unexplained omissions, and unrecorded source changes fail the
check. Source reproduction does not establish runtime correctness.

## What we maintain

| Component | Upstream input | Maintained files and metadata |
| --- | --- | --- |
| Matrix SDK | Published `.crate` archive | `vendor/matrix-sdk`, `vendor/patches.json`, `vendor/patches/matrix-sdk/` |
| Matrix SQLite backend | Published `.crate` archive | `vendor/matrix-sdk-sqlite`, `vendor/patches.json`, `vendor/patches/matrix-sdk-sqlite/` |
| OpenTUI Rust bindings and fixtures | Exact Git revision, sparse source selection | `vendor/opentui`, `vendor/opentui-pin.json`, `vendor/patches/opentui/` |
| OpenTUI native release | Platform release archives | `vendor/opentui-native.json`; installed cache in `.opentui/native` |

The Matrix pair is upgraded together by `prepare matrix`. OpenTUI's Rust source
and native release have separate provenance and must remain compatible. The
native files are an installed build input, not another patched source tree.

Cargo features such as mlua's `vendored` Lua and the Secret Service dependency's
`vendored` feature compile dependency-managed source. They do not represent local
Ode patch stacks. Their versions are managed through Cargo manifests/lockfiles.

Each source patch has an ID, path, description, rationale, upstream status and
reference, removal condition, and test references in its manifest. Array order
is application order. Paths are relative to `vendor/`. Packaging omissions must
have explicit reasons; source changes cannot be hidden as packaging exclusions.

## Prepare an upgrade

Start on a clean branch or worktree so the eventual import is easy to review and
revert. Choose an upstream release/revision after reading its release notes.
The following commands prepare candidates; they do not upgrade the application:

```sh
cargo vendor-tool prepare matrix --version <version> --output target/matrix-upgrade
cargo vendor-tool prepare opentui --revision <full-commit-sha> --output target/opentui-upgrade
```

Use `--archives DIR` for already downloaded Matrix archives or `--source DIR`
for a local OpenTUI Git checkout. Use a new output directory for each attempt.
Read the generated candidate report and inspect the upstream changes before
resolving conflicts. The candidate contains pristine upstream input and a source
tree with the existing patches attempted in order. A successful preparation only
means patch application succeeded; upstream semantics may still have changed.

Read `REVIEW.md`. Editable sources are in `<candidate>/vendor/<component>`;
patch files are in `<candidate>/vendor/patches/<component>`, with their metadata
in `<candidate>/vendor/patches.json` or `opentui-pin.json`. Matrix archives are
retained in `<candidate>/archives`. OpenTUI's `source.json` refers to the supplied
or cached Git object store, which must remain available until import.
`UPSTREAM.md` lists changed upstream source paths and review requirements;
`UPSTREAM.diff` compares pristine old/new selected sources. Automatic acquisition
retains both revisions for this comparison. With supplied offline inputs, include
the old archives/revision too; the report explicitly identifies missing old input.

Port each local behavior or replace it with a suitable upstream API. Resolve
conflicts in the candidate, preserve patch boundaries and metadata, and account
for changed manifests, new fixtures, removed upstream files, and feature gates.
Then regenerate the candidate patch stack explicitly:

```sh
cargo vendor-tool refresh matrix --candidate target/matrix-upgrade
cargo vendor-tool import matrix --candidate target/matrix-upgrade
# For OpenTUI use `opentui` and target/opentui-upgrade instead.
cargo vendor-tool verify --fetch
git diff --stat
git diff -- Cargo.toml Cargo.lock vendor/patches.json vendor/opentui-pin.json
```

If preparation reports a conflict, edit the conflicting patch files, then run
`cargo vendor-tool replay <target> --candidate <directory>`. Replay rebuilds the
candidate sources from pristine input plus the complete stack and retains the
previous candidate snapshot for recovering manual edits. It leaves the existing
candidate source intact if a patch still conflicts. After successful replay, make
any further source edits and run `refresh`.

Refresh preserves the existing behavior patches. Additional source edits become
`99-local-adjustments.patch`; fill in its rationale, removal condition and actual
test references in the candidate manifest before import. A new source path also
requires explicitly adding it to the candidate's `patched_files` inventory.
Fold adjustments into their owning behavior patches where practical, replay,
and refresh again. Import rejects unfinished `TODO:` patch metadata.

`refresh` records reviewed candidate edits; it is not a way to bypass a failing
verification. `import` validates and stages the candidate before replacement.
Review the complete Git diff after import, including Cargo version requirements
and lockfile resolution. Source import is distinct from application acceptance:
run the behavior checks below before committing an upgrade.

## Change or remove a local patch

Use the same candidate workflow at the currently pinned version/revision to edit
an existing patch without taking an upstream upgrade. Make the change in the
candidate source, update its rationale and tests, refresh, import, and verify.
Keep unrelated fixes in separate patch entries.

When upstream implements a behavior, compare its contract with Ode's required
behavior and run the corresponding regressions. Remove the redundant local
changes and their patch entry, preserve any still-needed changes, and update
feature declarations/call sites where the upstream API replaces ours. Record the
upstream issue, PR, or release reference. A patch that still applies cleanly is
not evidence that it remains necessary.

## OpenTUI Rust/native compatibility

`vendor/opentui-pin.json` owns the Rust source revision and retained fixture
paths. `vendor/opentui-native.json` owns the native release version, per-platform
archive SHA-256 digests, and expected header FNV-1a64. The standalone installer
consumes the native manifest; CI must not repeat those pins.

For a Rust-only change using the same generated ABI and header, keep the native
release unchanged. For an upstream ABI/header change, review the generated
`opentui-sys` declarations and header fingerprint, select matching native release
artifacts, and update all supported platform archive checksums together. Include
conformance fixtures required by the new Rust snapshot. Do not change only a
version string or accept a mismatched header to make a build pass.

Edit the candidate's `vendor/opentui-native.json` alongside a binding upgrade;
it is validated and imported with that candidate. Import does not install native
binaries. Update the root Cargo requirement and lockfile as part of the reviewed
upgrade, then install the matching native artifacts before building the application.

Install/test a candidate native release in an isolated destination, following the
[native bootstrap guide](../../tools/opentui-setup/README.md). The installer
verifies archives and headers and preserves an existing installation on failed
replacement. Native consistency checks complement runtime widget/PTY checks;
they do not prove complete ABI compatibility.

Serialize native setup/build operations and application compilation in a shared
checkout/target directory. Parallel agents may inspect sources and documentation,
but one coordinator owns the native installation and build at a time. Use
separate worktrees and target/native directories for independent builds.

## Validation and acceptance

First run the lightweight tool and source-integrity checks:

```sh
cargo test -p ode-test-driver --locked
cargo test -p ode-opentui-setup --locked
cargo vendor-tool verify --fetch
cargo test -p ode-test-driver --locked --lib \
  vendor_tool::tests::pinned_sources_prepare_replay_refresh_import_roundtrip \
  -- --ignored --exact
cargo +nightly-2026-11-20 fmt --all -- --check
```

The explicit round-trip test uses the fetched public source inputs, copies the
maintained trees into a disposable checkout, runs prepare/replay/refresh/import
for both dependency families, and compares every source/patch byte and metadata.
It never imports into the developer checkout or accesses an account/native install.
CI runs it after pinned-source verification.

For dependency upgrades or behavioral patch changes, also run:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --locked --bin ode
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/vendor-terminal"
cargo run -p ode-test-driver --locked -- tuwunel
```

The [patch coverage inventory](../../vendor/README.md#behavior-regression-coverage)
identifies focused Matrix refresh, queue, retention, and encrypted-store tests.
OpenTUI changes additionally need affected actual-widget, ownership/collectability,
focus/chord, palette, image, scrolling, and native PTY scenarios. Review upstream
behavior when Ode-specific features are disabled. Run affected SQLite standalone
tests as described in [CONTRIBUTING](../../CONTRIBUTING.md#tests).

Follow [fixture isolation and test-driver rules](../../CONTRIBUTING.md#automated-integration-coverage):
temporary HOME/XDG roots, synthetic accounts, disposable passphrase stores, and
fresh local servers. Never test against a personal account or desktop keychain.
Record the exact source revision, commands, outcomes, and untested platform limits
in the change's evidence. Linux and Windows runtime claims require those platforms.

## Failure and recovery

An acquisition, preparation, or refresh failure leaves the active dependency
trees unchanged. Keep a conflicted candidate for inspection or start again in a
new output directory. Do not clear checksums, exclusions, or changed-file
inventories merely to silence a verification failure.

If import fails, read its recovery message before removing temporary files or
backups. After a successful but unwanted import, revert the reviewed dependency
change through Git, including source, patches, metadata, Cargo manifests and
lockfile as one unit. Preserve unrelated work. Source rollback does not replace
the native installation; reinstall the restored native pin with the bootstrap
tool when necessary.
