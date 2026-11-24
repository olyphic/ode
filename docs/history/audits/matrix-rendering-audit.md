---
kind: audit
status: historical
---

# Matrix event and rendering audit

Audit date: **2026-11-22**. Source baseline: **`b7e014c`**. This is a planning
audit of ode's receiving and presentation paths, not a new implementation or a
claim that every listed case has passed a runtime test.

These findings describe the baseline, not every subsequent checkout. The first
[message-context implementation record](../results/message-context-results.md) tracks the
ordinary-reply previews/navigation, inspector, capabilities and catalog checks
implemented after this audit, with exact evidence and remaining scope. S4 is now
validated locally through `434ba25`: visible unsupported/invalid policies, bounded
details, capability checks and redaction cleanup. S5 acceptance also passes: bounded
Matrix HTML and revision-scoped spoiler disclosure now share visible Copy/search/link
semantics. See the [S5 evidence manifest](../baselines/2026-11-23-message-presentation-s5.json).
The S5 disposable-server recheck also passes after Docker recovery. S6 context surfaces,
metadata, ordered galleries and loaded-count semantics now pass local acceptance; see
the [S6 manifest](../baselines/2026-11-23-message-presentation-s6.json). Richer media (S7)
and separately scoped optional features remain open; baseline findings below are historical.

At the audit baseline, the reply report was explained by a confirmed projection
gap: ode removed the plain-text quoted fallback but supplied no reply target or
preview to the frontend. S1–S3 subsequently addressed that gap. At baseline,
protocol handling was stronger than presentation
coverage. Several supported events lose useful information before rendering;
other event families are deliberately aggregated, rendered as text, or skipped.

The [progressive disclosure design](../../planning/progressive-disclosure.md) now distinguishes
delivered S0–S6 interactions from future media/optional-feature intent. Design
statements alone are not implementation evidence.

The [implementation plan](../../planning/message-presentation.md) turns these findings into
ordered slices, exclusive worktree lanes, and milestone acceptance checks.

## Current disposition of original priorities

