# Disposable Tuwunel integration tests

From the repository root:

```sh
cargo run --locked -p ode-test-driver -- tuwunel
```

Requires a running Docker daemon and the repository's Rust toolchain. On Linux Docker
must permit the current user to start containers. No desktop, terminal emulator, credentials
service, Matrix account, or external homeserver is required.
The driver's process-ownership implementation runs on Linux and macOS. Windows builds are
checked, but this disposable-server CLI is not executed there.

The runner builds the Rust integration executable **before** starting the server. It then runs
exactly one opt-in scenario against a fresh, official Tuwunel **v2.0.0**, pinned to multi-platform
OCI index `sha256:3dde1e9b3503c68218f95415ec3ebff522bd945065ba76019d408543540d1730`.
This digest was checked against the upstream release tag with `docker buildx imagetools inspect`.
The index supports Linux arm64 and amd64. Sources: [upstream release](https://github.com/matrix-construct/tuwunel/releases/tag/v2.0.0),
[upstream Docker instructions](https://matrix-construct.github.io/tuwunel/deploying/docker.html),
and [release configuration](https://github.com/matrix-construct/tuwunel/blob/v2.0.0/tuwunel-example.toml).

The server binds a Docker-assigned **loopback-only** port. Federation is disabled; registration
requires a per-run synthetic token. Server data lives in a bounded ephemeral container tmpfs,
client profiles in a private temporary directory. Exit, failure, interrupt and timeout remove the
container and temporary profiles. This runner never reads Ode's saved accounts or OS keychain.

The real-server assertions cover:

- Two synthetic accounts, registration-token UIAA, real password login and initial sync.
- Room invitation/join, an actual send, and delivery to the other SDK client's sync event handler.
- Attachment upload, correct size metadata, and authenticated download with matching bytes.
- Space creation/join and child state delivered through sync into the SDK state store.
- A genuine Megolm message: the server's raw event must be `m.room.encrypted` with no plaintext
  body; the receiver must report successful SDK decryption metadata and the expected plaintext.
- Reopening the receiver's production encrypted store, restoring its session/device, and decrypting
  that historical message again **before any new sync**, proving saved room keys suffice without
  server redelivery of to-device keys.

The scenario depends on **the production `ode-matrix-store` library** and passes its
`StorePaths` value directly, without source inclusion or shadow application settings.
Its SDK dependencies inherit the application's workspace versions/features and local
patches. This tests the production store opener and SDK interaction;
it does not test the native TUI, account-vault wrapping, OS credentials, OAuth, or federation.
Store unit tests live alongside the implementation in the library target.

The scenario is ignored by ordinary `cargo test`. For compile-only checks:

```sh
cargo test --locked -p ode-tuwunel-tests --test real_server --no-run
```

The runner checks that the expected test was registered and exactly one test passed, preventing
accidental green runs with zero tests. Server readiness is bounded to 90 seconds, each sync to
30 seconds, the Rust scenario to 180 seconds, and the test process group to 300 seconds. The
container is limited to two CPUs, 2 GiB memory, and 512 MiB temporary server storage.

Diagnostics are saved under `target/test-artifacts/ode-tuwunel-*/`: image pin, container identity,
server URL, build classification, validated test list, typed test outcome and sanitized server log.
Raw SDK/Cargo output remains private; a passing `tests.json` requires the exact registered test
and exactly one passing libtest result. Custom-command stdout/stderr is bounded and sanitized
before persistence. Fixture registration tokens/passwords, Bearer tokens and JSON token fields
are redacted. No server database, client store, environment dump or full container inspection
is archived. Teardown captures bounded Docker stdout/stderr and removes the owned container
even after an interrupt; errors while saving diagnostics cannot prevent container removal.
The private work directory is explicitly removed and its absence verified before the driver
reports success. Cleanup errors fail the run; RAII retains a best-effort fallback on early errors.

`--artifacts /absolute/empty/directory` selects a diagnostic directory. It must be empty to
prevent stale SDK results from being mistaken for a later custom run. `--test-binary
/absolute/path/to/real_server` uses an already compiled SDK test executable, with the same
registration and exact-result checks. Otherwise Cargo builds only the SDK test package before
starting Docker; the application and native OpenTUI bootstrap are not required.

## Reusing the server for another local integration harness

```sh
cargo run --locked -p ode-test-driver -- tuwunel -- /absolute/path/to/local-harness
```

This skips Cargo and runs the command with `ODE_TUWUNEL_URL`, `ODE_TUWUNEL_SERVER_NAME`,
`ODE_TUWUNEL_REGISTRATION_TOKEN`, `ODE_TUWUNEL_PROFILE_ROOT`, and `ODE_TUWUNEL_ARTIFACTS`.
The command owns any synthetic accounts it creates; the runner owns server setup and cleanup.
The URL always points to the disposable local server. The SDK test independently rejects
non-loopback URLs. Passing a custom command does not claim the SDK scenario ran.
`custom-result.json` retains its actual exit/stop classification; any nonzero result fails the
driver. `--test-binary` and a custom command are mutually exclusive.

The driver's ordinary unit tests cover CLI validation, configuration/port isolation, private
temporary paths, JSON/chunked readiness and absolute deadlines. Its opt-in lifecycle tests
exercise real Docker cleanup after a nonzero command and an actual interrupt:

```sh
cargo test --locked -p ode-test-driver --test tuwunel_lifecycle -- --ignored --test-threads=1
```

The lifecycle probe is a Rust fixture executable, with no shell or Python dependency. All
fixtures use synthetic tokens/accounts and never inspect existing Ode profiles or keychains.
