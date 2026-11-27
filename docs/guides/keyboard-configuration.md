---
kind: guide
status: current
---

# Legacy TOML/JSON keyboard declarations

The active configuration interface is [Lua](lua-configuration.md). This guide
retains the earlier TOML/JSON model for inspection and explicit import with
`ode config migrate`; it is not an ongoing runtime overlay. The equivalent Lua
key values pass through the same contextual binding validator.

Legacy process-wide keyboard declarations use `[keyboard]` in an existing
`config.toml`. They apply at sign-in, account dialogs and the authenticated UI;
`[profiles.NAME.keyboard]` is not supported. JSON accepts the same document model.
Import into Lua explicitly before runtime startup; hot reload remains deferred.

Validate legacy declarations before importing:

```sh
ode config check
ode config show --sources
# For a specific file:
ode --config /path/to/config.toml config check
```

These commands need no account, native UI, credential unlock or network session.
An invalid keyboard document prevents startup and identifies its source file and
declaration, such as `keyboard.bind[0]`. `show --sources` includes normalized
keyboard records and their file/table origins, including included files. Its
keyboard section describes configured declarations over built-in defaults;
F1 Help shows their effective bindings in the current interaction.

## Bind, unbind and block

This example makes ordinary Enter insert a newline and Ctrl+Enter send:

```toml
[keyboard]
version = 1

[[keyboard.bind]]
context = "composer"
keys = ["enter"]
action = "editor.newline"

[[keyboard.unbind]]
context = "composer"
action = "composer.send"

[[keyboard.bind]]
context = "composer"
keys = ["ctrl+enter"]
action = "composer.send"
```

Enter still accepts a visible completion. That state-specific binding is more
specific than an ordinary composer remap. The action-wide unbind removes inherited
Send aliases, including Alt+Enter, while the new Ctrl+Enter binding in the same
file survives.

`version` defaults to `1` when omitted. Unknown versions, fields, contexts,
actions, conditions, capabilities, unsupported action/context combinations and
invalid arguments are errors. Each operation is a separate `[[keyboard.bind]]`,
`[[keyboard.unbind]]` or `[[keyboard.block]]` table. There is no `mode` field.

| Operation | Meaning |
| --- | --- |
| `bind` | Assign an action to the listed keys in a context. Other keys for the action remain. |
| `unbind` | Remove inherited assignments selected by `action`, `keys`, or both. Both selectors mean their intersection; at least one is required. |
| `block` | Consume the listed keys when this contextual binding wins, without invoking an action. |

Unbinds affect lower source providers, including built-in defaults. They do not
remove new bindings in the same document, unregister an action, globally edit a
parent's defaults, or erase independently declared child-context bindings. An
unbound key can reach another eligible binding or ordinary text input.

Blocks use the same context/state precedence as binds; they are not a global
veto. For example, an ordinary composer Enter block does not automatically beat
completion acceptance. To suppress all inherited assignments on Enter at that
scope, explicitly unbind the key before declaring the block:

```toml
[[keyboard.unbind]]
context = "composer"
keys = ["enter"]

[[keyboard.block]]
context = "composer"
keys = ["enter"]
```

Tables are declarations, not an ordered program. Rearranging binds, unbinds and
blocks within one document does not change their meaning. Conflicting assignments
in the same source are errors.

## Keys, aliases and chords

Each string in `keys` is one sequence. Spaces separate strokes; the outer array
provides aliases:

```toml
# Two aliases for one action:
keys = ["ctrl+enter", "alt+enter"]
```

```toml
# One chord: g followed by g:
keys = ["g g"]
```

```toml
# Two alternative chords:
keys = ["g 3", "ctrl+k ctrl+t"]
```

