# Rust integration test driver

Vendored source maintenance also uses this lightweight package, without building
Ode or requiring the OpenTUI native library:

```sh
cargo vendor-tool status
cargo vendor-tool verify --fetch
```

See the [operator guide](../../docs/guides/vendored-dependencies.md) for candidate
preparation, patch refresh/import and runtime acceptance. CI uses the same
verification command; source pins come from `vendor/` manifests.

The driver also owns disposable real-server/native-store lifecycles and release
archive verification:

```sh
cargo run -p ode-test-driver --locked -- tuwunel
cargo run -p ode-test-driver --locked -- linux-credentials # Linux, unprivileged
cargo run -p ode-test-driver --locked -- verify-package \
  --target x86_64-unknown-linux-gnu --profile release
```

See [Tuwunel](../tuwunel/README.md) and
[Linux Secret Service](../native-credentials/linux-driver.md) for isolation,
dependencies, prebuilt executables and opt-in failure/teardown checks. Both reuse
the bounded process runner; teardown can ignore a pending interruption while
retaining its own hard deadline. Private stderr is retained only when explicitly
requested and sanitized before a fixture writes logs. Release verification reads
tar/gzip members without extraction and compares the executable bytes directly.

This tool builds/discovers the terminal **test executables**, then runs the expected
inventory against a prebuilt application. It never builds the application.

```sh
CARGO_BUILD_JOBS=2 rustup run 1.96 cargo run -p ode-test-driver --locked -- \
  terminal --binary /absolute/path/to/ode --artifacts /absolute/path/to/results
```

The default inventory is `tests/terminal-harness/cases.json` in this workspace.
`--cases FILE` selects another inventory; `--timeout SECONDS` sets each listing/test
limit (default 240, maximum 900); `--offline` also applies to the internal Cargo build.
Binary and artifacts paths must be absolute. Run from a checkout using the pinned
Rust toolchain. `CARGO_TARGET_DIR` and `CARGO_BUILD_JOBS` are inherited by the one
Cargo `test --no-run --message-format=json` invocation.

Inventory entries have `target`, `name`, and `platform` (`all`, `unix`,
`linux-macos`, or `macos`). Empty/duplicate/invalid inventories and zero applicable
cases fail. Each expected name must appear exactly once in its executable's ignored
list. The direct test execution uses `--ignored --exact --test-threads=1`; both a
matching successful test line and exactly-one-passed summary are required, along
with exit 0 and no runner limit/cleanup failure. A zero-test success cannot pass.

The generic `process` library is reusable by later homeserver/native-store drivers.
It isolates a Unix process group, observes creation-identified descendants during
execution, permits SIGINT cleanup on timeout/cancellation, then applies bounded
hard cleanup to the group and tracked detached descendants. Cleanup also runs
when a parent exits normally. Read pipes have bounded channels and a shared output
budget; an unknown surviving pipe owner cannot cause an unbounded reader join.
Linux ownership uses `/proc`; macOS uses a bounded `ps` snapshot without command
lines or environments. This is owned-process cleanup, not a sandbox for adversarial
programs that deliberately escape between observations.

Native subprocess safety tests pass on macOS and Linux. The complete terminal
inventory is exercised on macOS; Linux terminal execution is configured in CI.
Windows compiles the API but execution fails closed before launching a
child until native ownership/cleanup support is implemented.

Case environments use disposable HOME/XDG/TMP trees and the application harness's
synthetic accounts/passphrase provider. Display, bus and real credential-store
connections are absent from the case environment. Driver stdout and JSON contain
only validated inventory identities, static outcome classifications, numeric
statuses/timing and relative artifact references. Raw Cargo output, test panics,
unknown errors, tokens and passphrases are never printed or written by the driver.
Harness `captures/` artifacts retain the harness's existing sanitization policy;
the driver does not copy child output into those captures.

Run the actual Rust child-process safety tests without building the application:

```sh
rustup run 1.96 cargo test -p ode-test-driver --locked
```

The tests cover all five retired Python runner safety contracts: private failure
artifacts, empty success, empty CLI inventory, interrupt cleanup, and a hard-timeout
detached pipe owner. They additionally cover byte overflow despite a valid pass,
nonzero exit despite a valid pass, wrong/missing expected names, normal-parent-exit
orphan cleanup, cancellation, and invalid/duplicate inventory identities. The
synthetic `driver-fixture` binary intentionally creates the orphan used by those
checks; no shell, Python, GUI or real account is needed.

Local validation: 12 child-process safety tests and one PID-reuse unit test passed
on both macOS and Linux. The actual driver ran all 33 integrated cases against a
fresh macOS application build with one harness discovery/build. The Linux CI
inventory contains 32 cases; the extra macOS case checks native config layering.
Windows GNU compilation is checked separately from native Windows execution.
