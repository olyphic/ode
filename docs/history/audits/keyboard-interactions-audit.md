---
kind: audit
status: historical
source_revision: d14c7c9
audited: 2026-11-24
---

# Keyboard and interaction audit

Source snapshot: `d14c7c9` on `main`, after Ctrl+P became the room picker and
Ctrl+Shift+P became commands. This is a source audit, not a claim that every
focus transition was exercised on every terminal. The active follow-up is
[Keyboard navigation](../../planning/keyboard-navigation.md). Existing runtime
results remain at their original checkpoints; this audit introduces no bindings.

## Implementation follow-up correction

During the subsequent keyboard implementation, a measured regression test and
inspection of native `ScrollBox::run` corrected an error in this original audit:
`ScrollAction::PageUp/PageDown` already moves **half** a viewport. The earlier
classification as full-page inferred behavior from the enum name. Thus original
context Ctrl+U/D already matched half-pages; the real discrepancy was that
PageUp/PageDown also moved half-pages despite the full-page description. Native
Up/Down also moves one-fifth of a viewport rather than a row. The implementation
now explicitly separates row, half-page and full-page movement in context bodies.
K05's original full-page characterization below is superseded by this correction;
other baseline tables and counts retain their `d14c7c9` snapshot identity. See the
[active plan](../../planning/keyboard-navigation.md) for delivered scope and checks.

## Findings at a glance

- The shared registry contains **47 command definitions**: **20 have registry
  shortcuts**, **27 do not**. Nine of those 27 have direct message-local keys;
  **18 lack a dedicated shortcut**, while remaining discoverable in commands
  when available. These counts are definitions, not unique physical key presses
  or a percentage of all UI interactions.
- **40 widget-help declarations** describe additional local operations. They are
  help metadata, not executable bindings. Actual handlers live in several files.
- The underlying text editor supplies **63 binding entries**. Base app capture
  overrides several before they reach the editor. Native lists, scroll boxes,
  buttons, tab selectors and App defaults add more behavior.
- Unconsumed **Ctrl+C quits**; **Ctrl+Z suspends on Unix**. They are inherited
  defaults outside our Help registry. Ctrl+C is not a copy shortcut here.
- The main gaps are consistent focus/search/navigation and complete action
  discovery. Most buttons already have a Tab → Enter/Space route; lack of a
  dedicated shortcut does not make them mouse-only.
- Individual later links in a multi-link message have no equivalent keyboard
  destination picker. The message menu opens only the first visible link.
- Help has drift: parent-Space back navigation is advertised without a matching
  parent-stack handler, media/auth keys are missing, and several aliases are
  omitted. Source review also found shared-list keymap mutation worth regression
  testing before calling picker navigation consistent.

## Scope and routing

Reviewed all application-defined key handlers and pointer activation sites under
`src/frontend`, shared `commands.rs`, local message actions, login/unlock/secret
fields, and used native widget defaults. Backend events without a UI action,
CLI switches, unimplemented Matrix features, OS dialogs and terminal-owned menu
shortcuts are outside the app keymap. Their limits are called out rather than
inventing shortcuts for missing behavior.

[Client capture](../../../src/frontend/ui.rs) dispatches in this order: global
registry actions; finder; room picker; Help; `?` outside editors; inspector;
context/readers; composer completion; message keys; Escape; media; attachment
Browse; dialog focus trapping; Base registry actions; native widget/default keys.
More specific handlers can consume keys before later layers. This order matters
more than merely listing a combination in Help.

**Global** currently means commands, F1 Help and Ctrl+Q inside the authenticated
client. **Base** means chat with no modal dialog, including most text inputs;
it does not mean normal-mode-only. Ctrl+P is Base, so it cannot replace an open
modal, whereas Ctrl+Shift+P can. Login is a separate app with its own bindings;
the authenticated client's global keys do not automatically exist there.

## Shared command inventory

Every `Definition::new` in [commands.rs](../../../src/frontend/commands.rs) is
listed below. All except command-palette self-invocation, focus-toggle,
previous/next room and page scrolling are palette-discoverable; availability is
contextual. Message commands require a suitable current target and permissions;
search/upload/history require a view; favorite/members require a known room;
sign-in-again requires session expiry. Palette message actions use the focus that
invoked it, not a stale selection left behind while composing.

