---
kind: measurement
status: historical
---

# Backend hardening baseline

## Measurement scope

The initial Wave 0 run on 2026-11-21 measures the production `snapshot` function
before Wave 1 changes. The source baseline is `d1bcbd3`; plan commit `77d5acf`
changes documentation only. The opt-in fixture originally lived under
`src/frontend`; its current location is
[`backend_baseline.rs`](../../../src/backend/backend_baseline.rs).

Host: ARM64 macOS 27.0. Measurements below use the unoptimized Cargo test profile.
Each case discards one warm-up and records ten snapshot construction samples.
They are comparisons for this workload and build profile, not release latency
targets or end-to-end render times.

The fixture seeds the SDK room list through a synthetic loopback Matrix server.
It populates history, joined members, and public read receipts for one active
room. Every reader's receipt points at the newest event, so that reader appears
in the cumulative reader list for each visible message. Other SDK rooms have
minimal state and no populated application history. The fixture uses in-memory
stores and synthetic credentials and does not access personal accounts.

## Initial snapshot results

| Scenario | SDK rooms | Active history events | Joined members and readers | Visible messages | Reader entries in snapshot | Median construction | Maximum construction |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Small | 10 | 100 | 10 | 100 | 1,000 | 490 us | 527 us |
| Medium | 100 | 5,000 | 250 | 200 | 50,000 | 7,078 us | 7,282 us |
| Large | 500 | 20,000 | 2,000 | 200 | 400,000 | 47,813 us | 49,124 us |

Snapshot construction runs while holding the shared application-store lock.
These timings cover that computation; they exclude lock acquisition, snapshot
comparison/cloning for publication, UI rendering, media work, and server I/O.
The reader-entry counts demonstrate repeated projection data independently of
machine speed. Wave 3 should reduce this duplication and repeated idle work.

Reproduce serially with:

```sh
cargo test --locked --bin ode \
  backend::runtime::baseline::snapshot_scaling_baseline -- \
  --ignored --exact --nocapture --test-threads=1
```

These commands use the current Wave 4 module layout. Historical revisions through
Wave 3 use `frontend::backend::baseline::` instead of
`backend::runtime::baseline::`; retain that filter when reproducing a recorded
historical checkout. The measurements above keep their original source identity.

The benchmark is ignored during routine tests because it deliberately exercises
large projections. It has no timing assertions. Run before/after comparisons
with the same toolchain, build profile, and workload, without concurrent Cargo
compilation or other load. Setup, fixture assertions, and teardown failures fail
the test. Each local listener is aborted and joined after its case.

## Native demo idle observation

A freshly built debug binary at `445bb8d` ran `ode --demo` in an 80 by 24 pseudo
terminal. At elapsed 27 seconds, `ps` reported 26,112 KiB RSS and 0.07 seconds of
total process CPU time. At 66 seconds, RSS was unchanged and total CPU time was
0.08 seconds; reported CPU utilization rounded to 0.0 percent. Ctrl+Q exited
cleanly. This measures the offline native UI only, without Matrix sync, snapshot
polling, or account media; it cannot establish live-account idle cost.

## Behavior acceptance matrix

| Behavior | Current evidence | Required next check |
| --- | --- | --- |
| Normal sync failure and recovery | Existing worker connection-status tests pass | Wave 2 must also prove message catch-up across a missed interval and a timeline gap. |
| Delayed decryption | Existing late-key/event-cache regressions pass | Preserve behavior through the unified timeline path, including threads. |
| Pagination and visible history | Existing history expansion tests pass | Add overlap, reset/gap, and reload-after-eviction cases. |
| Timeline order with clock skew | Timestamp-first model and upstream report identify the limitation | Add an ordered SDK event scenario; preserve received timeline order despite skewed timestamps. |
| Read receipts | Existing public/private and scoped receipt tests pass | Add hidden state-only updates and thread unread clearing scenarios. |
| Upload failure, progress, retry, and cancel | Existing backend/widget tests pass; terminal scenarios require explicit execution | Wave 1 must retain queue behavior while bounding admission and preparation. |
| Refresh persistence and logout | Existing encrypted-session persistence failure/retry and logout tests pass | Wave 1 adds lag, subscription startup, and listener shutdown regressions. |
| Refresh followed by auth/startup failure or cancellation | Source review confirmed queued or not-yet-saved rotated tokens can lose their owner | Follow-up must cover restored-session `whoami`, initial sync, cancellation, and checkpoint failure without weakening logout guards. |
| Notification previews and mentions | Source review confirms the inherited preview/filter bugs | Wave 1 adds supported-event, structured mention, keyword, and hidden-preview regressions. |
| Account isolation and profile locks | Existing workspace regressions pass | Re-run terminal account/storage scenarios after integration. |

