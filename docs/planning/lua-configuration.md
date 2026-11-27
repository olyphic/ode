---
kind: plan
status: accepted
---

# Lua configuration, preference profiles and application data

Agreed direction: 2026-11-26. Starting source: `2cc01e2`; implementation:
`f9873af`. **L0–L6 is accepted locally on macOS arm64.** The integrated source
passed workspace tests, strict lint/formatting, all 59 native PTY cases and a
disposable Tuwunel integration check. Independent review closed its findings.
The [execution record](../history/results/lua-configuration-results.md) and
[manifest](../history/baselines/2026-11-27-lua-configuration.json) record exact
source/binary identities, checkpoint distinctions and platform limits.

The [keyboard foundation](keyboard-foundation.md) and
[TOML/JSON keyboard implementation](keyboard-configuration.md) are delivered
prerequisites. Their historical acceptance remains valid for those revisions.
This plan owns the Lua cutover, application account registry, preference profile
switching, composable keymaps and optional numeric command counts.

## Decisions and scope

These are the accepted L0–L6 decisions. The declaration API follow-up below
supersedes the returned-root authoring preference while preserving compatibility.

- Lua becomes the single user-authored configuration format. Existing TOML/JSON
  is an import source during migration, not a second ongoing configuration layer.
- Use ordinary Lua modules returning values and one explicit root document.
  Prefer reusable functions and immutable composition over a mutable global
  builder registry. Profile files are explicitly imported, not auto-discovered.
- Process-wide policy is independent of selectable preference profiles.
- Accounts and remembered application state belong to application-owned data.
  Credentials, session envelopes, vaults and SDK stores retain their secure owners.
- Named preference profiles are selected application-wide through a command
  palette switcher. Selection survives restart and account changes. Profiles are
  not assigned to accounts and Lua does not declare accounts.
- Reusable keymap sets compose explicitly per profile. C can use Shared + A;
  D can use Shared + B. A set's definition alone does not activate it.
- Configuration-time computation is supported. Interaction-time predicates stay
  in the typed keyboard engine; there are no arbitrary Lua callbacks on keypress.
- Navigation actions may opt into numeric prefixes such as `j`, `3j`, `12j`.
  Arbitrary numeric captures inside sequences are deferred.
- Action scripts, macros, file watching, hot reload and a general plugin runtime
  remain deferred. Switching an already evaluated profile is not hot reload.

## Current source and architectural constraints

The maintained [field and contract inventory](lua-configuration-inventory.md)
records the L0 decisions, parallel ownership and completed validation. Work started
from `2cc01e2`; the plan itself was committed as `7318f43`.

| Surface | Current owner | Required change |
| --- | --- | --- |
| Discovery, ordered includes, paths | `src/config/loader.rs` | Lua entry/module loading and explicit legacy import |
| Settings, profiles and derived store paths | `src/config/mod.rs` | Separate account identity/storage from process policy and profile preferences |
| Sign-in/account metadata, last-used/removal state | `src/frontend/accounts.rs` | Application registry transactions; no writes to user config |
| Config commands and CLI account selection | `src/config_inspect.rs`, `src/cli.rs` | Lua validation/provenance and distinct account/profile terminology |
| Keyboard candidate/catalogue | `src/keyboard_config.rs`, `src/frontend/keyboard_catalogue.rs` | Reuse typed validation; normalize composed values and count descriptors |
| Activation, selection and discovery | `src/frontend/keyboard*.rs`, Help/palette | Profile-wide preparation, coherent activation and live effective discovery |
| Session/vault identity and stores | `src/session_persistence.rs`, `src/secrets`, `crates/matrix-store` | Preserve existing bindings, leases, paths and encryption |

Read [contribution requirements](../../CONTRIBUTING.md), the
[keyboard migration guide](../guides/keyboard-migration.md),
[account security guide](../guides/accounts-and-security.md),
[library boundaries](../architecture/backend-library-boundaries.md) and
[cache privacy decision](../architecture/cache-privacy-policy.md) before changing
their respective owners. Keep backend storage and normalization independent of
OpenTUI widgets. Do not weaken existing encrypted-store or session-drain contracts.

