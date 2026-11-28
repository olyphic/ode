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
    let mut pending = snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE);
    assert!(pending.history.loading);
    pending.history = before.history.clone();
    assert_eq!(pending, before, "pending Older changes lifecycle metadata, not installed contents");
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

struct OneSlotSnapshots(tokio::sync::mpsc::Sender<BackendEvent>);
impl crate::backend::publish::EventSink for OneSlotSnapshots {
    fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
        self.0.try_send(event).map_err(|error| {
            match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => PublishError::Full,
                tokio::sync::mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
            }
        })
    }
    fn bell(&self) -> Result<(), PublishError> {
        Ok(())
    }
}

#[tokio::test]
async fn pending_rich_snapshot_retries_revalidate_edit_redaction_room_and_limit_before_enqueue() {
    use serde_json::json;
    for change in ["edit", "redact", "room", "limit"] {
        let mut program = crate::tests::mock_store().await;
        let settings = program.application.settings.clone();
        let room = crate::tests::TEST_ROOM1_ID.clone();
        program.application.get_room_info(room.clone()).insert_message(
            serde_json::from_value(json!({"type":"m.room.message","room_id":room,"event_id":"$retry-rich","sender":settings.user_id,"origin_server_ts":1,"content":{"msgtype":"m.text","body":"OLD_RETRY_PLAIN_SECRET","format":"org.matrix.custom.html","formatted_body":"Old OLD_RETRY_HTML_SECRET <span data-mx-spoiler>PRIVATE_SPOILER</span>"}})).unwrap(), &settings,
        );
        let store = Arc::new(crate::store::StateStore::new(program));
        let mut changes = store.subscribe();
        changes.borrow_and_update();
        let view = Some(ViewKey { room: room.to_string(), thread: None });
        let selection = Mutex::new(Selection { view: view.clone(), limit: PAGE_SIZE });
        let mut room_cache = ProjectionCache::default();
        let mut rich_cache = super::super::formatted::Cache::default();
        let mut sources = PreparedRich::default();
        let draft = {
            let locked = store.lock().await;
            snapshot_cached(&locked, view.clone(), PAGE_SIZE, &mut room_cache, &mut sources)
        };
        let mut pending = Some(sources.finish(draft, &mut rich_cache));
        let rich = pending
            .as_ref()
            .unwrap()
            .messages
            .iter()
            .find(|message| message.id.as_deref() == Some("$retry-rich"))
            .unwrap()
            .rich_body
            .as_ref()
            .unwrap();
        let weak = Arc::downgrade(rich);
        let original_pointer = Arc::as_ptr(rich);
        let mut previous = pending.clone();
        previous.as_mut().unwrap().typing = "previous published state".into();
        let (sender, mut received) = tokio::sync::mpsc::channel(1);
        sender.try_send(BackendEvent::Notice("held capacity".into())).unwrap();
        let proxy = Publisher::new(OneSlotSnapshots(sender));
        for _ in 0..2 {
            assert!(matches!(
                try_snapshot(
                    &store,
                    &selection,
                    &changes,
                    &proxy,
                    pending.as_ref().unwrap(),
                    PAGE_SIZE,
                    false
                )
                .await,
                SnapshotAttempt::Retry
            ));
            assert_eq!(
                Arc::as_ptr(
                    pending
                        .as_ref()
                        .unwrap()
                        .messages
                        .iter()
                        .find(|message| message.id.as_deref() == Some("$retry-rich"))
                        .unwrap()
                        .rich_body
                        .as_ref()
                        .unwrap()
                ),
                original_pointer,
                "unchanged backpressure reuses the exact parsed snapshot"
            );
        }
        match change {
            "edit" => {
                store.lock().await.application.get_room_info(room.clone()).insert_message(serde_json::from_value(json!({"type":"m.room.message","room_id":room,"event_id":"$edit-retry-rich","sender":settings.user_id,"origin_server_ts":3,"content":{"msgtype":"m.text","body":"* Fresh retry content","m.new_content":{"msgtype":"m.text","body":"Fresh retry content","format":"org.matrix.custom.html","formatted_body":"<b>Fresh retry content</b>"},"m.relates_to":{"rel_type":"m.replace","event_id":"$retry-rich"}}})).unwrap(),&settings);
            },
            "redact" => {
                store.lock().await.application.get_room_info(room.clone()).redact(serde_json::from_value(json!({"type":"m.room.redaction","room_id":room,"event_id":"$redact-retry-rich","sender":settings.user_id,"origin_server_ts":3,"redacts":"$retry-rich","content":{}})).unwrap());
            },
            "room" => {
                selection.lock().await.view = Some(ViewKey {
                    room: "!other-room:example.com".to_owned(),
                    thread: None,
                });
                store.invalidate();
            },
            "limit" => {
                selection.lock().await.limit = 1;
                store.invalidate();
            },
            _ => unreachable!(),
        }
        // Release the only slot AFTER the known write. Force the retry path directly instead
        // of assuming which ready branch wins a timer/watch select in the production loop.
        assert!(matches!(received.recv().await, Some(BackendEvent::Notice(_))));
        assert!(
            matches!(
                try_snapshot(
                    &store,
                    &selection,
                    &changes,
                    &proxy,
                    pending.as_ref().unwrap(),
                    PAGE_SIZE,
                    false
                )
                .await,
                SnapshotAttempt::Stale
            ),
            "{change}"
        );
        assert!(
            received.try_recv().is_err(),
            "the stale snapshot must never enter newly available capacity"
        );
        discard_projection(&mut previous, &mut pending, &mut rich_cache);
        assert!(
            weak.upgrade().is_none(),
            "pending/cache/equality baseline must all release stale rich payloads"
        );
        changes.borrow_and_update();
        let (view, limit) = {
            let selected = selection.lock().await;
            (selected.view.clone(), selected.limit)
        };
        let mut sources = PreparedRich::default();
        let draft = {
            let locked = store.lock().await;
            snapshot_cached(&locked, view.clone(), limit, &mut room_cache, &mut sources)
        };
        let current = sources.finish(draft, &mut rich_cache);
        assert!(matches!(
            try_snapshot(&store, &selection, &changes, &proxy, &current, limit, false).await,
            SnapshotAttempt::Published
        ));
        let Some(BackendEvent::Snapshot(published)) = received.recv().await else {
            panic!("expected rebuilt snapshot")
        };
        assert_eq!(published.view, view);
        assert!(
            !published
                .messages
                .iter()
                .any(|message| message.body.contains("OLD_RETRY_"))
        );
        match change {
            "edit" => {
                assert!(
                    published
                        .messages
                        .iter()
                        .any(|message| message.body == "Fresh retry content")
                )
            },
            "redact" => {
                assert!(
                    published
                        .messages
                        .iter()
                        .find(|message| message.id.as_deref() == Some("$retry-rich"))
                        .unwrap()
                        .rich_body
                        .is_none()
                )
            },
            "limit" => assert_eq!(published.messages.len(), 1),
            _ => {},
        }
        assert!(received.try_recv().is_err());
    }
}

