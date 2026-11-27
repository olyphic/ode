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
