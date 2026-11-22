//! Observation boundaries, overload side effects, and scoped local receipts.
use matrix_sdk::ruma::event_id;
use matrix_sdk::ruma::events::room::message::RoomMessageEvent;

use super::*;
use crate::tests::{TEST_ROOM1_ID, TEST_USER1, TEST_USER2};
use crate::worker::receipt_delivery::{ReceiptReceiver, channel};

fn add(program: &mut ProgramStore, id: &str, own: bool, thread: Option<&str>) {
    let mut value = serde_json::json!({
        "type":"m.room.message", "room_id":TEST_ROOM1_ID.as_str(),
        "event_id":id,"sender":if own { TEST_USER1.as_str() } else { TEST_USER2.as_str() },
        "origin_server_ts":1, "content":{"msgtype":"m.text","body":id}
    });
    if let Some(root) = thread {
        value["content"]["m.relates_to"] = serde_json::json!({
            "rel_type":"m.thread", "event_id":root, "is_falling_back":true
        });
    }
    let event: RoomMessageEvent = serde_json::from_value(value).unwrap();
    let info = program.application.rooms.entry(TEST_ROOM1_ID.clone()).or_default();
    info.append_timeline_order(vec![id.try_into().unwrap()]);
    info.insert_message(event, &program.application.settings);
}

async fn fixture() -> (ProgramStore, ReceiptReceiver) {
    let mut program = crate::tests::mock_store().await;
    program.application.settings.user_id = TEST_USER1.clone();
    let (sender, receiver) = channel();
    program.application.worker.receipts = sender;
    program
        .application
        .rooms
        .insert(TEST_ROOM1_ID.clone(), crate::base::RoomInfo::default());
    program.application.focused = true;
    (program, receiver)
}

fn view(thread: Option<&str>) -> ViewKey {
    ViewKey {
        room: TEST_ROOM1_ID.to_string(),
        thread: thread.map(ToOwned::to_owned),
    }
}

fn observation(program: &ProgramStore, thread: Option<&str>, sequence: u64) -> ReadObservation {
    ReadObservation {
        target: snapshot(program, Some(view(thread)), PAGE_SIZE).read_target.unwrap(),
        sequence,
    }
}

#[tokio::test]
async fn delayed_observation_keeps_its_visible_boundary_and_newer_room_notifications() {
    let (mut program, mut receiver) = fixture().await;
    add(&mut program, "$seen", false, None);
    let seen = observation(&program, None, 1);
    add(&mut program, "$unseen", false, None);
    program.application.open_notifications.insert(TEST_ROOM1_ID.clone(), vec![
        crate::notifications::NotificationHandle::synthetic(Some(event_id!("$unseen").to_owned())),
    ]);
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Accepted);
    let request = receiver.try_next().unwrap();
    assert_eq!(request.update.3, event_id!("$seen"));
    let locked = store.lock().await;
    let info = &locked.application.rooms[&*TEST_ROOM1_ID];
    assert_eq!(info.user_receipts[&ReceiptThread::Main][&*TEST_USER1], event_id!("$seen"));
    assert!(locked.application.open_notifications.contains_key(&*TEST_ROOM1_ID));
}

#[tokio::test]
async fn a_new_notification_arriving_before_projection_is_not_dismissed_by_an_older_read() {
    use crate::notifications::NotificationHandle;
    let (mut program, _receiver) = fixture().await;
    add(&mut program, "$seen", false, None);
    let seen = observation(&program, None, 1);
    program.application.open_notifications.insert(TEST_ROOM1_ID.clone(), vec![
        NotificationHandle::synthetic(Some(event_id!("$seen").to_owned())),
        NotificationHandle::synthetic(Some(event_id!("$not-projected-yet").to_owned())),
        NotificationHandle::synthetic(None),
    ]);
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Accepted);
    {
        let locked = store.lock().await;
        let handles = &locked.application.open_notifications[&*TEST_ROOM1_ID];
        assert_eq!(handles.len(), 2);
        assert_eq!(handles[0].event_id(), Some(event_id!("$not-projected-yet")));
        assert_eq!(handles[1].event_id(), None);
    }
    let later = {
        let mut locked = store.lock().await;
        add(&mut locked, "$not-projected-yet", false, None);
        observation(&locked, None, 2)
    };
    assert_eq!(mark_read(&store, &settings, &later).await, ReadOutcome::Accepted);
    let locked = store.lock().await;
    let handles = &locked.application.open_notifications[&*TEST_ROOM1_ID];
    assert_eq!(handles.len(), 1, "unknown identities remain until they can be safely scoped");
    assert_eq!(handles[0].event_id(), None);
}