## Ownership: config versus data

| Item | Destination / rule |
| --- | --- |
| Account ID, Matrix ID, homeserver, nickname, ordering, lifecycle | Small application-owned SQLite registry, readable before account unlock; separate from per-account SDK databases |
| Last-used account, last room per account, selected preference profile | Application state; Lua never rewrites it |
| Custom account/room/user names, favorites, pinned Spaces, appearance choice | Application data at the owning scope; import existing local overrides without altering server-side names |
| Drafts, reply/edit context, queued attachments, navigation/read/scroll state | Existing appropriate application/SDK owner; these are not Lua settings and this plan does not force all of them into the registry |
| Tokens, encryption keys, sessions, vault provider actually in use | Existing secure storage; never Lua or the public registry |
| Existing account storage paths and vault-binding identity | Persisted account storage identity; immutable under nickname/profile changes |
| Data/cache/download roots, new-vault provider preference | Process-wide configuration; changing a root is not a data migration |
| Proxy/TLS/timeouts/retry policy, logging | Process-wide configuration; not switched with a preference profile |
| Keyboard, default markup, typing/receipt preferences, notification behavior/name format | Profile-capable behavior, with explicit shared defaults if needed |
| State-event visibility | Startup `events.show_state_events`; current ingestion filters summaries before projection, so live recovery is a separate transition |
| Cache/history policy | Configuration policy; process-wide in the first version unless a tested live transition is implemented |
| Default preference profile | Root configuration fallback; distinct from remembered selection |

Stable account IDs must not replace the existing profile-name component used in
vault account binding, credential lookup, leases or paths. Imported accounts keep
those storage identities intact. Renaming an account never moves its stores.
The registry contains public account metadata, not conversation bodies or secrets;
document metadata exposure and use restrictive permissions. Adding encryption of
all application metadata is outside this scope.

Terminology must distinguish **account** from **preference profile**. Existing
`-P/--profile` currently selects an account. Preserve that compatibility during
transition, label it clearly, and do not silently reinterpret it as a preference
profile flag. No new startup account/room setting is introduced in Lua.

## Lua authoring model

The root declares process policy, startup fallback and explicit stable profile
IDs. Files organize code; renaming a file does not inherently rename a profile.
These examples show the implemented shape. See the
[Lua guide](../guides/lua-configuration.md) for the complete public API.

```text
config.lua
keymaps/shared.lua
keymaps/a.lua
keymaps/b.lua
profiles/c.lua
profiles/d.lua
```

```lua
-- config.lua
return {
  default_profile = "c",
  storage = {
    data_directory = "~/.local/share/ode",
    cache_directory = "~/.cache/ode",
    new_vault_provider = "keyring",
  },
  network = { request_timeout = 120, verify_tls = true },
  logging = { level = "off", max_files = 7 },
  profiles = {
    c = require("profiles.c"),
    d = require("profiles.d"),
  },
}
```

```lua
-- profiles/c.lua
local keys = require("ode.keys")
return {
  label = "C",
  notifications = { enabled = false },
  keys = keys.compose(require("keymaps.shared"), require("keymaps.a")),
}
```

```lua
-- profiles/d.lua
local keys = require("ode.keys")
return {
  label = "D",
  keys = keys.compose(require("keymaps.shared"), require("keymaps.b")),
}
```

