<!-- Modified for ode in 2026; derived from iamb. See NOTICE for attribution. -->
# Contributing to ode

## Building

You can build `ode` locally by using `cargo build`.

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

You can run the unit tests and documentation tests using `cargo test`.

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

### Native credential providers

`python3 scripts/smoke-secrets.py target/debug/ode` checks setup, unlock, and
cross-process locking using temporary passphrase profiles and a localhost Matrix
fixture. It never accesses the OS credential store.

The lightweight `ode-native-credentials` workspace member tests the application's
actual native-provider implementation without building Matrix or OpenTUI. Native
cases are ignored by ordinary test runs. The app and harness inherit the same
provider dependency versions and features from the workspace and share Cargo.lock.
On macOS, an explicit disposable
Keychain roundtrip can be run with:

```sh
cargo test -p ode-native-credentials --locked \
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
  pkg-config build-essential python3
bash scripts/test-native-credentials-linux.sh
```

The driver builds only the lightweight workspace member. To use an already built
Linux test executable, pass `--test-binary /absolute/path/to/executable`; the
private-bus isolation and all test phases remain unchanged.

[cargo-tarpaulin]: https://github.com/xd009642/tarpaulin
