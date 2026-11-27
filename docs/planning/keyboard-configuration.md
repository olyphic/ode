---
kind: plan
status: accepted
---

# Keyboard configuration implementation

This plan records the accepted TOML/JSON version 1 model and its implementation
following the user's authorization to begin. The loader, static metadata,
normalization, provider activation and end-user documentation are implemented;
workspace, frontend, native PTY and disposable-server acceptance passed locally
on macOS arm64; independent review closed with no actionable defect.
Use the [keyboard configuration guide](../guides/keyboard-configuration.md) for
supported syntax and the execution record below for exact validation evidence.

It builds on the accepted [foundation](keyboard-foundation.md), whose
[results](../history/results/keyboard-foundation-results.md) remain the historical
foundation acceptance record. The source model is implemented in
`src/keyboard_config.rs`, `src/frontend/keyboard_catalogue.rs`, the keyboard engine
and surface adapters, and the existing config loader/inspection path.

## Accepted decisions

- Use `bind`, `unbind` and `block` records with no generic per-binding mode.
- Load global `[keyboard]` through existing ordered TOML/JSON files and includes.
- Interpret each `keys` string as one sequence, with spaces between strokes;
  the outer array contains aliases.
- Preserve context-specific and state-specific behavior, including Enter accepting
  completion when ordinary composer Enter is remapped to newline.
- Separate ordinary applicability guards and capability selectors from state
  priority; retain explicit action availability after selection.
- Validate supported inactive surfaces before authentication, without native UI.
- Keep Lua authoring/execution, action scripts, macros and hot reload deferred.

## Compare the models

| Model | Simple remap | Conditional alternatives | Whole-action key set | Assessment |
| --- | --- | --- | --- | --- |
| Context/key map | Very compact | One key needs multiple records, making values polymorphic | Needs another convention | Attractive shorthand; weak canonical model |
| Action-to-keys map | Compact for a complete key set | Awkward when the same key selects different actions | Implicitly replaces every alias | Reintroduces the original replacement ambiguity |
| Rule records with bind/unbind/block | A little more verbose | Same shape as an ordinary binding | Explicit unbind plus bind | Accepted canonical model |

TOML and JSON author the same format-independent candidate. A future Lua provider
could offer constructors, loops, reusable fragments and explicit transformations
without introducing a different precedence model.

## Implemented document model

Use process-wide `[keyboard]`, alongside the existing top-level settings.
It applies to login, account dialogs and authenticated UI. Per-account keyboard
configuration is outside version 1. Existing config discovery/include ordering
is preserved.

```text
KeyboardDocument
  version: 1
  bind: Binding[]
  unbind: Removal[]
  block: Block[]

Binding
  context: supported semantic context
  keys: nonempty list of key sequences (aliases)
  action: registered action name
  argument?: action-validated integer or string
  capability?: supported capability selector
  when?: conjunction of named boolean conditions

Removal
  context: supported semantic context
  keys?: nonempty list of key sequences
  action?: registered action name
  # at least one of keys or action is required

Block
  context: supported semantic context
  keys: nonempty list of key sequences
  when?: conjunction of named boolean conditions
```

The current foundation supports no argument, an integer, or a string. Do not
advertise object arguments or action lists before those contracts exist. Targets
are resolved by the action/interaction; user config does not contain widget IDs,
focus generations, session identities or arbitrary target snapshots.

`when` is data evaluated against the live interaction on each event. The finite
public vocabulary includes `completion_visible`, `failed_send`, `editing`
and `text_selected`. Internal identity facts such as `client.instance:*` and
media generations are never user predicates. Unknown names are errors. There
is no textual expression language, Lua predicate callback or numeric priority in
this first model. Capabilities select existing implementations; they cannot grant
editor operations to secret fields or buttons.

Context metadata defines ordinary applicability guards consistently for default
and configured bindings. An explicitly supplied predicate can select a different
supported situation, e.g. `when = { text_selected = true }`; predicates left
unspecified retain the normal guard. Repeating a normal guard is redundant and
must not manufacture extra precedence. Action permissions/availability are
separate and cannot be overridden by a predicate.

