//! Real native widgets exercise bounded retry ownership and immutable observations.
use std::time::Duration;

use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!observations:example.org";

fn target(event: &str) -> ReadTarget {
    ReadTarget {
        view: ViewKey { room: ROOM.into(), thread: None },
        local_event: event.into(),
        remote_event: Some(event.into()),
    }
}

fn show(ui: &ClientUi, app: &App, boundary: ReadTarget) {
    ui.receive(
        app,
        BackendEvent::Snapshot(Snapshot {
            view: Some(boundary.view.clone()),
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Observations".into(),
                ..Default::default()
            }],
            messages: vec![MessageItem {
                id: Some(boundary.local_event.clone()),
                body: "Visible message".into(),
                sender_id: "@other:example.org".into(),
                ..Default::default()
            }],
            read_target: Some(boundary),
            ..Default::default()
        }),
    );
}

fn setup(tx: IntentSender, boundary: ReadTarget) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(100, 35, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx), false);
    ui.select_view(&app, boundary.view.clone());
    show(&ui, &app, boundary);
    app.render();
    ui.composer.set_text("Keep my draft");
    (app, ui)
}

#[tokio::test]
async fn ten_thousand_rejected_reads_keep_one_timer_and_retry_the_original_sequence() {
    let (tx, mut rx) = super::super::command_queue::channel();
    for index in 0..super::super::command_queue::CAPACITY {
        tx.send(Intent::Read(ReadObservation {
            target: target(&format!("$filler-{index}")),
            sequence: 0,
        }))
        .unwrap();
    }
    let (app, ui) = setup(tx, target("$seen"));
    let original = ui.read_admission.borrow().observation.clone().unwrap();
    for _ in 0..10_000 {
        ui.mark_read(&app);
    }
    assert_eq!(ui.read_admission.borrow().attempts, 1);
    assert!(ui.read_admission.borrow().timer.is_some());
    app.advance(Duration::from_millis(250));
    assert_eq!(ui.read_admission.borrow().attempts, 2);
    assert_eq!(ui.read_admission.borrow().observation.as_ref(), Some(&original));
    while !matches!(rx.recv().await, Some(Intent::Read(_))) {}
    app.advance(Duration::from_millis(250));
    assert_eq!(ui.read_admission.borrow().attempts, 3);
    assert!(ui.read_admission.borrow().timer.is_none());
    let admitted = loop {
        if let Some(Intent::Read(observed)) = rx.recv().await &&
            observed.target == original.target
        {
            break observed;
        }
    };
    assert_eq!(admitted, original, "retry cannot mint a newer admission watermark");
    ui.receive(&app, BackendEvent::ReadFinished {
        observation: admitted,
        outcome: ReadOutcome::Accepted,
    });
    let attempts = ui.read_admission.borrow().attempts;
    app.advance(Duration::from_secs(2));
    assert_eq!(ui.read_admission.borrow().attempts, attempts, "accepted reads do not poll");
    assert_eq!(ui.composer.text(), "Keep my draft");
    ui.release_videos(&app);
}

#[test]
fn stale_outcomes_cannot_rearm_an_old_target_or_bypass_a_sequence_floor() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.into(), target("$first"));
    let first = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, first.clone(), ReadOutcome::Full);
    assert!(ui.read_admission.borrow().timer.is_some());
    show(&ui, &app, target("$second"));
    let second = ui.read_admission.borrow().observation.clone().unwrap();
    assert!(second.sequence > first.sequence);
    assert_eq!(second.target.local_event, "$second");
    ui.read_finished(&app, first, ReadOutcome::Full);
    assert!(ui.read_admission.borrow().timer.is_none());
    ui.read_finished(&app, second.clone(), ReadOutcome::Stale);
    let attempts = ui.read_admission.borrow().attempts;
    for _ in 0..20 {
        show(&ui, &app, target("$second"));
        app.advance(Duration::from_millis(250));
    }
    assert_eq!(ui.read_admission.borrow().attempts, attempts);
    assert_eq!(ui.read_admission.borrow().observation.as_ref(), Some(&second));
    ui.model.borrow_mut().focused = false;
    ui.mark_read(&app);
    ui.model.borrow_mut().focused = true;
    ui.mark_read(&app);
    assert!(ui.read_admission.borrow().observation.as_ref().unwrap().sequence > second.sequence);
    ui.release_videos(&app);
}