#[tokio::test]
async fn rejected_full_and_closed_observations_leave_markers_and_notifications_untouched() {
    let (mut program, receiver) = fixture().await;
    add(&mut program, "$seen", false, None);
    let seen = observation(&program, None, 1);
    program
        .application
        .open_notifications
        .insert(TEST_ROOM1_ID.clone(), vec![]);
    let settings = program.application.settings.clone();
    for index in 0..256 {
        program
            .application
            .worker
            .send_receipt(
                format!("!busy-{index}:example.org").try_into().unwrap(),
                ReceiptThread::Main,
                format!("$busy-{index}").try_into().unwrap(),
                &settings,
                index + 2,
            )
            .unwrap();
    }
    let before = program.application.rooms[&*TEST_ROOM1_ID].user_receipts.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Full);
    {
        let locked = store.lock().await;
        assert_eq!(locked.application.rooms[&*TEST_ROOM1_ID].user_receipts, before);
        assert!(locked.application.open_notifications.contains_key(&*TEST_ROOM1_ID));
    }
    drop(receiver);
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Closed);
    let locked = store.lock().await;
    assert_eq!(locked.application.rooms[&*TEST_ROOM1_ID].user_receipts, before);
    assert!(locked.application.open_notifications.contains_key(&*TEST_ROOM1_ID));
}

#[tokio::test]
async fn unknown_cross_scope_and_backwards_observations_are_stale_without_receipts() {
    let (mut program, mut receiver) = fixture().await;
    add(&mut program, "$earlier", false, None);
    let earlier = observation(&program, None, 1);
    add(&mut program, "$later", false, None);
    add(&mut program, "$thread-reply", false, Some("$earlier"));
    program.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap().set_receipt(
        ReceiptThread::Main,
        TEST_USER1.clone(),
        event_id!("$later").to_owned(),
    );
    let settings = program.application.settings.clone();
    let mut unknown = earlier.clone();
    unknown.target.local_event = "$evicted".into();
    let mut wrong_scope = earlier.clone();
    wrong_scope.target.local_event = "$thread-reply".into();
    wrong_scope.target.remote_event = Some("$thread-reply".into());
    let store = Arc::new(crate::store::StateStore::new(program));
    for rejected in [earlier, unknown, wrong_scope] {
        assert_eq!(mark_read(&store, &settings, &rejected).await, ReadOutcome::Stale);
    }
    assert!(receiver.try_next().is_none());
}

#[tokio::test]
async fn own_only_projection_updates_locally_without_sending_an_own_event_receipt() {
    let (mut program, mut receiver) = fixture().await;
    add(&mut program, "$own", true, None);
    let seen = observation(&program, None, 1);
    assert_eq!(seen.target.local_event, "$own");
    assert_eq!(seen.target.remote_event, None);
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Accepted);
    assert!(receiver.try_next().is_none());
    assert_eq!(
        store.lock().await.application.rooms[&*TEST_ROOM1_ID].user_receipts[&ReceiptThread::Main]
            [&*TEST_USER1],
        event_id!("$own")
    );
}

