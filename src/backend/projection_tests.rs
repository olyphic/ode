//! Observable projection lifecycle: absence of idle work, explicit timers, and mailbox retry.
use std::sync::atomic::Ordering;

use opentui::testing::TestApp;

use super::*;

async fn wait_for(app: &TestApp, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            app.advance(Duration::ZERO);
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("projection did not reach the observable condition");
}

#[tokio::test]
async fn unchanged_store_has_no_periodic_projection_and_notice_drain_does_not_feed_back() {
    let app = TestApp::new(50, 12);
    let store = Arc::new(crate::store::StateStore::new(crate::tests::mock_store().await));
    let notices = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = notices.clone();
    app.on_message(move |_, event: &BackendEvent| {
        if matches!(event, BackendEvent::Notice(_)) {
            observed.fetch_add(1, Ordering::Relaxed);
        }
    });
    let mut backend = start(store.clone(), crate::tests::mock_settings(), app.proxy().into());
    wait_for(&app, || backend.projection_builds.load(Ordering::Relaxed) == 1).await;
    tokio::time::sleep(Duration::from_millis(650)).await;
    app.advance(Duration::ZERO);
    assert_eq!(backend.projection_builds.load(Ordering::Relaxed), 1);
    store.lock().await.application.draw_error = Some("Synthetic notice".into());
    wait_for(&app, || notices.load(Ordering::Relaxed) == 1).await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    app.advance(Duration::ZERO);
    assert_eq!(backend.projection_builds.load(Ordering::Relaxed), 2);
    backend.shutdown().await;
}

#[tokio::test]
async fn full_ui_mailbox_retries_the_cached_snapshot_without_rebuilding() {
    let app = TestApp::new(50, 12);
    let proxy = app.proxy();
    for _ in 0..opentui::app::PROXY_CAPACITY {
        proxy.send(17u8).unwrap();
    }
    let seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = seen.clone();
    app.on_message(move |_, event: &BackendEvent| {
        if matches!(event, BackendEvent::Snapshot(_)) {
            observed.store(true, Ordering::Relaxed);
        }
    });
    let store = Arc::new(crate::store::StateStore::new(crate::tests::mock_store().await));
    let mut backend = start(store, crate::tests::mock_settings(), proxy.into());
    tokio::time::timeout(Duration::from_secs(5), async {
        while backend.projection_builds.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(65)).await;
    assert_eq!(backend.projection_builds.load(Ordering::Relaxed), 1);
    assert!(!seen.load(Ordering::Relaxed));
    wait_for(&app, || seen.load(Ordering::Relaxed)).await;
    assert_eq!(backend.projection_builds.load(Ordering::Relaxed), 1);
    backend.shutdown().await;
}

#[tokio::test]
async fn typing_expires_without_another_store_write_or_a_polling_interval() {
    let app = TestApp::new(50, 12);
    let mut program = crate::tests::mock_store().await;
    program
        .application
        .rooms
        .get_mut(&*crate::tests::TEST_ROOM1_ID)
        .unwrap()
        .users_typing = Some((Instant::now() - Duration::from_millis(7500), vec![
        crate::tests::TEST_USER2.clone(),
    ]));
    let store = Arc::new(crate::store::StateStore::new(program));
    let latest = Arc::new(std::sync::Mutex::new(None::<Snapshot>));
    let observed = latest.clone();
    app.on_message(move |_, event: &BackendEvent| {
        if let BackendEvent::Snapshot(snapshot) = event {
            *observed.lock().unwrap() = Some(snapshot.clone());
        }
    });
    let mut backend = start(store, crate::tests::mock_settings(), app.proxy().into());
    backend
        .tx
        .send(Intent::View(ViewKey {
            room: crate::tests::TEST_ROOM1_ID.to_string(),
            thread: None,
        }))
        .unwrap();
    wait_for(&app, || {
        latest
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|snapshot| !snapshot.typing.is_empty())
    })
    .await;
    wait_for(&app, || {
        latest
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|snapshot| snapshot.typing.is_empty())
    })
    .await;
    let built = backend.projection_builds.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(backend.projection_builds.load(Ordering::Relaxed), built);
    backend.shutdown().await;
}

fn prepared_cached(
    store: &ProgramStore,
    view: Option<ViewKey>,
    limit: usize,
    cache: &mut ProjectionCache,
) -> Snapshot {
    let mut rich = PreparedRich::default();
    let draft = snapshot_cached(store, view, limit, cache, &mut rich);
    rich.finish(draft, &mut super::super::formatted::Cache::default())
}

