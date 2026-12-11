use opentui::testing::TestApp;
use tokio::sync::mpsc;

use super::*;
use crate::desktop_notifications::{
    AccountIdentity,
    ActivationRequest,
    NotificationId,
    NotificationTarget,
    ThreadScope,
};

fn setup() -> (TestApp, ClientUi, mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(110, 36, appearance::options());
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(sender.into()), false);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    while receiver.try_recv().is_ok() {}
    (app, ui, receiver)
}

fn request(event: &str, thread: ThreadScope) -> ActivationRequest {
    ActivationRequest {
        notification_id: NotificationId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        generation: 1,
        target: NotificationTarget {
            account: AccountIdentity {
                registry: "/test/application.sqlite3".into(),
                account_id: "account-id".into(),
            },
            room: "!design:example.org".try_into().unwrap(),
            event: Some(event.try_into().unwrap()),
            thread,
        },
        activation_token: None,
    }
}

#[test]
fn notification_selection_preserves_composer_and_uses_correlated_event_focus() {
    let (app, ui, mut receiver) = setup();
    let original = ui.model.borrow().view.clone().unwrap();
    app.type_text("Keep this unsent draft");
    ui.open_notification(&app, &request("$notification", ThreadScope::Main));
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    assert_eq!(ui.model.borrow().drafts.get(&original).unwrap().text, "Keep this unsent draft");
    assert!(std::iter::from_fn(|| receiver.try_recv().ok()).any(|intent| matches!(intent,
        Intent::FocusEvent { view, event, .. } if view.room == "!design:example.org" && view.thread.is_none() && event == "$notification")));
    ui.select_view(&app, original);
    assert_eq!(ui.composer.text(), "Keep this unsent draft");
}

#[test]
fn notification_thread_uses_thread_focus_and_newer_selection_invalidates_old_completion() {
    let (app, ui, mut receiver) = setup();
    ui.open_notification(&app, &request("$reply", ThreadScope::Root("$root".try_into().unwrap())));
    let intents: Vec<_> = std::iter::from_fn(|| receiver.try_recv().ok()).collect();
    let (view, event, old) = intents
        .into_iter()
        .find_map(|intent| {
            match intent {
                Intent::FocusEvent { view, event, request } => Some((view, event, request)),
                _ => None,
            }
        })
        .unwrap();
    assert_eq!(view.thread.as_deref(), Some("$root"));
    ui.open_notification(&app, &request("$newer", ThreadScope::Main));
    let current = ui.notification_focus_request().unwrap();
    assert_ne!(old, current);
    ui.event_focused(&app, view, event, old, Ok(()));
    assert_eq!(ui.notification_focus_request().unwrap(), current);
}

#[test]
fn notification_waits_behind_modal_and_unknown_scope_opens_room_with_notice() {
    let (app, ui, mut receiver) = setup();
    ui.execute_action(&app, Action::DirectMessage);
    assert!(!ui.notification_navigation_allowed());
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::DirectMessage));
    ui.close_dialog(&app);
    assert!(ui.notification_navigation_allowed());
    ui.open_notification(&app, &request("$unknown", ThreadScope::Unresolved));
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    assert!(ui.notification_focus_request().is_none());
    assert!(app.render().text().contains("scope is unavailable"));
    assert!(
        !std::iter::from_fn(|| receiver.try_recv().ok())
            .any(|intent| matches!(intent, Intent::FocusEvent { .. }))
    );
}

#[test]
fn a_room_fallback_supersedes_older_focus_in_the_same_room() {
    let (app, ui, mut receiver) = setup();
    ui.open_notification(&app, &request("$old", ThreadScope::Main));
    let (view, event, old) = std::iter::from_fn(|| receiver.try_recv().ok())
        .find_map(|intent| {
            match intent {
                Intent::FocusEvent { view, event, request } => Some((view, event, request)),
                _ => None,
            }
        })
        .unwrap();
    ui.open_notification(&app, &request("$unknown-scope", ThreadScope::Unresolved));
    assert!(ui.notification_focus_request().is_none());
    assert!(
        std::iter::from_fn(|| receiver.try_recv().ok()).any(
            |intent| matches!(intent, Intent::View(view) if view.room == "!design:example.org")
        )
    );
    ui.event_focused(&app, view, event, old, Ok(()));
    assert!(ui.notification_focus_request().is_none());
    assert!(ui.model.borrow().selected_message.is_none());
}
