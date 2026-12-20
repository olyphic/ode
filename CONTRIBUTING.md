<!-- Modified for ode in 2026; derived from iamb. See NOTICE for attribution. -->
# Contributing to ode

Start with the [documentation guide](docs/README.md) for current status and the
roles of plans, contracts, user documentation and historical evidence.

Keyboard work follows the [configurable foundation plan](docs/planning/keyboard-foundation.md).
Read the [keyboard migration guidance for agents](docs/guides/keyboard-migration.md)
when fixing known or newly discovered action, scope, routing or shortcut inconsistencies.
The [Lua configuration and application-data plan](docs/planning/lua-configuration.md)
records the accepted configuration/account-registry cutover. Runtime configuration
is Lua; TOML/JSON remains available for explicit migration and inspection.

The [continuous history scrolling plan](docs/planning/infinite-scroll.md) owns
automatic bidirectional loading, viewport anchoring and bounded visible-history
retention. Preserve the timeline and projection-retention contracts for this work.

The [message presentation plan](docs/planning/message-presentation.md) owns the
current queue: S0–S6 is locally validated; S7 richer media is next. The
[disclosure design](docs/planning/progressive-disclosure.md) separates delivered core
interactions from future design intent. The [baseline rendering audit](docs/history/audits/matrix-rendering-audit.md)
preserves original findings and stable audit IDs; its old gap rows are not the
current backlog. The [event catalog](docs/architecture/matrix-event-catalog.json) records pinned
protocol types and feature gates.

The [backend hardening plan](docs/history/results/backend-hardening-plan.md) records completed
architecture waves, worktree boundaries, execution evidence and remaining
platform/maintenance limits. Use current integration checkpoints for new work;
old branch names and bases are historical execution examples.

## Building

Prepare the native artifacts once before `cargo build`:

```sh
cargo run -p ode-opentui-setup --locked --
cargo run -p ode-opentui-setup --locked -- --audio-helper
cargo build --locked
```

Audio preparation builds a separately pinned decoder/helper and its matching
relink sources. macOS needs Apple's command-line tools and `make`; Linux needs
Zig, `make`, `pkg-config` and ALSA development headers. Windows consumes a target
decoder prefix prepared on a POSIX host before building the helper with MSVC.
See [native audio preparation](tools/audio-native/README.md) for exact commands.
The app build verifies the prepared artifacts and never downloads or recursively
builds a helper from its build script. After changing helper/build sources, rerun
`--audio-helper`; `--audio-helper --verify` checks them without network or builds.

## Pull Requests

When making changes to `ode`, please make sure to:

- Add new tests for fixed bugs and new features whenever possible
- Add new documentation with new features

If you're adding a large amount of new code, please make sure to look at a test
coverage report and ensure that your tests sufficiently cover your changes.

You can generate an HTML report with [cargo-tarpaulin] by running:

```
% cargo tarpaulin --avoid-cfg-tarpaulin --out html
```

## Tests

You can run the unit tests and documentation tests using `cargo test --workspace --locked`.

Formatting uses a pinned nightly rustfmt, including the shared import-grouping
rules. Use the same version as CI:

```sh
rustup toolchain install nightly-2026-11-20 --profile minimal --component rustfmt
cargo +nightly-2026-11-20 fmt --all
cargo +nightly-2026-11-20 fmt --all -- --check
```

Encrypted-store guards also have focused tests in the vendored SQLite backend:

```sh
CARGO_TARGET_DIR="$PWD/target" cargo test --manifest-path vendor/matrix-sdk-sqlite/Cargo.toml \
  --lib --features crypto-store,ode-encrypted-store,bundled crypto_guard::tests
```

### GitHub Actions

Hosted Actions is currently paused. When enabled, routine pushes to main and pull requests run one Linux check. Documentation-only
changes skip it. A newer run cancels unfinished checks for the same branch or
pull request.

Run **CI** manually with **full** selected for Windows, macOS, vendor, SQLite,
and Nix coverage. Terminal smoke, real Matrix and native credential testing are
separate manual workflows.

Binary and release workflows are manual. Before enabling binary distribution,
verify the applicable license notices, matching source and relinking procedure
described in [PACKAGING.md](PACKAGING.md), and validate native setup on every
release target. The binary jobs require the repository variable
`ODE_BINARY_DISTRIBUTION_READY=true`. Run the release workflow against the
intended version tag.

### Automated integration coverage

Integration coverage has three layers: unit/widget tests for precise UI behavior,
terminal tests driving the compiled ode executable, and real-server tests against
a disposable Tuwunel container. Mocks remain useful for deterministic failures,
slow uploads, and malformed responses; a real server covers protocol interactions
that a fake server can accidentally simplify.

