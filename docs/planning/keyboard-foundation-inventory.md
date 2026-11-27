---
kind: plan
status: current
---

# Keyboard foundation coverage inventory

Baseline source checkpoint: `0e4c245` (clean main, 2026-11-24).
Implementation checkpoint: `0d3a347` (2026-11-25), accepted locally on macOS arm64.
All F0–F5 surface ownership and source-ledger dispositions below are resolved.
The ledger preserves the starting owners, including native maps; the
[execution record](../history/results/keyboard-foundation-results.md) and
[manifest](../history/baselines/2026-11-25-keyboard-foundation.json) distinguish
final verification from historical focused checkpoints and state platform limits.

The subsequent [public configuration implementation](keyboard-configuration.md)
adds pure metadata, ordered TOML/JSON providers and explicit capability selectors.
Its [configuration execution record](../history/results/keyboard-configuration-results.md)
tracks the additional KC findings and verification; the original surface ledger
and foundation counts below remain historical evidence.

## Frozen composition and lifetime contracts

Semantic paths are root-first at the adapter boundary; OpenTUI focus paths are
leaf-first. Contexts match focus-within unless the surface denotes an exact input
or selected control. A modal starts a new input boundary; only explicitly declared
application bindings cross it. Layout changes alone do not change context names.

Precedence is context depth, explicit local binding over capability inheritance,
number of required state conditions, then provider rank. Ordinary applicability
guards and structural facts implied by a fine context do not add state priority;
the configuration follow-up applies these consistently to defaults and user rules.
Equal-priority rules for the
same normalized key are errors. Registration order is never a policy. Conditional
rules are eligible only while all declared facts match. Action availability does
not affect eligibility. A selected unavailable invocation consumes and reports a
reason; edge movement is a quiet successful operation.

A specific-key removal matches normalized strokes and action identity across all
inherited providers at the named context and its descendants. An action removal
matches every inherited key for that action. Neither changes siblings or action
registration. Explicit blocking consumes a key without invoking an action. Replacing
means removing the inherited action/key then adding the replacement; addition keeps
other keys. Native maps must be compiled from the same effective set.

Pending chords expire after one second. A mismatch clears pending input and lets
the mismatching event continue normally, with no replay of swallowed prefixes.
Escape cancels pending input. Releases never advance sequences; repeats must not
start or advance chords. Paste is text input and cancels pending input without key
simulation. Instance, session, entity revision, boundary and generation changes
cancel pending input even when semantic selectors remain identical. Timeout work
must carry generation identity (the initial core uses synchronous deadlines).

Discovery captures descriptors, facts, session/instance identity and entity
references before taking focus. Nested discovery preserves that origin. Effective
binding queries use the origin and current generation; availability and execution
resolve live targets. Missing targets never retarget. Help and palette typing use
live focus, independently of their discovery origin.

Compile the entire candidate, including native adapter maps and discovery, before
activation between input events. Invalid initial state is initialization failure;
invalid replacement retains every active artifact and pending sequence. Successful
replacement swaps the entire generation and cancels pending input. No file reload
or serialization syntax is introduced.

## Surface registry and ownership

| Context family | Operations / capability owner after migration | Disposition |
| --- | --- | --- |
| `app`, `chat` | Shared named commands in `keyboard_client`; explicit app/login focus, quit, clipboard and cancel operations | R |
| `space_rail`, `room_list`, `room_search` | Imported scroll/selection/editing maps; `sidebar_list` and canonical navigation tree/filter operations | R + N |
| `timeline`, `message`, `message_actions`, `message.reaction`, `message.attachment` | Message target registry, menu/palette/native control adapters, single union chord engine | R |
| `composer`, `composer.completion` | Composer editing/send/newline and completion eligibility in `keyboard_client` | R + N |
| `room_picker.query`, `.results`, `space_picker.query`, `.results` | Canonical shared picker rules with distinct semantic selectors; editor/selection adapters | R + N |
| `palette.query`, `.results` | Captured discovery origin; live query/selection adapters and common action invocation | R + N |
| `help.query`, `.body` | Effective generation queries and live availability; explicit query half-page exception | R + N |
| `conversation_search.query`, `.results` | Finder adapter and captured source; retained-chat actions require `finder.shown` | R + N |
| `details`, `message_details`, `readers`, `reactions`, child `.query`/`.body` contexts | Parent/filter/close/row/page/half-page operations, independent of wide/narrow placement | R + N |
| `dialog`, `.query`, `.results`, focused controls | Generic native adapters and declared control activation; operation ownership follows the specific surface | R + N |
| Login, account picker/removal, unlock, recovery | Login and account state rules, isolated secret operations, native ordinary field adapters | R + N |
| `secret`, applicable secret subcontexts | Restricted `secret.*` operations; raw character/paste insertion only at the input boundary | R + N + A |
| `image`, `gallery`, `video`, canvas/control subcontexts | Image/gallery/video rules, explicit pan/zoom/page/play/seek/mute and toolbar activation | R + A |

Ordinary text insertion, IME/native editing storage and bracketed paste are input
adapters, but supported editing operations must be registered and remappable.
Secret operations are separately registered and must not capture secret text in
invocation metadata, snapshots or diagnostics. Native clipboard/selection and
focus defaults must be audited alongside the explicit app bindings.

## Current implementation ownership

All declared operations are registered or explicitly classified below. Acceptance
is complete on macOS arm64; exact source/binary identities, checks and limits live
in the [execution record](../history/results/keyboard-foundation-results.md).

| Slice | Implemented ownership | Acceptance status |
| --- | --- | --- |
| F0 | Surface/owner ledger; semantic selector, precedence, scoped removal, origin and lifetime contracts | Complete; residual source audit and independent review closed |
| F1 | Registry/typed arguments; canonical composer; App/control/session identity; prepared cross-surface activation; one union OpenTUI sequence engine | Accepted: 41 focused contracts and current frontend/native coverage |
| F2 | Message/menu/palette invocation; unavailable/stale entity checks; composer/native editing/send/completion | Accepted: actual-client, frontend and native checks |
| F3 | Navigation, tree/list/filter/search, dialogs, details/readers/reactions, focus and activation; exact-body/local default copies | Accepted: actual-widget and native wide/narrow/fresh/reopened checks |
| F4 | Login/accounts/unlock/recovery; restricted secret editing; image/gallery/video; native app defaults disabled in favor of registered operations | Accepted: login/secret and all registered account/media native cases |
| F5 | Effective Help/palette/hints; captured origin and live availability; context inspector; residual adapter classification | Accepted: effective discovery, source audit and independent review closed |

The finite selector registry lives in `keyboard::CONTEXTS`. Current adapters use
`palette`, `readers`, `reactions`, `image`, `gallery` and `video` as their canonical
surface names. The finite registry also reserves the original longer proposed
names, but those names are not implicit aliases for the current live paths.
Providers must target an actually supported surface/action combination. Independently focused `.query`, `.results` and `.body` children
follow the same semantic surface through panel/dialog layout changes. Generic
ordinary editing/selection adapters may supply shared capability contexts;
placement alone must not silently change effective bindings.

## Raw input and native adapter boundaries

The current residual categories are classified below and under the residual audit.
The final source search was repeated at `0d3a347`; no unclassified shortcut owner remains. The
dispositions are: **R**, a registered named operation/default; **N**, native text,
paste, IME or storage handling; and **A**, an explicit parsing/transport/library
adapter boundary. A category does not authorize an alternate shortcut dispatcher.

- OpenTUI parsing/matching and canonical-key normalization are input translation,
  not another application shortcut selector. `enter` and `return` normalize to
  one event identity before validation, removal and engine installation.
- Native `.bind` declarations used to build a Rust default set are imported into
  named foundation rules. Installed native shortcut maps are empty for migrated
  controls; ordinary text/paste storage remains native.
- Secret character insertion checks raw input modifiers without putting secret
  values into action arguments, discovery, snapshots or diagnostics.