#[tokio::test]
async fn thread_observation_does_not_dismiss_whole_room_notifications() {
    let (mut program, mut receiver) = fixture().await;
    add(&mut program, "$root", false, None);
    let empty_thread = snapshot(&program, Some(view(Some("$root"))), PAGE_SIZE);
    assert_eq!(empty_thread.messages.len(), 1);
    assert!(empty_thread.read_target.is_none(), "the inserted root is not a thread receipt target");
    add(&mut program, "$reply", false, Some("$root"));
    program
        .application
        .open_notifications
        .insert(TEST_ROOM1_ID.clone(), vec![]);
    let seen = observation(&program, Some("$root"), 1);
    assert_eq!(seen.target.remote_event.as_deref(), Some("$reply"));
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &seen).await, ReadOutcome::Accepted);
    let request = receiver.try_next().unwrap();
    assert_eq!(request.update.1, ReceiptThread::Thread(event_id!("$root").to_owned()));
    assert!(
        store
            .lock()
            .await
            .application
            .open_notifications
            .contains_key(&*TEST_ROOM1_ID)
    );
}

#[tokio::test]
async fn read_targets_follow_the_rendered_slice_and_snapshot_comparison() {
    let (mut program, _receiver) = fixture().await;
    add(&mut program, "$peer", false, None);
    add(&mut program, "$own-tail", true, None);
    let small = snapshot(&program, Some(view(None)), 1);
    assert_eq!(small.messages.len(), 1);
    assert_eq!(small.read_target.as_ref().unwrap().remote_event, None);
    let mut changed = small.clone();
    changed.read_target.as_mut().unwrap().local_event = "$other-boundary".into();
    assert_ne!(small, changed);
    program
        .application
        .rooms
        .get_mut(&*TEST_ROOM1_ID)
        .unwrap()
        .history_is_historical = true;
    assert!(snapshot(&program, Some(view(None)), 1).read_target.is_none());
}

#[tokio::test]
async fn a_delayed_read_cannot_steal_notification_focus_from_a_selected_empty_or_populated_room() {
    for (empty, hydrated) in [(false, true), (true, true), (true, false)] {
        let (mut program, mut receiver) = fixture().await;
        add(&mut program, "$seen-in-a", false, None);
        let seen_a = observation(&program, None, 1);
        let room_b: OwnedRoomId = "!selected-b:example.org".try_into().unwrap();
        let view_b = ViewKey { room: room_b.to_string(), thread: None };
        let mut info_b = crate::base::RoomInfo::default();
        if !empty {
            info_b.append_timeline_order(vec![event_id!("$visible-in-b").to_owned()]);
            info_b.insert_message(
                serde_json::from_value(serde_json::json!({
                    "type":"m.room.message","room_id":room_b,"event_id":"$visible-in-b",
                    "sender":TEST_USER2.as_str(),"origin_server_ts":1,
                    "content":{"msgtype":"m.text","body":"Room B"}
                }))
                .unwrap(),
                &program.application.settings,
            );
        }
        if hydrated {
            program.application.rooms.insert(room_b.clone(), info_b);
        } else {
            assert!(!program.application.rooms.contains_key(&room_b));
        }
        let settings = program.application.settings.clone();
        let store = Arc::new(crate::store::StateStore::new(program));
        let selection = Mutex::new(Selection::default());
        select_history_view(&store, &selection, &view(None)).await.unwrap();
        let old_a_marker = store.lock().await.application.rooms[&*TEST_ROOM1_ID].draw_last;
        select_history_view(&store, &selection, &view_b).await.unwrap();
        let selected_marker = {
            let locked = store.lock().await;
            assert_eq!(
                snapshot(&locked, Some(view_b.clone()), PAGE_SIZE).read_target.is_none(),
                empty
            );
            let marker = locked.application.draw_curr.expect("selection marks empty rooms too");
            assert_eq!(locked.application.rooms[&room_b].draw_last, Some(marker));
            marker
        };
        assert_eq!(mark_read(&store, &settings, &seen_a).await, ReadOutcome::Accepted);
        assert_eq!(receiver.try_next().unwrap().update.3, event_id!("$seen-in-a"));
        let locked = store.lock().await;
        assert_eq!(locked.application.draw_curr, Some(selected_marker));
        assert_eq!(locked.application.rooms[&room_b].draw_last, Some(selected_marker));
        assert_eq!(locked.application.rooms[&*TEST_ROOM1_ID].draw_last, old_a_marker);
    }
}
