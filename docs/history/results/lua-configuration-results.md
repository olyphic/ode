---
kind: results
status: historical
---

# Lua configuration cutover execution record

Implementation follows the [Lua configuration and application-data plan](../../planning/lua-configuration.md)
and [contract inventory](../../planning/lua-configuration-inventory.md). The
starting runtime was `2cc01e2`; the plan was committed as `7318f43`.
**L0–L6 is accepted locally on macOS arm64.** All 1,181 workspace tests, 59
registered native PTY cases, strict lint/formatting and disposable-server integration
passed. Independent source and ownership reviews closed all actionable findings.
The [manifest](../baselines/2026-11-27-lua-configuration.json) preserves typed outcomes
and identities; no Linux/Windows runtime acceptance is implied.

## Source and binary identity

| Item | Value |
| --- | --- |
| Implementation checkpoint | `f9873af`, pushed to `origin/main` |
| Application build | Clean `f9873af`; `cargo build --locked --bin ode`; `target/lua-config-build.log` |
| Application SHA-256 | `097640b6260bbcddb7749983e5ca82573a91ad308d85ba6982cce7aa4ccc920a` |
| Host/toolchain | macOS arm64; Rust 1.96.1; rustfmt nightly-2026-11-20 |

## Implementation and behavior changes

- One Lua root explicitly imports local modules and returns configuration values.
  The bounded Lua 5.4 evaluator normalizes immutable keymap values into the shared
  Rust keyboard model. There is no action-script runtime, macro or hot reload.
- All named preference profiles, including inactive ones, validate at startup.
  C may compose Shared+A; D may compose Shared+B. Later layers win at equal
  specificity; completion, ordinary guards and selected-unavailable consumption
  retain the foundation contracts.
- The palette switches preference profiles before and after sign-in. Selection
  is app-wide and remembered independently of accounts. Successful switching
  resets pending input; persistence rejection preserves the old generation and
  pending count. Effective Help and profile indicators follow the active profile.
- Navigation counts such as `12j` substitute one bounded typed integer into one
  action invocation through the existing OpenTUI command engine. Digits in
  composers, queries, login and secret fields remain text. Arbitrary captures,
  operators and repeated-action macros are not introduced.
- Application-owned SQLite now stores public account metadata and remembered
  selections/local state. Stable registry IDs are separate from immutable storage
  aliases, roots, vault bindings and credentials. Account management never edits
  user Lua. Existing secure stores, queues, sessions and process leases retain
  their owners and identities.
- Explicit `config migrate` previews legacy TOML/JSON import; `--apply` stages and
  validates Lua, transactionally imports metadata/state, and publishes without
  overwriting a different Lua file. Original sources remain. Interrupted
  post-registry publication is retryable. Account-dependent preferences become
  selectable imported profiles; conflicting process policy is reported and blocks
  apply instead of silently losing it.
- Production startup uses Lua or built-in defaults. Legacy TOML/JSON remains
  readable for inspection and explicit import, not as a parallel runtime layer.
  The old CLI `--profile/-P` spelling still selects an account alias.
- Network, storage, logging, retention and state-event ingestion policy are
  startup-only. `events.show_state_events` deliberately stays outside profiles:
  existing ingestion drops excluded summaries, so making that field live would
  require a separately implemented recovery/retention transition.
- Config inspection is read-only and redacts proxy authorization/headers. Scalar
  provenance honestly identifies evaluation root/declaration scope without claiming
  exact assignment module/line; typed keymap helpers retain precise source locations.

## Parallel work and review

Registry/migration, Lua evaluator/harness/docs, and counts/Login were parallel agent
slices. Root owned loader, profile coordination, live backend consumers, chat
integration and all serialized builds. A fresh independent source review closed
these findings:

