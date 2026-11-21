# Backend hardening plan

Status: Initial Wave 1 changes and the startup credential-durability follow-up
are implemented and validated locally.
Remaining Wave 0 scale measurements and active-worker cancellation ownership
still need attention before Wave 2. Measurements and the scenario acceptance
matrix are recorded in [the baseline record](backend-hardening-baseline.md).

Date: 2026-11-21.

Keep the Matrix Rust SDK as the protocol and encryption foundation. Harden ode's
session lifecycle, command scheduling, timeline ownership, and UI projections in
small, independently reviewable changes. Use three implementation agents and one
coordinator, with a separate branch and worktree for each implementation task.

Start with baseline measurements and the independent correctness fixes. Reassess
the deeper refactors using those results before starting the next wave.

## Findings and provenance

The source audit compared ode at `d1bcbd3`, its upstream fork point `1166654`,
and upstream iamb at `fbc4700`. Upstream issue and PR status below reflects the
2026-11-21 review.

| Finding | Origin | Planned response |
| --- | --- | --- |
| Token persistence listener exits on broadcast lag | Inherited | Recover by persisting the current session and continuing; preserve logout ordering. |
| Rotated credentials can be lost if startup fails or auth is cancelled before persistence | Mixed lifecycle risk confirmed during Wave 1 review | Give refresh persistence and failure/cancellation cleanup an owner throughout restored-session authentication and worker startup. |
| Notification filtering misses structured mentions and keywords; disabling message previews suppresses notifications | Inherited | Adapt the post-fork upstream fix, with regression tests. |
| Timestamp-first message ordering | Inherited | Preserve authoritative timeline order through sync, pagination, and local-echo replacement. |
| Shared mutable store and periodic room refresh | Inherited | Measure contention and allocation costs; narrow shared state and update only changed projections. |
| Multiple timeline ingestion paths | Mixed | Replace the inherited sync/cache split and ode's added reconciliation scan with one authoritative timeline update path. |
| Full snapshot reconstruction every 300 ms and repeated member/reader cloning | New ode debt | Introduce change notifications and cached projections. |
| Unrestricted command task spawning | New ode debt | Bound concurrency and queued work; coalesce disposable requests. |
| Full-file upload buffering | Inherited technique with increased exposure through ode concurrency | Bound attachment preparation and memory use while preserving send-queue behavior. |
| Custom scrollback without an explicit memory eviction policy | Inherited structure retained in ode | Bound inactive-room and history memory without breaking reload or pagination. |
| Vendored SDK behavior changes | New ode responsibility | Make patch review, rebasing, and regression checks reproducible. |
| State, event, and media caches opened without encryption | Inherited policy retained in ode | Document the privacy boundary; treat changes to cache encryption as a separate product decision. |

The snapshot and memory concerns describe identifiable scaling mechanisms.
Wave 0 establishes their measured impact. Upstream bug reports require local
regressions before being classified as reproduced ode failures.

## Coordination and worktree rules

The coordinator owns interface decisions, task sequencing, integration, review,
and the full validation run. Implementation agents own their assigned production
files and regression tests. The coordinator maintains a worktree and branch
inventory and updates this plan after each wave.

Wave 1 worktrees share the plan commit `77d5acf` as their starting point:

| Branch | Worktree sibling of the main checkout | Owner |
| --- | --- | --- |
| `hardening/notifications` | `ode-hardening-notifications` | Notifications agent |
| `hardening/sessions` | `ode-hardening-sessions` | Session lifecycle agent |
| `hardening/command-limits` | `ode-hardening-command-limits` | Command limits agent |

The coordinator retains `iamb` on `main` and integrates the agent commits there.
Cargo builds using the shared target directory run one agent at a time; terminal
scenarios run against the coordinator's integrated binary.
All three temporary worktrees were removed after integration and validation;
their local branches remain available for reviewing the original agent commits.

- Create each worktree from the same integrated commit for that wave. Suggested
  branch names appear below; they are not existing branches.
- Assign shared files to one writer. Timeline, receipts, ordering, and retention
  changes need especially clear ownership because they share room/message state.
- Agree on command, event, timeline-order, and room-state contracts before agents
  change consumers. Route contract changes through the coordinator.
- Keep commits focused and independently reviewable. Integrate and validate each
  branch before removing its worktree.
