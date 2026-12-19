---
kind: guide
status: current
---

# Lua configuration and preference profiles

Ode uses one `config.lua` entry point for behavior and policy. It evaluates the
entry and explicitly required modules once at startup, validates every preference
profile, then activates one complete configuration. Editing files requires a
restart; switching an already loaded profile does not rerun Lua.

The cutover is accepted locally on macOS arm64. See the
[execution record](../history/results/lua-configuration-results.md) for source,
validation and platform limits. This guide documents the implemented interface.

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

## Accent color

Ode follows the terminal palette by default. Set a shared accent, or override it
in a preference profile; the override applies in Auto, Light and Dark appearance.

```lua
local ode = require("ode")
ode.set("appearance.accent", "cyan")
ode.profile("work", function(profile)
  profile:set("appearance.accent", "#7aa2f7")
end)
ode.profile("terminal", function(profile)
  profile:set("appearance.accent", "terminal") -- Reset the inherited override.
end)
```

Values are exactly `#RRGGBB` (hex digits may be upper or lowercase), `terminal`, or
one of these lowercase ANSI names: `black`, `red`, `green`, `yellow`, `blue`,
`magenta`, `cyan`, `white`, `bright-black`, `bright-red`, `bright-green`,
`bright-yellow`, `bright-blue`, `bright-magenta`, `bright-cyan`, `bright-white`.
ANSI names follow the terminal's palette. Omission uses the inherited value;
`terminal` restores the theme's default accent. Returned-table configuration uses
`profile_defaults.appearance.accent` and `profiles.<id>.appearance.accent`.
Retired named-theme settings remain invalid.

## Entry point and modules

Discovery checks `$XDG_CONFIG_HOME/ode/config.lua`, falling back to
`~/.config/ode/config.lua` when the XDG variable is unset or not absolute. On macOS,
`~/Library/Application Support/ode/config.lua` takes precedence; on Windows,
`%APPDATA%\ode\config.lua` takes precedence. Only one Lua entry is evaluated;
these are not implicit merge layers.

`ode -C DIRECTORY` uses that exact directory. `ode --config FILE.lua` uses an
exact entry file. Modules resolve relative to the selected entry's directory,
using dotted names, `module.lua` files and `module/init.lua` directory entries.
A file takes precedence over a directory entry for the same module name. Native modules and modules outside that root
are unavailable. Merely placing a profile file in a directory does not register it.

```lua
-- config.lua
local ode = require("ode")

ode.set("default_profile", "c")
ode.set("messaging.default_markup", "markdown")
ode.set("notifications.channels", { "bell" })

require("keymaps.shared")
require("keymaps.a")
require("keymaps.b")
require("profiles.c")
require("profiles.d")
```

`ode.set(path, value)` sets a dotted setting path. Messaging, notification, navigation and appearance paths
supply shared profile defaults; process paths such as `network.request_timeout`
set process policy. Settings take individual scalar leaves, for example
`ode.set("messaging.typing_notices.send", false)`. The structured
`network.proxy.headers` leaf accepts a header table, copied at declaration time;
other settings do not accept nested tables. Repeating a setting leaf uses the
last assignment. Unknown paths and invalid values fail validation. No returned
root table is needed.

IDs (`c`, `d`) are stable references; labels can change independently. Profile IDs
use ASCII letters/digits, periods and hyphens, starting with a letter or digit.
`default` is reserved for the built-in profile. Duplicate profile or keymap set
names are errors. Definitions can refer to named maps declared later; references
resolve after evaluation. An undefined reference fails the complete candidate.

Required modules may declare settings, maps and profiles without returning a
value. Each module evaluates once per startup, including modules returning `false`.
Modules may also export strings, numbers, booleans, tables, typed keymap values or
functions. Profile switching invokes no Lua callback. See the complete
[modular example](../examples/lua-profiles/config.lua).

Existing configurations that return a root table remain supported, including
migration output and `ode.keys` composition. Choose one root style: combining
`ode` declarations with a returned configuration table is an error. Requiring
`ode` alone does not count as a declaration.

## Process policy and profile preferences

