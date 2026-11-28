// Production controller regressions over the same encrypted SQLite/HTTP SDK fixture.
use super::*;

async fn controller_store(fixture: &Fixture) -> AsyncProgramStore {
    let mut program = crate::tests::mock_store().await;
    program.application.worker.client = fixture.client.clone();
    program.application.rooms.clear();
    program.application.presences.clear();
    program.application.settings.tunables.history.window_events = 256;
    program.application.settings.tunables.history.cached_rooms = 1;
    Arc::new(crate::store::StateStore::new(program))
}

async fn wait_model(store: &AsyncProgramStore, condition: impl Fn(&ChatStore) -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if condition(&store.lock().await.application) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("controller did not publish expected model");
}

async fn start_controller(
    fixture: &Fixture,
    store: &AsyncProgramStore,
) -> (WorkerStop, tokio::task::JoinHandle<()>) {
    let stop = WorkerStop::default();
    let task = tokio::spawn({
        let client = fixture.client.clone();
        let store = store.clone();
        let stop = stop.clone();
        async move {
            let updates = client.event_cache().subscribe_to_room_generic_updates();
            retention_worker::run(&client, &store, updates, &stop).await;
        }
    });
    (stop, task)
}

#[tokio::test]
async fn historical_live_relations_past_the_raw_cap_update_the_projection_without_moving_anchors() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$live-tail", 900, "live")], vec![], true)
        .await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$live-tail"))
        .await;
    *fixture.gates.context_body.lock().unwrap() = json!({
        "event": event("$history127", 127, "original historical message"),
        "events_before": (0..127).rev().map(|i| event(&format!("$history{i}"), i, "history")).collect::<Vec<_>>(),
        "events_after": [], "start": "back", "end": "forward", "state": []
    });
    let store = controller_store(&fixture).await;
    store.lock().await.application.request_older_history(
        room_id!("!a:example.org").to_owned(),
        None,
        Some(event_id!("$history127").to_owned()),
    );
    let (stop, task) = start_controller(&fixture, &store).await;
    wait_model(&store, |app| {
        app.rooms.get(room_id!("!a:example.org")).is_some_and(|info| {
            info.history_is_historical && info.get_event(event_id!("$history127")).is_some()
        })
    })
    .await;
    let anchors = store.lock().await.application.rooms[room_id!("!a:example.org")]
        .timeline_positions
        .clone();
    assert_eq!(anchors.len(), 129, "128 context originals plus one real older page");
    let mut updates = (0..127).map(|i| json!({
        "type": "m.reaction", "event_id": format!("$history-reaction{i}"),
        "sender": "@remote:example.org", "origin_server_ts": 1_000 + i,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$history127", "key": "👍"}}
    })).collect::<Vec<_>>();
    let mut edit = event("$late-history-edit", 2_000, "* edited after cap");
    edit["content"]["m.new_content"] = json!({"msgtype": "m.text", "body": "edited after cap"});
    edit["content"]["m.relates_to"] = json!({"rel_type": "m.replace", "event_id": "$history127"});
    updates.push(edit);
    fixture.sync("historical-relations", updates, vec![], false).await;
    wait_model(&store, |app| {
        app.rooms.get(room_id!("!a:example.org")).is_some_and(|info| {
            info.get_event(event_id!("$history127"))
                .is_some_and(|message| message.event.body() == "edited after cap") &&
                info.reactions
                    .get(event_id!("$history127"))
                    .is_some_and(|reactions| reactions.len() == 127)
        })
    })
    .await;
    {
        let locked = store.lock().await;
        let info = &locked.application.rooms[room_id!("!a:example.org")];
        assert_eq!(
            info.timeline_positions, anchors,
            "live overlays must not become Older/Newer positions"
        );
        assert_eq!(info.get_thread(None).unwrap().len(), 129);
    }
    fixture.sync("redacted-historical-relations", vec![
        json!({"type": "m.room.redaction", "event_id": "$redact-history-edit", "sender": "@remote:example.org",
            "origin_server_ts": 3_000, "redacts": "$late-history-edit", "content": {}}),
        json!({"type": "m.room.redaction", "event_id": "$redact-history-reaction", "sender": "@remote:example.org",
            "origin_server_ts": 3_001, "redacts": "$history-reaction126", "content": {}}),
    ], vec![], false).await;
    wait_model(&store, |app| {
        app.rooms.get(room_id!("!a:example.org")).is_some_and(|info| {
            info.get_event(event_id!("$history127"))
                .is_some_and(|message| message.event.body() == "original historical message") &&
                info.reactions
                    .get(event_id!("$history127"))
                    .is_some_and(|reactions| reactions.len() == 126)
        })
    })
    .await;
    {
        let locked = store.lock().await;
        let info = &locked.application.rooms[room_id!("!a:example.org")];
        assert_eq!(info.timeline_positions, anchors);
        assert_eq!(info.get_thread(None).unwrap().len(), 129, "redacted overlays stay hidden");
    }
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn historical_overlay_filters_unrelated_originals_cycles_and_child_targets() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$anchor", 1, "anchor")], vec![], true)
        .await;
    let room = fixture.client.get_room(room_id!("!a:example.org")).unwrap();
    let timeline = |value: Value| {
        TimelineEvent::from_plaintext(matrix_sdk::ruma::serde::Raw::from_json(
            serde_json::value::to_raw_value(&value).unwrap(),
        ))
    };
    let relation = |id: &str, target: &str| {
        timeline(json!({
            "type": "m.reaction", "event_id": id, "sender": "@remote:example.org", "origin_server_ts": 2,
            "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": target, "key": "👍"}}
        }))
    };
    let values = vec![
        timeline(event("$anchor", 1, "anchor")),
        timeline(event("$outside", 2, "not in the corridor")),
        timeline(
            json!({"type": "m.room.message", "event_id": "$custom-reference", "sender": "@remote:example.org",
            "origin_server_ts": 2, "content": {"msgtype": "m.text", "body": "must stay outside",
                "m.relates_to": {"rel_type": "m.reference", "event_id": "$anchor"}}}),
        ),
        timeline(
            json!({"type": "m.room.message", "event_id": "$custom-annotation", "sender": "@remote:example.org",
            "origin_server_ts": 2, "content": {"msgtype": "m.text", "body": "must stay outside",
                "m.relates_to": {"rel_type": "m.annotation", "event_id": "$anchor", "key": "👍"}}}),
        ),
        timeline(
            json!({"type": "m.room.redaction", "event_id": "$redact-child", "sender": "@remote:example.org",
            "origin_server_ts": 3, "redacts": "$child", "content": {}}),
        ),
        relation("$child", "$parent"),
        relation("$parent", "$anchor"),
        relation("$unrelated", "$outside"),
        relation("$cycle-a", "$cycle-b"),
        relation("$cycle-b", "$cycle-a"),
    ];
    let (corridor, overlay) =
        retention_worker::historical_projection_events(&room, values, Vec::new(), 1, None);
    assert_eq!(corridor.len(), 1);
    assert_eq!(
        overlay
            .iter()
            .map(|event| event.event_id().unwrap().as_str())
            .collect::<Vec<_>>(),
        ["$redact-child", "$child", "$parent"]
    );

    let values = std::iter::once(timeline(event("$anchor", 1, "anchor")))
        .chain((0..600).map(|i| relation(&format!("$overlay{i}"), "$anchor")))
        .collect();
    let (corridor, overlay) =
        retention_worker::historical_projection_events(&room, values, Vec::new(), 1, None);
    assert_eq!(corridor.len(), 1);
    assert_eq!(overlay.len(), 512);
    assert_eq!(overlay.first().unwrap().event_id().unwrap(), "$overlay88");
    assert_eq!(overlay.last().unwrap().event_id().unwrap(), "$overlay599");
}

