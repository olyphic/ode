---
kind: guide
status: current
---

# Lua configuration and preference profiles

Ode uses one `config.lua` entry point for behavior and policy. It evaluates the
entry and explicitly required modules once at startup, validates every preference
profile, then activates one complete configuration. Editing files requires a
restart; switching an already loaded profile does not rerun Lua.

The implementation is undergoing acceptance for the Lua cutover. This guide
specifies its implemented interface; see the [plan](../planning/lua-configuration.md)
for phase status and execution evidence. Do not treat examples as evidence of
platform validation.

## Accounts are application data

Use the native sign-in and account-management UI to add, switch or remove accounts.
Lua does not declare Matrix identities, homeservers, credentials, account ordering
or a startup room. Public account metadata and remembered selection live in the
application-owned `application.sqlite3` under the data root. Sessions, vaults and
SDK stores keep their existing encrypted storage owners and account paths.

A **preference profile** is a selectable combination of preferences and keymaps,
not an account. Open the command palette and choose **Switch preference profile…**.
The selection is application-wide, works at sign-in and in chat, survives restart,
and stays selected when switching accounts. A remembered profile wins over
`default_profile`; a removed remembered profile falls back with a notice. An
undefined configured default is an error. Built-in **Default** is always available.

## Entry point and modules

Discovery checks `$XDG_CONFIG_HOME/ode/config.lua`, falling back to
`~/.config/ode/config.lua` when the XDG variable is unset or not absolute. On macOS,
`~/Library/Application Support/ode/config.lua` takes precedence; on Windows,
`%APPDATA%\ode\config.lua` takes precedence. Only one Lua entry is evaluated;
these are not implicit merge layers.

`ode -C DIRECTORY` uses that exact directory. `ode --config FILE.lua` uses an
exact entry file. Modules resolve relative to the selected entry's directory,
using dotted names and `.lua` files. Native modules and modules outside that root
are unavailable. Merely placing a profile file in a directory does not register it.

```lua
-- config.lua
return {
  default_profile = "c",
  profile_defaults = {
    messaging = { default_markup = "markdown" },
    notifications = { via = "bell" },
  },
  profiles = {
    c = require("profiles.c"),
    d = require("profiles.d"),
  },
}
```

IDs (`c`, `d`) are stable references; labels can change independently. IDs use
ASCII letters/digits, periods and hyphens, starting with a letter or digit.
`default` is reserved for the built-in profile. Modules may export values or
functions you call to construct values; profile switching itself invokes no Lua
callback. See the complete [modular example](../examples/lua-profiles/config.lua).

## Process policy and profile preferences

| Root field | Contents | Switches with profile? |
| --- | --- | --- |
| `storage` | `data_directory`, `cache_directory`, `downloads_directory`, `new_vault_provider` (`keyring` or `passphrase`) | No |
| `network` | `request_timeout` seconds, `sync_retry_delay_ms`, `verify_tls`, `proxy` | No |
| `logging` | `level`, `max_files`, `directory`; `RUST_LOG` still takes precedence | No |
| `cache` | `max_size`, `max_file_size`, `max_idle`, `cleanup_interval` | No |
| `history` | `window_events`, `cached_rooms` | No |
| `events` | `show_state_events` | No; changing ingestion policy requires restart |
| `profile_defaults` | Common `messaging`, `notifications` and `keys` | Supplies shared profile defaults |
| `profiles` | Explicit named preference profiles | Select one |
| `default_profile` | Startup fallback preference-profile ID | Does not overwrite remembered selection |

Each named profile accepts `label`, `messaging`, `notifications` and `keys`.
Unknown fields and unsupported process settings in a profile are errors.
Preferences merge field by field over `profile_defaults`, then application/built-in
defaults. Explicit Lua values override remembered UI preferences where applicable.
Profile switching starts from the target's defaults and declarations; old profile
values do not accumulate.

Messaging accepts `default_markup` (`markdown`, `html`, `plaintext`),
`typing_notices = { send, display }` and `read_receipts = { send, display }`.
A false receipt-send preference requests private read receipts; it does not disable
local read tracking. Notifications accept `enabled`, `via`, `show_message`,
`sound_hint` and `name_format` (`username`, `localpart`, `displayname`). `via` uses
`bell`, or `desktop`/`desktop|bell` when built with desktop support. Personal room
and user name overrides are application data, not Lua declarations.

Proxy configuration is optional. Omit it to honor system proxy settings; set
`proxy = { url = "" }` to disable proxying. An explicit proxy can contain `url`,
`auth` and `headers`. Config inspection redacts sensitive values.

Paths support home/environment expansion and resolve relative to the entry file.
Changing a root does not relocate existing account stores. Existing vaults retain
their actual provider; `new_vault_provider` is a preference for new vaults only.
Cache size/idle limits accept `"unlimited"`; `cleanup_interval` accepts `"disabled"`.
History defaults are 2,000 events and 8 rooms; supported ranges are 256–65,535 events
and 1–1,024 cached rooms. Pending sends and real unsent drafts remain protected.

## Composable keymap values

```lua
-- keymaps/shared.lua
local keys = require("ode.keys")
return keys.map {
  message = {
    ["alt+y"] = keys.action("message.copy"),
    j = keys.action("selection.move", keys.count { default = 1 }),
  },
}
```

```lua
-- profiles/c.lua
local keys = require("ode.keys")
return {
  label = "C",
  keys = keys.compose(require("keymaps.shared"), require("keymaps.a")),
}
```

