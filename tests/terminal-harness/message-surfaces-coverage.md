# Received message surface parity fixtures (S6)

Source: `tests/message_surfaces.rs`, with local `tests/support/message_surfaces.rs` builders.
All identities, rooms, media and URLs are synthetic. These ignored cases require a fresh prebuilt
application; source presence is not evidence of runtime success. The coordinator owns registration,
serialized compilation/native execution, exact source/binary identity and acceptance records.

| Exact case | Required native observations |
| --- | --- |
| `received_message_readers_reactions_navigation_preserves_anchor_and_draft` | A **received** message opens anchored Message; Readers and Reactions have Message as their parent, while direct timeline Reactions has Members as its parent. Exact Matrix-ID filtering disambiguates equal display names. Filter Escape clear/leave, slash focus, Back, context hide/reopen, wide/narrow migration and one Close per surface preserve the draft. Selection changes do not retarget inspection. An accepted edit shows Edited; redacting its final replacement restores the original and clears Edited. |
| `received_mixed_gallery_details_include_every_item_and_reject_changed_targets` | A six-item received gallery lists image/file/audio/video/unsupported/image in order with MIME/byte size/dimensions/duration facts. Unsupported arbitrary body is absent. At short/narrow size, bounded Tab navigation reaches the sixth image via shared focused action prefix; opening requests its own source. A legacy chooser opened before parent redaction is visibly invalidated before another Enter; neither fresh media HTTP nor a cached viewer may open from that old target. Removed attachment details disappear. |
| `received_thread_bundles_and_loaded_children_keep_truthful_counts` | Bundle-only `unsigned.m.relations.m.thread.count=37` never becomes an invented retained total. Delivered remote child one yields 1 loaded replies; overlapping child deliveries yield 2, not a sum of bundle and child counts. A visible unrelated event fences completion of duplicate projection, and the inspector stays anchored to the root. A full bundle-only resync after restart must not promote the bundle count. Each process has its own draft canary; drafts are not claimed to persist across process restarts. |
| `received_reaction_participants_follow_live_changes_and_identity` | Multiple received emoji/custom-key reactions retain Matrix IDs, including participants with equal display names. Matrix-ID query survives narrow resize. Live relation redaction removes the matching participant while retaining the literal query; Escape reveals remaining participants and Back restores Message. The custom image reaction is textual and performs no media HTTP. No own reaction/send/redaction HTTP is dispatched by participant inspection. |

Every scenario requires its current unsent draft and zero message sends. Wide context extraction
uses actual vt100 cells, never UTF-8 character offsets, so emoji cannot shift panel boundaries.
Participant matching distinguishes a query displayed in the input from a real matching ID row by
requiring both occurrences. Exact action focus uses the shared visible `› ` prefix rather than
hardcoded theme colors. Native gallery checks cover a source request and stale cached-viewer
rejection, not exact pixels (the existing gallery/graphics cases own that evidence).

The fixture server already supports raw timeline events, incremental edits/redactions/reactions,
public receipts and thread relation routes. No generic server API or new model is defined here.
Root must register all four exact names in `cases.json` after integration.

## Complementary evidence and limits

- Notification payload safety, concealed summaries, metadata budget/control stripping and unknown
  fact omission need backend unit evidence; a native UI fixture does not capture host notifications.
- Pending local echoes must not inflate loaded remote reply counts; that needs backend/model
  evidence. Native scenarios deliberately never send the canary to manufacture a pending event.
- Pinned SDK bundle normalization must be probed in backend tests. The native contract remains
  loaded-only and does not claim authoritative server totals, complete relation fetches or pins.
- Direct stale detached callbacks and forged cross-account/full-room-and-thread actions need
  widget/backend checks. Native chooser invalidation cannot invoke an already detached callback.
- No new participant actions, custom emoji image renderer, audio/video gallery playback, location
  actions or downloads are implied; richer non-image controls remain S7.
- Runtime platform results, Light/Dark/Auto visual review and source/binary hashes must be recorded
  by the coordinator after actual execution. This document does not claim those checks passed.


## Executed local acceptance

All four cases pass within the full **55-case** registered native run on macOS:
`target/s6-acceptance-native-driver.log`. The [S6 manifest](../../docs/history/baselines/2026-11-23-message-presentation-s6.json)
records exact application hashes and every per-case proof. Complementary workspace tests cover
accepted edits, notification payloads, actual pinned SDK bundle provenance, pending sends,
pre-queue stale-media rejection, detached controls, painted compact filters, unique Tab order,
viewer return and scoped overlay retention. Other platforms and deferred features are not claimed.