#[tokio::test]
async fn repeated_navigation_bounds_models_and_sdk_registries() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..1_000).map(|i| event(&format!("$a{i}"), i, "a")).collect(),
            (0..1_000).map(|i| event(&format!("$b{i}"), i, "b")).collect(),
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a999")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    for index in 0..12 {
        let (room, other, last) = if index % 2 == 0 {
            (room_id!("!a:example.org"), room_id!("!b:example.org"), event_id!("$a999"))
        } else {
            (room_id!("!b:example.org"), room_id!("!a:example.org"), event_id!("$b999"))
        };
        store.lock().await.application.select_history_view(room.to_owned(), None);
        wait_model(&store, |app| {
            app.rooms.get(room).is_some_and(|info| info.get_event(last).is_some())
        })
        .await;
        let locked = store.lock().await;
        assert_eq!(locked.application.history.recent.len(), 1);
        assert!(locked.application.rooms.get(room).unwrap().timeline_positions.len() <= 256);
        assert!(
            locked
                .application
                .rooms
                .get(other)
                .is_none_or(|info| info.timeline_positions.is_empty())
        );
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let stats = fixture.client.event_cache().memory_stats().await.unwrap();
            if stats.room_caches <= 1 && stats.room_events <= 383 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("inactive SDK registry did not settle to one bounded active cache");
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn failed_replacement_keeps_installed_live_subscription() {
    let fixture = Fixture::new().await;
    fixture.sync("first", vec![event("$a", 10, "anchor")], vec![], true).await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$a")).is_some())
    })
    .await;
    let installed = store.lock().await.application.history.committed_generation;
    fixture.gates.context_failure.store(true, Ordering::SeqCst);
    store.lock().await.application.request_older_history(
        room_id!("!a:example.org").to_owned(),
        None,
        Some(event_id!("$uncached").to_owned()),
    );
    wait_model(&store, |app| app.draw_error.is_some()).await;
    assert_eq!(store.lock().await.application.history.committed_generation, installed);
    fixture.gates.context_failure.store(false, Ordering::SeqCst);
    fixture
        .sync("live-after-failure", vec![event("$still-live", 20, "live")], vec![], false)
        .await;
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$still-live")).is_some())
    })
    .await;
    assert!(
        !store
            .lock()
            .await
            .application
            .rooms
            .get(room_id!("!a:example.org"))
            .unwrap()
            .history_is_historical
    );
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn pending_only_room_survives_eviction_and_acknowledgement_lag() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$a", 10, "anchor")], vec![event("$b", 10, "b")], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    fixture.client.send_queue().set_enabled(false).await;
    fixture
        .client
        .get_room(room_id!("!a:example.org"))
        .unwrap()
        .send_queue()
        .send(RoomMessageEventContent::text_plain("pending protected").into())
        .await
        .unwrap();
    let store = controller_store(&fixture).await;
    restore_sendqueue_echoes(&fixture.client, &store).await;
    let transaction = store
        .lock()
        .await
        .application
        .rooms
        .get(room_id!("!a:example.org"))
        .unwrap()
        .echo_keys
        .keys()
        .next()
        .unwrap()
        .clone();
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$a")).is_some())
    })
    .await;
    store
        .lock()
        .await
        .application
        .rooms
        .get_mut(room_id!("!a:example.org"))
        .unwrap()
        .acknowledged_echoes
        .insert(transaction.clone(), event_id!("$ack-later").to_owned());
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!b:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!b:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$b")).is_some())
    })
    .await;
    {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(info.timeline_positions.is_empty());
        assert!(info.acknowledged_echoes.contains_key(&transaction));
        assert!(
            info.get_thread(None)
                .unwrap()
                .keys()
                .any(|key| key.id == MessageId::Local(transaction.clone()))
        );
        assert_eq!(
            locked.application.history.recent.len(),
            1,
            "pending-only exception counted as full cached room"
        );
    }
    let mut remote = event("$ack-later", 30, "pending protected");
    remote["sender"] = json!("@user:example.org");
    remote["unsigned"] = json!({"transaction_id":transaction.as_str()});
    fixture.sync("echo-after-eviction", vec![remote], vec![], false).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$ack-later"))
        .await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$ack-later")).is_some())
    })
    .await;
    let locked = store.lock().await;
    let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
    assert!(!info.acknowledged_echoes.contains_key(&transaction));
    assert!(
        !info
            .get_thread(None)
            .unwrap()
            .keys()
            .any(|key| key.id == MessageId::Local(transaction.clone()))
    );
    drop(locked);
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn thread_root_is_preserved_outside_the_bounded_conversation_window() {
    let fixture = Fixture::with_threading(true).await;
    let mut events = vec![event("$root", 1, "explicit root context")];
    for index in 0..400 {
        let mut reply = event(&format!("$reply{index}"), index + 2, "reply");
        reply["content"]["m.relates_to"] =
            json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
        events.push(reply);
    }
    let newest = events
        .iter()
        .filter(|event| event["content"]["m.relates_to"]["rel_type"] == "m.thread")
        .rev()
        .take(200)
        .cloned()
        .collect::<Vec<_>>();
    *fixture.gates.relations_body.lock().unwrap() =
        json!({"chunk":newest,"next_batch":"older-thread"});
    fixture.sync("first", events, vec![], true).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$reply399"))
        .await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.select_history_view(
        room_id!("!a:example.org").to_owned(),
        Some(event_id!("$root").to_owned()),
    );
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$reply399")).is_some())
    })
    .await;
    {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(
            info.get_event(event_id!("$root")).is_some(),
            "compaction removed explicit thread context"
        );
        assert!(info.get_thread(Some(event_id!("$root"))).unwrap().len() <= 256);
        assert!(
            info.timeline_positions.len() <= 257,
            "thread context must be the single explicit anchor exception"
        );
    }
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn latest_thread_uses_its_own_history_after_room_tail_has_moved_on() {
    let fixture = Fixture::with_threading(true).await;
    let mut events = vec![event("$old-root", 1, "old thread root")];
    for index in 0..400 {
        let mut reply = event(&format!("$old-reply{index}"), index + 2, "old thread reply");
        reply["content"]["m.relates_to"] =
            json!({"rel_type":"m.thread","event_id":"$old-root","is_falling_back":true});
        events.push(reply);
    }
    events.extend((0..700).map(|index| {
        event(&format!("$noise{index}"), index + 1_000, "unrelated main room message")
    }));
    let newest = events
        .iter()
        .filter(|event| event["content"]["m.relates_to"]["rel_type"] == "m.thread")
        .rev()
        .take(200)
        .cloned()
        .collect::<Vec<_>>();
    *fixture.gates.relations_body.lock().unwrap() =
        json!({"chunk":newest,"next_batch":"older-thread"});
    fixture.sync("first", events, vec![], true).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$noise699"))
        .await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.select_history_view(
        room_id!("!a:example.org").to_owned(),
        Some(event_id!("$old-root").to_owned()),
    );
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$old-reply399")).is_some())
    })
    .await;
    {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(info.get_event(event_id!("$old-root")).is_some());
        assert!(info.timeline_positions.len() <= 257);
        assert!(info.get_thread(Some(event_id!("$old-root"))).unwrap().len() >= 200);
        assert!(!info.timeline_positions.contains_key(event_id!("$noise699")));
        assert!(!info.history_is_historical);
    }
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn pending_local_echo_does_not_block_newer_history_anchor() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..400).map(|index| event(&format!("$a{index}"), index, "a")).collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a399")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$a399")).is_some())
    })
    .await;
    store.lock().await.application.request_older_history(
        room_id!("!a:example.org").to_owned(),
        None,
        Some(event_id!("$a150").to_owned()),
    );
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.history_is_historical)
    })
    .await;
    assert!(
        store
            .lock()
            .await
            .application
            .rooms
            .get(room_id!("!a:example.org"))
            .unwrap()
            .get_event(event_id!("$a300"))
            .is_none()
    );
    fixture.client.send_queue().set_enabled(false).await;
    fixture
        .client
        .get_room(room_id!("!a:example.org"))
        .unwrap()
        .send_queue()
        .send(RoomMessageEventContent::text_plain("pending during history").into())
        .await
        .unwrap();
    restore_sendqueue_echoes(&fixture.client, &store).await;
    store
        .lock()
        .await
        .application
        .request_newer_history(room_id!("!a:example.org").to_owned(), None);
    let generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
    let locked = store.lock().await;
    let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
    assert!(
        info.get_thread(None)
            .unwrap()
            .keys()
            .any(|key| matches!(key.id, MessageId::Local(_)))
    );
    assert!(
        info.get_event(event_id!("$a300")).is_some(),
        "newer request did not move past prior remote edge"
    );
    drop(locked);
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn focused_room_live_buffer_compacts_without_releasing_the_focus() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..1_000)
                .map(|index| event(&format!("$main{index}"), index, "main"))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$main999")).await;
    *fixture.gates.context_body.lock().unwrap() = json!({"event":event("$focus",10,"focus"),"events_before":[],"events_after":[],"start":"back","end":"forward","state":[]});
    let (focus, _) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match fixture
                .client
                .event_cache()
                .event_focused(
                    room_id!("!a:example.org"),
                    event_id!("$focus"),
                    matrix_sdk::event_cache::EventFocusThreadMode::Automatic,
                    128,
                )
                .await
            {
                Ok(focus) => break focus,
                Err(matrix_sdk::event_cache::EventCacheError::FocusChangedDuringRequest) => {
                    tokio::task::yield_now().await
                },
                Err(error) => panic!("unexpected focus initialization error: {error}"),
            }
        }
    })
    .await
    .unwrap();
    let (_, receiver) = focus.subscribe().await.unwrap();
    let (pin, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    assert!(
        !fixture
            .client
            .event_cache()
            .compact_unobserved_room(room_id!("!a:example.org"))
            .await
            .unwrap()
    );
    drop(pin);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fixture
            .client
            .event_cache()
            .compact_unobserved_room(room_id!("!a:example.org"))
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let stats = fixture.client.event_cache().memory_stats().await.unwrap();
    assert!(stats.room_events <= 128);
    assert_eq!(stats.focused_caches, 1);
    let mut edit = event("$focus-edit", 1_001, "* edited");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"edited"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$focus"});
    fixture.sync("edit", vec![edit], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !focus
            .events()
            .await
            .unwrap()
            .iter()
            .any(|event| event.event_id() == Some(event_id!("$focus-edit")))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    drop(receiver);
}

async fn actual_sent_notifications(
    fixture: &Fixture,
) -> Vec<matrix_sdk::send_queue::SendQueueUpdate> {
    let mut updates = fixture.client.send_queue().subscribe();
    fixture
        .client
        .get_room(room_id!("!a:example.org"))
        .unwrap()
        .send_queue()
        .send(RoomMessageEventContent::text_plain("actual SDK queued send").into())
        .await
        .unwrap();
    let captured = tokio::time::timeout(Duration::from_secs(5), async {
        let mut captured = Vec::new();
        loop {
            let update = updates.recv().await.unwrap();
            let sent = matches!(update.update, RoomSendQueueUpdate::SentEvent { .. });
            captured.push(update);
            if sent {
                return captured;
            }
        }
    })
    .await
    .expect("synthetic SDK send never completed");
    assert!(
        fixture
            .client
            .send_queue()
            .local_echoes()
            .await
            .unwrap()
            .get(room_id!("!a:example.org"))
            .is_none_or(Vec::is_empty),
        "test did not reach the SDK row-removal race"
    );
    captured
}

fn sent_identity(
    notifications: &[matrix_sdk::send_queue::SendQueueUpdate],
) -> (matrix_sdk::ruma::OwnedTransactionId, OwnedEventId) {
    notifications
        .iter()
        .find_map(|update| {
            if let RoomSendQueueUpdate::SentEvent { transaction_id, event_id } = &update.update {
                Some((transaction_id.clone(), event_id.clone()))
            } else {
                None
            }
        })
        .unwrap()
}

#[tokio::test]
async fn delayed_new_and_sent_reconcile_against_an_offscreen_durable_remote() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$a", 1, "a")], vec![event("$b", 1, "b")], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    let notifications = actual_sent_notifications(&fixture).await;
    let (transaction, remote_id) = sent_identity(&notifications);
    let mut remote = event(remote_id.as_str(), 2, "actual SDK queued send");
    remote["sender"] = json!("@user:example.org");
    remote["unsigned"] = json!({"transaction_id":transaction.as_str()});
    let mut batch = vec![remote];
    batch.extend((0..400).map(|index| event(&format!("$later{index}"), index + 3, "later")));
    fixture.sync("echo-before-delivery", batch, vec![], false).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$later399"))
        .await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!b:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!b:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$b")).is_some())
    })
    .await;
    for update in notifications {
        process_sendqueue_update(
            &fixture.client,
            &store,
            user_id!("@user:example.org"),
            update.room_id,
            update.update,
        )
        .await;
    }
    let locked = store.lock().await;
    let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
    assert!(info.timeline_positions.is_empty());
    assert!(!info.echo_keys.contains_key(&transaction));
    assert!(!info.acknowledged_echoes.contains_key(&transaction));
    assert!(
        info.get_thread(None).unwrap().is_empty(),
        "late queue notifications resurrected a sent card outside the loaded window"
    );
    drop(locked);
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn sent_before_delayed_sync_keeps_card_or_sdk_remote_then_settles_offscreen() {
    let fixture = Fixture::new().await;
    fixture
        .sync("first", vec![event("$a", 1, "a")], vec![event("$b", 1, "b")], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    let notifications = actual_sent_notifications(&fixture).await;
    let (transaction, remote_id) = sent_identity(&notifications);
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$a")).is_some())
    })
    .await;
    for update in notifications {
        process_sendqueue_update(
            &fixture.client,
            &store,
            user_id!("@user:example.org"),
            update.room_id,
            update.update,
        )
        .await;
    }
    let pending_card = {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        info.acknowledged_echoes.contains_key(&transaction) &&
            info.get_thread(None)
                .unwrap()
                .keys()
                .any(|key| key.id == MessageId::Local(transaction.clone()))
    };
    // The SDK deliberately inserts a displayable accepted-send event immediately
    // after Sent, before /sync. Either that authoritative body or the ACK-lag card
    // must survive processing already-completed New→Sent notifications.
    let (cache, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    let accepted = cache.find_event(&remote_id).await.unwrap();
    let accepted_body = accepted.is_some_and(|event| {
        event
            .raw()
            .get_field::<Value>("content")
            .ok()
            .flatten()
            .is_some_and(|content| content["body"] == "actual SDK queued send")
    });
    drop(cache);
    assert!(
        pending_card || accepted_body,
        "fast SDK completion lost both the unconfirmed card and authoritative accepted message body"
    );
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!b:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!b:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$b")).is_some())
    })
    .await;
    let mut remote = event(remote_id.as_str(), 3, "actual SDK queued send");
    remote["sender"] = json!("@user:example.org");
    remote["unsigned"] = json!({"transaction_id":transaction.as_str()});
    fixture.sync("delayed-sync", vec![remote], vec![], false).await;
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| !info.acknowledged_echoes.contains_key(&transaction))
    })
    .await;
    let locked = store.lock().await;
    let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
    assert!(
        info.timeline_positions.is_empty(),
        "acknowledgement cleanup materialized an inactive timeline"
    );
    assert!(info.get_thread(None).unwrap().is_empty());
    assert!(!info.echo_keys.contains_key(&transaction));
    assert_eq!(
        locked.application.history.request.as_ref().unwrap().view.room.as_str(),
        "!b:example.org"
    );
    drop(locked);
    stop.stop();
    task.await.unwrap();
}