| Setting namespace | Contents | Switches with profile? |
| --- | --- | --- |
| `storage` | `data_directory`, `cache_directory`, `downloads_directory`, `new_vault_provider` (`keyring` or `passphrase`) | No |
| `network` | `request_timeout` seconds, `sync_retry_delay_ms`, `verify_tls`, `proxy` | No |
| `logging` | `level`, `max_files`, `directory`; `RUST_LOG` still takes precedence | No |
| `cache` | `max_size`, `max_file_size`, `max_idle`, `cleanup_interval` | No |
| `history` | `window_events`, `cached_rooms` | No |
| `events` | `show_state_events` | No; changing ingestion policy requires restart |
| `messaging`, `notifications`, `navigation`, `appearance` | Shared preference defaults, overridable with `profile:set` | Supplies shared profile defaults |
| `ode.profile(...)` | Explicit named preference profiles with ordered keymap sets | Select one |
| `default_profile` | Startup fallback preference-profile ID | Does not overwrite remembered selection |

Use `profile:label(text)`, `profile:set(path, value)` and
`profile:use_keymaps(...)` inside an `ode.profile` callback. Profile settings accept
`messaging`, `notifications`, `navigation` and `appearance` paths. Unsupported process paths in a profile are
errors. Preferences merge field by field over shared defaults, then
application/built-in defaults. In the compatible returned-root form, these are
`profile_defaults`, `profiles` and profile `keys` fields. Explicit Lua values
override remembered UI preferences where applicable.
Profile switching starts from the target's defaults and declarations; old profile
values do not accumulate.

Messaging accepts `default_markup` (`markdown`, `html`, `plaintext`),
`typing_notices = { send, display }` and `read_receipts = { send, display }`.
A false receipt-send preference requests private read receipts; it does not disable
local read tracking. Notifications accept `enabled`, `channels`, `show_message`,
`sound_hint` and `name_format` (`username`, `localpart`, `displayname`). `channels`
is a list of unique destinations: `terminal`, `bell`, and `desktop` when built with
desktop support. Multiple selections deliver independently; `{}` disables all
delivery channels and replaces inherited selections. The alpha `notifications.via`
pipe-string API was removed: replace `"desktop|bell"` with `{ "desktop", "bell" }`. Personal room
and user name overrides are application data, not Lua declarations.

On Windows, the first enabled desktop notification registers Ode as a sender and
creates a per-user Start Menu shortcut. This requires no administrator access.
Ode preserves unrelated registrations and shortcuts; a conflicting registration
prevents desktop delivery and is reported in the log.

Proxy configuration is optional. Omit it to honor system proxy settings; use
`ode.set("network.proxy.url", "")` to disable proxying. An explicit proxy can
contain `url`, `auth` and `headers` leaves. For example:

```lua
ode.set("network.proxy.url", "http://localhost:8080")
ode.set("network.proxy.auth", "Bearer example") -- Replace with your proxy authorization.
ode.set("network.proxy.headers", {
  ["X.Example"] = { "one", "two" },
})
```

Header names are literal table keys, so periods are preserved. Each value can be
a string or a list of strings. Changing the original Lua table after `set` does
not change the declared headers. Config inspection redacts sensitive values.

Paths support home/environment expansion and resolve relative to the entry file.
Changing a root does not relocate existing account stores. Existing vaults retain
their actual provider; `new_vault_provider` is a preference for new vaults only.
Cache size/idle limits accept `"unlimited"`; `cleanup_interval` accepts `"disabled"`.
History defaults are 2,000 events and 8 rooms; supported ranges are 256–65,535 events
and 1–1,024 cached rooms. Pending sends and real unsent drafts remain protected.

## Composable keymap sets

```lua
-- keymaps/shared.lua
local ode = require("ode")

ode.keymap("shared", function(map)
  map:bind("message", "alt+y", "message.copy")
  map:bind("message", "j", "selection.next")
  map:bind("message", "k", "selection.previous")
end)
```

```lua
-- keymaps/a.lua
local ode = require("ode")

ode.keymap("a", function(map)
  map:unbind("composer", { action = "composer.send" })
  map:bind("composer", "enter", "editor.newline")
  map:bind("composer", "ctrl+enter", "composer.send")
end)
```

