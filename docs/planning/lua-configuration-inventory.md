---
kind: plan
status: current
---

# Lua cutover inventory and contract ledger

Starting source: `2cc01e2`; plan checkpoint `7318f43`. Implementation `f9873af` is accepted locally on macOS arm64.
The [execution record](../history/results/lua-configuration-results.md) and
[manifest](../history/baselines/2026-11-27-lua-configuration.json) preserve exact
source/binary identities and completed runtime evidence. The [parent plan](lua-configuration.md) owns scope.

## Field destinations

| Existing field | Destination |
| --- | --- |
| `profiles.*.user_id/url`, profile name | Registry identity, stable ID, immutable storage alias, independent nickname |
| `default_profile` (legacy account) | Initial remembered account fallback, not the Lua preference default |
| `account-state.json` last_used/removed_profiles | Registry state and logical removal masking during import |
| `settings.default_room` | Initial per-account navigation fallback; remembered room wins |
| `settings.users/rooms` | Registry local naming data, global/account namespace; server state unchanged |
| `dirs.*`, per-account directory overrides | Root Lua storage defaults; imported actual account roots retained in registry |
| `settings.security.provider` | Root new-vault preference; actual existing provider remains vault-owned |
| `settings.proxy/request_timeout/ssl_verify/sync_retry_delay_ms` | Root network policy |
| `logging.*` | Root logging policy |
| `settings.cache_policy/history` | Root retention policy |
| `settings.default_markup`, typing/receipt send/display | Profile messaging preferences |
| `settings.state_event_display` | Startup `events.show_state_events`: ingestion currently drops excluded state summaries; switching it live would imply recovery/retention work |
| `settings.notifications`, username_display | Profile notifications/preferences |
| `keyboard` documents | Immutable composed keymap layers per preference profile |
| Appearance, selection, names/order, drafts/queued work/read state | Existing appropriate data owners; no new Lua account declarations |

## Integration contracts

| ID | Frozen requirement | Acceptance |
| --- | --- | --- |
| LC01 | Registry uses the pinned rusqlite family (0.40.2), separate `application.sqlite3`, versioned transactional schema and restrictive permissions. Read-only discovery does not create a DB. Unknown/newer schema is an error. | Accepted locally; execution record |
| LC02 | Account alias/storage identity and roots survive import, nickname changes, save retries and removal. SDK stores, vault binding, credential IDs and leases remain unchanged. | Accepted locally; execution record |
| LC03 | Lua uses mlua 0.11.6 with vendored Lua 5.4; no native modules, shell/network or live secret/App access. Bounded evaluation; explicit local modules plus approved `ode.*` helpers. | Accepted locally; execution record |
| LC04 | One selected root; all profiles validated at startup without accounts/native widgets. Runtime caches that evaluated candidate instead of rerunning it while switching/login. Legacy parsing is available for read-only inspection and explicit migration, not implicit production startup. | Accepted locally; execution record |
| LC05 | Root IDs `profiles.c/d` are stable; C=Shared+A, D=Shared+B. Composition preserves provider ranks, context/state priority, completion and unbind/block contracts. Duplicate table-key limitations are documented. | Accepted locally; execution record |
| LC06 | Remembered valid preference ID wins over root `default_profile`; missing remembered ID falls back visibly; unknown configured default fails. Default remains usable without config. Account changes do not select a preference profile. | Accepted locally; execution record |
| LC07 | Profile switch prepares complete maps and preferences, handles persistence/activation failure, cancels pending input only on successful replacement, and updates effective Help/palette. No partial profile or stale bindings. | Accepted locally; execution record |
| LC08 | Live messaging/notification policy is read at actual consumers, not only UI. Already issued network work may settle under its original policy; later admissions use the selected policy. Drafts, queues and credentials remain owned/durable. | Accepted locally; execution record |
| LC09 | Migration previews preserve source files and logical removals, retain all account paths, import names/state, report account-dependent preference differences, stage generated Lua and DB publication, and are idempotent/restartable. | Accepted locally; execution record |
| LC10 | Counts are opted-in typed integer arguments, starting 1–9 with following 0–9. No Enter/timeout commits a count; leading 0 remains a command. Digit conflicts, limits, raw repeat/release, chord mismatch and cancellation are tested. | Accepted locally; execution record |
| LC11 | Count parsing never takes digits from composer/query/login/secret input; uses the existing keymap engine for commands and sequences. Static arguments remain supported. | Accepted locally; execution record |
| LC12 | Config check/show is read-only/redacted with honest source/profile provenance. All final tests use isolated roots and synthetic credentials; native builds serialized. | Accepted locally; execution record |

