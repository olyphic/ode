---
kind: execution-record
status: accepted
---

# Continuous bounded timeline scrolling

Two independent plans reviewed UI interaction and backend retention before
implementation. The [plan](../../planning/infinite-scroll.md) owns IS01–IS05;
the timeline and projection-retention contracts remain authoritative.

## Behavior and ownership

Deliberate wheel, scrollbar, message-navigation, configured native timeline,
composer PageUp/PageDown and row/page actions prefetch within one actual viewport
of an available edge. A clamped gesture can request more without moving existing
content. Layout, resize, focus restoration and media reflow alone do not load.
One automatic request is outstanding, with exact view, raw boundary, generation
and unique request token. Snapshot correlation works even before the typed
admission acknowledgment arrives. Failures/no-progress do not self-retry; edge
controls and explicit commands remain usable.

Forward scrolling can reach a historical cache's known end without yet owning a
live observer. Automatic Follow verifies that the bounded live candidate overlaps
the old tail; otherwise it moves a bounded forward context instead of skipping
an unseen burst. Explicit Jump to latest retains its separate jump behavior.
Read admission rejects transitional old-bottom geometry. An already visibly drawn
incoming read boundary can resume ordinary live follow; an unseen boundary waits
for a fresh gesture at the painted actual bottom.

Measured stable event/row anchors survive consecutive snapshots before native
layout. Render epochs reject detached callbacks, and pending corrections rebase
with user input, including native fractional half/fifth-row rounding. Loading
metadata updates controls without rebuilding message cards. Sparse raw windows
can keep up to 128 nearby visible presentation cards plus corresponding SDK-derived
semantic targets outside raw timeline positions; they expire beyond one viewport
margin or on view/Latest/dormancy/teardown. A cache-only generic-update reconciler
preserves edits, redactions, thread scope, rich formatting/spoilers and ordinary
actions. Main corridor data wins over pins. No second disk cache, unbounded append
list or per-message TTL was introduced.

Retained state is count/byte-budgeted. The existing SDK relation lookup returns
one owned full transitive closure before service checks; its transient allocation
depends on that target's persisted relation history. Sequential refresh avoids
retaining multiple closures, coalesces update bursts, and enforces accepted-source
budgets documented in the retention contract. This is not a hard process-RSS bound.

## Review corrections and early checkpoints

Independent review and native execution closed:

- Snapshot-before-ack correlation, stale other-view state mutation, and cross-view
  reference reset.
- Focus/resize reveal undoing viewport preservation.
- Native composer paging and configured/clamped timeline moves missing user-intent
  arming.
- Sparse-window pins missing authoritative edits/redactions and semantic actions.
- Canonical-redacted thread relation hints lost during context projection.
- Failed safe-follow retry affordances and failed-focus pin restoration.
- Old geometry admitting new-tail read receipts, and unnecessary read blocking
  when the incoming boundary was already drawn.
- Fast consecutive content replacements losing unmeasured anchors, queued
  correction rebasing, and native half-row rounding liveness.

Early checkpoints passed 41 focused history checks and the 600-event SDK burst
regression with a 256-event cap. The new native fixture was reduced from 600 to 500
historical events to respect the fixture's 512-event archive-input limit. A test
bookkeeping error initially recorded only the final forward viewport; the corrected
case records every viewport and asserts all 500 old and all 360 burst markers.
The final-live wait uses the visible live-bottom affordance rather than a fixed
100ms assumption.

`target/infinite-scroll-native-traversal/` passed the exact registered
`infinite_history_scroll_preserves_anchor_draft_and_live_handoff` scenario. It
includes held-request painted-row preservation and future live follow without a
Latest command. Existing limited-gap/reconnect and held-request/room-switch
scenarios passed at the earlier native checkpoint. Fresh final suite/source and
release evidence follows on acceptance.

All builds are serialized. Native/SDK fixtures use synthetic accounts, isolated
HOME/XDG trees and passphrase stores; they do not use personal accounts or desktop
keychains. Runtime evidence is local macOS arm64; other platforms need execution
on those platforms.

The queued-correction regression initially used `App::capture` on `TestApp`, which
is a separate native harness and has no App headless session. It now uses a small
local `cfg(test)` scheduling hook after a real native resize queues correction;
release code has no hook or altered transition policy. The exact regression
passes full-page, odd half-page and fifth-page motions. The final native traversal
passed after adding persistent unpainted anchors; early missing-marker failures
were recorded and fixed rather than relaxed.

The broad run also exposed an older keyboard-focus regression that matched the
Newer control using coordinates captured before Tab focus added a message-action
strip. The control now lives at the lower edge, so the assertion follows the
actual persistent native widget identity rather than a moving row. It still
verifies keyboard focus/Enter, explicit newer command, palette Latest and draft
preservation. Final exact and broad results are recorded below.

## Final acceptance and publication

Accepted locally on macOS arm64 from runtime source **`a9b35c5`**.

| Check | Fresh result |
| --- | --- |
| Full workspace | **1,269 passed**, zero failures, 51 result groups; 86 intentional ignored cases. Application **1,148 passed**, 6 ignored. `target/infinite-scroll-workspace-final.log` |
| Focused history | **46 passed**, zero failures, one opt-in baseline ignored; includes late empty-set idle cleanup and safe palette retry. `target/infinite-scroll-history-accepted.log` |
| Release native PTY | All six exact registered history/reconnect/context cases passed against `target/release/ode`. `target/infinite-scroll-native-release/` |
| Matrix integration | Disposable Tuwunel real-account sync/messages/media/Spaces/encrypted-store-restart passed; container removal verified. `target/infinite-scroll-tuwunel/` |
| Strict checks | Workspace/all-target Clippy with `-D warnings`, pinned rustfmt and diff checks passed. `target/infinite-scroll-clippy-final.log` |
| Independent review | Concrete findings listed above corrected, with focused/widget/SDK/native regressions. No remaining concrete source issue. |

The release built in **4m 07s** and is **58,262,624 bytes** (55.6 MiB), SHA-256
`b20d1fda049609995d159bc04abd7487dd83764b81124e94bd4851d8df59ff8b`.
Installed version is `ode 0.14.0-alpha.1 (a9b35c5)`. The old binary and exact personal
config were backed up under
`~/.local/state/ode-agent-backups/infinite-scroll-20261128T030632Z/` before atomic
binary replacement. Installed CLI validation passed; personal config bytes and
all effective non-keyboard preferences remained unchanged. The current modular
and custom-action examples validate under isolated HOME/XDG without creating files.
Running user sessions were not restarted.

IS01–IS05 have no remaining required local feature work. Linux/Windows execution,
hard transient SDK relation-query memory bounds and the existing context-only
offline limitations remain explicitly scoped above. The exact source/artifact
manifest is [recorded here](../baselines/2026-11-28-infinite-scroll.json).