#[test]
fn obsolete_thread_receipt_scopes_leave_the_window_but_complete_current_users_remain() {
    let mut current = RoomInfo::default();
    let old = ReceiptThread::Thread(event_id!("$old").to_owned());
    let kept = ReceiptThread::Thread(event_id!("$kept").to_owned());
    for index in 0..100 {
        let user: OwnedUserId = format!("@reader{index}:example.org").try_into().unwrap();
        current.set_receipt(old.clone(), user.clone(), event_id!("$old-anchor").to_owned());
        current.set_receipt(kept.clone(), user, event_id!("$kept-anchor").to_owned());
    }
    current.set_receipt(
        ReceiptThread::Main,
        user_id!("@main:example.org").to_owned(),
        event_id!("$main-unloaded").to_owned(),
    );
    let baseline = current.user_receipts.clone();
    let mut prepared = RoomInfo::default();
    prepared.reset_remote_timeline(vec![event_id!("$kept-anchor").to_owned()]);
    prepared
        .timeline_scopes
        .insert(event_id!("$kept-anchor").to_owned(), kept.clone());
    current.install_remote_timeline(prepared, &baseline);
    assert!(!current.user_receipts.contains_key(&old));
    assert!(!current.event_receipts.contains_key(&old));
    assert_eq!(current.user_receipts[&kept].len(), 100);
    assert!(current.user_receipts.contains_key(&ReceiptThread::Main));
}

