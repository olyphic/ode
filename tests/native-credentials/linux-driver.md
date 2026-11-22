# Disposable Linux Secret Service driver

The Rust driver replaces the former `scripts/test-native-credentials-linux.sh`
workflow. It exercises native tests owned by the small `ode-credential-store`
production library; the app imports that same provider instead of tests
path-including a copy. The driver does not build or start the Matrix client.

Run as an unprivileged Linux user with `dbus-run-session`,
`gnome-keyring-daemon`, and `gdbus` installed:

```sh
cargo run -p ode-test-driver --locked -- linux-credentials \
  --artifacts /absolute/path/to/results
```

`--test-binary /absolute/path/to/native-test-executable` reuses an already-built
Linux libtest binary. Without it, the driver builds/discovers that binary once
through Cargo JSON and requires every exact ignored test registration. Each
invocation must execute exactly one passing test and exit successfully; a missing
test or zero-test success cannot satisfy the driver.

The Docker image supplies the dependencies and a nonroot `fixture` user:

```sh
docker build -t ode-native-credentials-linux -f tests/native-credentials/Dockerfile.linux .
docker run --rm --cpus 2 --memory 2g \
  --mount type=bind,source="$PWD",target=/src,readonly \
  --mount source=ode-native-credentials-cargo,target=/work/cargo \
  --mount source=ode-native-credentials-target,target=/work/target \
  ode-native-credentials-linux
```

Initialize writable cache-volume ownership for UID 10001 before the first run,
as the Dockerfile does for `/work`. Cargo uses Rust 1.96.1 with two build jobs.
The entrypoint is the Rust CLI under a 900-second outer timeout. The runner has no
Python or shell dependency; the Dockerfile no longer explicitly installs Python.
Base/system packages may independently include an interpreter.

## Isolation and lifecycle

Every run creates owner-only HOME, XDG, state and runtime directories. A private
D-Bus configuration listens only at that fixture's socket and advertises only its
owned service directory. The SystemPrompter service executes `/bin/false`, so a
locked operation cannot open a desktop prompt. Parent display, D-Bus and desktop
keyring variables are absent from subprocess environments.

Before any Secret Service call, the private entrypoint validates the nonce,
owner-only canonical directories and socket ownership, then uses Linux
`SO_PEERCRED` to prove that the bus belongs to the same `dbus-run-session`
supervisor. Direct private-entry calls with an unattested root are rejected.
The foreground keyring receives its disposable password only through stdin;
no password appears in an argument, environment variable, log or result file.

The driver validates the default collection and its actual unlocked/locked
properties. After testing an existing locked key, it terminates/reaps the daemon,
restarts it with the same private files/password, verifies unlocked state, and
runs the persisted-item cleanup helper. Teardown commands ignore cancellation
only through the shared bounded cleanup mode. An early exited child is reaped
before signalling; SIGTERM gets a grace period followed by bounded SIGKILL/reap.
The outer owner destroys the entire private fixture even after failure or
interruption. Only static per-check outcomes, numeric process statuses and the
verified fixture-removal result are written as JSON; raw native diagnostics stay
private.

## Exact shell-to-Rust parity

All names below have the prefix `provider::tests::` and run with
`--ignored --exact --test-threads=1` against the same private service.

| Former shell checkpoint | Exact native test / proof |
| --- | --- |
| Real Secret Service roundtrip and deletion | `native_disposable_roundtrip` |
| Duplicate store preserves the original value | `native_duplicate_store_preserves_original` |
| Owner and key-ID isolation | `native_owner_and_key_id_isolation` |
| Malformed stored values fail closed | `native_malformed_values_rejected` |
| Independent-process persistence | `native_persists_across_process` with its bounded child probe |
| Unavailable bus rejects access | `native_linux_unavailable_bus_rejects_access`; its invalid-bus child leaves the fixture bus unchanged |
| Prepare a real existing item before locking | `native_linux_prepare_locked_item`; owner/key-ID metadata is private and contains no key bytes |
| Locked existing load/store reject access | Actual collection Locked=true, then `native_linux_locked_collection_rejects_access` |
| Persisted item cleanup after daemon restart | Actual restarted collection Locked=false, then `native_linux_cleanup_locked_item`; subsequent load is MissingKey and metadata file is gone |

Actual Linux Docker validation passed all nine real checks with
`native_checks: 9`, `persisted_item_removed: true`, and `fixture_removed: true`.
The new Docker entrypoint also completed the real run successfully.

## Failure and interruption regressions

Five ignored Linux-only tests in the driver's `linux_credentials` target use a
Rust payload/shim while still starting a real disposable bus. They cover a
failed native check, SIGINT, SIGTERM, an early daemon exit, and a daemon ignoring
SIGTERM. They verify that all observed private service processes stopped, HOME
and runtime directories were deleted, and unknown error/secret canaries were
absent from result artifacts. All five passed in the disposable image.

```sh
cargo test -p ode-test-driver --locked --test linux_credentials \
  -- --ignored --test-threads=1
```

Ordinary tests also reject direct unattested private entries and malformed
collection paths without Secret Service access. On macOS/Windows, the Linux
entrypoint rejects execution before native calls; compilation alone is not a
claim of Linux credential-store execution on those hosts.