- App focus traversal, clipboard ownership, terminal suspend/exit defaults and
  dynamic widget lifetimes need explicit application adapter ownership. A residual
  behavior-producing shortcut check is not resolved merely by calling it an adapter.

## Existing intentional exceptions

- KF04: enhanced Ctrl+J moves panes; legacy linefeed remains submit/newline in
  editors. Identical terminal events cannot acquire distinct configurable meaning.
- KF09: Help query Ctrl+U/D scrolls its body; ordinary editors retain deletion.
- KF10: row, page and half-page scrolling remain separate distances. Native
  ScrollAction names do not establish those distances.
- Secret fields deliberately omit ordinary undo/history/clipboard export.

## Source ledger

Every bullet below is a historical source observation at `0e4c245`, not a claim
that the old handler still exists. The disposition directly below each source
heading applies to every row in that group; mixed groups identify the exact
native-text exception. R/N/A are defined above. Tests are excluded. Original line
numbers remain stable evidence even after migration removed or moved that code.
Native library-only classes are explicitly classified as unused by this frontend,
rather than mistaken for additional live ode surfaces.


### src/frontend/commands.rs

Disposition: **R** — shared command metadata/defaults moved through the common registry; the old raw lookup is test-only and static help-only records were deleted.

- `src/frontend/commands.rs:912`: `.filter(|shortcut| shortcut.bindings.iter().any(|binding| key.matches(*binding)))?;`

### src/frontend/components.rs

Disposition: **R** — `control.activate` declares Enter/Space; pointer and keyboard activation reach the live control behavior.

- `src/frontend/components.rs:169`: `if key.matches("enter") || key.matches("space") {`

### src/frontend/details_focus_ui.rs

Disposition: **R** — canonical navigation and native scroll adapters own every former shortcut; exact-body facts preserve scrolling distances.

- `src/frontend/details_focus_ui.rs:202`: `if key.matches("ctrl+h") {`
- `src/frontend/details_focus_ui.rs:207`: `if key.matches("escape") {`
- `src/frontend/details_focus_ui.rs:218`: `let action = if key.matches("j") || key.matches("down") {`
- `src/frontend/details_focus_ui.rs:220`: `} else if key.matches("k") || key.matches("up") {`
- `src/frontend/details_focus_ui.rs:222`: `} else if key.matches("ctrl+d") || key.matches("pagedown") {`
- `src/frontend/details_focus_ui.rs:224`: `} else if key.matches("ctrl+u") || key.matches("pageup") {`
- `src/frontend/details_focus_ui.rs:226`: `} else if key.matches("home") {`
- `src/frontend/details_focus_ui.rs:228`: `} else if key.matches("end") || key.matches("shift+g") {`
- `src/frontend/details_focus_ui.rs:237`: `if readers && key.matches("/") {`
- `src/frontend/details_focus_ui.rs:242`: `if !readers && (key.matches("tab") || key.matches("shift+tab")) {`
- `src/frontend/details_focus_ui.rs:252`: `let next = if key.matches("shift+tab") {`

### src/frontend/help_ui.rs

Disposition: **R** — effective Help uses captured origin/current generation; query input stays live, with explicit scoped clear/half-page operations.

- `src/frontend/help_ui.rs:142`: `if key.matches("ctrl+u") || key.matches("ctrl+d") {`
- `src/frontend/help_ui.rs:146`: `if key.matches("ctrl+u") {`
- `src/frontend/help_ui.rs:154`: `if key.matches("escape") && !self.modal_input.value().is_empty() {`

### src/frontend/image_viewer.rs

Disposition: **R + A** — named image operations replace every former raw zoom/pan/page/close branch; native image/graphics transport remains an adapter.

- `src/frontend/image_viewer.rs:379`: `KeyCode::Char('+' | '=') => self.zoom(app, true),`
- `src/frontend/image_viewer.rs:380`: `KeyCode::Char('-' | '_') => self.zoom(app, false),`
- `src/frontend/image_viewer.rs:381`: `KeyCode::Char('0') => self.reset_zoom(app),`
- `src/frontend/image_viewer.rs:382`: `_ if key.matches("left") => {`
- `src/frontend/image_viewer.rs:385`: `_ if key.matches("right") => {`
- `src/frontend/image_viewer.rs:388`: `_ if key.matches("up") => {`
- `src/frontend/image_viewer.rs:391`: `_ if key.matches("down") => {`
- `src/frontend/image_viewer.rs:394`: `_ if key.matches("pageup") => {`
- `src/frontend/image_viewer.rs:397`: `_ if key.matches("pagedown") => {`
- `src/frontend/image_viewer.rs:400`: `_ if key.matches("escape") => {`

### src/frontend/keyboard_ui.rs

Disposition: **R** — canonical navigation/clipboard/pane operations and the single union sequence engine replace all former dispatch and `gg` state.

- `src/frontend/keyboard_ui.rs:16`: `.bind("ctrl+z", EditorAction::Undo)`
- `src/frontend/keyboard_ui.rs:17`: `.bind("ctrl+shift+z", EditorAction::Redo);`
- `src/frontend/keyboard_ui.rs:25`: `.bind("ctrl+z", EditorAction::Undo)`
- `src/frontend/keyboard_ui.rs:26`: `.bind("ctrl+shift+z", EditorAction::Redo);`
- `src/frontend/keyboard_ui.rs:137`: `if !key.matches("g") {`
- `src/frontend/keyboard_ui.rs:140`: `if key.matches("ctrl+c") {`
- `src/frontend/keyboard_ui.rs:162`: `if key.matches("linefeed") &&`
- `src/frontend/keyboard_ui.rs:181`: `let half = key.matches("ctrl+u") || key.matches("ctrl+d");`
- `src/frontend/keyboard_ui.rs:182`: `let first = if key.matches("g") {`
- `src/frontend/keyboard_ui.rs:201`: `let last = key.matches("shift+g");`
- `src/frontend/keyboard_ui.rs:217`: `} else if key.matches("ctrl+u") {`
- `src/frontend/keyboard_ui.rs:238`: `return key.matches("g");`
- `src/frontend/keyboard_ui.rs:240`: `let paging = half || key.matches("pageup") || key.matches("pagedown");`
- `src/frontend/keyboard_ui.rs:259`: `if key.matches("pageup") || key.matches("pagedown") {`
- `src/frontend/keyboard_ui.rs:263`: `if key.matches("pageup") {`
- `src/frontend/keyboard_ui.rs:271`: `if key.matches("j") || key.matches("down") || key.matches("k") || key.matches("up") {`
- `src/frontend/keyboard_ui.rs:274`: `if key.matches("k") || key.matches("up") {`
- `src/frontend/keyboard_ui.rs:286`: `if key.matches("ctrl+u") {`
- `src/frontend/keyboard_ui.rs:302`: `return key.matches("g");`

### src/frontend/login.rs

Disposition: **R + N** — named form/account/method/focus operations; ordinary character and paste handling remain native after map import.

- `src/frontend/login.rs:209`: `methods.unbind("[").unbind("]");`
- `src/frontend/login.rs:449`: `ui.bind(app);`
- `src/frontend/login.rs:524`: `.bind("ctrl+z", EditorAction::Undo)`
- `src/frontend/login.rs:525`: `.bind("ctrl+shift+z", EditorAction::Redo);`
- `src/frontend/login.rs:568`: `if ui.busy.get() && !key.matches("tab") && !key.matches("shift+tab") {`
- `src/frontend/login.rs:581`: `if key.matches("enter") {`
- `src/frontend/login.rs:589`: `if key.matches("enter") {`
- `src/frontend/login.rs:597`: `if key.matches("enter") {`
- `src/frontend/login.rs:613`: `if key.matches("delete") || key.matches("backspace") {`
- `src/frontend/login.rs:616`: `} else if key.matches("down") || key.matches("up") {`
- `src/frontend/login.rs:620`: `let next = if key.matches("down") {`
- `src/frontend/login.rs:634`: `if key.matches("f1") {`
- `src/frontend/login.rs:638`: `} else if key.matches("escape") && ui.keyboard_help.is_visible() {`
- `src/frontend/login.rs:642`: `} else if key.matches("ctrl+c") {`
- `src/frontend/login.rs:653`: `} else if key.matches("ctrl+q") {`
- `src/frontend/login.rs:656`: `} else if key.matches("escape") {`
- `src/frontend/login.rs:660`: `!key.matches("tab") &&`
- `src/frontend/login.rs:661`: `!key.matches("shift+tab") &&`

