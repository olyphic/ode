---
kind: contract
status: accepted
---

# Projection and retention contract

Wave 3 interface decisions, 2026-11-21. The SDK remains the owner of remote
timeline order and durable history, as defined in [the timeline contract](timeline-contract.md).

## Changes and projection ownership

`AsyncProgramStore` wraps `StateStore<ProgramStore>`. The ordinary `.lock().await`
guard invalidates a watch revision when it has been mutably dereferenced, after
releasing its state lock. Read-only access does not invalidate. A revision means
that state may have changed; it is not an event count. Conservative invalidations
are acceptable, while silently missing a visible change is not.

Projection consumers subscribe before their initial read. They observe and mark
the watch revision before reading domain state; marking a revision after reading
could consume an intervening write without projecting it. Coalesced changes read
the latest state. Watch references must not be held across state-lock awaits.

`lock_quiet()` is only for consuming presentation effects such as pending notices
and bells. It must not mutate rendered domain data. This prevents effects drains
from feeding back into another projection. View selection and SDK-owned metadata
changes use an explicit invalidation for actual changed rooms, memberships, or unread values;
unchanged sync responses must not force a full snapshot.

View selection, history-window movement, and configuration changes invalidate
their relevant projections. Typing expiration has an explicit deadline. A full
proxy queue retries publication without rebuilding unchanged state. Closed
channels terminate their consumers. There is no periodic full snapshot fallback.

Reader data is shared once per snapshot. Each message keeps its eligible-reader
range/count and marker data, with detail iteration available on demand. Storage
must grow with visible messages plus readers, rather than their product. Snapshot
and message-list equality compare each shared reader pool once; standalone
message equality and UI updates must still detect changed reader identities,
names, and avatars. Partial UI snapshot merges must retain the matching pool.

## Bounded history and SDK caches

The retention owner coordinates the active room/thread, a bounded visible window,
and stable event-ID anchors. Loading older history at the cap moves the window
with overlap; it does not grow an unlimited newest-tail limit. Historical views
offer both newer-window movement and a return to latest. A pending Older request
does not enlarge the installed live window; only a successful replacement changes
its contents and mode. Room navigation uses an explicit SDK room focus; a raw thread/reaction anchor must not silently
change the requested conversation scope. Raw SDK boundaries keep windows
containing only hidden events navigable. Failed/offline reloads preserve the
current view and expose a usable retry.

Pending sends, referenced reply/thread roots, receipt positions, and known
redaction classifications need explicit retention/reload treatment. Protecting
every historical anchor indefinitely is not an effective bound. Limits and
exceptions must be measurable; missing historical relation evidence must not be
invented. The SDK's disk/media cache policy is separate from these in-memory
limits.

SDK release/compaction APIs use the opt-in `ode-memory-retention` feature and
preserve upstream defaults without it. They remove only in-memory state, retain
durable history and pagination tokens, and refuse while live handles,
subscriptions, or admitted operations could be invalidated. Registry and state
locks follow existing SDK lock ordering. Active latest-cache compaction requires
the designated sole observer, idle pagination, and durable reload support;
pagination's scoped subscription continues to prevent mid-request shrink.

Materializing unchanged durable room data is not a new timeline mutation. Under
the opt-in retention feature, cache reload must not emit a generic update that
causes latest-event listeners to reopen an evicted cache indefinitely. Initial
latest-event registration schedules its own computation; real sync, pagination,
send and relation changes retain their normal notifications.

Focused historical caches are bounded and released after their owners and
operations settle. One desired view is retained; rapid navigation coalesces to
that latest request. At most four transition tasks may be admitted, allowing a
new selection while earlier issued HTTP requests settle. At most one is the
current desired generation. The committed observer can keep updating the
installed view while its replacement loads; an uncommitted obsolete generation
cannot replace that view. Cache disposal must not cancel an issued authenticated
request, split event ownership, or falsely report end of history. Fresh SDK
snapshot/subscription pairs rebuild an evicted projection when reopening it.

Draft relation targets can outlive their loaded window or domain-room payload.
Explicit reply/edit targets and an absent thread root load through the SDK outside
the UI lock. Reload does not bypass original-message/type, requested event-ID,
edit ownership, or selected-thread validation. Empty visited-view drafts are not
retained; actual unsent text and reply/edit/pre-edit work are preserved.

