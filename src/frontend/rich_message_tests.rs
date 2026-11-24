//! Disclosure changes the visible projection, never the authoritative editable source.
use std::sync::Arc;

use opentui::testing::TestApp;

use super::*;
use crate::backend::rich_text::{EditBody, RichBody, RichRun, RichStyle};

const SECRET: &str = "CONCEALED_SECRET";
const HREF: &str = "https://example.org/private-destination";

fn rich(revision: u8) -> MessageItem {
    let rich_body = Arc::new(RichBody {
        revision: [revision; 32],
        runs: vec![
            RichRun { text: "Visible lead ".into(), ..Default::default() },
            RichRun {
                text: SECRET.into(),
                style: RichStyle { bold: true, ..Default::default() },
                spoiler: true,
                ..Default::default()
            },
            RichRun {
                text: " hidden label".into(),
                href: Some(HREF.into()),
                spoiler: true,
                ..Default::default()
            },
        ],
    });
    MessageItem {
        id: Some("$rich".into()),
        sender: "Bob".into(),
        sender_id: "@bob:example.org".into(),
        body: rich_body.visible(false).text,
        rich_body: Some(rich_body),
        ..Default::default()
    }
}

fn setup(
    width: u16,
    message: MessageItem,
) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_hyperlinks(width, 38);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: "!rich:example.org".into(),
                name: "Rich room".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    install(&app, &ui, vec![message]);
    ui.composer.focus();
    app.type_text("Keep rich draft");
    app.render();
    (app, ui, rx)
}

fn install(app: &App, ui: &ClientUi, messages: Vec<MessageItem>) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = messages;
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}

fn target(ui: &ClientUi, message: &MessageItem) -> message_interaction::Target {
    message_interaction::Target::new(ui.model.borrow().view.as_ref().unwrap(), message).unwrap()
}

fn has_href(app: &TestApp, href: &str) -> bool {
    let frame = app.render();
    (0..frame.height).any(|y| {
        (0..frame.width).any(|x| {
            app.session()
                .link_id(x as i32, y as i32)
                .unwrap()
                .is_some_and(|id| app.session().context().link_url(id).unwrap() == href)
        })
    })
}

fn click(app: &TestApp, ui: &ClientUi, label: &str) {
    let frame = app.render();
    let area = if ui.model.borrow().dialog == Some(Dialog::MessageDetails) {
        ui.modal_body.rect()
    } else {
        ui.details_body.rect()
    };
    for y in 0..frame.height {
        if f64::from(y) < area.screen_y || f64::from(y) >= area.screen_y + f64::from(area.height) {
            continue;
        }
        let row: Vec<_> = frame.row(y).chars().collect();
        let label: Vec<_> = label.chars().collect();
        if let Some(x) = row.windows(label.len()).enumerate().find_map(|(x, part)| {
            (part == label &&
                x as f64 >= area.screen_x &&
                (x as f64) < area.screen_x + f64::from(area.width))
            .then_some(x)
        }) {
            app.click(x as u16, y as u16);
            return;
        }
    }
    panic!("missing control {label}: {}", frame.text());
}