#[tokio::test]
async fn same_source_reanchor_retries_a_refused_cap_after_old_receiver_drops() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..1_000)
                .map(|index| event(&format!("$large{index}"), index, "large"))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$large999"))
        .await;
    let (held_cache, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    let (_, held_receiver) = held_cache.subscribe().await.unwrap();
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$large999")).is_some())
    })
    .await;
    store
        .lock()
        .await
        .application
        .return_to_latest_history(room_id!("!a:example.org").to_owned(), None);
    let generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
    assert!(
        fixture.client.event_cache().memory_stats().await.unwrap().room_events > 383,
        "external old-view receiver should pin the oversized cache"
    );
    drop(held_receiver);
    drop(held_cache);
    // No further sync/pagination messages arrive. The admitted old receiver's
    // departure alone must allow the active source to reach its quiescent bound.
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.client.event_cache().memory_stats().await.unwrap().room_events > 383 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("raw SDK cache stayed oversized after the transition pin settled");
    stop.stop();
    task.await.unwrap();
}

fn reaction_window_bounds(info: &RoomInfo) -> (usize, usize) {
    let numbers = info
        .timeline_positions
        .keys()
        .filter_map(|id| {
            id.as_str()
                .strip_prefix("$reaction-")
                .and_then(|number| number.parse::<usize>().ok())
        })
        .collect::<Vec<_>>();
    (*numbers.iter().min().unwrap(), *numbers.iter().max().unwrap())
}

