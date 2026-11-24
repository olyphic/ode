//! Focused native regressions for account safety and permission transitions.
use std::time::Duration;

use opentui::testing::TestApp;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use unicode_width::UnicodeWidthStr;

use super::*;

const DRAFT: &str = "Keep this unsent draft";

fn setup() -> (TestApp, ClientUi, UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(120, 42, appearance::options());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Connected));
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn view(ui: &ClientUi) -> ViewKey {
    ui.model.borrow().view.clone().unwrap()
}

fn drain(rx: &mut UnboundedReceiver<Intent>) -> Vec<Intent> {
    let mut events = vec![];
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

fn click_label(app: &TestApp, label: &str) {
    let text = app.render().text();
    for (y, line) in text.lines().enumerate() {
        if let Some(byte) = line.find(label) {
            app.click(UnicodeWidthStr::width(&line[..byte]) as u16 + 1, y as u16);
            return;
        }
    }
    panic!("control {label:?} was not painted: {text}");
}

#[test]
fn readonly_composition_preserves_editable_draft_and_guards_keyboard_mouse_and_typing() {
    let (app, ui, mut rx) = setup();
    ui.receive(&app, BackendEvent::RoomAccess {
        view: view(&ui),
        permission: ComposePermission::ReadOnly("Only moderators can post here.".into()),
    });
    app.type_text(DRAFT);
    app.press("enter");
    app.press("ctrl+o");
    app.render();
    let send = ui.compose_send.rect();
    app.click(send.screen_x as u16 + 1, send.screen_y as u16);
    assert_eq!(ui.composer.text(), DRAFT);
    assert!(ui.composer_title.text().contains("read only"));
    assert!(ui.compose_hint.text().contains("Only moderators"));
    assert!(!ui.compose_send.is_focusable());
    assert!(!ui.compose_attach.is_focusable());
    assert!(ui.model.borrow().dialog.is_none());
    assert!(drain(&mut rx).into_iter().all(|intent| {
        !matches!(intent, Intent::Send { .. } | Intent::Upload { .. } | Intent::Typing(_))
    }));

    ui.receive(&app, BackendEvent::RoomAccess {
        view: view(&ui),
        permission: ComposePermission::Allowed,
    });
    assert!(ui.compose_send.is_focusable());
    assert!(ui.compose_attach.is_focusable());
    assert_eq!(ui.composer.text(), DRAFT);
    ui.composer.focus();
    app.press("enter");
    assert!(
        drain(&mut rx)
            .into_iter()
            .any(|intent| matches!(intent, Intent::Send { text, .. } if text == DRAFT))
    );
}

#[test]
fn stale_room_access_and_trust_events_cannot_change_the_new_room() {
    let (app, ui, _rx) = setup();
    let first = view(&ui);
    let own = TrustWarning {
        user_id: "@you:example.org".into(),
        display_name: "You".into(),
        own: true,
    };
    let other = TrustWarning {
        user_id: "@alice:example.org".into(),
        display_name: "Alice".into(),
        own: false,
    };
    ui.receive(&app, BackendEvent::RoomAccess {
        view: first.clone(),
        permission: ComposePermission::ReadOnly("Read-only first room".into()),
    });
    ui.receive(&app, BackendEvent::TrustWarnings {
        view: Some(first.clone()),
        warnings: vec![own, other.clone()],
    });
    ui.select_view(&app, ViewKey { room: "!design:example.org".into(), thread: None });
    assert!(ui.compose_problem().is_none());
    assert_eq!(ui.model.borrow().trust_warnings.len(), 1);
    assert!(ui.model.borrow().trust_warnings[0].own);
    ui.receive(&app, BackendEvent::RoomAccess {
        view: first.clone(),
        permission: ComposePermission::ReadOnly("Stale block".into()),
    });
    ui.receive(&app, BackendEvent::TrustWarnings { view: Some(first), warnings: vec![other] });
    assert!(ui.compose_problem().is_none());
    assert!(ui.model.borrow().trust_warnings[0].own);
    ui.receive(&app, BackendEvent::TrustWarnings { view: Some(view(&ui)), warnings: vec![] });
    assert!(!ui.safety_notice.is_visible());
}

#[test]
fn identity_warning_requires_explicit_verification_and_targets_the_changed_user() {
    let (app, ui, mut rx) = setup();
    ui.receive(&app, BackendEvent::TrustWarnings {
        view: Some(view(&ui)),
        warnings: vec![TrustWarning {
            user_id: "@alice:example.org".into(),
            display_name: "Alice".into(),
            own: false,
        }],
    });
    assert!(ui.safety_notice.is_visible());
    assert!(ui.safety_notice.is_focusable());
    assert!(
        drain(&mut rx).is_empty(),
        "warning must not automatically trust or verify an identity"
    );
    ui.safety_notice.focus();
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::Verification));
    assert!(drain(&mut rx).is_empty());
    click_label(&app, "Verify Alice");
    let intents = drain(&mut rx);
    assert_eq!(intents.len(), 1);
    assert!(
        matches!(&intents[0], Intent::RequestUserVerification(user) if user == "@alice:example.org")
    );
}