## Follow-up measurements requested at the initial checkpoint

The integrated measurements below now cover these scopes with explicit fixture
limitations. The original checklist was:

- Idle CPU and update activity with a freshly built integrated binary. Offline
  demo idle behavior does not exercise the Matrix snapshot polling loop.
- Contended shared-lock wait/hold distributions while sync and projection run
  together; the construction timings above are uncontended.
- Process memory during repeated room switching, history pagination, and image
  activity, distinguishing live allocations from allocator-retained memory.
- Startup and reconnect latency with recorded room/member/event counts and
  controlled synthetic-server delays.
- An optimized-build counterpart to the snapshot measurements before selecting
  absolute latency budgets.

Set absolute performance targets after these measurements. Retain structural
requirements now: unchanged state must not require full repeated projection;
reader details must not grow as visible messages multiplied by room readers;
pending commands, attachment preparation, and loaded history need explicit bounds.

## Validation record

Before integrating Wave 1, `cargo test --workspace --locked` passed with the new
benchmark ignored. The benchmark was also run explicitly and all three scenarios
passed. Native Windows behavior and hosted CI are separate validation tasks.

After integration through code commit `0330b58`, validation passed:

- 606 workspace unit/helper tests with `cargo test --workspace --locked`.
- All 33 applicable terminal cases against a freshly rebuilt `target/debug/ode`,
  including accounts, recovery, read receipts, upload failure/progress/retry,
  images, and video playback/uploads.
- The disposable real Tuwunel SDK integration scenario.
- Strict workspace Clippy and pinned formatting checks.

The read-queue follow-up preserves separate room/thread effects with bounded FIFO
delivery, alternates read and user-command priority, and drains accepted requests
on producer closure. Its four added regressions are included in the final count.
At that checkpoint the startup failure/cancellation credential-durability gap
remained open. No release rebuild or hosted CI run was performed for that wave.

## Startup durability validation

Code commit `ab03fb9` implements the startup supervisor and gated credential
persistence, with 17 additional regressions. The combined run passed 623 workspace
unit/helper tests, all 33 terminal scenarios against the rebuilt debug binary,
the real Tuwunel SDK scenario, strict workspace Clippy, pinned formatting, and a
headless build check.

The new coverage includes real Matrix/OAuth refresh callbacks, cancelled/failed
startup after rotation, SDK device rejection preserving the previous session,
real profile-lock retention through storage failure, terminal deletion retry,
bounded auth admission, and worker activation only after chat accepts a connection.
Tests use synthetic credentials and disposable local profiles/servers.

That checkpoint closed the documented startup scope. Active-worker ownership
and the scale measurements were still pending then; the following integrated
record supersedes that status. Hosted CI and native Windows execution remain
separate validation tasks.

## Integrated worker and scale baseline completion

Collected on 2026-11-21, after the configuration wave and active-worker safety
follow-up. Host: Apple M4 Pro, 14 logical CPUs, 24 GiB RAM, ARM64 macOS 27.0,
Rust 1.96. Production code is integrated through `757a5a9`; the observed-navigation
fixture is `27f4fa1`. The debug executable reports `757a5a9` and release reports
`ca9e217`; the intervening changes concern tests/docs, not production behavior.
[Raw measurements and binary hashes](../baselines/2026-11-21-worker-hardening.json)
retain the exact workload, build identity, counters, and samples.

Collection was serial, with no concurrent compilation, terminal regression suite,
or stress fixture. Debug uses Cargo's unoptimized test profile. Optimized uses the
production release settings: optimization level 2, thin LTO, one codegen unit.
These are one-host, one-run baselines. Reported percentiles from eight or ten
samples are sample descriptors, not robust tail-latency estimates or CI gates.

### Snapshot and publication cost

The original one-populated-room workloads are unchanged. The other SDK rooms
have minimal state, so this does not model full history in all 500 rooms.
Each case discards one warmup and records ten samples. Times below are medians.