`—` in the shortcut column means no registry binding. The final column shows a
local key where one exists, or the scope of the registry binding. `Action::Room`
is a parameterized destination dispatched by the room picker, not a missing
48th named command. Appearance has three concrete definitions.

| Stable command ID | Command | Registry shortcut | Scope or direct local route |
| --- | --- | --- | --- |
| `command.palette.show` | Command palette | Ctrl+Shift+P | Global |
| `rooms.picker` | Go to room… | Ctrl+P; Ctrl+R alias | Base |
| `spaces.picker` | Switch space… | — | — |
| `account.switch` | Accounts / Sign in | — | — |
| `account.sign_in_again` | Sign in again | — | — |
| `composer.focus` | Write a message | Ctrl+J; linefeed alias | Base |
| `details.focus` | Focus right panel | Ctrl+L | Base |
| `messages.focus` | Focus messages | Ctrl+K | Base |
| `rooms.focus` | Focus rooms | Ctrl+H | Base |
| `focus.toggle` | Switch rooms / composer focus | Ctrl+Space | Base |
| `conversation.search` | Find in conversation | Ctrl+F | Base |
| `conversation.latest` | Jump to latest messages | — | — |
| `conversation.newer` | Show newer messages | — | — |
| `conversation.older` | Load earlier messages | — | p on a message |
| `sidebar.toggle` | Toggle room sidebar | Ctrl+B | Base |
| `context.toggle` | Toggle context panel | Ctrl+\ | Base |
| `room.previous` | Previous room | Alt+↑ | Base |
| `room.next` | Next room | Alt+↓ | Base |
| `room.unread.previous` | Previous unread room | Alt+Shift+↑ | Base |
| `room.unread.next` | Next unread room | Alt+Shift+↓ | Base |
| `conversation.page_up` | Scroll conversation up | PageUp | Base |
| `conversation.page_down` | Scroll conversation down | PageDown | Base |
| `room.details` | Show members | — | — |
| `room.join` | Join a room | — | — |
| `attachment.upload` | Attach a file | Ctrl+O | Base |
| `device.verify` | Verify devices | — | — |
| `appearance.auto` | Appearance: Auto | — | — |
| `appearance.light` | Appearance: Light | — | — |
| `appearance.dark` | Appearance: Dark | — | — |
| `encryption.recovery` | Restore encrypted history | — | — |
| `account.logout` | Log out | — | — |
| `help.shortcuts` | Keyboard shortcuts | F1 | Global |
| `app.quit` | Quit ode | Ctrl+Q | Global |
| `room.favorite` | Favorite room | — | — |
| `message.image.view` | View image | — | — |
| `message.video.play` | Play video | — | — |
| `message.send.retry` | Retry send | — | r on a failed send |
| `message.send.cancel` | Cancel send | — | x on a failed send |
| `message.react` | React to message | — | e on a message |
| `message.actions.show` | Message actions | Shift+F10; Menu alias | Base |
| `message.reactions.show` | Who reacted | — | a / Alt+Enter on a message |
| `message.readers.show` | Who has read | — | v on a message |
| `message.spoilers.reveal` | Reveal spoilers | — | — |
| `message.spoilers.hide` | Hide spoilers | — | — |
| `message.inspect` | Inspect message | — | i on a message |
| `message.original` | Jump to original | — | o on a reply / inspector body |
| `message.reference.back` | Back to reply | — | b on a message |

## Local bindings by surface

These supplement the registry. A local action requires that surface/focus and a
currently eligible target; the same letter in a text field remains ordinary text.
Source links identify the executable handlers rather than just Help labels.

### Conversation and composer

