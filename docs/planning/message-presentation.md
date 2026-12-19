---
kind: plan
status: active
---

# Message presentation implementation plan

Status: **S0–S6 implemented and validated locally. S6 acceptance uses `b11d8f0`; S7 implementation and representative native acceptance are recorded for all three ARM64 VMs; strict A6 combinations remain open; the Mac recoverable-overload defect is corrected and measured.**
Date: 2026-11-22. Planning baseline: `b7e014c`.

This is the execution entry point for the [rendering audit](../history/audits/matrix-rendering-audit.md),
[event catalog](../architecture/matrix-event-catalog.json), and [progressive disclosure design](progressive-disclosure.md).
The audit preserves behavior at its stated baseline; the design describes intended interactions;
this plan defines ordered deliverables, worktree ownership, and completion checks.
The [execution record](../history/results/message-context-results.md) lists actual checks and results;
planning acceptance statements below are not themselves evidence of a pass.

## Milestones

1. **Message context:** Message inspector, safe reply previews, explicit original
   resolution and follow/back navigation, matching capabilities and received-event
   fixtures. Retain the current SDK, encrypted stores and timeline authority.
2. **Intentional presentation:** visible unsupported/invalid-content policies,
   formatting/spoilers, secondary-surface parity, complete gallery inspection,
   reaction details and accurate edit/thread summaries.
3. **Richer interactions:** independently scoped audio/voice, location and gallery
   non-image controls. Interactive polls, calls/live location, gallery sending and
   broader extensible-event semantics remain explicit feature backlog.

The first milestone does not require implementing the entire audit. Every
deferred type must keep an explicit documented disposition, and must not be
marked fully supported merely because it has a body fallback. New previews must
conceal known spoilers from milestone 1; this cannot wait for the rich renderer.

## Decisions to use when starting

These are initial implementation defaults, not measured performance results.

| Concern | Initial decision |
| --- | --- |
| Reply preview | One rendered row; sender and type-aware excerpt; cell-aware ellipsis; no ancestor quote recursion |
| Original resolution | Local cache first; network only after explicit Load/Inspect/Follow. Distinguish unloaded/loading/offline/inaccessible/unavailable/UTD/redacted/unsupported |
| Thread fallback | `m.thread` with `is_falling_back=true` is thread continuity, not an explicitly chosen ordinary quote. A nonfallback `in_reply_to` can be an explicit reply in a thread |
| Inspector | Body initially eight rendered rows with Expand; same content/actions in narrow dialog; use existing Readers 100-column threshold initially and verify short heights |
| Panel identity | Explicit Inspect fixes its target; selection/live messages do not retarget; conversation switch returns to Members |
| New keys | Message `i` Inspect, `o` Follow original, `b` Back; panel `b` changes panel page. Editable fields/viewers own their keys |
| Returning | Restore conversation/event/viewport while preserving the **current** per-conversation draft. Never restore an old copied draft over newer edits |
| Missing source/target | Retain current view and truthful unavailable state; restore focus by event identity, falling back to composer only if necessary |
| Preview work | Reuse owned backend admission; initial ceiling two concurrent resolutions and eight pending, duplicate requests coalesced; 15-second deadline |
| Preview retention | Account-scoped memory only; LRU ceiling 128 summaries and 512 KiB of summary text; each excerpt at most 2,048 UTF-8 bytes at character boundaries |
| Navigation history | At most 20 explicit reference jumps; ordinary scrolling adds none; account switch clears history |
| Spoiler baseline | Conceal the entire new excerpt when known spoiler metadata exists; unfamiliar/malformed rich content gets a conservative unavailable-preview label until safely classified |
| Later layout defaults | Three reaction chips plus `+N`; four inline gallery items and full ordered list in details; ordinary action strip Reply/React/More; failed queue Retry/Cancel/More |

Retained-excerpt limits are not streaming HTTP allocation guarantees. Use SDK
fetch/decryption and existing ownership/lease rules; do not add a plaintext disk
side cache. New resolution work must be cancellable and generation-scoped.
Pending-message inspection uses local transaction identity and follows its remote
echo; enable original navigation only when a valid reply relation is available.