## Meaning of the three verbs

**Bind:** supply an action for these keys in this context and situation. Other
shortcuts for that action remain intact. An ordinary rule retains the context's documented normal activation guards
(for example, not navigating messages while text is selected), without inheriting
its definition from the particular key being replaced. It overrides the lower
ordinary assignment; it does not erase a more specific state variant such as
completion. More specific child contexts retain ownership.
A matched unavailable action consumes the event and explains why.

**Unbind:** remove inherited assignments matching a selector. `action` alone
clears inherited keys for that action; `keys` alone clears inherited assignments
for those keys; both mean their intersection. It does not unregister an action,
remove other aliases, or suppress the current document's new bindings. Removal
applies at the named context and its inherited use in descendants; it does not
globally edit parent defaults or erase independently declared child bindings.
Unbinding permits another eligible rule/native text handling to receive the key;
it is not a guarantee that the key becomes inactive.

**Block:** a binding that consumes the key without invoking an action when it
wins. It uses context/condition specificity just like a bind, not global veto
priority. To block Enter even during completion, explicitly remove its inherited
assignments for that context first, then block it. This avoids a hidden priority
exception for blocks.

Lists are declarations, not an ordered command program. Unbinds affect inherited
layers; binds and blocks declare this document's rules. Their textual order does
not change the result. Conflicting duplicate rules within one source are errors.
An action-wide unbind plus binds is the explicit complete-key-set operation:

```toml
[keyboard]
version = 1

[[keyboard.unbind]]
context = "composer"
action = "composer.send"

[[keyboard.bind]]
context = "composer"
keys = ["ctrl+enter"]
action = "composer.send"
```

This remains expressive without a generic mode field. Whole-action replacement
is useful as a named programmatic transformation, rather than a switch on every
binding.

## Aliases and sequences

Each string in `keys` is one sequence; spaces separate its
strokes. The outer list always means aliases.

Two single-stroke aliases:

```toml
keys = ["ctrl+enter", "alt+enter"]
```

One two-stroke sequence, g followed by t:

```toml
keys = ["g t"]
```

Two sequences for the same invocation:

```toml
keys = ["g t", "ctrl+k ctrl+t"]
```

Use `space` for the space key. Do not guess that `"gt"` means g followed by t:
the current engine can interpret named aliases such as `gt` as punctuation.
Public sequences use explicit stroke boundaries; each stroke is parsed by the
vendored OpenTUI parser and compiled through the existing engine. This is
an authoring grammar, not a second key matcher. Canonical aliases still collide
in validation. Timeout, mismatch, press/repeat/release, paste and Escape policy
remain the foundation's policies. A sequence invokes exactly one action.

The initial format accepts only this spelling. Structural stroke arrays are not
an alternative syntax for `keys`.

## Work through the awkward cases

| User intent | Declaration | Expected result |
| --- | --- | --- |
| Remap ordinary message j | Bind j to another supported action | Ordinary remap wins without copying internal guards; text-selection behavior remains protected |
| Add a Send alias | Bind another key to `composer.send` | Existing Send aliases remain |
| Ordinary Enter becomes newline | Bind Enter to `editor.newline` in composer | Newline normally; completion still accepts Enter when visible |
| Only Ctrl+Enter sends | Unbind Send action-wide; bind Ctrl+Enter to Send | No inherited Send aliases; unrelated completion bindings remain |
| Remove only one alias | Unbind action and key | Other aliases and sibling contexts remain |
| Remove everything inherited on a key | Unbind key without action | Includes conditional variants and inherited blocks at that scope |
| Keep key inert in ordinary message interaction | Block key with the applicable condition | Selected block consumes; more specific situations remain explicit |
| Force an otherwise unavailable Edit | Bind `message.edit` | Still unavailable; consumes with reason; never becomes Reply |
| Reply/retry on one key | Two rules with opposite `failed_send` values | Condition chooses; availability does not choose a fallback |
| Move three messages | Bind `selection.move`, argument 3 | One validated invocation, not three simulated key presses |
| Define a `g t` chord | Bind sequence to one action | Branches with other g sequences; rejects an overlapping single g binding |
| Customize picker results | Target `room_picker.results` | Picker query remains text; Space picker is a sibling |
| Change a global shortcut | Target app | Does not automatically defeat explicit child-context bindings |
| Use a message binding while at login | Load supported but inactive metadata | Valid config; no message handler executes at login |
| Bind Undo to a secret field | Unsupported action/context | Validation error, not a capability grant |
| Typo, conflict, invalid argument or prefix | Invalid candidate | Source-aware error; coherent activation contract retained |