| Surface | Keys / interaction | Current result |
| --- | --- | --- |
| Composer | Enter; Ctrl+Enter; Alt+Enter | Send; active completion intercepts Enter first |
| Composer | Shift+Enter | Newline with distinct terminal reporting |
| Composer | Escape | Dismiss completion first; otherwise cancel reply/edit context and focus composer |
| Composer completion | `@` + member text; `:` + shortcode text | Offer mentions/emoji; known closing shortcode may convert in prose |
| Completion list | Up/Down; Tab/Enter; Escape | Select; insert without sending; dismiss |
| Chat outside editors | `?` | Contextual Help; typing `?` in the composer stays text |
| Message card | Up/Down or `k/j` | Previous/next loaded selectable message |
| Message card | `gg`; `G` | First/last **loaded** message, not start/end of server history |
| Message card | Ctrl+U / Ctrl+D | Select a message roughly half a viewport away |
| Message card | `p` | Request older history if available |
| Message card | `r` | Reply; **retry** instead for a failed outgoing send |
| Failed outgoing card | `x` | Cancel failed send |
| Message card | `e`; `y`; `v` | React; copy visible message text; known public readers |
| Message card | `a` or Alt+Enter | Who reacted |
| Message card | `i`; `o`; `b` | Inspect; follow reply original; return to source of last reference jump |
| Message child control | `i/o/b` outside editors | Same reference/inspection routes, using invoking target |
| Message card | Enter | More actions menu |
| Message card | Space | Select and focus its contextual action strip |
| Message card | Escape | Leave message selection for composer |
| Reaction chip | Enter/Space | Toggle own reaction, or show people when reaction cannot be changed |
| Reaction chip | Alt+Enter | People for this reaction |
| Read-position badge | Enter/Space | Open known readers (equivalent to pointer badge activation) |
| Selected text | Mouse release | Native copy-on-select; message-letter actions are suppressed while text is selected |

Sources: [message/composer dispatch](../../../src/frontend/ui.rs),
[mentions and emoji](../../../src/frontend/emoji_completion_ui.rs),
[read-position badges](../../../src/frontend/read_receipts_ui.rs).

### Rooms, Spaces and quick pickers

| Surface | Keys | Current result |
| --- | --- | --- |
| Room list | `j/k`, Up/Down; Shift+Up/Down | Move selection; native fast move with Shift |
| Room list | `h/l`, Left/Right | Collapse/expand folder |
| Room list | Enter/Space | Open room or disclose folder |
| Room list | PageUp/PageDown, Home/End | Page selection; first/last row |
| Room list | `/` | Focus sidebar room filter |
| Room filter | Enter/Down; Escape | Focus results; clear filter and return to list |
| Room picker input/list | Up/Down; Enter | Select an actionable row, skipping headings; open room/Space/Browse all |
| Browse-all room picker | Escape / Alt+Left | Return to scoped rooms; outside Browse all, Escape closes |
| Space picker | Ctrl+Enter | Pin/unpin selected actual Space |
| Picker prompt button | Tab then Enter/Space | Pin/unpin or leave Browse all, depending on mode |
| Rail Home/DM/Space/overflow | Tab then Enter/Space | Activate the selected scope or open switcher |
| Native Select when focused | `j/k`, arrows, Shift+arrows, PageUp/Down, Home/End, Enter/linefeed | Native list defaults, subject to app capture and shared-keymap mutation below |

Sources: [room picker](../../../src/frontend/room_picker_ui.rs),
[sidebar list](../../../src/frontend/sidebar_list.rs),
[rail](../../../src/frontend/space_navigation_ui.rs),
[native Select](../../../vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs).
Typing in picker input always searches. This is not a Vim normal/insert-mode picker.

### Context panel, inspector, search, Help and menus

| Surface | Keys | Current result |
| --- | --- | --- |
| Context body | `j/k`, arrows | Scroll vertically; native scroll also supports `h/l` horizontally |
| Context body | Ctrl+U/D or PageUp/Down | **Full-page** scroll, unlike message/Help half-page behavior |
| Generic context body | Home or single `g`; End or `G` | Top/bottom; single `g` differs from message `gg` |
| Context panel | Ctrl+H | Return focus to chat without necessarily hiding panel |
| Context panel | Escape | Close; reader filter can consume it first |
| Message inspector body | `o`; `b` | Original message; return to Members context |
| Readers/Reactions body | `/`; `b` | Focus people filter; return to parent context page |
| People filter | Down/Enter; Escape | Focus body; clear nonempty filter, then leave empty field |
| Compact Readers/Reactions modal | Ctrl+H | Close surface (different from wide-panel focus-only route) |
| Finder input/results | Up/Down; Enter | Move result preview; jump to its message in timeline |
| Finder/source context | Alt+Left | Return to captured search source; not a general history stack |
| Finder | Escape | Close, preserving query; no `n/N` or F3/Shift+F3 result navigation |
| Help input | Down | Focus scrolling Help body |
| Help | Ctrl+U/D | Half-page scroll even while Help search input has focus |
| Help | Escape | Clear nonempty Help query first; otherwise close |
| More menu | Up/Down; Enter or Space | Choose and execute message action; `j/k` explicitly removed |
| Shared modal input | Up/Down; Enter | Move menu selection; submit dialog's current primary action |
| Dialogs | Tab/Shift+Tab; Escape | Cycle registered visible controls; close/back according to owning surface |
| Focusable action button | Enter/Space | Activate; native controls retain their own behavior |
| Native focused ScrollBox | arrows, `h/j/k/l`, PageUp/Down, Home/End | Scroll; higher-priority handlers may override |

