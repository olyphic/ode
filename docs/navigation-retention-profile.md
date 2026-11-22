# Repeated navigation retention profile

Initial measurement: 2026-11-21, ode release revision `70bc99f`, Apple M4 Pro,
14 logical CPUs, 24 GiB, ARM64 macOS 27.0. The source fixture is
`live_process_repeated_navigation_retention_profile` in
[`live_baseline.rs`](../tests/terminal-harness/tests/live_baseline.rs).
[Numeric observations](baselines/2026-11-21-navigation-retention-before.json)
retain the measured counters and sanitized native summaries.

## Workload and measurement boundaries

Two fresh, isolated account processes each receive ten custom rooms with 200
initial events and ten members per room. One variant replaces the image slot
with text; the other has ten distinct 320 by 240 PNGs. Each process warms twelve
unchanged sync replies, then records a twelve-second initial idle window. It
visits all ten rooms six times and records a four-second idle window after each
cycle. Both variants actually serve 800 historical events across the rooms.
Server data is fixed; neither variant sends a message.

The Rust driver bounds the scenario and owns cleanup. Each macOS diagnostic runs
only against the owned synthetic application PID, for at most twenty seconds
and two MiB of output. Only allowlisted VM region labels and numeric table
columns survive; addresses, paths, object contents, and arbitrary diagnostics are
discarded. Tool execution occurs outside the measured CPU windows. Linux uses
numeric `/proc/<pid>/smaps_rollup` fields instead of claiming malloc attribution.

The `heap` tool completed but did not emit the numeric total recognized by this
parser, so its numeric results are marked unavailable. `vmmap -summary` supplied
the malloc-zone totals. The installed `vmmap(1)` manual defines **Allocated** as
bytes currently allocated from malloc, and fragmentation as
`100 - (100 * Allocated / (Dirty + Swapped))`. Thus the allocated column is useful
for separating occupied blocks from reserved VM capacity. It does not identify
reachability, Rust ownership, native ownership, or individual object types.
Byte totals inherit the tool's rounded units; allocation counts are integers.

## Initial observations

| Completed ten-room cycles | Text-only RSS | Text-only malloc allocated | Text-only allocations | PNG RSS | PNG malloc allocated | PNG allocations |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 136.39 MiB | 33.8 MiB | 70,099 | 81.84 MiB | 42.1 MiB | 85,853 |
| 1 | 187.58 MiB | 81.4 MiB | 216,144 | 178.94 MiB | 139.8 MiB | 372,298 |
| 3 | 291.09 MiB | 188.0 MiB | 534,683 | 279.25 MiB | 248.0 MiB | 687,645 |
| 6 | 390.33 MiB | 339.4 MiB | 1,005,700 | 413.44 MiB | 401.0 MiB | 1,154,029 |

Allocated blocks and bytes keep growing even with images removed. This is
stronger evidence of unreleased allocations than RSS growth alone. Ten source
RGBA image buffers account for only 2.93 MiB; the encoded image cache is separately
bounded by 24 entries and 32 MiB. Images alone cannot explain the observed slope.
The higher text-only initial RSS is also a reason to compare within-process
growth, rather than subtracting unrelated process RSS floors.

## Concrete ownership findings

Source review identified strong widget reference cycles in the application:

- `render_messages` stores hover/focus callbacks on each card that capture
  `card.clone()`. A card therefore owns a callback that owns the same card.
- Shared action styling captures `text.clone()` in the same text's focus/hover
  callbacks. `bind_action` captures `widget.as_any()` in its own click callback.
- Reaction-chip focus and reader-badge focus/hover callbacks have the same pattern.

In the pinned OpenTUI Rust implementation, an element owns its callbacks and
children. `clear_children` detaches and drops children; it does not clear their
callbacks. The application registry holds weak references. `teardown` clears
callbacks when the application ends, which explains why process exit can clean
up while repeated in-process rebuilding accumulates detached widget subtrees.

These are application ownership cycles, rather than evidence that SDK history
or normalized image bytes own the full increase. Replace self-captures with
`WeakWidget` upgrades and add production UI regressions proving old cards,
actions, reactions, and badges are collectible after replacement. A repeated
profile against the fixed executable is required to quantify the contribution
and confirm a plateau; the initial measurements do not establish the remaining
post-fix memory floor.

## Retention sizing guidance

The increase is roughly 45 to 54 MiB per ten additional room views in the
text-only variant, with about 200 rendered cards per view. That is approximately
23 to 28 KiB per retained card including its Rust/native/action subtree. It is an
aggregate slope from the leaking implementation, not a direct allocation-size
measurement of one reachable card. Roughly 500, 1,000, and 2,000 such cards imply
12, 24, and 49 MiB respectively; additional sender headers, reactions, readers,
and multimedia can raise those values.

A domain window of 2,000 events and eight cached rooms is a reasonable
provisional count policy to validate separately. It must not be justified as a
fix for this widget leak. Domain retention and the rendered viewport should be
separate budgets where feasible. A render window of 500 to 1,000 cards can bound
UI work while a larger domain window supports anchors and pagination, provided
older history remains reachable through a real sliding window rather than a
fixed latest-message tail. Choose final defaults after the post-fix profile and
retention correctness checks.

## Reproduction

Build the application and harness before collection; avoid concurrent compilation
or stress work. Run the bounded driver with an opt-in inventory entry naming
target `live_baseline`, case
`live_process_repeated_navigation_retention_profile`, platform `linux-macos`.
A 600-second driver timeout permits diagnostic tools on slower hosts.

The original startup/reconnect baseline case remains unchanged and should be run
separately for comparison. This profile measures repeated fixed navigation and
does not replace the large synthetic model/projection fixtures or prove behavior
for large production accounts.