| Finding | Fix and verification |
| --- | --- |
| Runtime rediscovered or reran configuration after root removal/new higher-priority file | Pin evaluated configuration to discovery-location identity; regression deletes the root and adds another candidate without changing effective roots |
| Legacy remote HTTP identity restored but final save rejected it | Exact trusted reserved identity accepted through validate/draft/save; new or changed HTTP identities remain rejected |
| Lua inspection claimed configured values were built-in defaults and showed legacy write paths | Explicit normalized origin metadata, honest scalar granularity and separate Lua versus legacy migration paths |
| Missing remembered-profile fallback notice appeared only in demo | Login status displays the recovery notice without overwriting an existing urgent status; widget regression |
| Failed persistence changed maps/reset pending input before rollback | Complete fallible persistence before same-event-thread map commit; actual-widget SQL rejection retains count and successful switching cancels it |
| Login utility buttons clipped account/removal/vault titles | Move Commands into a separate utility row; retain compact layout and original interactions |
| Owned Lua JSON conversion could not deserialize borrowed proxy authorization strings | Parse optional owned strings; proxy roundtrip and redaction tests preserve actual values without diagnostics leaks |
| Initial workspace run found notification handler retaining a vault lease through a surviving SDK client | Capture primitive `TunableValues`, never `ApplicationSettings`/unlocked account/persistence. The unchanged receipt-refresh regression passes; ownership re-review approved. Final workspace rechecks all retirement and teardown cases. |

## Executed validation checkpoints

All Cargo/native builds are serialized. Fixtures use synthetic accounts,
passphrase providers and disposable HOME/XDG/data/cache roots. No personal store
or desktop credential provider is a fixture.

| Check | Evidence | Outcome |
| --- | --- | --- |
| Lua evaluator | `cargo test --locked --bin ode lua_config -- --test-threads=1`; `target/lua-config-model-final.log` | 6 passed before the subsequent origin-inspection addition; final workspace covers that addition |
| Count contracts | `cargo test --locked --bin ode numeric_ -- --test-threads=1`; `target/lua-config-counts.log` | 7 passed; additional arbitration/widget count contracts are in the frontend suite |
| Registry filter | `cargo test --locked --bin ode registry -- --test-threads=1`; `target/lua-config-registry.log` | 10 passed |
| Migration | `cargo test --locked --bin ode config_migration -- --test-threads=1`; `target/lua-config-migration-final.log` | 15 passed |
| Account lifecycle | `cargo test --locked --bin ode frontend::accounts -- --test-threads=1`; `target/lua-config-accounts.log` | 15 passed, including trusted HTTP restore/save |
| Initial full frontend checkpoint | `cargo test --locked --bin ode frontend:: -- --test-threads=1`; `target/lua-config-frontend.log` | 578 passed, zero failures; subsequent scalar-origin/path metadata, notification ownership correction and lint cleanup are checked by final workspace/native runs |
| Strict lint | `cargo clippy --workspace --all-targets --locked -- -D warnings`; `target/lua-config-clippy.log` | Passed on integrated source after origin metadata and lint cleanup |
| Notification lifetime regression | `cargo test --locked --bin ode receipt_refresh_is_durable -- --test-threads=1`; `target/lua-config-receipt-regression.log` | Passed after removing the lease capture; existing assertion retained |
| Full workspace rerun | `cargo test --workspace --locked -- --test-threads=1`; `target/lua-config-workspace-final.log` | 1,181 passed across 51 groups, zero failures; 83 intentional ignored cases. Application: 1,060 passed, including all previous retirement/teardown failures. Final profile-picker placeholder wording is also checked in the native build. |
| Final strict lint and formatting | `cargo clippy --workspace --all-targets --locked -- -D warnings`; `target/lua-config-clippy-final.log`; pinned rustfmt `--check` | Passed after the notification ownership fix and final UI wording |
| Built-binary read-only CLI | Isolated HOME/XDG; `--config config.example.lua config check` and modular example `config check/show --sources/path` | Both examples valid; C/D/Default, explicit origins and selected Lua path verified; no application files created |
| Focused native profile scenario | Bounded Rust driver with exact registered Lua case; `target/lua-config-terminal-focused` | Passed: Login selection, Shared+A/B, C/D switching, completion, counts, literal typing and remembered restart |
| Full native inventory | `cargo run -p ode-test-driver --locked -- terminal --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/lua-config-terminal"` | All 59 exact registered cases passed; driver exit 0; sanitized captures and typed per-case JSON retained |
| Disposable Matrix integration | `cargo run -p ode-test-driver --locked -- tuwunel --artifacts "$PWD/target/lua-config-tuwunel"` | Real-server scenario passed; driver exit 0; disposable container removal verified |