#[tokio::test]
async fn hidden_only_windows_keep_older_and_newer_history_reachable() {
    let fixture = Fixture::new().await;
    let mut events = vec![event("$old-body", 1, "body behind a reaction-only window")];
    events.extend((0..500).map(|index|json!({"type":"m.reaction","event_id":format!("$reaction-{index}"),"sender":"@remote:example.org","origin_server_ts":index+2,"content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$old-body","key":"👍"}}})));
    fixture.sync("first", events, vec![], true).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$reaction-499"))
        .await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| app.history.committed_generation.is_some()).await;
    let initial = {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(
            info.get_thread(None).unwrap().is_empty(),
            "fixture must exercise an entirely hidden latest corridor"
        );
        reaction_window_bounds(info)
    };
    store.lock().await.application.request_older_history(
        room_id!("!a:example.org").to_owned(),
        None,
        None,
    );
    let older = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(older)).await;
    let previous = {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(info.get_thread(None).unwrap().is_empty());
        let bounds = reaction_window_bounds(info);
        assert!(bounds.0 < initial.0, "Older(None) did not move its raw SDK anchor");
        bounds
    };
    store
        .lock()
        .await
        .application
        .request_newer_history(room_id!("!a:example.org").to_owned(), None);
    let newer = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(newer)).await;
    {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(
            reaction_window_bounds(info).1 > previous.1,
            "Newer did not move through hidden SDK events"
        );
    }
    let mut found = false;
    for _ in 0..6 {
        store.lock().await.application.request_older_history(
            room_id!("!a:example.org").to_owned(),
            None,
            None,
        );
        let generation = store.lock().await.application.history.generation;
        wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(info.timeline_positions.len() <= 256);
        if info.get_event(event_id!("$old-body")).is_some() {
            found = true;
            break;
        }
    }
    assert!(found, "a bounded hidden-only corridor made the earlier conversation unreachable");
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn thread_only_raw_room_window_can_reach_earlier_main_conversation() {
    let fixture = Fixture::with_threading(true).await;
    let mut events = vec![
        event("$old-main", 1, "main conversation before threads"),
        event("$thread-root", 2, "thread root"),
    ];
    events.extend((0..500).map(|index| {
        let mut reply = event(&format!("$thread-only{index}"), index + 3, "thread-only raw window");
        reply["content"]["m.relates_to"] =
            json!({"rel_type":"m.thread","event_id":"$thread-root","is_falling_back":true});
        reply
    }));
    fixture.sync("first", events, vec![], true).await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$thread-only499"))
        .await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| app.history.committed_generation.is_some()).await;
    assert!(
        store
            .lock()
            .await
            .application
            .rooms
            .get(room_id!("!a:example.org"))
            .unwrap()
            .get_thread(None)
            .unwrap()
            .is_empty(),
        "SDK room cache no longer retains thread posts; update fixture contract"
    );
    let mut found = false;
    for _ in 0..6 {
        store.lock().await.application.request_older_history(
            room_id!("!a:example.org").to_owned(),
            None,
            None,
        );
        let generation = store.lock().await.application.history.generation;
        wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room_id!("!a:example.org")).unwrap();
        assert!(info.timeline_positions.len() <= 256);
        if info.get_event(event_id!("$old-main")).is_some() {
            found = true;
            break;
        }
    }
    assert!(found, "thread-only raw window made the earlier main-room history unreachable");
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn inactive_latest_event_listeners_settle_after_repeated_cache_eviction() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "latest-initial",
            vec![event("$latest-a", 10, "a")],
            vec![event("$latest-b", 11, "b")],
            true,
        )
        .await;
    fixture
        .wait_event(room_id!("!a:example.org"), event_id!("$latest-a"))
        .await;
    fixture
        .wait_event(room_id!("!b:example.org"), event_id!("$latest-b"))
        .await;
    let latest = fixture.client.latest_events().await;
    let a = latest
        .listen_and_subscribe_to_room(room_id!("!a:example.org"))
        .await
        .unwrap()
        .unwrap();
    let b = latest
        .listen_and_subscribe_to_room(room_id!("!b:example.org"))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while a.get().await.event_id().as_deref() != Some(event_id!("$latest-a")) ||
            b.get().await.event_id().as_deref() != Some(event_id!("$latest-b"))
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("SDK latest listeners did not load the durable initial values");

    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    for index in 0..60 {
        let (room, last) = if index % 2 == 0 {
            (room_id!("!a:example.org"), event_id!("$latest-a"))
        } else {
            (room_id!("!b:example.org"), event_id!("$latest-b"))
        };
        store.lock().await.application.select_history_view(room.to_owned(), None);
        wait_model(&store, |app| {
            app.rooms.get(room).is_some_and(|info| info.get_event(last).is_some())
        })
        .await;
    }
    // Both the retention controller and SDK latest-event worker consume this
    // broadcast. Reopening a durable cache must not manufacture another update
    // that makes these consumers evict and reopen one another's source forever.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut updates = fixture.client.event_cache().subscribe_to_room_generic_updates();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut idle_updates = 0;
    while let Ok(update) = tokio::time::timeout_at(deadline, updates.recv()).await {
        match update {
            Ok(_) => idle_updates += 1,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(count)) => idle_updates += count,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
        if idle_updates > 20 {
            break;
        }
    }
    stop.stop();
    task.await.unwrap();
    assert!(
        idle_updates <= 20,
        "inactive latest listeners generated {idle_updates} idle cache updates"
    );
    assert_eq!(a.get().await.event_id().as_deref(), Some(event_id!("$latest-a")));
    assert_eq!(b.get().await.event_id().as_deref(), Some(event_id!("$latest-b")));
}