## Parallel execution with Git worktrees

The branch names and bases below record the completed execution pattern, not an
active assignment to restart from `060b475`. S6 used frozen contract `0093d6b` and
closed on `b11d8f0`. S7 currently uses explicit backend, frontend and review file
ownership in the shared integration worktree; its common contract is frozen.

Use **one coordinator and three implementation lanes**. Parallelize backend,
frontend and fixture work after freezing a small common contract. Do not split
the inspector and timeline between workers that both edit `ui.rs`.

### W0: coordinator establishes the common base

1. Inspect the current tree and preserve unrelated work. The audit/design/catalog
   were checkpointed with the shared contract in `060b475`; future lanes must
   receive the reviewed checkpoint, not an uncommitted working-tree copy.
2. Define renderer-independent reply identity/kind/availability/summary and action
   capabilities in `src/backend/model.rs`; include snapshot equality, local-echo
   identity, typed resolve/focus requests/results and generation ownership.
3. Add module wiring and narrow placeholder interfaces needed to compile lane
   work independently. Agree raw fixtures, expected UI labels and scenario names.
   The contract must distinguish preview-only resolution from navigation.
4. Land the contract and a small disposition/capability baseline before branching.
   Do not refactor all storage or frontend state as part of this setup.

Contract changes thereafter go through the coordinator as a separate commit,
then into all affected lanes before dependent changes continue. Never compensate
for divergent contracts by duplicating types or production logic in tests.

### Exclusive file ownership

| Lane | Owns | Delivers / restrictions |
| --- | --- | --- |
| Backend | `src/backend/runtime.rs`, new backend reply/resolution modules, `src/worker.rs`, `src/base.rs`, `src/message/*`, `src/retention_worker.rs`, backend/model/SDK regressions outside shared model file | Dispositions/capabilities, safe cache-local summaries, explicit resolution, history focus, lifecycle invalidation. No frontend edits or independent contract changes |
| Frontend | `src/frontend/ui.rs`, `details_focus_ui.rs`, `read_receipts_ui.rs`, `message_interaction.rs`, `commands.rs`, new inspector/quote modules and frontend tests | Inspector, preview widgets, scoped keys/focus/resize, follow/back affordances. Test against synthetic frozen descriptors before backend is ready |
| Fixtures | New `tests/terminal-harness/tests/message_context.rs`, new fixture-support modules under `tests/terminal-harness/src/matrix/`, coverage mapping and reusable synthetic event data | Received reply/local/fetched/unavailable/thread/spoiler/redaction scenarios. No production-source edits or registry changes |
| Coordinator | `src/backend/model.rs`, existing module declarations, shared fixture root wiring, `tests/terminal-harness/cases.json`, `Cargo.toml`/`Cargo.lock`, audit/catalog/design/plan, integration branch | Contract, registrations, merge/review, final evidence. Dependency/vendor edits require an explicit justified integration change |

Existing shared helper files are coordinator-owned unless transferred explicitly
before editing. Modules introduced by a lane belong to that lane. If a worker
needs another lane's file, request the change through its owner; no overlapping
edits or opportunistic formatting. Coordinator integration fixes to lane-owned
files wait until that lane is idle or are handed back to the owner.

### Branches, handoffs and integration

Create an integration branch `codex/message-context` from the reviewed common
base, and three worktrees from that same commit:

| Branch | Worktree path |
| --- | --- |
| `codex/message-backend` | `../ode-worktrees/message-backend` |
| `codex/message-frontend` | `../ode-worktrees/message-frontend` |
| `codex/message-fixtures` | `../ode-worktrees/message-fixtures` |

Use `git worktree add -b BRANCH PATH COMMON_BASE` with the exact reviewed commit.
Do not start from three moving copies of `main`. Check for existing branches and
paths first; do not overwrite them. All three listed worktrees were created from `060b475` for this execution.
They use the existing native library and coordinated build cache.

First wave: backend implements local summaries while frontend implements inspector
and synthetic preview rendering; fixtures build the received-event scenarios.
Second wave: backend adds resolution/focus while frontend adds `o`/`b` and context
return; fixtures extend the same scenarios for network and failure transitions.