## Limits and deferred scope

Runtime evidence is macOS arm64. Linux and Windows runtime validation needs those
environments; no earlier platform result substitutes for this cutover. Lua's
instruction/time hook and allocation/source/module limits constrain supported
evaluation; they are not an operating-system sandbox or a hard interruption of
every C-library/filesystem call. Native module, shell and network loading are not
exposed. Lua scalar field assignment provenance is limited as described above.

No vendor patch changed: counts remain an adapter to vendored OpenTUI mappings
and sequences. Script actions, arbitrary numeric captures, operators, multi-action
macros, hot reload and account-to-preference-profile assignment remain deferred.


## Declaration API follow-up

The 2026-11-27 follow-up adds startup-only `ode.set`, `ode.keymap` and
`ode.profile` authoring. Existing returned-table configurations and migration
output remain supported; mixing root styles fails validation. Declaration-only
modules run once, forward references resolve after evaluation, and builder handles
seal at evaluation end. Settings use scalar dotted paths; proxy headers are a
bounded, copied structured leaf. No account-data migration is needed.

Each map has one provider layer. Its removals affect inherited bindings, preserving
its own bindings regardless of statement order. Named sets validate metadata and
internal conflicts without assuming defaults; composed profiles then validate
against inherited defaults. This permits a Shared unbind to make a later map's
prefix binding valid. Conditional blocks retain the existing `when` semantics.

Validation on macOS arm64, with serialized builds and isolated fixtures:

- `cargo test --locked --bin ode config -- --test-threads=1`: **105 passed**, zero
  failures; includes 20 Lua evaluator/declaration tests and actual-widget keyboard
  replacement, completion and discovery checks.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed.
- `cargo +nightly-2026-11-20 fmt --all -- --check` and `git diff --check`: passed.
- Fresh debug application build; packaged minimal and modular declaration examples
  passed `config check` with isolated HOME/XDG roots; no files created there.
- Exact native case
  `lua_profiles_compose_maps_switch_before_login_and_preserve_completion_counts_and_typing`
  passed through the bounded driver. It now uses declaration-only modules, repeated
  `require` and forward references while preserving profile selection before login,
  Shared+A/B composition, completion ownership, numeric counts, literal typing and
  remembered restart. Artifact: `target/declaration-api-native/`.
- Independent agent review found and closed the inherited-default prefix issue,
  proxy-header representation gap and conditional-block parity gap. Added regression
  tests cover each; review reported no remaining substantive findings.

These are focused follow-up results, not a new full-workspace/full-native or Matrix
server run. Those historical cutover results above remain tied to their earlier
source. Linux/Windows execution remains unverified for this follow-up. Deferred
custom action callbacks are the next slice; Lua still executes only at startup.


### Shared-default maps follow-up

Added `ode.use_keymaps(...)` as the declaration counterpart of
`profile_defaults.keys`, inherited by Default and named profiles before their own
maps. This enables converting a migrated root table without inventing a profile
or changing remembered selection. Complete compositions enforce the combined
1,024-layer limit as well as the existing operation limit.

Validation on macOS arm64: 107 tests passed with the `config` filter, including
shared-map forward references, inheritance/override order, missing references,
mixed-model rejection, post-evaluation sealing and combined-budget regressions.
The registered native C/D profile scenario now inherits Shared from root defaults
and passed through the bounded driver (`target/shared-default-maps-native`).
Strict workspace/all-target Clippy, pinned formatting and independent review
passed. The proposed personal conversion's read-only effective settings and
bindings matched its original exactly after excluding source locations. These
are focused results; full-workspace/full-native and other platforms were not rerun.


