use opentui::testing::TestApp;
use tokio::sync::mpsc;

use super::*;

fn setup() -> (TestApp, ClientUi, mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(110, 36, appearance::options());
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(sender.into()), false);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Connected));
    app.render();
    while receiver.try_recv().is_ok() {}
    (app, ui, receiver)
}

fn next_request(receiver: &mut mpsc::UnboundedReceiver<Intent>) -> (String, u64) {
    while let Ok(intent) = receiver.try_recv() {
        if let Intent::StartDirectMessage { user, request } = intent {
            return (user, request);
        }
    }
    panic!("missing direct message request");
}

#[test]
fn direct_message_is_discoverable_and_validates_before_admission() {
    let (app, ui, mut receiver) = setup();
    assert!(app.render().text().contains("+ New direct message"));
    app.press("ctrl+shift+p");
    app.type_text("New direct message");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::DirectMessage));
    assert!(ui.modal_input.is_focused());
    app.type_text("not a Matrix ID");
    app.press("enter");
    assert!(app.render().text().contains("full Matrix user ID"));
    assert!(
        !std::iter::from_fn(|| receiver.try_recv().ok())
            .any(|intent| matches!(intent, Intent::StartDirectMessage { .. }))
    );
}

#[test]
fn direct_message_failure_retry_duplicate_guard_and_draft_preservation() {
    let (app, ui, mut receiver) = setup();
    let previous = ui.model.borrow().view.clone().unwrap();
    app.type_text("Keep this draft");
    ui.execute_action(&app, Action::DirectMessage);
    app.type_text("@alice:example.org");
    app.press("enter");
    let (user, first) = next_request(&mut receiver);
    assert_eq!(user, "@alice:example.org");
    app.press("enter");
    assert!(
        !std::iter::from_fn(|| receiver.try_recv().ok())
            .any(|intent| matches!(intent, Intent::StartDirectMessage { .. }))
    );
    ui.receive(&app, BackendEvent::DirectMessageOpened {
        request: first,
        result: Err("Try this again".into()),
    });
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::DirectMessage));
    assert_eq!(ui.modal_input.value(), user);
    let painted = app.render().text();
    assert!(painted.contains("Try this again"), "{painted}");
    app.press("enter");
    let (_, second) = next_request(&mut receiver);
    assert_ne!(first, second);
    ui.receive(&app, BackendEvent::DirectMessageOpened {
        request: first,
        result: Ok("!stale:example.org".into()),
    });
    assert_eq!(ui.model.borrow().view, Some(previous.clone()));
    ui.receive(&app, BackendEvent::DirectMessageOpened {
        request: second,
        result: Ok("!direct:example.org".into()),
    });
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!direct:example.org");
    ui.select_view(&app, previous);
    assert_eq!(ui.composer.text(), "Keep this draft");
}

#[test]
fn direct_message_closed_or_replaced_dialog_ignores_late_completion() {
    let (app, ui, mut receiver) = setup();
    let previous = ui.model.borrow().view.clone();
    ui.execute_action(&app, Action::DirectMessage);
    app.type_text("@alice:example.org");
    app.press("enter");
    let (_, request) = next_request(&mut receiver);
    app.press("escape");
    ui.execute_action(&app, Action::DirectMessage);
    ui.receive(&app, BackendEvent::DirectMessageOpened {
        request,
        result: Ok("!late:example.org".into()),
    });
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::DirectMessage));
    assert_eq!(ui.model.borrow().view, previous);
    assert_eq!(ui.modal_input.value(), "");
}

#[test]
fn direct_message_demo_explains_account_requirement_and_remains_retryable() {
    let app = TestApp::with_options(80, 26, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    ui.execute_action(&app, Action::DirectMessage);
    app.type_text("@alice:example.org");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::DirectMessage));
    let painted = app.render().text();
    assert!(painted.contains("Connect a Matrix account"), "{painted}");
    app.press("enter");
    assert!(app.render().text().contains("Connect a Matrix account"));
}
