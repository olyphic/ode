//! Native layout checks for the adaptive, outlined chat composer.
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

fn setup(width: u16, height: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, height, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

fn painted_in(frame: &Capture, rect: Rect, needle: &str) -> bool {
    let mut text = String::new();
    for y in rect.screen_y as u32..(rect.screen_y + f64::from(rect.height)) as u32 {
        for x in rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32 {
            if let Some(cell) = frame.cell(x, y) {
                text.push_str(&cell.symbol);
            }
        }
        text.push('\n');
    }
    text.contains(needle)
}

fn assert_footer_visible(app: &TestApp, ui: &ClientUi) {
    let frame = app.render();
    let rect = ui.composer_frame.rect();
    assert!(painted_in(&frame, rect, "Message"), "{}", frame.text());
    assert!(painted_in(&frame, rect, "Attach"), "{}", frame.text());
    assert!(painted_in(&frame, rect, "Send"), "{}", frame.text());
    assert!(rect.screen_y >= 0.0);
    assert!(rect.screen_x >= 0.0);
    assert!(rect.screen_x + f64::from(rect.width) <= f64::from(app.size().0));
    assert!(rect.screen_y + f64::from(rect.height) <= f64::from(app.size().1));
    assert!(ui.timeline.rect().height >= 3.0, "messages retain usable space");
}

fn assert_rounded_outline(app: &TestApp, ui: &ClientUi) {
    let frame = app.render();
    let rect = ui.composer_frame.rect();
    let left = rect.screen_x as u32;
    let right = left + rect.width as u32 - 1;
    let top = rect.screen_y as u32;
    let bottom = top + rect.height as u32 - 1;
    for (x, y, symbol) in [
        (left, top, "╭"),
        (right, top, "╮"),
        (left, bottom, "╰"),
        (right, bottom, "╯"),
    ] {
        assert_eq!(frame.cell(x, y).unwrap().symbol, symbol);
    }
    for y in top + 1..bottom {
        assert_eq!(frame.cell(left, y).unwrap().symbol, "│");
        assert_eq!(frame.cell(right, y).unwrap().symbol, "│");
    }
    for x in left + 1..right {
        assert_eq!(frame.cell(x, bottom).unwrap().symbol, "─");
    }
    assert!(painted_in(&frame, Rect { height: 1.0, ..rect }, "Message"));
}

#[test]
fn composer_uses_a_full_rounded_outline_and_native_wrapped_content_sizing() {
    let (app, ui) = setup(120, 36);
    assert_eq!(ui.composer.rect().height, 1.0);
    let empty_height = ui.composer_frame.rect().height;
    let editor = ui.composer.rect();
    assert!(editor.screen_y >= ui.composer_frame.rect().screen_y + 2.0);
    let attach = ui.compose_footer.children().first().unwrap().rect();
    assert!(attach.screen_y >= editor.screen_y + f64::from(editor.height) + 1.0);
    assert!(ui.compose_hint.rect().screen_x >= attach.screen_x + f64::from(attach.width) + 3.0);
    app.paste(&"A message with 🌿 and wide 界 text. ".repeat(100));
    app.render();
    assert!(ui.composer.rect().height > 1.0);
    assert!(ui.composer_frame.rect().height > empty_height);
    assert!(ui.composer_frame.rect().height <= 12.0);
    assert_rounded_outline(&app, &ui);
    assert_footer_visible(&app, &ui);
    ui.composer.set_text("short");
    app.render();
    assert_eq!(ui.composer.rect().height, 1.0);
    assert_eq!(ui.composer_frame.rect().height, empty_height);
}

#[test]
fn narrow_reply_and_edit_keep_context_actions_and_messages_visible() {
    let (app, ui) = setup(44, 18);
    let draft = "my draft\nsecond line\nthird line\nfourth line\nfifth line";
    app.paste(draft);
    let message = MessageItem {
        id: Some("$own".into()),
        sender: "You".into(),
        sender_id: "@you:example.org".into(),
        time: "12:30".into(),
        body: "The original message\nwith a second line".into(),
        own: true,
        can_edit: true,
        ..Default::default()
    };
    ui.reply(&app, &message, false);
    assert!(ui.composer_title.text().contains("reply"));
    assert!(ui.context.is_visible());
    assert_eq!(ui.composer.text(), draft);
    assert_footer_visible(&app, &ui);
    assert_rounded_outline(&app, &ui);
    assert!(ui.composer_frame.rect().height <= 6.0);
    ui.cancel_context();
    ui.reply(&app, &message, true);
    assert!(ui.composer_title.text().contains("editing"));
    assert_eq!(ui.composer.text(), message.body);
    assert_footer_visible(&app, &ui);
    assert!(ui.composer_frame.rect().height <= 6.0);
    ui.cancel_context();
    assert_eq!(ui.composer.text(), draft);
    assert_eq!(ui.composer_title.text(), "Message");
    assert!(!ui.context.is_visible());
    assert_footer_visible(&app, &ui);
}

#[test]
fn resizing_and_switching_rooms_preserve_multiline_drafts_without_fixed_empty_rows() {
    let (app, ui) = setup(120, 36);
    let original = ui.model.borrow().view.clone().unwrap();
    let other = ui
        .model
        .borrow()
        .snapshot
        .rooms
        .iter()
        .find(|room| room.id != original.room && room.kind != RoomKind::Space)
        .unwrap()
        .id
        .clone();
    let draft = "A draft across layouts\nUnicode 🌿 界 and another line";
    app.paste(draft);
    for (width, height) in [(44, 18), (80, 24), (120, 36)] {
        app.resize(width, height);
        assert_footer_visible(&app, &ui);
        assert_rounded_outline(&app, &ui);
        assert_eq!(ui.composer.text(), draft);
        assert!(ui.composer_frame.rect().height <= f32::from(height / 3));
    }
    ui.select_view(&app, ViewKey { room: other, thread: None });
    app.render();
    assert!(ui.composer.text().is_empty());
    assert_eq!(ui.composer.rect().height, 1.0);
    ui.select_view(&app, original);
    app.render();
    assert_eq!(ui.composer.text(), draft);
    assert_footer_visible(&app, &ui);
}

#[test]
fn explicit_appearances_keep_the_editor_on_the_main_surface() {
    let (app, ui) = setup(100, 30);
    app.type_text("visible text");
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.model.borrow_mut().appearance = appearance;
        ui.retheme(&app);
        let frame = app.render();
        let rect = ui.composer.rect();
        let cell = frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap();
        assert_eq!(cell.bg, app.theme().background);
        assert_eq!(ui.composer.text(), "visible text");
        assert_footer_visible(&app, &ui);
    }
}