#[tokio::test]
async fn latest_values_and_real_edits_survive_inactive_cache_reopening_offline() {
    let fixture = Fixture::new().await;
    fixture
        .sync("initial", vec![event("$a", 10, "a")], vec![event("$b", 11, "b")], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    let latest = fixture.client.latest_events().await;
    let a = latest
        .listen_and_subscribe_to_room(room_id!("!a:example.org"))
        .await
        .unwrap()
        .unwrap();
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!b:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!b:example.org"))
            .is_some_and(|info| info.get_event(event_id!("$b")).is_some())
    })
    .await;
    // A genuine sync must still notify the SDK latest-event consumer even when
    // that consumer has no persistent room-cache handle.
    fixture
        .sync("append", vec![event("$appended", 20, "before edit")], vec![], false)
        .await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while a.get().await.event_id().as_deref() != Some(event_id!("$appended")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("real inactive-room append did not update SDK latest value");
    fixture.sync("edit", vec![json!({
        "type":"m.room.message", "event_id":"$edit", "sender":"@remote:example.org", "origin_server_ts":21,
        "content":{"msgtype":"m.text", "body":"* after edit",
            "m.new_content":{"msgtype":"m.text","body":"after edit"},
            "m.relates_to":{"rel_type":"m.replace","event_id":"$appended"}}
    })], vec![], false).await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$edit")).await;
    store
        .lock()
        .await
        .application
        .select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| {
        app.rooms
            .get(room_id!("!a:example.org"))
            .and_then(|info| info.get_event(event_id!("$appended")))
            .is_some_and(|message| message.event.body() == "after edit")
    })
    .await;
    // The SDK intentionally exposes the replacement event as the latest value.
    tokio::time::timeout(Duration::from_secs(3), async {
        while a.get().await.event_id().as_deref() != Some(event_id!("$edit")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("real replacement did not update SDK latest value");
    stop.stop();
    task.await.unwrap();

    // An offline re-registration must recover the existing latest value without
    // requiring a manufactured materialization update or a network request.
    latest.forget_room(room_id!("!a:example.org")).await;
    drop(a);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("stopped controller still pinned the room cache");
    fixture.server.abort();
    let restored = latest
        .listen_and_subscribe_to_room(room_id!("!a:example.org"))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while restored.get().await.event_id().as_deref() != Some(event_id!("$edit")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("offline initial latest value was lost after cache eviction");
}

#[tokio::test]
async fn ten_registered_latest_rooms_quiesce_after_sixty_navigation_visits() {
    let fixture = Fixture::new().await;
    let mut rooms = serde_json::Map::new();
    for index in 0..10 {
        rooms.insert(
            format!("!room{index}:example.org"),
            joined(
                (0..200)
                    .map(|event_index| {
                        event(&format!("$r{index}-{event_index}"), event_index, "fixture")
                    })
                    .collect(),
                true,
            ),
        );
    }
    fixture
        .sync
        .send(json!({"next_batch":"ten-initial","rooms":{"join":rooms}}))
        .await
        .unwrap();
    fixture
        .client
        .sync_once(SyncSettings::default().timeout(Duration::ZERO))
        .await
        .unwrap();
    let latest = fixture.client.latest_events().await;
    let mut listeners = Vec::new();
    for index in 0..10 {
        let room: OwnedRoomId = format!("!room{index}:example.org").try_into().unwrap();
        let event: OwnedEventId = format!("$r{index}-199").try_into().unwrap();
        fixture.wait_event(&room, &event).await;
        listeners.push(latest.listen_and_subscribe_to_room(&room).await.unwrap().unwrap());
    }
    let store = controller_store(&fixture).await;
    store.lock().await.application.settings.tunables.history.cached_rooms = 8;
    store.lock().await.application.settings.tunables.history.window_events = 2_000;
    let (stop, task) = start_controller(&fixture, &store).await;
    for visit in 0..60 {
        let index = visit % 10;
        let room: OwnedRoomId = format!("!room{index}:example.org").try_into().unwrap();
        let event: OwnedEventId = format!("$r{index}-199").try_into().unwrap();
        store.lock().await.application.select_history_view(room.clone(), None);
        wait_model(&store, |app| {
            app.rooms.get(&room).is_some_and(|info| info.get_event(&event).is_some())
        })
        .await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut updates = fixture.client.event_cache().subscribe_to_room_generic_updates();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut count = 0;
    while let Ok(update) = tokio::time::timeout_at(deadline, updates.recv()).await {
        match update {
            Ok(_) => count += 1,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(lagged)) => count += lagged,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
        if count > 100 {
            break;
        }
    }
    stop.stop();
    task.await.unwrap();
    assert!(
        count <= 100,
        "unchanged registered room caches produced {count} idle timeline updates"
    );
    assert_eq!(listeners.len(), 10);
}

#[tokio::test]
async fn reopening_unchanged_durable_room_is_not_a_generic_timeline_update() {
    let fixture = Fixture::new().await;
    fixture
        .sync("initial", vec![event("$a", 10, "durable")], vec![], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$a")).await;
    // Remove the unrelated consumer so this tests the materialization boundary
    // deterministically rather than depending on task scheduling in the loop.
    fixture
        .client
        .latest_events()
        .await
        .forget_room(room_id!("!a:example.org"))
        .await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let mut changes = fixture.client.event_cache().subscribe_to_room_generic_updates();
    let (cache, _) = fixture
        .client
        .event_cache()
        .room(room_id!("!a:example.org"))
        .await
        .unwrap();
    assert!(cache.find_event(event_id!("$a")).await.unwrap().is_some());
    assert!(
        matches!(changes.try_recv(), Err(tokio::sync::broadcast::error::TryRecvError::Empty)),
        "materializing unchanged durable history emitted a fresh timeline change"
    );
}

#[tokio::test]
async fn no_op_history_transition_settles_without_replacing_the_committed_observer() {
    let fixture = Fixture::new().await;
    fixture.sync("first", vec![event("$still-live", 1, "committed live view")], vec![], true).await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$still-live")).await;
    let store = controller_store(&fixture).await;
    // The absent-room request is a second desired room, not a same-room page.
    // Keep both rooms in this test so independent LRU eviction cannot remove the
    // old payload while we verify no-op observer/lifecycle settlement.
    store.lock().await.application.settings.tunables.history.cached_rooms = 2;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.select_history_view(room_id!("!a:example.org").to_owned(), None);
    wait_model(&store, |app| app.history.committed_generation.is_some()).await;
    let committed = store.lock().await.application.history.committed_generation;
    let absent = room_id!("!absent:example.org").to_owned();
    {
        let mut locked = store.lock().await;
        locked.application.rooms.insert(absent.clone(), RoomInfo::default());
        locked.application.request_older_history(absent, None, None);
    }
    let generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.settled_generation == Some(generation)).await;
    let locked = store.lock().await;
    assert!(!locked.application.history.is_loading());
    assert_eq!(locked.application.history.committed_generation, committed);
    assert!(locked.application.history.failed_generation.is_none());
    assert!(locked.application.rooms[room_id!("!a:example.org")].get_event(event_id!("$still-live")).is_some());
    drop(locked);
    fixture.sync("after-noop", vec![event("$after-noop", 2, "committed observer still delivers")], vec![], false).await;
    wait_model(&store, |app| app.rooms[room_id!("!a:example.org")].get_event(event_id!("$after-noop")).is_some()).await;
    assert_eq!(store.lock().await.application.history.committed_generation, committed);
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn automatic_live_handoff_walks_a_burst_larger_than_the_window_without_skipping_events() {
    let fixture = Fixture::new().await;
    let room = room_id!("!a:example.org").to_owned();
    fixture.sync("first", (0..300).map(|index| event(&format!("$burst-{index}"), index, "history before live burst")).collect(), vec![], true).await;
    fixture.wait_event(&room, event_id!("$burst-299")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.select_history_view(room.clone(), None);
    wait_model(&store, |app| app.history.committed_generation.is_some()).await;
    store.lock().await.application.focus_history_event(room.clone(), None, event_id!("$burst-299").to_owned());
    let focused_generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(focused_generation)).await;
    assert!(!store.lock().await.application.rooms[&room].history_has_newer);
    // Historical focused caches intentionally do not append unrelated live originals.
    // Their previously observed EOF must not authorize a jump past a new large burst.
    fixture.sync("burst", (300..900).map(|index| event(&format!("$burst-{index}"), index, "unseen live burst")).collect(), vec![], false).await;
    fixture.wait_event(&room, event_id!("$burst-899")).await;
    assert_eq!(store.lock().await.application.rooms[&room].raw_history_anchor(None, true).as_deref(), Some(event_id!("$burst-299")));
    store.lock().await.application.follow_history_tail(room.clone(), None, event_id!("$burst-299").to_owned());
    let follow_generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(follow_generation)).await;
    {
        let locked = store.lock().await;
        let info = &locked.application.rooms[&room];
        assert!(info.history_is_historical, "a non-overlapping newest window cannot be committed as live");
        assert!(info.history_has_newer);
        assert!(info.get_event(event_id!("$burst-299")).is_some(), "the exact old viewport tail survives fallback");
        assert!(info.timeline_positions.len() <= 256);
    }
    let mut previous = 299usize;
    let mut reached_live = false;
    for _ in 0..16 {
        let (last, historical, has_newer) = {
            let locked = store.lock().await;
            let info = &locked.application.rooms[&room];
            assert!(info.timeline_positions.len() <= 256);
            let first = info.raw_history_anchor(None, false).unwrap();
            let last = info.raw_history_anchor(None, true).unwrap();
            let index = |id: &EventId| id.as_str().strip_prefix("$burst-").unwrap().parse::<usize>().unwrap();
            assert!(index(&first) <= previous, "each bounded window overlaps the prior tail; no unseen interval is discarded");
            assert!(index(&last) > previous || !info.history_is_historical, "historical forward movement must progress");
            (index(&last), info.history_is_historical, info.history_has_newer)
        };
        if !historical {
            assert_eq!(last, 899);
            reached_live = true;
            break;
        }
        previous = last;
        {
            let mut locked = store.lock().await;
            if has_newer {
                locked.application.request_newer_history(room.clone(), None);
            } else {
                locked.application.follow_history_tail(room.clone(), None, OwnedEventId::try_from(format!("$burst-{last}")).unwrap());
            }
        }
        let generation = store.lock().await.application.history.generation;
        wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
    }
    assert!(reached_live, "bounded sequential forward movement eventually installs the live observer");
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn visible_history_pins_refresh_edits_and_redactions_outside_the_active_corridor() {
    use crate::backend::model::{BackendEvent, MessageItem, ViewKey};
    use crate::backend::publish::{EventSink, PublishError, Publisher};

    struct PinSink(tokio::sync::mpsc::Sender<BackendEvent>);
    impl EventSink for PinSink {
        fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
            self.0.try_send(event).map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => PublishError::Full,
                tokio::sync::mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
            })
        }
        fn bell(&self) -> Result<(), PublishError> { Ok(()) }
    }
    async fn matching_pin(
        receiver: &mut tokio::sync::mpsc::Receiver<BackendEvent>, request: u64,
        predicate: impl Fn(&[MessageItem]) -> bool,
    ) -> Vec<MessageItem> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(BackendEvent::HistoryPinsUpdated { request: actual, messages, .. }) = receiver.recv().await &&
                    actual == request && predicate(&messages)
                { return messages; }
            }
        }).await.expect("authoritative pin reconciliation did not arrive")
    }

    let fixture = Fixture::new().await;
    let room = room_id!("!a:example.org").to_owned();
    fixture.sync("pins-initial", (0..600).map(|index| {
        let mut message = event(&format!("$pin-{index}"), index, if index == 0 { "original pinned body" } else { "history" });
        if index == 1 { message["content"] = json!({"msgtype":"m.image","body":"pin.png","url":"mxc://example.org/pin-image","info":{"mimetype":"image/png","size":20,"w":2,"h":2}}); }
        message
    }).collect(), vec![], true).await;
    fixture.wait_event(&room, event_id!("$pin-599")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.select_history_view(room.clone(), None);
    wait_model(&store, |app| app.history.committed_generation.is_some()).await;
    store.lock().await.application.focus_history_event(room.clone(), None, event_id!("$pin-400").to_owned());
    let generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
    assert!(store.lock().await.application.rooms[&room].get_event(event_id!("$pin-0")).is_none());
    let (sender, mut receiver) = tokio::sync::mpsc::channel(8);
    let mut pins = crate::backend::runtime::history_pins::Service::start(fixture.client.clone(), &store, Publisher::new(PinSink(sender)));
    let view = ViewKey { room: room.to_string(), thread: None };
    pins.request(view.clone(), 1, vec!["$pin-0".into(), "$pin-1".into()]);
    let initial = matching_pin(&mut receiver, 1, |messages| messages.first().is_some_and(|message| message.body == "original pinned body")).await;
    {
        let locked = store.lock().await;
        let info = &locked.application.rooms[&room];
        assert!(info.get_event(event_id!("$pin-0")).is_some(), "visible pins support ordinary event actions");
        assert!(!info.timeline_positions.contains_key(event_id!("$pin-0")), "pins never become timeline or receipt ordering positions");
        let image = initial.iter().find(|item| item.id.as_deref() == Some("$pin-1")).and_then(|item| item.image.as_ref()).unwrap();
        crate::backend::runtime::validate_image(&locked, Some(&view), &crate::backend::model::ImageTarget::new(room.to_string(), "$pin-1"), image, false).unwrap();
    }

    // A failed cross-view focus can clear semantic pins and restore the same
    // desired generation before the observer sees an intermediate revision.
    // Ownership changes must still trigger a cache-only semantic refresh.
    {
        let mut locked = store.lock().await;
        let previous = locked.application.history.request.clone();
        let failed = locked.application.focus_history_event(room.clone(), Some(event_id!("$unavailable-thread").to_owned()), event_id!("$pin-400").to_owned());
        assert!(locked.application.rooms[&room].history_pins.is_empty());
        locked.application.restore_failed_focus(failed, previous);
    }
    wait_model(&store, |app| app.rooms[&room].history_pins.contains_key(event_id!("$pin-0"))).await;

    let mut edit = event("$pin-edit", 700, "* updated pin");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"edited PRIVATE_PIN_SPOILER", "format":"org.matrix.custom.html", "formatted_body":"edited <span data-mx-spoiler>PRIVATE_PIN_SPOILER</span>"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$pin-0"});
    fixture.sync("pins-edit", vec![edit], vec![], false).await;
    let edited = matching_pin(&mut receiver, 1, |messages| messages.first().is_some_and(|message| message.metadata.edited && message.body.contains("edited"))).await;
    assert!(edited[0].rich_body.is_some(), "edited HTML must use the ordinary formatted projection");
    assert!(!edited[0].body.contains("PRIVATE_PIN_SPOILER"), "concealed text must not become plain bridge content");
    assert!(!store.lock().await.application.rooms[&room].timeline_positions.contains_key(event_id!("$pin-0")), "pin refresh is not a second timeline writer");
    let own = store.lock().await.application.settings.user_id.clone();
    fixture.sync("pins-react", vec![json!({"type":"m.reaction","event_id":"$pin-own-reaction","sender":own,"origin_server_ts":700,"content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$pin-0","key":"👍"}}})], vec![], false).await;
    matching_pin(&mut receiver, 1, |messages| messages.first().is_some_and(|message| message.reaction_details.iter().any(|reaction| reaction.own))).await;
    assert!(store.lock().await.application.rooms[&room].user_reactions_contains(&own, event_id!("$pin-0"), "👍"));
    fixture.sync("pins-unreact", vec![json!({"type":"m.room.redaction","event_id":"$pin-own-unreact","sender":own,"origin_server_ts":701,"redacts":"$pin-own-reaction","content":{}})], vec![], false).await;
    matching_pin(&mut receiver, 1, |messages| messages.first().is_some_and(|message| message.reaction_details.is_empty())).await;
    assert!(!store.lock().await.application.rooms[&room].user_reactions_contains(&own, event_id!("$pin-0"), "👍"));

    fixture.sync("pins-redact", vec![json!({"type":"m.room.redaction","event_id":"$pin-redaction","sender":"@remote:example.org","origin_server_ts":701,"redacts":"$pin-0","content":{}})], vec![], false).await;
    let redacted = matching_pin(&mut receiver, 1, |messages| messages.first().is_some_and(|message| !message.metadata.edited && !message.body.contains("original pinned body") && !message.body.contains("edited"))).await;
    assert!(!format!("{redacted:?}").contains("PRIVATE_PIN_SPOILER"));
    fixture.server.abort();
    pins.request(view.clone(), 2, vec!["$pin-0".into()]);
    matching_pin(&mut receiver, 2, |messages| messages.first().is_some_and(|message| !message.body.contains("original pinned body") && !message.body.contains("edited"))).await;
    pins.request(view.clone(), 3, Vec::new());
    assert!(pins.is_idle_for_test(), "an empty visible set must stop room refresh work");
    wait_model(&store, |app| app.rooms[&room].history_pins.is_empty()).await;
    pins.request(view.clone(), 4, vec!["$pin-missing".into()]);
    matching_pin(&mut receiver, 4, |messages| messages.is_empty()).await;
    pins.request(view.clone(), 5, vec!["invalid".into(), "x".repeat(1025)]);
    assert!(pins.is_idle_for_test(), "a fully filtered set is also an idle selection");
    assert!(store.lock().await.application.rooms[&room].history_pins.is_empty(), "expired/missing pins release semantic payloads too");
    pins.shutdown().await;
    stop.stop();
    task.await.unwrap();
}

