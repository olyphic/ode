---
kind: execution-record
status: in-progress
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