#[test]
fn typed_styles_and_real_destinations_render_without_reinterpreting_labels_or_literal_text() {
    let mut message = rich(1);
    let rich = Arc::make_mut(message.rich_body.as_mut().unwrap());
    rich.runs = vec![
        RichRun {
            text: "界 café label".into(),
            style: RichStyle {
                bold: true,
                italic: true,
                underline: true,
                strike: true,
                code: true,
            },
            href: Some("https://example.org/actual".into()),
            spoiler: false,
        },
        RichRun {
            text: " https://label.invalid/rejected **literal**".into(),
            ..Default::default()
        },
    ];
    message.body = rich.visible(false).text;
    let spans = rich_message_ui::spans(rich.visible(false), Theme::dark());
    assert!(spans[0].style.attributes.contains(
        Attributes::BOLD | Attributes::ITALIC | Attributes::UNDERLINE | Attributes::STRIKETHROUGH
    ));
    assert!(spans[0].style.attributes.contains(Attributes::DIM));
    assert!(
        spans[0].style.bg.is_none(),
        "code must retain the terminal foreground/background pair on unknown light themes"
    );
    assert_eq!(spans[0].link.as_deref(), Some("https://example.org/actual"));
    assert!(
        spans[1].link.is_none(),
        "explicit rejected/unanchored run labels must never be relinked"
    );
    let (app, ui, _rx) = setup(70, message.clone());
    assert!(app.render().text().contains("界 café label"));
    assert!(has_href(&app, "https://example.org/actual"));
    assert!(!has_href(&app, "https://label.invalid/rejected"));
    let plain = MessageItem {
        rich_body: None,
        body: "**literal** <b>HTML</b>".into(),
        ..message
    };
    install(&app, &ui, vec![plain]);
    assert!(app.render().text().contains("**literal** <b>HTML</b>"));
}

#[test]
fn reveal_hide_share_copy_links_and_inspector_projection_at_wide_and_narrow_widths() {
    for width in [120, 76] {
        let message = rich(1);
        let (app, ui, _rx) = setup(width, message.clone());
        let target = target(&ui, &message);
        assert_eq!(ui.visible_message(&message).text, "Visible lead [Spoiler]");
        assert!(!has_href(&app, HREF));
        assert!(
            !message_interaction::actions_visible(&message, false)
                .contains(&message_interaction::Action::OpenLink)
        );
        app.press("ctrl+k");
        app.press("i");
        click(&app, &ui, "Reveal spoilers");
        assert!(ui.visible_message(&message).text.contains(SECRET));
        assert_eq!(message_interaction::first_link_visible(&message, true).unwrap().as_str(), HREF);
        assert!(has_href(&app, HREF));
        click(&app, &ui, "Hide spoilers");
        assert_eq!(ui.visible_message(&message).text, "Visible lead [Spoiler]");
        assert!(!app.render().text().contains(SECRET));
        assert!(!has_href(&app, HREF));
        app.press("escape");
        assert!(!ui.message_details.borrow().shown);
        assert_eq!(ui.composer.text(), "Keep rich draft");
        // A retained pre-edit control cannot reveal the new revision at the same identity.
        install(&app, &ui, vec![rich(2)]);
        ui.toggle_spoilers(&app, &target, [1; 32]);
        assert!(!ui.spoilers_revealed(&rich(2)));
    }
}

