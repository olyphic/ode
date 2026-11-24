---
kind: design
status: partial
---

# Message presentation and progressive disclosure

Status (reviewed 2026-11-24): **core interactions delivered through S6; broader
media and optional-feature rows remain design intent.** Originally proposed
2026-11-22 from `b7e014c`; latest local acceptance is `b11d8f0`. The
[execution record](../history/results/message-context-results.md) and acceptance manifests establish
what was actually tested; this design alone does not.

| Design area | Current status |
| --- | --- |
| Anchored inspector, reply preview/resolution/follow/back, scoped `i`/`o`/`b` | Delivered S1–S3 |
| Deliberate unsupported/invalid fallbacks and capability gating | Delivered S4 |
| Bounded rich formatting and explicit spoiler disclosure | Delivered S5 |
| Message/Readers/Reactions navigation, complete gallery details and accepted edited/media facts | Delivered S6 |
| Audio/voice, static locations and non-image gallery actions | Planned S7; media rows below describe intended controls |
| Interactive polls, calls/live locations, gallery sending and pins | Optional S8/product scope |
| Reaction-chip `+N` cap and timeline edited badge | Design follow-ups; current timeline shows all reaction groups, and Edited is in the inspector |

Use the [current remaining-work list](message-presentation.md#remaining-work)
for priorities, rather than treating every sentence below as a delivered feature.
The [audit](../history/audits/matrix-rendering-audit.md) preserves the original gap inventory.

Use the [implementation plan](message-presentation.md) for worktree lanes,
dependencies, initial resource/layout defaults, and completion checks. Its defaults
resolve the first-review choices below for starting implementation.

## Design rule

The conversation should explain what happened without requiring the context
panel. The panel expands an explicitly chosen message. A viewer handles media
that needs space or playback controls. The action menu holds less common actions.

Use normal terminal background, restrained spacing, muted metadata, and accent
for selection/focus. Avoid individual message boxes, permanent toolbars, rows of
status icons, and empty detail sections. A detail being supported does not mean
it must be visible on every message.

## What appears at each level

| Content | Timeline: enough to understand | Context panel: explicitly inspect | Viewer / action menu |
| --- | --- | --- | --- |
| Text | Body with supported formatting; existing sender/time grouping | Full sender ID, exact time, meaningful status, optional technical details | Copy text/link; edit own supported message |
| Reply | One muted line: `↳ Alice: short excerpt`, above reply body | Full original preview, author/time, availability explanation, Jump to original | Follow original and return; no recursive stack of quoted previews |
| Thread | Compact `N replies` or `Thread` affordance on root | Thread summary and Open thread; distinguish loaded count from known total | Existing conversation switches to thread; not a second thread reader in the panel |
| Image / sticker | Bounded image preview and caption; useful text fallback | Filename, dimensions, size if known; attachment actions | Original image viewer, zoom/pan; download |
| Gallery | Small image grid/strip using existing four-item inline bound; caption and total item count | Ordered list of **all** items, including non-images; type/name and per-item actions | Image chooser/viewer; per-item playback/download when implemented |
| Video | Poster and a clearly labeled Play control; duration when known | Name, duration, format, size; external-player option if needed | Playback, seek, mute; no autoplay |
| Audio / voice | Play/pause, duration, caption; no decorative waveform required | Seek/progress, filename/type/size, download | More detailed playback only if useful; no autoplay |
| File | Filename and known size; compact Download action | Type, size, caption, download status | Save/open actions only when supported; opening is explicit |
| Location | `Location shared` plus supplied place label; Open location | Coordinates/accuracy and timestamp if supplied | Explicit external map action; no embedded map required |
| Poll | Question, concise choices and progress/result summary respecting poll kind | Full choices/results and supported vote/end controls | Expanded poll if too large; never imply hidden results are known |
| Reaction | Compact chips, as today; own state marked | Reactions subpage with people and optional emoji filter | Chip activates own toggle; participant details are a separate action |
| Read status | Existing compact public receipt markers | Readers subpage with Here/Further ahead and filtering | No unread/delivered claims inferred from missing receipts |
| Edit | Small muted `edited` label remains a design follow-up | Accepted edited status is delivered; history only if actually available | No fabricated earlier versions |
| Undecryptable / unavailable | Brief honest label in place of content | Reason when known; applicable recovery/retry action | No diagnostic dump in the timeline |
| Unsupported user content | `Unsupported message` with useful type-specific fallback when possible | Friendly explanation and available alternative action | Technical type/ID under an explicit disclosure |
| Membership / room change | One quiet human-readable line | Relevant change details | Relevant room/member actions; signalling remains hidden or aggregated |

Hide unknown metadata rather than displaying a series of dashes. Prefer one
specific label such as “Video cannot play here” over multiple redundant badges.
Do not infer available actions solely from the presence of an event ID.

### Replies

The quote is one terminal row, truncating by rendered cells with an ellipsis.
It contains the author and a type-aware excerpt: text, image caption or “Image,”
filename, poll question, or “Message removed.” The full original stays available
in the panel. Quoting a reply shows that message's own content, not its ancestors.

The line is a focusable control with the accessible action name **Jump to
original**. Clicking it or activating it with Enter follows the target. A card's
`o` shortcut performs the same action. The whole card remains selectable text;
dragging across the quote/body must not trigger navigation.

Cache lookup should resolve loaded targets without network work. For a target
not already available locally, show `↳ Original message not loaded` with an
explicit **Load original** action. Do not automatically fetch every reply in a
long timeline. Loading and inspecting are bounded and cancellable; known missing,
removed, encrypted, unsupported, and inaccessible targets get distinct text.
Only say “not found” when there is evidence; an offline failure is not deletion.

First activation of an unresolved target loads/resolves it and, on success,
finishes the requested jump. Inspecting an unresolved target loads a preview
without moving the timeline. A failure retains the current conversation and
offers retry. Invalid/cross-room targets are not followed silently. Spoiler text
remains concealed in the quote, panel, and any loading fallback.

On a successful jump, focus and reveal the target with the ordinary selection
style. Show a small **Back to reply · b** affordance beside existing history
navigation. Returning restores the source event, viewport, and conversation;
it does not erase the composer draft or change reply/edit mode. **Latest** remains
a separate action: Back is not synonymous with Latest. Nested explicit jumps
keep a bounded history (proposed maximum 20), scoped to the active account;
account switching clears it. Ordinary scrolling creates no history entries.
Back preserves the current per-conversation draft, including edits made after
the jump; it never restores an old draft snapshot over that work.

### Actions and visual bounds

A selected ordinary message shows **Reply · React · More**, with unavailable
actions omitted. Keep the action strip attached to one selected card. Inspect,
Jump to original, Thread, Copy, Edit, and Download remain discoverable in More
and the command palette. Primary media actions are on the media, not duplicated
as permanent toolbar buttons. Failed queued sends instead show Retry/Cancel/More.

Existing reaction chips and public receipt indicators remain compact. Large
reaction lists collapse behind a `+N` control opening Reactions; do not silently
omit them. The exact chip/preview layout can adapt to width, but the full content
must remain reachable by keyboard. Expanded details never require hover.

The `+N` cap above is still design intent. The current timeline renders all
reaction groups; S6 delivered the shared participant surface, not that cap.

Plain bodies remain literal. Rich formatting is driven by explicit Matrix
format metadata and a supported sanitized terminal subset. Use typography and
indentation rather than nested borders. Concealed spoilers require an explicit
Reveal control; selecting/inspecting a message does not reveal them automatically.

## The right context panel

Keep the existing **Members** view as the room default. Add **Message** as an
explicit inspector, with **Readers** and **Reactions** as focused detail views.
Use a contextual title and small Back/Members/Close controls, not four permanent
tabs and a second navigation bar. Never show the same metadata in several sections.

An example layout (illustrative; not a pixel or cell-width prescription):

```text
Conversation                          Message · Alice

Alice                          10:42  Members              Close
↳ Ben: Can you check the photos…      Alice · 10:42
The second one looks right.           The second one looks right.
  👍 2       ✓ AB
                                      In reply to Ben
                                      Can you check the photos
                                      from this morning?
                                      Jump to original

                                      Readers     Reactions
                                      More details ▸
```

Only show applicable sections, in this order: message identity and content;
reply/thread context; media information and primary relevant actions; Readers
and Reactions links; available edit/trust details. IDs and exact technical type
go under **More details**, with explicit Copy controls. Rendering the message
again in its inspector is acceptable; duplicating the entire thread is not.

### Selection, inspection, and focus are separate

- Clicking a message selects it and exposes its compact actions. It does not
  open or retarget the panel.
- **Inspect** (`i`) opens Message for that event and focuses the panel. Repeating
  Inspect for the same event is idempotent; it never closes the panel.
- Moving timeline selection leaves the inspected event fixed. Inspecting another
  message explicitly replaces it; no pin/unpin toggle is needed.
- New messages, pagination, decryption, and edits can refresh the inspected
  event's content, but cannot change its identity, steal focus, reset its scroll,
  or expand collapsed sections. Redaction clears erased content everywhere.
- Switching conversation changes the panel to that conversation's Members view.
  Do not leave another room's message beside the newly opened conversation.
  Closing/hiding within the same conversation can retain its inspector state.
- Opening Readers/Reactions from Message records Message as its parent. Opening
  them directly from the timeline records Members as its parent. Back returns
  to that parent in the panel; it does not follow a message reference.
- Returning focus to chat preserves panel content and filter/scroll position.
  Replacing a detached widget must restore focus by stable event identity.

Readers/Reactions pages have a visible Back control. In the accepted S6 model,
Escape closes the current details surface and returns to its opener; **Back**
changes its content. Neither key cancels a reply/edit draft in the composer.
If a panel closes, retain its content until conversation/account change; reopening
with the context-panel toggle restores it. Returning to Members is always explicit
and does not require closing the panel.

At narrow widths, Inspect/Readers/Reactions open a compact scrollable dialog
using the same content, actions, target identity, and return behavior. Reuse the
existing reader width breakpoint (100 columns) as an initial implementation
reference, then verify fit at small heights as well. A normal Members panel may
remain hidden when the layout cannot fit it. Resizing must migrate the current
surface without losing its filter, scroll position, focus, or draft. Media viewers
remain separate overlays and return to the control that opened them.

## Keyboard contract

Letter shortcuts act **only when a message card or a non-editable context-panel
body has focus**, as specified below. They never intercept composer/search/filter
input, selected-text operations, or viewer keys. Controls retain their own keys.
New actions also appear in More and `Ctrl+Shift+P`; no shortcut is the only route.

### Keep established navigation

| Key | Behavior | Status |
| --- | --- | --- |
| `Ctrl+K` | Focus latest visible message | Existing; no change |
| `Ctrl+J` | Focus composer | Existing; no change |
| `Ctrl+H` | Focus rooms from chat; return to prior chat focus from panel | Existing; no change; visible Back/Return controls cover terminals without distinct Ctrl+H |
| `Ctrl+L` | Focus an already visible right panel; otherwise existing composer fallback | Existing; Inspect opens a hidden panel explicitly |
| `Ctrl+\` | Show/hide context panel, retaining its current content; reopening does not steal chat focus | Delivered S6; preserves Message/Reactions as well |
| `Ctrl+Shift+P` | Command palette | Short contextual defaults; type to search all available commands |
| `Ctrl+P` | Room/Space picker | Separate destinations from command discovery |
| `Tab` / `Shift+Tab` | Traverse controls in active surface | Existing; preserve logical order |
| `↑` / `↓`, `k` / `j` | Move message selection; scroll when panel body is focused | Existing convention; do not move selection while editing a filter |
| `Ctrl+U` / `Ctrl+D` | Half-viewport movement in messages; existing page movement in panel | Existing; scope unchanged |

<a id="focused-message-keep-existing-keys-and-add-three"></a>

### Focused message shortcuts

| Key | Behavior | Status |
| --- | --- | --- |
| `r` | Reply; retry when focused item is a failed queued send | Existing; preserve exception and show Retry in its hint |
| `e` | Choose reaction | Existing; keep despite Edit being a possible mnemonic |
| `y` | Copy message text | Existing |
| `v` | Open Readers for this message, focused | Existing; retain direct access |
| `Enter` / `Shift+F10` / `Menu` | More actions | Existing; do not repurpose Enter as Inspect or Play |
| `Space` on card | Move into its action controls | Existing; do not repurpose as global media playback |
| `x` on failed queued send | Cancel queued send | Existing; no meaning on ordinary messages |
| **`i`** | **Inspect message: open and focus Message** | **Delivered S1** |
| **`o`** | **Follow original: resolve and jump to replied-to event** | **Delivered S3; reply relation only** |
| **`b`** | **Back to the source of the last explicit message-reference jump** | **Delivered S3; only when return history exists** |
| `Escape` | Return to composer, preserving draft | Existing; does not also hide an unrelated open panel |

On a message without a reply target, `o` does not open a file, browser, thread,
or arbitrary URL. It has no alternate action; provide a quiet contextual hint if
needed. `b` with no return history likewise does not switch rooms or exit chat.
Avoid new global Ctrl-letter combinations: `Ctrl+I` can equal Tab and `Ctrl+M`
can equal Enter in terminals. Thread/Edit/Download remain named menu/palette
actions initially; they do not each need a dedicated mnemonic.

### Panel, filters, and media controls

| Context | Key | Behavior |
| --- | --- | --- |
| Non-editable panel body | `b` | Parent panel view (Readers/Reactions → prior Message or Members; Message → Members); no-op on Members |
| Non-editable Message body | `o` | Same Follow original action for the inspected message |
| Readers/Reactions body | `/` | Focus its filter; Readers convention extended to Reactions |
| Filter | Typing / `↑` / `↓` | Edit query / move to results according to existing filter convention; letters never act as commands |
| Filter | `Escape` | If nonempty, clear query and stay; if empty, return to results; do not also close surface |
| Panel body/control | `Escape` | Close details surface and restore opener; leaves composer reply/edit context intact |
| Wide panel | `Ctrl+H` | Return focus to chat without hiding or changing panel content |
| Narrow details dialog | `Escape` / Close | Close dialog and restore opener; nested media closes first |
| Focused button/disclosure/quote | `Enter` / `Space` | Activate that control; reveal spoiler only on its Reveal control |
| Focused video/audio player | `Space` | Play/pause; viewer owns seek/mute keys |
| Reaction chip | `Enter` / `Space`; `Alt+Enter` | Toggle own reaction; open Reactions participants, respectively (existing chip convention) |

Context determines which `b` history applies: in the timeline it returns from a
message jump; inside the panel it changes panel content. The Back control's label
must say **Back to reply**, **Back to message**, or **Members**, rather than leaving
that distinction implicit. In editable fields neither meaning applies.

For Escape, process the innermost active surface once: viewer/menu → filter →
details surface → ordinary chat behavior. A key handled at one layer must not
also cancel a composer draft at another. `Ctrl+Shift+P` remains available; destructive
or sending actions still require their existing interaction and validation.

The right context panel has one shared **Close** control at its top right in
room details, Message, Readers and Reactions. Closing hides the panel and returns focus to
the conversation without clearing the current draft or panel context;
**Ctrl+\\** reopens that retained context.

### Hints and discoverability

Keep the footer compact at both wide and narrow widths: connection state,
meaningful operation/error status, and one clickable **? Help** hint. Selecting a
message or entering the panel must not replace useful status with a shortcut
sentence. The user requested this simpler footer after trying the interface.

Press **?** outside editable text fields to open the existing keyboard-help view.
Inside a composer, search, or filter, `?` remains literal punctuation. **F1** opens
help from text fields as well; **Ctrl+Shift+P → Keyboard shortcuts** remains available.
**Ctrl+Q** continues to quit. Full help lists message inspection, reply navigation,
reactions, readers, and the existing editing and pane shortcuts.

Help captures the actual invoking focus, including when opened from the palette
or footer. Show that context first, then always-available shortcuts and the
remaining groups. A fixed **Search shortcuts…** input filters all groups while
the results scroll below it; wrap long key chords naturally at narrow widths.
Show a quiet no-matches message for an empty result. Escape clears a nonempty
query first, then closes Help and restores the invoking focus and current draft.

The visible **Back to reply · b** control remains beside history navigation;
it is an action, not a persistent footer cheat sheet. At extremely narrow widths,
hide the help hint rather than clipping its label; F1 and the palette still work.

## Interaction examples

1. **Read a reply:** `Ctrl+K`, arrows to reply, `o` → target selected;
   `b` → original reply and viewport restored. Draft remains untouched.
2. **Inspect without losing place:** focus message, `i` → Message panel;
   activate Readers, `b` → Message; `Ctrl+H` → same message in chat, panel stays.
   Move down: panel stays on its inspected message until another `i`.
3. **Use no new mnemonic:** select a message, Enter → Inspect message; Tab to
   Jump to original; Enter follows; activate the visible Back to reply control.
4. **Narrow terminal:** `i` opens details dialog; activate image → viewer;
   Escape closes viewer; Escape closes details and restores the source message.
5. **Unavailable original:** `o` attempts explicit resolution; offline feedback
   appears with Retry; current messages and focus remain. No false “deleted” label.

<a id="implementation-slices-and-acceptance"></a>

## Original implementation slices and acceptance (historical)

These slices motivated S0–S6. Their acceptance is recorded in the implementation
results; future media/poll/location controls are still separately scoped.

1. **Inspector foundation:** explicit panel state for Members/Message/Readers/
   Reactions, stable target, focus return, narrow-dialog parity; `i` and named
   actions. Existing Readers behavior migrates without losing filtering/privacy.
2. **Replies:** type-aware one-line preview and availability states; bounded
   explicit resolution, `o`, target focus/highlight, `b` return history; target
   edit/redaction/decryption invalidation. Uses audit cases R01–R08 and groups B–D.
3. **Detail parity:** reaction participants move from their current modal to the
   contextual surface; complete mixed-gallery list, edited status, media metadata,
   useful unsupported/unavailable explanations and capability-aware actions.
4. **Rich content:** explicit formatting subset, spoiler reveal across timeline/
   quote/panel/notifications; richer media/poll/location controls in separately
   scoped slices. Until then use the honest fallbacks in the audit.

Acceptance covers both pointer and keyboard; plain-input letters; menu/player
key precedence; quote loading cancellation and stale completion; stable target
through pagination; redaction removing excerpts; room/account changes; collapsed
panel restoration; filter/Escape rules; resize in both directions; narrow/short
terminals; selected text; context-panel read observations; and unsent reply/edit
drafts. Reuse existing widget/PTY fixtures and register new terminal cases.
Opening an inspector must not claim that its quote or off-screen historical
target was read; only the actual visible conversation observation feeds receipts.

<a id="compatibility-notes"></a>

### Compatibility notes from the original proposal (historical)

This proposal retains existing global pane shortcuts, message Enter/Space,
`r`/`e`/`y`/`v`, and failed-send `r`/`x`. It adds `i`/`o`/`b` in limited scopes.
Panel identity and content preservation extend the current Members/Readers
implementation. **Changed behavior to test explicitly:** Readers close retains
its context for reopening; filter Escape becomes clear/leave; reaction participant
details use the panel/dialog model; selected-card strips are capped at Reply/
React/More instead of including every contextual media action. S6 acceptance
records the implemented migration; use the interface guide for current behavior.

Decisions for first visual review: one-row reply truncation, inspector width and
narrow breakpoint, collapsed reaction limit, and whether Message shows its body
in full or initially bounded with Expand. These affect layout, not the proposed
shortcut meanings. These were planning choices at the original baseline, not
unresolved prerequisites for the already accepted S0–S6 implementation.


### Progressive command discovery

Keep the empty command palette short and tied to actual invoking focus. A
lingering selected message must not add message actions while composing.
Attachment is offered in composer context, and room details when a room is open.
Typing searches all available command metadata, including appearance settings;
rooms are destinations in a dedicated picker rather than command entries.
The shared Go to room… action and Ctrl+P open that picker. Space
navigation uses known children, with Escape/Alt+Left restoring the parent query
and selection. Closing either surface restores focus and leaves current drafts
intact. Existing direct shortcuts remain available in their established scope.


This picker is a small action-boundary experiment: `rooms.picker` supplies a
stable ID, label, availability metadata, and shortcut; both Ctrl+P and the
palette dispatch `Action::RoomPicker`. Destinations are revalidated against the
live room list when activated. A future scripting adapter could call the same
dispatcher; this change adds no Lua runtime or general handler rewrite.
