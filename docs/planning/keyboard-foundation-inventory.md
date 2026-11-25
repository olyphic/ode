---
kind: plan
status: active
---

# Keyboard foundation coverage inventory

Source checkpoint: `0e4c245` (clean main, 2026-11-24). This is a migration
inventory, not an acceptance claim. All rows remain pending production migration.
The source ledger below enumerates existing binding owners, including native maps.

## Frozen composition and lifetime contracts

Semantic paths are root-first at the adapter boundary; OpenTUI focus paths are
leaf-first. Contexts match focus-within unless the surface denotes an exact input
or selected control. A modal starts a new input boundary; only explicitly declared
application bindings cross it. Layout changes alone do not change context names.

Precedence is context depth, explicit local binding over capability inheritance,
number of required state facts, then provider rank. Equal-priority rules for the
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

| Context family | Exact controls / capabilities | Existing owner | Slice |
| --- | --- | --- | --- |
| app, chat | application commands, focus traversal, clipboard | commands, ui, frontend app capture; native app | F2–F4 |
| space_rail, room_list, room_search | selection, tree disclosure, editable query | sidebar_list, ui, native Select/Input | F3 |
| timeline, message, message_actions | message target, selection, scroll, actions | ui, message_interaction, commands, native cards | F2 |
| composer, composer.completion | multiline editor, selection, submit, completion | ui, emoji_completion, mentions, native Textarea | F2 |
| room_picker.query, room_picker.results | editable query, selection, activation | room_picker_ui, native Input/Select | F3 |
| space_picker.query, space_picker.results | editable query, selection, pin | ui, native Input/Select | F3 |
| palette.query, palette.results | origin query, editor, selection, invocation | ui, commands, native Input/Select | F2 |
| help.query, help.body | editor, scroll; explicit query Ctrl+U/D exception | help_ui, keyboard_ui, native Input/Scroll | F3 |
| conversation_search.query, conversation_search.results | editor, selection, captured source | message_find_ui, native Input/Select | F3 |
| details, message_details, readers, reactions | scrolling, parent navigation, optional filter | details_focus_ui, message_details_ui, read_receipts_ui | F3 |
| dialog, dialog.query, dialog.results, dialog.control | editor, selection, activate, cancel | ui, dialog, components, native controls | F3 |
| login, account_picker, account_removal | form, selection, activation | login, accounts, native controls | F4 |
| unlock, secret | restricted editing, submit | unlock_ui, secret_field | F4 |
| image, gallery, video | zoom/pan/page, seek/mute/playback | image_viewer, video_viewer, ui | F4 |

Ordinary text insertion, IME/native editing storage and bracketed paste are input
adapters, but supported editing operations must be registered and remappable.
Secret operations are separately registered and must not capture secret text in
invocation metadata, snapshots or diagnostics. Native clipboard/selection and
focus defaults must be audited alongside the explicit app bindings.

## Existing intentional exceptions

- KF04: enhanced Ctrl+J moves panes; legacy linefeed remains submit/newline in
  editors. Identical terminal events cannot acquire distinct configurable meaning.
- KF09: Help query Ctrl+U/D scrolls its body; ordinary editors retain deletion.
- KF10: row, page and half-page scrolling remain separate distances. Native
  ScrollAction names do not establish those distances.
- Secret fields deliberately omit ordinary undo/history/clipboard export.

## Source ledger

Each line is an existing behavior or map installation to resolve during F2–F4.
Tests are excluded. Native defaults are included because unbinding only app
capture would otherwise expose a second map. Line numbers identify this checkpoint.


### src/frontend/commands.rs

- `src/frontend/commands.rs:912`: `.filter(|shortcut| shortcut.bindings.iter().any(|binding| key.matches(*binding)))?;`

### src/frontend/components.rs

- `src/frontend/components.rs:169`: `if key.matches("enter") || key.matches("space") {`

### src/frontend/details_focus_ui.rs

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

- `src/frontend/help_ui.rs:142`: `if key.matches("ctrl+u") || key.matches("ctrl+d") {`
- `src/frontend/help_ui.rs:146`: `if key.matches("ctrl+u") {`
- `src/frontend/help_ui.rs:154`: `if key.matches("escape") && !self.modal_input.value().is_empty() {`

### src/frontend/image_viewer.rs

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