## Lua API ergonomics follow-up

Implemented the independent Neovim/Rex API review findings over source base
`1f6eda1`. The source snapshot is in
[`2026-11-27-lua-ergonomics.json`](../baselines/2026-11-27-lua-ergonomics.json);
this follow-up's Git commit carries the implementation and generated library.

Intentional behavior changes:

- Host modules and scoped builders reject property assignments instead of silently
  mutating temporary Lua tables. Protected metatables hide method backing tables;
  candidate validation detects persistent raw shadows. Known method writes point
  to the correct dot/colon call form. Builders retain evaluation-phase sealing.
- A positive count prefix retains the default's direction: default `-5` invokes
  `-5` without a prefix and `-3` with `3k`. Signed results are range-checked before
  invocation, including negative-only action ranges. No key replay or Lua
  invocation callback is added (KF24).
- Setter, label, unresolved reference and bind/unbind/block origins now identify
  their own declaration callsites. Argument conversion errors go through the same
  source/redaction wrapper. Precise root preference origins inherit into profiles,
  explicit profile origins override them, and structured header origins replace
  coarse descendants. Legacy returned-table provenance stays honest about scope.
- One settings catalogue projects typed configuration and drives validation,
  schema output and editor metadata. `config schema`, `config actions` and
  `config lua-types --module ode|ode.keys|ode.environment` run without loading
  configuration, account data or widgets. Catalogue discovery is not live action
  availability for a focused widget.
- Local helper modules may return scalar values, including cached `false`, and
  resolve `module/init.lua` after `module.lua`. Canonical-root confinement, cycles,
  source/module limits and startup-only evaluation remain enforced.
- Advanced binding examples use one final options table. Scalar/typed shorthand
  and migration-generated returned tables remain compatible. Guides demonstrate
  that unbind removes inherited mappings rather than undoing the same map's bind.

Validation (serialized builds, isolated fixtures, macOS arm64):

| Check | Result and evidence |
| --- | --- |
| Full integrated workspace | `cargo test --workspace --locked -- --test-threads=1`: **1,214 passed**, 51 result groups, zero failures, 83 intentional ignored; application **1,093 passed**, 6 ignored. `target/lua-ergonomics-workspace.log`. This broad checkpoint preceded the final argument-conversion error-wrapper refinement and generated-library consistency test; valid invocation behavior was unchanged. |
| Final focused evaluator/discovery | `cargo test --locked --bin ode lua_ -- --test-threads=1`: **45 passed**, zero failures, including final conversion callsites/redaction and shipped annotation consistency. `target/lua-ergonomics-focused-final.log`. |
| Metadata projection | All 31 setting paths validated and changed their intended typed effective targets; no accepted-but-ignored setting mappings. Included in the broad checkpoint and final focused checks. |
| Actual widgets / counts | Pure signed-range, source-origin and real-message-widget regressions passed in the workspace checkpoint; backwards counts retain direction, errors consume atomically, and ordinary typing/profile/chord contracts remain covered. |
| Native terminal | Exact registered C/D scenario passed with updated `k`/`3k` clipboard-body assertions, positive counts, completion precedence, login/profile switches and remembered restart. `target/lua-ergonomics-native/`. |
| Read-only CLI | Schema/actions/all three LuaLS outputs succeed despite an invalid entry; 31 settings, 189 actions, 71 contexts. No fixture application files created. Invalid setter, builder and binding probes retain their own line and redact payloads. Bundled minimal/modular configs pass. |
| Real LuaLS | Installed **3.15.0**: valid declaration fixture **0 problems**, invalid fixture **3 expected diagnostics** (profile process path, unknown method, unknown context). `target/lua-ergonomics-luals/` retains reports; original isolated fixture `ode-luals-review-91xxovve`. |
| Strict checks | Workspace/all-target Clippy with `-D warnings`, pinned nightly formatting, diff checks and manual-page lint passed after style cleanup. Manual lint only notes local cross-reference pages are not installed. |
| Independent review | No remaining substantive findings in readonly surfaces, origins, counts, projection, defaults or module confinement. The final argument-conversion wrapper received a follow-up review. |

