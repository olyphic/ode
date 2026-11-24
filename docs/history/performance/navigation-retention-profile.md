---
kind: measurement
status: historical
---

# Repeated navigation retention profile

Initial measurement: 2026-11-21, ode release revision `70bc99f`, Apple M4 Pro,
14 logical CPUs, 24 GiB, ARM64 macOS 27.0. The source fixture is
`live_process_repeated_navigation_retention_profile` in
[`live_baseline.rs`](../../../tests/terminal-harness/tests/live_baseline.rs).
[Initial numeric observations](../baselines/2026-11-21-navigation-retention-before.json)
and the [fixed-run observations](../baselines/2026-11-21-navigation-retention-after.json)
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
or normalized image bytes own the full increase. The fixed application replaces
self-captures with typed weak-handle upgrades. Production UI regressions prove
that replaced cards, detached actions, reaction chips, and reader badges become
unavailable through their weak handles after replacement. Those regressions
passed in the integrated 635-test application suite. This is direct
collectability evidence for the specific widget graphs; it does not count all
application or native allocations.

## After ownership and projection fixes

The identical fixture passed against isolated optimized revision `c1c2052`,
which contains the weak callback fixes and shared, change-driven projections.
It predates the new history retention caps, so those caps cannot explain this
result. The executable lives in a custom directory, which the fixture labels
`custom`; the application was built with the release profile. There were no
concurrent builds or stress workloads during collection. Both variants still
served 800 history events, and the image variant fetched all ten PNGs.

| Completed ten-room cycles | Text-only RSS | Text-only malloc allocated | Text-only allocations | PNG RSS | PNG malloc allocated | PNG allocations |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 74.69 MiB | 35.8 MiB | 70,598 | 139.88 MiB | 36.2 MiB | 70,744 |
| 1 | 78.41 MiB | 37.1 MiB | 76,361 | 81.25 MiB | 40.4 MiB | 76,288 |
| 3 | 81.70 MiB | 37.7 MiB | 80,811 | 84.48 MiB | 41.0 MiB | 80,765 |
| 6 | 81.77 MiB | 37.8 MiB | 80,853 | 84.58 MiB | 41.0 MiB | 80,719 |

Over the final thirty room visits, allocated bytes changed by about 0.1 MiB for
text and zero at the tool's precision for PNGs. Allocation counts changed by +42
and -46 respectively. RSS changed by 0.06 and 0.09 MiB. This short fixed workload
shows a plateau after warmup instead of the previous near-linear accumulation.
At cycle six, occupied malloc storage is about 302 MiB lower for text and 360 MiB
lower for PNGs. The initial PNG RSS floor falling while malloc storage increases
also illustrates why RSS alone cannot measure retained objects.

Together, the source ownership proof, weak-handle regressions, and plateau in
both variants attribute the original navigation growth primarily to detached
widget graphs. The fixed build also changes projection storage and scheduling;
this comparison does not isolate each change's byte contribution or distinguish
native from Rust allocations within a widget graph. The remaining 38–41 MiB
malloc floor includes application, SDK, native renderer, and cache state. No
per-owner heap accounting is claimed. The plateau is evidence for sixty fixed
room visits, not a proof that every possible long-running workload is bounded.

Idle terminal output stayed at zero in every measured window. The twelve-second
initial CPU samples were 0.90% and 0.91% of one core. Four-second samples after
warmup were mostly 0.72–1.21%, with both cycle-two windows at about 2.66%. These
short samples have coarse process-CPU resolution and include successful sync
replies; they do **not** establish the 0.75% idle CPU target. A longer dedicated
idle run after the remaining unchanged-write guards is still needed.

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
retention correctness checks. The fixed 200-card run now plateaus without those
caps; the earlier per-card slope estimates should not be presented as a measured
size for a live card in the corrected implementation.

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