#[tokio::test]
async fn snapshot_publication_never_waits_for_selection_while_owning_store() {
    let store = Arc::new(crate::store::StateStore::new(crate::tests::mock_store().await));
    let selection = Mutex::new(Selection::default());
    let changes = store.subscribe();
    let (sender, mut received) = tokio::sync::mpsc::channel(1);
    let proxy = Publisher::new(OneSlotSnapshots(sender));
    let selected = selection.lock().await;
    assert!(matches!(
        tokio::time::timeout(
            Duration::from_secs(1),
            try_snapshot(
                &store,
                &selection,
                &changes,
                &proxy,
                &Snapshot::default(),
                PAGE_SIZE,
                false
            )
        )
        .await
        .unwrap(),
        SnapshotAttempt::Retry
    ));
    // The unsuccessful try_lock returned and released application ownership.
    let writer = tokio::time::timeout(Duration::from_secs(1), store.lock()).await.unwrap();
    drop(writer);
    drop(selected);
    assert!(received.try_recv().is_err());
}

#[test]
fn prepared_source_budget_prioritizes_newest_primary_content_over_repeated_large_quotes() {
    use serde_json::json;
    let settings = crate::tests::mock_settings();
    let event = |id: &str, reply: bool| {
        let mut content = json!({"msgtype":"m.text","body":"p".repeat(30_000),"format":"org.matrix.custom.html","formatted_body":format!("<b>{}</b>","x".repeat(30_000))});
        if reply {
            content["m.relates_to"] = json!({"m.in_reply_to":{"event_id":"$large-quote-target"}});
        }
        serde_json::from_value::<crate::prelude::OriginalRoomMessageEvent>(json!({"type":"m.room.message","room_id":crate::tests::TEST_ROOM1_ID.as_str(),"event_id":id,"sender":settings.user_id,"origin_server_ts":1,"content":content})).unwrap()
    };
    let mut info = crate::base::RoomInfo::default();
    info.insert_message(
        matrix_sdk::ruma::events::room::message::RoomMessageEvent::Original(event(
            "$large-quote-target",
            false,
        )),
        &settings,
    );
    let messages: Vec<_> = (0..20)
        .map(|index| Message::from(event(&format!("$large-reply-{index}"), true)))
        .collect();
    let shown = messages.iter().collect::<Vec<_>>();
    let mut prepared = PreparedRich::default();
    prepared.collect_shown(&shown, &info);
    assert_eq!(
        prepared
            .messages
            .iter()
            .filter(|(_, source)| matches!(source, super::super::formatted::Source::Html { .. }))
            .count(),
        17
    );
    assert!(prepared.messages.iter().any(|(index, source)| {
        *index == 19 && matches!(source, super::super::formatted::Source::Html { .. })
    }));
    assert!(prepared.messages.iter().any(|(index, source)| {
        *index == 0 && matches!(source, super::super::formatted::Source::Rejected)
    }));
    assert!(
        prepared
            .replies
            .iter()
            .all(|(_, source)| matches!(source, super::super::formatted::Source::Rejected))
    );
    assert!(prepared.remaining < super::super::formatted::MAX_INPUT);
}