```lua
-- profiles/c.lua
local ode = require("ode")

ode.profile("c", function(profile)
  profile:label("C · Compose")
  profile:use_keymaps("shared", "a")
  profile:set("notifications.enabled", false)
end)
```

C is built-in defaults + Shared + A; another profile can use Shared + B instead.
Use `ode.use_keymaps("shared")` to apply named maps to shared defaults, including
the built-in Default profile. These maps precede each profile's own maps, so a
profile can override them. References may point to maps declared later. A set
has no effect until shared defaults or a profile includes it. `use_keymaps` appends named sets
in explicit order; later sets win at equal context/state specificity. Conditional
completion and more-specific contexts retain ownership. In this example, ordinary
Enter inserts a newline while a visible completion still accepts Enter. Selected
unavailable actions consume the key and report a reason.

| Builder method | Meaning |
| --- | --- |
| `map:bind(context, key, action, argument?)` | One named invocation, optionally with an integer/string argument |
| `map:bind(context, key, action, options)` | Options: `argument`, `count = false`, `when`, `capability` |
| `map:unbind(context, { action?, keys? })` | Remove inherited key/action matches; at least one selector is required |
| `map:block(context, key, options?)` | Consume a winning event without invoking an action; optional `when` conditions |
| `ode.use_keymaps(...)` | Append shared default maps, inherited by every profile |
| `profile:use_keymaps(...)` | Append profile maps after shared default maps |
| `profile:set(path, value)` | Override a messaging, notification, navigation or appearance preference |
| `profile:label(text)` | Set the profile's display name |

Use short positional arguments for context, key and action. For advanced behavior,
put `argument`, `count`, `when` and `capability` in one final options table. For
example, `{ argument = 3 }` sets a fallback movement amount, while
`{ argument = 3, count = false }` fixes that amount and disables numeric prefixes
for this binding. Scalar argument shorthand remains supported.

Host modules and scoped builders expose read-only methods. Use
`profile:label("Work")`, not `profile.label = "Work"`. Property assignments fail
instead of silently changing a temporary table; this also applies to methods such
as `map.bind`, `ode.set` and host helper modules. Builders are sealed after startup.

Each key string is a sequence with spaces between strokes: `"g g"`, not `"gg"`.
Call `bind` again to declare an alias. An unbind's `keys` selector accepts a string
or a list of sequence strings. Unbinds affect lower layers, not declarations in
the same named set or independent child-context declarations. Blocks use normal
binding priority rather than globally vetoing a key. A capability option is an
eligibility filter, not a capability grant.

An unbind is a declaration about inherited layers, not an imperative undo. These
statements deliberately retain the new Alt+Enter binding:

```lua
ode.keymap("compose", function(map)
  map:bind("composer", "alt+enter", "editor.newline")
  map:unbind("composer", { keys = "alt+enter" })
end)
```

The unbind removes inherited Alt+Enter matches. Moving it above the bind produces
the same layer. Omit the bind to remove a shortcut, or use `block` to consume it.

For multiple conditional rules on one key, use separate calls:

```lua
local ode = require("ode")

ode.keymap("retry", function(map)
  map:bind("message", "alt+r", "message.reply", {
    when = { failed_send = false },
  })
  map:bind("message", "alt+r", "message.send.retry", {
    when = { failed_send = true },
  })
  -- Consume Ctrl+D only while the selected message has a failed send.
  map:block("message", "ctrl+d", { when = { failed_send = true } })
end)
```

Normalized duplicate/conflicting rules within a set, invalid prefixes, unknown
contexts/actions/conditions/capabilities and invalid arguments fail validation.
All named sets have their metadata and internal conflicts checked, including sets
not used by a profile. Every complete profile and the shared defaults are also
validated against inherited bindings. F1 Help shows effective keys, availability
and the captured originating context. A failed profile replacement retains the
previous active configuration.