Use names such as `enter`, `escape`, `tab`, `space`, `up`, `home` and `f1`, with
modifiers such as `ctrl+`, `alt+` and `shift+`. Use `space` for a space key, since
literal whitespace separates strokes. Write `g g`, not `gg`, for two presses.
Canonical aliases refer to the same key and cannot evade conflict checks.
A sequence invokes one action; it is not a macro or a list of actions. An
incomplete chord times out after one second; Escape, paste and interaction
changes cancel pending chords. A single binding that conflicts with a longer
sequence prefix is rejected.

## Contexts, arguments and conditions

Open F1 Help at the surface you want to customize. Its Context inspector exposes
the originating semantic context, action IDs, effective keys, conditions and
availability. Help keeps that origin while you type in its own search field.
The command palette also discovers actions from its originating interaction.
Use supported semantic names such as `message`, `composer`,
`room_picker.query`, `room_picker.results`, `login.query`, `secret`, `image` and
`video`. Internal identity facts and reserved historical engine names are not
public configuration selectors; `config check` validates the public vocabulary.

A more specific interaction context owns its bindings before an ancestor, and
state-specific variants retain their specificity. A `room_picker.results` remap
therefore leaves query editing alone. Ordinary message bindings retain the normal
text-selection guard, so a remap does not unexpectedly navigate messages while
text is selected. Explicit supported `when` conditions can select another
situation. Repeating a normal guard does not create extra precedence.

Arguments are action-validated integers or strings. For example:

```toml
[[keyboard.bind]]
context = "message"
keys = ["g 3"]
action = "selection.move"
argument = 3

[[keyboard.bind]]
context = "chat"
keys = ["alt+1"]
action = "room.select"
argument = "!team:example.org"

[[keyboard.bind]]
context = "app"
keys = ["alt+p"]
action = "command.palette.show"
```

`selection.move` accepts an integer from -10000 through 10000; positive values
move forward. `room.select` requires a Matrix room ID, rather than a room name or
alias. Most actions take no argument. Arguments do not grant permission to act on
an unavailable room or message.

`when` is a conjunction of boolean conditions. Quote dotted names in TOML to keep
them literal keys:

```toml
[[keyboard.bind]]
context = "message"
keys = ["r"]
action = "message.send.retry"
when = { failed_send = true }

[[keyboard.block]]
context = "help.body"
keys = ["alt+x"]
when = { "help.visible" = true }
```

The supported conditions are `completion_visible`, `emoji_exact`, `failed_send`,
`editing`, `text_selected`, `message_target`, `finder.shown`, `readers.modal`,
`readers.filter`, `help.visible`, `image.canvas`, `video.canvas` and `upload`.
Values must be `true` or `false`; there are no expressions or executable
predicates. Session IDs, widget IDs and media generations are private runtime
identity, not conditions.

A bind can specify `capability = "editable"`, `"selectable"`, `"scrollable"`,
`"activatable"` or `"secret_editable"` to select a supported implementation.
A capability narrows applicability; it cannot grant editing to a button or Undo
to a secret field. It also does not turn an explicit configured assignment into a
lower-priority built-in default. Existing context and state specificity still
apply. Generic `control.activate` bindings require the `activatable` selector.

Context mismatches skip a binding. Once a binding wins, an unavailable action
consumes the key and explains why; it does not fall through to another action or
insert text. Global `app` rules apply at sign-in too. A supported action whose
implementation is absent there, such as `command.palette.show`, reports that it
is unavailable in the current interaction.

## Multiple files

The existing configuration discovery and include order also controls keyboard
providers. Each main file loads before its includes; directory includes load
`.toml` and `.json` files in lexicographic order. Later discovered configuration
locations follow earlier ones. Keyboard arrays accumulate across files instead
of replacing earlier arrays. Later sources win within the same context/state
specificity; they do not automatically defeat a more specific child or completion
binding. Nested includes remain unsupported.

Keep keyboard declarations in an included file if that makes them easier to
maintain. Account creation and editing preserve unrelated keyboard configuration.
A failed startup configuration must be fixed before relaunching; there is no
runtime script execution or live replacement interface in this configuration
format.