| Scenario | Debug snapshot | Optimized snapshot | Optimized unchanged comparison | Optimized changed-publication clone | Projected reader entries |
| --- | --- | --- | --- | --- | --- |
| Small | 0.463 ms | 0.064 ms | 0.005 ms | 0.027 ms | 1,000 |
| Medium | 7.464 ms | 1.274 ms | 0.202 ms | 0.709 ms | 50,000 |
| Large | 50.010 ms | 10.910 ms | 1.729 ms | 5.626 ms | 400,000 |

Construction still holds the shared application-store lock. Comparison and
publication cloning occur after unlocking. The fixture measures the production
snapshot and clone paths, excluding proxy delivery, rendering, media, and server
I/O. Unchanged state still pays construction plus comparison every polling cycle.
The duplicated reader-entry counts remain the clearest structural cost.

### Controlled lock contention

A two-thread Tokio runtime runs 40 writer batches against 40 projections with
saturated demand, rather than a realistic sync arrival interval. Each writer
adds ten messages and updates every reader receipt. The writer is a controlled
model updater, not the full SDK sync/event-handler path. Wait times include lock
handoff and runtime scheduling as well as contention; they must not be described
as measured production sync latency.

| Scenario | Debug writer wait p95 | Optimized writer wait p95 | Optimized writer hold p95 | Optimized projection hold p95 |
| --- | --- | --- | --- | --- |
| Small | 1.053 ms | 0.158 ms | 0.022 ms | 0.137 ms |
| Medium | 9.224 ms | 2.134 ms | 0.134 ms | 1.465 ms |
| Large | 60.051 ms | 16.434 ms | 0.918 ms | 11.377 ms |

This demonstrates projection work delaying a writer under controlled load.
Use the same fixture for before/after comparison; measuring actual SDK lock wait
under large live accounts remains an extension, not evidence already collected.

### History growth and retention

A separate fixture hydrates four room models over four stages and revisits them
with fixed 200-message and expanded 800-message windows. It directly populates
history; it does not simulate SDK pagination, decryption, or real heap sizes.
At the final stage:

| Scenario | Loaded messages retained | Event-index entries retained | Member/receipt-user entries | Expanded projected reader entries | Optimized expanded snapshot median |
| --- | --- | --- | --- | --- | --- |
| Small | 400 | 400 | 40 each | 1,000 | 0.065 ms |
| Medium | 20,000 | 20,000 | 1,000 each | 200,000 | 3.780 ms |
| Large | 80,000 | 80,000 | 8,000 each | 1,600,000 | 29.027 ms |

Switching rooms and limiting the viewport do not evict these model objects.
That confirms retention behavior, without treating object counts as bytes or
attributing RSS to a particular allocator or SDK/native cache.

### Live terminal process

The separately registered opt-in terminal scenario signs into a disposable
localhost account using passphrase storage. It supplies ten rooms with 200 initial
messages and 80 older events per room, ten members per room, ten 320x240 PNGs,
and 30 room visits. Both runs actually served 800 historical events and requested
all ten authenticated image sources. It requires real PNG painting, warms twelve
unchanged sync responses, and samples twelve seconds before and after activity.
Sync responses have 250 ms steady delay and 600 ms recovery delay.

CPU is the measured ode child process only, expressed as percent of one core.
RSS includes live allocations, allocator retention, and resident mappings.
The initial RSS drops during the first idle window, so compare settled window-end
values rather than claiming a cold-start memory floor.

| Measurement | Debug | Release |
| --- | --- | --- |
| Idle CPU before/after activity | 4.95% / 4.77% | 1.15% / 1.16% |
| Settled RSS before/after activity | 100.12 / 320.39 MiB | 66.14 / 290.61 MiB |
| Terminal output in each idle window | 0 bytes | 0 bytes |
| Successful server sync responses per idle window | 15 / 15 | 16 / 16 |
| Scripted first sign-in | 4,795 ms | 2,061 ms |
| Restore including scripted passphrase entry/KDF | 2,162 ms | 977 ms |
| Thirty room visits/history/image activity | 13,309 ms | 13,269 ms |
| Reconnect after outage release, including 600 ms response delay | 908 ms | 864 ms |

Both reconnect checks observed eight failed 503 responses and recovered without a
new password login or sending a message. Startup figures include deterministic
UI automation, local key derivation, and loopback I/O; they are not isolated SDK
startup times. The terminal output counter is an activity proxy, not a count of
backend snapshot constructions. This 10-room live account is not the synthetic
500-room stress workload.

