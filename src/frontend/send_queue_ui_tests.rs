use opentui::testing::TestApp;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::*;

fn failed() -> MessageItem {
    MessageItem {
        body: "[Video: mira-meeting.mov]".into(),
        sender: "You".into(),
        sender_id: "@you:example.org".into(),
        time: "13:33".into(),
        own: true,
        pending: true,
        send_queue: Some(SendQueueItem {
            transaction_id: "queued-video".into(),
            error: Some(
                "Maximum upload length is 25165824 bytes, tried to upload 40473229 bytes".into(),
            ),
            recoverable: false,
            upload: None,
        }),
        ..Default::default()
    }
}

fn setup() -> (TestApp, ClientUi, UnboundedReceiver<Intent>, ViewKey) {
    let app = TestApp::with_options(120, 36, appearance::options());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let mut snapshot = super::super::super::demo::snapshot();
    let view = ViewKey {
        room: snapshot
            .rooms
            .iter()
            .find(|room| room.kind == RoomKind::Room)
            .unwrap()
            .id
            .clone(),
        thread: None,
    };
    ui.select_view(&app, view.clone());
    snapshot.view = Some(view.clone());
    snapshot.messages = vec![failed()];
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx, view)
}

fn actions(rx: &mut UnboundedReceiver<Intent>) -> Vec<Intent> {
    let mut actions = vec![];
    while let Ok(intent) = rx.try_recv() {
        if matches!(
            intent,
            Intent::RetryQueued { .. } | Intent::CancelQueued { .. } | Intent::Send { .. }
        ) {
            actions.push(intent);
        }
    }
    actions
}

#[test]
fn failed_local_media_is_labelled_failed_and_keyboard_retry_is_explicit_and_deduplicated() {
    let (app, ui, mut rx, view) = setup();
    let text = app.render().text();
    assert!(text.contains("13:33 · failed"));
    assert!(!text.contains("sending…"));
    assert!(text.contains("Maximum upload length"));
    app.type_text("Preserve this draft");
    app.press("ctrl+k");
    assert!(!ui.status.text().contains("r retry · x cancel send"));
    assert!(app.render().text().contains("Retry send"));
    assert!(app.render().text().contains("Cancel send"));
    app.press("r");
    app.press("r");
    let requests = actions(&mut rx);
    assert_eq!(requests.len(), 1);
    assert!(
        matches!(&requests[0], Intent::RetryQueued { transaction_id, .. } if transaction_id == "queued-video")
    );
    ui.receive(&app, BackendEvent::QueueActionFinished {
        view: view.clone(),
        transaction_id: "queued-video".into(),
        action: QueueAction::Retry,
        result: Ok(()),
    });
    assert!(
        app.render().text().contains("failed"),
        "a retry acknowledgement does not overwrite an already observed failure"
    );
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(view);
    snapshot.messages[0].send_queue.as_mut().unwrap().error = None;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(app.render().text().contains("queued…"));
    assert_eq!(ui.composer.text(), "Preserve this draft");
    assert!(
        ui.focused_message_target(&app).is_some(),
        "sending item remains inspectable after retry"
    );
    app.press("escape");
    assert!(ui.composer.is_focused());
}

#[test]
fn cancel_shortcut_removes_the_failed_local_item_only_after_backend_success() {
    let (app, ui, mut rx, view) = setup();
    app.type_text("Another unsent draft");
    app.press("ctrl+k");
    app.press("x");
    assert_eq!(ui.model.borrow().snapshot.messages.len(), 1);
    assert!(
        matches!(&actions(&mut rx)[0], Intent::CancelQueued { transaction_id, .. } if transaction_id == "queued-video")
    );
    ui.receive(&app, BackendEvent::QueueActionFinished {
        view: view.clone(),
        transaction_id: "queued-video".into(),
        action: QueueAction::Cancel,
        result: Err("Could not cancel this queued send.".into()),
    });
    assert_eq!(ui.model.borrow().snapshot.messages.len(), 1);
    assert!(ui.status.text().contains("Could not cancel"));
    app.press("x");
    assert_eq!(actions(&mut rx).len(), 1);
    ui.receive(&app, BackendEvent::QueueActionFinished {
        view,
        transaction_id: "queued-video".into(),
        action: QueueAction::Cancel,
        result: Ok(()),
    });
    assert!(ui.model.borrow().snapshot.messages.is_empty());
    assert_eq!(ui.composer.text(), "Another unsent draft");
    assert!(ui.composer.is_focused());
}