Each handoff contains a small coherent commit, API changes (ideally none), audit
IDs, exact focused checks and remaining limitations. Merge into integration in
this order: **contract → local backend + inspector → integrated local reply →
backend focus + frontend follow/back → registered PTY proofs → milestone checks**.
Backend/frontend commits within each pair may arrive independently. Refresh
remaining lanes from the integration checkpoint before the next wave; do not
rewrite another worker's branch or silently drop conflicting changes.

After milestone integration, review the audit evidence and start the next work
queue slice. Keep the integration branch and worktrees until their commits are
integrated and trees are clean. Do not delete unrelated or still-active worktrees.

### Build and test resource ownership

Worktrees isolate edits, not CPU, disk, Cargo artifacts or fixtures. Schedule
one heavy app/SDK build, full workspace test run, or Clippy run at a time. Use
the integration checkout as the default heavy-build lane. Per-worktree target
directories avoid Cargo-lock contention but duplicate large SDK/native artifacts;
allocate them deliberately rather than launching three cold builds by default.

Lane workers can write and inspect tests concurrently and run lightweight focused
checks when resources permit. Report the commit, target directory and actual test
binary identity; never use another lane's stale binary as proof of current source.
Serialize compiled-app terminal suites and real-server closure runs by default;
use fresh isolated fixtures and driver-owned cleanup. No performance measurements
while compilation or stress work is active. No personal profiles or keychains.

## Implementation queue and completion gates

| Slice | Work / source handoff | Completion evidence | Mapping |
| --- | --- | --- | --- |
| S0: W0 contracts and baseline | Coordinator contract; backend classification; fixtures for all room-message branches, handled/skipped message-like families, unknown/invalid policy and action capabilities | Executable disposition fixture registry keyed to audit IDs; repeatable catalog drift comparison; unclassified additions fail. Account/to-device entries remain boundary inventory, not chat-card tests | P01; C01–C22; R15; fixture A |
| S1: inspector | Frontend explicit Message state, parent/return target, `i`, menu/palette actions, close/reopen and narrow-dialog parity; retain the tested Readers adapter, with unified context-page refactoring deferred to S6 | Real widget tests for stable identity/focus, input/selection, filters/Escape, resizing, room/account change; registered PTY inspect/draft proof | P02/P05; L10; fixture I |
| S2: local reply context | Backend relation extraction and safe type-aware summaries; frontend one-row quote and inspector original. Include descriptor equality and updates on edit/decrypt/redact/local echo | Model + widget assertions for loaded text/media/nested/thread cases, every unavailable state and spoiler concealment. PTY proves a **received** quoted preview | R01/R03–R05/R08; F09; fixtures B–D |
| S3: resolve/follow/back | Backend owned cache-first explicit fetch/context focus; frontend `o`, quote activation, `b` and visible return control. Preserve current drafts, viewport/thread and failed-view state | Protocol tests for valid context/thread scope, offline/deadline/cancel and stale results after room/account changes; registered PTY pointer/keyboard follow/back; real-server probe for endpoint/token assumptions | R02/R06/R07; L02–L05; fixtures B–D |
| S4: visible policies | Backend+frontend unsupported/invalid labels and bounded details; capability-aligned actions. Hide/aggregate signalling intentionally; avoid blank custom messages | Unknown/malformed gallery/empty-body cases have explicit outcomes; no raw debug dump; state setting and receipt anchors preserved; test canonical redaction of State/UTD despite local no-ops | P03; C12/C17–C22; R15–R16 |
| S5: rich semantics | Backend explicit formatted representation; frontend sanitized terminal subset: emphasis/strike, paragraphs, code, lists/quotes, actual link destinations and spoiler Reveal | Plain bodies stay literal; malformed/deep/unknown formatting safe fallback; spoiler edit/redaction/reveal tested across quote/panel/timeline/copy/search/notifications; Unicode/narrow tests | P04; F01–F13; fixture E |
| S6: details/surface parity | Shared Reactions surface, full mixed-gallery list, metadata/edited status, meaningful notification summaries, truthful thread counts. Probe bundle-only relations before assumptions | Fixture G/H surface table and tests; all gallery entries keyboard-reachable; stale participant/media actions rejected; safe custom/gallery notification content | P05/P07; C11; R09/R12/R14; L06–L08 |
| S7: richer media | Separate audio/voice, location and gallery non-image changes; explicit external actions, no autoplay, bounded ownership and honest failure | Each feature has its own model/widget/registered PTY acceptance and supported-format/platform record | P06; C07/C09/C11; fixture F |
| S8: optional features | Separate scoped designs for poll vote/create/close, call history/calling, live location, broader extensible events, gallery composition and pinned-message UI | Feature-specific contracts and tests before claiming support; tested fallback can ship earlier | P08; remaining content gaps |