#[tokio::test]
async fn automatic_history_edges_dedupe_pending_stale_and_failed_requests_and_allow_explicit_retry()
{
    let mut program = crate::tests::mock_store().await;
    let room = crate::tests::TEST_ROOM1_ID.clone();
    let view = ViewKey { room: room.to_string(), thread: None };
    program
        .application
        .rooms
        .get_mut(&room)
        .unwrap()
        .append_timeline_order(vec![
            OwnedEventId::try_from("$edge-first").unwrap(),
            OwnedEventId::try_from("$edge-last").unwrap(),
        ]);
    let boundary = snapshot(&program, Some(view.clone()), PAGE_SIZE).history.first_event;
    let store = Arc::new(crate::store::StateStore::new(program));
    let selection = Mutex::new(Selection { view: Some(view.clone()), limit: PAGE_SIZE });
    let unchanged = ViewKey {
        room: view.room.clone(),
        thread: Some("$other-thread".into()),
    };
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &unchanged,
            HistoryDirection::Older,
            boundary.as_deref(),
            41
        )
        .await,
        None
    );
    assert_eq!(
        history_edge_view(&store, &selection, &view, HistoryDirection::Older, Some("$stale"), 41)
            .await,
        None
    );
    assert_eq!(store.lock().await.application.history.generation, 0);

    let generation = history_edge_view(
        &store,
        &selection,
        &view,
        HistoryDirection::Older,
        boundary.as_deref(),
        41,
    )
    .await
    .unwrap();
    let pending = snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE);
    assert!(pending.history.loading);
    assert!(!pending.history.failed);
    assert_eq!(pending.history.direction, Some(HistoryDirection::Older));
    assert_eq!(pending.history.generation, generation);
    assert_eq!(
        pending.history.automatic_request,
        Some(41),
        "snapshot can correlate before acknowledgment delivery"
    );
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &view,
            HistoryDirection::Older,
            boundary.as_deref(),
            41
        )
        .await,
        None
    );
    assert_eq!(store.lock().await.application.history.generation, generation);
    store.lock().await.application.history.failed_generation = Some(generation);
    let failed = snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE);
    assert!(!failed.history.loading);
    assert!(failed.history.failed);
    assert_eq!(failed.messages, pending.messages, "failure retains the installed messages");
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &view,
            HistoryDirection::Older,
            boundary.as_deref(),
            41
        )
        .await,
        None
    );

    older_history_view(&store, &selection, &view).await.unwrap();
    let retry = store.lock().await.application.history.generation;
    assert!(retry > generation);
    assert_eq!(
        snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE)
            .history
            .automatic_request,
        None,
        "explicit retry cannot inherit an automatic request token"
    );
    assert!(store.lock().await.application.history.is_loading());
    assert!(
        store.lock().await.application.history.automatic_edge.is_none(),
        "explicit retry clears the automatic boundary latch"
    );
    store.lock().await.application.history.settle_request(retry);
    let settled = snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE);
    assert!(!settled.history.loading);
    assert_eq!(
        settled.history.committed_generation, None,
        "no-op settlement cannot pretend to replace the installed observer"
    );
    assert_eq!(settled.messages, pending.messages);
}