Sources: [details](../../../src/frontend/details_focus_ui.rs),
[inspector](../../../src/frontend/message_details_ui.rs),
[people](../../../src/frontend/read_receipts_ui.rs),
[finder](../../../src/frontend/message_find_ui.rs),
[Help](../../../src/frontend/help_ui.rs),
[activation primitive](../../../src/frontend/components.rs),
[native scroll](../../../vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs).

### Media, attachment, authentication and lifecycle

| Surface | Keys | Current result |
| --- | --- | --- |
| Image viewer | `+`/`=`; `-`/`_`; `0` | Zoom in/out; fit/reset |
| Image viewer | arrows, PageUp/Down | Pan / page pan; focused canvas inherits native ScrollBox motions |
| Image viewer | Tab, Enter/Space; Escape | Zoom/Fit/Close controls; close |
| Video viewer | Space | Play/pause canvas; on toolbar buttons Space retains button activation |
| Video viewer | Left/Right; Home or `0`; `m`; `o` | Seek ±5s; restart; mute; open externally |
| Video viewer | Tab, Enter/Space; Escape | Toolbar controls; close |
| Attach dialog | Ctrl+B | Native Browse (overrides sidebar toggle in this dialog) |
| Attach dialog | Path + Enter / Attach control; Escape | Inspect/confirm attachment as ready; close |
| Clipboard image paste | Terminal paste gesture | Existing attachment-review path; not a new Ctrl+V app binding |
| Login account cards | Up/Down; Enter/Space | Choose saved account / activate card |
| Login account cards | Delete/Backspace | Begin removal confirmation; not immediate deletion |
| Login identity/password/unlock fields | Enter | Contextual continue/sign-in/unlock action |
| Login SSO/OAuth selector | Left/Right; Enter | Switch method / continue; default `[`/`]` deliberately unbound |
| Login | Escape; Ctrl+Q | Step back/cancel; quit |
| Secret fields (password/recovery/passphrase) | Ctrl+A; Ctrl+U | Select whole secret; clear secret (regular editor Ctrl+A instead moves to line start) |
| Secret fields | Left/Right, Home/End, Backspace/Delete, paste | Grapheme-aware move/edit; selected secret cleared/replaced; separate implementation from normal editor |
| Login controls | Tab → Enter/Space | Browser/password mode, connection settings, account management, callback/copy link, passphrase alternative, retry/save/continue, cancel/back/confirm |
| Unconsumed App defaults | Ctrl+C; Ctrl+Z | Quit; suspend on Unix (not remote apps/Windows) |

Sources: [images](../../../src/frontend/image_viewer.rs),
[video](../../../src/frontend/video_viewer.rs),
[attachments](../../../src/frontend/attachment_ui.rs),
[login](../../../src/frontend/login.rs),
[unlock](../../../src/frontend/unlock_ui.rs),
[secret fields](../../../src/frontend/secret_field.rs),
[native App defaults](../../../vendor/opentui/packages/rust/crates/opentui/src/app/mod.rs).
Login has no shared command palette or F1 Help handler. “Always available” in
chat Help does not cover sign-in. OS-native file/browser UI owns its own keys.

## Interactions without dedicated shortcuts

