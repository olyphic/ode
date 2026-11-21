//! Native composer completion: emoji insertion must never become an accidental message send.
use opentui::testing::TestApp;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::*;

fn setup(width: u16, height: u16) -> (TestApp, ClientUi, UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(width, height, appearance::options());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let view = ViewKey { room: "!emoji:example.org".into(), thread: None };
    ui.select_view(&app, view.clone());
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            view: Some(view),
            rooms: vec![RoomItem {
                id: "!emoji:example.org".into(),
                name: "Emoji room".into(),
                ..Default::default()
            }],
            messages: vec![MessageItem {
                id: Some("$reply-target".into()),
                sender: "Maya".into(),
                body: "A message to reply to".into(),
                ..Default::default()
            }],
            member_suggestions: vec![MemberItem {
                user_id: "@maya:example.org".into(),
                display_name: "Maya".into(),
                avatar_url: None,
            }],
            ..Default::default()
        }),
    );
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn sends(rx: &mut UnboundedReceiver<Intent>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::Send { text, .. } => Some(text),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn emoji_enter_inserts_first_and_only_the_next_enter_sends() {
    let (app, ui, mut rx) = setup(120, 34);
    app.type_text("say :t");
    assert!(!ui.mention_list.is_visible(), "one letter does not open a completion menu");
    app.type_text("ada");
    assert!(ui.mention_list.is_visible());
    assert!(!ui.model.borrow().emoji_candidates.is_empty());
    assert!(ui.model.borrow().mention_candidates.is_empty());
    assert!(ui.composer.is_focused());
    app.press("enter");
    assert_eq!(ui.composer.text(), "say 🎉");
    assert!(!ui.mention_list.is_visible());
    assert!(sends(&mut rx).is_empty());
    app.press("enter");
    assert_eq!(sends(&mut rx), ["say 🎉"]);
}

#[test]
fn typing_a_complete_known_shortcode_converts_but_pasting_it_keeps_the_literal() {
    let (app, ui, mut rx) = setup(120, 34);
    app.type_text("Great :thumbsup");
    assert!(ui.mention_list.is_visible());
    app.type_text(":");
    assert_eq!(ui.composer.text(), "Great 👍");
    assert!(!ui.mention_list.is_visible());
    app.type_text("!");
    assert_eq!(ui.composer.text(), "Great 👍!");
    ui.composer.perform(EditorAction::SelectAll);
    app.press("backspace");
    app.type_text("123456789");
    ui.composer.perform(EditorAction::SelectAll);
    app.paste(":thumbsup:");
    assert_eq!(ui.composer.text(), ":thumbsup:");
    assert!(ui.mention_list.is_visible());
    assert!(sends(&mut rx).is_empty());
    app.press("enter");
    assert_eq!(ui.composer.text(), "👍");
    assert!(sends(&mut rx).is_empty());
}

#[test]
fn popup_arrows_tab_and_native_click_choose_the_visible_emoji_at_both_sizes() {
    for (width, height) in [(120, 34), (44, 18)] {
        let (app, ui, mut rx) = setup(width, height);
        app.type_text(":th");
        assert!(ui.mention_list.option_count() >= 2);
        let expected = ui.model.borrow().emoji_candidates[1].emoji.clone();
        app.press("down");
        assert_eq!(ui.mention_list.selected(), 1);
        app.press("up");
        assert_eq!(ui.mention_list.selected(), 0);
        app.press("down");
        app.press("tab");
        assert_eq!(ui.composer.text(), expected);
        assert!(ui.composer.is_focused());
        ui.composer.set_text("");
        app.type_text(":ta");
        let expected = ui.model.borrow().emoji_candidates[0].emoji.clone();
        app.render();
        let rect = ui.mention_list.rect();
        assert!(rect.screen_x >= 0.0 && rect.screen_y >= 0.0);
        assert!(rect.screen_x + f64::from(rect.width) <= f64::from(width));
        assert!(rect.screen_y + f64::from(rect.height) <= f64::from(height));
        app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
        assert_eq!(ui.composer.text(), expected);
        assert!(ui.composer.is_focused());
        assert!(!ui.mention_list.is_visible());
        assert!(sends(&mut rx).is_empty());
    }
}

#[test]
fn escaping_completion_preserves_reply_draft_and_dismissal_across_live_snapshots() {
    let (app, ui, mut rx) = setup(120, 34);
    let message = ui.model.borrow().snapshot.messages[0].clone();
    ui.reply(&app, &message, false);
    app.type_text("My reply :tada");
    let text = ui.composer.text();
    let cursor = ui.composer.cursor_offset();
    app.press("escape");
    assert!(!ui.mention_list.is_visible());
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some("$reply-target"));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].body.push_str(" (updated)");
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert_eq!(ui.composer.text(), text);
    assert_eq!(ui.composer.cursor_offset(), cursor);
    assert!(ui.composer.is_focused());
    assert!(!ui.mention_list.is_visible());
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some("$reply-target"));
    app.press("left");
    assert!(ui.mention_list.is_visible(), "moving the caret starts a fresh completion query");
    assert!(sends(&mut rx).is_empty());
}