#[tokio::test]
async fn automatic_history_edges_follow_raw_hidden_boundaries_and_keep_latest_handoff_explicit() {
    let mut program = crate::tests::mock_store().await;
    let room = crate::tests::TEST_ROOM1_ID.clone();
    let view = ViewKey { room: room.to_string(), thread: None };
    let info = program.application.rooms.get_mut(&room).unwrap();
    info.reset_remote_timeline(vec![
        OwnedEventId::try_from("$hidden-first").unwrap(),
        OwnedEventId::try_from("$hidden-last").unwrap(),
    ]);
    info.history_is_historical = true;
    info.history_has_newer = true;
    let initial = snapshot(&program, Some(view.clone()), PAGE_SIZE);
    assert!(initial.messages.is_empty());
    assert_eq!(initial.history.first_event.as_deref(), Some("$hidden-first"));
    assert_eq!(initial.history.last_event.as_deref(), Some("$hidden-last"));
    let store = Arc::new(crate::store::StateStore::new(program));
    let selection = Mutex::new(Selection { view: Some(view.clone()), limit: PAGE_SIZE });
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &view,
            HistoryDirection::Latest,
            Some("$hidden-last"),
            41
        )
        .await,
        None
    );
    let older = history_edge_view(
        &store,
        &selection,
        &view,
        HistoryDirection::Older,
        Some("$hidden-first"),
        41,
    )
    .await
    .unwrap();
    store.lock().await.application.history.committed_generation = Some(older);
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &view,
            HistoryDirection::Older,
            Some("$hidden-first"),
            41
        )
        .await,
        None,
        "successful non-progressing raw boundary cannot loop"
    );
    {
        let mut locked = store.lock().await;
        locked
            .application
            .rooms
            .get_mut(&room)
            .unwrap()
            .reset_remote_timeline(vec![
                OwnedEventId::try_from("$hidden-earlier").unwrap(),
                OwnedEventId::try_from("$hidden-first").unwrap(),
            ]);
    }
    let next = history_edge_view(
        &store,
        &selection,
        &view,
        HistoryDirection::Older,
        Some("$hidden-earlier"),
        41,
    )
    .await
    .unwrap();
    assert!(
        next > older,
        "hidden-only progress is driven by raw positions, not rendered body changes"
    );
    store.lock().await.application.history.committed_generation = Some(next);
    let newer = history_edge_view(
        &store,
        &selection,
        &view,
        HistoryDirection::Newer,
        Some("$hidden-first"),
        41,
    )
    .await
    .unwrap();
    store.lock().await.application.history.committed_generation = Some(newer);
    store
        .lock()
        .await
        .application
        .rooms
        .get_mut(&room)
        .unwrap()
        .history_has_newer = false;
    assert_eq!(
        history_edge_view(
            &store,
            &selection,
            &view,
            HistoryDirection::Newer,
            Some("$hidden-first"),
            41
        )
        .await,
        None
    );
    let latest = history_edge_view(
        &store,
        &selection,
        &view,
        HistoryDirection::Latest,
        Some("$hidden-first"),
        41,
    )
    .await
    .unwrap();
    assert!(latest > newer);
    assert!(
        snapshot(&*store.lock().await, Some(view.clone()), PAGE_SIZE).history_is_historical,
        "requesting live does not publish live mode before the observer is installed"
    );
    let other_view = ViewKey {
        room: view.room.clone(),
        thread: Some("$different-thread".into()),
    };
    let other = snapshot(&*store.lock().await, Some(other_view), PAGE_SIZE);
    assert_eq!(other.history.generation, 0);
    assert!(!other.history.loading, "a room request is not an unrelated thread request");
    store.lock().await.application.history.failed_generation = Some(latest);
    move_history_view(&store, &selection, &view, false).await.unwrap();
    let locked = store.lock().await;
    assert!(
        matches!(locked.application.history.request.as_ref().map(|request| &request.action), Some(crate::base::HistoryAction::Follow(anchor)) if anchor.as_str() == "$hidden-first"),
        "retry at a previously observed tail must use the safe overlap handoff, not skip to Latest"
    );
    assert_eq!(locked.application.history.automatic_request, None);
    assert!(locked.application.history.failed_generation.is_none());
    let cap = locked.application.history_window_limit();
    drop(locked);
    assert_eq!(selection.lock().await.limit, cap);
}

#[tokio::test]
async fn rejected_automatic_history_edges_acknowledge_the_exact_request_token() {
    let app = TestApp::new(50, 12);
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let events = observed.clone();
    app.on_message(move |_, event: &BackendEvent| {
        if let BackendEvent::HistoryEdgeAcknowledged {
            request,
            view,
            direction,
            boundary,
            generation,
        } = event
        {
            events.lock().unwrap().push((
                *request,
                view.clone(),
                *direction,
                boundary.clone(),
                *generation,
            ));
        }
    });
    let store = Arc::new(crate::store::StateStore::new(crate::tests::mock_store().await));
    let mut backend = start(store, crate::tests::mock_settings(), app.proxy().into());
    let view = ViewKey {
        room: crate::tests::TEST_ROOM1_ID.to_string(),
        thread: None,
    };
    backend
        .tx
        .send(Intent::HistoryEdge {
            request: 41,
            view: view.clone(),
            direction: HistoryDirection::Older,
            boundary: Some("$old-edge".into()),
        })
        .unwrap();
    wait_for(&app, || !observed.lock().unwrap().is_empty()).await;
    assert_eq!(*observed.lock().unwrap(), vec![(
        41,
        view,
        HistoryDirection::Older,
        Some("$old-edge".into()),
        None
    )]);
    backend.shutdown().await;
}
