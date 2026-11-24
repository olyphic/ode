---
kind: results
status: historical
---

# Message context: implementation and validation

Current status (reviewed 2026-11-24): **S0–S6 is implemented and validated locally**
on `codex/message-context`. Latest application acceptance is `b11d8f0`: 1,057
workspace passes, 79 ignored, and all 55 native scenarios pass. The
[S6 closure](#s6-closure-message-surface-parity) and
[manifest](../baselines/2026-11-23-message-presentation-s6.json) record exact identities,
checks and platform limits. S7 is next; use the [current queue](../../planning/message-presentation.md#remaining-work).

The entries below are a chronological execution record. “Remaining,” “next,”
failures and blockers describe each checkpoint, unless explicitly identified as
current. Later closures supersede earlier status; they do not erase failed runs.
Milestone 1 and S4/S5 checkpoints remain historical evidence. The
[execution plan](../../planning/message-presentation.md), [interaction design](../../planning/progressive-disclosure.md),
and [baseline audit](../audits/matrix-rendering-audit.md) remain the planning references.

<a id="delivered-behavior"></a>

## Delivered behavior at Milestone 1 (historical)

- Received `m.room.message` replies and local sends carry typed reply context;
  thread continuity fallbacks do not masquerade as explicitly selected quotes.
- One-line author/excerpt previews use actual target content, with distinct
  unloaded, loading, removed, undecryptable, offline, inaccessible, unavailable
  and unsupported states. Known spoilers are concealed in new excerpts and
  inspector content. Ordinary timeline bodies remain literal text.
- Message-focused `i` opens an explicitly anchored inspector. `o` resolves/follows
  the original; `b` returns to the source event and measured viewport, retaining
  the current per-conversation draft. Menu/palette/control alternatives exist.
- Message details work in the right panel and a compact dialog. Readers can
  return to the originating inspector. Filter Escape clears, leaves the filter,
  then closes the surface; it does not cancel a reply/edit draft at the same time.
- Inspection follows pending-send transaction identity into the remote echo.
  Other senders cannot supply matching transaction metadata to retarget it.
- Capabilities control message actions, including original navigation; invalid,
  self-referencing, unsupported or pending targets cannot take a loaded shortcut
  around backend checks.
- Explicit resolution is bounded to two active/eight queued requests with a
  15-second deadline. Account-scoped retained summaries have count/text limits;
  stale work is generation/request checked. Cache-only refresh preserves fetched
  previews through unrelated updates and erases redacted content. No new plaintext
  persistent cache or storage-format migration was introduced.
- The receive-policy fixtures classify all 39 catalog message-like families and
  decode all 12 room-message branches. A CI verifier compares all 114 named event
  entries, aliases, feature gates and resolved features with pinned Ruma source.
  Classification is not a claim of full rendering support for each event.

## Implementation handoffs

Shared contract and planning checkpoint: `060b475`. Additional contract commits
retain remote-echo transaction identity and safe inspector text. Three worktrees
then delivered backend, frontend and synthetic-fixture changes independently.

Integrated production checkpoints include `5f48dec` (frontend), `c393653`
(backend), `8678f1b` (measured viewport correction), and `0096147` (documentation,
formatting and strict lint corrections). Protocol-race tests, catalog verification,
and terminal fixture registrations are separate commits on the same branch.

The native debug application used for final runtime checks was built from
`009614742f43ff729e7f0085a03df3f42b1c074e`, with SHA-256:

```text
0f879d936d18a7f753046068375ee70529f03263a2ecaf8fd7b2e2cc9f755d3f
```

Worktrees remain available under `../ode-worktrees/message-{backend,frontend,fixtures}`;
the frontend corrective branch is `codex/message-frontend-fixes`. No installed
release executable, personal account, or personal keychain was used or replaced.

## Validation record

| Check | Result | Evidence |
| --- | --- | --- |
| Workspace tests at `8678f1b` | **913 passed, zero failed, 68 ignored** | `target/message-workspace-tests-final.log`; ignored scenarios are not counted as runtime passes |
| Additional historical same-window regression | **1 passed** | `target/message-historical-viewport-test.log`; strict forward visibility, Back offset, visible text and current-draft assertions |
| Strict workspace/all-target Clippy | **Passed** | `target/message-clippy-check-final.log` |
| Pinned-nightly formatting | **Passed** | `target/message-format-check-final.log` |
| No-desktop/bundled build check | **Passed** | `target/message-headless-check.log` |
| Fresh native debug app build | **Passed** | `target/message-integrated-app-build-final.log`; binary identity above |
| Catalog comparison | **Passed: 114 event entries / 12 message branches** | `target/message-catalog-check-final.log`; fresh offline Cargo metadata |
| New compiled-app terminal cases | **3 passed** | `target/message-context-final-pty/*.json`; all child exits zero with no stop/cleanup failure |
| Registered native terminal suite | **All 44 unique cases validated on the same app** | Full run: 43 passes and one old reader-helper failure; corrected public-reader case passes in `target/message-public-reader-final-pty/`. The initial failed run is retained |
| Disposable real Tuwunel integration | **Passed, 6.226 seconds** | `target/message-context-tuwunel/tests.json`; test exit zero and owned container absence independently checked |

The sanitized [validation manifest](../baselines/2026-11-22-message-context.json)
records every successful exact terminal case and its proof path. The final three
new cases passed both focused and full-suite runs. The three exact names,
registered under `message_context`, are:

1. `received_reply_inspection_follow_back_and_resize_preserve_current_draft`
2. `unloaded_reply_original_is_fetched_only_on_explicit_inspection_then_followed`
3. `unavailable_reply_original_preserves_view_and_current_draft_without_navigation`

Their assertions include received quotes, actual `/event` and `/context` requests,
no implicit original HTTP fetch, current-draft edits after a jump, keyboard and
pointer navigation, narrow layout, unrelated-update retention, and off-window
redaction scrubbing. See [fixture coverage](../../../tests/terminal-harness/message-context-coverage.md).

Backend protocol tests additionally hold HTTP responses across view changes and
redaction, and prove newer focus ownership supersedes older work. The focus race
test controls authoritative store commit explicitly; it is not presented as an
independent real-server SDK proof. Native widget tests exercise both completion/
snapshot orders, cross-thread staging, pending echoes, capability gating, known
spoiler overrides, and the precise native layout/scroll contract.

### Earlier failures retained

These records are not replaced by later successful checks:

- The initial catalog extraction missed to-device `m.secret.request` because of
  a whitespace variation. The executable verifier exposed it; the inventory is
  corrected to 114 and the parser has a whitespace regression.
- First focused terminal attempt: loaded/unavailable cases passed; fetched case
  exceeded the fixture's bounded history before app launch. The fixture was
  corrected to a 512-event corpus and isolated 256-event window.
- The next attempt reached preview/freshness/Follow, then failed Back viewport
  restoration. `target/message-context-retry-pty` retains that failed proof. The
  off-window-redaction tail was not reached in that attempt.
- The first full app test run passed 791 tests and failed three. One was the
  strict viewport assertion; two expected the old reader-filter Escape behavior.
  Corrections preserve the safety assertions and explicitly test clear/leave/close.
- Native first-layout `screen_y` omitted ancestor scroll translation. The final
  correction uses stable content coordinates; neither the negative-offset
  assertion nor target-visibility requirement was relaxed.
- The full terminal run exposed an existing reader helper that assumed a single
  Escape closes an active filter. Its replacement explicitly asserts clear,
  leave-filter and close, preserving privacy/draft/restart checks. An intermediate
  exact-participant assertion was corrected for compact viewport clipping; wide
  exact sets remain checked. The two avatar cases and corrected public-reader
  case all pass on the same application hash.

<a id="scope-still-open"></a>

## Scope still open at Milestone 1 (historical)

This completes a first message-context slice, not the full Matrix feature audit.
Broad unsupported/invalid-content rendering, a unified context-page model,
Reactions migration, reduced media action strips, rich formatting/spoiler reveal,
audio/voice, location controls, complete mixed-gallery details and interactive
poll/call/live-location features remain in S4–S8.

Reply-source projection in this slice covers room-message events and local sends;
top-level sticker/poll reply-source relations are not newly projected. Their
loaded target content can be summarized when an ordinary reply references them.
General external Matrix event-link navigation remains separate. Existing Readers
retains its adapter and ordinary close/reset behavior; this is not the complete
unified context-state rewrite proposed for later work.

The passing checks above are native macOS evidence. Linux/Windows execution and
hosted CI are not claimed. Performance benchmarks and a release build/install
were not part of this slice. Platform and future-feature limits remain visible
in the audit instead of being marked complete by a text fallback.


## Loaded-message find and jump (2026-11-23)

Search now opens separate results in the context panel (or a compact finder
on narrow terminals), preserving the complete timeline. Results include safe
sender/text excerpts and loaded neighbors. Enter/click focuses the stable
message identity in the conversation; Back to source restores the source and
measured viewport while preserving the current draft. Query and selection remain
available for repeated jumps. The result list has bounded height, with Back
above longer preview content.

The scope is explicitly **Loaded messages only**. This does not search all disk
cache, paginate older history, call Matrix server search, or create a persistent
index. Those remain separate backend work. Previewing results suppresses read
admission; explicit timeline navigation resumes ordinary eligibility. Concealed
spoiler text is excluded using the safe inspection representation. Live changes
revalidate event identity instead of jumping by a stale list index.

Validation on application source `53fa57f`, with the source-selection correction
in the registered native test:

- All 442 frontend tests passed, including five dedicated finder cases and six
  read-admission cases. The old inline-filter expectations now assert retained
  conversation context.
- Strict `cargo clippy --locked --bin ode -- -D warnings` passed.
- Three registered native terminal cases passed: command/focus/resize, message
  actions/search/paging, and dedicated find/preview/jump/source-return with wide
  and narrow layouts. Conversation assertions exclude the search preview panel,
  so preview text cannot stand in for a real timeline jump.
- Checks use synthetic messages and offline demo profiles. No live account data
  or server-wide search behavior was exercised.


## Modal themes and message actions (2026-11-23)

Auto-theme modal backgrounds use the reported terminal RGB background when
available, including late palette replies while a dialog is open. Without a
reply, the opaque modal retains terminal-default background intent. Auto leaves
the backdrop undimmed: native alpha blending over default colors otherwise
materialized black despite correct test capture colors. Help, message actions,
attachments, verification and joining a room are covered across light/dark
terminal backgrounds and quick-picker remounts. Explicit Light/Dark appearances
retain their surface colors and dim backdrop. The Members header
button is removed; the contextual command remains and the favorite star stays.

The reaction hover text no longer advertises a participant shortcut. A focused
message supports **a** and **Alt+Enter** for Who reacted; a focused reaction chip
keeps its emoji-specific Alt+Enter action. These controls preserve the composer.

Reference-service cancellation now completes accepted requests instead of leaving
Loading indefinitely when Load more/newer/latest changes history during a fetch.
Cancellation delivery shares the existing bounded admission budget. An explicit
retry can resolve normally. This fixes a concrete stuck-loading case; the user's
reported general quote/menu no-op has not been reproduced. Direct pointer tests
cover loaded/unloaded quote and More → Jump to original, including resolution,
focused-history completion, and current-draft preservation. Further diagnosis
needs the observed status/error or a reproducible failing target.

Validation: 445 frontend tests and all 10 reference-service tests passed. Strict
app Clippy passed. Three registered native terminal scenarios passed, including
plain and enhanced-key participant shortcuts from a selected message, search,
resize, source return, and draft preservation. Native participant checks wait for
actual dialog closure between shortcuts rather than matching stale screen text.


The final Auto correction was visually verified in Rex on a light terminal
(source `2f9b1d0`). The native terminal scenario also checks that both Help and
the surrounding screen emit terminal-default backgrounds when no palette reply
is available, rather than accepting RGB black from the compositor. This covers
the output-layer gap missed by the initial widget capture regression.


## Space-scoped sidebar prototype (2026-11-23)

The sidebar now separates navigation scope from room destinations. Home presents
Favorites, Unread, Recent and Invitations; Direct messages stays globally
accessible; a Space contains its explicitly linked joined rooms and nested
Spaces. A six-column rail at wide widths offers Home, DMs, up to five pinned
Spaces and overflow. The active unpinned Space remains reachable. The sidebar
shows a plain scope heading. Narrow windows rely on Ctrl+P → Switch space…;
there is no persistent dropdown. Switch space… is a shared command and
picker, with clickable star / Ctrl+Enter pinning. No Space-member DM inference
or additional network enumeration was added.

Ctrl+R starts with the selected scope (Home prioritizes recent/favorite/unread),
with Browse all rooms… available. Typing searches globally and separates outside
matches, labeled with the destination chosen by the navigation resolver. Stable
room IDs survive result refresh. Shared rooms retain a containing current scope;
external room and unread jumps update scope. Scoped sidebar search and nested
folder controls remain available. Invitations are retained on Home.

Pins, the ten recent rooms, and per-scope last conversation, query, cursor and
measured scroll positions are **session-only**. Existing per-conversation draft
handling is preserved. Live content growth anchors the visible selected sidebar
row even when its index is unchanged; stale composer-focus callbacks cannot hide
the narrow sidebar during a scope switch. Removed Spaces return to Home. The
short rail scrolls keyboard-focused controls into view.

Validation on production source `30903fc`: all 461 frontend tests passed,
including ten pure scope graph/row cases and six Space-navigation widget cases.
Strict app Clippy passed. Four registered native terminal scenarios passed,
covering scoped unread/picker transitions, wide/narrow resize, original keyboard
and message actions, loaded-message find/jump, and draft preservation. Fixtures
exercise nested/cyclic/multi-parent Spaces, pin/overflow/removal, avatar lifetime,
exact sidebar row anchoring, per-scope cursor and measured timeline restoration.
Rex visual review uses an isolated offline demo, with actual screenshots saved
under target/ui-review. No live Matrix account or installed binary was modified.


## Space rail images and branding (2026-11-23)

The rail now renders real Matrix Space avatars through the same authenticated,
per-profile cache used by nested Space rows and read markers. Each rail target
is a focusable/clickable control around a 2×1 image slot; the active bullet and
transient hover/focus marker remain outside the image. Missing, loading, failed
and unsupported images retain grapheme/cell-safe initials. Text-only terminals
do not fetch avatar media. Rail clipping, modal opacity, URI changes, unpinning
and sidebar hiding release or restore independent placements without duplicating
source downloads. Weak control references prevent detached-control image leaks.

The ode title is centered above the rail when visible, with the original narrow
layout when hidden; connection status remains aligned with sidebar content. The
offline demo includes a local 64×64 Space image fixture and never fetches it from
a server. Rex confirmed an actual terminal image in the rail and the new title
placement; screenshot source `46a3b97` is saved under target/ui-review.

All 463 frontend tests and strict app Clippy passed. Six registered native cases
passed: four navigation/message scenarios plus both authenticated Space-avatar
cases. The avatar fixtures explicitly choose their parent navigation scope and
separately probe rail and nested-row placements. They retain real circular RGBA,
Bearer-authenticated 64×64 cropped thumbnail requests, single shared source loads,
clipping/filter/sidebar/modal transitions, current drafts/no sends, and an offline
saved-profile restart without redownloading the cached image. The text case
asserts initials with no avatar HTTP. No live account or installed binary was
modified.

## S4: intentional fallback presentation (2026-11-23)

S4 is **implemented and validated locally** at production checkpoint `434ba25`.
The [sanitized validation manifest](../baselines/2026-11-23-message-presentation-s4.json)
records the exact application hash, all 48 native case identities, retained failed
runs, checks and platform limits. This closes the S4 gate; it does not mark S5–S8
or every catalogued event fully supported.

Unknown/custom and invalid content now has controlled visible outcomes, bounded
human explanations and opt-in technical identifiers. Known signalling remains
hidden and relations remain aggregated. Malformed rich metadata cannot leak its
plain fallback into new reply/composer/inspection text. Unsupported content actions
are omitted and stale direct invocations remain guarded by current capabilities.

Redaction clears readable fallback bodies/notices, retained composer reply context,
fetched summaries and inactive inspector/finder widgets. Hidden-surface cleanup
preserves unrelated Help, Members and Readers content. Inspector controls retain
semantic focus through content changes; when a focused control disappears, focus
falls back to its inspector body without taking focus from the composer. Wide and
narrow regressions cover subsequent Escape, eviction and draft preservation.

| Check | Result | Evidence |
| --- | --- | --- |
| Final workspace tests | **1,000 passed, zero failed, 72 ignored** | `target/s4-closure-workspace.log`; 49 summaries; ignored native/performance cases are not runtime passes |
| Focused inspector regressions | **8 passed** | `target/s4-focus-regressions.log`; includes new wide/narrow redaction/focus/eviction cases |
| Strict workspace/all-target Clippy | **Passed** | `target/s4-closure-clippy.log` |
| No-desktop/bundled check | **Passed** | `target/s4-closure-headless.log` |
| Pinned `nightly-2026-11-20` formatting | **Passed** | `target/s4-closure-format.log` |
| Final fresh debug application | **Built from `434ba25`** | `target/s4-closure-debug-build.log`; SHA-256 in manifest |
| Release build | **Built from `434ba25`** | `target/release/ode`; SHA-256 in manifest; installed executable untouched |
| Entire registered native suite | **48 passed, zero failed on that application** | `target/s4-closure-native-results/*.json`; zero stop/cleanup failures |
| Three S4 received-event scenarios | **All passed within the full native run** | `message_fallbacks` registry and [coverage/limits](../../../tests/terminal-harness/message-fallbacks-coverage.md) |
| Catalog comparison | **114 entries / 12 message branches passed** | `target/s4-current-catalog.log`; no subsequent dependency/catalog/dispatch changes |
| Disposable real Tuwunel regression | **Passed, 6.262 seconds** | `target/s4-current-tuwunel/tests.json`; owned container absence independently checked; no subsequent backend/store change |

The initial native run passed 35/48. Most failures were fixtures coupled to the
old shortcut footer, removed Members/dynamic room commands, expanded action strips
or a globally empty Kitty placement set before local rail artwork existed. Their
replacements exercise actual selected actions, Ctrl+R room selection, More actions,
context state and exact media pixels. Modal cleanup still requires removal of all
placements; conversation-media assertions distinguish the six-column local rail.
Existing authentication, no-resend, no-autoplay, privacy, clipboard and draft
assertions remain. Intermediate corrected runs and failures are retained.

The S4 inspector fixture also needed border-scoped, whitespace-normalized checks
for wrapped explanations and explicit event selection after composer focus
restoration. Once it reached redaction, it exposed a production focus bug: a
numeric child index could point nowhere after rows disappeared. `434ba25` restores
the same semantic control or inspector body; the final native scenario proves
Escape then closes the panel without modifying or sending the draft.

An earlier workspace run failed a media-temp immediate final-directory assertion
once. Its exact isolated rerun and subsequent full runs passed; no production
cleanup change was made. The original failure remains recorded rather than being
reclassified as a pass.

These are native **macOS** results. Malformed outer envelopes can be rejected by
the SDK before application ingress: the fixture proves valid neighbors survive,
no phantom IDs appear and untrusted bodies are absent, not guaranteed notice
delivery. Direct forged-action rejection is additionally covered by backend/widget
checks. No personal account/keychain/profile or installed executable was changed.


## S5 coordinator checkpoint (historical)

`60ac88e` freezes the [rich-message contract](../../architecture/contracts/message-rich-text-contract.md): owned
styled runs, an opaque source revision, concealed fallback, an Edit-only source
wrapper and one visible projection for text, runs and allowed links. The contract
compiles in the bundled/no-desktop configuration; three focused visibility,
revision and URL-policy tests pass (`target/s5-contract-tests.log`). These are
contract checks, not rich-parser or UI acceptance.

Fresh `s5-rich-{backend,frontend,fixtures}` worktrees start at that exact contract.
The coordinator owns shared types, dependency changes, registrations and serialized
validation. `bfcad95` adds offset-aware synthetic clipboard/OSC8 queries; all 31
harness library tests pass (`target/s5-harness-helper-tests.log`). New-emission
absence does not independently prove removal of previously painted cell links;
widget/current-cell checks remain necessary. Feature acceptance was pending at this checkpoint;
the subsequent native acceptance record follows.


## S5 native acceptance: rich messages and spoiler disclosure

S5 is implemented and passes workspace/native acceptance on `9b28c8a`. The
[S5 manifest](../baselines/2026-11-23-message-presentation-s5.json) records exact debug/release
hashes, every native case, prior failed attempts and platform limits.

Explicit Matrix HTML now produces bounded, owned styled runs. Plain messages stay literal;
real safe destinations determine link behavior. Supported emphasis, code, lists and quotes
inherit the current theme; remote colors are ignored. One revision-scoped Reveal/Hide action
serves the timeline and anchored inspector, with More/palette and keyboard access. The same
visible projection drives Copy, loaded search and link actions. Quotes, composer excerpts and
notifications always stay concealed. Edits, redactions, account/view changes and eviction
revoke disclosure and scrub retained surfaces; reactions and appearance changes preserve it.
No new persistent plaintext cache or storage migration was introduced.

Parsing runs outside the application store lock with per-message, batch and cache limits.
Every snapshot mailbox retry rechecks store/selection identity; stale pending content is
released. Reply publication has held-parse and full-mailbox edit/redaction/cancellation
regressions. Newest primary messages receive source budget before repeated quote excerpts.
Safe table/math/image placeholders do not claim full Matrix HTML support or fetch images.

Validation: **1,040 workspace passes, zero failures, 75 ignored**, across 50 result summaries;
**all 51 registered native scenarios pass** on the same fresh application, including three
received-rich-content scenarios. Strict all-target workspace Clippy, no-desktop bundled build,
pinned formatting and catalog (114 entries / 12 branches) checks pass. The Tuwunel test
executable compiles, but its runtime recheck is **blocked**: Docker reports its containerd
metadata filesystem is read-only. Both driver attempts and a direct pinned-image start
failed before a server could run; all owned diagnostic container names were independently
confirmed absent. The last passing real-server checkpoint remains S4. No Docker restart
or unrelated image/container cleanup was attempted.
The release is built at `target/release/ode`; the installed executable was not replaced.
Light, Dark and Auto were visually reviewed in an isolated Rex demo, with shared controls,
accent links and dim code without opaque backgrounds. The screenshots identify the earlier
UI-equivalent source checkpoint rather than claiming to show the final backend revision.

Earlier failures remain recorded. The final workspace attempt initially had synthetic fixture
type compilation errors, then ran out of local disk space; both were resolved before the
passing run. Media-temp tests now immediately require plaintext payload removal and allow
bounded deferred final-directory pruning, matching the production cleanup contract. This is
a test-only correction; inherited descriptors are a plausible cause, not a proven diagnosis.
Native OSC8 initially failed because the isolated SSH fixture ignored a local capability hint;
the harness now answers remote XTVERSION negotiation without changing application behavior.

Native evidence is macOS only. Server-history search, context-surface/detail parity (S6),
richer media interaction (S7) and optional separately scoped S8 work remain open. Rough core
plan effort is about 60%; this is a planning estimate, not Matrix protocol coverage.


## S5 server validation completed after Docker recovery

The previously blocked disposable Tuwunel recheck now **passes**. The exact
`real_accounts_sync_messages_media_spaces_and_encrypted_store_restart` scenario passed
in 6,106 ms on documentation checkpoint `e9d49e5`, with unchanged production source
since the `9b28c8a` application acceptance. It covers account sync, messages, media,
Spaces and encrypted-store restart/decryption. Evidence is in
`target/s5-tuwunel-recovery-results/tests.json` and `target/s5-tuwunel-recovery-run.log`;
the committed S5 manifest retains the typed result and earlier blocker history.

The driver successfully removed its private profiles/configuration and verified their
absence before returning success. A separate Docker inspection confirmed its owned
container was absent. Disk space was healthy (over 600 GiB free), so no additional
filesystem cleanup was necessary. No unrelated Docker resources or personal accounts
were changed. S5's planned local acceptance gates are now complete; S6 is next.
This documentation-only update does not require rebuilding the existing release.


<a id="s6-coordinator-checkpoint-in-progress"></a>

## S6 coordinator checkpoint (historical; acceptance later completed)

`0093d6b` freezes the [message surfaces contract](../../architecture/contracts/message-surfaces-contract.md):
typed current edit/media metadata, ordered gallery descriptors, remote-only loaded
reply counts, shared context-page navigation, single Close ownership and stale-action
validation. The contract passes an all-target compile check (`target/s6-contract-check.log`);
unused-kind warnings are expected until lane implementation uses the new variants.
This is a contract check, not feature or runtime acceptance.

Fresh `s6-message-backend`, `s6-message-frontend` and `s6-message-fixtures` worktrees
share the frozen commit. Root owns serialized builds, shared model/module changes,
registrations and final acceptance. No per-worktree Cargo caches are allocated.

The focused shared-metadata equality regression also passes (one test,
`target/s6-contract-tests.log`): edited-only and media-metadata-only changes invalidate
a shared snapshot. [The S6 parity map](../../architecture/contracts/message-surface-parity.md) separates required
surface behavior, evidence layers and deferred features; it is not feature acceptance.


## S6 closure: message surface parity

S6 is implemented and validated locally on `b11d8f0`. The
[S6 manifest](../baselines/2026-11-23-message-presentation-s6.json) records exact debug/release
identities, every native scenario, prior failures and platform limits. Three fresh worktrees
shared `0093d6b`; root integrated coherent backend, frontend and fixture checkpoints and
serialized all heavy builds, native execution and release work.

Message, Readers and Reactions now share context-page navigation, explicit parents, filtering,
hide/reopen and wide/compact behavior. Close is singular per surface. Back changes page;
Escape clears/leaves a participant filter before closing. Stable Matrix IDs disambiguate
participants; actual missing targets clear stale pages. Current drafts and measured chat
viewports remain intact. Compact Tab traversal reaches and scrolls offscreen attachment
controls; surviving invokers and semantic Back controls retain focus across live refreshes.
Images opened from the inspector return to their current validated attachment control, or
safe current body if content changed. Palette close preserves scoped reaction context.

The inspector exposes accepted edited status and bounded typed event/media facts, plus every
ordered gallery item beyond the four inline previews. Changed descriptors/ordinals and wrong
room/thread scopes are rejected before backend media queue admission. Notifications summarize
mixed gallery counts/kinds without arbitrary extension bodies, captions or filenames. Custom
image reactions have a safe text label; this is not an image emoji renderer. No new plaintext
persistent cache, storage migration or participant action was added.

Reply counts are explicitly retained remote **loaded replies**; local pending sends are
excluded. The pinned SDK probe distinguishes actual paths: normal room vector diffs and
in-memory snapshots preserve bundle hints; persisted parents omit them and the latest bundled
thread child is separately indexed. Neither hints nor that index automatically become accepted
edits/reaction participants/admitted application timeline children. Authoritative totals require
future retrieval/invalidation ownership. Earlier source-only stripping assumptions are superseded
by this executed probe.

Final evidence: **1,057 workspace passes, zero failures, 79 ignored**; **all 55 registered
native scenarios pass** on the same fresh application, including four new received-event
surface cases. Strict workspace/all-target Clippy, no-desktop bundled check, pinned formatting,
114-entry/12-branch catalog gate and disposable Tuwunel scenario pass. Its owned container was
independently confirmed absent; the driver verified private profile/configuration removal.
The release is built at `target/release/ode`; the installed executable was not replaced.
Light, Dark and Auto were reviewed in an isolated Rex demo, with Auto restored. Actual screenshots
identify their source checkpoint and show the six-attachment inspector and Reactions panel.

The final media-admission implementation waits for selection before acquiring the store,
then validates and synchronously enqueues under both guards. Its deterministic regression
proves waiting does not own the store, rejects changed view/content after the wait, and admits
a still-current image. A prior offline gallery failure was transient on an unchanged rerun;
it remains recorded rather than being retrospectively asserted to have a proven cause.

Earlier failures remain failures in the manifest. Widget/native tests uncovered duplicate compact
body controls, an incorrect ScrollBox-parent scroll check, a narrow participant page routed through
the inspector, zero-width filter allocation, and receipt-invoker focus regression; all have direct
regressions. Fixture corrections distinguish context headers from a similarly named sidebar room,
use the custom restart room marker, and observe a draft only when its composer frame is visible.
Temporary static focus tracing was removed before final checks.

Native evidence is macOS only. S7 richer media and optional S8 remain open; server-history search,
custom-image emoji rendering, edit history and authoritative thread totals remain explicitly scoped
follow-ups. Overall core effort is estimated at about 75%, not protocol coverage.


## Terminal accent follow-up — 2026-11-24

Auto appearance previously used ANSI cyan for its accent, which can differ from the terminal
scheme's accent. Newsprint Fog demonstrates this: its cursor/accent is red (`#b3402e`), while
cyan remains green (`#4d7f7c`). Auto now uses a distinct reported cursor color for accent and
focus, with ANSI cyan as the fallback when no useful cursor color is reported. Explicit Light
and Dark remain fixed. Focus gain refreshes the terminal palette without changing drafts or
message selection. Title, composer border, message focus bar, favorite and rail icons share
the refreshed colors; image tint snapshots and cache invalidation now follow palette changes.

The local OpenTUI binding patch uses ST-terminated color queries, waits past early device
attributes replies, and sends live refresh queries through the existing bounded native output
queue. The pinned native palette control accepts BEL-only requests, so routing ST requests
through that control would silently lose them. This requires no native ABI change. The patch
inventory and verifier explicitly cover the reviewed Rust binding paths.

Incremental validation: **503 frontend tests**, **one ST-only protocol regression**, **five
vendor verifier tests**, and **three focused native scenarios** pass. Pinned vendor reproduction,
strict workspace/all-target Clippy and formatting pass. An initial native failure exposed an
outdated Help background expectation: the harness already reports a theme background, now
successfully read by the ST query. The corrected assertion checks that exact reported color.
The live isolated Rex demo rendered its reported Roasted Umber accent (`#c98a4b`) in the title;
Newsprint Fog's exact red is covered by protocol and widget regressions. These are incremental
macOS checks, not a repeat of the full S6 workspace/server/native acceptance run above.


### Cursor override feedback correction

A subsequent user report exposed a gap in the initial live check: after the composer rendered,
the native renderer installed its editor cursor with OSC 12. A later palette refresh read that
application override back as the theme cursor, which could turn the accent white. Querying only
the initial launch was insufficient evidence of stability.

Palette queries now reset the application cursor override with OSC 112 before asking OSC 12,
and Auto supplies the detected cursor to its editors. An isolated Rex probe confirmed the
sequence: configured cursor `#d1603d`, explicit white override returned white, then reset returned
`#d1603d` again. The final live demo retained that accent and an unsent composer draft after
terminal focus left and returned. The widget regression also exercises Auto → Light → Dark →
Auto on existing focused composer chrome. The protocol regression requires reset-before-query.

Validation repeated after the correction: 503 frontend tests, the ST-only query regression,
pinned vendor reproduction, strict workspace/all-target Clippy, formatting and all three focused
native scenarios pass. No full S6 acceptance rerun is claimed.