### src/frontend/message_details_ui.rs

Disposition: **R** — parent/close/original/filter/scroll operations are registered for panel and modal selectors.

- `src/frontend/message_details_ui.rs:1013`: `if readers_modal && key.matches("ctrl+h") {`
- `src/frontend/message_details_ui.rs:1022`: `if self.read_by_filter.is_focused() && key.matches("escape") {`
- `src/frontend/message_details_ui.rs:1032`: `if key.matches("b") {`
- `src/frontend/message_details_ui.rs:1036`: `if key.matches("/") {`
- `src/frontend/message_details_ui.rs:1040`: `let scroll = if key.matches("j") || key.matches("down") {`
- `src/frontend/message_details_ui.rs:1042`: `} else if key.matches("k") || key.matches("up") {`
- `src/frontend/message_details_ui.rs:1044`: `} else if key.matches("ctrl+d") || key.matches("pagedown") {`
- `src/frontend/message_details_ui.rs:1046`: `} else if key.matches("ctrl+u") || key.matches("pageup") {`
- `src/frontend/message_details_ui.rs:1062`: `if key.matches("escape") {`
- `src/frontend/message_details_ui.rs:1072`: `if key.matches("b") {`
- `src/frontend/message_details_ui.rs:1076`: `if key.matches("o") {`
- `src/frontend/message_details_ui.rs:1083`: `let scroll = if key.matches("j") || key.matches("down") {`
- `src/frontend/message_details_ui.rs:1085`: `} else if key.matches("k") || key.matches("up") {`
- `src/frontend/message_details_ui.rs:1087`: `} else if key.matches("ctrl+d") || key.matches("pagedown") {`
- `src/frontend/message_details_ui.rs:1089`: `} else if key.matches("ctrl+u") || key.matches("pageup") {`

### src/frontend/message_find_ui.rs

Disposition: **R** — finder selection/result/source actions and retained-chat conditions replace raw key tests.

- `src/frontend/message_find_ui.rs:478`: `let next = key.matches("f3") || (!editing && key.matches("n"));`
- `src/frontend/message_find_ui.rs:479`: `let previous = key.matches("shift+f3") || (!editing && key.matches("shift+n"));`
- `src/frontend/message_find_ui.rs:504`: `if key.matches("alt+left") &&`
- `src/frontend/message_find_ui.rs:512`: `if key.matches("escape") && (focused || panel_focus) {`
- `src/frontend/message_find_ui.rs:516`: `if (key.matches("tab") || key.matches("shift+tab")) && (focused || panel_focus) {`
- `src/frontend/message_find_ui.rs:532`: `let next = if key.matches("shift+tab") {`
- `src/frontend/message_find_ui.rs:543`: `if key.matches("escape") {`
- `src/frontend/message_find_ui.rs:547`: `if key.matches("down") || key.matches("up") {`
- `src/frontend/message_find_ui.rs:548`: `self.finder_results.perform(if key.matches("down") {`
- `src/frontend/message_find_ui.rs:555`: `if key.matches("enter") {`

### src/frontend/read_receipts_ui.rs

Disposition: **R** — filter/body/close/focus actions are canonical declarations with live target resolution.

- `src/frontend/read_receipts_ui.rs:474`: `if key.matches("down") || key.matches("enter") {`
- `src/frontend/read_receipts_ui.rs:614`: `if key.matches("escape") && (panel_focused || !editing) {`
- `src/frontend/read_receipts_ui.rs:619`: `let action = if key.matches("pageup") {`
- `src/frontend/read_receipts_ui.rs:621`: `} else if key.matches("pagedown") {`
- `src/frontend/read_receipts_ui.rs:623`: `} else if key.matches("home") {`
- `src/frontend/read_receipts_ui.rs:625`: `} else if key.matches("end") {`
- `src/frontend/read_receipts_ui.rs:627`: `} else if key.matches("up") {`
- `src/frontend/read_receipts_ui.rs:629`: `} else if key.matches("down") {`
- `src/frontend/read_receipts_ui.rs:647`: `if (key.matches("tab") || key.matches("shift+tab")) &&`
- `src/frontend/read_receipts_ui.rs:650`: `controls[if key.matches("shift+tab") {`

### src/frontend/room_picker_ui.rs

Disposition: **R** — Room and Space picker share declarations while retaining distinct query/results selectors and eligibility facts.

- `src/frontend/room_picker_ui.rs:381`: `if key.matches("ctrl+enter") && self.room_picker.borrow().mode == Mode::Spaces {`
- `src/frontend/room_picker_ui.rs:385`: `if (key.matches("escape") || key.matches("alt+left")) && self.room_picker.borrow().all_rooms`
- `src/frontend/room_picker_ui.rs:392`: `if key.matches("down") || key.matches("up") {`
- `src/frontend/room_picker_ui.rs:395`: `self.modal_list.perform(if key.matches("down") {`

### src/frontend/secret_field.rs

Disposition: **R + N + A** — former editing branches are registered `secret.*` operations; only printable character insertion and paste remain raw restricted input adapters.

- `src/frontend/secret_field.rs:94`: `if key.matches("ctrl+a") {`
- `src/frontend/secret_field.rs:96`: `} else if key.matches("ctrl+u") {`
- `src/frontend/secret_field.rs:100`: `KeyCode::Char(character)`
- `src/frontend/secret_field.rs:107`: `KeyCode::Backspace => {`
- `src/frontend/secret_field.rs:116`: `KeyCode::Delete => {`
- `src/frontend/secret_field.rs:124`: `KeyCode::Left => {`
- `src/frontend/secret_field.rs:128`: `KeyCode::Right => {`
- `src/frontend/secret_field.rs:132`: `KeyCode::Home => {`
- `src/frontend/secret_field.rs:136`: `KeyCode::End => {`

### src/frontend/sidebar_list.rs

Disposition: **R** — native Select defaults are imported as named operations; the backing ScrollBox map is empty.

- `src/frontend/sidebar_list.rs:75`: `.set_keymap(Keymap::new());`
- `src/frontend/sidebar_list.rs:84`: `keymap: RefCell::new(Select::default_keymap()),`
- `src/frontend/sidebar_list.rs:469`: `let keymap = self.0.keymap.borrow().clone().bind(key, action);`

### src/frontend/ui.rs

Disposition: **R + N + A** — former surface shortcuts use canonical registries/adapters; native ordinary text/paste and actual widget mutation remain documented boundaries.