#[test]
fn finder_matches_only_visible_text_and_hide_clears_hidden_result_descriptions() {
    let message = rich(1);
    let (app, ui, _rx) = setup(120, message.clone());
    let target = target(&ui, &message);
    app.press("ctrl+f");
    ui.search.set_value(SECRET);
    ui.render_message_find(&app);
    assert!(app.render().text().contains("No loaded messages match"));
    ui.toggle_spoilers(&app, &target, [1; 32]);
    assert!(app.render().text().contains(SECRET));
    ui.close_message_find(&app);
    ui.toggle_spoilers(&app, &target, [1; 32]);
    app.press("ctrl+f");
    assert!(app.render().text().contains("No loaded messages match"));
    assert_eq!(ui.search.value(), SECRET, "user-entered query is retained");
    ui.search.set_value("Visible");
    ui.render_message_find(&app);
    assert!(!app.render().text().contains(SECRET));
    assert!(!has_href(&app, HREF));
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn href_only_edits_eviction_and_view_changes_revoke_grants_but_reactions_do_not() {
    let mut message = rich(1);
    let (app, ui, _rx) = setup(120, message.clone());
    let target = target(&ui, &message);
    ui.toggle_spoilers(&app, &target, [1; 32]);
    message.reactions.push(("👍".into(), 1));
    install(&app, &ui, vec![message.clone()]);
    assert!(ui.spoilers_revealed(&message));
    let rich = Arc::make_mut(message.rich_body.as_mut().unwrap());
    rich.runs[2].href = Some("https://example.org/edited-destination".into());
    rich.revision = [2; 32];
    install(&app, &ui, vec![message.clone()]);
    assert!(!ui.spoilers_revealed(&message));
    ui.toggle_spoilers(&app, &target, [2; 32]);
    install(&app, &ui, vec![]);
    install(&app, &ui, vec![message.clone()]);
    assert!(!ui.spoilers_revealed(&message));
    ui.toggle_spoilers(&app, &target, [2; 32]);
    let mut other = ui.model.borrow().view.clone().unwrap();
    other.thread = Some("$other".into());
    ui.select_view(&app, other);
    assert!(!ui.spoilers_revealed(&message));
    assert_eq!(ui.composer.text(), "", "new thread has its own draft");
}

#[test]
fn retained_more_menu_rejects_changed_content_instead_of_revealing_new_revision() {
    let message = rich(1);
    let (app, ui, _rx) = setup(120, message.clone());
    ui.open_message_actions(&app, target(&ui, &message));
    let reveal = ui
        .model
        .borrow()
        .message_action_choices
        .iter()
        .position(|action| *action == message_interaction::Action::RevealSpoilers)
        .unwrap();
    ui.modal_list.select(reveal);
    install(&app, &ui, vec![rich(2)]);
    ui.submit_message_action(&app);
    assert!(!ui.spoilers_revealed(&rich(2)));
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn explicit_edit_preserves_author_source_while_reply_context_stays_concealed() {
    let mut message = rich(1);
    message.own = true;
    message.can_edit = true;
    message.edit_body = Some(EditBody::new(format!("Author raw {SECRET}")));
    let (app, ui, _rx) = setup(120, message.clone());
    ui.toggle_spoilers(&app, &target(&ui, &message), [1; 32]);
    ui.reply(&app, &message, false);
    assert!(!ui.context.text().contains(SECRET));
    ui.cancel_context();
    ui.reply(&app, &message, true);
    assert_eq!(ui.composer.text(), format!("Author raw {SECRET}"));
    ui.cancel_context();
    assert_eq!(ui.composer.text(), "Keep rich draft");
    message.edit_body = None;
    assert!(
        !message_interaction::actions_visible(&message, true)
            .contains(&message_interaction::Action::Edit)
    );
    ui.reply(&app, &message, true);
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn pending_to_remote_identity_and_redaction_clear_disclosure() {
    let mut message = rich(1);
    message.id = None;
    message.pending = true;
    message.send_queue = Some(SendQueueItem {
        transaction_id: "tx-rich".into(),
        ..Default::default()
    });
    let (app, ui, _rx) = setup(120, message.clone());
    let pending = target(&ui, &message);
    ui.toggle_spoilers(&app, &pending, [1; 32]);
    assert!(ui.spoilers_revealed(&message));
    let mut echoed = rich(1);
    echoed.transaction_id = Some("tx-rich".into());
    install(&app, &ui, vec![echoed.clone()]);
    assert!(!ui.spoilers_revealed(&echoed), "remote identity conservatively starts concealed");
    ui.toggle_spoilers(&app, &target(&ui, &echoed), [1; 32]);
    let redacted = MessageItem {
        body: "[Redacted]".into(),
        rich_body: None,
        edit_body: None,
        ..echoed
    };
    install(&app, &ui, vec![redacted]);
    assert!(ui.rich_messages.borrow().grants.is_empty());
    assert!(!app.render().text().contains(SECRET));
    assert!(!has_href(&app, HREF));
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn changing_disclosure_keeps_a_scrolled_tall_message_at_the_same_measured_viewport_offset() {
    let mut message = rich(1);
    let body = Arc::make_mut(message.rich_body.as_mut().unwrap());
    body.runs[0].text = (0..25).map(|i| format!("Public row {i:02}\n")).collect();
    body.runs[1].text = (0..65).map(|i| format!("Secret row {i:02}\n")).collect();
    message.body = body.visible(false).text;
    let (app, ui, _rx) = setup(120, message.clone());
    let mut messages: Vec<_> = (0..35)
        .map(|i| {
            MessageItem {
                id: Some(format!("$before{i}")),
                body: format!("Filler before {i:02}"),
                ..Default::default()
            }
        })
        .collect();
    messages.push(message.clone());
    messages.extend((0..35).map(|i| {
        MessageItem {
            id: Some(format!("$after{i}")),
            body: format!("Filler after {i:02}"),
            ..Default::default()
        }
    }));
    install(&app, &ui, messages);
    app.render();
    let target = target(&ui, &message);
    ui.focus_message_target(&app, &target);
    app.render();
    ui.timeline.scroll_by(0.0, 6.0);
    app.render();
    let offset = || {
        ui.message_cards
            .borrow()
            .get(&target)
            .and_then(WeakWidget::upgrade)
            .unwrap()
            .rect()
            .screen_y -
            ui.timeline.rect().screen_y
    };
    let before = offset();
    assert!(before < 0.0, "fixture must start partway through a tall message: {before}");
    ui.toggle_spoilers(&app, &target, [1; 32]);
    app.render();
    app.render();
    assert!(
        (offset() - before).abs() < 0.5,
        "Reveal moved viewport: before={before}, after={}",
        offset()
    );
    ui.toggle_spoilers(&app, &target, [1; 32]);
    app.render();
    app.render();
    assert!(
        (offset() - before).abs() < 0.5,
        "Hide moved viewport: before={before}, after={}",
        offset()
    );
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn hiding_a_closed_inspector_releases_revealed_nodes_and_reopens_concealed() {
    let message = rich(1);
    let (app, ui, _rx) = setup(120, message.clone());
    let target = target(&ui, &message);
    app.press("ctrl+k");
    app.press("i");
    click(&app, &ui, "Reveal spoilers");
    let old: Vec<_> = ui.details_body.children().iter().map(|node| node.downgrade()).collect();
    assert!(app.render().text().contains(SECRET));
    ui.close_message_inspector(&app);
    ui.toggle_spoilers(&app, &target, [1; 32]);
    app.render();
    assert!(
        old.iter().all(|node| node.upgrade().is_none()),
        "closed revealed text and controls must be detached and released"
    );
    app.press("ctrl+k");
    app.press("i");
    assert!(!app.render().text().contains(SECRET));
    assert!(!has_href(&app, HREF));
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn inspector_disclosure_preserves_visible_timeline_anchor_without_revealing_offscreen_target() {
    let mut message = rich(1);
    let body = Arc::make_mut(message.rich_body.as_mut().unwrap());
    body.runs[1].text = (0..65).map(|i| format!("Inspector secret row {i:02}\n")).collect();
    message.body = body.visible(false).text;
    let (app, ui, _rx) = setup(120, message.clone());
    let mut messages = vec![message.clone()];
    messages.extend((0..65).map(|i| {
        MessageItem {
            id: Some(format!("$context{i}")),
            body: format!("Timeline context {i:02}"),
            ..Default::default()
        }
    }));
    install(&app, &ui, messages);
    app.render();
    let mid = message_interaction::Target {
        view: ui.model.borrow().view.clone().unwrap(),
        event: "$context30".into(),
        transaction_id: None,
    };
    ui.focus_message_target(&app, &mid);
    app.render();
    ui.inspect_message(&app, target(&ui, &message));
    app.render();
    let viewport = ui.timeline.rect();
    let (anchor, before) = ui
        .message_cards
        .borrow()
        .iter()
        .filter_map(|(target, weak)| {
            let rect = weak.upgrade()?.rect();
            (rect.screen_y < viewport.screen_y + f64::from(viewport.height) &&
                rect.screen_y + f64::from(rect.height) > viewport.screen_y)
                .then_some((target.clone(), rect.screen_y - viewport.screen_y))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert_ne!(
        anchor.event, "$rich",
        "inspected source must be outside the current timeline viewport"
    );
    let offset = || {
        ui.message_cards
            .borrow()
            .get(&anchor)
            .and_then(WeakWidget::upgrade)
            .unwrap()
            .rect()
            .screen_y -
            ui.timeline.rect().screen_y
    };
    click(&app, &ui, "Reveal spoilers");
    app.render();
    app.render();
    assert!(
        (offset() - before).abs() < 0.5,
        "Inspector Reveal moved unrelated visible context: before={before}, after={}",
        offset()
    );
    assert!(ui.details_focused(&app), "inspector must retain keyboard ownership");
    click(&app, &ui, "Hide spoilers");
    app.render();
    app.render();
    assert!(
        (offset() - before).abs() < 0.5,
        "Inspector Hide moved unrelated visible context: before={before}, after={}",
        offset()
    );
    assert!(ui.details_focused(&app));
    app.press("escape");
    assert!(!ui.message_details.borrow().shown);
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn searchable_palette_uses_current_disclosure_but_rejects_retained_pre_edit_action() {
    let message = rich(1);
    let (app, ui, _rx) = setup(120, message);
    app.press("ctrl+k");
    ui.open_dialog(&app, Dialog::Palette);
    ui.modal_input.set_value("Reveal spoilers");
    ui.render_palette(&app);
    let selected = ui
        .model
        .borrow()
        .palette_actions
        .iter()
        .position(|action| *action == Action::RevealSpoilers)
        .unwrap();
    ui.modal_list.select(selected);
    install(&app, &ui, vec![rich(2)]);
    ui.submit_dialog(&app);
    assert!(!ui.spoilers_revealed(&rich(2)));
    app.press("ctrl+k");
    ui.open_dialog(&app, Dialog::Palette);
    ui.modal_input.set_value("Reveal spoilers");
    ui.render_palette(&app);
    let selected = ui
        .model
        .borrow()
        .palette_actions
        .iter()
        .position(|action| *action == Action::RevealSpoilers)
        .unwrap();
    ui.modal_list.select(selected);
    ui.submit_dialog(&app);
    assert!(ui.spoilers_revealed(&rich(2)));
    app.press("ctrl+k");
    ui.open_dialog(&app, Dialog::Palette);
    ui.modal_input.set_value("Hide spoilers");
    ui.render_palette(&app);
    assert!(ui.model.borrow().palette_actions.contains(&Action::HideSpoilers));
    assert!(!ui.model.borrow().palette_actions.contains(&Action::RevealSpoilers));
    ui.close_dialog(&app);
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn a_second_account_client_never_inherits_a_grant_for_the_same_view_event_and_revision() {
    let message = rich(1);
    let (app, ui, _rx) = setup(120, message.clone());
    ui.toggle_spoilers(&app, &target(&ui, &message), [1; 32]);
    assert!(ui.spoilers_revealed(&message));
    let second_app = TestApp::with_hyperlinks(120, 38);
    let (tx, _rx_second) = tokio::sync::mpsc::unbounded_channel();
    let second = ClientUi::build(&second_app, "@second:example.org", Some(tx.into()), false);
    second.receive(
        &second_app,
        BackendEvent::Snapshot(Snapshot {
            rooms: ui.model.borrow().snapshot.rooms.clone(),
            ..Default::default()
        }),
    );
    install(&second_app, &second, vec![message.clone()]);
    assert!(!second.spoilers_revealed(&message));
    assert!(!second_app.render().text().contains(SECRET));
    assert!(!has_href(&second_app, HREF));
    assert!(ui.spoilers_revealed(&message), "the original account's local state is independent");
}

#[test]
fn clipped_inspector_spoiler_links_are_scrubbed_across_wide_narrow_resize_and_hide() {
    let mut message = rich(1);
    let body = Arc::make_mut(message.rich_body.as_mut().unwrap());
    body.runs[0].text = (0..12).map(|i| format!("Public inspector row {i:02}\n")).collect();
    message.body = body.visible(false).text;
    let (app, ui, _rx) = setup(120, message);
    app.press("ctrl+k");
    app.press("i");
    click(&app, &ui, "Reveal spoilers");
    let wide: Vec<_> = ui.details_body.children().iter().map(|node| node.downgrade()).collect();
    assert!(ui.spoilers_revealed(&rich(1)));
    app.resize(76, 36);
    app.render();
    assert!(
        wide.iter().all(|node| node.upgrade().is_none()),
        "wide revealed nodes must not survive reparenting to the compact surface"
    );
    let narrow: Vec<_> = ui.modal_body.children().iter().map(|node| node.downgrade()).collect();
    // The compact inspector scrolls its body; access the action below the clipped excerpt
    // through its real keyboard route before clicking, rather than assuming it fits.
    app.press("end");
    click(&app, &ui, "Hide spoilers");
    app.render();
    assert!(
        narrow.iter().all(|node| node.upgrade().is_none()),
        "Hide must replace clipped rich nodes as well as visible ones"
    );
    assert!(!has_href(&app, HREF));
    app.resize(120, 38);
    app.render();
    assert!(!has_href(&app, HREF));
    assert!(!app.render().text().contains(SECRET));
    app.press("escape");
    assert!(!ui.message_details.borrow().shown);
    assert_eq!(ui.composer.text(), "Keep rich draft");
}

#[test]
fn inspector_palette_disclosure_keeps_its_target_state_revision_and_parent_surface() {
    for width in [120, 76] {
        let message = rich(1);
        let (app, ui, _rx) = setup(width, message.clone());
        let mut other = rich(1);
        other.id = Some("$other-rich".into());
        install(&app, &ui, vec![message.clone(), other.clone()]);
        ui.inspect_message(&app, target(&ui, &message));
        app.render();
        app.press("ctrl+shift+p");
        ui.modal_input.set_value("Inspect message");
        ui.render_palette(&app);
        assert!(
            !ui.model.borrow().palette_actions.contains(&Action::Inspect),
            "other message actions still require message focus"
        );
        ui.modal_input.set_value("Reveal spoilers");
        ui.render_palette(&app);
        let index = ui
            .model
            .borrow()
            .palette_actions
            .iter()
            .position(|action| *action == Action::RevealSpoilers)
            .unwrap();
        // A changing selected card is not the inspector's action target.
        ui.model.borrow_mut().selected_message = Some(1);
        ui.modal_list.select(index);
        ui.submit_dialog(&app);
        app.render();
        assert!(ui.spoilers_revealed(&message));
        assert!(!ui.spoilers_revealed(&other));
        assert!(ui.message_details.borrow().shown);
        assert!(if width < 100 {
            ui.model.borrow().dialog == Some(Dialog::MessageDetails)
        } else {
            ui.details_focused(&app)
        });
        app.press("ctrl+shift+p");
        ui.modal_input.set_value("Hide spoilers");
        ui.render_palette(&app);
        let index = ui
            .model
            .borrow()
            .palette_actions
            .iter()
            .position(|action| *action == Action::HideSpoilers)
            .unwrap();
        ui.modal_list.select(index);
        ui.submit_dialog(&app);
        app.render();
        assert!(!ui.spoilers_revealed(&message));
        app.press("ctrl+shift+p");
        ui.modal_input.set_value("Reveal spoilers");
        ui.render_palette(&app);
        let index = ui
            .model
            .borrow()
            .palette_actions
            .iter()
            .position(|action| *action == Action::RevealSpoilers)
            .unwrap();
        let mut edited = rich(2);
        Arc::make_mut(edited.rich_body.as_mut().unwrap()).runs[2].href =
            Some("https://example.org/href-only-edit".into());
        install(&app, &ui, vec![edited.clone(), other.clone()]);
        ui.modal_list.select(index);
        ui.submit_dialog(&app);
        app.render();
        assert!(
            !ui.spoilers_revealed(&edited),
            "retained inspector palette may not reveal an edited revision"
        );
        assert!(!ui.spoilers_revealed(&other));
        assert!(ui.message_details.borrow().shown);
        app.press("escape");
        assert!(!ui.message_details.borrow().shown);
        assert_eq!(ui.composer.text(), "Keep rich draft");
    }
}