#[tokio::test]
async fn visible_thread_history_pin_keeps_its_scope_after_canonical_redaction() {
    use crate::backend::model::{BackendEvent, ViewKey};
    use crate::backend::publish::{EventSink, PublishError, Publisher};
    struct PinSink(tokio::sync::mpsc::Sender<BackendEvent>);
    impl EventSink for PinSink {
        fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
            self.0.try_send(event).map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => PublishError::Full,
                tokio::sync::mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
            })
        }
        fn bell(&self) -> Result<(), PublishError> { Ok(()) }
    }
    let fixture = Fixture::with_threading(true).await;
    let room = room_id!("!a:example.org").to_owned();
    let root = event_id!("$pin-thread-root").to_owned();
    let mut events = vec![event(root.as_str(), 0, "root")];
    events.extend((0..400).map(|index| {
        let mut message = event(&format!("$pin-thread-{index}"), index + 1, "thread pin body");
        message["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true});
        message
    }));
    fixture.sync("thread-pins", events, vec![], true).await;
    fixture.wait_event(&room, event_id!("$pin-thread-399")).await;
    let store = controller_store(&fixture).await;
    let (stop, task) = start_controller(&fixture, &store).await;
    store.lock().await.application.focus_history_event(room.clone(), Some(root.clone()), event_id!("$pin-thread-399").to_owned());
    let generation = store.lock().await.application.history.generation;
    wait_model(&store, |app| app.history.committed_generation == Some(generation)).await;
    assert!(!store.lock().await.application.rooms[&room].timeline_positions.contains_key(event_id!("$pin-thread-0")));
    let (sender, mut receiver) = tokio::sync::mpsc::channel(8);
    let mut pins = crate::backend::runtime::history_pins::Service::start(fixture.client.clone(), &store, Publisher::new(PinSink(sender)));
    pins.request(ViewKey { room: room.to_string(), thread: Some(root.to_string()) }, 8, vec!["$pin-thread-0".into()]);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(BackendEvent::HistoryPinsUpdated { request: 8, messages, .. }) = receiver.recv().await &&
                messages.first().is_some_and(|message| message.body == "thread pin body")
            { break; }
        }
    }).await.unwrap();
    fixture.sync("redacted-thread-pin", vec![json!({"type":"m.room.redaction","event_id":"$pin-thread-redact","sender":"@remote:example.org","origin_server_ts":1000,"redacts":"$pin-thread-0","content":{}})], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(BackendEvent::HistoryPinsUpdated { request: 8, messages, .. }) = receiver.recv().await &&
                messages.first().is_some_and(|message| message.id.as_deref() == Some("$pin-thread-0") && !message.body.contains("thread pin body"))
            { break; }
        }
    }).await.expect("known canonical-redacted thread pin must remain a scoped tombstone");
    let locked = store.lock().await;
    let info = &locked.application.rooms[&room];
    assert_eq!(info.get_receipt_thread(event_id!("$pin-thread-0")), Some(ReceiptThread::Thread(root)));
    assert!(!info.timeline_positions.contains_key(event_id!("$pin-thread-0")));
    assert!(info.history_pins.len() <= 128);
    drop(locked);
    pins.shutdown().await;
    assert!(store.lock().await.application.rooms[&room].history_pins.is_empty());
    stop.stop();
    task.await.unwrap();
}
