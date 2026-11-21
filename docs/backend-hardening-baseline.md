# Backend hardening baseline

## Measurement scope

The initial Wave 0 run on 2026-11-21 measures the production `snapshot` function
before Wave 1 changes. The source baseline is `d1bcbd3`; plan commit `77d5acf`
changes documentation only. The opt-in fixture lives in
[`backend_baseline.rs`](../src/frontend/backend_baseline.rs).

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
  frontend::backend::baseline::snapshot_scaling_baseline -- \
  --ignored --exact --nocapture --test-threads=1
```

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

## Remaining baseline measurements

Collect these before using measurements to choose the Wave 2 and Wave 3 design:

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

This closes the documented startup scope. Active-chat worker teardown can still
abort an in-flight authenticated request before a refresh response is processed;
its ownership/drain behavior remains a separate task in the
[hardening plan](backend-hardening-plan.md). Scale measurements listed above also
remain pending. Hosted CI, native Windows execution, and a release rebuild were
not part of this follow-up.