- Give each worktree isolated test directories, fixtures, and artifact paths.
  Follow the existing test-driver safety requirements in
  [CONTRIBUTING.md](../CONTRIBUTING.md#tests).
- Do not upgrade the SDK opportunistically during timeline refactoring. Review
  upstream PR ideas against ode's changed code rather than blindly applying them.
- If tasks cannot be separated safely, serialize them instead of filling every
  agent slot.

## Initial implementation record

| Slice | Integrated commits | Result |
| --- | --- | --- |
| Baseline and acceptance matrix | `5805a4f` | Opt-in production snapshot measurements, synthetic workloads, and explicit follow-up scenarios. |
| Session listener | `a29588b`, `69c6202` | Recover from lag; subscribe before startup requests; retain refresh/logout ordering. Five new regressions. |
| Notifications | `445bb8d` | Structured mentions, Matrix keyword patterns, and private notification previews without suppressing delivery. Four additional regressions. |
| Command and attachment limits | `917d8fc`, `0a09250`, `0330b58` | Bounded admission and concurrency, fair FIFO read delivery, retained drafts/attachment previews on rejection, serialized preparation with a 128 MiB cap. Thirteen new regressions. |

Independent review caught synchronous rejection reentering timeline rendering,
attachment rejection clearing the reviewed path, and global read coalescing
replacing other rooms' reads. These were corrected before final validation.
The review also confirmed the startup credential durability gap addressed below.
Active-chat worker cancellation remains a separate lifecycle task.

Integrated validation on macOS passed 606 workspace unit/helper tests, all 33
applicable terminal scenarios against the rebuilt debug binary, the disposable
real Tuwunel SDK scenario, strict workspace Clippy, and pinned formatting. The
snapshot benchmark was run explicitly before integration. Hosted CI and native
Windows validation were not run. Changes are committed locally and have not been
pushed. Native test artifacts are under `target/backend-hardening-terminal-final`
and `target/backend-hardening-tuwunel`; command logs are under
`target/backend-hardening-baseline`.

The startup follow-up is implemented in `ab03fb9`, with 17 additional regressions.
Validation passed 623 workspace unit/helper tests, all 33 applicable terminal
cases against the rebuilt debug binary, the real Tuwunel SDK scenario, strict
workspace Clippy, pinned formatting, and the headless build check. Logs are under
`target/session-durability`; terminal and server artifacts are under
`target/session-durability-terminal` and `target/session-durability-tuwunel`.
The source was reviewed independently for callback, cancellation, profile-lock,
device-validation, and admission races. No SDK vendor patch or credential-file
format change was needed. Hosted CI and native Windows execution remain pending.

## Wave 0 Baselines and acceptance criteria

The coordinator establishes baseline behavior and measurements before structural
changes. Supporting measurement tasks may run independently once file ownership
is assigned.

Record idle CPU, snapshot construction time, shared-lock wait/hold time, startup
and reconnect latency, and memory growth during room switching and pagination.
Use repeatable small, medium, and large synthetic accounts with recorded room,
member, and event counts. Keep expensive stress scenarios separate from routine
CI checks. Set performance targets after collecting these measurements.

Record behavior for reconnects, delayed decryption, overlapping pagination,
threads, queued sends, and account shutdown. Establish these acceptance criteria:

- Clock skew does not change authoritative timeline ordering.
- Reconnect catches up without dropping or duplicating messages.
- Edits, redactions, local echoes, and delayed decryption update existing events
  consistently across rooms and threads.
- Hidden state events and thread receipts can advance read state correctly.
- Command queues, attachment preparation, and in-memory history have explicit
  bounds and usable overload behavior.
- Existing encryption, upload retry/cancel, account isolation, and shutdown
  guarantees remain covered by regressions.

Exit: baseline results, agreed contracts, and an explicit list of regression
scenarios are available for subsequent agents.

## Wave 1 Correctness and resource limits

| Agent and suggested branch | Ownership | Deliverable |
| --- | --- | --- |
| Notifications — `hardening/notifications` | `src/notifications.rs` and its tests | Structured user/room mentions and keywords; notifications still work when message previews are disabled. |
| Session lifecycle — `hardening/sessions` | Worker token-persistence and logout paths, plus their tests | Recover from broadcast lag, persist refreshed credentials reliably, and preserve refresh/logout/shutdown ordering. |
| Command limits — `hardening/command-limits` | Frontend command dispatcher and upload preparation, plus their tests | Bound active work and pending requests; coalesce disposable requests; limit attachment preparation memory. |

The coordinator owns shared test-runner changes if more than one agent needs
them. Disposable requests may be coalesced; user sends must retain explicit
completion, rejection, retry, or cancellation outcomes. Resource limits must not
restore the behavior where a rejected attachment blocks unrelated queued work.
Read requests are effects scoped to a room/thread, so a global latest-value slot
must not replace reads for other views. Preserve distinct accepted reads and keep
their scheduling fair alongside user commands.

Exit: focused regressions and the integrated validation checks pass. Reassess
Wave 2 scope against the baseline results.

### Startup session durability

The original startup gap allowed refreshed credentials to be discarded when
retried `whoami` or initial sync failed, or when the auth task was aborted.
The implementation now uses an app-owned
[session supervisor](../src/session_persistence.rs) with guarded SDK callbacks.
SDK encryption initialization is joined on success, error, cancellation, and
client handoff. Background sync, history, and queued sends wait for explicit chat
activation. Fresh sessions replace existing credentials only after server
identity and SDK crypto-store device validation; cleanup never revokes existing
or reused devices merely because a fresh attempt was cancelled.

Four auth/removal jobs may run concurrently. Their admission slots remain held
until issued work finishes, even after UI cancellation. Critical credential-repair
jobs have separate ownership and cannot be rejected by auth admission limits.

The supervisor is established after unlocking a restored session and before
authenticated restore/`whoami` requests. The pinned SDK invokes callbacks immediately
after installing refreshed tokens but only logs callback failures, so callbacks
need an independent retry owner. They also cannot recover a refresh response
discarded by aborting its HTTP future.

- UI cancellation stops further startup work and publication while issued
  requests settle within their request timeout. Normal app shutdown drains the
  supervisor before stopping Tokio.
- One account/device/generation gate serializes callbacks, worker checkpoints,
  retries, and credential deletion. Weak SDK callbacks avoid a client/controller
  ownership cycle and allow clean profiles to release their lock.
- Failed writes retain the latest serialized session in a buffer cleared on
  release. An app-owned retry task retains the actual profile lock and reports
  status transitions until the encrypted write or deletion succeeds.
- Persistence remains active while remote logout is pending. Confirmed logout
  terminalizes the generation before deletion; delayed callbacks cannot recreate
  credentials. Failed deletion retains a retry owner. A local cleanup retry does
  not repeat remote revocation, and failed remote logout preserves the session.

Regressions exercise real Matrix and OAuth SDK refresh APIs, a server-held Matrix
refresh response during cancellation, failed retried `whoami`/initial sync,
storage repair after owner release, real profile-lock retention, delayed callbacks
after logout, old generations, device mismatch, and saturated native sign-in and
removal controls. Existing worker commands route through the same controller.

### Active worker request ownership follow up

The startup guarantee does not cover every active-chat cancellation. Once chat
activates its worker, account switching or worker teardown still aborts existing
sync/load tasks. If one of those tasks is reading an in-flight refresh response,
its save callback may not have run yet. Keep this as a concrete lifecycle task:
give finite authenticated worker requests an owner that can settle/checkpoint
through cancellation, while stopping new requests and preserving prompt shutdown.
Test switching accounts and quitting while a server holds a rotated refresh
response. Do not present the startup supervisor as proof that these active-worker
paths are already safe.

## Wave 2 Timeline ownership and regressions

| Agent and suggested branch | Ownership | Deliverable |
| --- | --- | --- |
| Timeline implementation — `hardening/timeline` | `src/worker.rs`, room state in `src/base.rs`, and message state | One authoritative SDK event-cache update path, stable timeline ordering, and consistent edit/redaction/decryption/local-echo reconciliation. |
| Integration scenarios — `hardening/timeline-scenarios` | Rust integration fixtures and dedicated scenario files | Clock skew, reconnect gaps, pagination overlap, thread updates, hidden state events, and delayed keys exercised through agreed production interfaces. |
| SDK maintenance — `hardening/sdk-patches` | Vendored patch documentation and focused patch regression checks | Reproducible patch inventory/rebase checks and coverage for upload policy, progress, and encrypted-store guards. |

The timeline agent is the sole writer of shared production timeline state.
The scenario agent owns new fixture/scenario files; existing shared runner edits
go through the coordinator. Use synthetic servers for precise failure injection
and Tuwunel for scenarios that benefit from real-server behavior.

Study upstream's room/thread event-cache PRs, including their failure and lag
handling. An event-cache subscription alone does not resolve timestamp ordering:
the application must preserve the SDK's ordered updates. Explicitly account for
timeline resets, gaps, pagination, and local-echo replacement.

Snapshot restructuring waits until this wave's timeline contract settles.

Exit: the agreed timeline scenarios pass against the integrated implementation;
obsolete ingestion paths are removed after equivalent behavior is covered.
Existing SDK patch checks continue to pass without an unrelated SDK upgrade.

## Wave 3 Incremental projections and memory retention

| Agent and suggested branch | Ownership | Deliverable |
| --- | --- | --- |
| Projections — `hardening/projections` | Frontend snapshot construction and projection caches | Change-driven updates, cached room/member data, and less duplication of read-receipt details. |
| Retention — `hardening/retention` | Domain history retention and reload/pagination behavior | Explicit limits for inactive rooms and loaded history, with correct reloads and cleanup. |
| Performance — `hardening/performance` | Repeatable load fixtures, measurements, and comparisons | CPU, latency, lock contention, and memory compared with Wave 0 under the same workloads. |

Freeze the room-state interface before projection and retention work diverge.
The retention agent owns changes to shared room/message state; the projection
agent proposes needed changes through the coordinator. Ensure eviction handles
reply targets, thread roots, receipt anchors, pending sends, and reconciliation
indexes without losing durable state. Keep SDK disk-cache policy distinct from
the custom in-memory history policy.

Exit: regression coverage passes, memory behavior is bounded under the agreed
workloads, and measurements demonstrate whether the changes meet the targets
established after Wave 0.

## Wave 4 Core boundaries trust UX and portability

| Agent and suggested branch | Ownership | Deliverable |
| --- | --- | --- |
| Core boundary — `hardening/core` | Backend library boundary and test-facing contracts | Gradually move domain commands/events outside the frontend, isolate OpenTUI publishing, and replace tests that path-include production source with a reusable library surface. |
| Trust and accounts — `hardening/trust-ux` | Identity/session/permission presentation and focused tests | Identity-reset notices, actionable expired-session states, and clear read-only room behavior while retaining SDK trust enforcement. |
| Platforms — `hardening/platforms` | Native platform fixtures and build validation | Native Windows/Linux credential and terminal checks, media lifecycle checks, and headless build validation. |

Agree on the extraction interface before starting consumers. The core agent owns
module declarations and Cargo changes; the other agents coordinate dependency
and import changes through that owner. Keep the extraction incremental so each
commit builds and preserves behavior.

Native platform testing may start earlier when a host is available, provided it
does not compete for files owned by an active wave. Report native execution,
cross-compilation, and unavailable checks separately. Local work can continue
while hosted CI is unavailable.

Exit: the backend has a reusable test surface, trust/account transitions have
regression coverage, and platform results identify which native behaviors were
actually exercised.

## Integration checks for every wave

Each agent hands off a focused diff, acceptance results, commands run, and any
remaining risks. The coordinator reviews it, integrates branches sequentially,
and runs the checks appropriate to the combined change:

- Workspace unit/helper tests and focused vendor tests when SDK patches or stores
  are involved.
- Terminal smoke tests against the freshly built binary, plus relevant real-server
  and native-credential scenarios.
- Pinned formatting and strict Clippy checks, using the commands in
  [CONTRIBUTING.md](../CONTRIBUTING.md#tests).
- Regression scenarios from earlier waves when their production paths change.

Register new ignored terminal scenarios in `tests/terminal-harness/cases.json`.
Use isolated synthetic accounts and disposable servers, never personal profiles
or credentials. Keep failure artifacts sanitized and ensure cleanup completes.
Do not mark a wave complete based solely on an agent's report or compilation.

## Upstream references and follow up

| Reference | Relevance |
| --- | --- |
| [Notification fix 867](https://github.com/ulyssa/iamb/pull/867) | Merged after the fork; structured mentions, keywords, and notifications with message previews disabled. |
| [Event-cache tracking 857](https://github.com/ulyssa/iamb/issues/857), [room PR 871](https://github.com/ulyssa/iamb/pull/871), [thread PR 858](https://github.com/ulyssa/iamb/pull/858) | Upstream's proposed unified timeline update paths; both PRs were open at review time. |
| [Ordering 421](https://github.com/ulyssa/iamb/issues/421) | Timestamp ordering under homeserver clock skew. |
| [Unread state 799](https://github.com/ulyssa/iamb/issues/799), [851](https://github.com/ulyssa/iamb/issues/851) | State-event and thread receipt regression scenarios; some upstream improvements are already included. |
| [Sleep and reconnect 624](https://github.com/ulyssa/iamb/issues/624) | Catch-up and reconnect testing; ode reproduction remains to be established. |
| [Identity resets 868](https://github.com/ulyssa/iamb/issues/868) | Proactive trust-state UX. |
| [Memory profiling 414](https://github.com/ulyssa/iamb/issues/414) | Room-refresh allocation concerns; upstream's image-preview diagnosis concerns a replaced implementation. |
| [Read-only room issue 265](https://github.com/ulyssa/iamb/issues/265), [PR 806](https://github.com/ulyssa/iamb/pull/806) | Permission-aware composer behavior. |
| [Send-queue panic 783](https://github.com/ulyssa/iamb/issues/783) | Ode's exclusive profile lock prevents the reported two-process reproduction; the underlying SDK race is not established as fixed. |

Keep cache encryption policy as a separate decision. Document the current boundary
between encrypted credentials/private crypto records and unencrypted caches now;
scope any change to cache protection separately. Reassess additional backlog
features after the correctness and scaling work is measured and integrated.