LuaLS supplies completion, known names and type hints, but does not reliably
correlate each dotted setting path with its supplied value type across overloads.
Wrong value types can escape editor diagnostics; `ode config check` is authoritative.
Generated standard-build libraries ship in `docs/lua/`; custom feature builds can
regenerate them. Stronger dependent editor validation is not claimed.

No full native-inventory or Matrix-server rerun is claimed for this follow-up;
protocol/store ownership was unchanged. Linux/Windows runtime evidence requires
those platforms. Lua action callbacks, generic plugin execution, hot reload and
get/reset semantics remain deliberately deferred.


## Custom composer action ergonomics trial

Implemented over source base `7b91040`. The source snapshot is in
[`2026-11-27-lua-custom-actions.json`](../baselines/2026-11-27-lua-custom-actions.json).
The implementation commit carries the runtime, UI, native case and generated
editor metadata. The separately discussed navigation/count API redesign is not
part of this trial.

`ode.action(id, callback, options)` registers a `user.` named action during
startup. One final options table supplies title, composer context and optional
string/integer argument type/default/bounds. No callback executes during checking
or registration. Actions participate in unused-map and complete-profile
compilation using the same catalogue, typed arguments and coherent activation as
built-ins. Omitted binding arguments resolve to the action default; explicit
arguments override it. Palette invocations use the default.

The UI pins the startup runtime and checks composer instance, attached scene,
conversation/session and runtime identity before and after invoking Lua. Palette
execution preserves its captured composer origin while query input uses live
focus. Help/palette use configured titles, including unbound actions. Unavailable
winning bindings consume the event. Lua receives no widget, App, account/store or
SDK lease handles; its fresh context exposes only `composer:insert(text)`.

Only configurations with actions retain their startup VM. Invocation gets fresh
cooperative limits (100,000 instructions, 100 ms; 32 MiB Lua heap) and an expiring
context. Up to 128 insertions totaling 32 KiB are queued, committed as one undoable
editor insertion only on successful completion. Errors clear effects, redact Lua
payloads and preserve the unsent draft; private Lua variables are not rolled back.
Persistent raw host-proxy shadows are audited and restored even after errors.
New module source cannot load after startup, although cached helpers remain
usable. No send, shell/network, timers/events, general plugins, hot reload or
multi-action invocation API is exposed.

Inspection adds configured `custom_actions`; string/integer defaults and explicit
user-action binding values are redacted. The static `config actions` command still
bypasses configuration and describes built-ins. Generated LuaLS hints include
callback/context methods and user IDs. Callback argument hints intentionally use
`any`, since LuaLS cannot infer the scalar type from the options table; ode checks
the declaration and invocation types authoritatively.

Validation, with serialized builds and isolated synthetic native fixtures:

