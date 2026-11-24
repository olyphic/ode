---
kind: measurement
status: historical
---

# Wave 3 performance validation

## Final fixed results (`fe21288`)

The final quiet remeasurement passes all three optimized fixtures and all three
live scenarios: steady/startup/reconnect, diagnostics-free repeated navigation,
and repeated navigation with native allocation summaries. The [final numeric
dataset](baselines/2026-11-21-wave3-final.json) retains every sample and executable
hash. Host, release settings, fixture contents, and timing boundaries are the
same as the earlier integrated run below. Final source adds cached reader sort
keys and the narrow SDK unchanged-cache-notification fix.

| Optimized metric | Wave 2 | Initial integrated Wave 3 | Final | Budget |
| --- | --- | --- | --- | --- |
| Medium snapshot median | 1.372 ms | 0.444 ms | **0.281 ms** | ≤0.5 ms |
| Large snapshot median | 11.340 ms | 3.698 ms | **1.765 ms** | ≤2 ms |
| Large writer wait p95 | 16.856 ms | 4.704 ms | **2.428 ms** | ≤5 ms |
| Sum of large snapshot/comparison/clone medians | 18.729 ms | 3.826 ms | **1.893 ms** | ≤5 ms |

The final sum of component maxima is 2.171 ms; component sums are not a joint
percentile. All forty saturated writer batches retain their effects. The large
reader representation still stores 4,000 payload entries plus 200 handles while
preserving 400,000 logical cumulative memberships. The deliberately uncapped
four-room history-cost fixture finishes with 80,000 seeded events: final large
200/800-card snapshot medians are 2.195/2.153 ms. That distinct stress fixture
does not establish controller caps or extend the fixed-workload 2 ms budget to
every possible account/history shape.

Both final navigation scenarios pass sixty room visits per variant, eighty
distinct historical IDs in each of ten rooms, oldest-event paint checks, and
all ten PNG downloads. Each variant still makes ten `/messages` and ten
`/context` requests, with 500/800 raw historical deliveries deduplicated into
800 IDs, and returns to a 200-card latest view after history navigation.

The CPU runaway no longer reproduces. Diagnostics-free cycle-six CPU falls from
109.25%/109.91% to **1.704%/1.699%** of one core for text/PNG. With native
diagnostics enabled, final cycle-six samples are **1.460%/0.729%**. Existing
late scrollbar updates remain; the backend no longer consumes a core while
idle. A deterministic regression fails before the SDK fix and passes after it:
reopening unchanged durable cache contents no longer feeds synthetic generic
notifications back into latest-event recomputation and inactive-cache release.
Separate regressions preserve offline initial latest events and real append/edit
notifications. The initial failing release/control/debug evidence remains below.

| Final native profile checkpoint | Text RSS | Text malloc allocated | Text allocation count | PNG RSS | PNG malloc allocated | PNG allocation count |
| --- | --- | --- | --- | --- | --- | --- |
| Cycle 3 | 73.78 MiB | 28.4 MiB | 51,073 | 78.23 MiB | 31.5 MiB | 51,265 |
| Cycle 6 | 74.63 MiB | 25.6 MiB | 31,017 | 79.31 MiB | 27.3 MiB | 28,093 |

The final thirty warmed visits decrease occupied malloc bytes and block counts;
RSS increases about 0.84/1.08 MiB. This fixed workload remains bounded and does
not show the original linear allocation growth. Malloc summaries are rounded
to 0.1 MiB and do not identify reachable objects or separate Rust/native owners.
The earlier isolated weak-handle fix already established a plateau before
history caps, so this result does not attribute the widget-cycle fix to caps.

The remaining numeric miss is steady idle CPU: **0.832% before activity and
0.865% after**, above the 0.75% target. Each thirty-second sample has zero output
bytes and 39/40 successful sync replies. This residual overhead is distinct from
the fixed 109% loop. Restored startup is 868 ms versus 966 ms in Wave 2; reconnect
is 881 ms versus 832 ms (+5.9%, within the 20% budget). Scripted first sign-in is
1,988 ms versus 2,049 ms. These single observations do not establish small timing
differences statistically. No additional tuning or experiments are included.

## Initial integrated run (`cc5c716`)

Measured on 2026-11-21 using Apple M4 Pro, 14 logical CPUs, 24 GiB RAM,
ARM64 macOS 27.0, Rust 1.96.1. The application and optimized test executable
were built from production revision `cc5c716` with opt-level 2, thin LTO,
one codegen unit, and debug assertions disabled. Profiling-only telemetry is
revision `bf7ef24`. Collection ran serially with no concurrent compilation or
stress workloads. These are observations, not timing assertions in routine CI.
The [numeric dataset](../baselines/2026-11-21-wave3-performance.json) includes every
sample and sanitized native summary, along with executable hashes.