The release RSS increase is about 224 MiB and remains through the post-activity
idle window. That warrants allocation profiling of app models, native rendering,
media caches, and SDK caches. It does not establish a leak, and cannot by itself
justify a particular history limit or a forced allocator purge.

### Initial performance budgets for later waves

These are targets for the same optimized workload and host, not newly added
wall-clock test assertions. Rebaseline after timeline ownership changes if the
workload or projection contract changes.

- Wave 2 preserves correctness and avoids more than 20% regression in median
  snapshot cost or scripted startup/reconnect on these fixtures. Repeated runs
  are required before treating small differences as a regression.
- Wave 3 eliminates repeated full projection for unchanged state after warmup.
  Timer-driven state changes must be explicit; terminal redraw count alone is
  insufficient to prove this.
- For the fixed 200-message window, target at most 0.5 ms median construction for
  medium and 2 ms for large, and at most 5 ms combined large construction/comparison/
  publication clone. Reduce the current 16.4 ms controlled large writer wait p95
  to at most 5 ms without starving or dropping writer effects.
- Target release live-idle CPU at most 0.75% of one core under this controlled
  response cadence. Keep restore and reconnect within 20% of the recorded values
  while preserving encrypted-store and protocol behavior.
- Reader projection storage must grow with visible messages plus room readers,
  rather than their product. Preserve on-demand reader details and receipts.
- History/model counts must plateau at explicit configurable retention limits,
  including inactive rooms and reconciliation indexes. Keep pending sends,
  reply/thread anchors, and durable reload behavior correct. Choose default cap
  values with allocation profiling; RSS alone cannot establish live bytes.
- Repeat navigation/media cycles and attribute the roughly 224 MiB retained RSS
  increase before changing cache/allocator policy. Require stable live-object
  counts under a fixed repeated workload and record RSS separately.

### Reproduction and artifacts

Build all executables before comparing profiles; do not collect while another
build or stress fixture runs. The opt-in tests remain outside routine CI.

```sh
cargo test --locked --bin ode backend::runtime::baseline:: --no-run
cargo test --release --locked --bin ode backend::runtime::baseline:: --no-run
# Run the resulting test executable from each profile, serially:
# target/{debug,release}/deps/ode-HASH backend::runtime::baseline:: \
#   --ignored --nocapture --test-threads=1
cargo build --locked --bin ode
cargo build --release --locked --bin ode
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/live-baseline-debug" \
  --cases "$PWD/tests/terminal-harness/baseline-cases.json" --timeout 600
# Repeat with target/release/ode and a fresh artifact directory.
```

Scale logs/parsed records are `target/worker-baseline-{debug,optimized}.{log,json}`.
Live artifacts are under `target/worker-live-baseline-debug-final` and
`target/worker-live-baseline-release`. The checked-in raw JSON survives cleaning
`target`; it contains only synthetic workload metadata and measurements.

## Active-worker validation and Wave 2 readiness

Cooperative worker teardown, owned Matrix refresh, the Matrix/OAuth retirement
seal, cancellation-safe supervisor drain, retryable local logout cleanup, and
bounded pagination are implemented. Held sync, member, queued-send, and
pagination refresh tests retain the real profile lock until completion, persist
rotated tokens, then release the lock even if an unused SDK client remains.
Queued refresh callers behind the seal are rejected for both auth methods.

Local validation passed 674 workspace unit/helper tests, all 33 applicable terminal
scenarios across the full run and focused rerun of the graceful-upload restart
case, the disposable real Tuwunel SDK scenario, strict Clippy, pinned formatting,
and the headless build. The upload test now releases an issued media response
only after quit has disabled admission; dependent events remain unsent until
restart. Three opt-in scale tests passed in each build profile, and the live
scenario passed against both debug and release executables.

The SDK patch was regenerated and applied to a disposable copy of published
0.19.1, reproducing all ten changed code/manifest files. Hosted CI and native
Windows/Linux execution were not run. Graceful exit/switch-back may still wait
for issued HTTP/SDK operations; see [account cancellation](../../guides/accounts-and-security.md#refresh-and-account-cancellation).
The previously listed measurement and active-worker prerequisites are complete
within the stated fixture scope. The subsequent
[Wave 2 results](../results/timeline-hardening-results.md) record completed timeline
ownership and repeat measurements against this baseline. Detailed allocation
profiling and large-live-account contention remain Wave 3 follow-ups.
