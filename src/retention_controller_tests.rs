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
        info.get_event(event_id!("$a350")).is_some(),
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
    let (focus, _) = fixture
        .client
        .event_cache()
        .event_focused(
            room_id!("!a:example.org"),
            event_id!("$focus"),
            matrix_sdk::event_cache::EventFocusThreadMode::Automatic,
            128,
        )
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
            .any(|event| event.event_id().as_deref() == Some(event_id!("$focus-edit")))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    drop(receiver);
}