## Projection and contention

The same synthetic workload as the [Wave 2 baseline](backend-hardening-baseline.md)
contains 10/100/500 SDK rooms and 100/5,000/20,000 active-room events. Medium and
large snapshots expose the latest 200 messages. Each timing has ten samples;
the saturated writer fixture has forty batches on two runtime workers.

| Optimized scenario | Snapshot median before → after | Unchanged comparison after | Publication clone after | Writer wait p95 before → after |
| --- | --- | --- | --- | --- |
| Small | 0.067 → 0.051 ms | 0.002 ms | 0.008 ms | 0.145 → 0.144 ms |
| Medium | 1.372 → 0.444 ms | 0.008 ms | 0.022 ms | 2.250 → 0.612 ms |
| Large | 11.340 → 3.698 ms | 0.037 ms | 0.091 ms | 16.856 → 4.704 ms |

The medium snapshot meets its 0.5 ms target. The large snapshot improves by
about 67%, but **misses the 2 ms target**. The sum of large component medians is
3.826 ms; the sum of their observed maxima is 4.615 ms, within the 5 ms combined
budget. These component sums are not a measured joint percentile. Large writer
wait p95 meets its 5 ms target; all forty writer effects are preserved.

Reader projections preserve 400,000 logical cumulative memberships in the
large case while storing 2,000 shared reader entries, 2,000 marker entries,
and 200 per-message handles. These are structural retained counts, not byte
measurements. The previous representation materialized the cumulative reader
payload on individual messages. Dedicated unchanged-state construction-counter
tests validate notification behavior; zero terminal output alone would not.

The separate history-cost fixture directly seeds four model rooms and bypasses
the production retention controller. Its final large stage deliberately retains
80,000 events: fixed 200-card snapshots take 4.174 ms median and expanded
800-card snapshots take 4.287 ms. Reader payload remains 4,000 entries at either
size. This fixture measures projection cost; production cap and durable reload
correctness are established by controller/SDK tests and the live workload, not
by interpreting this deliberately uncapped model as a cap failure.

## Live process and repeated navigation

The startup/activity/reconnect scenario passes with all ten PNGs fetched and
thirty room visits. Process CPU is measured in two thirty-second windows under
the same controlled sync cadence as the earlier twelve-second samples.

| Metric | Wave 2 | Wave 3 |
| --- | --- | --- |
| Idle before activity, one core | 0.991% | 0.733% |
| Idle after activity, one core | 1.235% | 0.832% |
| Scripted first sign-in | 2,049 ms | 1,956 ms |
| Restored start, including scripted passphrase | 966 ms | 872 ms |
| Reconnect after fixture outage release | 832 ms | 874 ms |

The post-activity idle sample **misses the 0.75% target**. Both windows produced
zero terminal bytes while completing 39/40 successful sync responses. Restore
improves about 10%; reconnect changes by +5%, within the 20% budget. These are
single observations, not a repeated-run estimate of small timing differences.

The earlier client automatically fetched all 800 historical events during this
activity scenario; the new bounded owner fetches 50 through the scenario's one
explicit Older action. Its RSS endpoints therefore are not equivalent-content
heap comparisons. The separate repeated-navigation scenario explicitly requests
and proves all eighty unique historical IDs per room before comparing warmed
memory slopes.

Both repeated-navigation variants pass sixty measured room visits, all 800
distinct historical IDs (eighty in each room), and oldest-event paint checks.
The PNG variant fetches all ten distinct 320×240 images. Each variant uses ten
`/messages` calls and ten `/context` calls: 500 and 800 historical event
deliveries respectively, with overlap deduplicated into the 800-ID union.
The first visit expands history temporarily; Jump to latest resets the card
limit to 200 before moving on. Earlier schema-1 profiles used background
pagination and did not explicitly open/close historical windows. Thus final
absolute allocation differences are not a controlled per-change byte attribution.

| Completed ten-room cycles | Text RSS | Text malloc allocated | Text allocation count | PNG RSS | PNG malloc allocated | PNG allocation count |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 99.61 MiB | 24.4 MiB | 32,169 | 126.83 MiB | 24.7 MiB | 32,292 |
| 1 | 96.55 MiB | 24.2 MiB | 29,652 | 76.00 MiB | 27.3 MiB | 29,552 |
| 3 | 59.80 MiB | 28.0 MiB | 49,772 | 77.75 MiB | 31.5 MiB | 51,332 |
| 6 | 60.88 MiB | 25.2 MiB | 30,804 | 60.97 MiB | 27.2 MiB | 28,450 |