```lua
-- keymaps/shared.lua
local keys = require("ode.keys")
return keys.map {
  message = {
    ["alt+y"] = keys.action("message.copy"),
    j = keys.action("selection.next"),
  },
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

B can independently choose Enter to send and Ctrl+Enter to insert a newline.
`compose` supplies explicit ordered overlays. Unbind/block, aliases, arguments,
capability selectors and conditional alternatives remain expressible through
typed helper values/records. No generic binding `mode` is introduced.

The API must include a record/list form for several conditional assignments to
the same key and for reliable duplicate diagnostics. Lua silently overwrites
duplicate literal table keys before Rust sees them: do not claim to detect that
case after evaluation. Freeze whether the concise map is retained as shorthand;
duplicate normalized rules surviving evaluation must fail within one source.

For common preferences, use an explicitly named `profile_defaults` scope if
inheritance is needed, including to preserve legacy global preferences. Do not
make one root `settings` table mean both invariant process policy and overridable
profile defaults. For UI-editable preferences, precedence is explicit selected
profile value, explicit profile default, remembered UI value, built-in default.
Configured values are identified as such in the UI. New settings screens are not
required merely to expose every possible Lua field.

## Evaluation and loading contract

1. Select one root Lua entry point using documented platform discovery and
   existing exact-directory/exact-file options. Do not execute all discovered
   files as implicit layers. Modules are explicitly required by that entry.
2. Evaluate once per startup into a format-independent candidate. Modules can
   export values or parameterized functions; composition never mutates its inputs
   or a live application. All profile definitions are evaluated and validated,
   including inactive profiles. Unknown fields/references/types are errors.
3. Permit bounded ordinary Lua computation and documented environment helpers
   for OS, environment variables and host information. Profile selection does
   not rerun Lua, so conditions represent the startup environment.
4. Keep evaluation independent of account unlock, SDK stores, native widgets and
   network sessions. `config check` must not create a registry or open credentials.
   No Lua access to raw keys, tokens, secret fields or live App handles.
5. Freeze runtime/version/dependency, module search paths, available standard
   libraries, environment helper names and execution/memory limits in L0/L2.
   Local config modules and approved built-ins suffice initially; do not enable
   native-module loading, shell execution or network access accidentally.
6. Preserve file/module/profile/context provenance through normalization and
   composition. Record line locations where the chosen Lua representation can
   honestly supply them; improve errors without printing arbitrary values,
   proxy authorization or secret environment contents.

The loader must describe coexistence with legacy files explicitly. Prefer one
selected Lua root; do not silently merge Lua with TOML/JSON or execute an
unexpected sibling script during import. Missing config retains usable built-in
defaults, sign-in and Help. An invalid selected Lua document is a startup error,
not permission to silently start with a different keyboard configuration.

## Profile composition and switching contracts

- Stable profile IDs are explicit root keys; labels are presentation. A built-in
  Default profile supplies normal defaults when no custom profile is defined.
- Startup restores a still-defined remembered ID; otherwise it uses
  `default_profile`, then the built-in Default when no fallback is configured.
  An unknown configured default is an error. A missing remembered ID produces a
  clear recovery notice. Account switches do not change the preference profile.
- Palette action **Switch preference profile…** opens a picker, including Default.
  It works before sign-in and in authenticated UI. Display the active profile.
- Each target is rebuilt from built-in defaults plus that profile's declared
  preference/keymap layers. C is defaults + Shared + A; D is defaults + Shared + B.
  Never modify the previous profile incrementally or leave its overrides behind.
- Later keymap layers win only at equal context/state specificity. Local versus
  capability role, ordinary guards and conditional completion ownership remain
  foundation rules. Layer order cannot force an unavailable action to execute.
- Unbinds affect lower layers; independently declared child-context bindings and
  same-document declarations retain the existing contracts. If `compose` exposes
  ordered transformations as separate layers, document their boundaries precisely.
  An unbind followed by a map is not a sequential stream of live keymap edits.
- Validate complete candidates across public metadata, inactive surfaces, native
  maps, OpenTUI and discovery before selection becomes active. Preparation failure
  retains the old profile, settings, binding generation and valid pending state.
- Implement one effective-profile coordinator, including non-keyboard live
  settings. Define the activation/persistence failure boundary explicitly: do not
  advertise a new profile while only some settings/maps are active, and do not
  report a failed persistence operation as successfully remembered. Use prepared
  reversible updates and an appropriate state transaction; fault-injection tests
  must verify the actual ordering, rollback and restart behavior.
- Trace every live-switchable field through its consumer, including backend
  workers and notifications, not just the frontend settings object. Receipt and
  typing privacy changes must take effect under the documented in-flight policy;
  switching cannot lose drafts, queued sends, account leases or durable session
  work. A field requiring restart belongs to process policy until its live
  transition is explicitly implemented and tested.
- A successful switch cancels pending chords/counts and invalidates or refreshes
  open discovery results. Help/palette retain originating interaction identity,
  while their own query input uses live focus. Removed bindings cannot execute
  from a stale discovery entry. Profile selection never grants action capability.

## Count prefixes

Counts are typed command metadata, not regex matching or Lua key callbacks.
An opted-in navigation binding receives one validated integer argument: `j`
means one, `3j` means three, `12j` means twelve. This invokes an action once with
the argument, rather than replaying it twelve times. Fixed arguments still work.

- Parse a leading nonzero digit followed by optional decimal digits; a command
  terminates the count. Preserve a leading standalone `0` binding and permit zero
  within an already started count. No timeout or Enter commits the number itself.
- Opt in only on declared navigation surfaces/actions. Composers, search, login
  and secret inputs retain literal digits. Reject ambiguous count/digit bindings
  within enabled contexts instead of guessing from registration order.
- Bound accumulation and reject overflow/out-of-range values before invocation.
  Counts cannot bypass the existing action signature or availability check.
- Escape, paste, instance/session/focus-boundary changes and successful profile
  switches cancel pending counts. Existing press/repeat/release and chord rules
  apply. Freeze mismatch and count-plus-chord behavior with explicit test vectors.
- Continue to use vendored `opentui::keymap` for key mappings/sequences. Add count
  support at a deliberate integration boundary, with any required vendor patch
  documented and reproducible; do not add a competing shortcut dispatcher.

## Migration and data durability

Provide an explicit migration path with a preview/report. Do not repurpose
`config check` to perform writes. Preserve original files; never delete profiles,
reset encrypted stores, rotate keys or migrate personal fixtures to test the plan.

1. Read the existing ordered TOML/JSON sources/includes and `account-state.json`.
   Honor logical removals before importing accounts; an inherited removed account
   must not reappear. Reject conflicting identities rather than merge by nickname.
2. Allocate stable registry IDs and record existing account names as aliases and
   storage identities. Preserve homeservers, last-used selection, store roots,
   vault binding, credential identifiers, sessions, device metadata and queued work.
3. Import naming overrides and remembered state into the appropriate data owner.
   Existing server-owned favorites/pins/read positions stay with their existing
   authority; do not invent a second source of truth in the registry.
4. Translate global preferences and keyboard layers without discarding source
   order, removals, guards or provenance. Split startup policy from profile-capable
   preferences. Preserve imported key behavior; count support is opt-in and does
   not silently reinterpret existing literal digit/chord bindings.
5. Legacy account-specific preferences cannot remain automatically account-bound
   under the new model. Generate named imported preference profiles for distinct
   legacy overrides, explain the difference in the report, and allow selection
   in the switcher. Do not claim automatic account-dependent parity or silently
   flatten incompatible overrides. Resolve unsupported per-account network/root
   policy explicitly in the migration report before cutover.
6. Legacy `default_profile` names an account. Import it as an initial account
   selection fallback when no remembered account exists, not as the new Lua
   preference-profile default. Likewise import a legacy `default_room` only as an
   initial navigation fallback; existing remembered navigation takes precedence.
7. Make registry/import migrations transactional, versioned, idempotent and
   restartable. Cross-file Lua output and DB updates need staged publication and
   recovery markers; a SQLite transaction alone cannot make both atomic. Failed
   or interrupted imports preserve a usable original and cannot duplicate accounts.
8. Evaluate and validate generated Lua, then activate the new loader/registry.
   Define coexistence/version markers, retry and recovery behavior before retiring
   legacy startup loading. Retain original files and a clear migration report.

The registry must serialize account lifecycle changes across processes and respect
existing account leases. An unreadable or newer-schema registry is an explicit
error, not an empty account list or a reason to create replacement stores. No
configuration change may trigger silent physical data relocation.

## Implementation phases and acceptance gates

| Phase | Work | Required evidence | Status |
| --- | --- | --- | --- |
| L0: inventory and contracts | Complete field/discovery/write-owner inventory; freeze schemas, live-switch field list, Lua environment/API, startup/default rules, migration compatibility and failure ordering | Every existing field has a destination; literal maps/conditional records and count ambiguity have test vectors; scope and privacy contracts reviewed | Accepted: inventory/contracts and review |
| L1: application registry | Stable account IDs, storage references, versioned SQLite migrations, account lifecycle and remembered selections; decouple runtime account settings from `OdeConfig.profiles` | Transaction, concurrency, removal masking, rename/path stability, locked-store and restart tests; UI never rewrites Lua | Accepted: focused/workspace/native verification |
| L2: Lua evaluation and inspection | Root discovery, explicit modules, bounded computation, typed values/key helpers, normalization, source-aware/redacted `check`/`show` | No-config and inactive-profile validation; module/type/errors/cycles/limits; environment conditions; inspection leaves fixtures unchanged | Accepted: focused/workspace/native verification |
| L3: explicit migration | Preview, registry/state import, generated Lua and reusable preference/keymap fragments, staged cutover and restart recovery | TOML/JSON/include precedence, custom roots, removed accounts, distinct preferences, interruption/idempotency and unchanged secure-store identity | Accepted: focused/workspace/native verification |
| L4: composable profiles | Ordered maps, profile compilation, live preference coordinator, palette picker, pre-login support, remembered/default selection, effective Help | C=Shared+A and D=Shared+B with no stale overrides; rollback/persistence faults; completion, inactive surfaces and stale discovery | Accepted: focused/workspace/native verification |
| L5: count prefixes | Typed count descriptors, scoped parsing and action argument substitution through the shared key engine | `j/3j/12j`, zero/overflow/cancellation, count+chord, raw key lifecycle, editor/search/secret digit isolation and profile boundaries | Accepted: focused/workspace/native verification |
| L6: cutover and acceptance | Retire legacy runtime config/account writes; update docs/examples/manual/CLI/coverage; independent source review | Focused/full suites, actual widgets, registered native PTY and integration checks on rebuilt source; source/binary manifest and platform limits | Accepted: 1,181 workspace tests, 59 native cases, Tuwunel and review |

L0 should resolve routine technical details from the contracts and current source.
Ask only if an uncovered migration case requires a material product choice; record
the exact case rather than silently discarding preferences or widening scope.
Phases may use isolated agent work and independent review, but all Cargo/native
builds must remain serialized. Update this plan and the coverage inventory as each
slice completes; passing compilation is not behavior acceptance.

## Validation and documentation

Maintain a scenario ledger covering all existing config fields and keyboard
surfaces. Test both selected and inactive profiles at Login, account/unlock/secret
fields, composer/completion, timeline, pickers, dialogs, Help/palette and media.
Use real widgets for focus/maps/availability, and PTY bytes for counts, chords and
terminal aliases. Add routine native cases to `tests/terminal-harness/cases.json`
and update account/config/widget coverage maps as behavior changes.

Follow repository isolation: fresh HOME/XDG/data/cache roots, synthetic credentials,
passphrase fixtures, no personal stores or desktop keychain, observable transition
waits, bounded owned-process cleanup and sanitized artifacts. Serialize native
compilation. Do not interpret ignored/zero-test success as executed acceptance.

Final commands include focused Rust contracts, the workspace suite, actual frontend
tests, pinned formatting and strict Clippy; build ode once, then run the bounded
terminal inventory and disposable Tuwunel integration through `ode-test-driver`.
If count support changes vendored OpenTUI, run focused upstream integration tests
and the repository patch reproduction check. Record source/checkpoint distinctions
and macOS/Linux/Windows execution limits rather than borrowing earlier evidence.

Update user guides, `ode.1`/`ode.5`, packaged example configs, config inspection
help, account terminology and current queues during cutover. Keep historical
TOML/JSON results intact and clearly label obsolete illustrative Lua APIs. The
final record must include intentional behavior changes, migration/recovery steps,
review closure, remaining platform limits and exact source/binary identities.

## Completion boundary

Complete means a user can migrate an existing installation without losing account
access or stores, maintain modular Lua policy and keymaps, select C/D safely before
or after sign-in, restart into the remembered/fallback profile, inspect effective
configuration/Help, and use opted-in numeric navigation without affecting typing.
All planned acceptance gates and independent review are closed locally. The
execution record verifies this boundary; Linux/Windows runtime acceptance and
the explicitly deferred scopes remain separate work.


## Follow-up: declaration-style Lua authoring

Requested 2026-11-27, after the accepted cutover. This is an authoring-layer
extension over the same typed settings, profile compilation and coherent keyboard
activation. The L0–L6 acceptance counts above describe their original revision;
they are not acceptance evidence for this follow-up.

- Expose `require("ode")` with `set`, `keymap` and `profile` declarations.
  Dotted setting paths avoid a large nested root table. Shared messaging and
  notification settings supply profile defaults; process policy stays independent.
  Settings take scalar leaves, with a defensive-copy structured leaf for
  `network.proxy.headers` so literal header names and repeated values are retained.
- Collect declarations into one per-evaluation candidate. Repeated setting leaves
  use the last assignment. Duplicate named keymaps/profiles fail rather than
  silently replacing definitions. Validate the complete candidate before use.
- Use scoped builder callbacks for named keymap sets and profiles. Callbacks run
  during startup evaluation, not during keypresses or profile switches. Keymap
  composition is explicit and ordered; forward references resolve after evaluation.
  Definitions alone do not activate a map.
- Keep unbind and block separate: unbind removes inherited matches; block consumes
  a winning event. A named map is one layer, so its unbinds do not remove its own
  declarations, and conflicts inside that set remain validation errors.
- Allow explicitly required declaration-only modules with no returned value and
  evaluate each once. Keep returned-root configuration and `ode.keys` values
  compatible, including migration output. Mixing root declarations and a returned
  configuration table is an error.
- Preserve existing limits, redacted diagnostics, source provenance and failed
  replacement behavior. No account-data migration is required for this API.
- Custom action execution remains the next separate slice; this follow-up does
  not retain Lua callbacks after startup or introduce a general plugin runtime.

Required evidence: focused declaration/compatibility/module/error tests, packaged
example checks, existing profile/keyboard widget checks and relevant isolated
native PTY scenarios, strict lint/formatting and independent review. Record actual
results after execution; earlier cutover evidence remains historical.

Follow-up completed locally on macOS arm64. The `config` filter passed 105 tests,
including 20 Lua declaration/evaluator tests and existing actual-widget keyboard
checks. Both declaration examples pass read-only CLI validation in an empty
HOME/XDG tree. The adapted registered native C/D scenario passed through the
bounded driver, retaining completion, count, literal typing, profile switching
and restart assertions. Strict workspace/all-target Clippy and pinned formatting
passed. Independent review closed inherited-prefix composition, structured proxy
headers and conditional-block parity findings. See the appended
[execution evidence](../history/results/lua-configuration-results.md#declaration-api-follow-up).


### Shared-default keymap declarations

The personal migration exposed a missing declaration counterpart for
`profile_defaults.keys`. Add `ode.use_keymaps(...)`, with the same explicit append
order as `profile:use_keymaps`, to inherit maps in Default and all named profiles.
This preserves an existing Default selection while removing the returned root
style. Resolve forward references and validate shared and per-profile maps before
activation; enforce their combined layer/operation budget. No profile-selection
or account-registry mutation is needed. Existing returned-table output remains
compatible. Validate focused tests, actual widgets, the adapted native profile
scenario, lint and formatting before updating the personal config/binary.

Shared-default declaration work is locally validated: 107 focused tests, the
adapted native C/D scenario, strict Clippy, pinned formatting and independent
review passed. Read-only semantic comparison confirmed that the personal file's
conversion preserves settings/bindings and profile identities. Release publication
and config replacement require the matching binary before using the new helper;
keep backups of both installed binary and original file.


### Lua API ergonomics review follow-up

Implement the independent Neovim/Rex comparison findings without changing the
accepted profile/activation model. Keep short required positional arguments and
one final options table as the canonical advanced binding form. Retain compatible
shorthand and returned-table migration output. No generic getters, resets, hot
reload, anonymous invocation callbacks or plugin runtime are introduced here.

| Slice | Contract | Validation |
| --- | --- | --- |
| LE01 | Read-only host API/builders reject ordinary and raw property writes; known methods provide useful call hints | Lua evaluator probes, seal/alias bypass and legacy compatibility tests |
| LE02 | Explicit count prefixes preserve the binding default's direction and validate the signed argument | Pure registry, actual-widget and native counted backward movement; KF24 |
| LE03 | Each setter and bind/unbind/block retains its declaration callsite through diagnostics and inspection, preserving value redaction | Nested modules, inherited/overridden origins, invalid argument and source-show tests |
| LE04 | One typed settings catalogue drives setter validation and generated schema/editor support; actions reuse the runtime catalogue | Read-only schema/actions/types CLI, metadata coverage and generated artifact checks |
| LE05 | Canonical advanced options and inherited-layer removal semantics are prominent in guides/examples | Documented examples validate; no add/replace modes introduced |
| LE06 | Local modules support scalar exports and directory init files within the selected root, cached once | Scalar/false caching, file precedence, cycles and root-confinement tests |

All builds remain serialized and fixtures isolated. Run focused evaluator,
metadata and keyboard tests, relevant native PTY cases, strict lint, pinned
formatting and an independent review before acceptance. Capture a broader
workspace checkpoint once the integrated candidate is coherent. Preserve the
previous personal config and binary when publishing a release for local use.

LE01–LE06 are locally validated on macOS arm64: 1,214 workspace tests passed across
51 result groups with 83 intentional ignored cases; final focused Lua checks passed
45 tests, including the later argument-conversion diagnostic and generated-library
checks. Native backward counted navigation, read-only CLI discovery against an
invalid entry, bundled examples, actual LuaLS 3.15.0 checks, strict Clippy and pinned
formatting passed. Independent review closed the source findings. The execution
record distinguishes the broad checkpoint from the final error-path refinement
and documents the LuaLS value-type correlation limitation and platform bounds.


### Custom composer action ergonomics trial

A user-authorized follow-up adds one bounded invocation extension over the same
named action registry. This does not implement the separately discussed automatic
navigation-count API or general plugins. Required action ID and callback are
positional; one final options table declares title, composer context and optional
scalar argument type/default/bounds. IDs use `user.` namespacing.

Acceptance scope: define an action in Lua, bind it with an argument override,
invoke its default from the palette, and discover it in Help. Startup registers
callbacks without running them. Only configurations with actions retain the Lua
VM; every invocation gets a fresh, expiring composer context and reset budgets.
Callbacks queue bounded insertions; failures apply no composer edits. Declaration
APIs stay sealed and callbacks cannot load new local files after evaluation.

All profiles and unused sets validate against custom metadata before coherent
activation. Runtime registration uses existing binding selection, consumption,
origin, instance/session and availability contracts. Palette/Help retain their
originating composer while their query uses live focus; stale owners are rejected.
No Matrix/App/store/widget handles, sending, shell/network capability, timers,
events, hot reload or multi-action sequences are exposed. Integer/string scalar
arguments match current binding support; structured action arguments remain a
separate design.

Required evidence: evaluator/runtime bounds and lifetime regressions, actual-widget
key/palette/default-argument/Help/unavailable/stale-origin checks, isolated native
PTY insertion and failure-atomicity scenarios, read-only inspection/redaction,
generated LuaLS checks, strict lint/formatting and independent review. Back up the
personal config/binary before installing the matching release and demo action.

Custom composer trial validation passed locally on macOS arm64: 1,226 workspace
tests (application 1,105), 55 final focused Lua tests, two native scenarios, the
canonical LuaLS example, strict Clippy, formatting and independent review. The
personal preview preserves preferences/storage roots while adding the action and
removing four directory overrides that exactly match native defaults. Final
publication uses a matching release and backups; user-facing controls are Alt+S,
Alt+Shift+S and the composer-origin palette entry. The execution record owns
source snapshots, evidence and the bounded capability/platform limitations.

Personal publication completed with release `3eab286` (58,014,336 bytes). The binary
and config were backed up, atomically replaced and validated. Native default
storage roots/preferences remained equal; the new callback remains opt-in through
its shortcuts/palette. CA01–CA06 are accepted locally; no required trial work
remains. Broader plugin and navigation/count redesigns remain separate scopes.

### Automatic navigation arguments follow-up

Replace count-helper authoring in ordinary navigation with named directional
operations. `selection.next`/`selection.previous` accept optional positive item
counts; `viewport.scroll_up`/`viewport.scroll_down` accept optional positive
rendered-row distances. Their metadata enables numeric prefixes in supported
navigation contexts. Arbitrary integer and custom Lua actions remain opt-in via
legacy descriptors; text-entry contexts never collect prefixes.

Without a supplied prefix, selection moves one item. Scrolling resolves the
binding argument, then the active profile's `navigation.scroll_lines`, then half
the current content viewport (rounded down, at least one row). An explicit `1`
means one row. A prefix replaces the binding amount; it neither multiplies it nor
persists as scroll state. The preference accepts `1..10000` or `"auto"`; explicit
profile `"auto"` resets an inherited fixed distance. `{count=false}` disables
prefix substitution for a binding. Old signed `selection.move`, half-page action
IDs and `keys.count` descriptors remain compatible, with the helper deprecated
in authoring guidance.

| Slice | Contract | Required evidence |
| --- | --- | --- |
| NA01 | Optional argument/countable metadata and safe-context automatic prefixes | Compiler/engine tests, absence versus one, override, disable, legacy direction |
| NA02 | Native Select and custom selection surfaces preserve typed invocation arguments | Real widgets, clamped bulk movement with one callback, query digit isolation |
| NA03 | Live rendered-row scrolling and profile preference inheritance | Widget geometry/resize, explicit one, profile switch and argument precedence |
| NA04 | Consistent guides, editor hints, effective inspection and personal config | Generated-artifact checks, isolated native PTY, independent review, matching release |

Preserve the keyboard foundation's winner/availability, discovery origin,
instance/session cancellation and coherent generation activation contracts.
Root serializes all Cargo and native builds. Native fixtures use isolated roots,
synthetic accounts and passphrase vaults. Record fresh acceptance evidence before
publishing; prior custom-action evidence does not cover this follow-up.

NA01–NA04 are locally validated on macOS arm64. Focused navigation/Lua/keyboard
checks, remaining workspace packages, three relevant native scenarios, LuaLS,
strict Clippy, formatting and independent review passed. The execution record
keeps the earlier broad application checkpoint distinct from final review fixes.
Linux/Windows runtime acceptance remains separate platform work. Personal
publication removes redundant helper-based mappings and retains the existing
preferences/composer action with the matching release.

Published navigation release `63b3ce6` (58,064,080 bytes), with validated,
backed-up personal config and preserved effective preferences. Installed-binary
check passes. NA01–NA04 publication is complete; restart ode to use the new binary.
