---
kind: contract
status: accepted
---

# S6 message surfaces contract

Base: S5 acceptance at `e50925d`; frozen S6 contract `0093d6b`. S6 now passes local
acceptance; [the S6 manifest](../../history/baselines/2026-11-23-message-presentation-s6.json) records
executed checks and limits. The contract alone is not runtime evidence.
The coordinator freezes shared types before backend, frontend and fixture worktrees branch.
Use shared theme tokens and action components; retain the minimal Reply/React/More timeline.

## Shared facts

`MessageItem.metadata: MessageMetadata` contains `edited: bool`, bounded `event_type: String`,
`message_type: Option<String>` and `media: Option<MediaMetadata>`. Edited means an accepted
active replacement, never an unsigned bundle hint. Removing/redacting the final replacement
must clear it. Unknown facts are omitted rather than guessed.

`GalleryItem.metadata: Option<MediaMetadata>` preserves the existing parent event identity and
ordered `index`; an ordinal is not a child Matrix event. `MediaMetadata` has typed `kind`
(Image, Video, Audio, File, Other), optional MIME, byte size, width, height and duration in ms.
Type/MIME strings are bounded to 128 UTF-8 bytes at character boundaries, stripped of terminal
controls. No source URL, encryption fields or raw JSON enter these details. Unsupported gallery
items use controlled labels, never raw arbitrary bodies. Snapshot equality includes metadata.

`MessageItem.replies` remains a retained **remote** child count. Exclude local pending sends.
Label it **N loaded replies**, never a server total. Bundle-only relation behavior is explicitly
probed against the pinned SDK; authoritative server totals require future query/invalidation
ownership. Missing children do not prove a thread has no replies. Existing ReactionItem/ReadBy
models retain stable Matrix participant IDs; no new participant identity abstraction is needed.

## Context surfaces

Members, anchored Message, Readers and Reactions share page ownership and navigation. Find
remains separate. Message → Readers/Reactions records Message as parent; direct timeline
Readers/Reactions has Members as parent. Back changes page; closing returns focus to the opener.
Keep one Close per surface, at the shared top-right position in the panel and shared modal
controls at narrow widths. Remove the inspector's duplicate body Close.

Preserve target, parent, filter, scroll and disclosure through hide/reopen and width changes.
A conversation/account change clears the old message surface. Resolve full ViewKey (room AND
thread), event/transaction identity and current descriptors before retained actions execute.
Stale participants/media must not dispatch using only a name/index or an old captured descriptor.
Do not add participant actions merely to satisfy a test; current textual participants stay textual.

Use Message/Readers/Reactions titles and shared **Back**, **Members**, **Close** descriptions.
Noneditable bodies support existing scroll/half-page keys, Tab controls, Ctrl+H chat focus and
`b` parent. Readers/Reactions support `/` filter; Escape in a filter clears text, then leaves the
filter, then closes the surface. Preserve the current draft and measured timeline viewport.
Provide full wide/narrow/short-height keyboard access, with normal Help/palette invocation.
As in the disclosure design, the ordinary Members panel can remain hidden at narrow widths;
Back from a directly opened participant page then restores Members state and chat/opener focus.

The inspector shows edited status, ordered attachment details, applicable Readers/Reactions
links and loaded reply counts. Technical event/message type stays under More details. Every
attachment is reachable from the inspector, including entries beyond the four inline previews.
Use **Attachments (N)**, **Attachment N · Kind**, and **View image N** for supported per-item
image actions. Unknown/unsupported entries remain honestly labeled and have no invented action.
S7 owns new non-image playback/location/download controls; S6 does not fake those capabilities.
Remote colors do not override theme colors. Custom-image reactions retain safe textual identity;
rendering custom emoji images is separately scoped, not implied by a Reactions participant page.

Notifications use controlled gallery counts/kinds and bounded concealed text. Unknown/custom
content never becomes Debug output. Host notification payloads need unit evidence; native UI
fixtures cannot independently prove them.

## Lanes and acceptance

This section records the completed S6 execution arrangement. It is not an active
worktree assignment; new slices freeze a new contract from current integration.

- Coordinator: shared model, module/registry wiring, docs, integration and all heavy builds.
- Backend: runtime/media/message/edit/notification projection and backend regressions. No frontend
  or shared-model edits without a separate coordinator contract update.
- Frontend: ui, inspector, Readers, Reactions, focus/help/commands and frontend regressions. No
  backend production/model edits.
- Fixtures: new `message_surfaces` native target, local support modules and coverage mapping.
  No production code, shared fixture root, registry or model edits.

All lanes start at the exact compiled contract commit in fresh S6 worktrees. No lane runs Cargo
or native tests concurrently; root owns serialized compilation, workspace/Clippy/headless/fmt,
registered native cases, disposable-server checks and release. Native data stays synthetic, with
owned process/container/profile cleanup. Do not reset/delete unrelated worktrees or caches.

Required evidence: parent/back/filter/Escape, hide/reopen, wide/narrow/short-height migration,
anchored identity across live updates/selection, account/thread changes, stale actions after
edit/redaction, all gallery entries, edited removal, bundle-only vs loaded thread counts,
notification safety, draft/viewport preservation and Light/Dark/Auto visual review. Exact results,
source/binary identities and remaining limitations belong in the execution record.