Automatic read handling updates the focused/drawn-room marker in historical mode
but must not advance local/server fully-read receipts using that window's last
event as if it were the live tail. Successful return to latest restores ordinary
read behavior.

## Implementation boundaries

The coordinator owns this contract, the observable-store module and initial
constructor conversions, shared manifests, test inventories, and integration.
The projections agent owns frontend projection/model/reader consumers. The
retention agent owns room/message state and worker/cache/window changes, including
the approved narrow SDK APIs. The performance agent owns opt-in profiling and
measurement fixtures. Shared interface changes go through the coordinator before
consumers diverge.

Defaults follow measured domain/object counts and allocation attribution. RSS is
reported separately from live allocations. Compilation and stress fixtures stop
before collecting comparable timing and idle measurements.

## Count policy and offline scope

`[settings.history]` defaults to `window_events = 2000` and `cached_rooms = 8`.
The room budget includes the active materialized room. SDK chunk rounding can
retain up to 127 additional raw entries beyond the configured event bound; the
projected window has its own configured cap. Pending sends may retain
explicit local-only remnants beyond it; one referenced thread root can accompany
a window without counting as another history event. Membership and reader lists
remain complete for materialized rooms, so their storage depends on participant
count as well as the configured history limits. No silent participant truncation
is part of this policy.

Offline focused navigation reuses history already present in durable SDK room
chunks. Focused `/context` responses are not automatically inserted into that
ordered durable history. An anchor outside the locally contiguous segment may
require the server; failure retains the displayed window. Network pagination uses
real stored endpoint cursors and never synthesizes a token or end-of-history.

Known redacted relation identity is stored alongside canonical-redacted SDK
cache events, inside the existing encrypted cache. The local hint contains only
relation kind and target event ID. All network ingress strips this reserved field;
only a locally known original can generate it during redaction. Erased content
and reaction emoji are not retained. A cold canonical-redacted event with no
previously known identity remains unknown.

Historical projection keeps its bounded raw corridor separate from live
relations that affect its selected events. The opt-in SDK atomic projection
snapshot exposes that boundary explicitly; a short corridor must not acquire
navigation positions merely because relations fit below the configured cap.
The relation overlay keeps at most
`2 * max(window_events, 256)` newest eligible events in SDK order, including
targeted relation/redaction chains. It does not add navigation positions or
bring unrelated originals into the displayed window. Canonical-redacted edits
and reactions retain their hidden classification when an overlay is rebuilt.

## Continuous scrolling presentation

Deliberate scrolling near a history edge admits one automatic transition at a
time, correlated by UI request token, exact conversation, generation and raw SDK
boundary. Layout/reflow/focus restoration alone does not paginate. Failed or
unchanged boundaries do not trigger stationary retry loops; explicit retry remains
available. Terminal no-op transitions settle without claiming a new observer.

The UI anchors replacements to visible event identities and terminal-row offsets.
Sparse hidden-event corridors can move the raw window past every visible anchor.
For this case only, the UI may retain at most 128 nearby presentation messages as
a bridge while the bounded SDK window advances. Incoming authoritative copies win
by event identity; these pins do not create raw pagination positions or authorize
historical read receipts. Pins leave when they are more than one viewport outside
the visible region, and are cleared on conversation change or explicit Latest.
The backend retains at most 128 corresponding normalized semantic targets outside
the raw timeline index, so visible cards keep their ordinary actions. A cache-only
reconciler follows generic SDK room updates (without an additional room observer),
revalidates edits/redactions and drops missing or wrong-scope targets. Its weak
store ownership and joined shutdown cannot retain an account lease while idle.
These are an explicit small visible-history exception to `window_events`, alongside
the existing pending-send/root/SDK-chunk exceptions; no chain of old snapshots or
unbounded scrollback cache is retained.

An automatic live handoff must verify overlap with the current historical tail.
A burst larger than the newest retained window requires further bounded forward
movement rather than skipping unseen messages. Explicit Jump to latest remains a
separate user choice. Only installing the live observer restores live read/follow
behavior; a historical cache merely reporting end-of-history does not do so.

Pin refresh processes one local SDK relation closure at a time. Accepted sources
are limited to 4,096 related events and 2 MiB per target, 8 MiB per refresh batch,
with the existing shared rich-formatting budget. The SDK lookup API itself returns
an owned full relation closure before these checks; transient lookup allocation
therefore depends on that target's stored relation history. This is not a hard
process-memory bound or an additional permanently retained history cache.