- `src/frontend/ui.rs:385`: `.bind("enter", EditorAction::Submit)`
- `src/frontend/ui.rs:386`: `.bind("shift+enter", EditorAction::Newline)`
- `src/frontend/ui.rs:387`: `.bind("ctrl+enter", EditorAction::Submit)`
- `src/frontend/ui.rs:388`: `.bind("alt+enter", EditorAction::Submit);`
- `src/frontend/ui.rs:641`: `if key.matches("enter") || key.matches("space") {`
- `src/frontend/ui.rs:768`: `ui.bind(app);`
- `src/frontend/ui.rs:803`: `if key.matches("enter") || key.matches("down") {`
- `src/frontend/ui.rs:811`: `.bind("j", SelectAction::MoveDown)`
- `src/frontend/ui.rs:812`: `.bind("k", SelectAction::MoveUp);`
- `src/frontend/ui.rs:844`: `if key.matches("enter") || key.matches("space") {`
- `src/frontend/ui.rs:846`: `} else if key.matches("left") ||`
- `src/frontend/ui.rs:847`: `key.matches("right") ||`
- `src/frontend/ui.rs:848`: `key.matches("h") ||`
- `src/frontend/ui.rs:849`: `key.matches("l")`
- `src/frontend/ui.rs:851`: `ui.disclose_sidebar(cx, key.matches("right") || key.matches("l"));`
- `src/frontend/ui.rs:852`: `} else if key.matches("/") {`
- `src/frontend/ui.rs:969`: `if ui.model.borrow().dialog == Some(Dialog::MessageActions) && key.matches("space") {`
- `src/frontend/ui.rs:996`: `if ui.model.borrow().dialog == Some(Dialog::Help) && key.matches("down") {`
- `src/frontend/ui.rs:999`: `} else if key.matches("down") || key.matches("up") {`
- `src/frontend/ui.rs:1000`: `ui.modal_list.perform(if key.matches("down") {`
- `src/frontend/ui.rs:1010`: `if key.matches("enter") {`
- `src/frontend/ui.rs:1017`: `if key.kind != opentui::input::KeyEventKind::Release && !key.matches("g") {`
- `src/frontend/ui.rs:1035`: `} else if key.matches("?") &&`
- `src/frontend/ui.rs:1047`: `key.matches(":") &&`
- `src/frontend/ui.rs:1054`: `(key.matches("up") ||`
- `src/frontend/ui.rs:1055`: `key.matches("down") ||`
- `src/frontend/ui.rs:1056`: `key.matches("tab") ||`
- `src/frontend/ui.rs:1057`: `key.matches("enter") ||`
- `src/frontend/ui.rs:1058`: `key.matches("escape"))`
- `src/frontend/ui.rs:1060`: `if key.matches("up") || key.matches("down") {`
- `src/frontend/ui.rs:1061`: `ui.mention_list.perform(if key.matches("up") {`
- `src/frontend/ui.rs:1066`: `} else if key.matches("escape") {`
- `src/frontend/ui.rs:1075`: `key.matches("escape")`
- `src/frontend/ui.rs:1081`: `} else if key.matches("escape") {`
- `src/frontend/ui.rs:1098`: `} else if dialog == Some(Dialog::Upload) && key.matches("ctrl+b") {`
- `src/frontend/ui.rs:1101`: `if key.matches("tab") || key.matches("shift+tab") {`
- `src/frontend/ui.rs:1114`: `let next = if key.matches("shift+tab") {`
- `src/frontend/ui.rs:1136`: `} else if ui.rooms.is_focused() && (key.matches("pageup") || key.matches("pagedown")) {`
- `src/frontend/ui.rs:1759`: `if key.matches("enter") || key.matches("space") {`
- `src/frontend/ui.rs:2723`: `if key.matches("alt+enter") {`
- `src/frontend/ui.rs:2725`: `} else if key.matches("enter") || key.matches("space") {`
- `src/frontend/ui.rs:3057`: `(key.matches("o") || key.matches("i") || key.matches("b")) &&`
- `src/frontend/ui.rs:3060`: `if key.matches("o") {`
- `src/frontend/ui.rs:3062`: `} else if key.matches("i") {`
- `src/frontend/ui.rs:3071`: `if key.matches("shift+g") || key.matches("G") {`
- `src/frontend/ui.rs:3075`: `if key.matches("ctrl+u") || key.matches("ctrl+d") {`
- `src/frontend/ui.rs:3076`: `self.jump_message_half_page(app, &target, key.matches("ctrl+d"));`
- `src/frontend/ui.rs:3079`: `if key.matches("alt+enter") {`
- `src/frontend/ui.rs:3083`: `if key.matches("f2") {`
- `src/frontend/ui.rs:3090`: `if key.matches("/") {`
- `src/frontend/ui.rs:3094`: `if key.matches("t") {`
- `src/frontend/ui.rs:3098`: `if key.matches("g") {`
- `src/frontend/ui.rs:3105`: `if key.matches("p") {`
- `src/frontend/ui.rs:3109`: `if key.matches("escape") {`
- `src/frontend/ui.rs:3115`: `if key.matches("up") || key.matches("down") || key.matches("j") || key.matches("k") {`
- `src/frontend/ui.rs:3118`: `let index = if key.matches("up") || key.matches("k") {`
- `src/frontend/ui.rs:3132`: `if key.matches("i") {`
- `src/frontend/ui.rs:3136`: `if key.matches("o") {`
- `src/frontend/ui.rs:3140`: `if key.matches("b") {`
- `src/frontend/ui.rs:3144`: `let action = if key.matches("r") {`
- `src/frontend/ui.rs:3150`: `} else if key.matches("x") && failed {`
- `src/frontend/ui.rs:3152`: `} else if key.matches("e") {`
- `src/frontend/ui.rs:3154`: `} else if key.matches("y") {`
- `src/frontend/ui.rs:3156`: `} else if key.matches("v") {`
- `src/frontend/ui.rs:3158`: `} else if key.matches("a") {`
- `src/frontend/ui.rs:3167`: `if key.matches("enter") {`
- `src/frontend/ui.rs:3171`: `if key.matches("space") {`
- `src/frontend/ui.rs:4415`: `self.modal_list.set_keymap(Select::default_keymap());`

### src/frontend/video_viewer.rs

Disposition: **R + A** — named playback/seek/mute/external-open controls; native decoder/player transport is an adapter.

- `src/frontend/video_viewer.rs:314`: `if key.matches("o") {`
- `src/frontend/video_viewer.rs:322`: `if key.matches("space") {`
- `src/frontend/video_viewer.rs:333`: `} else if key.matches("left") || key.matches("right") {`
- `src/frontend/video_viewer.rs:336`: `video.seek(if key.matches("left") {`
- `src/frontend/video_viewer.rs:342`: `} else if key.matches("home") || key.matches("0") {`
- `src/frontend/video_viewer.rs:346`: `} else if key.matches("m") {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs

Disposition: **A** — these Rust Code widget defaults are not instantiated as an ode keyboard surface; retained as native-library inventory for any future surface.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:537`: `keymap: RefCell::new(Code::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:569`: `pub fn default_keymap() -> Keymap<ScrollAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:572`: `.bind("up", A::Up)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:573`: `.bind("k", A::Up)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:574`: `.bind("down", A::Down)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:575`: `.bind("j", A::Down)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:576`: `.bind("pageup", A::PageUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:577`: `.bind("pagedown", A::PageDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:578`: `.bind("space", A::PageDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:579`: `.bind("home", A::Top)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:580`: `.bind("g", A::Top)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:581`: `.bind("end", A::Bottom)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs:582`: `.bind("G", A::Bottom)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/custom.rs

Disposition: **A** — the matched row is a library documentation example, not an installed ode shortcut. Ode Custom secret fields use their separate registered adapter.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/custom.rs:28`: `///         let step = if key.matches("right") { 0.1 } else if key.matches("left") { -0.1 } else { return false };`

### vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs

Disposition: **R + N** — native editing defaults are imported by editor adapters; native text/paste storage stays native, and installed widget shortcut maps are empty.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs:238`: `crate::tables::TEXTAREA_SHORTCUTS.iter().copied().collect()`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs:243`: `textarea_keymap().bind("enter", EditorAction::Submit).bind("linefeed", EditorAction::Submit)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/input.rs

Disposition: **R + N** — Input default operations are imported as named rules before clearing the live map; character/paste input is native.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/input.rs:47`: `pub fn default_keymap() -> Keymap<EditorAction> {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs

Disposition: **A** — `doc.bind` associates rendered document nodes; it is not keyboard binding dispatch.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:816`: `app.report(doc.bind(block.index, node));`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:889`: `app.report(doc.bind(block.index, node));`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:944`: `app.report(doc.bind(block.index, node));`

### vendor/opentui/packages/rust/crates/opentui/src/widget/mod.rs