#[tokio::test]
async fn member_cache_refreshes_name_avatar_and_membership_changes() {
    let mut store = crate::tests::mock_store().await;
    let view = Some(ViewKey {
        room: crate::tests::TEST_ROOM1_ID.to_string(),
        thread: None,
    });
    let mut cache = ProjectionCache::default();
    let first = prepared_cached(&store, view.clone(), PAGE_SIZE, &mut cache);
    assert_eq!(first, prepared_cached(&store, view.clone(), PAGE_SIZE, &mut cache));
    let info = store.application.rooms.get_mut(&*crate::tests::TEST_ROOM1_ID).unwrap();
    let user = info.memberships.keys().next().unwrap().clone();
    let member = info.memberships.get_mut(&user).unwrap();
    member.display_name = Some("New member name".into());
    member.avatar_url = Some("mxc://example.org/new-avatar".into());
    member.membership = MembershipState::Join;
    let updated = prepared_cached(&store, view.clone(), PAGE_SIZE, &mut cache);
    assert!(updated.member_suggestions.iter().any(|member| {
        member.user_id == user.as_str() &&
            member.display_name == "New member name" &&
            member.avatar_url.as_deref() == Some("mxc://example.org/new-avatar")
    }));
    store
        .application
        .rooms
        .get_mut(&*crate::tests::TEST_ROOM1_ID)
        .unwrap()
        .memberships
        .get_mut(&user)
        .unwrap()
        .membership = MembershipState::Leave;
    assert!(
        !prepared_cached(&store, view, PAGE_SIZE, &mut cache)
            .member_suggestions
            .iter()
            .any(|member| member.user_id == user.as_str())
    );
}

#[tokio::test]
async fn historical_snapshots_use_retained_window_and_pending_older_keeps_latest_view_size() {
    let mut program = crate::tests::mock_store().await;
    let room = crate::tests::TEST_ROOM1_ID.clone();
    let view = ViewKey { room: room.to_string(), thread: None };
    let retained = program.application.rooms[&room].get_thread(None).unwrap().len();
    program.application.rooms.get_mut(&room).unwrap().history_is_historical = true;
    program.application.rooms.get_mut(&room).unwrap().history_has_newer = true;
    let historical = snapshot(&program, Some(view.clone()), 2);
    assert_eq!(historical.messages.len(), retained);
    assert!(historical.history_is_historical && historical.history_has_newer);
    program.application.rooms.get_mut(&room).unwrap().history_is_historical = false;
    program.application.rooms.get_mut(&room).unwrap().history_has_newer = false;
    let before = snapshot(&program, Some(view.clone()), PAGE_SIZE);
    let cap = program.application.history_window_limit();
    let store = Arc::new(crate::store::StateStore::new(program));
    let selection = Mutex::new(Selection { view: Some(view.clone()), limit: PAGE_SIZE });
    for _ in 0..cap / PAGE_SIZE + 3 {
        older_history_view(&store, &selection, &view).await.unwrap();
    }
    assert_eq!(selection.lock().await.limit, PAGE_SIZE);
    assert_eq!(snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE), before);
    move_history_view(&store, &selection, &view, true).await.unwrap();
    assert_eq!(selection.lock().await.limit, PAGE_SIZE);
}

#[tokio::test]
async fn historical_focus_does_not_mark_the_absent_live_tail_read_and_latest_resumes_receipts() {
    let mut program = crate::tests::mock_store().await;
    let room = crate::tests::TEST_ROOM1_ID.clone();
    let view = ViewKey { room: room.to_string(), thread: None };
    let settings = program.application.settings.clone();
    let (receipts, mut rx) = crate::worker::receipt_delivery::channel();
    program.application.worker.receipts = receipts;
    program.application.focused = true;
    program.application.select_history_view(room.clone(), None);
    let info = program.application.rooms.get_mut(&room).unwrap();
    let order = info
        .get_thread(None)
        .unwrap()
        .values()
        .filter_map(|message| message.event.event_id().map(ToOwned::to_owned))
        .collect();
    info.append_timeline_order(order);
    let observation = ReadObservation {
        target: snapshot(&program, Some(view.clone()), PAGE_SIZE).read_target.unwrap(),
        sequence: 1,
    };
    let info = program.application.rooms.get_mut(&room).unwrap();
    info.history_is_historical = true;
    info.user_receipts.clear();
    info.event_receipts.clear();
    let store = Arc::new(crate::store::StateStore::new(program));
    assert_eq!(mark_read(&store, &settings, &observation).await, ReadOutcome::Stale);
    {
        let locked = store.lock().await;
        assert!(locked.application.draw_curr.is_some());
        let info = &locked.application.rooms[&room];
        assert!(info.draw_last.is_some());
        assert!(
            info.user_receipts.is_empty(),
            "historical data cannot advance a local live-tail receipt"
        );
    }
    assert!(
        rx.try_next().is_none(),
        "historical focus cannot enqueue an automatic server read receipt"
    );
    store
        .lock()
        .await
        .application
        .rooms
        .get_mut(&room)
        .unwrap()
        .history_is_historical = false;
    assert_eq!(mark_read(&store, &settings, &observation).await, ReadOutcome::Accepted);
    let (receipt_room, _, _, _) = rx
        .try_next()
        .expect("returning to the live view resumes automatic read receipts")
        .update;
    assert_eq!(receipt_room, room);
    assert!(!store.lock().await.application.rooms[&room].user_receipts.is_empty());
}