The compatible value API remains available through `require("ode.keys")`:
`action`, `count`, `map`, `when`, `capability`, `block`, `unbind_action`, `unbind`,
`compose` and `records`. These helpers construct typed keymap values for the
returned-root form. Declaration builders also accept a typed action value in
place of an action ID.

## Navigation amounts and numeric prefixes

`selection.next` and `selection.previous` move one item by default. They accept a
positive integer argument from 1 through 10,000; direction belongs to the action.
Numeric prefixes work automatically in supported navigation contexts: the Shared
example makes `j` move one message, `3j` move three and `12j` move twelve. The
command terminates the number, so no Enter or number-completion timeout is needed.
The action receives one validated amount; keys are not replayed repeatedly.
Native list movement clamps at the ends and emits at most one change event.

`viewport.scroll_up` and `viewport.scroll_down` scroll by rendered rows. They
accept the same positive integer range. With no argument, they use the active
profile's `navigation.scroll_lines` preference. The default, `"auto"`, computes
half the current viewport height, rounded down with a minimum of one row, at each
invocation. In the message timeline, Ctrl+U and Ctrl+D use these actions and keep
the selected message and viewport together. Other native scrolling actions retain
their existing units, including fifth-view and full-page movement.

```lua
ode.set("navigation.scroll_lines", "auto") -- Shared default; omit for the same behavior.

ode.profile("reading", function(profile)
  profile:set("navigation.scroll_lines", 8)
  profile:use_keymaps("reading")
end)

ode.keymap("reading", function(map)
  map:bind("message", "ctrl+d", "viewport.scroll_down")
  map:bind("message", "alt+j", "selection.next", { argument = 5 })
  map:bind("message", "alt+k", "selection.previous", {
    argument = 5,
    count = false,
  })
end)
```

A typed prefix overrides the binding argument, which overrides the profile's
scroll preference, which overrides the computed viewport default. Thus Alt+J moves
five items, while `3` followed by Alt+J moves three. Ctrl+D in the Reading profile
scrolls eight rows; `3` followed by Ctrl+D scrolls three. Alt+K without a prefix moves five
items. If a numeric prefix is pending, this binding consumes it with an
explanation and does not move. Ordinary selection defaults to one
item rather than consulting the scroll preference.

Counts start with 1–9, then accept further digits including zero. A standalone
leading `0` retains its normal binding. Count/digit ambiguity and invalid argument
ranges are errors. Digits remain text in composers, search, login and secret
inputs. Arbitrary integer arguments, including custom action arguments, do not
implicitly enable prefixes. Escape, paste, focused-instance or session changes,
and successful profile switches cancel pending input.

The older `keys.count { default = ... }` helper and `selection.move` action remain
supported for compatibility, but are deprecated for ordinary navigation config.
A legacy negative default retains its direction: `-5` invokes five steps backward
without a prefix and three backward with `3`. Legacy descriptors cannot be
combined with `argument`; new bindings should use the directional action names
and optional positive arguments above.

## Custom composer actions

Define a named callback during startup, then invoke it through the same keyboard,
palette and Help registry as built-in actions:

```lua
local ode = require("ode")

ode.action("user.insert_signature", function(ctx, text)
  ctx.composer:insert(text)
end, {
  title = "Insert signature",
  description = "Insert a signature at the composer cursor",
  context = "composer",
  argument = { type = "string", default = "\n— Robb" },
})

ode.keymap("editing", function(map)
  map:bind("composer", "alt+s", "user.insert_signature")
  map:bind("composer", "alt+shift+s", "user.insert_signature", {
    argument = "\nCheers,\nRobb",
  })
end)
ode.use_keymaps("editing")
```

Alt+S uses the action's default; Alt+Shift+S supplies a binding argument override.
Open the palette from the composer and choose **Insert signature** to use the
default without a shortcut. Help uses the configured title, including for unbound
actions. Palette and Help keep their originating interaction while their own
query takes focus. A changed room, scene or composer invalidates the old target.
An unavailable winning binding consumes its event and reports the reason.