#[test]
fn sidebar_has_a_complete_rounded_outline_across_themes_and_resizes() {
    let (app, ui) = setup(120, 36);
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.model.borrow_mut().appearance = appearance;
        ui.retheme(&app);
        for (width, height) in [(120, 36), (80, 24), (60, 24)] {
            app.resize(width, height);
            if width < 72 {
                ui.focus_rooms(&app);
            }
            let frame = app.render();
            let rect = ui.sidebar.rect();
            assert!(ui.sidebar.is_visible());
            assert_eq!(rect.screen_y, 1.0);
            assert_eq!(rect.height, f32::from(height - 2));
            let left = rect.screen_x as u32;
            let right = left + rect.width as u32 - 1;
            let top = rect.screen_y as u32;
            let bottom = top + rect.height as u32 - 1;
            for (x, y, symbol) in [
                (left, top, "╭"),
                (right, top, "╮"),
                (left, bottom, "╰"),
                (right, bottom, "╯"),
            ] {
                assert_eq!(frame.cell(x, y).unwrap().symbol, symbol);
            }
            for y in top + 1..bottom {
                assert_eq!(frame.cell(left, y).unwrap().symbol, "│");
                assert_eq!(frame.cell(right, y).unwrap().symbol, "│");
            }
            for x in left + 1..right {
                assert_eq!(frame.cell(x, top).unwrap().symbol, "─");
                assert_eq!(frame.cell(x, bottom).unwrap().symbol, "─");
            }
        }
    }
}

#[test]
fn composer_padding_focuses_the_editor_without_intercepting_attach() {
    let (app, ui) = setup(120, 36);
    let draft = "Keep this draft while changing focus";
    app.type_text(draft);
    ui.focus_rooms(&app);
    assert!(ui.rooms.is_focused());
    let rect = ui.composer_frame.rect();
    app.click(rect.screen_x as u16 + 1, rect.screen_y as u16 + 1);
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), draft);
    let attach = ui.compose_footer.children().first().unwrap().clone();
    let rect = attach.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert!(ui.modal_input.is_focused(), "the enclosing frame must not steal dialog focus");
    assert_eq!(ui.composer.text(), draft);
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(attach.is_focused());
    assert_eq!(ui.composer.text(), draft);
}

#[test]
fn reply_composer_uses_safe_excerpts_and_scrubs_redacted_context_without_rewinding_the_draft() {
    let (app, ui) = setup(120, 36);
    let mut source = MessageItem {
        id: Some("$composer-source".into()),
        sender: "Alex".into(),
        body: "Concealed ending".into(),
        inspection_body: Some("[Spoiler]".into()),
        ..Default::default()
    };
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = vec![source.clone()];
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    app.type_text("My current reply draft");
    ui.reply(&app, &source, false);
    assert_eq!(ui.context.text(), "↳ Alex: [Spoiler]");
    assert!(!ui.model.borrow().draft.context.contains("Concealed ending"));
    source.body = "[Redacted]".into();
    source.inspection_body = None;
    snapshot.messages = vec![source];
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    assert_eq!(ui.context.text(), "↳ Alex: [Redacted]");
    assert_eq!(ui.model.borrow().draft.context, "↳ Alex: [Redacted]");
    assert_eq!(ui.composer.text(), "My current reply draft");
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some("$composer-source"));
    snapshot.messages.clear();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert_eq!(
        ui.context.text(),
        "↳ Alex: [Redacted]",
        "unloading does not invent deletion or resurrect old context"
    );
    assert_eq!(ui.composer.text(), "My current reply draft");
}