#[test]
fn expired_session_is_persistent_and_sign_in_palette_preserves_drafts() {
    let (app, ui, mut rx) = setup();
    app.type_text(DRAFT);
    drain(&mut rx);
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::SessionExpired));
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Connected));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(view(&ui));
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.safety_notice.text().contains("Session expired"));
    assert_eq!(ui.connection_label.text(), "Session expired");
    app.press("enter");
    app.press("ctrl+o");
    assert_eq!(ui.composer.text(), DRAFT);
    assert!(
        drain(&mut rx)
            .into_iter()
            .all(|intent| !matches!(intent, Intent::Send { .. } | Intent::Upload { .. }))
    );
    let navigation = Rc::new(Cell::new(false));
    let seen = navigation.clone();
    app.on_message(move |_, navigation: &Navigation| {
        if matches!(navigation, Navigation::SignIn) {
            seen.set(true);
        }
    });
    app.press("ctrl+shift+p");
    app.type_text("Sign in again");
    app.press("enter");
    app.advance(Duration::ZERO);
    assert!(navigation.get());
    let saved = ui.save_drafts();
    assert_eq!(saved.drafts.get(&view(&ui)).unwrap().text, DRAFT);
}

#[test]
fn pending_send_must_settle_before_sign_in_and_failed_draft_is_kept() {
    let (app, ui, mut rx) = setup();
    app.type_text(DRAFT);
    app.press("enter");
    let nonce = drain(&mut rx)
        .into_iter()
        .find_map(|intent| {
            match intent {
                Intent::Send { nonce, .. } => Some(nonce),
                _ => None,
            }
        })
        .unwrap();
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::SessionExpired));
    ui.execute_action(&app, Action::SignIn);
    assert!(ui.status.text().contains("settle"));
    ui.receive(&app, BackendEvent::Sent { nonce, result: Err("Session expired".into()) });
    assert_eq!(ui.composer.text(), DRAFT);
    assert!(ui.model.borrow().pending.is_empty());
}

#[test]
fn revoked_permission_disables_an_open_attachment_review_without_queuing_it() {
    let (app, ui, mut rx) = setup();
    ui.open_dialog(&app, Dialog::Upload);
    drain(&mut rx);
    ui.attachment.borrow_mut().confirm_when_ready = true;
    ui.receive(&app, BackendEvent::RoomAccess {
        view: view(&ui),
        permission: ComposePermission::ReadOnly("Read-only room".into()),
    });
    assert!(!ui.attachment.borrow().confirm_when_ready);
    assert!(!ui.upload_browse.is_focusable());
    assert!(
        ui.dialog_actions
            .borrow()
            .iter()
            .filter(|(_, role, _)| *role == ActionRole::Primary)
            .all(|(control, _, _)| !control.is_focusable())
    );
    ui.submit_attachment(&app);
    assert!(
        drain(&mut rx)
            .into_iter()
            .all(|intent| !matches!(intent, Intent::Upload { .. }))
    );
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
}