`ode.action(id, callback, options)` is a declaration, so it cannot be combined with
a returned root table. IDs start with `user.` and have named ASCII segments.
Options require `title` and `context = "composer"`; `description` is optional.
Omit `argument` for no argument, or declare `type = "string"` / `"integer"` with
a required matching `default`. Integers may declare integer `min`/`max` bounds.
All bindings and profiles validate their arguments before activation.

This initial capability exposes only `ctx.composer:insert(text)` for an ordinary
message composer. Inserts occur at its current cursor, replacing any selection.
Successful queued inserts become one undoable edit. A callback error or limit
failure applies no composer edit; it does not roll back private Lua variables.
The context expires after the invocation and cannot be reused by another action.
No send, account, secret-field, shell, network, timer or event APIs are exposed.

The startup VM is retained only when actions are registered. Each invocation
gets a fresh cooperative budget of 100,000 instructions and 100 ms, with the
existing 32 MiB Lua memory limit. At most 64 actions, 128 insert operations and
32 KiB of inserted text per invocation are supported; string arguments are also
limited to 32 KiB. Errors retain trusted locations/categories and redact payloads.
Host declarations stay sealed. Require helper modules at startup; callbacks may
reuse cached modules but do not load new source files after evaluation. File edits
still require a restart. This is a bounded command extension, not a general plugin
runtime or hot reload system.

`config actions` describes the built-in catalogue without loading configuration;
`config show` additionally lists configured `custom_actions`. Inspection redacts
custom argument defaults and explicit binding values. LuaLS provides callback
context/method hints; per-action scalar argument validation remains authoritative
in `config check` and invocation.

## Computation and limits

```lua
local ode = require("ode")
local env = require("ode.environment")
local remote = env.getenv("SSH_CONNECTION") ~= nil
ode.set("network.request_timeout", remote and 180 or 120)
ode.set("logging.level", env.getenv("ODE_DEBUG") and "debug" or "off")
```

Environment helpers expose `os`, `arch`, `getenv(name)` and `hostname()`.
Ordinary table/string/math/UTF-8 operations and local functions are available.
No account credentials, live widgets, native modules, OS/IO/debug libraries,
shell execution, network access or coroutines are exposed. Registered composer
actions receive only the bounded invocation context described above. Dynamic code
loading and `pcall`/`xpcall` are unavailable; the latter cannot be used to swallow
execution-limit errors. Declarations run at startup; registered composer callbacks run on invocation.

Evaluation is bounded: 32 MiB VM memory, two million instructions and a two-second
execution budget; 1 MiB per source, 4 MiB total, at most 128 source files and 64
profiles including Default. Keymaps are limited to 1,024 layers and 2,048 configured
binding/removal/block operations. Oversized or invalid candidates do not partially
activate. Errors retain trusted source/profile/declaration information without
echoing arbitrary runtime error payloads or credentials.

## Editor support and catalogue discovery

```sh
ode config schema
ode config actions
ode config lua-types
ode config lua-types --module ode.keys
ode config lua-types --module ode.environment
```

These commands describe the supported API without loading the configuration,
opening accounts or creating application files. They remain usable when a config
contains an error. Schema output lists settings, types, defaults, scope and the
same action/context/condition/capability metadata used by validation. It describes
available operations, not availability for a particular focused live widget.

Generated LuaLS library files ship in `docs/lua/`. Add that directory to LuaLS's
`workspace.library` for completion of `require("ode")`, setting paths, scoped
builders, actions and options. LuaLS provides completion and known-name checking,
but does not reliably correlate a dotted setting path with its value type across
function overloads. Use `ode config check` for authoritative value, argument and
composition validation. For a separate library directory, generate files
without loading them as configuration:

```sh
mkdir -p /path/to/ode-lua-library/ode
ode config lua-types > /path/to/ode-lua-library/ode.lua
ode config lua-types --module ode.keys > /path/to/ode-lua-library/ode/keys.lua
ode config lua-types --module ode.environment > /path/to/ode-lua-library/ode/environment.lua
```

Generated files are editor metadata, not executable config modules. Declaration
errors and `config show --sources` retain the actual setter/operation source line.
Returned-table configurations keep scope-level provenance where exact assignment
locations cannot be recovered. Diagnostics never print arbitrary values.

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