## Build and review ownership

Registry, Lua model and count foundations are independent agent slices. Root owns
loader/migration/runtime/UI integration and serializes all Cargo/native builds.
Independent source and ownership reviews closed their findings. All builds were
serialized; concrete findings and checkpoint distinctions are retained below.

## Implementation progress

- Registry/account code, bounded Lua model, explicit staged migration, composed
  profiles, Login/chat pickers and typed counts are implemented and accepted.
  Documentation and modular examples match the executed binary.
- Executed focused checks: six Lua evaluator tests, seven `numeric_` count tests,
  ten `registry`-filtered tests, fifteen migration tests and fifteen account tests
  passed. These are checkpoint counts, not final workspace/native acceptance.
- The first Login run passed 40/46. Follow-up corrected a real header-width
  regression and migrated remaining synthetic account fixtures; the full
  frontend run passed 578 tests, and the final workspace/native runs verify these changes.
- Independent review identified runtime root rediscovery, trusted legacy HTTP
  save validation, inaccurate Lua inspection origins/legacy path reporting, and
  a missing normal-login fallback notice. Fixes and targeted regressions passed
  and independent re-review closed the findings. A separate activation review moved persistence
  before map commit so rejected writes retain pending counts/chords.
- L0 field disposition: state-event visibility stays process-wide in this cutover.
  This follows the parent plan's restart-required-field rule. Live receipt/typing
  policy is sampled at admission/processing; already admitted/issued old-policy
  work may settle. No queue or session reset is introduced.
- The initial full workspace run exposed a notification callback retaining the
  unlocked-account lease. It now captures only primitive preferences and a weak
  store; the unchanged receipt-refresh regression passes and ownership review is
  closed. A stale CLI-help assertion was updated to the account-alias/Lua wording.
  The full workspace rerun passed: 1,181 tests across 51 groups, zero failures,
  83 intentional ignored cases. Application: 1,060 passed. All 59 exact native
  PTY cases passed, as did disposable Tuwunel integration; container cleanup was
  verified. Linux/Windows runtime acceptance remains separate platform work.


## Ergonomics follow-up coverage

The accepted LC01–LC12 checkpoint remains historical. The current authoring/API
follow-up is tracked in the plan as LE01–LE06: strict host surfaces, signed counts,
per-call provenance, authoritative schema/LuaLS discovery, canonical options and
layer-removal guidance, and safe scalar/directory modules. LE01–LE06 are accepted locally on macOS arm64. Fresh workspace, focused, native,
CLI and LuaLS evidence is in the appended ergonomics section of the execution
record. LuaLS remains a completion/name-hint tool; `config check` validates values.
Custom action runtimes, reset/get APIs and other platforms remain separate scopes.


## Custom composer action trial

CA01 registration/typed metadata; CA02 bounded deferred invocation and expiring
contexts; CA03 queued insertion commit only on success; CA04 shared key/palette/
Help registration with origin/session ownership; CA05 inspection/redaction and
editor hints; CA06 isolated native/personal demo. CA01–CA06 are locally accepted on macOS arm64:
1,226 workspace tests, 55 focused tests, both relevant native scenarios, LuaLS,
strict lint/formatting and independent review passed. Release `3eab286` and the
backed-up personal config were published and validated together. Details and
platform limits are in the custom-action execution record.

## Automatic navigation arguments

NA01–NA04 replace ordinary `keys.count` authoring with countable named navigation
metadata, bulk native selection, rendered-row scrolling, and the profile-scoped
`navigation.scroll_lines` preference (`"auto"` or 1..10000). Prefixes override a
binding amount; omitted prefixes preserve dynamic defaults and explicit one means
one row. Legacy descriptors remain readable. Locally validated on macOS arm64 with focused engine/widget/Lua checks,
registered native scenarios, LuaLS, strict lint and independent review. The
execution record distinguishes broad checkpoint from final focused evidence.
