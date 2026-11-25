<!-- Modified for ode in 2026; derived from iamb. See NOTICE for attribution. -->
<div align="center">
  <img src="docs/ode.svg" width="128" height="128" alt="ode">
  <h1>ode</h1>
  <p>A minimal Matrix client for the terminal.</p>
</div>

ode is a fork of [iamb](https://github.com/ulyssa/iamb), with a native Rust
[OpenTUI](https://github.com/anomalyco/opentui) interface. It combines clickable
widgets, conventional text editing, a command palette, and keyboard navigation.

## Build and run

```sh
cargo run -p ode-opentui-setup --locked --
cargo build --release --locked
./target/release/ode
```

Rustup selects the toolchain in `rust-toolchain.toml`. The Rust setup tool installs
the matching OpenTUI native library; Bun and Zig are not needed. Release builds
use optimization level 2, ThinLTO, one codegen unit, symbol stripping, and panic
unwinding.

First launch opens account setup. Use `ode --login` to open sign-in explicitly,
`ode -P work` to choose a saved profile, or `ode --demo` for an offline preview.
Passwords, SSO, and OAuth are supported when offered by your homeserver. Existing
encrypted history can be restored with your recovery key or device verification.

## Interface

- Rooms grouped by favorites, direct messages, and nested Matrix spaces.
- Multiple accounts, account switching, logout, and local account removal.
- Encrypted messages, read indicators, reactions, replies, and message actions.
- Emoji and @mention completion, conversation search, and a command palette.
- Image previews with zoom and pan; video playback with pause, seek, and mute.
- File attachments from a pasted path or a native Browse dialog, with preview
  and confirmation, upload progress, retry, and cancellation.
- Terminal-derived appearance, plus explicit light and dark modes.

Useful shortcuts:

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+P | Command palette |
| Ctrl+P | Go to room |
| Ctrl+H / J / K / L | Focus pane left / down / up / right |
| Ctrl+Space | Toggle rooms/composer focus |
| Ctrl+\ | Toggle context panel |
| Ctrl+O | Attach a file |
| Enter / Shift+Enter | Send / newline |
| Ctrl+U / Ctrl+D | Half-page navigation while messages are focused |
| Ctrl+C | Copy selection |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo in text fields |
| Ctrl+Q | Quit |

See [the interface guide](docs/guides/interface.md) for full shortcuts, media behavior,
configuration, and the current feature scope. The optional `ffmpeg` executable
generates video posters and outgoing thumbnails; native playback does not
require launching an external player.

For development status, current plans and historical validation records, start
with the [documentation guide](docs/README.md).

## Configuration and storage

ode loads configuration in this order, with later values overriding earlier ones:

1. `$XDG_CONFIG_HOME/ode/config.toml`, falling back to `~/.config/ode/config.toml`
   when XDG_CONFIG_HOME is unset or not absolute, on every platform.
2. On macOS, `~/Library/Application Support/ode/config.toml`; on Windows,
   `%APPDATA%\ode\config.toml`.

Profiles and settings merge across files. Relative includes resolve within each
file's own directory. In each location, `config.json` is supported when
`config.toml` does not exist. Invalid discovered config files report an error
instead of being silently skipped. Unknown keys and missing, invalid, or nested
includes are errors. `ode -C DIRECTORY` uses that exact directory;
`ode --config FILE` uses one exact file. Both bypass discovery. Relative storage
paths resolve against the file declaring them, including includes.

Account changes update the highest-priority existing file and preserve lower
files and TOML comments. With no configuration files, first sign-in creates the
XDG file on Linux/macOS, or the AppData file on Windows. Removing an inherited
account records a local exclusion so it stays removed without changing its source.

`default_profile` is an explicit preference: signing in or switching accounts never
rewrites it. Startup uses `-P PROFILE`, then `default_profile`, then the remembered
last account, or opens the picker. Remembered selection and removal masks are
non-secret application state in the platform local-data directory at
`ode/account-state.json`. Explicit config scopes keep their state beside the
selected config instead, so test installations can stay isolated.

Use these commands without opening the TUI or unlocking credentials:

```sh
ode config path
ode config check
ode config show --sources
```

Inspection includes effective defaults and configuration sources, with sensitive
values redacted. Process-wide logging lives in `[logging]`; profile settings do
not control it. Notification and media-cache overrides inherit omitted fields.
See the configuration manual for readable cache size and duration values.

Data, encryption stores, sessions, and media caches live under the platform's
`ode` data/cache directories, unless overridden in `[dirs]`.

Saved sessions and private Matrix encryption records are encrypted using an
account key held in the OS credential store. An explicit storage-passphrase
option is available. See [local account secrets](docs/guides/accounts-and-security.md) for unlock,
compatibility, and backup behavior.

This fork does not automatically import or reuse an `iamb` installation. Its
existing files remain on disk. Start ode and sign in to create a fresh device
session, then restore encrypted history using your existing recovery method.

The sign-in screen saves account metadata automatically. For advanced settings,
see [config.example.toml](config.example.toml), [config.full.toml](config.full.toml),
and the [configuration manual](docs/ode.5). A minimal manual profile is:

```toml
[profiles.work]
user_id = "@you:example.org"
# url = "https://matrix.example.org" # optional homeserver override
```

## Development

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cargo build --locked --bin ode
# Terminal video checks require ffmpeg in PATH.
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/terminal-smoke-results"
cargo run -p ode-test-driver --locked -- tuwunel # requires Docker
```

The terminal smoke tests use isolated temporary directories and local synthetic
Matrix servers. The Tuwunel suite uses a disposable real server and ode's encrypted
store implementation. Neither requires personal credentials. Rust account,
storage, upload, widget, config, terminal-cleanup, image, receipt, Space-avatar,
and video scenarios use the same Rust runner locally and in CI. See
[CONTRIBUTING.md](CONTRIBUTING.md) and [PACKAGING.md](PACKAGING.md).

## License and upstream

ode is licensed under the [Apache License, Version 2.0](LICENSE). It includes
code from iamb by Ulyssa Mello and contributors; see [NOTICE](NOTICE). The original
iamb commit history, license, and copyright notices are preserved, and inherited
files changed for ode carry modification notices. Upstream package
manager releases and iamb.chat documentation describe iamb rather than this fork.