Milestone 1 closes after S0–S3 plus capability correctness and spoiler-safe excerpt
gates. Broad fallback rendering (S4), reaction-panel migration, rich formatting,
audio and interactive polls do not block that first release. Existing unsupported
behavior remains honestly classified until its slice lands.

### Required correctness details

- Raw fallback text is not authoritative original content. Strip protocol reply
  fallback only when the relation establishes its meaning; cover Text, Notice,
  custom/media, edited replies and both thread-fallback values.
- Unknown/invalid cards require a trustworthy minimal envelope and SDK position.
  Do not synthesize event IDs or dump malformed payloads. With no safe identity,
  use a bounded room notice/diagnostic rather than inserting an invented message.
- Fetch outside application store locks. Prepare context before replacing the
  view; identity/generation-check completion. Keep existing authenticated-work
  shutdown ownership, encrypted storage safeguards and cache limits.
- Erase redacted content from quotes, inspectors and retained summaries, including
  hidden surfaces. Cache eviction must not turn “not loaded” into “deleted.”
- New inspection/preview fetching does not itself send a read receipt for the
  quoted event; only actual visible-conversation observations feed receipt logic.
- In S5, concealed spoiler text stays out of ordinary Copy/search until Reveal;
  initially reveal is keyed to event/content revision and resets on conversation
  or account change. Unknown rich constructs retain a conservative text fallback.

## Validation and execution record

For each handoff record commit, audit IDs, test names/results, binary/source
identity, platform and remaining limits. Existing unit tests named “reply” do not
replace received-preview or navigation proofs. Run focused checks per slice;
before milestone closure run workspace tests, strict Clippy, pinned formatting,
the no-desktop build and applicable terminal suite using CONTRIBUTING/CI commands.
Run disposable Tuwunel checks when timeline/fetch/SDK/store behavior changes.
Record Linux/macOS and native Windows evidence separately; never imply all
homeservers or codecs were tested.

Update the interface guide only after behavior ships. Keep source-confirmed audit
findings, proposed design and executed validation results distinguishable. No
installed-binary replacement or real-message sending is needed for this work.

