---
kind: results
status: historical
---

# Backend hardening: plan and execution history

This is the completed-wave record. The active
[maintenance and platform queue](../../planning/maintenance.md) owns unresolved
work; checklists below preserve their original checkpoints.

Status (reviewed 2026-11-24): **Waves 0–8, including Wave 1.5, are implemented
locally; personal cache cutover and converter-free macOS rollout are verified.**
The [Waves 5–8 record](#waves-5-onward) and
[remaining validation/maintenance](#remaining-validation-and-maintenance) contain
the later execution evidence and unresolved limits. Post-removal native Tuwunel
and Linux40 runtime checks pass; standalone Linux store/unit profiles remain
unverified. Windows execution is a configured CI check, not a local result.

Earlier sections retain their original wave checkpoints and planning instructions;
they are not active assignments. Wave 3's steady-idle CPU target miss remains in
[the performance report](../performance/wave3-performance.md), and the
[platform record](wave4-platform-validation.md) distinguishes measured scope.
An independent review of all waves and its corrective follow-ups are recorded in
[the review record](../reviews/hardening-review.md).
Original measurements, limits, and acceptance
criteria are in [the baseline record](../performance/backend-hardening-baseline.md).

Date: 2026-11-22.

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
| History loading can loop indefinitely on empty pages with a repeated continuation token | Inherited; `run_backwards_until` call is present at fork point `1166654` | Replace the unbounded helper with owned page requests, cancellation checks between pages, and a per-pass budget without inventing end-of-history. |
| Shared mutable store and periodic room refresh | Inherited | Measure contention and allocation costs; narrow shared state and update only changed projections. |
| Multiple timeline ingestion paths | Mixed | Replace the inherited sync/cache split and ode's added reconciliation scan with one authoritative timeline update path. |
| Full snapshot reconstruction every 300 ms and repeated member/reader cloning | New ode debt | Introduce change notifications and cached projections. |
| Unrestricted command task spawning | New ode debt | Bound concurrency and queued work; coalesce disposable requests. |
| Full-file upload buffering | Inherited technique with increased exposure through ode concurrency | Bound attachment preparation and memory use while preserving send-queue behavior. |
| Custom scrollback without an explicit memory eviction policy | Inherited structure retained in ode | Bound inactive-room and history memory without breaking reload or pagination. |
| Vendored SDK behavior changes | New ode responsibility | Make patch review, rebasing, and regression checks reproducible. |
| State, event, and media caches opened without encryption | Inherited policy retained in ode | Document the privacy boundary; treat changes to cache encryption as a separate product decision. |
| Config mixes frontend account metadata, remembered selection, SDK representations, and inconsistent loading/override behavior | Mixed; confirmed by the post-Wave 1 config/CLI audit | Execute Wave 1.5 before further backend refactoring; establish one public schema and explicit config/state ownership. |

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
  [CONTRIBUTING.md](../../../CONTRIBUTING.md#tests).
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
Windows validation were not run. That initial validation preceded the push of the integrated Wave 1 work. Native test artifacts are under `target/backend-hardening-terminal-final`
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
[session supervisor](../../../src/session_persistence.rs) with guarded SDK callbacks.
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

Status: Implemented and validated locally; the original follow-up scope and its
implementation record are below.

The startup guarantee did not cover active-chat cancellation. The inherited
worker teardown aborted existing sync/load tasks when switching accounts. If one of those tasks is reading an in-flight refresh response,
its save callback may not have run yet. The follow-up contract was:
give finite authenticated worker requests an owner that can settle/checkpoint
through cancellation, while stopping new requests and preserving prompt shutdown.
Test switching accounts and quitting while a server holds a rotated refresh
response. Do not present the startup supervisor as proof that these active-worker
paths are already safe.


This execution slice used these worktrees from `4f433a9`:

| Branch | Worktree | Ownership |
| --- | --- | --- |
| `hardening/active-worker` | `ode-active-worker` | Worker cancellation and task ownership, persistence handoff, dedicated lifecycle regressions, and the minimal SDK send-queue quiescence API required to retain in-flight request ownership. |
| `hardening/scale-baselines` | `ode-scale-baselines` | Opt-in production snapshot, lock contention, and room/history growth fixtures in `backend_baseline.rs`. |
| `hardening/live-baselines` | `ode-live-baselines` | Opt-in isolated live-terminal CPU/RSS, startup/reconnect, and navigation/media measurements; additive fixture controls and a separate baseline inventory. |

The coordinator owns integration, SDK contract review, serial Cargo execution,
quiet-host measurement runs, result interpretation, and the final plan/baseline
records. No measurements run while compilation or other stress fixtures run.
The lifecycle patch must disable send-queue admission before waiting for existing
finite operations; disabling a queue flag alone is not proof that its currently
issued HTTP future has finished. Retain the client/profile lease through
quiescence and credential checkpointing. This is a narrowly scoped SDK patch,
not an SDK version upgrade.

### Active-worker implementation and validation record

Integrated worker changes start at `1d905f1`, with cancellation-safe supervisor
ownership in `fd67e02`, retryable logout cleanup in `4b49821`, and bounded
pagination in `757a5a9`. Native Matrix refresh now detaches an admitted exchange,
matching OAuth's existing behavior, and a shared retirement seal prevents later
Matrix/OAuth rotations. Both queued and uncontended post-seal refresh paths are
covered. The minimal SDK queue-drain API disables admission before waiting for
issued operations and durable results. The app retains its profile lease until
worker loops, queued operations, SDK initialization, refresh processing, and final
checkpoint finish. Cancelling a drain wait preserves its task handles for retry.

Terminal testing exposed an inherited `run_backwards_until` loop that could keep
requesting empty pages indefinitely. Loading now owns one SDK page request at a
time, checks stop between pages, and caps a pass at sixteen batches. Hitting that
budget does not falsely mark end-of-history. Successful remote logout leaves the
command worker available for a failed-local-deletion retry and does not revoke a
second time; failed remote logout keeps the account active.

Local validation passed 674 workspace unit/helper tests, all 33 applicable
terminal scenarios across the full run and the focused graceful-upload restart
rerun, the real Tuwunel SDK scenario, strict workspace Clippy, pinned formatting,
and a headless compile. Both debug and release executables were rebuilt. The SDK
patch inventory was regenerated and successfully applied to published 0.19.1 in a
disposable directory. Hosted CI and native Windows/Linux execution were not run.
Logs are `target/worker-hardening-*.log`; the real-server artifacts are under
`target/test-artifacts/ode-tuwunel-91483-6d6b9ad43209a3f6`.

Three opt-in scale fixtures passed in both debug and optimized profiles; the
signed-in process baseline passed in both builds with isolated synthetic accounts.
The [baseline record](../performance/backend-hardening-baseline.md#integrated-worker-and-scale-baseline-completion)
and [raw measurements](../baselines/2026-11-21-worker-hardening.json) include exact
workloads, limitations, source/build identities, performance budgets, and evidence
for the planned projection/retention work. The temporary worktrees were removed;
their branches retain the original agent commits. Changes are committed locally.

Graceful retirement deliberately settles issued operations. A normal 30-second
sync long-poll or a longer SDK media timeout can delay final exit or temporarily
keep an old profile busy during immediate switch-back. The terminal is restored
while final requests finish. Faster cancellation after sealing refresh admission
is a separate UX follow-up; do not claim a fixed one-request timeout or instant
account reacquisition.

Wave 0 and the targeted active-worker follow-up are complete within the recorded
fixture scope. Wave 2 retains three tracks: authoritative timeline implementation,
independent protocol regressions, and SDK patch maintenance. Allocation profiling
of the retained RSS increase and real large-account contention extend the Wave 3
performance track; structural retention and synthetic measurements do not prove
live heap ownership. No SDK version upgrade or cache-encryption policy change is
part of this slice.

## Wave 1.5 Configuration and CLI cleanup

Status: Complete; implemented and validated locally before Wave 2.
This is a deliberate breaking cleanup. Do not implement migrations, legacy schema readers, deprecated
aliases, dual writes, or compatibility fallbacks. Remove the old contracts from
code, examples, documentation, and fixtures together. Existing configuration that
uses removed keys should receive an actionable validation error, not be silently
accepted. Do not rewrite personal configuration or touch credentials as part of
development or validation.

### Configuration and state contracts

- Remove `[opentui]` and its special parsing/writing paths. Rendering libraries
  must not appear in the public configuration schema. Keep one authoritative
  top-level `default_profile`.
- Separate configured preferences from remembered account state. Startup
  selection precedence is explicit `--profile`, configured `default_profile`,
  remembered last-used account, then the account picker. An explicitly selected
  or configured nonexistent profile must produce a clear error. Stale remembered
  selection may fall back to the picker. Connecting, restoring, or switching
  accounts must not rewrite `default_profile`.
- Store last-used selection and account-removal masks in a separate app-owned,
  non-secret state file with atomic writes. Preserve masking of accounts inherited
  from lower-priority config layers. Define its path and isolation rules before
  implementation branches diverge; explicit config scopes and disposable tests
  must not modify normal account state. Public profile identity metadata remains
  distinct from encrypted credentials; account creation, logout, removal, and
  profile-lock guarantees must continue to work.
- Reject unknown or retired fields with the source path and field location.
  Propagate missing/unreadable/malformed includes and expansion failures to a
  visible startup error before authentication. Keep the documented configuration
  layer and include ordering, with one-level includes and explicit diagnostics
  for unsupported nesting. Use one typed loading path for both supported TOML
  and JSON configuration formats.
- Merge notification overrides per property so setting `show_message` does not
  reset inherited `enabled` or delivery settings. Preserve map merging for users
  and rooms. Keep proxy configuration an atomic replacement so credentials and
  headers cannot be inherited from a different proxy definition.
- Introduce an ode-owned media-cache policy with readable size/duration values.
  Omitted properties inherit ode's documented defaults; translate to Matrix SDK
  policy internally. Keep disk media retention separate from Wave 3's in-memory
  history retention. Remove direct exposure of SDK serialization fields.
- Rename `sync_delay_ms` to `sync_retry_delay_ms` and document that it controls
  retry after the sync loop exits, without changing healthy sync behavior.
- Make logging application-wide rather than profile-specific, matching the
  process-wide logger. Use a top-level `[logging]` table and reject profile-level
  logging settings. Resolve relative directory values against their declaring
  config file, including includes. Loading, validation, and inspection must not
  create cache/data/log/download directories; runtime services create them when
  needed.

### CLI contract

- Make `-C/--config-directory DIRECTORY` use that exact directory, without
  appending `ode`, and bypass normal discovery. Add `--config FILE` for an exact
  supported config file, mutually exclusive with `--config-directory`. Keep normal
  XDG/platform discovery when neither is supplied. Update test-driver arguments
  and isolation assumptions with the new behavior.
- Validate positional `matrix:` and `https://matrix.to` links before launching
  the TUI. Invalid input must return a helpful nonzero error rather than being
  ignored. Preserve existing valid-link behavior without expanding URI feature
  scope in this wave.
- Explain `--profile` and `--completions` in help, use consistent account/profile
  terminology, and reject incompatible action modes. Retain useful `--demo`,
  `--login`, profile selection, and completion generation behavior.
- Add `ode config path`, `ode config check`, and `ode config show --sources`.
  Inspection reports discovery order, effective configuration, and field origins
  without authentication, opening credential stores, or creating directories.
  Redact sensitive settings, including proxy authentication and secret-bearing
  headers/URLs. Invalid configuration must be diagnosed consistently by startup
  and these commands.

### Worktree split and integration order

The coordinator first freezes the public schema, selection precedence, state
location/isolation, provenance model, and loader/CLI interfaces. Start worktrees
from that shared contract commit; do not have multiple agents rewrite the loader.

| Agent and suggested branch | Ownership | Deliverable |
| --- | --- | --- |
| Config schema and loader — `cleanup/config` | `src/config/`, typed loading/merging, diagnostics and provenance, focused unit tests | Strict public schema, include errors, notification inheritance, cache policy, global logging, and pure path resolution. |
| Account state — `cleanup/account-state` | `src/frontend/accounts.rs`, account-selection/persistence callers, dedicated account tests | Remove frontend config namespace and duplicate defaults; persist remembered state separately; preserve account identity and removal semantics. |
| CLI and inspection — `cleanup/cli` | `src/main.rs`, a dedicated CLI module, config inspection/help/completions, dedicated CLI tests | Exact config path options, typed URI validation, action-mode checks, and redacted config inspection through the agreed loader API. |

The config agent owns edits to the existing CLI declaration in `src/config/mod.rs`
until extraction to the dedicated CLI module; the coordinator sequences that
handoff before the CLI agent edits it. Logging initialization and shared module
declarations also go through the coordinator. Documentation, example configs,
existing harness/runner argument changes, and integrated terminal validation are
coordinator-owned. Serialize actual Cargo runs when sharing build artifacts.

Integrate schema/loader first, account state second, and CLI/inspection third.
Update documentation, examples, and existing fixtures with the final contract;
remove tests that only preserve retired config compatibility rather than adding
a legacy mode. Do not broaden this wave into an SDK upgrade, credential-format
change, appearance redesign, or lifecycle/timeline refactor.

### Execution contracts (2026-11-21)

- CLI types live in `src/cli.rs`; configuration owns loading and validation,
  independently of frontend account discovery. `Ode` has `config_directory`,
  `config_file`, and optional `config` inspection subcommands.
- `config::ConfigLocation::from_cli(&Ode) -> Result<Self, String>` resolves the
  scope. `load() -> Result<LoadedConfig, String>` is shared by startup and CLI;
  `write_path() -> PathBuf`, `state_path() -> PathBuf`, and
  `paths() -> Vec<PathBuf>` expose persistence/discovery locations without writes.
  Keep `from_bases(explicit_directory, xdg, native)` available for deterministic
  cross-platform tests. Exact-file selection is handled by `from_cli`.
- `LoadedConfig` exposes `config: OdeConfig`, `sources: Vec<PathBuf>`, and
  `origins: BTreeMap<String, PathBuf>` (winning configured leaf paths, including
  profiles and includes). CLI inspection supplies effective defaults, marks
  default-origin values, and redacts sensitive values before output.
- Normal account state lives at the platform local-data root under
  `ode/account-state.json`. Explicit `--config` or `-C` scopes instead use
  `account-state.json` beside that scope's config file. Loading is read-only;
  missing state is empty, malformed state is a visible error, and writes are
  atomic. The state contains only remembered selection and removed profile names.
- `[logging]` uses `level`, `max_files`, and `directory`; runtime values are
  resolved from `OdeConfig` once before authentication, independently of profile
  directories; account settings do not carry a duplicate logger configuration.
  Keep the default level `off` and seven retained files. No `dirs.logs`,
  `settings.log_level`, or `settings.max_log_files` fields remain.
- `[settings.cache_policy]` keeps its table name with ode-owned fields
  `max_size`, `max_file_size`, `max_idle`, and `cleanup_interval`, using readable
  strings such as `400MiB`, `20MiB`, `60d`, and `1d`. Missing properties retain
  defaults; explicit `"unlimited"` for size/idle or `"disabled"` for cleanup is
  the opt-out. No SDK `secs`/`nanos` structures are accepted.
- The schema agent owns typed loader/schema and existing config tests. The
  account-state agent removes the old frontend `ConfigLocation` implementation
  and consumes the shared API. The CLI agent owns `src/cli.rs`, `src/main.rs`,
  and inspection tests, consuming `LoadedConfig` and public resolved settings.
  The coordinator owns frontend logging integration, worker setting renames,
  shared mock settings, docs, and terminal-harness updates.

### Acceptance and exit

- Focused regressions cover selection precedence and no default rewrites on
  restore/switch/`-P`; account removal across layers; isolated atomic state writes;
  unknown keys; source-aware include errors; per-property notification overrides;
  proxy replacement; cache defaults; logging scope; and relative paths.
- CLI checks exercise normal discovery, exact directory/file overrides, invalid
  URIs and mode combinations, useful help/completions, consistent inspection
  output, and sensitive-value redaction. Loading and inspection leave disposable
  filesystem fixtures unchanged and do not unlock credentials.
- Run workspace tests, formatting, strict Clippy, headless compilation, and the
  affected account/login/config terminal scenarios against the rebuilt binary.
  Exercise supported platform path rules in deterministic tests; distinguish
  native execution from cross-platform logic coverage. Use the existing local
  integration checks where production account/storage behavior changes; report
  hosted CI and unavailable native checks separately.
- Search production code, docs, examples, and fixtures for removed namespaces,
  keys, compatibility paths, and old `-C` assumptions. No migration or legacy
  acceptance machinery remains for these changes.

Exit: the documented schema, runtime behavior, CLI diagnostics, and tests agree,
and the integrated checks pass. The subsequent baseline and active-worker
follow-up record above now satisfies the remaining prerequisites for Wave 2.

### Implementation and validation record

The three worktree branches were integrated on `main`: schema/loader
(`d946a40`), account state (`6f0b451`), and CLI/inspection (`7b7b120`), followed
by focused integration and review fixes through `62e99b6`. The coordinator
updated runtime logging, worker settings, examples, manuals, and terminal fixtures.
Independent review added mask-first, retry-safe removals, identity-checked config
writes, empty-override provenance, normalized header origins, and sanitized
validation of proxy and homeserver URLs. No compatibility layer, schema migration,
credential-format change, or personal-account edit was introduced.

Local macOS validation passed 660 workspace unit/helper tests, all 33 applicable
terminal smoke scenarios against the rebuilt debug executable, the disposable
real Tuwunel SDK scenario, strict workspace Clippy, pinned formatting, and the
headless compile check. Direct executable checks validated both example configs,
exact config scopes, effective defaults, completion generation, invalid URI/mode
errors, and inspection without filesystem writes. The manuals pass structural
lint; local cross-reference lookup reports that ode's manuals are not installed.
Hosted CI and native Windows/Linux execution were not run.

Logs are under `target/config-cleanup-*.log`, terminal artifacts under
`target/config-cleanup-terminal`, and the Tuwunel run under
`target/test-artifacts/ode-tuwunel-80485-b162e5a444143e3b`. The three temporary
worktrees have been removed; their branches retain the agent commits for review.
The debug executable is `target/debug/ode`; this wave did not rebuild release.

The remaining Wave 0 and active-worker work was completed in the record above.
Next: Wave 2 timeline ownership and its independent regressions.

## Wave 2 Timeline ownership and regressions

Completed at production revision `70bc99f`; see the
[implementation, validation, and performance results](timeline-hardening-results.md).
Final validation passed 695 workspace tests, all 36 applicable terminal cases,
the real Tuwunel SDK scenario, encrypted-store guards, Clippy, formatting, and the
headless build. Debug/release measurements met the Wave 2 regression budgets.

The [timeline contract](../../architecture/timeline-contract.md) fixes identity, ordered cache update,
reset/lag recovery, pending-send, and receipt boundaries before implementation.
All three worktrees started at `5177996`: `ode-timeline` on
`hardening/timeline`, `ode-timeline-scenarios` on
`hardening/timeline-scenarios`, and `ode-sdk-patches` on
`hardening/sdk-patches`. The coordinator owns the contract, shared manifests,
scenario registration, CI wiring, integration, and final validation.
All three temporary worktrees were removed after integration and validation;
their local branches remain for reviewing the agent commits. Coordinator fixes
and the final measurements are committed on `main`.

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

The contract is now implemented. Ordinary appends use the new-event path; reset,
replacement, and removal batches use a prepared authoritative rebuild. At the
Wave 2 checkpoint, full rebuilds, all-room subscription retention, and periodic
projections remained Wave 3 performance work. The implementation record
below supersedes that checkpoint. Cold historical redactions without relation
evidence retain the documented classification limitation.

Exit: the agreed timeline scenarios pass against the integrated implementation;
obsolete ingestion paths are removed after equivalent behavior is covered.
Existing SDK patch checks continue to pass without an unrelated SDK upgrade.

## Wave 3 Incremental projections and memory retention

The [projection and retention contract](../../architecture/projection-retention-contract.md) defines
change publication, shared reader data, bounded history windows, SDK cache release,
and the agent ownership boundaries. All three worktrees started at `bc12a9b`:
`ode-projections` on `hardening/projections`, `ode-retention` on
`hardening/retention`, and `ode-performance` on `hardening/performance`.
The coordinator's observable-store contract is `a22d3e2`; agents integrate that
shared interface before their dependent changes. Memory profiling precedes final
history-limit defaults, and compilation pauses during profiling measurements.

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

### Wave 3 implementation and completion

Status: **Complete**, validated locally on macOS against production revision
`fe21288`. The final debug/release binaries include the cache-feedback fix and
cached reader sort keys. Later commits only document the results. The numeric
targets were measured rather than made into timing-sensitive CI assertions;
the steady-idle CPU target remains a documented miss.

The shared store now publishes a watch revision for mutable access after unlocking;
read-only access stays quiet. Snapshot construction follows those changes and an
explicit typing deadline, with cached retry when the UI mailbox is full. SDK room
metadata is observed independently. Unchanged sync/housekeeping work does not
require a full periodic snapshot. Room and member projections are cached, and
reader details share one backing pool per snapshot rather than one copy per
message. Reader sorting computes its lowercase/name-ID keys once per item.

Profiling found dynamic widget callbacks retaining their own card/action/badge
subtrees. Typed weak handles in the pinned OpenTUI Rust bindings remove those
cycles without changing the native library ABI. Empty visited-room/thread drafts
are no longer cached; actual text, reply/edit context, and pre-edit text remain.

The history policy defaults to 2000 events per materialized window and eight
materialized rooms, including the active room. The selected room/thread has a
bounded SDK-backed latest or historical window. Older/Newer/Latest transitions
use stable event anchors and generation checks; a failed request preserves the
installed view and observer. Raw boundaries keep windows containing only hidden
events navigable. The installed observer remains live until a replacement is
ready; superseded uncommitted generations cannot replace the current view.
Inactive domain payloads and unobserved SDK room/thread/focused caches are
released independently of durable history and disk-media policy. SDK chunk
rounding can retain up to 127 additional raw entries; projected windows stay
within their separate configured bound.

Pending sends and acknowledged local echoes retain explicit ownership until the
SDK confirms the durable remote event. One referenced thread root can accompany
a window. Evicted draft reply/edit targets reload through the SDK outside the UI
lock, retaining ownership, type, target-ID, and thread validation. Historical views
update focus markers but do not automatically mark an absent live tail read.
Known redacted relation identity survives encrypted SDK-cache reload without
retaining erased content; unknown cold redactions stay unknown.

Long-navigation profiling exposed a second feedback loop: announcing a reloaded,
unchanged durable room cache caused latest-event computation to reopen a cache
that retention had just released. The opt-in SDK path now separates cache
materialization from real timeline notifications. A regression registers actual
SDK latest-event listeners and checks that navigation and idle cleanup settle.
The final quiet profile verifies that the measured CPU escalation is resolved
under the same sixty-visit workload, both with and without native diagnostics.

Final validation passes: 761 workspace tests, all 37 routine terminal cases, the
real Tuwunel scenario including focused thread history, strict workspace Clippy,
formatting, the headless build, SDK-patch reproduction, and fresh debug/release
builds. The three optimized fixtures and all three live performance cases pass.
Ignored opt-in cases are recorded separately from the workspace test count.

Large snapshot construction falls from 11.340 to 1.765 ms median and writer wait
p95 from 16.856 to 2.428 ms. Medium/large construction, combined publication, and
writer-wait targets are met. Repeated navigation no longer shows linear occupied
allocation growth: warmed text/PNG malloc totals decrease from 28.4/31.5 to
25.6/27.3 MiB across the last thirty visits. The former 109% one-core CPU loop
does not recur. Steady post-activity CPU is 0.865%, above the 0.75% target; this
remaining target miss is explicit rather than treated as a passed threshold.
Restore and reconnect remain within their agreed budgets.

The [performance report](../performance/wave3-performance.md) and its raw datasets retain exact
source/build identities, workload proofs, all samples, and pre-fix evidence.
These are local macOS results; native Windows/Linux execution and hosted CI were
not rerun in this wave. At the Wave 3 handoff, Wave 4 had not begun.

## Wave 4 Core boundaries trust UX and portability

Execute this wave as independently validated slices rather than one final
integration. The [library boundary record](../../architecture/backend-library-boundaries.md)
documents the first slice and the remaining extraction interfaces.

| Slice | Scope | Status |
| --- | --- | --- |
| 4A.1 | Shared native-credential and Matrix-store production libraries; remove external source inclusion and shadow settings from tests. | Complete; production `e1571e9`, workspace/terminal/real-server and isolated Linux credential checks pass. |
| 4A.2 | Move commands/events and backend operations outside the frontend behind a bounded publishing interface. | Complete; production `406c6e9`, 767 workspace tests, 37 terminal scenarios, Tuwunel, strict Clippy/formatting, and headless checks validated. |
| 4B | Trust and account UX with focused regression coverage. | Complete; cache-only identity/permission observations, explicit expired-session reauthentication, and draft preservation. Integrated validation: 780 workspace tests, 39 macOS terminal cases, and real Tuwunel. |
| 4C | Native platform validation and portability fixes. | Complete within available hosts; 38 Linux terminal cases, native credential-provider checks, actual termios restoration, app/headless builds, and runner safety checks pass. Windows native execution is pending CI; Windows PTY ownership remains unsupported. |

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

## Waves 5 onward

Status: **Waves 5–8 implemented; personal cache cutover and converter-free macOS
rollout verified. Post-removal native Tuwunel and Linux40 runtime pass;
standalone Linux store/unit profiles remain unverified.** This sequence addresses the
remaining [review debt](../reviews/hardening-review.md#other-remaining-work). Each wave has
its own integration and stop point. Windows validation and dependency maintenance
are parallel lanes; a blocked Windows runner does not prevent the independent
receipt, retirement, or measurement work.

### Wave 5 Bounded receipt delivery

Status: complete on 2026-11-22. Scope covers backend read admission through
`Requester::send_receipt` to the worker's network delivery and deduplication maps.
Bounding only the frontend queue would leave the inherited worker queue exposed.

1. Freeze the admission/coalescing contract and internal memory budgets. Keys are
   account/room/thread/receipt type; newer accepted updates may supersede older
   updates for the same key. Preserve the existing authoritative ordering rules;
   timestamps and opaque event IDs are not a substitute for timeline order.
2. Replace the unbounded channel with bounded admission and per-key coalescing
   that continues while HTTP is in flight. Saturation and closure need explicit
   outcomes and a bounded caller retry policy. Do not move the backlog into an
   unbounded map, waiter list, or spawned-task collection.
3. Bound successful-send deduplication separately from pending work. Evicting a
   successful deduplication entry may cause a harmless duplicate send; pending
   accepted reads must not disappear through eviction. Keep retry/backoff fair
   across keys and prevent an older completion from clearing a newer update.
4. Preserve private/public receipt separation, historical-view read behavior,
   per-key request ordering, and ownership of issued SDK requests during account
   retirement. Define retirement outcomes without adding a new durable outbox.

Worktree split after the coordinator freezes interfaces:

| Agent | Ownership |
| --- | --- |
| Delivery owner — `hardening/receipt-delivery` | New receipt coordinator, worker/requester integration, internal limits, owned request lifecycle. Sole writer for production `worker.rs` changes. |
| Admission owner — `hardening/receipt-admission` | Backend command admission and caller outcomes/retries, with focused UI regressions. No second buffering layer. |
| Validation owner — `hardening/receipt-regressions` | Synthetic held/failing HTTP fixtures and protocol/terminal regressions in separate test files. |

Exit: tests hold one receipt HTTP request while submitting at least 10,000
same-key updates and more distinct keys than capacity. All retained structures
stay within declared limits. Latest accepted targets arrive in the correct
room/thread/privacy scope, overload outcomes are explicit, and unrelated keys
make progress after failure/reconnect. Cancellation, account isolation, and the
existing receipt/history terminal cases pass against the integrated binary.

#### Wave 5 execution contract (2026-11-22)

Independent entry review confirmed the delivery seam and found that the existing
view-only read intent can acknowledge newer unseen messages after queueing. The
implementation therefore freezes both observation and delivery semantics:

- `Snapshot.read_target` carries the exact scoped visible local marker and last
  visible non-own remote event, excluding pending sends and an inserted thread
  root. `ReadObservation` adds a process-wide monotonic sequence assigned once at
  observation and retained on retries, including across UI rebuilds around a
  surviving account requester. `Intent::Read` carries that observation;
  processing must never resolve a newer tail. Snapshot equality includes its
  read target.
- `BackendEvent::ReadFinished` reports `Accepted`, `Full`, `Closed`, or `Stale`
  with the original observation. Backend processing stays inline/ordered. IDs
  and scope must still be retained and valid; unknown/evicted targets are stale.
  Known local read positions do not move backwards.
- Worker admission is synchronous and returns `Queued`, `Coalesced`, or
  `Duplicate` (already represented/superseded), or `Full`/`Closed`/`Obsolete`.
  Side effects follow admission. An own-only observation can update its captured local
  position while the worker is open without sending a receipt for an own event.
- Outstanding capacity is **256 distinct room/thread/privacy keys**, including
  the one globally in-flight key. Successful-send deduplication is capped at
  **512 keys**. Account-instance ownership supplies isolation. There is at most
  one ready/retry record per outstanding key and one immutable flight descriptor;
  no append-only scheduling records or per-update tasks/waiters are allowed.
- Observation sequence/order watermarks prevent stale retries from replacing
  newer work. Separate delivery generations protect completion races. Same-target
  duplicates do not force another HTTP operation; known older successful or
  in-flight duplicates cannot roll back a newer pending target. Opaque event IDs
  and sender timestamps are never sorted to infer read order.
- Eviction of successful-key ordering metadata advances a bounded scalar sequence
  floor. An unknown-key observation older than that floor is explicitly
  `Obsolete`/`Stale`, not accepted or reported as delivered. Retained pending work
  is not discarded by that floor. Retries retain their sequence; only a genuine
  new observation can establish a newer one. This prevents delayed old work from
  bypassing ordering merely because its deduplication key was evicted.
- Failed keys retain their two-second backoff when superseded. Ready unrelated
  keys bypass that delay; the scheduler rotates fairly. Shared admission can
  coalesce while the single issued SDK future is awaited. Wake registration and
  a consistent clock prevent missed wakes and nondeterministic backoff tests.
- UI retries use one current-visible observation slot and one cancellable timer
  (250 ms), active only after `Full`. The target must still match the focused,
  live, unobstructed current snapshot. `Closed` stops retries. Stale outcomes
  cannot revive old targets. Read rejection handling must not enqueue one deferred
  callback per failure.
- No rejected observation changes local read markers or dismisses notifications.
  An accepted delayed observation applies only its captured IDs. Main-conversation
  notifications are dismissed individually only when their known scoped position
  is covered by the captured observation. Unknown, newer, and unrelated thread
  notices survive, including events received before timeline projection.
- Actual retirement, receiver drop, and final session expiry seal admission and
  retire pending work with an explicit bounded disposition. Successful logout
  seals; failed remote logout keeps receipt delivery usable. Issued SDK work
  still settles under the existing credential/profile lease owner. No new durable
  receipt outbox or secret-storage surface is introduced.

The coordinator owns this contract and integration. The delivery owner writes
production `worker.rs` and proper fixture receiver lifetimes; the admission owner
writes base/backend/frontend changes. The entry reviewer provides independent
protocol regressions before reviewing the integrated implementation. Root owns
host Cargo; builds are scheduled explicitly rather than run concurrently in the
shared target directory. No personal account/profile is used for validation.

#### Wave 5 results and review

Completed source: **`752757864b16a906f7e5fc52c4e3f745bfdb72c2`**. Three isolated
worktrees owned delivery, admission/UI, and independent protocol regressions.
The coordinator froze the contract before implementation, integrated sequentially,
and owned host Cargo. No Matrix SDK/OpenTUI vendor or dependency changes were
needed.

The worker now retains at most 256 outstanding scoped keys, one issued request,
and 512 successful deduplication keys. Pending updates coalesce while HTTP is
held; supersession retains retry deadlines, unrelated keys progress fairly, and
old completions cannot consume newer work. Sequence watermarks and an eviction
floor reject observations whose ordering evidence has expired. The UI retains
one observation and at most one retry timer rather than allocating a callback for
every rejection. Accepted reads use exactly the observed snapshot boundary.

Independent contract, slice, and final integration review found and closed these
correctness gaps before release:

| Finding | Disposition and regression |
| --- | --- |
| A queued view-only read could acknowledge a newer unseen tail. | Captured scoped `ReadObservation`; backend delayed-boundary regression and real PTY private/public receipt writes (`6d68179`, `0b8fdb8`). |
| Rejected admission could mutate local markers or dismiss notifications; a notice arriving before projection lacked coverage evidence. | Admit before effects; retain notification event IDs and dismiss only known covered main-conversation notices (`6d68179`, `0f05a9b`). |
| Closing search or a modal could leave a cancelled read retry dormant. | Reobserve through actual close paths; UI regression requires no unrelated event or manual read call (`0f05a9b`). |
| A delayed old-room read could steal notification focus after selecting another room, including an empty/unhydrated room. | Selection establishes visibility before domain hydration; populated, empty, and absent-room cases (`2f68ce9`, `0bd6fb3`). |

Final independent re-review of `7527578` reports no unresolved confirmed P1/P2
findings across bounds, ordering, retry lifecycle, admission effects, sealing,
and refresh ownership. Static review does not replace the runtime evidence:

- **827 workspace tests pass**, zero failures, 58 intentionally ignored opt-in
  cases. Focused receipt validation passes 56 tests, including independent held
  HTTP, 10,000-update saturation, fair failure recovery, privacy/thread isolation,
  logout, expiry, and refresh-durability/profile-lease regressions.
- Strict workspace Clippy, formatting, headless and debug builds pass. Final logs:
  `target/wave5-workspace-complete.log`, `wave5-receipt-focused-final.log`,
  `wave5-clippy-final.log`, `wave5-headless.log`, and `wave5-debug-build.log`.
- **41/41 macOS terminal cases pass** (`target/wave5-terminal/`), including the
  new outgoing receipt scenario; every case exits 0 without leftover descendants.
- **40/40 Linux terminal cases pass**, with the same exit/descendant checks. The
  frozen-source build, headless build, and 36 driver tests also pass. Evidence:
  `target/wave5-linux-cpuset-{run.log,host.json,proofs.json}`. Actual Linux binary
  version is `7527578`; SHA-256 is
  `62eaf0f7b9357397ff2557dc4b3d2f826e961d5b27f17f96ee35c930d509c561`.
  Playback uses a private clocked PulseAudio null sink, not physical audio output.
- Real Tuwunel integration passes in **6.027 seconds**, with successful fixture
  cleanup (`target/wave5-tuwunel-retry/`). Only disposable synthetic accounts
  and profiles are used throughout validation.
- The stripped, ThinLTO release passes four focused terminal cases: outgoing
  receipts, live permission changes, expired-session reauthentication, and gallery
  rendering/cache (`target/wave5-release-terminal/`). It reports
  `ode 0.14.0-alpha.1 (7527578)` and occupies **53,202,240 bytes**. SHA-256:
  `52d31ce4515e606d439b2ed1c8beeb52f1b2d8033131702fb494b67cae1e82af`.
  Installed with `install -m 0755 target/release/ode ~/.bin/ode`; the installed
  checksum matches, and its outgoing-receipt terminal case passes independently
  (`target/wave5-installed-terminal/`). The running personal client was not restarted.

Retained failures are not counted as passes. The first workspace attempt reused
setup artifacts containing a removed worktree's `CARGO_MANIFEST_DIR`; a scoped
package clean/rebuild passes all 19 setup tests. The driver was rebuilt from the
main checkout before native validation. The first Linux attempt was stopped
after a Docker stall, and the first Tuwunel driver failed during cleanup despite
its SDK test passing. Owned containers were confirmed absent; no Docker VM or
unrelated container was restarted. The Linux retry used two eligible CPUs and
warm artifacts, so affinity alone is not established as the fix. Interrupted
logs and corrected runs remain separate. Native Windows remains unverified while
hosted jobs cannot start because of the GitHub account billing/spending limit.

Wave 5 closed at this checkpoint; these results do not cover later responsiveness
changes. Issued SDK requests still settled under their credential/profile lease
owner by design.

### Wave 6 Responsive account retirement

Status: complete on 2026-11-22; started from `c64bde2`.

Depends on Wave 5 because both touch worker request ownership. First reproduce
and measure account switching, immediate switch-back, quit, and sign-in-again
with held sync, media, and refresh responses.

- Separate idle waits, issued work that can refresh credentials, credential
  repair, and work proven safe to cancel. Establish the SDK cancellation contract
  before changing any abort behavior.
- Seal new request admission promptly. Shorten retirement only where issued
  refresh exchanges and durable credential checkpoints remain owned.
- Keep waiting/failure status visible. A storage failure may legitimately retain
  an account lease; a timeout must not falsely report that the account is free.
- Add or narrow an SDK cancellation seam only when the existing API cannot meet
  the contract, with patch reproduction and real refresh-response regressions.

Split into one lifecycle implementation owner, one independent held-request
regression owner, and a coordinator/reviewer. Avoid multiple writers to worker
and session persistence code.

Exit: recorded before/after retirement latency and a justified normal-case
budget, with successful rotated-token persistence, no premature lease release,
no orphaned tasks, and retryable dirty-storage recovery. Adverse storage/network
cases retain truthful status rather than an unconditional shutdown deadline.

#### Wave 6 execution contract

Entry review rejected cancelling all GET requests: SDK member and configuration
reads are prerequisites of admitted encrypted sends/uploads. Cancelling an entire
`sync_once` is also unsafe because it includes crypto sends and sync-response
store processing. The approved first slice is a typed sync cancellation API,
feature-gated with ode's SDK ownership support, selecting cancellation only
against the sync HTTP request. It returns a distinct cancelled outcome, rather
than manufacturing an expired-session or network error. The existing SDK API
retains its behavior.

- Actual `WorkerGuard` retirement seals receipts and signals both command and
  background stop synchronously. A currently issued command remains supervised.
- The cancellable sync HTTP await can be dropped during a long poll or its
  refreshed retry. Pre/post crypto work and entered response processing still
  settle; the whole worker/load/sync task is never aborted.
- Matrix/OAuth refresh exchanges already admitted by the SDK remain owned by
  its existing detached-refresh barrier. Final retirement disables producers,
  awaits owned sends/crypto, seals refresh admission, checkpoints credentials,
  and retains the account lease through any storage repair.
- Failed remote logout keeps the active account usable. Successful logout stops
  background work only after revocation succeeds or the session is already gone.
- Media read tasks already have cancellation at frontend/backend shutdown; test
  refresh-capable media against the account lease as well. Member/history loads
  and send preflights remain awaited unless separately proven safe to interrupt.
- A disposable held-sync baseline releases its response after 1.5 seconds; rerun
  the same measurement after integration. The normal held-sync retirement test
  must drain within one second while its HTTP gate stays closed. This is a CI
  regression budget, not a universal deadline for issued writes or credential
  repair. Guard drop itself must not wait on network.

One worktree owns worker/SDK implementation, one owns independent held-request
regressions, and one reviews the contract and final integrated code. The
coordinator owns registration, patch reproduction, documentation, host Cargo,
platform validation, and release. No personal profile or credentials are used.

#### Wave 6 results and review

Reviewed implementation/test source: **`54761216dbc4afbb523d6503d2b604ba31837603`**.
One lifecycle owner, one independent regression owner, and one contract/integration
reviewer worked in separate worktrees; the coordinator alone ran host Cargo.
Production changes are limited to `worker.rs` and the pinned SDK's client module.
No dependency version, configuration, layout, or shortcut changes were required.

The typed SDK seam interrupts the sync transport rather than dropping an entire
sync operation. Actual guard retirement also signals background stop immediately
while an inline command is still settling. Sends, preflight reads, crypto work,
accepted-response processing, refresh barriers, final credential checkpoints, and
storage repair retain their previous ownership. Failed logout remains usable.

The [controlled measurement](../baselines/2026-11-22-retirement.json) holds the same
sync response for 1.5 seconds. Worker drain fell from **1,582.012 ms to 10.142 ms**;
guard drop stayed about 0.03 ms. Profile reopening, including vault unlock/key
derivation, fell from 2,843.626 ms to 1,275.997 ms. These are individual local
lifecycle samples, not whole-UI latency guarantees or idle-CPU measurements.
The regression budget is one second for idle held-sync drain with no other
issued work; credential repair, writes, member/history reads, and entered crypto
processing deliberately have no unconditional shutdown deadline.

Review took place before implementation, before slice integration, and again on
the combined code. It rejected broad GET cancellation because encrypted sends
share member-loading preflights. Follow-up review added a held inline-logout test
for immediate background stop and explicit cleanup for the direct SDK fixture.
Final re-review of `cffa869` reports no unresolved confirmed P1/P2 findings;
`5476121` adds only the measurement record and historical documentation correction.

Nine independent regressions pass: held raw sync and immediate profile reopening,
late unauthorized response after retirement, admitted refresh ownership, cancelled
post-refresh sync retry, actual rotated-token write failure and repair across
cancelled drains, held authenticated media, media-triggered refresh durability,
entered sync-response processing, and held inline logout. The original eight
worker teardown tests also pass, retaining issued send/member/history refresh
behavior. The first new fixture compile used a private SDK getter; it was fixed
to assert the committed token through the existing public state store. No SDK
test-only accessor was introduced.

Validation against the frozen source:

- **836 workspace tests pass**, zero failures, 59 intentionally ignored opt-in
  cases. The nine new regressions and one ignored timing case are recorded in
  `target/wave6-retirement-focused-final.log`; the measurement runs are
  `target/wave6-retirement-{before,after}.log`.
- Strict workspace Clippy, formatting, debug build, and headless builds both with
  and without bundled SQLite pass (`target/wave6-{clippy,format,debug-build,headless,headless-bundled}.log`).
- Both SDK patches reproduce the complete pinned upstream trees byte for byte
  (`target/wave6-sdk-reproduction.log`). The SDK client patch was regenerated
  from the checksum-verified 0.19.1 archive; the feature/file inventory is unchanged.
- Real Tuwunel integration passes in **5.791 seconds**, including fixture cleanup
  (`target/wave6-tuwunel/`). This also exercises the ordinary SDK sync API.
- **41/41 macOS terminal scenarios pass**, with exit 0 and no leftover descendants
  (`target/wave6-terminal/`).
- **40/40 Linux terminal scenarios pass**, including account/trust, galleries,
  outgoing receipts, and native playback, with the same clean-exit/descendant
  checks. Headless/build verification and 36 driver tests pass. Actual Linux
  version is `5476121`; SHA-256 is
  `13a10b7ea4e998305ecd7ec1ad63e0578cb586707d69df5c1bf2fd0e72ee2d70`.
  Evidence: `target/wave6-linux-native-warm-{run.log,host.json,proofs.json,cleanup.json}`.
  Playback uses a private clocked PulseAudio null sink, not physical audio output.

Linux's passing run used verified warm artifacts. Two earlier cold attempts
became unresponsive to Docker control and were stopped only through their owned
containers (bind-source exit 137; native-source exit 143). Neither is counted as
a completed cold build. The retry's read-only Docker source volume was populated
from an exact Git archive of `5476121`; all 773 tracked regular files were checked.
Archive SHA-256:
`0e96713a6309efc6452baab172ca04a1cd298884fc307e5846800b5b3909bd2a`.
The successful run retained the two-CPU/six-GiB profile and requested
`CARGO_BUILD_PIPELINING=false`; no causal fix is established by the warm success.
The owned containers and temporary source volume are removed; archive/checksums,
interrupted logs, successful proofs, and existing build caches remain. No Docker
VM restart or unrelated-container action occurred. Cold local Docker compilation
responsiveness remains an infrastructure follow-up. Native Windows execution
remains unavailable while GitHub's billing/spending restriction prevents jobs
from starting.

The stripped, ThinLTO release passes five focused terminal cases: account
switch/logout, live permissions, expired-session reauthentication, galleries,
and outgoing receipts (`target/wave6-release-terminal/`). It reports
`ode 0.14.0-alpha.1 (5476121)`, occupies **53,218,928 bytes**, and has SHA-256
`a7ec0514d8393cd4bab9ff7026205ff11f0e15e57c9c3c90ea63d8ddb147757e`.
It was installed with `install -m 0755 target/release/ode ~/.bin/ode`, and the
installed checksum matches. Its account switch/logout terminal scenario also
passes with a clean exit and no leftover descendants
(`target/wave6-installed-terminal/`). The running personal client was not restarted.

At the Wave 6 checkpoint, Wave 7 had not begun.

### Wave 7 Measured idle-cost tuning

Status: complete on 2026-11-22. Started from `8dd6772`; the initial measured release is
`ode 0.14.0-alpha.1 (5476121)`, SHA-256
`a7ec0514d8393cd4bab9ff7026205ff11f0e15e57c9c3c90ea63d8ddb147757e`.

Run after lifecycle work settles. Rebaseline the current release on a quiet host
with the existing small/large and text/image scenarios. The 0.865% post-activity
sample belongs to Wave 3; it is not a measurement of the current implementation.

Investigate measured wakeups, timers, invalidations, and retry activity. Limit
each change to a demonstrated source of work and rerun its behavioral regressions.
Retain notification delivery, typing expiry, read receipts, reconnect latency,
and bounded history behavior.

Exit: a reproducible profile with exact source/binary identities and no concurrent
builds. Meet the existing 0.75% idle CPU target, or record the remaining dominant
cost and an explicit decision to stop tuning. If the new baseline already meets
the target, this wave closes with measurement evidence alone.

#### Wave 7 measurement contract

Entry review preserves the old ten-room live fixture for historical comparison,
including its 250 ms server sync delay and twelve-response warmup. The initial
release run passes startup/navigation/history/reconnect and observes 0.763% and
0.795% of one core in its thirty-second before/after windows, with 39 successful
sync responses and zero terminal output in each. These near-budget samples do
not establish a clean 0.75% pass; macOS CPU-clock centisecond precision alone is
about 0.033 percentage points over thirty seconds.

Four additive opt-in cases cover 10/100 rooms × text/PNG, 200 initial events and
ten member entries per room. The larger live account has 20,000 total initial
events and 1,000 membership entries across ten shared users. It is distinct from
the existing model benchmark's 500 rooms and 20,000 active-room events. Only ten
rooms are visited; no historical messages are requested by the new steady cases.
The old history/navigation workload remains a separate comparison.

Both before/after phases settle for thirty seconds plus twelve additional sync
replies, recording actual warmup time and response counts. Each phase then takes
three sequential thirty-second windows in the same process. These are repeated
windows, not independent process replicas. All settled windows must satisfy the
target to claim a clean pass; report every window and aggregate CPU-time/wall-time
as secondary context. Borderline results require confirmation or an explicit
recorded miss, rather than selecting only favorable medians.

Measure only the owned synthetic application's CPU/RSS, using
`100 × CPU seconds / elapsed wall seconds`. Validate finite/monotonic counters,
actual sync progress, room-marker paint, authenticated PNG downloads/paint, and
clean process/descendant cleanup. Zero terminal bytes do not establish zero
backend work. Four-second historical navigation checkpoints are diagnostic only.

Freeze application and harness identities/hashes before collection; compile all
tools first and run cases serially without other builds or stress jobs. Record
ordinary host background load, including Docker VM activity, rather than stopping
unrelated services. Native memory/stack probes stay outside baseline windows;
debug probe CPU is not release performance. A one-second stack sample establishes
path presence, not precise CPU attribution or absence of five/fifteen-second work.
No production change precedes evidence identifying its relevant cost and an
independent review of the behavioral invariants it must preserve.

Entry investigation found a P2 measurement-representativeness defect in the mock
server: `/keys/query` always returned an empty `device_keys` map even after a
successful device-key upload. The SDK marks users up to date from response user
keys, so its own user remained dirty and was queried again around later syncs.
The completed legacy release/probe results remain valid observations of that
legacy workload, not proof that this repeated work is required steady idle cost.
The first new steady-case attempt was deliberately interrupted and is not a pass.

The approved correction is opt-in coherent public device-key handling for the
four new steady cases only, preserving old scenario behavior. Retain bounded,
validated uploaded public device keys under their authenticated owner, answer
only requested users/devices (including empty maps for requested users without
devices), and preserve keys across one-time-key-only uploads. Reject malformed,
unauthorized, or over-capacity writes without mutation; do not store tokens,
private keys, or one-time-key request bodies in this map. Existing one-time-key
counts and the fixed sync cadence remain unchanged. Record per-window key-query
and key-upload request counts so quiet crypto behavior is established at runtime.
No application/SDK crypto change is justified by the mock's incomplete response.

#### Wave 7 implementation and results

The coherent fixture removes the artificial crypto-query loop: every settled
primary before/after window records zero key queries and uploads without
changing SDK crypto processing or the 250 ms server sync delay. The legacy
0.763%/0.795% observations describe the incomplete fixture and are not the
baseline used to attribute application savings.

The coherent release baseline still misses the target in nine of 24 windows
across the four shapes; all nine misses belong to the 100-room accounts. A separate ten-second debug probe identifies the
five-second room housekeeping path rebuilding SDK notification settings and
reading/deserializing push rules once per joined room. This is repeated
construction and temporary handler registration, not a handler leak. Samples
establish path presence; they do not assign a precise CPU share.

`f745bb5` introduces one lazy notification-settings reader per housekeeping pass.
It remains scoped to that pass/account, honors explicit room rules before any
encryption lookup, and preserves SDK defaults based on encryption and active
member count, including invited members. The cadence is unchanged. Seven tests
compare behavior against the real pinned SDK, including live push-rule changes,
unknown encryption state, non-joined rooms, distinct overrides and accounts.
`b97ba7f` fixes only those tests' reused synthetic sync tokens; the SDK correctly
discards a response with an already-applied token. All seven assertions pass.
No SDK, dependency, layout, or shortcut change is included.

The [before dataset](../baselines/2026-11-22-wave7-before.json) and
[after dataset](../baselines/2026-11-22-wave7-after.json) retain all 48 primary raw
windows, successful sync counts, CPU/RSS samples, workload proofs, source and
binary hashes. Both collections ran serially after builds/tests completed.
Ordinary applications and Docker remained active. Pre-collection host spot
checks show 80.42% idle before and 77.27% idle after; these are not whole-run
load guarantees. These are controlled synthetic local observations,
not guarantees for every homeserver or terminal.

| Account shape | Before range | After range | Before aggregate | After aggregate |
| --- | --- | --- | --- | --- |
| 10 rooms, text | 0.533–0.600% | 0.530–0.597% | 0.576% | 0.575% |
| 10 rooms, PNG | 0.564–0.633% | 0.562–0.595% | 0.597% | 0.568% |
| 100 rooms, text | 0.794–0.866% | 0.661–0.729% | 0.829% | 0.684% |
| 100 rooms, PNG | 0.697–0.860% | 0.629–0.696% | 0.763% | 0.663% |

Each range contains all six thirty-second windows for that shape. Aggregates
are total process CPU time divided by total wall time, secondary to the declared
per-window criterion. The observed aggregate reduction is 17.5% for 100-room
text and 13.2% for 100-room PNG; the small text workload is essentially unchanged.
All 24 primary after windows are below 0.75%, with 38–40 successful sync responses,
zero key queries/uploads, and zero terminal output per window. The large text
0.729%/0.727% windows are within a centisecond clock tick of the limit, so they
prompt the separate fresh-process confirmation and qualified disposition below.

Validation on frozen `b97ba7fc2d70095a2275e2ef0d29ada5cc79af2c`:

- 846 workspace passes, zero failures, 64 opt-in ignores; pinned formatting,
  strict all-target Clippy, bundled headless check, debug/release builds, and
  real Tuwunel integration pass.
- macOS full terminal run: 40/41 initially; the history-window case passes
  unchanged in both a direct isolated rerun and the normal driver rerun.
  The initial failure remains retained, rather than reclassified as a full clean run.
- Final Linux ARM64: 40/40, headless and 36 driver tests pass; every case exits
  cleanly with zero leftover descendants, and all owned containers are removed.
  The first Linux run was 39/40 with the same history case failing; the correctly
  identified final binary passes it unchanged. A source review finds a plausible
  startup-hydration/coordinate race in that test's first click, but the discarded
  original assertion prevents confirmation. Keep this as test-infrastructure debt.
- Five focused release scenarios pass: account switching/logout, permission
  changes, expired-session recovery, galleries/offline images, and outgoing receipts.
  `install -m 0755 target/release/ode ~/.bin/ode` installs the identical verified
  binary; its account-switch/logout smoke also passes.
- Independent contract, implementation, fixture-token and integration reviews
  find no unresolved confirmed P1/P2 issue. Final evidence review independently
  recomputes all 30 CPU deltas and approves the qualified budget disposition.

Release: `ode 0.14.0-alpha.1 (b97ba7f)`, 53,218,928 bytes, SHA-256
`898328e0a0577ecd36193cfc51920ba082db8ba4e5c4f8c042263603041a0fd0`.
Final Linux binary: version `b97ba7f`, SHA-256
`ba7f5f9338070b99aae0b02d168401c059ae83b8c7c5c6dd6dd3d1a7ed4d6225`.

The first Linux build again temporarily lost Docker control while compiling only
the application. Bounded owned-container stop/kill requests timed out; none
dispatched. Control recovered and the original process completed, with its
first-run failure retained. No VM or unrelated service was restarted. A cached
build-script output also retained the old version because `VERGEN_GIT_SHA` is
not watched. Toggling the already-watched `VERGEN_IDEMPOTENT` to the frozen SHA
forced a targeted app rebuild and verified the final identity without cleaning
SDK caches or editing source. Adding the missing metadata watch is a small
build-infrastructure follow-up; the workaround does not resolve Docker stalls.

Artifacts: `target/wave7-{workspace,clippy,headless,debug-build,tuwunel}.log`,
`target/wave7-terminal`, `target/wave7-history-{diagnostic,retry}*`,
`target/wave7-linux-corrected-*`, `target/wave7-release-terminal`,
`target/wave7-coherent-steady`, `target/wave7-large-probe`,
`target/wave7-steady-after`, and `target/wave7-steady-confirm`.

The same prebuilt 100-room text case then ran in a fresh process with six more
windows: **0.696, 0.661, 0.695, 0.729, 0.695, 0.698%**. All six confirm the
observed threshold and exit cleanly, with successful sync progress and zero
key queries/uploads or terminal output. The after dataset includes this separate
confirmation, rather than merging it into the original four-shape collection.

**Budget disposition:** all 24 primary observations and six fresh-process
confirmation observations are below 0.75%. Three near-boundary values (two
primary, one confirmation) still allow conservative upper bounds above the
target because the CPU clock reports centiseconds. This is a confirmed observed
pass, not an uncertainty-free guarantee or confidence interval. Stop this
narrow tuning wave here: the measured large-account reduction is useful, the
small text case is unchanged, and broader SDK crypto/invalidation changes are
not justified by these results. Remaining five-second tag reads and empty-sync
metadata projection are source-identified candidates, not measured exact shares
or authorization for another speculative optimization.

At the Wave 7 checkpoint, Wave 8 had not started.

### Wave 8 Cache privacy policy and conditional implementation

8A is a decision/design slice. Inventory cached state, events, thumbnails,
originals, temporary playback files, metadata, and logs; document what remains
readable with the vault locked. Check the pinned SDK's actual protection options
and identify what each option protects, including metadata and temporary files.

Choose the intended policy before 8B: retain/document the existing cache policy,
protect selected sensitive surfaces, or protect all supported cache surfaces.
Compare offline access, search, media performance, key ownership, disk cost, and
the handling of existing caches. Do not silently erase offline history or claim
that encrypted credentials also encrypt cached message contents.

8B implements only the selected policy, using existing account unlock/key
ownership. It requires tests for wrong keys, locked state, crash recovery,
temporary-file cleanup, account isolation, and offline restoration, plus measured
startup/media costs. No cache-format changes precede the policy/cutover decision.

#### Wave 8A results and policy gate

Completed source/design audit on `0551116`; no production or cache-format change,
profile/credential access, tests, release rebuild or installation. The
[cache privacy decision record](../../architecture/cache-privacy-policy.md) inventories durable and
temporary surfaces, actual SDK encryption coverage, key/lock lifetime, metadata,
exports, retention, preservation hazards and acceptance criteria.

Independent app-media and SDK-storage audits plus contract review found no
blocking architectural issue in the proposed staged approach. Review corrections
are incorporated: event caches contain decrypted history; state custom blobs
bypass SDK value encryption; queued sends and protected media are not disposable;
and key/format preflight must precede constructors that can migrate schemas.

Recommendation: use purpose-separated account keys for supported state/event/
media record encryption, preserve existing history/queues/media through an
explicit crash-safe staged conversion, and keep metadata, user exports and active
playback plaintext limitations explicit. SDK record encryption is not full-file
or whole-directory encryption. No performance gain is promised.

8A is complete. The user selected **all three stores with data preservation**
and later confirmed they are the sole user. Wave 8B implements that boundary;
there is no reset or credential/crypto import. After every retained profile is
converted and verified, immediately retire the one-time converter under the
[explicit removal plan](cache-converter-retirement.md).

#### Wave 8B implementation, validation and converter retirement

The selected implementation derives separate raw state/event/media keys from
the existing account SDK key. A pinned-schema converter writes fresh encrypted
DBs, preserving all records, queue ROWIDs/dependencies/failed-send state, protected
upload data and retention metadata. Strict read-only schema/key/record checks
precede SDK constructors. The Ode feature also encrypts state custom-value
payloads; generic feature-disabled SDK behavior remains unchanged.

Both canonical roots are locked. An authenticated manifest is the single
publication point across filesystems. Durable source fingerprints before/after
copy must match; SQLite SHM reader marks are distinguished from durable DB/WAL
bytes. Staging SDK opens validate typed metadata before publication. Verified
legacy cleanup is restartable, deletes sidecars first and omits temporary legacy
metadata from the finalized manifest. Account/version binding permits intact
relocation; missing/foreign generations never trigger an empty reset.

One owned blocking job holds the actual account guard through crypto opening,
conversion and SDK initialization even if its waiter is abandoned. Temp media
uses private account-scoped workspaces and cross-process leases; bounded same-
account cleanup only reclaims recognized abandoned files, preserving exports,
user-selected sources and live players. No in-session lock or new config switch
is introduced.

Independent state/event/media, temporary-file and root integration reviews
identified and corrected late source fingerprinting, partial-WAL cleanup,
cache-root alias locking, missing-vault evidence in the separate cache root,
early crypto/copy cancellation ownership, generated-column/FK checks, typed
media metadata validation and absolute-path-bound manifests. Targeted regressions
and re-review cover these; final platform/runtime/performance evidence follows.

Before converter retirement: 866 workspace tests pass (67 opt-in ignores), strict
Clippy, bundled headless/debug builds and SDK patch reproduction pass. The
available pinned SDK suite passes 291 tests, with two preexisting ignores.
Exactly two tests are explicitly excluded because their test-vector databases
are absent from the published crate: `test_open_test_vector_store` and
`test_open_test_vector_encrypted_store`. This is not a claim that the absent
fixtures passed.
Real Tuwunel integration also passes. On macOS, the initial terminal run passed
37 of 41 cases; four native-video workflows reached working playback but failed
a harness assertion that still searched the former flat temp-file layout. The
reviewed observer update at `92c346f` passed six helper unit tests and all seven
video/upload retests. Production code is unchanged from `8590662`.

The release at `92c346f` (54,494,000 bytes, SHA-256
`e81a045ef916d11b3b30462cc9a21701fd4b135242b46b3daf09c1bc2857a3fc`)
passes five focused account/permissions/gallery/receipt cases plus seven
video/upload cases. The user installed it, converted their sole retained profile
and confirmed rooms, history and media after a second restart. Metadata-only
inspection found the authenticated generation's commit file, both encrypted
roots, no preparation marker and no flat legacy databases. No automated test
used that personal profile, credentials or message contents.

The first Linux attempt was interrupted during compilation/control issues; the
single warm retry completed all 40 terminal cases with exit zero and no surviving
descendants, plus 18 store unit tests, one integration test, headless build and
36 process-driver tests. The actual executable stamp/hash was verified. Only
documentation changed during that run; executable inputs remained frozen. Owned
containers were confirmed absent before performance collection. This successful
run does not establish a fix for Docker-control transience or hosted CI billing.

The [full evidence](../baselines/2026-11-22-cache-encryption.json) preserves the
128 MiB optimized cache measurements and all six 100-room idle windows. Encrypted
reopen/authentication took about 245 ms and all media reads 222–237 ms, versus
61 ms plaintext reads; one-time conversion took 2.15 seconds and about twice
logical disk space. The new idle mean was 0.773% of one core versus prior0.684%;
five windows exceeded the former0.75% target. The workload passed, the CPU budget
**did not**. These SDK timings are not full application/vault-unlock startup
measurements; single-process sequential windows and counter resolution constrain
attribution. No more favorable repeat replaces the observed run.

With the personal gate satisfied, the converter is removed from source:
plaintext row import, fingerprinting, legacy-manifest fields, cleanup and retry
branches are gone. Fresh encrypted initialization, format/key/account validation,
missing-vault safeguards, owned staging and cross-build lock identity remain.
The root and SDK removals passed independent review; the focused production
store suite passes 16 unit tests plus one integration test. After removal, 873
workspace tests pass (65 opt-in ignores), strict Clippy/format and vendor patch
reproduction pass, and 295 available SDK tests pass with the same two explicit
missing-fixture exclusions. The replacement `303be28` release (SHA-256
`b160fe6c3131b6ef58dc324fd8de9f18b4dc01646ec0ca93b741fa2851afd38b`,
54,427,616 bytes) passes all 16 focused release cases and is installed at
`~/.bin/ode` through atomic replacement. After the user's app had exited, an
owned Rex launch opened the same encrypted profile's state/media stores and
exited zero; only process/filesystem metadata were inspected, not credentials or
message contents.

The first macOS retirement terminal run passed 40 of 41 cases. Recovery failed
while its captured field was still empty; the old test demanded a masked repaint
after 50 ms. A reviewed test-only change waits boundedly for the identical
masked-field condition, preserving transcript leak detection and both invalid
recovery/retry/skip/no-reset checks. All five account cases then pass on the same
`303be28` app, and all 16 release cases pass. The initial failure is retained; a
load-related timing explanation remains a hypothesis. Production inputs stayed
frozen; the harness hash/finalization delta is recorded separately.

The first post-removal Linux ARM64 normal attempt remains a **partial, capped
validation**, not a full pass. It built the app/SDK in 38 minutes 05 seconds,
verified actual `ode 0.14.0-alpha.1 (303be28)` (SHA-256
`b0772c7a758d7d320340b7a3d62223d9a7145e181f217f2f7fb15cf302efd4e7`),
and passed the bundled headless check in 29.37 seconds. Its fixed 40-minute cap
then exited 124 during the separate store-test SDK feature/profile rebuild.
Zero store, driver or terminal tests executed in that attempt; its logs and
owned cleanup remain recorded rather than relabeled as success.

After that cleanup, one prebuilt native macOS SDK Tuwunel retry passed in
6.632 seconds, with driver exit zero, private-profile cleanup and zero leftover
descendants. Exact retry-fixture absence was confirmed at 22:29:25 UTC. The
first failed-before-readiness/scenario attempt remains retained. No Cargo or
rebuild ran for the retry; it does not substitute for Linux Rust-client tests.

A separately authorized single 15-minute **runtime-only Linux lane passed all
40 terminal cases in 4 minutes 39.8 seconds**. It reused the already-built
`303be28` app and prebuilt driver; only SDK-independent harness compilation/
discovery was permitted. App version and the same `b0772c7a…` hash were verified
before and after; every case passed with exit zero, no stop and no leftover
descendants. All owned runtime/proof/hash helper containers and clients were
confirmed absent/finished at 22:41:22 UTC. This is current post-removal Linux40
coverage, separate from the earlier `92c346f` results. No app, SDK, store or
real-server build, personal-profile access, VM restart or unrelated-resource
action was performed in that follow-up.

**Standalone Linux 16 unit + 1 integration store tests and optional 36 driver-unit tests remain
unexecuted/unverified**: the first normal attempt reached its cap while
compiling that SDK variant, and the bounded runtime lane deliberately did not
repeat it. Production inputs stayed at `303be28`; the reviewed recovery-wait
harness is `bcc432c` with its exact helper hash, while subsequent commits only
finalize allowed documentation. Identities, all 40 case proofs and both attempts'
cleanup are retained under `target/wave8-retirement-linux-*`,
`target/wave8-retirement-linux-runtime-*`, `target/wave8-retirement-tuwunel-retry*`
and in the linked baseline record.

Windows native ACL and directory-durability validation remain unverified;
Unix directory fsync and writable file sync are implemented. Record encryption
still leaves the documented metadata/export/temp/memory boundaries.

### Remaining validation and maintenance

Historical queue snapshot; current ownership moved to the
[maintenance plan](../../planning/maintenance.md). Preserve these original
results and counts when recording later outcomes.

The converter removal and macOS rollout are complete. Current Linux terminal
coverage is **40/40 passed**, and the native Tuwunel retry passed; neither is an
outstanding item. Remaining work is:

- [ ] Run the standalone post-removal Linux store profile: 16 unit tests and
  one integration test. The previous attempt stopped during SDK compilation,
  before these tests ran. Optionally rerun the unchanged 36 driver-unit tests
  on Linux; current macOS results and prior Linux results remain separate.
- [ ] Run native Windows Credential Manager, workspace/build, headless, ACL and
  directory-durability validation when a suitable runner is available. Hosted
  Actions were last limited by account billing; do not treat configured jobs as
  completed execution.
- [ ] Implement and validate native Windows process/descendant ownership before
  enabling Windows PTY tests, as scoped in Windows P2 below.
- [ ] Optional performance follow-up: investigate the measured idle CPU increase
  on encrypted-cache build `92c346f` (mean 0.773% of one core; five of six windows
  above the earlier 0.75% target). Preserve the original measurements and privacy
  boundary; this is not remaining conversion code or a failed functional test.
- [ ] Resolve test/build infrastructure follow-ups: Docker-control transience,
  the missing Vergen watch for `VERGEN_GIT_SHA`, and better bounded sanitized
  diagnostics for future transient harness failures. See the
  [debt review](../reviews/hardening-review.md#other-remaining-work) for the recorded evidence.

Dependency patch maintenance remains ongoing; product feature gaps are listed
in the separate track below. No one-time conversion cleanup remains.

### Parallel platform and maintenance lanes

- **Windows P1:** once billing permits hosted execution or a native host is
  available, run the existing Credential Manager, workspace/build, and headless
  jobs. Capture actual results and fix native failures before claiming coverage.
- **Windows P2:** implement native process/descendant ownership and cleanup for
  the terminal driver. Cover normal exit, failure, timeout, interruption,
  detached descendants, and pipe owners before enabling Windows PTY CI. Then run
  account/storage and text UI cases first, followed by supported graphics/media
  cases; capability exclusions remain explicit.
- **Dependency maintenance:** keep a behavioral test attached to each Matrix SDK
  and OpenTUI patch. Reproduce changed vendor trees during integration. Review
  upgrades separately, and remove local patches only after equivalent upstream
  behavior and regressions are verified. No opportunistic SDK upgrade is bundled
  into the receipt or retirement refactor.

### Separate product track

Media-caption editing, per-item mixed-media gallery controls, and gallery sending
are independent feature slices. Implement and validate them separately from the
hardening waves, preserving the original typed media and parent Matrix event ID.
The current guards remain until safe editing and controls are implemented.

### Execution gates

Use a clean shared starting commit and one worktree per implementation task.
The coordinator owns shared APIs, integration, and Cargo scheduling. Each slice
gets focused tests and independent review before its combined validation; do not
wait for several waves to accumulate into one integration.

Review is an explicit deliverable, with a reviewer other than the implementation
author. Scale its scope to the change:

1. **Contract review before implementation** for credential/crypto boundaries,
   cancellation, queue admission, retention, and SDK patches. Check invariants,
   ownership, overload behavior, and the proposed failure scenarios first.
2. **Independent slice review before integration.** Inspect the diff, affected
   inherited paths, and tests for missing adversarial/concurrent cases. Findings
   include a concrete failure, severity, source location, and proposed regression;
   the reviewer reports coverage and remaining uncertainty even with no findings.
3. **Integration review after fixes and branch combination.** Re-review changed
   paths and interface assumptions, then run combined validation. A fix is not
   closed merely because its author says it is fixed or existing tests pass.

Security, data-loss, ownership, and credential-durability findings block release
until resolved. Other confirmed correctness findings are fixed or explicitly
accepted with rationale, an owner, and a follow-up; they are not silently treated
as complete. Record the reviewed revision, disposition, regression evidence, and
re-review outcome in the wave's results. Keep broad audits as occasional
cross-cutting checks, alongside these smaller reviews at every implementation
slice. Reviewers do not duplicate the coordinator's full build/test runs.

Run the workspace, relevant real-server/native credential checks, and affected
terminal scenarios. Changes to shared receipt/lifecycle paths also receive the
complete applicable macOS/Linux terminal inventory. Retain strict Clippy,
formatting, headless, and changed-dependency patch checks. Build release after
integration and smoke-test the changed flows against that binary.

Freeze source and record binary identity for platform runs. Serialize heavy
host/container compilation and quiet performance measurements; the Wave 4 Docker
stalls are evidence to avoid overlapping resource-heavy validation. Keep original
failures and corrected runs distinct. Report unavailable Windows execution as a
gap, not a pass.

## Integration checks for every wave

Each agent hands off a focused diff, acceptance results, commands run, and any
remaining risks. The coordinator reviews it, integrates branches sequentially,
and runs the checks appropriate to the combined change:

- Workspace unit/helper tests and focused vendor tests when SDK patches or stores
  are involved.
- Terminal smoke tests against the freshly built binary, plus relevant real-server
  and native-credential scenarios.
- Pinned formatting and strict Clippy checks, using the commands in
  [CONTRIBUTING.md](../../../CONTRIBUTING.md#tests).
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

The [Element X gallery rendering report](gallery-rendering-followup.md) records
the user's blank multi-image message symptom and the confirmed MSC4274 support
gap. Receiving image galleries is now implemented and validated with synthetic
MSC4274 events, including native pixels, keyboard viewing, parent-event actions,
and offline cache restoration. The user's original event has not been inspected.
Gallery sending and per-item non-image controls remain feature follow-ups.