Disposition: **A** — `set_keymap` is a library API macro; ode uses it to clear maps after importing defaults.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/mod.rs:1248`: `pub fn set_keymap(&self, keymap: $crate::input::Keymap<$action>) -> Self {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs

Disposition: **R** — all instantiated ode ScrollBox keyboard maps are imported/cleared or intentionally replaced by the sidebar/media adapter.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:731`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:807`: `pub fn default_keymap() -> Keymap<ScrollAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:810`: `.bind("up", A::Up)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:811`: `.bind("k", A::Up)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:812`: `.bind("down", A::Down)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:813`: `.bind("j", A::Down)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:814`: `.bind("left", A::Left)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:815`: `.bind("h", A::Left)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:816`: `.bind("right", A::Right)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:817`: `.bind("l", A::Right)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:818`: `.bind("pageup", A::PageUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:819`: `.bind("pagedown", A::PageDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:820`: `.bind("home", A::Top)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs:821`: `.bind("end", A::Bottom)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs

Disposition: **R** — all instantiated Select defaults are imported by native selection adapters; local operations compose above inherited defaults.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:315`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:323`: `pub fn default_keymap() -> Keymap<SelectAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:326`: `.bind("up", A::MoveUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:327`: `.bind("k", A::MoveUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:328`: `.bind("down", A::MoveDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:329`: `.bind("j", A::MoveDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:330`: `.bind("shift+up", A::MoveUpFast)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:331`: `.bind("shift+down", A::MoveDownFast)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:332`: `.bind("pageup", A::PageUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:333`: `.bind("pagedown", A::PageDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:334`: `.bind("home", A::First)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:335`: `.bind("end", A::Last)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:336`: `.bind("enter", A::SelectCurrent)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/select.rs:337`: `.bind("linefeed", A::SelectCurrent)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs

Disposition: **A** — Rust Slider is not instantiated as a keyboard surface by the current frontend; no hidden ode map exists here.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:196`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:205`: `pub fn default_keymap() -> Keymap<SliderAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:208`: `.bind("left", A::Left)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:209`: `.bind("right", A::Right)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:210`: `.bind("up", A::Up)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:211`: `.bind("down", A::Down)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:212`: `.bind("pageup", A::PageDecrease)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:213`: `.bind("pagedown", A::PageIncrease)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:214`: `.bind("home", A::Min)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/slider.rs:215`: `.bind("end", A::Max)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs

Disposition: **A** — OpenTUI Table is not instantiated by the current frontend (TOML tables are unrelated); retained native-library defaults only.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:366`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:374`: `pub fn default_keymap() -> Keymap<TableAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:377`: `.bind("up", A::MoveUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:378`: `.bind("k", A::MoveUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:379`: `.bind("down", A::MoveDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:380`: `.bind("j", A::MoveDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:381`: `.bind("pageup", A::PageUp)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:382`: `.bind("pagedown", A::PageDown)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:383`: `.bind("home", A::First)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:384`: `.bind("end", A::Last)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:385`: `.bind("enter", A::SelectCurrent)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/table.rs:386`: `.bind("linefeed", A::SelectCurrent)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs

Disposition: **R** — login TabSelect method operations are imported into named rules and its native map is cleared; bracket/submit exclusions are explicit Rust defaults.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:256`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:266`: `pub fn default_keymap() -> Keymap<TabSelectAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:269`: `.bind("left", A::MoveLeft)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:270`: `.bind("[", A::MoveLeft)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:271`: `.bind("right", A::MoveRight)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:272`: `.bind("]", A::MoveRight)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:273`: `.bind("enter", A::SelectCurrent)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:274`: `.bind("linefeed", A::SelectCurrent)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs

Disposition: **A** — embedded-terminal key encoding and documentation examples, not an embedded terminal exposed by the current ode frontend.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:261`: `KeyCode::LineFeed => {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:262`: `KeyEvent { code: KeyCode::Char('j'), modifiers: key.modifiers | Modifiers::CTRL, ..*key }`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:269`: `if key.code == KeyCode::BackTab {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:336`: `KeyCode::Char(character) => {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:348`: `KeyCode::F(number @ 1..=25) => return format!("F{number}"),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:349`: `KeyCode::Enter => "Enter",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:350`: `KeyCode::Tab | KeyCode::BackTab => "Tab",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:351`: `KeyCode::Backspace => "Backspace",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:352`: `KeyCode::Escape => "Escape",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:353`: `KeyCode::Up => "ArrowUp",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:354`: `KeyCode::Down => "ArrowDown",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:355`: `KeyCode::Left => "ArrowLeft",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:356`: `KeyCode::Right => "ArrowRight",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:357`: `KeyCode::Home => "Home",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:358`: `KeyCode::End => "End",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:359`: `KeyCode::PageUp => "PageUp",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:360`: `KeyCode::PageDown => "PageDown",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:361`: `KeyCode::Insert => "Insert",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:362`: `KeyCode::Delete => "Delete",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:363`: `KeyCode::CapsLock => "CapsLock",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:364`: `KeyCode::ScrollLock => "ScrollLock",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:365`: `KeyCode::NumLock => "NumLock",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:366`: `KeyCode::PrintScreen => "PrintScreen",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:367`: `KeyCode::Pause => "Pause",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:368`: `KeyCode::Menu => "ContextMenu",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:369`: `KeyCode::KeypadBegin => "NumpadBegin",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:370`: `KeyCode::F(_) | KeyCode::Other(_) | KeyCode::LineFeed => "",`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:378`: `KeyCode::Char(character) if !character.is_control() => Some(character.to_string()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:387`: `KeyCode::Char(character) if !character.is_control() => {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs:609`: `///         if key.matches("ctrl+q") {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/textarea.rs

Disposition: **R + N** — composer editing defaults are imported into named operations; native storage, ordinary text and paste remain native.

- `vendor/opentui/packages/rust/crates/opentui/src/widget/textarea.rs:51`: `pub fn default_keymap() -> Keymap<EditorAction> {`

### Generated native editor defaults and application defaults

Disposition: **R + N + A** — editor table rows are imported named defaults; native text/paste remains native. Native App Tab/quit/suspend defaults are disabled by `appearance::options`; registered application/login operations own those keys. Remaining parser/character classification is input translation.

`vendor/opentui/packages/rust/crates/opentui/src/generated.rs` (Input replaces Enter/linefeed with Submit):

```rust
pub(crate) const TEXTAREA_SHORTCUTS: &[(&str, EditorAction)] = &[
    ("left", EditorAction::MoveLeft), ("right", EditorAction::MoveRight), ("up", EditorAction::MoveUp),
    ("down", EditorAction::MoveDown), ("shift+left", EditorAction::SelectLeft),
    ("shift+right", EditorAction::SelectRight), ("shift+up", EditorAction::SelectUp),
    ("shift+down", EditorAction::SelectDown), ("home", EditorAction::BufferHome), ("end", EditorAction::BufferEnd),
    ("shift+home", EditorAction::SelectBufferHome), ("shift+end", EditorAction::SelectBufferEnd),
    ("ctrl+a", EditorAction::LineHome), ("ctrl+e", EditorAction::LineEnd),
    ("ctrl+shift+a", EditorAction::SelectLineHome), ("ctrl+shift+e", EditorAction::SelectLineEnd),
    ("alt+a", EditorAction::VisualLineHome), ("alt+e", EditorAction::VisualLineEnd),
    ("shift+alt+a", EditorAction::SelectVisualLineHome), ("shift+alt+e", EditorAction::SelectVisualLineEnd),
    ("ctrl+f", EditorAction::MoveRight), ("ctrl+b", EditorAction::MoveLeft),
    ("ctrl+w", EditorAction::DeleteWordBackward), ("ctrl+backspace", EditorAction::DeleteWordBackward),
    ("alt+d", EditorAction::DeleteWordForward), ("alt+delete", EditorAction::DeleteWordForward),
    ("ctrl+delete", EditorAction::DeleteWordForward), ("ctrl+shift+d", EditorAction::DeleteLine),
    ("ctrl+k", EditorAction::DeleteToLineEnd), ("ctrl+u", EditorAction::DeleteToLineStart),
    ("backspace", EditorAction::Backspace), ("shift+backspace", EditorAction::Backspace),
    ("ctrl+d", EditorAction::Delete), ("delete", EditorAction::Delete), ("shift+delete", EditorAction::Delete),
    ("enter", EditorAction::Newline), ("linefeed", EditorAction::Newline), ("alt+enter", EditorAction::Submit),
    ("ctrl+-", EditorAction::Undo), ("ctrl+.", EditorAction::Redo), ("super+z", EditorAction::Undo),
    ("shift+super+z", EditorAction::Redo), ("alt+f", EditorAction::WordForward), ("alt+b", EditorAction::WordBackward),
    ("alt+right", EditorAction::WordForward), ("alt+left", EditorAction::WordBackward),
    ("ctrl+right", EditorAction::WordForward), ("ctrl+left", EditorAction::WordBackward),
    ("shift+alt+f", EditorAction::SelectWordForward), ("shift+alt+b", EditorAction::SelectWordBackward),
    ("shift+alt+right", EditorAction::SelectWordForward), ("shift+alt+left", EditorAction::SelectWordBackward),
    ("alt+backspace", EditorAction::DeleteWordBackward), ("super+left", EditorAction::VisualLineHome),
    ("super+right", EditorAction::VisualLineEnd), ("super+up", EditorAction::BufferHome),
    ("super+down", EditorAction::BufferEnd), ("super+backspace", EditorAction::DeleteToLineStart),
    ("shift+super+left", EditorAction::SelectVisualLineHome), ("shift+super+right", EditorAction::SelectVisualLineEnd),
    ("shift+super+up", EditorAction::SelectBufferHome), ("shift+super+down", EditorAction::SelectBufferEnd),
    ("super+a", EditorAction::SelectAll),
];
```

Native app defaults: `app/mod.rs:1149` Tab/Shift+Tab traverse focus; optional
Ctrl+C exits and Ctrl+Z suspends according to AppOptions. Ordinary character
selection/search handling at `app/mod.rs:1849` is also an adapter audit boundary.

## Historical partial checkpoint (2026-11-24; superseded)

This subsection preserves the first partial implementation and its exact focused
evidence. It is not the current completion state. At that checkpoint F1 was partial: `keyboard.rs` owns
Rust-provider compilation, registry lifetimes, argument validation, separate live
availability/invocation hooks, contextual composition, local inherited removals,
explicit blocks and OpenTUI chord dispatch. `commands::shortcut_action` now uses
one thread-local compiled foundation generation instead of scanning `key.matches`.
Its return path was then the temporary owner for Global/Base routing. The sprint
subsequently replaced production dispatch with the union engine and made that
lookup test-only.

No intentional user-visible shortcut changes in this checkpoint. Existing help
and guides remain valid for the shared command defaults. Rust configuration
providers are internal; no user configuration syntax has been selected.

Validation against the modified worktree based on `0e4c245`:

- `cargo test --locked --bin ode frontend::commands::tests -- --test-threads=1`:
  7 passed after shared-shortcut integration.
- `cargo test --locked --bin ode frontend::ui::keyboard_ui_tests -- --test-threads=1`:
  9 passed, including actual controls, legacy bytes and fresh/reopened pickers.
- `cargo test --locked --bin ode frontend:: -- --test-threads=1`:
  518 passed, zero failures. This included four foundation tests before the fifth
  synthetic argument-extension case was added; its final focused run is separate.
- Final `cargo test --locked --bin ode frontend::keyboard::tests -- --test-threads=1`:
  5 passed, including actual Input consumption and typed synthetic extension disposal.
- `cargo build --locked --bin ode`: passed. Serialized Cargo builds used the
  repository's pinned native library. No personal profiles were used.
- Bounded `ode-test-driver terminal` using a one-case inventory copied from
  `cases.json`: `widget_client/demo_directional_keyboard_and_lifecycle_preserve_a_composer_draft`
  passed against the rebuilt debug executable. Synthetic HOME/XDG isolation and
  cleanup were supplied by the driver. The static result is under
  `target/keyboard-foundation-pty/`.
- Strict `cargo clippy --locked --bin ode -- -D warnings`: passed after factoring
  the callback types into aliases. Initial type-complexity diagnostics were fixed.
- Pinned-nightly formatting and `git diff --check`: passed.

At this historical checkpoint, outstanding acceptance was substantial: F1 still needed finite selector validation,
complete ambiguity diagnostics, coherent native-map activation, actual discovery
origin integration, and repeat/paste lifecycle integration. F2–F5 surface migrations
were pending. Those old handlers, installed native maps, static Help and duplicate
`gg` owners were implementation work still outstanding at that time; their current
dispositions are in the tables above. These historical checks ran on macOS and do
not establish acceptance of the later integrated worktree.

## F3 navigation migration notes

The navigation adapters now resolve named operations through `SurfaceBindings`
and the shared generation compiler. The legacy list/body `top_prefix` state was
removed; `gg` uses the single union OpenTUI sequence engine. Synchronous native
focus generation cancels pending input; deferred focus notifications do not reset
new sequences. The shared interaction includes the view/session identity and entity target,
so returning to a semantically equal surface does not preserve a stale chord.
Help's origin now stores the complete format-independent interaction descriptor,
including picker query versus results identity, before its own query takes focus.

KF11 (defect, found during migration): several local key handlers formerly tested
state after matching a key, e.g. Space-picker Ctrl+Enter, Browse-all Escape,
Help-query Escape, and finder letter navigation while editing. These are binding
eligibility conditions. They now become explicit facts on their rules; a condition
mismatch skips selection rather than selecting an operation and later falling
through. Existing product behavior is preserved, including ordinary editor text,
Help's query scrolling exception and clear-before-close behavior.

The semantic adapters preserve row/page/half-page units in the primary body
handler. Parent/close, filter focus and finder source/result operations remain
live UI operations and do not capture control ownership inside registration
closures. Three new actual-widget checks cover origin snapshots, focused-instance
chord reset, and live unavailability after the original message vanishes; root
records their execution outcomes at integration. Help now renders effective
generation bindings, explicitly separate unbound-action discovery, and a context
inspector with matching/shadowed source data. Static shortcut-help declarations
no longer drive the live Help view.

## Additional migration cases

- **KF12 — defect: binding aliases must normalize before composition.** The
  vendored engine parser retains `enter` as a textual stroke while terminal Enter
  events use `return`. Native widget maps had handled this alias themselves.
  Importing those maps without normalization would leave Enter unreachable and
  would let `enter`/`return` evade duplicate/removal checks. The foundation now
  canonicalizes these aliases and named punctuation before validation, scoped
  removal and engine installation. Focused regressions cover duplicate detection,
  scoped alias removal and an actual Enter invocation.
- **KF13 — layout adapter policy.** The foundation installs the vendored
  `base_layout_fallback` addon and retains its registration for the keyboard's
  lifetime. Enhanced terminal non-Latin base-layout shortcuts keep working;
  ordinary Latin layouts retain the typed key. The vendored policy also accepts
  terminal-reported base-layout digit positions (e.g. AZERTY); this is terminal
  metadata, not synthetic key replay. Focused tests distinguish Korean fallback
  from an ordinary Latin Ctrl+J. Hardware/layout execution beyond the local
  terminal fixture remains a platform limit.

**KF19 — synchronous focus-transition identity.** Deferred native focus notifications do
not prove that focus stayed on the same control between input events. A chord
started on a list could survive a synchronous list → composer → same-list
transition. The vendored Rust App now exposes `focus_generation()`, advancing
synchronously for each actual focus transition (including blur, excluding a
redundant focus request). The UI combines this generation with focused widget
identity. A public-widget native regression verifies the counter before deferred
callbacks run; the ode list-chord regression verifies cancellation end to end.
This is a Rust adapter addition and requires no native binary/ABI change.

## Residual shortcut audit during sprint integration

The production-only search (excluding inline test modules when interpreting hits)
now has the following intentional boundaries. Root must repeat it against the
final source checkpoint and record the integration result:

| Source / symbol | Residual | Classification and ownership |
| --- | --- | --- |
| `keyboard.rs` | OpenTUI event kind, Escape cancellation, normalized stroke and layout translation | Input/sequence adapter; action matching remains OpenTUI |
| `secret_field.rs` character insertion | Raw `KeyCode::Char` and modifiers | Restricted text input adapter; editing shortcuts use registered `secret.*` operations |
| `keyboard_client::bind_foundation_editors` | Native Textarea `.bind` defaults, then empty `set_keymap` | Rust provider construction/import; composer send/newline and editing remain named operations |
| `keyboard_surfaces::bind_input_with_origin` | Native Input `.bind` defaults, then empty `set_keymap` | Rust provider construction/import; unbinding cannot expose a second native editing map |
| `keyboard_surfaces::bind_select_with_origin` and `bind_scroll_with_origin` | Empty native maps after importing native operation defaults | Actual native mutation is a named operation adapter, with live semantic origin |
| `login` default builders and method setup | `.bind` Undo/Redo, `.unbind` TabSelect bracket/submit defaults, empty live maps | Login/account/method Rust defaults compiled before native maps are removed |
| `sidebar_list` | Empty ScrollBox native map | Virtual-tree selection/paging adapters own the keys; the backing scroll container does not add another map |
| `image_viewer` canvas | Empty ScrollBox native map | Image pan/zoom/page/top/bottom operations are explicit, including preserved h/j/k/l/Home/End canvas aliases |
| `appearance::options` | Disabled native Tab/exit/suspend defaults | Named application/login focus and quit actions own these operations; ordinary Ctrl+C selection copy and Ctrl+Z editing are preserved |
| `ui.bind(app)` / `login.bind(app)` | Method name contains `bind` | Lifecycle setup call, not a key binding or alternate selector |

No remaining behavior-producing `key.matches` checks were found outside the
foundation's documented input adapter in this production scan. Imported Rust
native defaults remain valid declarations; retaining an installed alternate map
would be a migration defect.

**KF14 — native image defaults.** Clearing the canvas map initially lost native
h/j/k/l panning and Home/End top/bottom scrolling, which had existed alongside
explicit arrow/Page controls. They are now named image bindings scoped by the
`image.canvas` fact, preserving the original canvas-only ownership while making
those operations visible/remappable. The toolbar's Space activation remains a
separate live control operation. Media actual-widget and PTY checks are part of
root's integration acceptance; source inspection alone does not claim them.

## Sprint focused foundation evidence

The historical focused core checkpoint `de5239c` passed **18 tests, zero
failures** (the focused log is reused by later expanded runs): twelve
core tests, five cross-surface activation tests and the typed adapter context test.
The activation cases exercise real Input widgets, dual-map/discovery retention on
invalid replacement, no native fallback map, late-created controls inheriting the
previous active generation, unsupported known action/control combinations,
cross-endpoint provider collisions and finer semantic context inheritance.

This focused result does not substitute for the full frontend/workspace/native
acceptance runs or independent review; root records those at the final checkpoint.

F5 static-help cleanup removed `Definition::widget` help-only records and the
`help_sections`/`help_text` renderer from `commands.rs`. Command identity metadata
and Rust command defaults remain there; native editing/selection/motion discovery
now comes from the same live surface generations as dispatch. The former static
Help grouping tests were superseded by actual-widget origin/query tests. Chrome
coverage now inspects effective action bindings rather than searching a static
shortcut string. Deferred native focus observers no longer reset pending chords:
synchronous focus generation is authoritative, preventing a late observer from
cancelling a newly started sequence after focus has already returned.

## Unified dispatch and typed operations

The production route is now: complete live interaction snapshot → canonical
catalogue union → one OpenTUI sequence engine → selected `Invocation` → owning
surface registry validation/availability → typed native operation. Help and
palette query that same union with the captured discovery origin. The global
engine's registration handlers only queue the selected invocation; the actual
surface checks live availability before performing it. Neither a disabled command
nor a failed handler reveals a lower binding.

**KF15 — defect: independent adapter engines cannot decide global precedence.**
A shared capture shortcut could previously run before a higher-priority provider
rule owned by the native editor. Independent engines also lose branching chords
whose continuations target different adapters. The foundation now selects once
in a global union engine, caches the selection for the complete input event, and
routes the selected invocation to its owner without synthesizing/replaying keys.
Pending input and explicit blocking consume the event at the first capture. A
shared prefix such as `gg` for an editor operation and `gz` for a room command is
supported by the same engine. This is an implementation correction, not a new
restriction on which action categories may share a chord prefix.

Native adapters support direct named invocation through the same argument,
availability and typed operation path as keys. Pure argument resolvers let the
built-in `room.select` action accept a validated Matrix room ID and
`selection.move` accept bounded signed motion counts; those actions need no
unique default key. New controls register defaults and argument handlers before
the complete-generation gate applies persisted Rust providers, so reopening a
surface does not revive native defaults or reject a valid typed provider early.
Typed resolvers do not receive secret/widget values and do not simulate keys.

The root integration record must include the cross-adapter provider/chord cases,
parameterized built-in actions, finer picker-query inheritance, and late typed
surface installation. Earlier focused counts above predate these additions and
must not be presented as their acceptance evidence.

**KF16 — explicit semantic rules must not disappear on target mismatch.** Native
Rust defaults are scoped to the control that supplied them. A provider may bind
an editor operation in the surrounding composer context, where a toolbar control
can have focus. Dropping that explicit rule because the focused instance differs
would incorrectly reveal a lower command or native handling. Explicit provider
rules now remain eligible when their semantic selector matches; after the union
selects the winner, its synthetic registry entry consults live typed adapter
availability. An incompatible, vanished or stale target consumes and reports the
reason before capture can fall through. The target/availability checks do not use
OpenTUI `Command.enabled`. The added Input/toolbar regression includes a lower
executable binding and native key callback; root records its execution result.

**KF17 — corrected editable-filter Help hint.** The reader filter previously
showed `? Help` despite treating `?` as ordinary text. Generated effective hints
now show `F1 Help` there, matching the existing guide and the actual binding.
The actual-widget assertion was updated; this changes the misleading hint, not
the editor's input behavior.

F3 integration also made two formerly callback-local scope exceptions explicit:
while Find is retained, F3/Shift+F3, nonediting n/N and eligible source-return can
operate from chat focus; their rules require `finder.shown`. A retained reader
panel can consume a second Escape from the composer after reply/edit cancellation;
its chat rule requires the panel to be open and no active draft context. Narrow
reader/reaction Close now has an owner in the modal adapter, rather than relying
on generic Escape fallthrough after selecting the contextual Close action.

**KF20 — action implementation ownership follows semantic specificity.** A named
message reaction action can be implemented both by a coarse chat adapter and a
focused reaction control that retains an emoji filter. The coarse capture must
not claim the invocation merely because it registered the same action ID first.
After binding selection, routing chooses the deepest declared action context
among identity-matching adapters. Availability is checked for that implementation;
a specific failure cannot be hidden by an available coarse implementation. A
native focused-control adapter whose target identity differs is not a candidate;
a same-ID entity adapter (e.g. composer send from its toolbar) may still perform
the selected action. This chooses an invocation target implementation, never a
lower-priority binding or a different action.

**KF18 — native App identity is independent of widget identity.** Widget IDs and
focus generations can recur in a fresh native App. Descriptors therefore carry a
unique application lifetime nonce in addition to focused instance, logical
session and entity identity. Explicit event snapshots cannot cross application
lifetimes even when control IDs/modifiers/capabilities match. Surface registrations
are scoped to that App; zero is reserved for renderer-free/wildcard extension
registrations. Generation validation composes each nonzero App with wildcard
registrations, then prepares all App scopes before one coherent commit. Different
App defaults do not falsely conflict, while wildcard defaults still compete in
every applicable App. Direct native invocation revalidates the originating App,
control attachment, logical session and applicable dialog lifetime.


## Review reconciliation and acceptance gate

KF12 retains canonical key alias normalization; the formerly duplicated focus
record is now KF19. KF17 retains the corrected editable-filter hint; the formerly
duplicated implementation-ownership record is now KF20. Other case identities
remain unchanged, including KF18's native App lifetime identity. These renamings
separate distinct findings without changing their implementation rationale.

Independent review and failing integration checks drove the following concrete
resolutions. The final record must attach passing runtime evidence; the entries
below describe implementation disposition rather than imply validation success.

| Review finding | Resolution / owner | Evidence still required at final checkpoint |
| --- | --- | --- |
| Earlier capture could outrank a more specific native operation; branching chords crossed adapters | One canonical union and one OpenTUI sequence engine; adapters execute the selected invocation (KF15) | Competing provider/native and cross-adapter chord regressions |
| A target mismatch could hide an explicitly selected provider action | Keep explicit semantic rules eligible; consumed unavailability comes from the live owning registry (KF16) | Lower-binding/native-callback exclusion and Help reason parity |
| Coarse shared action registration could steal a reaction chip's filtered implementation | Deepest declared action context and target identity choose the implementation after selection (KF20) | Filtered Alt+Enter and stale/vanished control tests |
| Focus callbacks were deferred and fresh Apps could reuse widget IDs | Synchronous focus generation plus separate unique App lifetime identity (KF19/KF18) | Same-selector focus reset, fresh-App isolation, stale invocation rejection |
| Parent list chords leaked into editable queries or secret inputs | Explicit `!editing` and exact `surface.list` eligibility; body exceptions have exact facts/child copies | Query/secret ordinary typing and unbind isolation |
| Narrow picker/readers/finder descriptors followed reused layout controls | Exact semantic query/results/body selectors, independent of modal/panel location | Room/Space, reader/reaction and finder origins in narrow/wide layouts |
| Initial validation missed lazy inline control defaults | Eager canonical navigation catalogue includes search/list/menu/recovery/reaction/attachment operations before input | Complete initial-generation and fresh/reopened control checks |
| Selected contextual Close/source operations had no owning execution adapter | Explicit modal Close and retained-chat finder/reader scope rules; unavailable source does not retarget | Opener restoration, close/clear/leave order and finder source checks |

Implementation remains format independent with Rust defaults/providers. User
configuration syntax, script runtimes, multi-action sequences/macros, file watching
and hot reload remain deferred. No unimplemented Matrix operation was added to
make the inventory appear complete. The accepted
[results record](../history/results/keyboard-foundation-results.md) contains exact
source/binary identity, check outcomes, independent review disposition and limits.

**KF21 — reject unreachable cancellation continuations.** Plain Escape cancels a
pending chord by the frozen sequence policy. A candidate that binds it after a
prefix would otherwise validate but could never execute. Complete-generation
validation now rejects that continuation with its provider source in the error.
Standalone Escape, Escape as an initial stroke, and modified Escape continuations
remain representable; only the reserved unmodified continuation is unreachable.
The focused regression verifies the diagnostic and the supported neighboring cases.

**KF22 — late registration is candidate admission, not active mutation.** A newly
constructed surface no longer cancels old input or enters execution/discovery
merely because its local defaults compile. The complete union must admit it.
If automatic admission conflicts with a valid active generation, the new entry
is quarantined, a source-aware `GenerationRejected` notification is emitted, and
old native adapters, discovery and pending chords remain usable. Explicit
activation still returns the error, including for previously rejected entries;
initial invalid unions without any live admitted generation fail initialization.
Committed App/target scopes are separate from staged declarations, so failed
scope changes also retain the previous valid target identity. Rejected/dead
entries do not participate in action ownership or availability. A later explicit
retry or corrected registration can join the same coherent generation gate.

**KF23 — captured account/media lifetimes.** The final review found that the
Login native-operation adapter checked busy state but did not reject a previous
auth attempt, and selected an ordinary editor using live focus when executing.
It now validates App identity, the auth attempt plus an interaction epoch, and the
captured control's live membership/attachment. Step and account replacement
invalidate old invocations without copying account or secret values into the
snapshot. Editor/copy operations resolve the captured input; account movement and
removal resolve the captured card rather than an unrelated current index. Filling
an account while already browsing the account list does not invalidate a chord
merely because its deferred focus notification arrived later.

Media availability similarly checked loaded/enabled state without validating an
older invocation against a surviving viewer. Image/video now expose a controlled
binding identity containing viewer identity and a monotonic media generation.
Reset and media replacement invalidate old captures, including replacements under
the same dialog epoch. Root-origin invocations additionally recheck the root
session/dialog guard; standalone viewer invocations use their explicit local
identity. No file path, media bytes or secret text enters those descriptors.

Focused regressions live in `login.rs::captured_keyboard_tests`,
`image_viewer.rs::tests::captured_image_origin_rejects_replacement_even_with_a_surviving_dialog`
and `video_viewer.rs::captured_origin_tests`. Root records execution acceptance.
The Login method selector preserves its prior legacy linefeed behavior as the
registered native `SelectCurrent` operation (quiet when no selection callback is
installed); Enter remains the explicit account-submit operation. This avoids
introducing a browser authentication request from an unverified terminal alias.
The raw-LF actual-widget regression confirms that selecting a method does not
start an authentication task.

The authenticated client uses the same controller-lifetime rule: a stable
`client.instance` fact identifies the controller independently of conversation
changes, and detached scenes reject capture and direct invocation. Global Help,
palette and account actions remain usable across conversations in the same
controller; a capture from an earlier controller cannot target its replacement.
`keyboard_client::tests::rebuilt_client_scene_rejects_old_capture_and_direct_invocation`
checks both originating and replacement registries plus actual F1 dispatch.


**KF24 — counted backward movement preserves direction.** Review of the Lua API
found that `count { default = -1 }` invoked backward movement without a prefix,
while `3k` replaced that signed argument with positive three. Classify this as a
count adapter defect. Preserve the default's sign for entered positive magnitudes
and validate the resulting signed argument before invoking the same named action.
No repeated key playback or arbitrary Lua transform is introduced. Counts retain
navigation-only contexts and the existing focus/session/profile cancellation
rules; composer, query and secret inputs continue to receive digits as text.
Pure and actual-widget regressions passed in the full workspace checkpoint. The
updated native C/D scenario verifies exact copied selection bodies after `k` and
`3k`, alongside positive movement, completion and literal input. Accepted locally
on macOS arm64; see Lua ergonomics execution evidence.

**KF25 — ordinary navigation arguments and row distances.** Replace opt-in count
helper boilerplate with optional positive arguments on named next/previous and
viewport up/down actions. This is an intentional authoring/default behavior
change: supported navigation surfaces accept prefixes without a user binding;
text-entry surfaces keep literal digits. Preserve omitted arguments until the
widget resolves its live default. Native selection applies one clamped movement
with one change notification, and scrolling counts rendered terminal rows using
binding amount, profile distance, then half the current viewport. Explicit one
never means a computed half-page. Legacy signed movement/count descriptors remain
compatible. Fresh widget/native acceptance is tracked by NA01–NA04 in the Lua
plan and execution record.

KF25 acceptance: focused engine/widget/Lua suites and the registered native
profile/count/custom-action and row-scrolling scenarios passed locally on macOS
arm64. Login fixed amounts and room-picker heading skips were review-discovered
adapter corrections, with widget regressions. Padded viewport geometry, explicit
one, profile switch and terminal resize are verified. See NA01–NA04 execution
record for source checkpoint distinctions and platform limits.
