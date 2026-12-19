---
kind: guide
status: current
---

# OpenTUI interface

This checkout uses OpenTUI's native Rust widgets for a desktop-style Matrix
interface in the terminal. The Matrix backend inherited from iamb still handles
sessions, sync, encrypted messages, and the local store. The legacy Vim/Ratatui
frontend has been removed.

## Build and run

Install [rustup](https://rustup.rs/), then run from the repository
root:

```sh
cargo run -p ode-opentui-setup --locked --
cargo run -- --demo
```

Rustup uses this checkout's `rust-toolchain.toml`. The Rust setup tool downloads
the pinned OpenTUI **0.9.2** native library. The Rust bindings are vendored at
the exact upstream revision recorded in `vendor/opentui-pin.json`; their small
weak-handle and image-resolution snapshot patches preserve the native ABI. It verifies the archive against the official
release's SHA256 digest and checks the native header against the Rust bindings.
It preserves the release's license and attribution files. Bun and Zig are not
needed to build this application with the release artifacts.

If `cargo` comes from Nix or another package manager instead of rustup's shim,
select the toolchain explicitly with `rustup run 1.96 cargo run -- --demo`.
After building, `./target/debug/ode --demo` runs the demo directly. Use
`cargo build --release --locked` for the optimized binary at `target/release/ode`;
Release builds use optimization level 2, ThinLTO, one codegen unit, symbol
stripping, and panic unwinding.

The demo is offline, has clearly identified sample conversations, and needs no
configuration or Matrix account. It is useful for trying the widgets, shortcuts,
and appearance settings.

For a real account, open the native Sign in screen:

```sh
cargo run -- --login
```

First launch opens account setup automatically when no profile exists. You can
also open **Sign in / Accounts** from the demo. No configuration file is required.

Enter your full Matrix ID, such as `@you:example.org`, then choose **Continue**.
The next step shows the account you are signing into and a password field.
Password entry stays masked, including pasted passwords.

Server discovery and an automatic account name are the defaults. Expand
**Connection settings** on the first step to supply a homeserver hostname or
URL, or choose a different name for the profile on this device. Browser-based sign-in is
available through a secondary control when your server uses single sign-on or
OAuth; it opens your browser to finish authentication.
If the browser does not open, use **Copy link**; **Paste callback…** accepts the
return URL when automatic handoff is unavailable.

After a successful sign-in, ode saves the account profile and authenticated
session. Future launches restore the session automatically. To select an
existing named profile:

```sh
cargo run --
cargo run -- -P my-profile
```

Use **Accounts / Sign in** in the command palette to open the account picker,
choose a saved account, or add another account. Saved sessions are reused when
available. One account is active and syncing at a time; conversations and
unsent drafts are restored when you switch back during the same app session.
Use **Back to chat** or `Escape` to leave the picker without switching accounts.
The picker shows saved accounts as clickable cards; choose **Add account** to
connect a new account. A saved account without an active session opens its
password step directly.

To start a conversation, choose **+ New direct message** in the sidebar or
**New direct message…** in the command palette. Enter the full Matrix user ID,
such as `@alice:example.org`, and choose **Open conversation**. Ode opens an
existing direct message when one is known; otherwise it creates an encrypted
private conversation and invites that user. The recipient accepts the invitation
through their room list. Errors stay in the dialog for retry, and switching
conversations preserves your unsent draft. Closing the dialog leaves any submitted
server request to finish but prevents its completion from navigating you away.

To log out, press `Ctrl+Shift+P`, choose **Log out**, and confirm. This signs out the
current account and returns to the account picker. It preserves the account
profile, saved device information, and local encryption store; other accounts'
saved sessions stay available. Cancelling the confirmation returns to your
conversation and draft.

To remove a saved account from ode, open **Accounts**, choose **Manage
accounts**, and select the account to remove. You can also focus an account
card and press `Delete`. Confirm **Remove account** to sign out its saved
device session and remove it from the picker. This keeps local encryption
data and other saved accounts, and does not delete the Matrix account on the
server. `Escape` or the initially focused **Cancel** leaves it unchanged.

ode uses its own configuration, saved sessions, encryption stores and cache under
the `ode` namespace. One selected `config.lua` entry defines policy, preferences
and keymaps; see [Lua configuration](lua-configuration.md) for discovery and modules.
`-C DIRECTORY` selects an exact directory; `--config FILE` selects an exact entry.
Accounts and remembered selection live in application data, and account management
never rewrites Lua. **Switch preference profile…** in the command palette selects
an application-wide set of preferences/keymaps before sign-in or in chat.
`default_profile` is the fallback preference profile, not an account declaration.
`ode config path`, `ode config check`, and `ode config show --sources` inspect
configuration without opening the TUI or unlocking credentials. Existing TOML/JSON
files require explicit `config migrate` preview and `config migrate --apply` import;
original files and account stores are preserved.
ode does not automatically reuse an iamb installation;
sign in and restore encrypted history to set up a fresh device. Existing iamb
files remain untouched. [Configuration files](../../README.md#configuration-and-storage) are
available for advanced settings. `-C`, `-P`, and room links remain supported.
External event links open their conversation. Reply previews have their own
original-message navigation described below; general external event-link jumps
are not currently available.

## Restore encrypted history

After sign-in, ode checks whether this device needs your existing encryption
secrets. When recovery is available, **Restore encrypted history** opens with a
masked recovery-key field. Enter your existing recovery key and choose
**Restore**, or use **Verify with another device** to continue verification
with a device that already has access.

You can choose **Skip for now** and keep using the client. Open **Restore
encrypted history** from the command palette to try again later. An invalid
key leaves the dialog available for another attempt. Manual recovery remains
available even when the device already has encryption keys. This flow restores
existing secrets; it does not create a replacement recovery key or reset your
encryption identity.

## Navigation and editing

The sidebar has a navigation scope. **Home** shows favorites, unread rooms,
recent conversations and invitations; **Direct messages** shows your DMs. A
selected **Space** shows only its explicitly linked rooms and nested Spaces.
Nested headings retain their expand/collapse controls. On wide terminals a
six-column rail contains Home, DMs, pinned Spaces and a Lucide overflow icon.
The sidebar scope name is a plain heading, without a duplicate selector. At
narrow widths the rail disappears; use **Ctrl+Shift+P → Switch space…**. **Ctrl+P**
continues to open the scope-aware room picker.

Space rail images load from the authenticated avatar cache on Kitty-capable
terminals. Loading, missing or failed images use initials; text-only terminals
keep initials without fetching avatar media. The active marker stays beside the
image, and the image remains clickable and keyboard accessible. The ode title
is centered above the rail; connection status aligns with sidebar content.

The Space picker includes Home and DMs. Select a Space and use **Ctrl+Enter** or
its clickable star to pin/unpin it. Up to five Spaces can be pinned; an active
unpinned Space remains visible. Initially, up to three Spaces are pinned for
convenience. Space pins, recent rooms and each scope's last room, sidebar search
and scroll position are session-only in this prototype. Switching scope preserves
per-room drafts and restores the previous conversation where available. A Space
shared room stays in the current scope when it belongs there. Global room/unread
jumps can switch scope to keep the opened conversation represented in the list.

Use the star in
the conversation header or the command palette to add or remove a favorite.
Favorites use your Matrix account's room tags, so they also appear in other
clients. Use the room search field to narrow the list and the conversation search
to find loaded messages in a separate results view. Scroll the
conversation with the mouse wheel or scrollbar. Click a message to reveal a
compact action strip beneath it. **Reply** and **React** stay close to the message;
**More**, a right-click, or **Shift+F10** opens its full action menu, including
thread, edit, copy, download, and web-link actions when available. Editing is
limited to your own messages. Message cards and actions support Tab navigation
and Enter/Space. Text selection and modified link clicks retain their normal
behavior. Actions keep their message identity through incoming history updates.

Consecutive messages from the same sender share a header when their timestamps
are unambiguous and within five minutes. Date changes and hidden search results
break a group. Plain messages keep Markdown and HTML characters literal. Explicit
Matrix-formatted messages support emphasis, strike-through, code, paragraphs,
lists, quotes and safe HTTP(S) links. Links use their actual destination, which
can differ from the label; wrapped links retain their complete URL. Remote colors
are ignored so formatting follows the selected theme. Code uses subdued text,
without an opaque background. Tables, mathematics and inline images have text
fallbacks; inline images are never fetched automatically. Oversized or excessively
complex formatting gets a controlled fallback.

Received replies show a short muted author/excerpt line above their body when
the original is loaded. An unloaded original gets an explicit label; displaying
a reply does not automatically fetch its original over HTTP. Click its quote or
focus the reply and press `o` to resolve and reveal the original. **Back to reply**
or message-focused `b` returns to the source event and viewport, preserving the
current draft, including edits made after the jump. **Latest** remains available
to leave historical context. Thread continuity fallbacks are not displayed as
ordinary explicit reply quotes.

Press message-focused `i`, or choose **Inspect message** from More or the palette,
to open Message context on the right. It shows the selected message, its original
reply context, Readers, and optional technical details with explicit Copy actions.
Long bodies can be expanded. Inspection stays anchored to that message while you
move timeline selection; inspect another message to change it. Edits, decryption,
and redaction refresh its content without changing its target.

Spoilers start concealed. Use **Reveal spoilers** or **Hide spoilers** on the
message, in More, or through the contextual command palette. Message context
supports the same action for its anchored message. Copy, loaded-message search,
link actions and terminal hyperlinks follow what is currently visible. Quotes,
reply drafts and notification previews stay concealed even after revealing the
original. Disclosure resets when content changes, the message leaves the view,
or the conversation/account changes; reactions and theme changes preserve it.
Editing your own message uses its original source. Search currently covers loaded
messages, rather than the entire server history.

Narrow terminals use a compact inspection dialog. Loading an unavailable original
leaves your conversation and draft intact, with a truthful unavailable/offline/
access explanation. Inspect and original-navigation actions appear only where
their target/capabilities support them. Pending sends can be inspected; following
their original waits until they have a remote message identity.

Choose a message's **React** action to open the emoji picker. Pick a common
reaction, search by name or shortcode, or paste an emoji. Use **Up/Down** to
select and **Enter** to apply it, or click a choice; **Escape** or **Close**
cancels. The command palette's **React to message** action opens the same picker
for the selected message. Reacting preserves the unsent composer draft.

Click an existing reaction count, or focus it with **Tab** and press **Enter**,
to add or remove your own reaction. Your reactions show a checkmark. Hover over
a count to see names; **Alt+Enter** on its focused chip or a right-click opens
its participant list. The message's **Who reacted** action shows all reaction
participants, including their Matrix IDs. Reactions uses the right context panel at
wide widths and a compact dialog on narrow terminals, with a name/Matrix-ID/emoji filter.

Public read receipts appear as a quiet, right-aligned checkmark at each person's
latest known read position. Small groups show up to three sets of initials;
larger groups use a count-only badge such as `✓ +25`. Hover over initials for
names, or click any indicator to open reader context on the right. With a message selected,
press `v` or choose **Who has read** from its actions to open the same view.

Kitty-capable terminals can show small circular avatars instead of initials.
Missing or failed avatars, and other terminals, keep initials; count-only groups
do not fetch avatars. Avatar images use the signed-in account's authenticated
media requests and per-profile cache, following the existing retention policy.

The right panel switches between Members, anchored Message inspection, Readers and Reactions.
Reader context shows public markers **Here** and **Further ahead**. Participant pages update
live and filter by display name or Matrix ID; Reactions also accepts emoji. From an inspector,
**Back** or body-focused `b` returns to that message; directly opened participant pages return
to Members. On narrow terminals, ordinary Members can remain hidden and Back restores chat focus.
In a participant filter, Escape clears a nonempty query, then leaves an empty filter; Escape
from the body or the single Close returns to the opener without cancelling the current draft.
Closing retains the same-view page/filter/scroll for reopening. Conversation/account changes
clear the old context. Narrow dialogs provide the same Message/Readers/Reactions content.

Message inspection shows accepted edited status, available media facts and a complete ordered
attachment list, including items beyond the four inline previews. Technical event/message types
stay under **More details**. Tab reaches and scrolls every item; **View image N** uses that item's
current source. Returning from its viewer restores the inspector and control when still valid.
Audio, video and file entries have actions for their individual attachment. Thread summaries say
**loaded replies**: retained remote children, not a complete server total; pending sends are excluded.

Members includes **Copy room ID**. Click it, or focus it with `Tab` and press
`Enter`, to copy the full Matrix room ID while keeping your draft.
From chat, `Ctrl+L` focuses the open right panel; `Ctrl+H` returns to the previous
composer or message focus. From messages, `Ctrl+J` focuses the composer; from the
right panel it stays in that pane. **Write a message** in the command palette
focuses the composer directly. Within the panel,
`j`/`k`, PageUp/PageDown, and Home/End scroll; Tab moves between its controls.
`Ctrl+\` shows or hides the context panel, preserving its page, participant
filter, and scroll position. Reopening keeps focus in chat; `Ctrl+L`
enters the panel. The same toggle is available in the command palette.

These are public read-up-to markers reported by Matrix clients. Private receipts
are not shown, your own marker is omitted, and main-room and thread receipts stay
in their appropriate conversations. Missing receipts do not mean a message is
unread. The existing `read_receipt_display` setting controls their display.

The shared top row holds the app name, current room, and conversation controls.
When browsing history or scrolling away from the live bottom, a compact
**Jump to latest** control stays just above the composer. Its optional **N unread**
badge is the room's unread count, not a count of messages after the current
history window; threads omit that room-wide badge. It hides at the live bottom.
The bottom row shows a connection dot and label separately from contextual
notices, with a clickable Help action at the right when space permits. It shows
the effective Help binding for the focused interaction, with hover/focus
highlighting (`F1 Help` in editable fields and `? Help` where that key is bound). Press `?`
outside text fields or `F1` from any field to open keyboard help; typing `?` in
the composer or a search/filter remains literal. Focus shortcuts live in Help
instead of a persistent footer sentence. Help opens with the invoking pane’s
effective shortcuts first. The list keeps the interaction that opened Help,
including whether a picker query or its results had focus; typing in Help does
not change that origin. Unavailable actions explain why they cannot run, and
other actions are listed separately as unbound in that origin. The Context
inspector shows the origin, matching and shadowed bindings, and their sources.
Its search filters every group. Ctrl+U / Ctrl+D scroll the results half a page,
including while the search field is focused, without editing its query.
Escape clears a search before closing Help and
returning to the original control. The draft stays unchanged. The outlined
room and member panels fit between these rows. Controls reduce
at narrower widths so the room title and conversation retain space.
Room titles use bold text, account and topic details use muted text, and the
accent marks keyboard focus. The sidebar uses the terminal's normal background
and highlights its border when the room list has keyboard focus.

The composer uses normal text editing: click it and start typing. Its height
grows with wrapped and multiline drafts up to a viewport-based limit, keeping
messages and the Attach/Send footer visible. Reply and edit context stays above
the input, with the current mode in the Message border title. Normal-height
windows separate the editor and action row with space; compact windows reduce
that spacing. Drafts are kept when switching conversations during the current
session.

Press `Ctrl+O` or choose **Attach** to attach a file. Paste an absolute path, or
choose **Browse…** to open your desktop's file picker; `Ctrl+B` opens Browse
while the attachment dialog is active. Cancelling the file picker keeps the
current path. The dialog shows the selected file's name, size, and type, plus a
thumbnail for supported images. Choose **Attach** to confirm, or `Escape` to
cancel and return to your draft. Pasting a path also works in remote sessions
or when a desktop file picker is unavailable. Browse is included in the default
`desktop` build; builds without that feature retain path entry.

Attachment review checks the homeserver's upload limit before queuing the file.
ode also limits attachments to **128 MiB** and prepares one file at a time to
bound memory use. The lower limit applies, including when the server limit is
unavailable. A file above that limit stays in the dialog with its size and the
allowed size shown. Choose a smaller file to continue.

After confirmation, the dialog shows **Preparing attachment…** until the file
enters the durable send queue. Preparation or admission errors retain the path
and preview so you can retry. Other commands remain usable while preparation
runs; an overloaded command queue reports an error and preserves unsent drafts.
View, focus, and typing updates keep only their latest value while waiting.
Read-receipt commands use a separate bounded queue that preserves accepted updates
for each room and thread, including when you switch conversations quickly.

Queued attachments show **uploading** with a percentage once their transfer
starts, plus the transferred and total size below the attachment. **Queued**
means the file is waiting its turn. After all bytes have been transferred,
**waiting for server** means the upload response is still pending; **sending**
means the upload was accepted and the Matrix message is being sent. Progress
does not mark an attachment as sent until that message is accepted.

If a queued send fails, its message shows **failed** and an explanation. Failed
sends remain available after restarting ode and wait for an explicit retry.
An attachment rejected for its size or format stays failed while later valid
attachments and text messages continue sending. It does not need to be retried
or cancelled to unblock those later messages. Connection and account errors
still pause sending until they are resolved.
From the composer, press `Ctrl+K` to focus messages (or choose **Focus messages**
in the command palette from another pane), select the failed item with Up/Down, then
press `r` to retry or `x` to cancel the queued send. Its message actions offer
the same controls. Cancelling removes the local queued item. If the server
rejects an attachment as too large, cancel it and attach a smaller file.

Type `@` and part of a member's name or Matrix ID to choose a joined member.
Use Up/Down to select, Tab or Enter to insert, or click a suggestion. Escape
dismisses the list. Completion inserts the member's full `@user:server` ID;
sending an explicit joined member's full ID includes the Matrix mention metadata
used for notifications. IDs in Markdown code or quoted conversation do not
create mention notifications.

Type `:` and at least two shortcode characters to search emoji in the composer.
Use Up/Down and Tab or Enter to insert a choice, or click it; completion keeps
the message unsent. Escape dismisses suggestions while preserving the draft.
Finishing a known shortcode such as `:thumbsup:` while typing in prose converts
it immediately. Pasted exact shortcodes offer an explicit choice, and pasted
messages are not rewritten. Code, URLs, times, and escaped colons stay literal.

| Shortcut | Action |
| --- | --- |
| `Ctrl+Shift+P` | Open the command palette |
| `Ctrl+P` | Find rooms, prioritizing the current navigation scope (`Ctrl+R` also works) |
| `F1` | Open keyboard help from any field |
| `?` | Open keyboard help outside text fields |
| `Ctrl+Space` | Move between the room list and composer |
| `Ctrl+F` | Find loaded messages in the context panel or compact dialog |
| `Ctrl+O` | Open the attachment dialog |
| `Ctrl+H` | Focus the visible pane to the left (requires distinct Ctrl+H reporting) |
| `Ctrl+J` | Focus the pane below (messages → composer) |
| `Ctrl+L` | Focus the visible pane to the right; from rooms, restore chat focus |
| `Ctrl+B` | Toggle the room sidebar; Browse in the attachment dialog |
| `Ctrl+\` | Show/hide the context panel, preserving its context, filter, and scroll position |
| `Alt+Up` / `Alt+Down` | Switch rooms |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Previous / next unread room |
| `Ctrl+K` | Focus the pane above (composer → remembered message, latest on first use) |
| `gg` / `G` with a message focused | Jump to the first / last loaded message |
| `p` with a message focused | Load earlier messages when available (also in the command palette) |
| `i` with a message focused | Inspect message |
| `t` with a message focused | Open its thread when available |
| `F2` with an eligible own message focused | Edit message |
| `/` with a message focused | Search loaded conversation messages |
| `n` / `N`, `F3` / `Shift+F3` with search active | Next / previous result; letters remain text in inputs |
| `o` with a reply focused | Resolve and jump to its original |
| `b` with a message focused | Return from the last explicit message-reference jump |
| `Tab` / `Shift+Tab` | Move between controls |
| `Shift+F10` / `Menu` | Open actions for the selected message |
| `Enter` | Insert the selected completion when open; otherwise send the message |
| `Shift+Enter` | Insert a newline when the terminal reports this key distinctly |
| `Alt+Enter` / `Ctrl+Enter` | Send a multiline message |
| `PageUp` / `PageDown` | Scroll the conversation |
| `Escape` | Close the current overlay or cancel the active message action |
| `Ctrl+C` | Copy selected text; never quit |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo in ordinary text fields |
| `Ctrl+Q` | Quit |

`Ctrl+Shift+P` requires a terminal that reports Shift with Control distinctly (such as
Rex). Legacy terminals may send the same byte as `Ctrl+P`; use the Commands button
or open help with `F1` in that case.

Pane directions stop at an outer edge, skip hidden panes and stay inside modal
dialogs. They preserve the selected message and draft; they do not show a hidden
sidebar or context panel. Use named **Focus rooms**, **Write a message**,
**Focus messages**, or **Focus right panel** commands for direct destination focus.
Legacy Ctrl+J/linefeed remains a newline in the composer; use distinct modifier
reporting for directional Ctrl+J. Ctrl+H/J/K/L are reserved for navigation in chat;
for example Ctrl+K does not perform the editor’s kill-to-line-end operation.

When the room list has focus, `j`/`k` also move the selection and `h`/`l`
collapse or expand folders, alongside the arrow keys. Press `/` to search rooms;
Enter or Down returns to the results, and Escape clears the filter and returns
to the list. Enter opens the selected room and focuses its composer. PageUp,
PageDown, Home, and End navigate the focused room list. These letter shortcuts
leave text fields alone, so drafts and search queries work normally.

Unread-room navigation follows the sidebar's room order, wraps around, and
includes rooms hidden by collapsed spaces or room search. A jump clears room
search, expands the destination's Space ancestry, and selects and scrolls to its
row in the sidebar without taking focus away from the composer. Unrelated
collapsed Spaces stay collapsed. Navigation skips the current
room, invitations, and spaces. With no other unread rooms, the current view,
draft, and focus stay in place.

From the composer, press `Ctrl+K` to restore the selected message, or select the
latest loaded message on first use. While messages have focus, use Up/Down or
`k`/`j` to move, `Ctrl+U`/`Ctrl+D` to jump half a viewport up/down, `r` to reply,
`e` to choose an emoji reaction, and `y` to copy
the selected message's text. Press `a` (or `Alt+Enter`, Option+Enter on Mac) to
see who reacted, `v` to view its known readers, `i` to inspect,
`o` to follow a reply's original, and `b` to return from that jump. Enter opens its
More menu. Escape or `Ctrl+J`
returns from a message to the composer without changing the draft. These actions use the
selected message's identity, so incoming messages do not change their target.

The visible Send control is an alternative to keyboard shortcuts. Some
terminals cannot distinguish modified Enter keys; keyboard enhancement support
depends on the terminal. Bracketed paste preserves pasted text as a single
editing operation.

The command palette starts with a short list for the pane that opened it.
It is a compact quick input near the top of the terminal: single-line results,
right-aligned shortcuts, and height that follows the result count. It leaves
the conversation undimmed and has no dialog title row or Close footer. Escape
or a click outside dismisses it. The room picker uses the same presentation,
with a clickable Back arrow when browsing all rooms.
Attachment appears while composing; message actions appear when a message has
focus. Type to search all available commands, including appearance settings.
Inspection and reference keys (`i`, `o`, `b`) also work while a message’s
Reply/React/More control has focus; Enter and Space retain the control’s action.
Individual rooms never appear among command results. **Go to room…**
opens the same picker as **Ctrl+P**. Empty input prioritizes the selected
scope; Home starts with recent, favorite and unread conversations. **Browse all
rooms…** expands the list. Typing searches room names and Matrix IDs across all
Spaces: in-scope matches appear first, followed by **Other Spaces**, labeled with
their destination. Enter opens a room and adjusts the navigation scope where
needed. Escape/Alt+Left leaves Browse all; Escape at the top closes the picker
and restores invoking focus without changing drafts. **Switch space…** is a
separate action; choosing a Space changes the sidebar and restores its last room.
The palette, shortcut dispatch, and keyboard help share action identities and
query the effective binding generation. The shortcuts above are the built-in
defaults. [Lua configuration](lua-configuration.md) supports contextual remaps,
chords, arguments, unbinds, blocks and opted-in navigation counts. Named profiles
compose reusable maps and switch through the command palette; restart after file edits.

Dialogs use a shared compact layout that fits the terminal. Longer content
scrolls, and **Tab / Shift+Tab** moves between dialog controls and actions,
including on small terminals. Actions have consistent primary, secondary, and
destructive styles, with visible hover, keyboard focus, and disabled states.
Closing a dialog restores focus to the control that opened it when that control
is still available; otherwise, focus returns to the composer. Unsent drafts
are preserved.

## Loaded conversation history

Ode keeps a bounded in-memory conversation window and recently visited rooms.
Scrolling toward either end automatically loads earlier or newer history.
Loading preserves the message you are reading and your unsent draft. Returning
to the bottom reconnects to live messages; **Jump to latest** remains available
for jumping straight there. Explicit loading and retry controls at the timeline
edges, and the commands in `Ctrl+Shift+P`, remain available. A failed request
keeps the displayed conversation in place and waits for an explicit retry.

Optional process-wide Lua policy controls these counts:

```lua
local ode = require("ode")
ode.set("history.window_events", 2000)
ode.set("history.cached_rooms", 8)
```

`window_events` accepts 256–65,535 events; `cached_rooms` accepts 1–1,024 and
includes the active room. The event count includes relation/state events, so
fewer message cards may be visible. A thread root can accompany its window as context.
Pending sends retain their local state when a room is evicted. Member and reader
lists remain complete for cached conversations, so actual memory also depends on
participants and media. These settings do not delete messages from the server
or change the SDK's disk/media cache policy.

Existing durable SDK room history can reload offline. Context-only history may
still need the server; see [the exact offline scope](../architecture/offline-focused-history.md).

## Pictures, videos, and web links

Image messages can show inline previews, including encrypted Matrix media.
The native renderer automatically selects a graphics protocol supported by the
terminal, such as Kitty or Sixel, and falls back to colored half-blocks.
Click a preview to inspect the original in a larger viewer. Use the **mouse wheel**
or **+ / −** to zoom, **click and drag** or the **arrow keys** to pan.
With the image canvas focused, **h/j/k/l** also pan and **Home/End** move to
the top/bottom. Use
**0** or **Fit** to reset, and **Esc** or **Close**
to return to the conversation. The message’s **View image** action and the
command palette also open the selected image. The viewer fetches the original
source, including when its inline preview uses a separate thumbnail. Images
remain static; **Download** saves the original attachment. Inline previews are
hidden while a dialog is open, preserving their layout and cached images; they
reappear when the dialog closes.
Supported preview formats are PNG, JPEG, WebP, and GIF. Files advertised as larger
than 10 MiB, images larger than 8192 pixels on either side or 16 megapixels, and
unsupported formats keep their attachment label and Download action.

Successful thumbnails and original images are cached between launches in the
account profile's existing Matrix SDK SQLite media cache. Reopening an image
uses the cached normalized PNG instead of downloading it again while that entry
is retained. Failed downloads and invalid images are not cached, so **Retry
image** can fetch them again. The frontend also keeps a bounded memory cache for
recently viewed images.

Disk caching follows the existing `settings.cache_policy`: by default, the SDK
retains up to **400 MiB** of media, expires entries after **60 days** without
access, and skips individual cached files larger than **20 MiB**. Cleanup runs
periodically, so the size limit can be exceeded temporarily between cleanups.
These limits cover the profile's shared SDK media cache, including other Matrix
media. A large original can therefore remain available in memory for the current
session while exceeding the disk policy's per-file limit. Advanced configuration
can override `cache_policy`; supplying that object replaces the SDK defaults, so
include every limit you want to retain. Cache write failures do not prevent an
otherwise valid image from being displayed.

The SDK already provides eviction: at startup and subsequent media accesses,
it checks whether the default daily cleanup is due and starts cleanup in the
background. Cleanup removes oversized or expired entries, then evicts the least
recently accessed media until the shared per-profile budget is met. Images,
Matrix thumbnails, and generated video PNGs all use this same budget. Unsent
uploads are protected from eviction so they remain retryable; successfully sent
media returns to the normal policy, and cancelling removes the pending data.
SQLite compaction is best-effort, so the limit is a media-content budget rather
than a hard limit on the database's physical size. Cleanup does not remove
account credentials, encryption keys, or message history.

Audio and voice messages have an inline **Play / Pause** control, a waveform when
the sender supplied one, and elapsed/total time. Playback starts only when you
choose **Play**. The waveform's accent color shows actual playback progress;
messages without waveform metadata show a plain progress track.
Choose **Expand** for seek, restart, mute, Save and Open externally. Expanding and
collapsing an inline player preserve its playback position. In the expanded
player, **Space** plays or pauses, **Left / Right** seek ten seconds, **Home** or
**0** return to the start, and **M** toggles mute. **Escape** collapses the panel.
Changing conversations or accounts stops playback. Only one audio/video attachment
plays at a time. Playing another audio message pauses the previous one and remembers
its last reported position for the current account session. Choose **Resume** on
that message to continue it. Finishing a clip does not resume another clip automatically;
playing a completed clip starts it again from the beginning. Positions are kept
in memory, and changed or unavailable attachments lose their remembered position.
The expanded player's **Stop** resets that clip to the beginning; Pause keeps its
position. Save writes a normal copy to Downloads without opening it.

Received static locations show their validated coordinates and uncertainty when
available. **Copy coordinates** and **Copy geo URI** copy canonical values;
**Open in OpenStreetMap** opens the map only when selected. Invalid locations and
unsupported coordinate systems show an explanation without coordinate actions.

For mixed galleries, open the message inspector to reach every attachment beyond
the inline preview. Tab follows the item headings and each item's available
Play/Expand, Save and Open controls. Unsupported items keep a truthful fallback.
Save and Open use the selected item's bytes; Save does not launch another app.

Audio playback supports received files and voice notes; microphone recording and
voice-message sending are a separate follow-up. Internal audio requires macOS
14.2 or later. Installed builds retain their matching helper source and notices;
`ode --export-audio-source matching-audio-source.tar.gz` exports that archive
without opening an account and refuses to overwrite an existing path.

Video messages show their Matrix thumbnail when available. Without one, the two
most recent clips with a known size up to 32 MiB can generate a silent first-frame
preview on room entry. Inline previews never autoplay. Choose **Play video** to
open the player and start playback.
Matrix-provided thumbnails and generated first-frame PNGs share the persistent
image-cache policy described above. Cached first frames are checked on room
entry even for larger videos, so restarting does not require playing or
downloading the original again just to show its preview.
New uploads include their actual file size. Older messages without size metadata
can recover a first frame from the SDK's existing local upload cache. If neither
a preview nor local upload data remains, choose **Play** once to create the
persistent preview; unknown-size originals are not downloaded automatically.

Generating a persistent first-frame PNG uses the optional `ffmpeg` executable.
The app checks `PATH` and common installation locations. Without it, Matrix
thumbnails and native playback still work, and loaded videos can show a silent
native first frame for the current session. Only the small preview PNG is
added to the persistent cache; an existing preview does not need `ffmpeg` to
display. Downloaded playback videos remain in the temporary session cache.

When sending a video, the app also uses the optional generator to prepare a PNG
thumbnail from the already-read file and includes it in the standard Matrix
attachment upload. The SDK supplies `thumbnail_url`/`thumbnail_file` and matching
PNG dimensions, MIME type, and byte size, so Element and other clients can display
the preview. Encrypted rooms use the SDK's encrypted attachment pipeline for both
the video and its thumbnail. If generation is unavailable, fails, or exceeds the
server's upload limit, the original video still sends without a thumbnail.
Play is the first video action both beside the message and in its actions
dialog, where it is selected by default for keyboard activation.
Use **Space** to pause or resume, **Left / Right** to seek five seconds,
**Home** or **0** to return to the start, and **M** to mute or unmute. **Tab**
moves between controls, and **Escape** closes the player and returns to your
conversation with the unsent draft preserved. Inline media stays hidden behind
the player and other dialogs.

Native playback supports H.264 video with AAC audio in MP4/MOV containers.
Other codecs, including HEVC and ProRes, can use **Open externally** or **O**
to open the downloaded file in the system player. External playback requires an
explicit action and saves a normal copy in your configured Downloads directory,
so the external player can keep using it after ode closes. An already cached
video is copied without downloading it again. Matrix media, including encrypted
video, is downloaded through the authenticated account.

Video originals are kept in owner-only temporary files for playback, with a
session cache of up to four clips or 256 MiB. These files are removed when no
longer in use and are not a persistent cache between launches. Individual
downloads are limited to 128 MiB; metadata is checked before fetching and the
received size is checked afterward. Large or unknown-size clips wait for an
explicit **Play video** action when no cached first-frame PNG is available.

Temporary playback files are deleted when their final player/cache lease is
released or on normal application shutdown. An abrupt crash can leave temporary
files for the operating system's temporary-directory cleanup; this is separate
from SDK media-cache eviction.

Web addresses carry terminal hyperlinks containing the complete URL, including
when the visible text wraps across lines. Use your terminal's link-opening
gesture, commonly Command-click or Control-click, or the message's Open link
action. Addresses longer than the renderer's 512-byte hyperlink limit remain
complete plain text and can still be opened through the message action.

## Notification delivery channels

Enable notifications and select delivery in Lua:

```lua
ode.set("notifications.enabled", true)
ode.set("notifications.channels", { "terminal" })
```

Channels are `desktop`, `terminal`, and `bell`. A list replaces the inherited
selection; `{}` selects none. The default remains desktop (bell in a build without
desktop support), and notifications remain disabled until enabled. To request more
than one delivery, use a list such as `{ "terminal", "bell" }`. Desktop plus terminal
can produce two banners. The alpha `notifications.via` string setting has been removed.

Terminal delivery sends a bounded OSC 777 title/body notification through the terminal
running Ode. Rex can receive it across its host connection; the receiving terminal
controls presentation, OS permission and any pane activation. Ode cannot grant that
permission. Unsupported terminals may ignore it; there is no automatic fallback.
Preview suppression applies to both rich channels. Terminal alerts are best effort,
are not recalled when read, and do not identify a conversation back to Ode when
clicked. Desktop notifications retain their existing conversation navigation.

## macOS notification permission

When desktop notifications are enabled, Ode checks macOS permission after sign-in,
once the chat opens. If permission has not been decided, macOS asks before the first
message arrives. No notification is sent as part of this check. Disabled
notifications and terminal-only, bell-only, or empty channel selections do not prompt; sign-in screens and the offline
demo do not request permission.

An existing permission decision does not trigger an OS prompt. If permission is denied, Ode shows a
notice; choose **Open notification settings** in Commands to enable Ode in macOS
System Settings. Ode does not repeatedly request denied permission. The check runs
in the background and does not block chat, logout or notification cleanup.

If another Ode instance is still using an older notification helper during an
upgrade, existing notifications continue to work, but the new startup check needs
the updated helper. Close all Ode instances, wait a few seconds, then restart Ode.

## Follow the terminal and system appearance

The default **Auto** appearance uses the terminal's default foreground,
background, and ANSI palette instead of imposing a fixed dark background. A
terminal configured to follow the operating system's light/dark appearance
therefore supplies the application's colors as well. This also works with
custom terminal palettes and remote terminal sessions. The sidebar shares the
main background in Auto, Light, and Dark appearances.

In Auto, accent highlights use the terminal's ANSI cyan slot. Success, warning and
error colors likewise use the terminal's green, yellow and red slots. Opaque
secondary surfaces and borders derive from the reported terminal background;
the main canvas and sidebar keep the terminal's default background. The cursor
color remains the editor cursor and does not choose the accent. This follows the
terminal-palette approach used by OpenCode's system theme, rather than trying to
infer the desktop's accent color.

Set `appearance.accent` in Lua defaults or a preference profile to override the
accent with a standard ANSI color name or `#RRGGBB`, for example:

```lua
return {
  profile_defaults = { appearance = { accent = "#bd93f9" } },
}
```

Use `"terminal"` to clear an inherited override. The override applies to Auto,
Light and Dark appearances, including focused borders and primary actions.
Switching preference profiles updates it immediately. ANSI names retain their
palette identity; RGB values keep the exact configured color. The terminal's
foreground and background are independent of the accent override.

OpenTUI queries the terminal's colors and handles theme-change notifications
when the terminal supports them. Changes to the terminal's default and palette
colors are used by the automatic appearance. This does not read macOS or
Windows desktop widget styles directly; fonts, window decorations, and native
desktop controls remain features of the terminal application.
Queries use the standard OSC string terminator so Rex reports its active theme's
default and cursor colors, rather than only a fallback ANSI palette. Before querying
the cursor, ode resets its application cursor override so the reply describes the
terminal theme, not the editor cursor that ode last rendered.
Auto also refreshes colors when the terminal regains focus, so a theme changed
while using terminal settings can be picked up without restarting ode. Explicit
Light/Dark appearances retain their own colors.

Choose **Auto**, **Light**, or **Dark** from the command palette to override the
appearance for the current session. Retired theme and key-mapping fields in
existing configuration files are rejected with a validation error.

## Native artifacts and supported targets

The setup script supports macOS, Linux with glibc or musl, and Windows on x86-64
and ARM64, matching the available OpenTUI native release archives. It selects
the current host by default. Cross-compilation can select an archive explicitly:

```sh
cargo run -p ode-opentui-setup --locked -- --target x86_64-unknown-linux-gnu
```

This installs artifacts, not a compiler or target sysroot. Use a separate
artifact directory when building for several targets:

```sh
OPENTUI_LIB_DIR=/absolute/path/to/linux-artifacts \
  cargo run -p ode-opentui-setup --locked -- --target x86_64-unknown-linux-gnu
OPENTUI_LIB_DIR=/absolute/path/to/linux-artifacts \
  cargo build --target x86_64-unknown-linux-gnu
```

For a previously downloaded matching archive:

```sh
cargo run -p ode-opentui-setup --locked -- --archive /absolute/path/to/opentui-native-v0.9.2-darwin-arm64.zip
```

Artifacts normally live in the ignored `.opentui/native` directory. An
`OPENTUI_LIB_DIR` environment variable overrides that destination and Cargo's
configured path. Running setup again validates and reuses the installation.
Use `--force` to replace it. On Unix, the default static library is linked into
the binary; Windows GNU builds need `opentui.dll` alongside the executable.
Retain the native release's license files when redistributing binaries.

## Migration scope

The interface does not implement every command from upstream iamb. Poll voting,
account administration, detailed room administration, and custom Vim command
mappings do not currently have equivalent widgets. The legacy frontend and its
rendering dependencies are no longer included. Existing profiles, sessions,
encryption stores, and supported configuration values retain their paths.

Upstream package-manager or crates.io releases differ from this checkout.

## Checks

Frontend changes share control styling and activation in
[`components.rs`](../../src/frontend/components.rs), dialog layout and focus
restoration in [`dialog.rs`](../../src/frontend/dialog.rs), and action metadata
in [`commands.rs`](../../src/frontend/commands.rs). The contextual registry and
validated binding generations live in [`keyboard.rs`](../../src/frontend/keyboard.rs);
[`keyboard_surfaces.rs`](../../src/frontend/keyboard_surfaces.rs) composes native
adapters and supplies effective Help and palette bindings.

```sh
cargo test -p ode-opentui-setup --locked
cargo test frontend
cargo build --locked --bin ode
cargo test -p ode-test-driver --locked
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/terminal-smoke-results"
```

OpenTUI's headless widget tests cover the frontend without a live Matrix account.
The [Rust terminal harness](../../tests/terminal-harness/README.md) drives the compiled
application in isolated PTYs with disposable profiles and synthetic loopback Matrix
servers. It covers demo keyboard/mouse interactions, sign-in/account/recovery
flows, encrypted local storage, upload queues, image viewers, public receipts,
Space avatars, native video controls and thumbnail uploads. Graphics checks decode
actual Kitty pixels and require cache reuse across fresh processes. Video poster
generation needs `ffmpeg` in PATH; the required positive cases never silently skip.

The [Rust driver](../../tests/test-driver/README.md) verifies the applicable exact
test inventory, rejects missing/zero-test successes, bounds output and deadlines,
cleans owned descendants and writes safe summaries. Only the harness's sanitized
screen/transcript artifacts are retained on a terminal failure. The
[coverage maps](../../tests/terminal-harness/MIGRATION.md) document parity with the
retired Python smoke scripts. Real-server tests use disposable Tuwunel; neither
suite needs personal credentials. Native Windows terminal execution and physical
terminal-specific behavior require separate platform testing.


**Find messages:** Ctrl+F opens Search in the right panel at wide widths and a
compact dialog on narrow terminals. The scope is **Loaded messages only**: this
first iteration searches safe message text and senders already in the current
window, with no network search, history fetch, or persistent index. Results
show sender, date, excerpt, and a preview of loaded neighbors. The timeline
remains complete. Up/Down chooses a result; Enter or a result click focuses its
real timeline message with surrounding context. **Back to source** (or Alt+Left
from the finder/timeline) returns to the source and viewport, preserving any
draft changes made after jumping. Escape/Close keeps the query for Ctrl+F to
reopen; changing conversation resets it. From chat, Ctrl+L focuses wide Search
when the panel is open.
Previewing results does not mark messages read; an explicit timeline jump uses
the normal read eligibility rules.


## Keyboard refinement pass

Lists and read-only context bodies accept `gg` / `G` for their loaded top/bottom.
Complete `gg` within one second. Escape, paste, a focus or conversation change,
and a successful binding-generation replacement cancel a pending chord. A wrong
second key is handled normally; the first `g` is not inserted or replayed.
When the terminal reports base-layout positions, non-Latin shortcuts can use
the corresponding Latin key; ordinary Latin layouts keep the typed key.
`j/k` moves items (or one context-body row), `Ctrl+U/D` moves half a viewport,
and PageUp/PageDown moves a full viewport. These motions do not capture letters
or deletion keys while an ordinary search/path field is focused. Help retains
its documented Ctrl+U/D scrolling shortcut even from its search input.

With a loaded-message search active, F3/Shift+F3 cycles result previews. `n/N`
provides the same navigation outside text inputs. Enter explicitly commits the
selected result to the timeline; preview navigation does not fetch history or
filter the timeline. Alt+Left retains the existing Back to source route.

Reply, Thread, Edit, Copy, Download and Open message links are searchable
contextual commands when invoked from an eligible message. Existing local
`r/e/y/i/o/b` keys retain their meanings; `t` opens a thread and F2 edits an
eligible own message. With multiple visible links, Open message links presents
a keyboard-selectable list, including later links. Changed messages/links are
rejected before opening a stale selection. Single-link activation stays direct.

Ctrl+C copies ordinary text selection and no longer exits. Ctrl+Q is Quit;
Ctrl+Z/Shift+Ctrl+Z undo/redo ordinary fields rather than suspending the app.
Secret fields retain their separate masked editing rules and do not gain a
secret-copy or undo-history path. Login now has a themed F1 Help control;
Escape dismisses that help before backing out of the sign-in step. Media keys
are searchable from authenticated Help. The accepted
[foundation plan](../planning/keyboard-foundation.md) records keyboard migration.
Defaults are supplied in Rust and can be customized through the
[Lua configuration guide](lua-configuration.md). Action scripts, macros and hot
reload remain deferred.