#[test]
fn failed_message_menu_and_palette_offer_queue_actions_without_server_message_actions() {
    let (app, ui, mut rx, _) = setup();
    let available = message_interaction::actions(&failed());
    assert_eq!(available, [
        message_interaction::Action::RetryQueued,
        message_interaction::Action::CancelQueued,
        message_interaction::Action::Copy,
        message_interaction::Action::Inspect
    ]);
    app.press("ctrl+k");
    app.press("enter");
    assert!(app.render().text().contains("Retry send"));
    app.press("down");
    app.press("enter");
    assert!(matches!(&actions(&mut rx)[0], Intent::CancelQueued { .. }));
    assert!(ui.model.borrow().dialog.is_none());
    ui.model.borrow_mut().pending_queue_actions.clear();
    app.press("ctrl+shift+p");
    app.type_text("Retry send");
    assert!(app.render().text().contains("Retry send"));
    app.press("enter");
    assert!(matches!(&actions(&mut rx)[0], Intent::RetryQueued { .. }));
}

#[test]
fn local_targets_survive_history_insertions_and_cannot_resolve_to_an_event_or_another_transaction()
{
    let view = ViewKey { room: "!room:example.org".into(), thread: None };
    let target = message_interaction::Target::new(&view, &failed()).unwrap();
    let mut other = failed();
    other.send_queue.as_mut().unwrap().transaction_id = "different".into();
    let event = MessageItem {
        id: Some("queued-video".into()),
        ..Default::default()
    };
    assert!(target.resolve(Some(&view), &[other.clone(), event.clone()]).is_none());
    assert_eq!(target.resolve(Some(&view), &[other, event, failed()]).unwrap().0, 2);
    let mut sending = failed();
    sending.send_queue.as_mut().unwrap().error = None;
    assert!(message_interaction::navigable(&sending), "pending items support inspect and copy");
    assert_eq!(message_interaction::actions(&sending), [
        message_interaction::Action::Copy,
        message_interaction::Action::Inspect
    ]);
}

#[test]
fn upload_bytes_and_lifecycle_update_only_the_matching_attachment_and_preserve_the_draft() {
    use crate::base::UploadProgress;
    let (app, ui, mut rx, view) = setup();
    app.type_text("Keep my upload draft");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(view);
    let queue = snapshot.messages[0].send_queue.as_mut().unwrap();
    queue.error = None;
    queue.upload = Some(UploadProgress { current: 0, total: 10 << 20, finished: false });
    let mut next = snapshot.messages[0].clone();
    next.time = "13:35".into();
    next.body = "[Video: second.mov]".into();
    let next_queue = next.send_queue.as_mut().unwrap();
    next_queue.transaction_id = "next-upload".into();
    next_queue.upload = None;
    snapshot.messages.push(next);
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    let text = app.render().text();
    assert!(text.contains("13:33 · uploading 0%"));
    assert!(text.contains("0.0 / 10.0 MiB"));
    assert!(text.contains("13:35 · queued…"));
    snapshot.messages[0]
        .send_queue
        .as_mut()
        .unwrap()
        .upload
        .as_mut()
        .unwrap()
        .current = 4 << 20;
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    let text = app.render().text();
    assert!(text.contains("13:33 · uploading 40%"));
    assert!(text.contains("4.0 / 10.0 MiB"));
    assert!(text.contains("13:35 · queued…"));
    snapshot.messages[0]
        .send_queue
        .as_mut()
        .unwrap()
        .upload
        .as_mut()
        .unwrap()
        .current = 10 << 20;
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    let text = app.render().text();
    assert!(text.contains("13:33 · waiting for server…"));
    assert!(text.contains("10.0 / 10.0 MiB"));
    snapshot.messages[0]
        .send_queue
        .as_mut()
        .unwrap()
        .upload
        .as_mut()
        .unwrap()
        .finished = true;
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    let text = app.render().text();
    assert!(text.contains("13:33 · sending…"));
    assert!(!text.contains("10.0 / 10.0 MiB"));
    snapshot.messages[0].id = Some("$sent-upload".into());
    snapshot.messages[0].pending = false;
    snapshot.messages[0].send_queue = None;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    let text = app.render().text();
    assert!(!text.contains("uploading") && !text.contains("sending…"));
    assert!(text.contains("13:35 · queued…"));
    assert_eq!(ui.composer.text(), "Keep my upload draft");
    assert!(actions(&mut rx).is_empty());
}

#[test]
fn failed_upload_hides_stale_progress_and_unknown_lengths_never_invent_a_percentage() {
    use crate::base::UploadProgress;
    let (app, ui, _, _) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].send_queue.as_mut().unwrap().upload =
        Some(UploadProgress { current: 4 << 20, total: 10 << 20, finished: false });
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    let text = app.render().text();
    assert!(text.contains("13:33 · failed"));
    assert!(!text.contains("uploading") && !text.contains("4.0 / 10.0 MiB"));
    let queue = snapshot.messages[0].send_queue.as_mut().unwrap();
    queue.error = None;
    queue.upload.as_mut().unwrap().total = 0;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    let text = app.render().text();
    assert!(text.contains("13:33 · uploading…"));
    assert!(text.contains("4 MiB uploaded"));
    assert!(!text.contains('%'));
}