The `ode-terminal-harness` Rust workspace member covers accounts, logout/removal,
recovery, encrypted storage and locking, upload failures/queue progress, offline
widget interactions, form validation, config discovery/restart, and terminal
blocking-state restoration. It uses `portable-pty`, `vt100`, and a small Axum
localhost HTTP fixture; the scenario tests do not depend on the Matrix SDK.
A bounded Kitty inspector decodes real pixels and tracks graphics placements.
Rust image scenarios cover corrupt-response retry, Blocks colors, original
viewing, mouse/keyboard zoom and pan, modal cleanup, and offline cache restart.
Rust also covers live/public read receipts, readers context/filter keyboard
interactions, receipt/Space avatars, clipping and shared persistent avatar caches.
Video cases cover native playback controls, persistent posters, upload metadata,
exact thumbnail pixels and optional-encoder failures.
Native credential-store tests remain
separate. The initial CI terminal suite runs on Linux.

The `timeline` terminal target checks server order despite clock skew, live edits
and redactions, reconnect gaps with overlapping pagination, and local-echo
reconciliation. Production SDK/model tests additionally cover delayed-key thread
routing, cache clearing, subscription lag, and receipt projection. These tests
exercise the ownership boundaries in [the timeline contract](docs/architecture/timeline-contract.md).

Commands, events, projections, and media/recovery services live in `src/backend`.
The direct OpenTUI publisher adapter is `src/frontend/publisher.rs`, and native
picture construction remains in `src/frontend/media.rs`. Keep native UI types
out of backend production code; see [the library boundary record](docs/architecture/backend-library-boundaries.md).

Maintain Matrix SDK/SQLite and OpenTUI through the
[vendored dependency workflow](docs/guides/vendored-dependencies.md).
`cargo vendor-tool status` shows the pins and patch stacks;
`cargo vendor-tool verify --fetch` reproduces all maintained source trees from
pinned upstream inputs, using the same command as CI. Follow that guide to edit
patches or prepare upgrades, and use the separate behavior regressions required
for runtime acceptance. Native versions, platform checksums and the expected
header are recorded in `vendor/opentui-native.json`. Serialize native setup and
application builds in a shared checkout/target directory.

Build ode once, then run the same bounded Rust driver used by the
`Terminal smoke tests` workflow:

```sh
cargo build --locked --bin ode
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/terminal-smoke-results"
```

Video checks require `ffmpeg` in PATH; Linux also needs `pulseaudio` for a private,
clocked silent fixture sink. CI installs both explicitly. The driver
compiles the harness once, verifies every applicable case in
`tests/terminal-harness/cases.json`, then runs each by exact name with a four-minute
deadline and fresh HOME/XDG tree. Zero-test successes, missing expected tests,
output overflow and failed process cleanup fail the run. JSON summaries contain
validated case names and static outcomes; arbitrary child diagnostics are not
printed or retained. See [driver safety and usage](tests/test-driver/README.md).
Its safety checks run with `cargo test -p ode-test-driver --locked`.