| Work | Status | Evidence / next action |
| --- | --- | --- |
| Audit, catalog and interaction design | Documented | Static review; not feature validation |
| Worktree execution pattern | Completed through S6; reusable for S7 | Original lanes used `060b475`; S6 used `0093d6b`. Create new lanes only after freezing the next scoped contract |
| S0 / W0 | Implemented and checked | Shared contract, snapshot/rejection identity, receive-policy fixtures, and catalog gate against 114 events / 12 message branches |
| S1–S3 | Implemented and validated locally | Workspace 913 passes plus historical regression; all 44 unique native terminal cases validated; real Tuwunel passes. Exact runs, corrections and platform limits are in the execution record |
| S4 | Implemented and validated locally | Final workspace: 1,000 passes / zero failures / 72 ignored; all 48 registered native cases pass on fresh `434ba25`, including all three received fallback scenarios. Strict Clippy, pinned formatting, headless/catalog and disposable Tuwunel checks pass. Redaction scrubbing and semantic inspector focus have dedicated wide/narrow regressions. Exact evidence and retained failures are in the execution record |
| Interaction refinements | Implemented, checked and pushed through `fd309d7` | Searchable contextual Help; compact command-first palette and Ctrl+R room/Space picker; message-child `o`/`i`/`b`; `p`, `gg`/`G`; shared panel Close; composer-adjacent latest control with truthful room-unread badge; quieter composer/status. Latest frontend sweep: 436 passes. Strict application Clippy and two focused native terminal scenarios pass; release built and reviewed in Rex |
| S5 | Implemented and validated locally | Bounded explicit Matrix HTML, theme-safe styled spans and revision-scoped Reveal/Hide share one visible Copy/search/link projection. Workspace: 1,040 passes / zero failures / 75 ignored; all 51 native scenarios pass on fresh `9b28c8a`. Strict Clippy, headless and formatting/catalog checks pass; release built. Disposable Tuwunel recheck passes after Docker recovery, with private-profile cleanup verified and the owned container independently confirmed absent. [Exact S5 evidence](../history/baselines/2026-11-23-message-presentation-s5.json) |
| S6 | Implemented and validated locally | Shared Message/Readers/Reactions context behavior, complete gallery details, typed edit/media facts, loaded-only counts, safe notifications and descriptor-validated media actions. Workspace: 1,057 passes / zero failures / 79 ignored; all 55 native cases, strict checks and disposable Tuwunel pass. Release built; themes reviewed. [Exact evidence](../history/baselines/2026-11-23-message-presentation-s6.json) |
| S7 | Audio/location/gallery/export measured on all three ARM64 VMs; local Mac release assembled | [Acceptance record](../history/results/message-presentation-s7-closure.md); finish strict A6 native combinations on final artifacts |
| S8 | Deferred | Feature-specific scope required |

**Next completion gate:** strict S7 native fault-matrix sign-off, including the remaining recorder-quality and delayed-probe cases.
The worktree/contracts process above remains the execution pattern. Unexpected
protocol behavior discovered by fixtures is resolved in the relevant slice and
recorded against its audit IDs rather than hidden by a fallback or guessed data.

Overall core-plan effort is estimated at roughly **75% complete**. S0–S6 are
implemented and validated locally. This is a planning estimate, not measured
Matrix protocol coverage. Optional S8 is excluded.

## Remaining work

The [S7 implementation plan](message-presentation-s7.md) defines the audio, static-location
and mixed-gallery slices, ownership, packaging gate and live-account VMPal acceptance.
The plan has passed independent review. Audio switching/resume and speaker output
now have live-account evidence on all three ARM64 VMs. Location/gallery/export
checks and local Mac packaging are also recorded in the [current results](../history/results/message-presentation-s7-closure.md).
The Mac overload-handling defect is fixed and measured. The full strict A6 native matrix remains open.

This section is the current queue; the baseline audit's original “First”/“Next”
priorities and older execution checkpoints are historical.

1. **S7:** audio/voice playback, useful location actions, and keyboard-complete
   mixed-media gallery behavior with explicit loading and failure states.
2. **S8, separately scoped:** poll interactions, calling/call history, live
   locations, gallery composition and pinned-message UI.

Additional follow-ups require explicit scope; they are not implied by S6 completion:

- Server-history message search; current Find searches loaded messages.
- Animated image/sticker playback and custom-image emoji rendering.
- Microphone recording and sending voice messages: separately scope capture
  permissions on macOS/Windows/Linux, input-device selection, a recording
  indicator and timer, preview/discard/send, and interoperable encrypted uploads
  with duration and waveform metadata. S7 covers received-audio playback only.
- Edit history and authoritative server thread totals; current details expose
  accepted edited state and retained remote **loaded replies**.
- Broader reply-aware notification presentation, event-linked verification/poll
  interactions, and remaining pinned-content behavior from audit P05/P07.
- Design refinements without acceptance yet: three reaction chips plus `+N`
  (current timeline renders all reaction groups), and a timeline edited badge
  (current edited status is in the inspector). These are presentation follow-ups,
  not missing S6 acceptance gates.

Platform and maintenance work retains its own evidence and priorities in the
[maintenance queue](maintenance.md).
Do not infer latest-source Linux/Windows execution from an older passing run.

The [binary-size investigation](../history/audits/binary-size-audit.md) is complete. At the user's
2026-11-24 decision, build settings stay unchanged and local experiment artifacts
were removed. Its optimization recommendations are research findings, not an
approved implementation queue.
