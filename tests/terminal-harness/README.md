# Rust terminal harness

See the [migration checklist](MIGRATION.md) for completed coverage, remaining
driver cleanup work and the parity/removal rule.

This workspace member drives a **prebuilt** ode through `portable-pty` and parses
its display with `vt100`. It does not depend on the Matrix SDK or build ode. The
ignored tests cover offline navigation/completion/message interactions, login validation/masking,
accounts/logout/removal/recovery, local encrypted vaults and process locking, and
upload failures, queue ordering, restart, and progress. They also cover default
config discovery, macOS native/XDG layering and relative includes, saved-session
restart, independent stdin/stdout blocking-state restoration, and native Kitty
pixels with modal placement cleanup. Full image scenarios exercise distinct
thumbnail/original sources, corrupt-response retry, keyboard and mouse viewing,
and fresh-process cache restoration with downloads disabled. Receipt and Space
avatar scenarios cover live reader positions, private/self exclusion, keyboard
context/filter interactions, sidebar clipping, shared circular avatar pixels,
initial fallbacks and cache reuse across restart. Both known and unknown terminal
pixel geometry are exercised. The localhost HTTP fixture
also supplies native MOV/MP4 playback and video upload scenarios, including
decoded frame changes, pause/seek/mute controls, persistent generated posters,
actual outgoing PNG thumbnails, optional-encoder failures and private-file cleanup.
Positive thumbnail generation requires working `ffmpeg` in PATH. The fixture
uses Axum and real streamed body reads; it does not depend on the Matrix SDK.

From the repository root, after building ode and installing its native library:

```sh
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/terminal-smoke-results"
# Direct execution while developing a scenario:
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked -- --ignored --test-threads=1
```

`ODE_TEST_BINARY` must be absolute. The normal (non-ignored) tests exercise secret
redaction across read chunks/ANSI sequences, graphics/clipboard payload exclusion,
split terminal-query replies, and bounded Kitty graphics decoding/placement state.
APC image payloads are inspected incrementally and omitted from the retained
transcript; retained text is capped at 4 MiB and total raw output at 256 MiB.
CI runs the initial suite on Linux; the scenarios also run locally on macOS.
`portable-pty` provides the platform abstraction for later Windows execution
coverage, which has not yet been validated.
The [Rust driver](../test-driver/README.md) owns deadlines, descendant cleanup and
safe summaries. Its [case inventory](cases.json) supplies exact expected names and
platform applicability, so missing or zero-test runs fail.

Each case gets temporary HOME/XDG/config/data/TMP paths and explicitly chooses the
passphrase provider. Account/upload cases authenticate and send only against the
owned synthetic loopback fixture. No case uses a personal account, OS keychain,
or desktop file picker. The child environment is
cleared, terminal clipboard output is forced to a synthetic remote session, and
all waits/output sizes are bounded. An unfinished case kills/reaps its child;
normal exit checks alternate-screen restoration and Unix termios. A separate
Unix stdio probe retains independent file descriptions and verifies their
`O_NONBLOCK` flags after the application exits. It does not inspect a newly
opened tty whose flags could hide a restoration failure.

On failure, sanitized `screen.txt` and `transcript.txt` are saved beneath
`ODE_TEST_ARTIFACTS`, or `target/terminal-artifacts` by default. Raw captures are
never written. Escape sequences are removed **before** registered credentials
are redacted, including credentials split across PTY reads or SGR sequences.
Register every synthetic password, storage passphrase, and token with
`Terminal::register_secret` **before** sending it or beginning authentication.
Input payloads and child environment values are never logged. The
[account/storage](accounts-storage-coverage.md), [upload](upload-coverage.md),
[widget/form](widget-coverage.md), [config](config-layers-coverage.md),
[image](images-coverage.md), [read receipt](read-receipts-coverage.md),
[Space avatar](space-avatars-coverage.md), [video](videos-coverage.md), and
[video upload](video-uploads-coverage.md)
coverage maps record parity with the removed Python scenarios.
[Graphics inspection](graphics-coverage.md) records the shared graphics foundation; the
[HTTP fixture API](MATRIX_FIXTURE.md) describes gates and observations. Future
Tuwunel fixtures can reuse these helpers while staying isolated from production
accounts.
