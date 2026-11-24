//! Reaction choices through native message actions, modal navigation, and the command palette.
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!reactions:example.org";
const TARGET: &str = "$target";

fn message(id: &str, body: &str) -> MessageItem {
    MessageItem {
        id: Some(id.into()),
        sender: "Alice".into(),
        sender_id: "@alice:example.org".into(),
        body: body.into(),
        ..Default::default()
    }
}

fn setup() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(100, 40, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "General".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    ui.select_view(&app, ViewKey { room: ROOM.into(), thread: None });
    show(&ui, &app, vec![
        message("$older", "An earlier message"),
        message(TARGET, "Choose a reaction for this message"),
    ]);
    app.type_text("Preserve this conversation draft");
    while rx.try_recv().is_ok() {}
    app.render();
    (app, ui, rx)
}

fn show(ui: &ClientUi, app: &App, messages: Vec<MessageItem>) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = messages;
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}

fn find(frame: &Capture, text: &str) -> (u16, u16) {
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut found = String::new();
            for column in x..frame.width {
                found.push_str(&frame.cell(column, y).unwrap().symbol);
                if found == text {
                    return (x as u16, y as u16);
                }
                if !text.starts_with(&found) {
                    break;
                }
            }
        }
    }
    panic!("{text:?} is absent from:\n{}", frame.text());
}

fn select_target(app: &TestApp) {
    let (x, y) = find(&app.render(), "Choose a reaction for this message");
    app.click(x, y);
}

fn open_picker(app: &TestApp, ui: &ClientUi) -> u32 {
    select_target(app);
    let (x, y) = find(&app.render(), "React");
    let invoker = ui
        .message_actions
        .children()
        .into_iter()
        .find(|control| {
            let rect = control.rect();
            f64::from(x) >= rect.screen_x &&
                f64::from(x) < rect.screen_x + f64::from(rect.width) &&
                f64::from(y) >= rect.screen_y &&
                f64::from(y) < rect.screen_y + f64::from(rect.height)
        })
        .expect("the React label belongs to a message action")
        .id();
    app.click(x, y);
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Reaction)));
    assert!(ui.modal_input.is_focused());
    invoker
}

fn sent_reactions(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
) -> Vec<(ViewKey, String, String)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::React { view, event, emoji } => Some((view, event, emoji)),
                Intent::Send { .. } => panic!("reaction controls must not send the chat draft"),
                _ => None,
            }
        })
        .collect()
}

fn expected(emoji: &str) -> (ViewKey, String, String) {
    (ViewKey { room: ROOM.into(), thread: None }, TARGET.into(), emoji.into())
}

#[test]
fn keyboard_arrows_choose_a_non_thumb_reaction_and_enter_keeps_the_draft() {
    let (app, ui, mut rx) = setup();
    let invoker = open_picker(&app, &ui);
    assert!(ui.modal_list.option_count() >= 16);
    app.press("down");
    assert_eq!(ui.modal_list.selected(), 1);
    app.press("enter");
    let reactions = sent_reactions(&mut rx);
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].0.room, ROOM);
    assert_eq!(reactions[0].1, TARGET);
    assert_ne!(reactions[0].2, "👍");
    assert!(emojis::get(&reactions[0].2).is_some());
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().reaction_target.is_none());
    assert_eq!(ui.composer.text(), "Preserve this conversation draft");
    assert_eq!(
        app.focused().map(|control| control.id()),
        Some(invoker),
        "reaction selection restores its invoking React action"
    );
}

#[test]
fn one_native_click_on_a_different_emoji_sends_that_choice_once() {
    let (app, ui, mut rx) = setup();
    open_picker(&app, &ui);
    let frame = app.render();
    let (x, y) = find(&frame, "🎉");
    app.click(x, y);
    assert_eq!(sent_reactions(&mut rx), [expected("🎉")]);
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Preserve this conversation draft");
}

#[test]
fn escape_and_tab_to_cancel_leave_no_reaction_or_message_in_the_queue() {
    let (app, ui, mut rx) = setup();
    let view = ui.model.borrow().view.clone();
    open_picker(&app, &ui);
    app.type_text("rocket");
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(sent_reactions(&mut rx).is_empty());
    open_picker(&app, &ui);
    app.press("shift+tab");
    assert!(
        ui.dialog_controls.borrow().last().unwrap().is_focused(),
        "Shift+Tab must reach the modal cancel control"
    );
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().reaction_target.is_none());
    assert!(sent_reactions(&mut rx).is_empty());
    assert_eq!(ui.model.borrow().view, view);
    assert_eq!(ui.composer.text(), "Preserve this conversation draft");
}

#[test]
fn shortcode_search_keeps_the_original_target_when_new_messages_shift_its_index() {
    let (app, ui, mut rx) = setup();
    open_picker(&app, &ui);
    app.type_text(":tada:");
    show(&ui, &app, vec![
        message("$inserted", "New history before the selected message"),
        message("$older", "An earlier message"),
        message(TARGET, "Choose a reaction for this message"),
    ]);
    app.press("enter");
    assert_eq!(sent_reactions(&mut rx), [expected("🎉")]);
    assert_eq!(ui.composer.text(), "Preserve this conversation draft");
}

#[test]
fn removed_target_and_room_switch_cannot_react_to_a_different_message() {
    let (app, ui, mut rx) = setup();
    open_picker(&app, &ui);
    app.type_text("rocket");
    show(&ui, &app, vec![message("$older", "An earlier message")]);
    if matches!(ui.model.borrow().dialog, Some(Dialog::Reaction)) {
        app.press("enter");
    }
    assert!(sent_reactions(&mut rx).is_empty());
    if ui.model.borrow().dialog.is_some() {
        app.press("escape");
    }
    show(&ui, &app, vec![message(TARGET, "Choose a reaction for this message")]);
    open_picker(&app, &ui);
    ui.select_view(&app, ViewKey { room: "!other:example.org".into(), thread: None });
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().reaction_target.is_none());
    assert!(sent_reactions(&mut rx).is_empty());
}

#[test]
fn palette_react_and_literal_skin_tone_zwj_search_use_the_same_picker() {
    let (app, ui, mut rx) = setup();
    select_target(&app);
    app.press("ctrl+shift+p");
    app.type_text("React");
    app.press("enter");
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Reaction)));
    app.paste("👩🏽‍💻");
    assert_eq!(ui.modal_list.option_count(), 1);
    app.press("enter");
    assert_eq!(sent_reactions(&mut rx), [expected("👩🏽‍💻")]);
    assert_eq!(ui.composer.text(), "Preserve this conversation draft");
}