The complete [TOML example](../examples/keyboard-model.toml) uses the supported
format. The paired [Lua example](../examples/keyboard-model.lua) remains an
illustrative deferred design, not an executable configuration file.

## Deferred Lua authoring

Lua is not loaded or executed. A future Lua authoring provider could build or
transform the same document without mutating live maps as a file runs. For example, `set_action_keys(context, action,
keys)` can clear that action's own candidate bindings, add an inherited-action
removal and emit the requested keys. That is where an explicit set/replace
operation is useful. Repeated calls must have defined builder semantics; do not
accidentally accumulate aliases while calling the helper “set”.

Any future returned document must pass the same validation and generation
activation as TOML. Program execution can determine the returned data; list order in that
data does not become binding priority. Config helpers are distinct from scripts
that run when an action is invoked. Lua-defined action handlers, macros, arbitrary
runtime predicates and hot reload remain separate milestones.

Do not silently execute a discovered Lua file. File selection/runtime loading and
standard-library policy need a separate explicit design once Lua authoring is in
scope. Existing JSON config decodes the same document through the typed config
path with the same keyboard semantics.

## Implementation progress and validation boundary

| Slice | Implemented behavior | Acceptance status |
| --- | --- | --- |
| Public metadata | Renderer-free supported context/action/capability/condition catalogue, typed signatures and normalization | Accepted: pure catalogue and workspace tests |
| Guard and precedence model | Ordinary message text-selection guards, explicit capability selectors, state-specific completion ownership and source ranks | Accepted: focused/actual-widget tests and independent review |
| Source documents | Global version 1 TOML/JSON records, ordered include accumulation, key/action/intersection removals and blocks | Accepted: loader, inspection and workspace tests |
| Startup activation | Complete static validation before login/demo; supported inactive operations retained; live availability still checked after selection | Accepted: actual-widget tests and all 58 native cases |
| Discovery and documentation | Effective Help/palette binding queries; configuration inspection with file/table origins; end-user guide/manual/examples | Accepted: built-binary config checks and documentation verification |

The implementation preserves the four reviewed foundation contracts:

1. Context mismatches skip; selected unavailable actions consume with an explanation.
2. Semantic context and interaction identity remain distinct; instance/session changes cancel pending chords.
3. Help and palette retain their originating interaction while their own input uses live focus.
4. Complete candidates activate coherently across native, OpenTUI and discovery maps; failed replacement retains the previous generation.

Read-only `ode config check` and `show --sources` do not construct native widgets,
access credentials or require a running account. Private instance/session/media
facts and reserved historical context strings are not automatically public API.
Unknown fields and unsupported declarations fail startup with source-aware errors.

Final acceptance records the rebuilt revision, full tests, registered native PTY
runs, review findings and platform limits in the separate
[configuration execution record](../history/results/keyboard-configuration-results.md)
and [manifest](../history/baselines/2026-11-26-keyboard-configuration.json).
The original foundation evidence remains unchanged. No Linux/Windows runtime
acceptance is implied by the local macOS run.

## Remaining scope

The TOML/JSON version 1 scope is complete. The separate
[Lua configuration and application-data plan](lua-configuration.md) now owns
the agreed next direction, including module/runtime policy, preference profiles,
account data migration and navigation counts. The examples in this document remain
the delivered v1 model, not the new Lua API. Script-defined action handlers,
multi-action macros and hot reload remain deferred; none is enabled by this loader.