#[test]
fn obstructed_and_closed_receipt_owners_stop_retrying_and_shutdown_cancels_the_timer() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.into(), target("$seen"));
    let current = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, current.clone(), ReadOutcome::Full);
    ui.open_dialog(&app, Dialog::Help);
    assert!(ui.read_admission.borrow().timer.is_none());
    assert!(ui.read_admission.borrow().observation.is_none());
    ui.read_finished(&app, current, ReadOutcome::Full);
    assert!(ui.read_admission.borrow().timer.is_none());
    ui.close_dialog(&app);
    app.advance(Duration::ZERO);
    let current = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, current, ReadOutcome::Closed);
    let attempts = ui.read_admission.borrow().attempts;
    show(&ui, &app, target("$newer"));
    app.advance(Duration::from_secs(1));
    assert_eq!(ui.read_admission.borrow().attempts, attempts);
    assert!(ui.read_admission.borrow().closed);
    ui.release_videos(&app);

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.into(), target("$cleanup"));
    let current = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, current, ReadOutcome::Full);
    assert!(ui.read_admission.borrow().timer.is_some());
    let weak = ui.read_admission.borrow().callback_liveness.clone().unwrap();
    assert!(weak.upgrade().is_some(), "pending retry owns its callback token");
    ui.release_videos(&app);
    assert!(ui.read_admission.borrow().timer.is_none());
    assert!(
        weak.upgrade().is_none(),
        "shutdown must destroy the retry callback and its UI capture"
    );
    drop(ui);
    drop(app);
}

#[test]
fn searching_and_previewing_do_not_mark_read_but_explicit_jumps_restore_normal_eligibility() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.into(), target("$seen"));
    let first = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, first, ReadOutcome::Full);
    ui.open_search(&app);
    app.type_text("Visible");
    app.render();
    assert!(ui.search_browsing());
    ui.mark_read(&app);
    assert!(ui.read_admission.borrow().observation.is_none());
    assert!(ui.read_admission.borrow().timer.is_none());
    app.press("down");
    app.render();
    ui.mark_read(&app);
    assert!(
        ui.read_admission.borrow().observation.is_none(),
        "selecting a preview is not reading the timeline"
    );
    app.press("enter");
    app.render();
    assert!(!ui.search_browsing());
    assert!(ui.search.is_visible(), "wide search results remain available after jumping");
    ui.mark_read(&app);
    assert_eq!(
        ui.read_admission
            .borrow()
            .observation
            .as_ref()
            .map(|observation| &observation.target),
        Some(&target("$seen"))
    );
    assert_eq!(ui.composer.text(), "Keep my draft");
    app.press("ctrl+f");
    assert!(ui.search_browsing());
    assert!(ui.read_admission.borrow().observation.is_none());
}

#[test]
fn closing_search_or_a_modal_reobserves_without_waiting_for_an_unrelated_event() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.into(), target("$seen"));
    let first = ui.read_admission.borrow().observation.clone().unwrap();
    ui.read_finished(&app, first.clone(), ReadOutcome::Full);
    ui.open_search(&app);
    assert!(ui.read_admission.borrow().timer.is_none());
    assert!(ui.read_admission.borrow().observation.is_none());
    app.press("escape");
    let after_search = ui.read_admission.borrow().observation.clone().unwrap();
    assert!(after_search.sequence > first.sequence);
    assert_eq!(after_search.target, first.target);
    ui.open_dialog(&app, Dialog::Help);
    ui.close_dialog(&app);
    app.advance(Duration::ZERO);
    let after_modal = ui.read_admission.borrow().observation.clone().unwrap();
    assert!(after_modal.sequence > after_search.sequence);

    // A pending recovery prompt becomes the next obstruction before re-observation.
    ui.open_dialog(&app, Dialog::Help);
    {
        let mut model = ui.model.borrow_mut();
        model.recovery_prompt_enabled = true;
        model.recovery_prompted = false;
        model.recovery_status = RecoveryStatus::Needed;
    }
    let attempts = ui.read_admission.borrow().attempts;
    ui.close_dialog(&app);
    app.advance(Duration::ZERO);
    assert!(ui.model.borrow().dialog == Some(Dialog::Recovery));
    assert!(ui.read_admission.borrow().observation.is_none());
    assert_eq!(ui.read_admission.borrow().attempts, attempts);
    assert_eq!(ui.composer.text(), "Keep my draft");
    ui.release_videos(&app);
}

#[test]
fn rebuilt_ui_uses_a_newer_sequence_with_the_same_surviving_admission_sender() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (app, ui) = setup(tx.clone().into(), target("$before-accounts"));
    let first = ui.read_admission.borrow().observation.clone().unwrap();
    ui.release_videos(&app);
    drop(ui);
    drop(app);
    let (app, ui) = setup(tx.into(), target("$after-accounts"));
    let second = ui.read_admission.borrow().observation.clone().unwrap();
    assert!(second.sequence > first.sequence, "Accounts -> Back must not restart receipt ordering");
    ui.release_videos(&app);
}