```lua
-- keymaps/a.lua
local keys = require("ode.keys")
return keys.compose(
  keys.unbind_action("composer", "composer.send"),
  keys.map {
    composer = {
      enter = keys.action("editor.newline"),
      ["ctrl+enter"] = keys.action("composer.send"),
    },
  }
)
```

C is built-in defaults + Shared + A; another profile can use Shared + B instead.
A set has no effect until a profile includes it. `compose` creates a new value,
leaving inputs unchanged. Later layers win at equal context/state specificity;
conditional completion and more-specific contexts retain ownership. In this
example, ordinary Enter inserts a newline while a visible completion still
accepts Enter. Selected unavailable actions consume the key and report a reason.

| Helper | Meaning |
| --- | --- |
| `keys.action(id, argument?)` | One named invocation, with an optional integer/string argument or count descriptor |
| `keys.map { context = { sequence = action } }` | Concise contextual declarations |
| `keys.when(conditions, action)` | Boolean eligibility conditions such as `{ failed_send = true }` |
| `keys.capability(name, action)` | An explicit capability eligibility filter, not a capability grant |
| `keys.block()` | Consuming map value without an action |
| `keys.unbind_action(context, action)` | Remove inherited aliases for an action |
| `keys.unbind { context, keys?, action? }` | Remove inherited key/action matches; at least one selector is required |
| `keys.compose(...)` | Ordered composition of keymap values |
| `keys.records { bind, unbind, block }` | Full record form for aliases, conditions and migration |

Each string is a sequence with spaces between strokes: `"g g"`, not `"gg"`.
In record form, `keys = { "ctrl+enter", "alt+enter" }` supplies aliases.
Unbinds affect lower layers, not independent child-context declarations.
Blocks use normal binding priority rather than globally vetoing a key.

For multiple conditional rules on one key, use records rather than duplicate Lua
literal keys, which Lua overwrites before the validator can inspect them:

```lua
local keys = require("ode.keys")
return keys.map {
  { context = "message", keys = { "alt+r" },
    action = "message.reply", when = { failed_send = false } },
  { context = "message", keys = { "alt+r" },
    action = "message.send.retry", when = { failed_send = true } },
  { context = "message", keys = { "ctrl+d" }, block = true },
}
```

Normalized duplicate/conflicting rules within a layer, invalid prefixes, unknown
contexts/actions/conditions/capabilities and invalid arguments fail validation.
F1 Help shows effective keys, availability and the captured originating context.
A failed profile replacement retains the previous active configuration.

## Navigation counts

A supported navigation action can opt into an optional decimal prefix using
`keys.count { default = 1 }`. The Shared example makes `j` move one message,
`3j` move three and `12j` move twelve. The command terminates the number, so no
Enter or number-completion timeout is needed. One validated integer argument is
passed to the action; the key is not replayed repeatedly.

Counts start with 1–9, then accept further digits including zero. A standalone
leading `0` retains its normal binding. Count/digit ambiguity and invalid argument
ranges are errors. Counts are scoped to supported navigation contexts; digits
remain text in composers, search, login and secret inputs. Escape, paste,
interaction changes and successful profile switches cancel pending input.

## Computation and limits

```lua
local env = require("ode.environment")
local remote = env.getenv("SSH_CONNECTION") ~= nil
return {
  network = { request_timeout = remote and 180 or 120 },
  logging = { level = env.getenv("ODE_DEBUG") and "debug" or "off" },
}
```

Environment helpers expose `os`, `arch`, `getenv(name)` and `hostname()`.
Ordinary table/string/math/UTF-8 operations and local functions are available.
No account credentials, live widgets, action callbacks, native modules, OS/IO/debug
libraries, shell execution, network access or coroutines are exposed. Dynamic code
loading and `pcall`/`xpcall` are unavailable; the latter cannot be used to swallow
execution-limit errors. This is a startup configuration runtime, not a plugin API.

Evaluation is bounded: 32 MiB VM memory, two million instructions and a two-second
execution budget; 1 MiB per source, 4 MiB total, at most 128 source files and 64
profiles including Default. Keymaps are limited to 1,024 layers and 2,048 configured
binding/removal/block operations. Oversized or invalid candidates do not partially
activate. Errors retain trusted source/profile/declaration information without
echoing arbitrary runtime error payloads or credentials.

## Inspection and explicit legacy migration

```sh
ode config path
ode config check
ode config show --sources
ode --config /path/to/config.lua config check
```

Inspection evaluates configuration without unlocking credentials, creating an
account registry or opening native widgets. `show` describes declared/default
configuration; remembered active selection remains application data. Legacy
TOML/JSON can still be inspected for import, but is not an ongoing Lua overlay.

For an existing installation:

```sh
ode config migrate         # Preview the import report; no writes.
ode config migrate --apply # Explicitly import accounts/state and publish config.lua.
```

Migration preserves original files and existing session/vault/SDK paths. It imports
logical removals and remembered state; removed inherited accounts do not reappear.
Account-specific preferences become named imported preference profiles that you
can choose in the switcher. They no longer follow account switches automatically.
Conflicting account-specific process policies require resolution before applying;
the preview explains this rather than silently dropping policy. An existing Lua
entry with different content is not overwritten. Interrupted imports can be
retried; they must not duplicate accounts or reset encrypted stores.

Legacy `default_profile` selected an account; new Lua `default_profile` selects a
preference-profile fallback. Migration preserves the old account selection as
application data rather than reinterpreting its name. There is no Lua startup
account/room declaration. Account CLI selection remains `-P/--profile` for
compatibility and does not select a preference profile.
