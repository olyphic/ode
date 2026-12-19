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
cargo run -p ode-opentui-setup --locked -- --audio-helper
cargo build --release --locked
./target/release/ode
```

Rustup selects the toolchain in `rust-toolchain.toml`. The first setup command
installs the matching OpenTUI native library. The second prepares the isolated
audio helper and matching rebuild sources; it needs `make` and Apple's compiler
on macOS, or Zig and ALSA development headers on Linux. Windows first consumes a
decoder prefix prepared on a POSIX host. See [native audio preparation](tools/audio-native/README.md).
Release builds use optimization level 2, ThinLTO, one codegen unit, symbol stripping,
and panic unwinding. S7 audio UI integration is still in progress.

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

Ode uses one optional `config.lua` entry for behavior and policy. It checks
`$XDG_CONFIG_HOME/ode/config.lua` (or `~/.config/ode/config.lua`). On macOS,
`~/Library/Application Support/ode/config.lua` takes precedence; on Windows,
`%APPDATA%\ode\config.lua` takes precedence. Only the selected entry is evaluated.
Use ordinary local Lua modules to compose configuration explicitly.
`ode -C DIRECTORY` selects one exact directory; `ode --config FILE.lua` selects
one exact file. Unknown fields or invalid profiles fail validation before sign-in.

Accounts are managed through the sign-in/account UI and stored in an application
SQLite registry, not in Lua. Account switches, nicknames and removals never rewrite
user configuration. Credentials, vaults and SDK stores remain in their secure
account storage; renaming an account does not move or recreate those stores.
`-P/--profile NAME` still selects an **account** for compatibility.

Lua may define named **preference profiles** containing messaging preferences,
notifications and composed keymaps. Choose **Switch preference profile…** in the
command palette, at sign-in or in chat. Selection is application-wide and remembered
across restart/account changes. A defined remembered selection wins over the
root `default_profile` fallback. Process-wide storage, network, retention, event
visibility and logging policy stay outside selectable profiles.

```lua
return {
  profile_defaults = {
    messaging = { default_markup = "markdown" },
    notifications = { enabled = false },
  },
}
```

See [config.example.lua](config.example.lua), the
[modular C/D keymap example](docs/examples/lua-profiles/config.lua), the
[Lua configuration guide](docs/guides/lua-configuration.md), and
[configuration manual](docs/ode.5). Configuration declarations run at startup;
switching profiles does not reevaluate files. Registered composer action callbacks
run on invocation. General plugins and hot reload are not supported.

Inspect configuration without opening the TUI or unlocking credentials:

```sh
ode config path
ode config check
ode config show --sources
ode config schema
ode config actions
```

Schema/action discovery works even when the config has an error. Generated LuaLS
completion libraries are in [docs/lua](docs/lua/README.md); add that directory to
`workspace.library`. Value validation remains authoritative in `config check`.

Existing TOML/JSON installations use an explicit import:

```sh
ode config migrate         # Preview; no writes.
ode config migrate --apply # Import account state and publish config.lua.
```

The import preserves original files and existing stores. Account-specific
preferences become selectable imported preference profiles; conflicting
account-specific process policy requires resolution in the preview. Legacy files
are inspectable import sources, not ongoing runtime overlays. The old
[examples](config.full.toml) remain available for migration reference.

The data root contains `application.sqlite3` for public account metadata and
remembered application state. Data/cache roots otherwise retain the platform's
`ode` locations unless configured. A new root does not migrate existing accounts.
Saved sessions and private Matrix records remain encrypted using account keys
held in the OS credential store or protected with an explicit storage passphrase.
See [local account secrets](docs/guides/accounts-and-security.md).

This fork does not automatically import or reuse an `iamb` installation. Its files
remain untouched. Start ode and sign in to create a fresh device session, then
restore encrypted history using your existing recovery method.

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
