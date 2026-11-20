# Rust terminal harness

This workspace member drives a **prebuilt** ode through `portable-pty` and parses
its display with `vt100`. It does not depend on the Matrix SDK or build ode. The
ignored tests cover offline shortcuts/focus/palette, login validation/masking,
accounts/logout/removal/recovery, local encrypted vaults and process locking, and
upload failures, queue ordering, restart, and progress. The localhost HTTP fixture
uses Axum and real streamed body reads; it does not depend on the Matrix SDK.

From the repository root, after building ode and installing its native library:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked -- --ignored --test-threads=1
```

`ODE_TEST_BINARY` must be absolute. The normal (non-ignored) tests exercise secret
redaction across read chunks/ANSI sequences and split terminal-query replies.
CI runs the initial suite on Linux; the scenarios also run locally on macOS.
`portable-pty` provides the platform abstraction for later Windows execution
coverage, which has not yet been validated.

Each case gets temporary HOME/XDG/config/data paths and explicitly chooses the
passphrase provider. Account/upload cases authenticate and send only against the
owned synthetic loopback fixture. No case uses a personal account, OS keychain,
or desktop file picker. The child environment is
cleared, terminal clipboard output is forced to a synthetic remote session, and
all waits/output sizes are bounded. An unfinished case kills/reaps its child;
normal exit checks alternate-screen restoration and Unix termios.

On failure, sanitized `screen.txt` and `transcript.txt` are saved beneath
`ODE_TEST_ARTIFACTS`, or `target/terminal-artifacts` by default. Raw captures are
never written. Escape sequences are removed **before** registered credentials
are redacted, including credentials split across PTY reads or SGR sequences.
Register every synthetic password, storage passphrase, and token with
`Terminal::register_secret` **before** sending it or beginning authentication.
Input payloads and child environment values are never logged. The account/storage
and upload [coverage maps](accounts-storage-coverage.md) record parity with the
removed Python scenarios; [upload details](upload-coverage.md) and the
[HTTP fixture API](MATRIX_FIXTURE.md) describe gates and observations. Future
Tuwunel fixtures can reuse these helpers while staying isolated from production
accounts.
