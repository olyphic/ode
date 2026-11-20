# Disposable Tuwunel integration tests

From the repository root:

```sh
scripts/test-tuwunel.sh
```

Requires a running Docker daemon, Python 3, and the repository's Rust toolchain. On Linux Docker
must permit the current user to start containers. No desktop, terminal emulator, credentials
service, Matrix account, or external homeserver is required.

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

The small library adapter path-includes **the actual `src/secure_store.rs`** and supplies only the
three configuration fields it reads. Its SDK dependencies inherit the application's workspace
versions/features and local patches. This tests the production store opener and SDK interaction;
it does not test the native TUI, account-vault wrapping, OS credentials, OAuth, or federation.
The application's own store unit tests remain in the application target.

The scenario is ignored by ordinary `cargo test`. For compile-only checks:

```sh
cargo test --locked -p ode-tuwunel-tests --test real_server --no-run
```

The runner checks that the expected test was registered and exactly one test passed, preventing
accidental green runs with zero tests. Server readiness is bounded to 90 seconds, each sync to
30 seconds, the Rust scenario to 180 seconds, and the test process group to 300 seconds. The
container is limited to two CPUs, 2 GiB memory, and 512 MiB temporary server storage.

Diagnostics are saved under `target/test-artifacts/ode-tuwunel-*/`: image pin, server URL, build
log, test list, test output and server log. Fixture registration tokens/passwords, Bearer tokens
and JSON token fields are redacted. No server database, client store, environment dump or full
container inspection is archived.

## Reusing the server for another local integration harness

```sh
scripts/test-tuwunel.sh -- python3 path/to/local-harness.py
```

This skips Cargo and runs the command with `ODE_TUWUNEL_URL`, `ODE_TUWUNEL_SERVER_NAME`,
`ODE_TUWUNEL_REGISTRATION_TOKEN`, `ODE_TUWUNEL_PROFILE_ROOT`, and `ODE_TUWUNEL_ARTIFACTS`.
The command owns any synthetic accounts it creates; the runner owns server setup and cleanup.
The URL always points to the disposable local server. The SDK test independently rejects
non-loopback URLs. Passing a custom command does not claim the SDK scenario ran.
