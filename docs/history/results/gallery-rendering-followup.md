---
kind: results
status: historical
---

# Receiving Element X galleries

Implemented and validated in isolation and after integration, 2026-11-22.
Sending a gallery remains outside this change.

Current update (2026-11-24): S6 adds a complete ordered attachment list and media
facts in the inspector, including non-images beyond the four inline previews.
S4 provides deliberate invalid-content fallbacks when typed ingestion fails.
Per-item non-image playback/download remains S7; sending galleries remains S8.
See the [current plan](../../planning/message-presentation.md#remaining-work) and
[S6 acceptance](../baselines/2026-11-23-message-presentation-s6.json).
The contracts, limitations and validation below describe the initial gallery
implementation at its stated revision; they are historical, not today's backlog.

## Format and original report

The user reported that a multiple-photo message appeared as a gallery in Element
X but had no visible media in ode. No personal room, credentials, or payload was
accessed. A deterministic synthetic MSC4274 gallery exercises the source gap.
It does not establish which Element X version or event produced the original report.

Element X iOS `TimelineProxy.sendGallery` calls the Matrix SDK gallery API. MSC4274
represents this as one `m.room.message`, with unstable message type
`dm.filament.gallery`, optional caption in `body`, and an ordered `itemtypes`
array. Entries use `itemtype` instead of `msgtype` and ordinary media fields.
[iOS sender source](https://github.com/element-hq/element-x-ios/blob/develop/ElementX/Sources/Services/Timeline/TimelineProxy.swift),
[proposal](https://github.com/matrix-org/matrix-spec-proposals/pull/4274),
[format definition](https://github.com/Johennes/matrix-spec-proposals/blob/johannes/msgtype-galleries/proposals/4274-inline-media-galleries.md).

```json
{
  "msgtype": "dm.filament.gallery",
  "body": "",
  "itemtypes": [
    {"itemtype": "m.image", "body": "first.png", "url": "mxc://example.org/first"},
    {"itemtype": "m.image", "body": "second.png", "url": "mxc://example.org/second"}
  ]
}
```

The workspace enables the SDK's existing `unstable-msc4274` feature. Previously,
Ruma treated this as a custom message type and ode projected neither its image
items nor a fallback for its empty body. No SDK source patch is required.

## Projection and interaction contracts

`src/backend/media.rs` projects ordered gallery items; `runtime.rs` retains the
caption or supplies `[Gallery: N items]` when it is empty. Images retain their
original and thumbnail metadata, including complete encrypted-file descriptors.
File, audio, video, and unknown entries have explicit textual fallbacks directing
the user to another client. Per-item non-image playback/download controls and
gallery composition are follow-up work. The whole event deliberately does not
advertise a single ambiguous attachment download.

`ImageTarget` contains the real room/event ID and an optional item ordinal.
Ordinary images and video posters use no ordinal. A gallery item uses its original
position in `itemtypes`, including gaps for unsupported items. Replies, reactions,
receipts, and threads still target the one parent Matrix event. No synthetic event
IDs are introduced.

A single message card contains up to four inline gallery items. Image items count
individually toward the existing twelve automatic preview slots. Larger galleries
have a **View all N images** control. Message actions and the command palette's
**View image** action open the compact **Gallery images** chooser when there is
more than one image. Arrow keys and Enter choose an item; a thumbnail click opens
that particular item directly. Escape closes the viewer without submitting or
clearing a conversation draft.

Preview requests, pending originals, and UI cache keys include the item ordinal.
Completions must also match the full current media descriptor, so edited or
reordered items cannot paint an old source into a reused slot. Redacting/removing
an item clears its preview and closes stale viewer/chooser state. Native image
visibility follows the existing modal suspension and placement cleanup path.

The existing backend queue, decoder concurrency, image LRU/byte limits, and
persistent source-based cache are unchanged. The on-disk cache remains scoped to
the account/homeserver and full media source/keys/request geometry, allowing reuse
across positions and offline restarts without leaking between accounts.

Ruma's typed deserializer still requires a structurally valid known media item.
An unknown item type with a body gets a visible fallback; a malformed known item
(such as an image missing both URL and encrypted file) can invalidate the typed
gallery. This change does not introduce a second permissive protocol parser.

## Validation

The final integrated source `77c8004` passes 800 workspace tests, strict Clippy,
the no-desktop build, real Tuwunel integration, all 40 macOS terminal cases, and
all 39 applicable Linux cases. See [the comprehensive review](../reviews/hardening-review.md) for related
edit-validation fixes and the final native validation record.

The workspace run passed 786 tests (zero failures, 57 ignored). Six added focused
regressions cover ordered
captioned/captionless/empty/mixed galleries, encrypted source projection,
per-item routing, stale callbacks, bounded inline work, and keyboard selection.
The registered real-PTY scenario `galleries/gallery_items_keep_distinct_pixels_keyboard_viewers_parent_actions_and_offline_cache`
passed with exit 0 and no leftover descendants, including a final assertion that
a keyboard reply refers to the real gallery parent event. It checks actual
Kitty pixel colors for two independent items, modal occlusion, keyboard viewing,
draft preservation, and persistent offline-cache restoration. The proof is
`target/gallery-terminal-parent-reply/galleries--gallery_items_keep_distinct_pixels_keyboard_viewers_parent_actions_and_offline_cache.json`
in the coordinator checkout. Logs are `/tmp/ode-gallery-workspace.log` and
`/tmp/ode-gallery-terminal-parent-reply.log`. Strict workspace Clippy and pinned
formatting also passed. Final integration revalidates the combined source.