The command table above is the exhaustive named-registry inventory. The table
below additionally covers local UI action families, including those missing from
that registry. Parameterized instances (each room, gallery item, user or device)
are grouped by the action they perform rather than counted as thousands of keys.
“Tab + activate” means a source-defined focusable control and Enter/Space
handler; it does not claim a fresh exhaustive reachability test at every width.

| Interaction family | Current keyboard route | Gap / disposition |
| --- | --- | --- |
| Switch Space / Home / DMs; pin Space | Commands → Switch space; focus rail/picker controls; Ctrl+Enter pins | No direct switcher binding; command-first is reasonable, consider Ctrl+Shift+O only if frequent |
| Accounts, add account, expired-session sign-in | Commands; sidebar/status/auth controls | No dedicated key; keep discoverable |
| Join room; accept invitation | Commands → Join; invitation button via Tab + activate | Accept invite has no named registry action; low-frequency, no hotkey needed |
| Show members / room details | Commands → Show members; inspector Members control | No direct open-members key; Ctrl+L focuses existing context and may fall back to composer |
| Favorite/unfavorite | Commands; header star via Tab + activate | No direct key; keep command/control unless usage warrants one |
| Latest live messages | Commands; floating latest button | `G` means last loaded, so no direct equivalent for returning from historical window |
| Newer history | Commands; Newer button | No direct key; not interchangeable with latest |
| Older history | `p` on focused message; Commands; top button | Has local key, but not callable from every focus |
| Back from thread | Back to conversation button via Tab + activate | No named command or dedicated key; `b` returns a reference jump, not arbitrary thread parent |
| Open thread | Message More → Thread | No direct key or shared registry action |
| Edit eligible own message | Message More → Edit | No direct key or shared registry action; existing `e` means react |
| Copy message | `y`; Message More → Copy | Direct local key exists; no shared registry action, so palette cannot search it |
| Reply | `r`; contextual strip / More | Direct local key exists; no shared registry action, so palette cannot search it |
| Download attachment | Message More → Download | No direct key or shared registry action |
| Open first visible link | Message More → Open link | No direct key or shared registry action |
| Choose second/later message link | Terminal pointer hyperlink activation | **Missing keyboard destination selection**, not just an unassigned hotkey |
| View image / play video | Commands for selected eligible message; menu; preview/button activation | No direct focused-message media key; keyboard route already exists |
| Load/retry image preview | Focus Load/Retry image button and activate | Local controls only; no named registry action |
| View all gallery images / individual image | Tab + activate View all / inspector image controls | No direct gallery navigation key; image controls cover received image items |
| Non-image gallery item actions | Metadata in inspector where supported | Unsupported per-item opening/downloading is a feature gap, not fixable by assigning a key |
| Expand/collapse long inspected message | Inspector control via Tab + activate | Local action only; no registry entry |
| Show/hide technical metadata; copy event ID | Inspector More details / Copy event ID controls | Local actions only; no registry entry |
| Reveal/hide spoilers | Contextual Commands, More, inspector control | Named actions but no direct key; deliberate explicit disclosure is appropriate |
| Specific person's reader/reaction facts; reaction filter | Focus participant/chip controls, activate; `/` focuses filter in body | Parameterized local actions; not shared named actions |
| Toggle a specific emoji reaction | Focus chip + Enter/Space; picker choice | Existing keyboard route; no per-emoji hotkey required |
| Return from search to source | Alt+Left / Back to source control | Present locally; reference/thread/page Back routes are not unified |
| Restore encryption / retry / verify with other device / skip | Commands → Restore; dialog controls, secret Enter | No per-step hotkeys needed; preserve explicit confirmation |
| Request/accept verification, start emoji, match/mismatch, cancel | Commands → Verify; Tab + activate request-specific controls | Local parameterized actions; no direct shortcuts, appropriate |
| Logout, account removal and confirmation | Commands/auth controls; Delete starts removal | Keep confirmation-based; no one-key destructive execution |
| Appearance Auto/Light/Dark | Commands | Intentionally no dedicated keys |
| Native browser callback/copy link, connection settings, unlock alternatives | Login controls via Tab + activate | No registry actions and no keyboard help on login; add help before assigning many shortcuts |
| Image wheel zoom/drag pan, message right-click, badge click, rail click | Viewer keys / More / readers / picker equivalents | Keyboard equivalents exist at action level; pointer gestures need no identical gesture mapping |