#[test]
fn shift_enter_adds_a_newline_without_accepting_or_sending_the_completion() {
    let (app, ui, mut rx) = setup(120, 34);
    app.type_text("A thought :ta");
    assert!(ui.mention_list.is_visible());
    app.press("shift+enter");
    assert_eq!(ui.composer.text(), "A thought :ta\n");
    assert!(!ui.mention_list.is_visible());
    assert!(sends(&mut rx).is_empty());
}

#[test]
fn unicode_mid_token_completion_replaces_the_closing_suffix_and_preserves_the_caret() {
    let (app, ui, mut rx) = setup(120, 34);
    let original = "👩🏽‍💻 café\n你好 :thumbsup: tail";
    ui.composer.set_text(original);
    let byte = original.find("thumbsup").unwrap() + 5;
    let offset = ui.composer.buffer().byte_index_to_cell_offset(byte).unwrap();
    ui.composer.set_cursor_offset(offset);
    ui.update_mentions(&app);
    let index = ui
        .model
        .borrow()
        .emoji_candidates
        .iter()
        .position(|choice| choice.shortcode.trim_matches(':') == "thumbsup")
        .expect("thumbsup is offered for :thumb");
    ui.mention_list.select(index);
    app.press("tab");
    assert_eq!(ui.composer.text(), "👩🏽‍💻 café\n你好 👍 tail");
    let cursor = ui
        .composer
        .buffer()
        .cell_offset_to_byte_index(ui.composer.cursor_offset())
        .unwrap();
    assert_eq!(&ui.composer.text()[cursor..], " tail");
    app.type_text("!");
    assert_eq!(ui.composer.text(), "👩🏽‍💻 café\n你好 👍! tail");
    assert!(sends(&mut rx).is_empty());
}

#[test]
fn code_urls_times_matrix_ids_and_escaped_colons_stay_literal() {
    let (app, ui, mut rx) = setup(120, 34);
    for literal in [
        "`:thumbsup:`",
        "```rust\n:thumbsup:",
        "https://example.org/:thumbsup:",
        "10:30",
        "@alice:thumbsup:",
        "\\:thumbsup:",
        "word:thumbsup:",
    ] {
        ui.composer.set_text("");
        for character in literal.chars() {
            if character == '\n' {
                app.press("shift+enter");
            } else {
                app.type_text(&character.to_string());
            }
        }
        assert_eq!(ui.composer.text(), literal, "literal context: {literal}");
        assert!(!ui.mention_list.is_visible(), "literal context: {literal}");
    }
    assert!(sends(&mut rx).is_empty());
}

#[test]
fn emoji_and_member_popups_remain_exclusive_and_replacement_is_one_undoable_edit() {
    let (app, ui, mut rx) = setup(120, 34);
    app.type_text("@ma");
    assert!(ui.model.borrow().emoji_candidates.is_empty());
    assert_eq!(ui.model.borrow().mention_candidates.len(), 1);
    app.press("tab");
    assert_eq!(ui.composer.text(), "@maya:example.org ");
    ui.composer.set_text("say :tada");
    ui.update_mentions(&app);
    assert!(ui.model.borrow().mention_candidates.is_empty());
    assert!(!ui.model.borrow().emoji_candidates.is_empty());
    app.press("tab");
    assert_eq!(ui.composer.text(), "say 🎉");
    ui.composer.perform(EditorAction::Undo);
    assert_eq!(
        ui.composer.text(),
        "say :tada",
        "one native undo restores the complete literal token"
    );
    ui.composer.perform(EditorAction::Redo);
    assert_eq!(ui.composer.text(), "say 🎉");
    assert!(sends(&mut rx).is_empty());
}
