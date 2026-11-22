# Element X gallery rendering follow-up

Status: **Deferred compatibility bug**, recorded on 2026-11-21. Receiving gallery
media is separate from the first Wave 4 backend-library slice. This document
does not claim the user's event was reproduced or change rendering behavior.

## Report and evidence

The user reports that sending multiple files produces a photo gallery in Element
X, while ode displays no media. The sender platform, app version, event JSON,
caption, and encryption state have not been captured. No personal account or
credentials were accessed for this investigation.

Element X has an actual gallery message format in addition to separate image
events. Its iOS `TimelineProxy.sendGallery` calls the Rust SDK gallery API with
the item list and an optional caption. Element X's documented feature list also
lists gallery rendering and experimental gallery sending. These establish a
supported upstream path, not which path produced this particular report.
[iOS sender source](https://github.com/element-hq/element-x-ios/blob/develop/ElementX/Sources/Services/Timeline/TimelineProxy.swift),
[Element X feature status](https://github.com/element-hq/element-meta/issues/1915).

MSC4274 defines one `m.room.message` containing an ordered `itemtypes` array.
The proposed stable type is `m.gallery`; the current unstable identifier is
`dm.filament.gallery`. Each entry uses `itemtype` and the corresponding ordinary
media fields. The proposal remains open at review time, so implementation should
follow the deployed unstable form rather than assume a finalized stable schema.
[Proposal and current status](https://github.com/matrix-org/matrix-spec-proposals/pull/4274),
[format definition](https://github.com/Johennes/matrix-spec-proposals/blob/johannes/msgtype-galleries/proposals/4274-inline-media-galleries.md).

Synthetic example of an unencrypted, captionless gallery:

```json
{
  "type": "m.room.message",
  "content": {
    "msgtype": "dm.filament.gallery",
    "body": "",
    "itemtypes": [
      {"itemtype": "m.image", "body": "first.png", "url": "mxc://example.org/first"},
      {"itemtype": "m.image", "body": "second.png", "url": "mxc://example.org/second"}
    ]
  }
}
```

Ruma provides `GalleryMessageEventContent` and `GalleryItemType` behind
`unstable-msc4274`, including image, video, file, audio, and custom items.
[Ruma gallery types](https://docs.ruma.dev/src/ruma_events/room/message/gallery.rs.html),
[message-type dispatch](https://docs.ruma.dev/src/ruma_events/room/message.rs.html).

## Confirmed local gap

Audited ode revision: `e70b50f`, before the Wave 4 extraction.

The paths below identify that audited revision. In the current layout the media
extractors live in [`src/backend/media.rs`](../src/backend/media.rs), and message
projection lives in [`src/backend/runtime.rs`](../src/backend/runtime.rs).
`src/frontend/media.rs` now contains native picture construction only. The
architecture extraction does not add gallery receiving/rendering support.

- The vendored SDK already exposes optional `unstable-msc4274` support, but ode's
  workspace manifests do not enable it. Ruma 0.35.1 therefore treats that msgtype
  as custom content and retains its body/data instead of typed gallery items.
- `src/frontend/media.rs::attachment` and `original_attachment` accept stickers
  or individual `MessageType::Image` content. The video extractor similarly
  accepts one video. Neither traverses gallery items.
- `src/frontend/backend.rs::attachment` exposes only individual audio/file/image/
  video sources. `message_body` adds attachment labels only for those types.
  `src/message/mod.rs::body_cow_content` otherwise returns the message body.
- The vendored SDK's `src/send_queue/upload.rs::send_gallery` uses an empty
  caption/body when no gallery caption is supplied. A custom gallery with that
  body consequently has neither projected media nor a useful textual fallback.

These source paths explain the reported symptom if the event is an MSC4274
gallery. That remains a likely cause until a sanitized payload or deterministic
fixture confirms it. Separate ordinary `m.image` events grouped visually by a
client would be a different bug and should not be assumed to use this format.

## Bounded implementation proposal

First add a synthetic received-gallery regression and a visible fallback for
unsupported or empty-caption media collections. Then enable the existing SDK
type support and project ordered gallery items through the existing media cache,
encrypted-media fetches, image/video viewers, and download actions. Preserve one
Matrix event for replies, reactions, receipts, edits, and redactions; individual
media controls need a distinct item address within that event. Start with a clean
list/grid that fits the terminal and retains keyboard selection. Receiving support
does not require adding gallery composition/sending in the same change.

Acceptance coverage should include:

- Captionless and captioned two-image galleries both show useful content, in
  sender order; ordinary single-image messages remain unchanged.
- Mixed image/video/file items use appropriate controls, including keyboard
  focus, open/view, download, and an understandable unsupported-item fallback.
- Encrypted item sources use SDK decryption and the existing cache; revisiting
  and offline restart reuse valid cached previews without mixing item sources.
- Gallery edits/reordering, redaction, sync overlap, historical reload, and delayed
  decryption update the same event correctly without stale previews or duplicates.
- Large galleries have bounded preview work and layout. One corrupt or unknown
  item leaves the remaining items and caption accessible.
- The terminal fixture registers any new routine ignored case in
  `tests/terminal-harness/cases.json`; isolated synthetic data provides the
  reproduction without accessing a personal room.

Validation of this follow-up: source inspection only. No application or Cargo
tests were run and no claim is made that gallery support is implemented.