## Conflicts, discovery drift and behavior risks

| ID | Evidence at this revision | Consequence / recommended treatment |
| --- | --- | --- |
| K01 | `appearance::options` inherits App defaults: Ctrl+C quit, Ctrl+Z Unix suspend | Surprising for editor muscle memory; explicitly choose lifecycle policy and expose it in Help before changing defaults |
| K02 | Base Ctrl+K/H/J/L select named destinations, not geometry | Make directional actions with remembered focus and edge no-op; keep named focus commands separately |
| K03 | Base Ctrl+K overrides native delete-to-line-end; Ctrl+B/F override native move-left/right; linefeed alias takes Ctrl+J before editing | Define text-editing precedence intentionally; changing to directional Ctrl keys is a tradeoff, not conflict-free |
| K04 | Ctrl+Space switches rooms/composer; editor conventions use it for completion | Keep temporarily; consider moving focus-toggle to a documented cycle and using Ctrl+Space for completion only after an explicit redesign |
| K05 | Ctrl+U/D half-page in messages/Help, ScrollAction::PageUp/Down in context | Normalize half-page everywhere; preserve PageUp/Down as full-page |
| K06 | Message `gg`; generic context single `g`; lists Home without `gg` | Shared motion behavior and sequence cancellation are needed; do not trigger motions while typing |
| K07 | Base PageUp/Down scroll timeline except room-list and higher local handlers | A focused ordinary search/path field can still route paging to another surface; audit active-focus ownership rather than assuming every scroll is local |
| K08 | `rooms.picker.back` Help says parent Space + restore search/selection | Actual handler only leaves Browse all. Correct stale Help or implement an explicit parent stack; do not describe it as delivered |
| K09 | More renders shared `modal_list.unbind("j").unbind("k")`; no matching rebind found | Source-indicated history-dependent picker motions. Add a fresh/reopened-picker regression and construct per-surface keymaps |
| K10 | Registry Help includes 40 manually duplicated widget labels; media/auth/native/editor keys mostly absent; Ctrl+R/linefeed/Menu aliases omitted | Generate discovery from actual context-aware bindings and include aliases; separate effective from shadowed defaults |
| K11 | 6 local message actions lack registry IDs: Reply, Thread, Edit, Copy, Download, OpenLink | Palette/action invocation parity is incomplete even where a local letter works |
| K12 | Ctrl+P Base vs Ctrl+Shift+P Global | Room switching is blocked in modals; choose replacement/back behavior explicitly before making it Global |
| K13 | `o/b/i` message controls; inspector `b` = Members, people `b` = parent, search Alt+Left = source | Several unrelated back mechanisms; add a target-validating semantic Back before assigning more aliases |
| K14 | Image `+/-/0` matches key code without checking modifiers | Source permits modifier variants to zoom; tighten scope only alongside tests that protect intended `+` reporting |
| K15 | Alt+Left is text word-left natively, but finder captures it while editing query | Reserve as intentional navigation, document interception, preserve another word-left route |
| K16 | Regular Ctrl+A = line start; secret Ctrl+A = select all; native undo Ctrl+-/Super+Z, not Ctrl+Z | Editing is neither VS Code nor Vim insert defaults. Decide an editor profile; do not present Ctrl+A/C/Z/V as familiar app editing today |
| K17 | Help groups are ordered by invoking context, but still list other contexts, not only currently effective bindings | Mark context/availability/overrides; “Always available” must be scoped to the running client, not auth |
| K18 | `r` changes Reply to Retry on failed send; `G` does not restore live timeline | Make state-dependent meanings and loaded-only boundary behavior visible and test stable target changes |
| K19 | Space is intercepted by menu/video/message owners; generic controls also activate on Space | Preserve focus-specific activation, avoid adding global Space/leader capture in text or buttons |
| K20 | Under text selection, message navigation/action handling deliberately returns false | Whole-message `y` is not keyboard substring selection. A keyboard text-selection mode is currently absent from message cards |

K08/K09/K14 are static implementation findings requiring focused execution before
claiming a user-visible reproduction on all terminals. The rest follows explicit
routing/default behavior; none is a newly executed full-app acceptance claim.

## Terminal and host boundary