Reviewed 2026-11-24. The [plan's remaining-work section](../../planning/message-presentation.md#remaining-work)
owns the current queue. This table maps the original P-IDs without rewriting the
dated content/relation/fixture findings below as if they described today's source.

| Original priority | Current disposition |
| --- | --- |
| P01: disposition contract | Delivered within S0/S4 scope; catalog coverage does not mean every event has full interactive support |
| P02: replies/navigation | Delivered in S1–S3 with explicit resolution, follow/back and draft preservation |
| P03: fallbacks/capabilities | Delivered in S4's accepted scope |
| P04: formatting/spoilers | Delivered in S5's bounded terminal subset |
| P05: surface parity | Accepted S5/S6 surfaces and safe notifications delivered; pinned UI, poll-pin behavior and broader reply-aware notification presentation remain separately scoped |
| P06: richer media | S6 supplies metadata and complete gallery inspection; audio/voice, static-location and non-image gallery actions are S7; animation policy remains a follow-up |
| P07: relations/summaries | Accepted edited state, loaded-only counts and executed SDK bundle probe delivered in S6; edit history, authoritative totals, custom-image emoji and broader event-linked interactions remain scoped follow-ups |
| P08: optional communication | Deferred S8/product scope; calls and live locations are not implemented |
| P09: validation | Executed per accepted slice; latest S6 native/visual evidence is macOS, not universal platform coverage |

All baseline inventories and original planning recommendations in the following
sections are historical. Use acceptance manifests and the interface guide for
current behavior, and preserve C/R/F/L/P identifiers when recording future changes.

## Scope and confidence

This audit follows room events through decode, application storage, projection,
native widgets, actions, and existing test assertions. It covers content types,
relations, formatting, unavailable content, entry points, and lifecycle changes.
Account data, ephemeral events, and to-device events are boundary inventories:
they are not all chat messages and should not all become timeline cards.
Authentication, federation, moderation, and encryption correctness as a whole
are outside this rendering audit.

Evidence labels used below:

- **C — code confirmed:** a reachable implementation or missing projection field
  establishes the stated behavior. This does not establish terminal/platform QA.
- **T — existing test evidence:** named assertions cover the described slice.
  Tests were inspected, not rerun for this documentation change. A unit/model
  assertion is not equivalent to a compiled-app visual assertion.
- **V — validation needed:** the behavior depends on SDK/server/platform details,
  or a combined regression was not found. This is not a confirmed failure.

The baseline resolves Matrix SDK `0.19.1`, SQLite backend `0.19.1`, Ruma `0.17.1`,
and `ruma-events 0.35.1`, with vendored SDK patches. The checked specification
baseline is [Matrix v1.19 Client-Server API](https://spec.matrix.org/v1.19/client-server-api/).
Protocol extension names and feature gates come from the pinned Ruma source;
being available behind a feature does not imply a stable specification feature.

The companion [event catalog](../../architecture/matrix-event-catalog.json) enumerates **114 named
event entries**: 39 message-like, 29 state, 2 ephemeral, 23 account-data, and 21
to-device entries; it also enumerates **12 room-message type branches**, including
the custom fallback. Aliases are recorded on their canonical catalog entry.
These are catalog counts, not support percentages. Of the message-like entries,
32 are typed in the resolved workspace; 26 state entries are typed. Cargo's
resolved workspace feature union is recorded explicitly, not claimed to describe
every target or `--no-default-features` build.

Matrix's extension space is open. The finite baseline is the pinned catalog plus
explicit unknown-event, unknown-msgtype, unknown-relation, and malformed-input
policies. An upgrade must revisit all four; no finite list covers every custom
payload or every combination of fields.

## Where behavior is decided

| Stage | Source | What can be lost or changed |
| --- | --- | --- |
| Decode/decrypt | [`worker.rs`](../../../src/worker.rs), `decode_timeline_events` | SDK decrypted/plain/UTD envelopes are deserialized; malformed typed events are logged and omitted. |
| Timeline dispatch | [`worker.rs`](../../../src/worker.rs), `insert_msgs_and_receipts` | An explicit allowlist inserts messages, stickers, polls, relations, and optional state summaries. Other message-like events are skipped at trace level. |
| Relations and order | [`base.rs`](../../../src/base.rs), `RoomInfo`; [`message/mod.rs`](../../../src/message/mod.rs) | Threads are routed, edits/reactions/polls aggregated, redactions applied, reply text fallback removed. |
| UI projection | [`backend/runtime.rs`](../../../src/backend/runtime.rs), `message_item`/`message_body`; [`backend/model.rs`](../../../src/backend/model.rs), `MessageItem` | Primarily plain body text plus media/reaction/receipt descriptors and loaded thread count. No reply preview, formatted body, edited indicator, location descriptor, audio descriptor, or per-event trust descriptor. |
| Native widgets | [`frontend/ui.rs`](../../../src/frontend/ui.rs), `render_timeline`; [`message_presentation.rs`](../../../src/frontend/message_presentation.rs) | Literal text with HTTP(S) links, sender/date grouping, images/galleries/video, reactions, receipts, queue status. |
| Actions | [`message_interaction.rs`](../../../src/frontend/message_interaction.rs); backend `send`, `download`, `load_relation_message` | Broad card eligibility is not identical to backend target support. |
| Secondary surfaces | `pinned_load_one` in worker; [`notifications.rs`](../../../src/notifications.rs) | Separate event/type switches can produce different results from the timeline. |

## Content coverage

“Text fallback” means a visible textual representation, not full semantic UI.
Rows below describe valid original events in the normal timeline; relation,
encryption, redaction, and secondary-surface behavior is expanded later.

| ID | Incoming content | Current result | Missing or limited behavior | Evidence |
| --- | --- | --- | --- | --- |
| C01 | `m.room.message` / `m.text` | Literal `body`, wrapped/selectable; HTTP(S) hyperlinks | Formatted body ignored; no reply context or edited marker | C, T: `matrix_plain_text_stays_literal_and_wrapped_web_addresses_keep_full_native_targets` |
| C02 | `m.notice` | Body text | No notice-specific presentation; HTML ignored; reply fallback stripping handles Text only | C: `body_cow_content`, `strip_reply_fallback` |
| C03 | `m.emote` | Body text | No action/emote-specific prefix or layout; HTML ignored | C: `body_cow_content` |
| C04 | `m.server_notice` | Body text | Notice type/admin-contact/limit metadata not projected into a dedicated notice | C: `body_cow_content`, `MessageItem` |
| C05 | `m.image` | Filename/caption text, preview, original viewer, download | Static image path; no animated image playback; rich caption formatting ignored | C, T: media/preview/expanded-image tests and image terminal targets |
| C06 | `m.video` | Filename/caption, poster, native playback, external fallback, download | Codec/platform/size constraints remain; not every container is playable; formatted captions ignored | C, T: video UI/viewer tests; `videos`, `video_uploads` terminal targets |
| C07 | `m.audio` | Filename/caption and Download action | No player, duration/waveform UI, voice-message treatment, or playback controls | C: `attachment`, `MessageItem`, action enum |
| C08 | `m.file` | Filename/caption and Download action | No file-type/size card or document preview; rich captions ignored | C: `message_body`, `attachment` |
| C09 | Legacy `m.room.message` / `m.location` | Body text | `geo_uri`, accuracy, description, thumbnail not presented as a location card/map action | C: body fallback; no location projection |
| C10 | `m.key.verification.request` msgtype | `[Verification Request]` | No event-linked verification action; separate verification dialog exists | C: `body_cow_content`, `verifications.rs`, UI verification flow |
| C11 | MSC4274 `dm.filament.gallery` | Parent caption or count fallback; image items preview/viewer/chooser; non-image item labels | No per-item video/audio/file controls or gallery sending. Only four inline items; later non-image entries are not individually exposed by the image chooser | C, T: [gallery record](../results/gallery-rendering-followup.md), backend gallery projection tests, `gallery_tests.rs`, `galleries` terminal target |
| C12 | Unknown/custom msgtype inside `m.room.message` | Uses `body` | No explicit unsupported-type label; empty body may yield an apparently empty card; extension fields ignored | C: `body_cow_content` catch-all |
| C13 | `m.sticker` | Sticker description plus image/viewer/download | Reply preview absent; animation not played | C: sticker body and media branches; V: dedicated sticker lifecycle/terminal matrix |
| C14 | `m.poll.start` and `org.matrix.msc3381.poll.start` | Text question, choices, results, own selections, end time; valid edits/votes/closure aggregated | No vote/end/create controls; HTML-only questions/answers use text placeholders | C, T: `message/poll.rs`, `poll_validation_tests.rs`; V: poll-native/PTY display tests |
| C15 | `m.room.encrypted` still unable to decrypt | `[Unable to decrypt message]`; redecryption requested; replacement after keys | No per-card reason/retry/trust explanation | C, T: delayed-key timeline contract test |
| C16 | Redacted message/sticker/poll/encrypted event | Redacted placeholder, optional reason | Availability semantics and navigation still need reply-specific treatment | C, T: timeline/model redaction tests |
| C17 | Top-level extensible `org.matrix.msc1767.message` (`m.message` alias), `m.location`, beacon | Typed for some scope/routing work, but skipped by timeline insertion | No user-visible message/location/live-location fallback | C: `any_timeline_event_thread` versus dispatch |
| C18 | Other extensible audio/emote/encrypted/file/image/video/voice top-level types | Feature-disabled typed branches in this resolution; unknown message-like fallback is skipped | Distinct from supported legacy msgtypes; no fallback card | C: catalog gates and dispatch |
| C19 | Call invite/answer/hangup/candidates/negotiate/reject/select-answer/stream-metadata; call/RTC notifications/decline | Skipped by timeline insertion | No call history/status card or calling UI. Signalling events should not each become a card | C: catalog and dispatch; product decision required |
| C20 | In-room verification ready/start/cancel/accept/key/mac/done | Not individual timeline cards; worker/SDK also process verification through a separate flow | No consolidated per-event verification card. Do not classify the entire verification feature as absent | C: dispatch and `verifications.rs` |
| C21 | Unknown top-level message-like event | Skipped with trace diagnostic | No visible unsupported-event indication, even if payload contains readable text | C: dispatch catch-all |
| C22 | Malformed known event / malformed known gallery item | Typed deserialization failure omits whole event | No bounded invalid-event placeholder; a single malformed gallery item can hide its parent | C: decode error `continue`; gallery record |

For C11, when a gallery has more than four entries and at least one image, the
extra control is “View all N images.” It is not a complete list of non-image
entries. This is a code-confirmed discoverability gap distinct from the already
documented lack of non-image playback/download controls.

## Replies, relations, and interactions

Matrix uses event IDs for replies and other relations; display and navigation
must preserve those identities. See the [rich reply definition](https://spec.matrix.org/v1.19/client-server-api/#rich-replies)
and [relationships model](https://spec.matrix.org/v1.19/client-server-api/#forming-relationships-between-events).

| ID | Case | Current behavior and gap | Evidence |
| --- | --- | --- | --- |
| R01 | Ordinary rich reply with loaded target | Text fallback is stripped; reply target and quote never enter `MessageItem`. Only reply body appears | C: confirmed reported gap |
| R02 | Reply to target outside displayed/retained history | No preview resolution/loading state or action to fetch/focus target | C; existing history primitives do not constitute reply navigation |
| R03 | Reply to redacted, UTD, missing, inaccessible, or unsupported target | No distinct preview states | C; requires explicit design and fixtures |
| R04 | Reply to media, gallery, sticker, poll, state, or another reply | No type-aware excerpt. Outgoing reply helper accepts original room-message events only; action eligibility is broader | C: `load_relation_message`, `actions`; V: surface errors for each target kind |
| R05 | Notice/custom/media reply with fallback; edited reply | Stripping applies only to `MessageType::Text`; edits are stripped unconditionally when Text. Other bodies may retain embedded fallback; original relation still not projected | C; V: payload-specific assertions before altering normalization |
| R06 | Click/keyboard activate reply preview | No preview widget/action or arbitrary-event focus intent exists | C: action and intent enums; add identity-based target and return-to-origin behavior |
| R07 | Thread reply and thread reply fallback (`is_falling_back`) | Thread routed to thread view; counts/actions exist; quoted target context absent. Loaded count is not server total | C, T: timeline projection/delayed-key tests; V: advertised count and unloaded-thread discoverability |
| R08 | Thread root edited/redacted; redacted thread reply | Known routing preserved via local relation evidence. Cold redacted event without evidence cannot reveal erased scope | C, T: projection/retention tests and [thread protocol record](../results/focused-thread-protocol-validation.md) |
| R09 | Incoming replacement/edit | Valid author/room/encryption checked; latest accepted content selected; deferred edits supported | C, T: `base.rs` edit validation tests; no edited badge/history in projection |
| R10 | Edit changes media/gallery descriptor, then stale callback arrives | Existing descriptor/identity checks reject stale image/viewer content | T: `preview_tests`, `expanded_image_tests`, `gallery_tests`, video UI tests; V: cross-product with replies |
| R11 | Reaction / reaction redaction | Aggregated chips, counts, own toggle, user details; relation not a standalone message | C, T: reaction and timeline tests |
| R12 | Custom image reaction (`mxc://` key) | Ingest retains a media source; projection retains only key/user/count | C: `insert_reaction` versus `message_item`; no custom emoji image rendering |
| R13 | Poll response/end/replacement and redaction | Aggregated on poll, including deferred relations and provenance checks | C, T: four poll validation tests; missing interaction UI is separate |
| R14 | Unknown relation type or bundled `unsigned.m.relations` without child events | No general UI relation representation; thread count uses loaded messages, reactions use loaded relation events | C for those sources; V: SDK normalization of bundle-only edits/reactions/thread summaries and unknown-relations fallback |
| R15 | Broad action eligibility on state, poll, UTD, redacted cards | Any remote nonpending ID gets Reply/React/Thread; successful target support differs by action | C: action eligibility and room-message-only reply helper; V: capability matrix and consistent failure UX |
| R16 | Redaction of already displayed state/encrypted placeholder | `MessageEvent::redact` no-ops for State and EncryptedOriginal; canonical cache replacement is a separate path | C: local no-op; V: end-to-end cache replacement/scrubbing. Not a proven persistence or content-disclosure bug |

## Formatting and semantic metadata

| ID | Case | Current rendering | Expansion / validation |
| --- | --- | --- | --- |
| F01 | `body` containing Markdown/HTML-looking text without format metadata | Literal text, by design and test | Preserve this behavior; do not infer Markdown from all received plain bodies |
| F02 | `format: org.matrix.custom.html`, `formatted_body` | Plain `body` used; formatting and HTML-only destinations absent | Sanitized terminal rich-text representation with bounded layout |
| F03 | Bold/italic/strike/underline/color/headings; lists/quotes/tables | Only whatever approximation exists in `body` | Decide terminal subset and explicit fallbacks; no browser HTML engine required |
| F04 | Inline/fenced code, syntax, whitespace | Plain wrapped body | Dedicated formatting requires format metadata; preserve tabs/newlines and literal plain text |
| F05 | HTML anchor with label differing from URL | Only body representation retained | Preserve full target and label; do not invent URL from visible text |
| F06 | Bare web link | HTTP(S) native OSC 8 spans; wrapped cells keep complete target | Existing tests cover this. Terminal support affects activation |
| F07 | `www.` / email / `mailto:` / `geo:` / `matrix:` / `mxc:` | Not equivalent to inline HTTP(S) linking. Open-link action normalizes `www.` independently | Define shared link policy; internal Matrix links currently have no event-focus handling |
| F08 | User/room/event pills and `m.mentions` | Body text/HTTP link representation; structured mentions not in message projection | Semantic pills, room/event navigation, incoming mention highlight. Outgoing mention completion/notification rules already exist |
| F09 | Spoilers (`data-mx-spoiler`) | Formatted spoiler metadata ignored; plain fallback is visible | Conceal/reveal policy across timeline, reply snippets, copy, search, notifications |
| F10 | Math, inline HTML images/custom emoji | Formatting metadata absent from UI | Text fallback or bounded renderer; explicitly classify unsupported constructs |
| F11 | Media caption versus filename; formatted captions | Ordinary media separates filename label and caption using typed fields; body equality can suppress caption | Cover equal/missing/different filename, empty caption, edited caption, gallery caption, formatted-only semantics |
| F12 | Per-message encryption/trust/sender device metadata | Worker retains encryption provenance for validation; message model does not expose trust status | Separate from existing room trust/recovery UI; product choice about per-message indicators |
| F13 | Long/empty/control-character/bidi/combining/emoji/CJK bodies | Native text layout is used; no audit-wide adversarial payload suite found | V: bounded layout, selection/copy fidelity, zero-width/RTL/control handling, narrow terminals; no vulnerability claim from this audit |
| F14 | Animated GIF/WebP/sticker | Image normalization produces static PNG | Animation is a feature gap, not failed static decoding; decide explicit static indicator |

F02–F05 and F08–F12 are C findings about absent semantics, not proof that their
plain-text fallback is always unreadable. The protocol baseline for formatting,
spoilers, and captions is linked from [instant messaging](https://spec.matrix.org/v1.19/client-server-api/#instant-messaging).

## State events and non-timeline boundaries

State display defaults to enabled (`TunablesConfig::values`), and can be disabled
with `state_event_display`. These rows describe summaries when enabled; sidebar,
membership, permissions, and SDK state updates have independent consumers.

| State family | Current summary support | Remaining work |
| --- | --- | --- |
| `m.policy.rule.room/server/user` | Entity/recommendation/reason; redacted summary | Dedicated visual coverage and wrapping |
| `m.room.avatar`, `canonical_alias`, `create`, `encryption`, `guest_access`, `history_visibility`, `join_rules` | Specific original/redacted summaries | Check unchanged values, absent previous state, reasons and room-version differences |
| `m.room.member` | Join/leave/invite/ban/kick/knock/profile transitions; redacted summary | Transition fixture matrix; unknown/invalid state key and long identity rendering |
| `m.room.name`, `topic`, `pinned_events`, `policy`, `power_levels`, `server_acl`, `third_party_invite`, `tombstone` | Specific original/redacted summaries; some generic change text | Rich details/actions absent, including event-linked pinned list and room-upgrade navigation |
| `m.space.child/parent` | Summary; separate Space sidebar support | Child removal currently uses generic “added” summary; confirm desired removed/updated wording |
| Beacon info, call membership, member hints extensions | Summary only | Does not imply live location or call support |
| `m.room.image_pack`, retention extension | Typed but generic unknown-state summary | Add useful summary or record deliberate generic fallback |
| Feature-disabled state types and unknown/custom state | Generic unknown-state summary if deserializable | No structured details; keep enabled versus generic behavior explicit |

Two source-level summary issues deserve small regressions before fixes:
`body_cow_state` describes an unchanged canonical alias as removed, and the
SpaceChild branch says “added” without examining whether the link was removed.
These are code observations, not reproduced server reports.

The JSON catalog lists every named state type, including disabled types and
aliases, instead of treating this grouped table as an exhaustive wire-name list.

| Other stream | Rendering boundary |
| --- | --- |
| `m.typing` | Typing indicator, expiration covered by projection tests; not a message card |
| `m.receipt` | Public read indicators/readers UI; private receipts not shown as other users' public receipts; threaded scope has dedicated tests |
| Room/global account data | Tags/direct rooms/read state/preferences and SDK data; not ordinary chat content. Full account-data feature audit is out of scope |
| To-device keys/secrets/verification | SDK/security flows, not chat cards; absence of cards is not evidence of missing encryption/verification |
| Presence | Separate user/room presentation; not a chat event. Full presence UI coverage not established here |

## Entry points and lifecycle coverage

| ID | Surface / transition | Current contract | Gap or required expansion |
| --- | --- | --- | --- |
| L01 | Initial/live sync; back-pagination; reconnect/reset | SDK event cache owns remote order; application projection applies authoritative updates | Existing tests cover order/skew/overlap/reset; new content fixtures must use these paths too |
| L02 | Local echo → ack → remote echo; queued/failed send/restart | Stable transaction/event identities, queue status, retry/cancel | Existing protocol/PTY coverage; reply preview metadata for local echo and reconciled echo needs new cases |
| L03 | Late decryption / redaction / relation before target | Existing UTD replacement and deferred relations | Add quote refresh/invalidation; never retain redacted original in a reply preview |
| L04 | Focused history older/newer/latest, retention eviction, offline restart | Bounded history/cache-first corridor; draft/scroll identity preserved | Reply jump should reuse lifecycle ownership. Cached latest contiguous segment is not all historical events |
| L05 | Thread view | Separate thread projection; known scope preserved through redaction | Reply-to-thread versus thread-root identity, partial counts, unloaded root and return navigation |
| L06 | Loaded-conversation search | Filters projected `body`/sender locally | Not full server history search; no formatted/quote-aware search semantics |
| L07 | Pinned event fetch | `pinned_load_one` accepts room-message, encrypted, sticker, and state; rejects poll/other message-like events | Existing store lookup tests do not prove pinned UI. No pinned list/action found in native frontend; do not count fetching as a user-facing feature |
| L08 | Desktop notification body | Separate content switch; body strings for text/notice/emote; media/poll/sticker labels; optional thread prefix | Gallery/custom types use Debug-formatted unknown-msgtype fallback; reply fallback is not stripped here; spoiler-aware preview policy absent. Inspect payload handling before reuse |
| L09 | Image/media fetch failure, corrupt media, retry, offline cache | Bounded loaders, descriptor checks, text fallback, retry, cached assets | Existing strong image/video tests; generalize to audio/location/reply states without unbounded background work |
| L10 | Narrow terminal, graphics-disabled, modal, keyboard/pointer | Existing text/media/modal/focus behavior tested in slices | Every new preview/control must preserve draft, focus, wrapping, graphics cleanup, and keyboard parity |

References: [timeline contract](../../architecture/timeline-contract.md), [retention contract](../../architecture/projection-retention-contract.md),
[offline focus limits](../../architecture/offline-focused-history.md), [terminal case registry](../../../tests/terminal-harness/cases.json).

## Existing evidence and missing fixtures

This mapping records inspected tests, not a fresh execution result. Earlier
validation counts in other documents belong to their stated commits/runs.

| Layer | Existing evidence inspected | Does not establish |
| --- | --- | --- |
| Decode/model/SDK | `timeline_projection_tests.rs`, `timeline_contract_tests.rs`, worker tests, `base.rs` tests | Native rendering of every content/relation combination |
| Poll model | `poll_validation_tests.rs`; `message/poll.rs` text fallback tests | Interactive polls or a terminal-rendered poll fixture |
| Text/widgets/actions | `message_presentation_tests.rs`, `links.rs` tests, `message_interaction_tests.rs`, reaction tests | Real incoming HTML, rich reply preview, unsupported-event placeholder |
| Media/widgets | Backend media/runtime gallery tests, preview/expanded-image/gallery/video UI tests | Every sticker/audio/location format or all codecs |
| Real PTY | `timeline`, `history_windows`, `galleries`, image/video/receipt/upload targets registered in `cases.json` | Comprehensive message-type catalog conformance |
| Real server | Disposable Tuwunel integration, including encrypted history and focused threads | All homeservers, all reply types, or full native presentation |

No central table-driven fixture inventory currently connects every catalog entry
to decode, projection, visible output, interaction, and lifecycle assertions.
Do not mark a case fully covered merely because a test name contains “reply”:
several existing tests prove sending a reply or preserving a draft, not displaying
the received message's quoted context.

## Proposed validation inventory

These are **planned fixture groups**, not implemented tests. Each fixture should
declare wire event(s), expected disposition, projected semantics, visible text,
allowed actions, and tests at the relevant layers. Valid cases need deterministic
synthetic senders/rooms/media; invalid cases need an explicit fallback or rejection.

| Group | Required cases | Current starting point |
| --- | --- | --- |
| A: catalog disposition | Every JSON message-like entry/alias and room-msgtype branch; unknown top-level/type/relation; every enabled state summary and generic fallback | Catalog snapshot and switch inspection only; no exhaustive executable suite |
| B: replies | Loaded target; target before/after window; fetched/offline target; media/gallery/sticker/poll/state target; nested reply; missing/inaccessible/UTD/redacted/unsupported target; invalid/cross-room/self/cyclic reference | Model strips fallback; preview/navigation absent |
| C: reply transitions | Local echo reconciliation; target edit/redaction/decryption; reply edit/redaction; history reset/eviction; account/room/thread switch; stale fetch; cancel; return to origin | Existing identity/retention tests can support new cases |
| D: reply normalization | Text/notice/emote/custom/media; plain and HTML fallback; no fallback; misleading fallback versus actual event; thread `is_falling_back` true/false; reply to a reply | Existing Text-strip unit tests only cover a subset |
| E: formatted content | Plain literal text; supported HTML tags; nested/unknown/malformed HTML; labels versus href; mentions; code/quotes/tables; spoilers; inline images/math; formatted captions | Literal-body/link widget tests; rich semantic projection absent |
| F: media | All ordinary types, filename/caption permutations, plain/encrypted source and thumbnail, missing info, corrupt/oversize/unsupported source, edited source, sticker animation, mixed/empty/malformed gallery including unsupported items after fourth | Existing image/video/gallery suites are reusable |
| G: relation aggregation | Edit/reaction/poll relation before and after target, multiple valid/invalid relations, redaction, bundle-only summaries, reset/reload, unloaded thread counts | Strong individual model tests; bundle-only/native coverage needs expansion |
| H: secondary surfaces | Same content in timeline/thread/search/pinned fetch/notification; unavailable pin; gallery notification; unsupported event; redaction; action availability for each content class | Separate implementations; no shared parity table |
| I: native behavior | Wide/narrow/text-only/graphics terminal, long/empty/Unicode/RTL bodies, pointer and keyboard quote activation, draft/selection/scroll preservation, modal cleanup | Existing widget/PTY helpers; content-wide matrix missing |

Avoid an unbounded Cartesian product. Enumerate every base disposition, then
combine high-risk axes: reply × target kind × availability; reply × lifecycle;
media × encryption × edits; formatting × spoilers × secondary surfaces. Every
known omission should have an expected fallback fixture so unsupported content
cannot silently regress to a blank card.

<a id="recommended-planning-order"></a>

## Original recommended planning order (historical)

The priorities below were recommendations at `b7e014c`, not the current queue or approved release
scope. “Complete” means the stated acceptance evidence exists, not just a new UI.

| Work item | Priority | Scope and acceptance | Dependencies |
| --- | --- | --- | --- |
| P01: explicit content/disposition contract | First | Add executable catalog fixtures and semantic projection/capabilities. Distinguish visible, aggregated, intentionally hidden, unsupported, invalid; prevent unclassified SDK additions | JSON baseline; decide which signalling/control events remain hidden |
| P02: reply context and target navigation | First | Target identity + bounded type-aware excerpt + availability states; clickable/keyboard activation; load target context and focus/highlight event; return to origin; preserve drafts; refresh on edit/decrypt/redact; cancel stale work | Existing history ownership and cache primitives; new arbitrary-event focus intent and preview projection |
| P03: visible fallbacks and action correctness | First | Unknown user content never appears blank/disappears without policy; malformed known content handled deliberately; capability checks align with actual backend target support | P01; distinguish user content from protocol-only events |
| P04: formatting and spoiler policy | Next | Preserve plain literal behavior; carry sanitized rich semantics; support a chosen terminal subset; spoiler-aware quote/notification/copy/search behavior; retain actual hyperlink destinations | Shared content representation used by P02 and secondary surfaces |
| P05: secondary-surface parity | Next | Explicit pinned UI decision, poll pin handling, safe meaningful gallery/custom notification text, reply-aware notifications, consistent link handling | P01/P03; P04 for rich/spoiler policy |
| P06: audio/voice, location, mixed galleries | Next, individually scoped | Audio playback/metadata; location descriptor and useful action; discoverable full gallery item list with per-item controls; static-animation policy | Separate bounded media services/capabilities; do not assume video controls solve audio |
| P07: richer relations and summaries | Next | Edited badge/history decision; server summaries versus loaded thread counts; bundle-only relations test; custom image emoji; event-linked verification/poll capabilities | P01; SDK behavior probes where marked V |
| P08: optional communication features | Product decision | Poll voting/creation/closure, call history/calling, live locations, extensible event rendering, richer state details | Explicit feature scope; clear fallback remains required even if deferred |
| P09: compatibility and runtime closure | Per slice | Run focused unit/model tests + real widgets + registered PTY case; real-server probes for context/relations behavior; record platform scope | No personal profiles or credentials; isolated fixtures and bounded drivers |

P01 and P02 can share a small first implementation slice. P02 does not require
implementing all HTML or every Matrix event. It does require distinguishing an
unavailable target from an ordinary body and retaining the real target event ID.
Do not copy reply fallback text as authoritative target content when a target
event is available; define honest behavior when it is not.

<a id="decisions-to-settle-before-implementation"></a>

### Original decisions to settle (historical)

1. Quote size and media summaries; preview expansion versus direct jump; return
   affordance; treatment of replies within threads and thread fallback relations.
2. Automatic versus on-demand target fetching, account-scoped bounded caching,
   recursion/cycle limits, and retry/error presentation.
3. Which unsupported events deserve a visible card versus a compact room notice,
   and which protocol/control events remain hidden.
4. Terminal formatting subset and spoiler policy across all excerpts/surfaces.
5. Whether pinned-message UI, interactive polls, audio playback, and call history
   belong to the next milestone or explicit deferred feature scope.

## Keeping the audit current

Update the current disposition above, the implementation plan and catalog when changing event dispatch, Ruma/SDK versions
or feature flags, message projection, rendering/actions, or secondary surfaces.
Keep the original baseline findings and historical evidence intact; add explicit
supersession and new-source evidence rather than silently changing their meaning.
The catalog snapshot records source version, baseline revision, aliases, feature
requirements, resolved features, and timeline disposition. Its non-timeline
entries are inventory only, not implementation verdicts.

Reproduce dependency resolution with
`cargo metadata --locked --offline --format-version 1`; inspect the resolved
`ruma-events` node and its published `src/enums.rs` and `src/room/message.rs`.
Compare every named entry, alias and feature gate with the JSON snapshot, then
trace changed cases through the source functions listed above. Update the
snapshot deliberately when the protocol baseline changes. The executable drift
gate now checks names, aliases, feature gates, enabled features, message branches
and classified dispositions in CI. This is inventory validation, not proof of
rendering support:

```sh
cargo metadata --locked --offline --format-version 1 > target/message-catalog-metadata.json
cargo run -p ode-test-driver --locked --bin verify-message-catalog -- \
  --metadata target/message-catalog-metadata.json
```

For each implementation slice, attach precise fixture/test names and execution
results to its audit IDs, including unsupported states and platform limitations.
Register routine ignored terminal scenarios in `cases.json`, as required by
[CONTRIBUTING](../../../CONTRIBUTING.md). Documentation-only audit validation checks
catalog completeness, local source references, JSON validity and diff hygiene;
it does not substitute for runtime feature validation.

### Validation of this audit

The documentation pass compared all 114 catalog entries against the pinned Ruma
source, including aliases and feature gates, and checked the resolved features
against offline Cargo metadata. All 12 room-message branches match the pinned
`MessageType`. The 26 typed state entries resolve to 24 explicit summaries and
two generic summaries. Local Markdown links and catalog source references resolve;
whitespace checks pass. No application code changed, and no application tests,
personal-profile checks, terminal runs, or new real-server experiments were
performed. The V items remain open validation work for implementation planning.

The executable catalog comparison caught a whitespace-sensitive omission in the
initial extraction: to-device `m.secret.request`. The corrected total is 114
named entries (21 to-device); this changes the boundary inventory, not the chat
rendering assessment. The parser regression covers whitespace variation.