| Check | Evidence / outcome |
| --- | --- |
| Full workspace | `cargo test --workspace --locked -- --test-threads=1`: **1,226 passed**, 51 result groups, zero failures, 84 intentional ignored. Application **1,105 passed**, 6 ignored. `target/lua-custom-actions-workspace.log`. |
| Final focused Lua | `cargo test --locked --bin ode lua_ -- --test-threads=1`: **55 passed**, zero failures. Includes deferred execution/VM retention, fresh deadlines, callback/limit/stale-context recovery, sealed declaration/raw-shadow recovery, cached-only require, inactive metadata and strict integer bounds, inspection redaction, actual widgets, and generated-library consistency. `target/lua-custom-actions-focused-final.log`. |
| Native terminal | Both exact registered cases passed: existing C/D profile/completion/count/restart case, and `lua_composer_actions_accept_arguments_preserve_context_and_commit_only_successful_effects`. The new case verifies key argument override, palette default, context isolation, completion, failed-callback atomicity/redaction, recovery, literal typing, no sends/config writes. `target/lua-custom-actions-native/`. |
| Actual editor behavior | Widget tests verify key/palette arguments, configured Help titles, undo/redo of successful insertion, no edit after callback failure, unavailable letter consumption and stale palette rejection. Included in workspace/focused evidence. |
| CLI / examples | Minimal, modular and new custom-action examples validate. Generated library matches CLI output. Personal preview's effective preferences/storage roots match the original after removing four duplicate native directory overrides; no app/account data is opened by inspection. |
| LuaLS | Installed 3.15.0 checks the canonical string callback with default/override bindings: zero problems. `target/lua-custom-actions-luals.log`. |
| Strict checks | Workspace/all-target Clippy with `-D warnings`, pinned formatting and diff checks passed. Manual-page lint reports only local uninstalled cross-reference style notes. `target/lua-custom-actions-clippy-final.log`. |
| Independent review | No remaining substantive runtime/lifecycle, target, phase or atomicity findings. Closed numeric-bound coercion and editor callback-type false positives. |

Personal publication uses an atomic, backed-up config/binary replacement after
release validation. It preserves existing preferences and the Alt+Enter newline,
renames the temporary composer map to `editing`, adds Alt+S/default and
Alt+Shift+S/alternate text, and keeps a matching palette entry. Configured account
paths and remembered selection remain application data; no account migration is
performed.

Runtime evidence is macOS arm64. Linux/Windows execution requires those platforms.
The instruction/time hook is cooperative, not an OS sandbox or hard interruption
of arbitrary C-library work. Full native inventory and Matrix-server reruns are
not claimed for this bounded command trial; protocol/store implementation is
unchanged. Structured action arguments and broader plugin capabilities remain
separate design work.


Custom-action release publication completed from **`3eab286`** using
`cargo build --release --locked --bin ode` (3m 58s). Binary size **58,014,336 bytes**;
SHA-256 **`d21a03c86f3d1b62fb87677649d461a7a94828c93ba515530a64ddd8192b8ebf`**.
Installed at the existing user binary location after backing it up. The personal
config was separately backed up and atomically published; installed-binary
`config check` passed. Minimal, modular and custom-action examples passed release
validation with isolated HOME/XDG and no application files created. Effective
personal preferences/storage paths matched before/after. The generated editor
library remains external to the runtime configuration directory. Only acceptance
documentation changed after this runtime-source release checkpoint.

## Automatic navigation arguments (NA01–NA04)

Ordinary navigation no longer needs `keys.count`. Named next/previous operations
accept optional positive item counts; viewport up/down operations accept optional
rendered-row distances. Prefixes attach automatically through canonical action
metadata in safe navigation contexts, never arbitrary integer/custom actions or
text-entry controls. Missing arguments remain absent until invocation, so explicit
one is distinct from a computed default. Scroll precedence is prefix, binding
amount, live profile `navigation.scroll_lines`, then floor(actual content viewport
height / 2), at least one. Fixed distances and explicit profile `"auto"` compose
through the same validated profile generation. No remembered scroll amount was
introduced. Legacy signed movement/descriptors and half-page IDs remain readable.

Native and custom list routes retain arguments, clamp in bulk and emit one final
change. Review identified two migration gaps and closed them: structural room
headings must not count as selectable items, and login account/method/palette
adapters must not silently drop supplied fixed amounts. Help's query retains its
ordinary focus shortcut; an explicit selection amount consumes with an explanation
because Help has no selectable result list. The new read-only OpenTUI viewport
accessor prevents outer padding/borders or scrollbars from changing row defaults;
the vendor patch inventory includes the accessor. Effective binding inspection
preserves declared `count` and adds resolved `effective_count` metadata.