Ctrl+Shift+P depends on distinct modifiers. Legacy Ctrl+Shift+P/Ctrl+P can both
arrive as byte 0x10; Ctrl+H can equal Backspace, Ctrl+J linefeed, Ctrl+I Tab, and
Escape can prefix an Alt chord. Alt/Option can produce a character instead of a
modifier depending on host settings. Super/Command shortcuts can be consumed by
the terminal before ode sees them. Function keys can require Fn on a Mac.

The previous picker change has raw CSI-u / modifyOtherKeys regression coverage;
that is not proof of every Rex/tmux/SSH/legacy combination. A future binding must
have an action/menu route, and distinguishable-key tests where required. Keep
terminal pane management separate from ode pane management. No new mapping should
reconfigure Rex, a user's Neovim, or terminal settings automatically.

## Method, evidence and limits

Source inventory included application `.on_key`, `.on_key_capture`, `.matches`,
`.bind`, shared activation helpers, pointer-only candidates and generated/native
widget defaults. Button families were followed through `components::activate`
(Enter/Space), dialog-control lists and panel traversal. Registry counts and the
editor appendix were mechanically checked against the audited source. This is
an inventory of implemented frontend interaction families; it is not a proof
that every dynamic control is reachable in every room state or compact layout.

No new runtime code or shortcuts were changed for this audit. No full workspace,
server or native acceptance run was repeated. Follow-up work should add focused
regressions for K01–K20, especially dispatch precedence and repeated surface
entry, rather than a large test that just mirrors the table.

## Native text-editing inventory

These are all 63 entries in the pinned [generated editor table](../../../vendor/opentui/packages/rust/crates/opentui/src/generated.rs), grouped by action.
They are defaults, **not a promise that app capture lets each one through**.
`super` normally means Command on macOS when forwarded by the terminal.
Ordinary Input changes Enter/linefeed from Newline to Submit. The composer
changes Enter/Ctrl+Enter/Alt+Enter to Submit and Shift+Enter to Newline.
Terminal clipboard paste arrives as a paste event; no app default Ctrl+V paste
binding exists. Mouse selection auto-copies through App's default selection path.

| Editor action | Native default bindings |
| --- | --- |
| MoveLeft | `left`, `ctrl+b` |
| MoveRight | `right`, `ctrl+f` |
| MoveUp | `up` |
| MoveDown | `down` |
| SelectLeft | `shift+left` |
| SelectRight | `shift+right` |
| SelectUp | `shift+up` |
| SelectDown | `shift+down` |
| BufferHome | `home`, `super+up` |
| BufferEnd | `end`, `super+down` |
| SelectBufferHome | `shift+home`, `shift+super+up` |
| SelectBufferEnd | `shift+end`, `shift+super+down` |
| LineHome | `ctrl+a` |
| LineEnd | `ctrl+e` |
| SelectLineHome | `ctrl+shift+a` |
| SelectLineEnd | `ctrl+shift+e` |
| VisualLineHome | `alt+a`, `super+left` |
| VisualLineEnd | `alt+e`, `super+right` |
| SelectVisualLineHome | `shift+alt+a`, `shift+super+left` |
| SelectVisualLineEnd | `shift+alt+e`, `shift+super+right` |
| DeleteWordBackward | `ctrl+w`, `ctrl+backspace`, `alt+backspace` |
| DeleteWordForward | `alt+d`, `alt+delete`, `ctrl+delete` |
| DeleteLine | `ctrl+shift+d` |
| DeleteToLineEnd | `ctrl+k` |
| DeleteToLineStart | `ctrl+u`, `super+backspace` |
| Backspace | `backspace`, `shift+backspace` |
| Delete | `ctrl+d`, `delete`, `shift+delete` |
| Newline | `enter`, `linefeed` |
| Submit | `alt+enter` |
| Undo | `ctrl+-`, `super+z` |
| Redo | `ctrl+.`, `shift+super+z` |
| WordForward | `alt+f`, `alt+right`, `ctrl+right` |
| WordBackward | `alt+b`, `alt+left`, `ctrl+left` |
| SelectWordForward | `shift+alt+f`, `shift+alt+right` |
| SelectWordBackward | `shift+alt+b`, `shift+alt+left` |
| SelectAll | `super+a` |