The warmed final thirty visits do not show the previous linear growth: malloc
bytes decrease 2.8/4.3 MiB and allocation counts decrease 18,968/22,882. These
counts describe occupied malloc blocks, not reachable Rust objects, native
objects, or a split between those owners. RSS includes allocator retention,
resident mappings, and OS residency effects. Native tool byte totals have
0.1 MiB precision. The [earlier isolated weak-handle run](navigation-retention-profile.md)
already established a plateau before history caps; this integrated run adds
explicit bounded history navigation and does not reassign causality to caps.

There is a reproducible CPU issue in the final navigation window. Initial
thirty-second samples are 0.798% of one core in both variants. Four-second
windows through cycle five range from 0.728% to 1.700%, but cycle six records
109.65%/108.73% (4.46/4.42 CPU seconds in about 4.07 wall seconds). Raw cumulative
`ps time` values increase consistently through those samples; this is not a
derived percentile error. Some late windows also emit terminal bytes.

A second quiet control run at fixture revision `535d884` disables every native
diagnostic invocation, retaining normal `ps` CPU/RSS sampling and the identical
sixty-visit, 800-distinct-history-event workload. Both variants pass, including
all ten PNGs, but the spike reproduces at 109.25%/109.91% in cycle six. Thus
native diagnostics are not required to trigger it. Thirty-second initial CPU
is 0.864% in both variants. Cycles one through four range from 0.725% to 1.215%;
cycle five records 2.921%/1.461%. Cycles five and six emit 478 bytes for text and
394 bytes for PNGs; the fixture records byte counts but not the changed screen
content, so that output is unclassified. The [control dataset](../baselines/2026-11-21-navigation-diagnostics-off.json)
retains every sample and explicit disabled-diagnostic markers. This issue needs
investigation before claiming low long-running idle CPU. The separate steady
idle scenario independently misses the 0.75% post-activity target.

A follow-up debug-symbol investigation uses application revision `9385355`,
whose production application/SDK sources match release `cc5c716`, and fixture
`9580db5`. It retains the full workload, captures synthetic screens around the
late windows, then takes one bounded one-second symbolic stack sample and keeps
the owned process alive for fifteen seconds. These intervention/debug samples
are investigative evidence, not release performance measurements. The text
variant stays near 5.84% CPU in its final window and 3.82% during continuation;
the PNG variant reaches 107.59% and remains at 105.87% during continuation.
The failure is therefore timing-sensitive and can persist beyond navigation.

The hot PNG stack includes both SDK latest-event recomputation through
`RoomLatestEventsWriteGuard::update_with_event_cache` →
`EventCacheInner::all_caches_for_room` → `Caches::new`, and the application's
`retention_worker::run` → `EventCache::release_room_memory` path. This supports
the concrete source finding that releasing an inactive cache and reopening it
for latest-event computation can feed synthetic restoration notifications back
into cleanup/recomputation. The sampled tree is capped at 1,024 rows and reaches
that cap; it proves these paths execute during the persistent hot interval,
not their exact whole-process CPU shares. A targeted pre/post regression and
release remeasurement are required to establish the fix.

Screen differences classify the late 478/394 output bytes: only conversation
scrollbar glyphs at column 118 change. Room, message text, composer, and Connected
status stay unchanged. During the PNG's fifteen-second hot continuation there
are zero output bytes and no screen changes. The hot work therefore does not
require continuous visible repaint. The [investigation dataset](../baselines/2026-11-21-navigation-cpu-investigation.json)
records per-cycle samples, exact changed cells, and extracted symbolic paths;
full bounded sanitized probe artifacts remain local under `target`.

## Reproduction

Build application, application unit executable, and harness before collecting.
Run the current optimized unit executable with filter `backend::runtime::baseline::`,
`--ignored --nocapture --test-threads=1`. Run the Rust terminal driver with
`tests/terminal-harness/baseline-cases.json`, the prebuilt release application,
a fresh artifact directory, and `--timeout 600`.
The historical Wave 3 revisions recorded above use
`frontend::backend::baseline::`; use that original filter when checking out those
revisions. Wave 4's module move changes the current command, not the recorded
source revisions, executable hashes, or sample identities.
For the diagnostics-free control, use a one-case inventory naming
`live_process_repeated_navigation_without_native_diagnostics` on target
`live_baseline`, platform `linux-macos`.
For the macOS symbolic investigation, name
`live_process_repeated_navigation_cpu_investigation` and use the debug application.

The live fixture uses only disposable synthetic accounts and local fixture
servers. It never accesses the user's credentials. Native diagnostics retain
numeric summaries only and run outside the process-CPU sample windows.