- `src/frontend/room_picker_ui.rs:381`: `if key.matches("ctrl+enter") && self.room_picker.borrow().mode == Mode::Spaces {`
- `src/frontend/room_picker_ui.rs:385`: `if (key.matches("escape") || key.matches("alt+left")) && self.room_picker.borrow().all_rooms`
- `src/frontend/room_picker_ui.rs:392`: `if key.matches("down") || key.matches("up") {`
- `src/frontend/room_picker_ui.rs:395`: `self.modal_list.perform(if key.matches("down") {`

### src/frontend/secret_field.rs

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

- `src/frontend/sidebar_list.rs:75`: `.set_keymap(Keymap::new());`
- `src/frontend/sidebar_list.rs:84`: `keymap: RefCell::new(Select::default_keymap()),`
- `src/frontend/sidebar_list.rs:469`: `let keymap = self.0.keymap.borrow().clone().bind(key, action);`

### src/frontend/ui.rs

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

- `src/frontend/video_viewer.rs:314`: `if key.matches("o") {`
- `src/frontend/video_viewer.rs:322`: `if key.matches("space") {`
- `src/frontend/video_viewer.rs:333`: `} else if key.matches("left") || key.matches("right") {`
- `src/frontend/video_viewer.rs:336`: `video.seek(if key.matches("left") {`
- `src/frontend/video_viewer.rs:342`: `} else if key.matches("home") || key.matches("0") {`
- `src/frontend/video_viewer.rs:346`: `} else if key.matches("m") {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/code.rs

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

- `vendor/opentui/packages/rust/crates/opentui/src/widget/custom.rs:28`: `///         let step = if key.matches("right") { 0.1 } else if key.matches("left") { -0.1 } else { return false };`

### vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs

- `vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs:238`: `crate::tables::TEXTAREA_SHORTCUTS.iter().copied().collect()`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/editor.rs:243`: `textarea_keymap().bind("enter", EditorAction::Submit).bind("linefeed", EditorAction::Submit)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/input.rs

- `vendor/opentui/packages/rust/crates/opentui/src/widget/input.rs:47`: `pub fn default_keymap() -> Keymap<EditorAction> {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs

- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:816`: `app.report(doc.bind(block.index, node));`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:889`: `app.report(doc.bind(block.index, node));`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/markdown.rs:944`: `app.report(doc.bind(block.index, node));`

### vendor/opentui/packages/rust/crates/opentui/src/widget/mod.rs

- `vendor/opentui/packages/rust/crates/opentui/src/widget/mod.rs:1248`: `pub fn set_keymap(&self, keymap: $crate::input::Keymap<$action>) -> Self {`

### vendor/opentui/packages/rust/crates/opentui/src/widget/scroll.rs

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

- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:256`: `keymap: RefCell::new(Self::default_keymap()),`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:266`: `pub fn default_keymap() -> Keymap<TabSelectAction> {`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:269`: `.bind("left", A::MoveLeft)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:270`: `.bind("[", A::MoveLeft)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:271`: `.bind("right", A::MoveRight)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:272`: `.bind("]", A::MoveRight)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:273`: `.bind("enter", A::SelectCurrent)`
- `vendor/opentui/packages/rust/crates/opentui/src/widget/tabs.rs:274`: `.bind("linefeed", A::SelectCurrent)`

### vendor/opentui/packages/rust/crates/opentui/src/widget/terminal.rs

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

- `vendor/opentui/packages/rust/crates/opentui/src/widget/textarea.rs:51`: `pub fn default_keymap() -> Keymap<EditorAction> {`

### Generated native editor defaults and application defaults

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

## Implementation checkpoint (2026-11-24)

F0 ledger and policy draft are recorded above. F1 is partial: `keyboard.rs` owns
Rust-provider compilation, registry lifetimes, argument validation, separate live
availability/invocation hooks, contextual composition, local inherited removals,
explicit blocks and OpenTUI chord dispatch. `commands::shortcut_action` now uses
one thread-local compiled foundation generation instead of scanning `key.matches`.
Its existing public return path remains the temporary owner for Global/Base
routing; this is not yet the final contextual UI invocation adapter.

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

Outstanding acceptance is substantial: F1 must finish finite selector validation,
complete ambiguity diagnostics, coherent native-map activation, actual discovery
origin integration, and repeat/paste lifecycle integration. F2–F5 surface migrations
remain pending. Existing local handlers, native defaults, static Help and the two
legacy `gg` owners are deliberately listed as unresolved; the new foundation must
replace them before completion can be claimed. Platform evidence here is macOS;
Linux/Windows and full workspace/integration acceptance have not been run for this
checkpoint. No new Matrix/backend behavior is introduced.