Run the Rust terminal scenarios explicitly (they are ignored during
ordinary unit-test runs because they launch the application):

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test --locked -p ode-terminal-harness -- --ignored --test-threads=1
# Focused account/storage or upload work:
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test --locked -p ode-terminal-harness --test accounts_storage -- --ignored --test-threads=1
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test --locked -p ode-terminal-harness --test upload_queue -- --ignored --test-threads=1
# Focused video work:
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test --locked -p ode-terminal-harness --test videos --test video_uploads -- --ignored --test-threads=1
```

The Python account/storage, upload-queue, demo, form, config, image, read-receipt,
Space-avatar, video and video-upload scenarios were removed after the Rust
replacements passed against the built application. The per-assertion mappings are
in [account/storage coverage](tests/terminal-harness/accounts-storage-coverage.md)
and [upload coverage](tests/terminal-harness/upload-coverage.md),
[widget/form coverage](tests/terminal-harness/widget-coverage.md), and
[config discovery coverage](tests/terminal-harness/config-layers-coverage.md).
The [image coverage map](tests/terminal-harness/images-coverage.md) and
[graphics inspection](tests/terminal-harness/graphics-coverage.md) describe the
shared inspector and the native-renderer behavior the assertions allow.
The [read receipt](tests/terminal-harness/read-receipts-coverage.md) and
[Space avatar](tests/terminal-harness/space-avatars-coverage.md) maps document
public/private boundaries, live context interactions, decoded avatar pixels and
offline cache reuse.
The [video playback](tests/terminal-harness/videos-coverage.md) and
[video upload](tests/terminal-harness/video-uploads-coverage.md) maps include
dynamically printed checkpoints from the former Python suites.
CI verifies every
expected ignored test is registered and runs each by exact name; zero-test
successes fail the job.
Add every new routine ignored terminal scenario to `tests/terminal-harness/cases.json`
in the same change, with the correct platform applicability. Expensive opt-in
performance measurements instead belong in the separate
`tests/terminal-harness/baseline-cases.json` inventory, executed explicitly with
the driver's `--cases` option. Keep these measurements out of routine CI and run
them without concurrent compilation or stress workloads.

All terminal fixtures must use isolated configuration, data, cache, and log
directories and synthetic credentials. They use the passphrase storage provider
so automation never opens a developer's desktop keychain. Do not point these
tests at an existing ode profile or a personal homeserver.

Prefer waiting for an observable screen or server condition with a deadline over
fixed sleeps. Terminal output arrives in chunks: for dialog transitions, wait for
the new controls and the old controls' absence together rather than only a new
heading. Each test must clean up its child processes and disposable files,
including on failure. Keep failure artifacts to redacted output and screen
captures; never upload account databases, session files, or entire fixture homes.

Tuwunel tests pin the container image and create a fresh, federation-disabled
server for each invocation. Registration and account secrets belong only to that
fixture. These tests cover that server implementation, not every Matrix server or
browser/SSO provider.

With Docker running, use the same command as the `Matrix integration tests`
workflow:

```sh
cargo run -p ode-test-driver --locked -- tuwunel
```

The driver builds the Rust integration executable, starts a pinned official
Tuwunel image on a random loopback port with a temporary database, registers two
accounts, and removes the server/data when finished. The test checks real
invite/join and sync delivery, authenticated attachment upload/download, Space
child state, encrypted messages, and historical decryption after reopening ode's
production encrypted SQLite stores. Diagnostics are saved under
`target/test-artifacts/ode-tuwunel-*`; profile databases are never uploaded.
This exercises the SDK and production store opener, rather than the full sign-in
UI. Terminal tests cover that UI separately.

### Native credential providers

The Rust `accounts_storage` terminal target checks setup, unlock, and
cross-process locking using temporary passphrase profiles and a localhost Matrix
fixture. It never accesses the OS credential store.

The lightweight `ode-credential-store` production library owns the application's
native-provider implementation and its disposable native tests without depending
on Matrix or OpenTUI. The app imports this library directly; tests no longer
path-include a second copy of production source. Native cases are ignored by
ordinary test runs. Provider dependency versions and features come from the
workspace and share Cargo.lock.
On macOS, an explicit disposable
Keychain roundtrip can be run with:

```sh
cargo test -p ode-credential-store --locked \
  provider::tests::native_disposable_roundtrip -- --ignored --exact --test-threads=1
```

Native positive cases create randomly named test entries and delete them when
finished. Windows native-provider execution requires Windows; Linux containers
do not substitute for Windows CI.

The `Native credential stores` workflow runs the Linux fixture and the Windows
Credential Manager suite when provider code, test drivers, or dependency files
change. It can also be started with `workflow_dispatch` after being pushed.
Windows checks actual Local persistence, missing/deleted entries, duplicate-write
protection, account/key-ID isolation, malformed values, and reads from a second
process. To run it on Windows with PowerShell 7:

```powershell
./scripts/test-native-credentials-windows.ps1
```

The driver limits each native test's runtime and verifies that each exact test
name actually ran, so a renamed or missing test cannot produce a false pass.

For Linux, run the real Secret Service suite in its disposable container:

```sh
docker build -f tests/native-credentials/Dockerfile.linux \
  -t ode-native-credentials-linux tests/native-credentials
docker run --rm --init --memory=6g \
  --mount type=bind,src="$PWD",dst=/src,readonly \
  --mount type=volume,src=ode-native-credentials-cargo,dst=/work/cargo \
  --mount type=volume,src=ode-native-credentials-target,dst=/work/target \
  ode-native-credentials-linux
```

The image uses Rust 1.96 on Debian Bookworm and runs as an unprivileged user.
Source is read-only; Cargo downloads and build output use the named volumes.
The driver creates a temporary HOME/XDG tree and private D-Bus session, unlocks a
new GNOME Keyring through stdin, and tests roundtrip, duplicate-write protection,
account/key-ID isolation, malformed values, and cross-process persistence. It
then checks an unavailable bus and an existing item in a locked collection.
Graphical prompts are denied, every test has a hard timeout, and fixture daemon,
bus, and keyring files are removed at exit. Existing desktop keyrings are never
used.

The locked-collection case denies graphical unlock prompts and requires
`KeyringUnavailable` for the existing key. The driver then restarts only its
disposable daemon, unlocks the same fixture keyring, deletes the persisted item,
and verifies `MissingKey`. This exercises an actual locked store without locking
the desktop user's keyring.

On an Ubuntu runner, install fixture dependencies separately, then run the same
driver as the ordinary runner user:

```sh
sudo apt-get update
sudo apt-get install -y dbus dbus-x11 gnome-keyring libglib2.0-bin \
  pkg-config build-essential
cargo run -p ode-test-driver --locked -- linux-credentials
```

The driver builds only the lightweight workspace member. To use an already built
Linux test executable, pass `--test-binary /absolute/path/to/executable`; the
private-bus isolation and all test phases remain unchanged.

[cargo-tarpaulin]: https://github.com/xd009642/tarpaulin