Fresh local evidence (macOS arm64, serialized Cargo/native builds):

- Broad application checkpoint: **1,115 passed**, six intentional ignored, one
  expected stale generated-annotation failure (`target/navigation-api-app.log`).
  After regeneration, the focused Lua suite passed **57**, including the exact
  packaged-artifact check (`target/navigation-api-lua.log`). The broad checkpoint
  predates the final review-specific login/heading/viewport additions; their
  actual-widget checks are in the final focused suites, not borrowed from that
  earlier run.
- Final navigation filter: **50 passed**, including login fixed amounts, prefix
  defaults/overrides, profile distance inheritance, and literal query typing
  (`target/navigation-api-navigation.log`). Keyboard filter initially passed 140
  with one test setup failure (parent context instead of query context); the
  corrected exact heading regression passed (`target/navigation-api-picker.log`).
  The padded viewport and instance/session bulk-selection regressions passed in
  the keyboard run.
- Remaining workspace packages/doc tests: **121 passed**, 50 result groups
  (`target/navigation-api-workspace-libs.log`). Ignored external/native cases are
  intentional and are not counted as executed.
- Native PTY: existing C/D composition/completion/count/restart and custom-action
  scenarios passed (`target/navigation-api-native/`). The new exact registered
  `lua_navigation_scroll_rows_respect_arguments_prefixes_profiles_and_live_viewport`
  passed (`target/navigation-api-rows-native-final/`), measuring painted plaintext
  row shifts for preference seven, explicit one, binding three, prefix two,
  nonremembered prefixes, auto profile and resize. Its first setup assumed which
  end of a newly sent tall message was visible; setup now waits for any marker
  before deliberately positioning the viewport, removing that timing assumption.
  Fixtures use synthetic demo data, isolated HOME/XDG roots and passphrase vaults;
  no personal account, keychain or network server is used.
- Installed LuaLS checks the canonical new bindings/preference example with zero
  problems (`target/navigation-api-luals.log`). Generated libraries, guide,
  modular example and manual now describe automatic arguments, computed units,
  precedence, `count=false` and deprecated helper compatibility.
- Independent source review closed the two adapter gaps and found no remaining
  substantive issue in final argument propagation, geometry, lifecycle,
  inspection, docs or native fixture design.

Matrix protocol/store integration was not rerun: no protocol or store ownership
implementation changed. Linux/Windows runtime acceptance remains platform work.
Release publication and personal-config evidence follow below.

Final keyboard rerun: **141 passed**, zero failures, including corrected heading
setup and padded native viewport (`target/navigation-api-keyboard-final.log`).
Workspace/all-target Clippy with `-D warnings`, pinned rustfmt, whitespace and
vendored patch reverse-application checks passed. Personal config preview validates
with redundant navigation map/helper import removed, preserving the composer
trial and other preferences.

Release publication completed from **`63b3ce6`**, built with
`cargo build --release --locked --bin ode` in **4m 10s**. Size **58,064,080 bytes**
(55.4 MiB); SHA-256
`e7a71084ea2e1a2c3338fe9c0715a459d25aae2edcba9fa58dbea6a88e56a5d1`.
The current modular and custom-action examples plus canonical navigation example
validate with this release under isolated HOME/XDG; inspection creates no files.
The earlier `keyboard-model.lua` is explicitly historical design material, not a
runtime config entry, and is not included among validated current examples.

Installed binary and personal config were backed up together under
`~/.local/state/ode-agent-backups/navigation-20261127T221128Z/`, then replaced
atomically per file. A concurrent-edit hash guard protected the original config.
Release inspection verifies all effective non-keyboard preferences remain equal;
only the redundant helper import/navigation map was removed. The custom composer
action and editing shortcuts are retained, with built-in j/k and numeric prefixes.
Installed version and `config check` passed. Running app/editor sessions were not
restarted or reloaded. The [follow-up manifest](../baselines/2026-11-27-navigation-arguments.json)
records exact source, release and evidence distinctions.
