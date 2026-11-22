use super::*;

async fn ids(cache: &matrix_sdk::event_cache::EventFocusedCache) -> Vec<String> {
    cache
        .events()
        .await
        .unwrap()
        .iter()
        .filter_map(|event| event.event_id().map(ToString::to_string))
        .collect()
}

#[tokio::test]
async fn durable_middle_focus_and_both_local_cursors_work_after_the_server_is_gone() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..1_000)
                .map(|index| event(&format!("$m{index}"), index, "durable history"))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$m999")).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fixture
            .client
            .event_cache()
            .release_room_memory(room_id!("!a:example.org"))
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("transient SDK observers should release the inactive room");
    fixture.server.abort();
    let (focus, _handles) = tokio::time::timeout(
        Duration::from_secs(2),
        fixture.client.event_cache().event_focused(
            room_id!("!a:example.org"),
            event_id!("$m500"),
            EventFocusThreadMode::Automatic,
            10,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ids(&focus).await, (495..=505).map(|i| format!("$m{i}")).collect::<Vec<_>>());
    assert!(!focus.hit_timeline_start().await.unwrap());
    assert!(!focus.hit_timeline_end().await.unwrap());
    for _ in 0..3 {
        let page = tokio::time::timeout(Duration::from_secs(2), focus.paginate_backwards(80))
            .await
            .unwrap()
            .unwrap();
        assert!(!page.hit_end_of_timeline);
    }
    for _ in 0..4 {
        let page = tokio::time::timeout(Duration::from_secs(2), focus.paginate_forwards(80))
            .await
            .unwrap()
            .unwrap();
        assert!(!page.hit_end_of_timeline);
    }
    assert_eq!(ids(&focus).await, (255..=825).map(|i| format!("$m{i}")).collect::<Vec<_>>());
    focus.reset_window(10).await.unwrap();
    assert_eq!(ids(&focus).await.len(), 11, "same registry key must not retain the expanded view");
    let previous = focus.paginate_backwards(1_000).await.unwrap();
    assert!(!previous.hit_end_of_timeline, "the durable backward Gap is still a real boundary");
    assert!(!focus.hit_timeline_start().await.unwrap());
    let next = focus.paginate_forwards(1_000).await.unwrap();
    assert!(next.hit_end_of_timeline);
    assert!(focus.hit_timeline_end().await.unwrap());
    let before = ids(&focus).await;
    assert_eq!(before, (0..1_000).map(|i| format!("$m{i}")).collect::<Vec<_>>());
    assert!(
        tokio::time::timeout(Duration::from_secs(2), focus.paginate_backwards(10))
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(ids(&focus).await, before, "offline gap failure must preserve the loaded history");
    assert!(fixture.gates.page_requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn local_exhaustion_continues_with_the_actual_durable_gap_token() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            (0..300)
                .map(|index| event(&format!("$m{index}"), index, "durable history"))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$m299")).await;
    let (focus, _handles) = fixture
        .client
        .event_cache()
        .event_focused(
            room_id!("!a:example.org"),
            event_id!("$m150"),
            EventFocusThreadMode::Automatic,
            2,
        )
        .await
        .unwrap();
    assert!(fixture.gates.page_requests.lock().unwrap().is_empty());
    focus.paginate_backwards(300).await.unwrap();
    assert!(!focus.hit_timeline_start().await.unwrap());
    assert!(fixture.gates.page_requests.lock().unwrap().is_empty());
    focus.paginate_backwards(3).await.unwrap();
    let requests = fixture.gates.page_requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let uri = requests[0].split_whitespace().nth(1).unwrap();
    let query = url::Url::parse(&format!("http://fixture.invalid{uri}")).unwrap();
    assert!(query.query_pairs().any(|(key, value)| key == "from" && value == "old"));
    assert!(query.query_pairs().any(|(key, value)| key == "dir" && value == "b"));
}

#[tokio::test]
async fn live_thread_compaction_preserves_new_replies_and_unused_registry_release_preserves_disk() {
    let fixture = Fixture::with_threading(true).await;
    let reply = |index| {
        let mut value = event(&format!("$reply{index}"), index, "thread reply");
        value["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
        value
    };
    let initial = std::iter::once(event("$root", 0, "thread root"))
        .chain((1..=1_000).map(reply))
        .collect();
    fixture.sync("first", initial, vec![], true).await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$root")).await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .thread(room_id!("!a:example.org"), event_id!("$root"))
        .await
        .unwrap();
    let (_, receiver) = cache.subscribe().await.unwrap();
    let (_, pin) = cache.subscribe().await.unwrap();
    assert!(!cache.compact_live_cache(256).await.unwrap());
    drop(pin);
    fixture.gates.page.store(true, Ordering::SeqCst);
    let pagination = cache.pagination();
    let pending = tokio::spawn(async move { pagination.run_backwards_once(3).await });
    tokio::time::timeout(Duration::from_secs(5), fixture.gates.page_seen.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert!(
        !cache.compact_live_cache(256).await.unwrap(),
        "an admitted real SDK relations request must pin compaction until settlement"
    );
    fixture.gates.page_release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    fixture.gates.page.store(false, Ordering::SeqCst);
    assert!(cache.compact_live_cache(256).await.unwrap());
    let (snapshot, mut replacement) = cache.subscribe().await.unwrap();
    drop(receiver);
    assert!((256..=383).contains(&snapshot.len()));
    assert_eq!(snapshot.last().unwrap().event_id(), Some(event_id!("$reply1000")));
    assert!(!cache.hit_timeline_start().await.unwrap(), "unloaded root must not imply EOF");
    let mut events: eyeball_im::Vector<_> = snapshot.into_iter().collect();
    fixture.sync("second", vec![reply(1_001)], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let matrix_sdk::event_cache::ThreadEventCacheUpdate::UpdateTimelineEvents(update) =
                replacement.recv().await.unwrap()
            {
                apply_timeline_diffs(&mut events, update.diffs);
                if events.back().and_then(|event| event.event_id()) == Some(event_id!("$reply1001"))
                {
                    break;
                }
            }
        }
    })
    .await
    .expect("a compacted live thread must keep appending new sync replies");
    let numbers: Vec<_> = events
        .iter()
        .filter_map(|event| event.event_id())
        .map(|id| id.as_str().strip_prefix("$reply").unwrap().parse::<u32>().unwrap())
        .collect();
    assert!(numbers.windows(2).all(|pair| pair[0] + 1 == pair[1]));
    assert_eq!(numbers.last(), Some(&1_001));
    drop(cache);
    assert_eq!(
        fixture
            .client
            .event_cache()
            .release_unused_threads(room_id!("!a:example.org"))
            .await
            .unwrap(),
        0,
        "a receiver alone still owns the thread view"
    );
    drop(replacement);
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture
            .client
            .event_cache()
            .release_unused_threads(room_id!("!a:example.org"))
            .await
            .unwrap() ==
            0
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (reopened, _handles) = fixture
        .client
        .event_cache()
        .thread(room_id!("!a:example.org"), event_id!("$root"))
        .await
        .unwrap();
    let (snapshot, _receiver) = reopened.subscribe().await.unwrap();
    assert_eq!(
        snapshot.last().unwrap().event_id(),
        Some(event_id!("$reply1001")),
        "releasing only the registry must retain encrypted durable thread history"
    );
}

fn threaded_event(index: u64) -> Value {
    let mut value = event(&format!("$reply{index}"), index, "thread reply");
    value["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
    value
}

#[tokio::test]
async fn limited_sync_omitted_thread_refreshes_newest_relations_without_discarding_durable_history()
{
    let fixture = Fixture::with_threading(true).await;
    fixture
        .sync(
            "first",
            std::iter::once(event("$root", 0, "root"))
                .chain((1..=300).map(threaded_event))
                .collect(),
            vec![],
            true,
        )
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$root")).await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .thread(room_id!("!a:example.org"), event_id!("$root"))
        .await
        .unwrap();
    let (mut cached, mut updates) = cache.subscribe().await.unwrap();
    // Unobserved SDK threads intentionally reload only their latest chunk.
    // Hold the observer while more live replies arrive to establish a genuinely
    // large loaded view, independently of the initial durable chunk topology.
    fixture
        .sync("cached-tail", (301..=500).map(threaded_event).collect(), vec![], false)
        .await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if cached.len() >= 200 &&
                cached.last().and_then(|event| event.event_id()) == Some(event_id!("$reply500"))
            {
                break;
            }
            let _ = updates.recv().await.unwrap();
            (cached, updates) = cache.subscribe().await.unwrap();
        }
    })
    .await
    .expect("held observer must retain the added live thread tail");
    assert!(cached.len() >= 200, "cached cardinality alone must not skip a newest refresh");
    assert!(
        fixture.gates.page_requests.lock().unwrap().is_empty(),
        "the stale-cache precondition must use live SDK delivery without history HTTP"
    );
    let mut unrelated = joined(vec![event("$unrelated", 600, "not in thread")], false);
    unrelated["timeline"]["limited"] = json!(true);
    fixture
        .sync
        .send(json!({"next_batch":"limited","rooms":{"join":{"!a:example.org":unrelated}}}))
        .await
        .unwrap();
    fixture
        .client
        .sync_once(SyncSettings::default().token("first".to_owned()).timeout(Duration::ZERO))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if matches!(
                updates.recv().await.unwrap(),
                matrix_sdk::event_cache::ThreadEventCacheUpdate::RefreshNeeded
            ) {
                break;
            }
        }
    })
    .await
    .expect("an omitted thread must receive limited-room invalidation");
    assert!(cache.latest_refresh_needed().await.unwrap());
    *fixture.gates.relations_body.lock().unwrap() = json!({
        "chunk":[threaded_event(502),threaded_event(501),threaded_event(500),threaded_event(499)],
        "next_batch":"relations-before-499"
    });
    cache.refresh_latest(4).await.unwrap();
    assert!(!cache.latest_refresh_needed().await.unwrap());
    let (fresh, _receiver) = cache.subscribe().await.unwrap();
    assert_eq!(fresh.last().unwrap().event_id(), Some(event_id!("$reply502")));
    assert!(
        cache
            .find_event_with_relations(event_id!("$reply1"), None)
            .await
            .unwrap()
            .is_some(),
        "newest refresh must retain the existing durable corridor"
    );
    let requests = fixture.gates.page_requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let uri = requests[0].split_whitespace().nth(1).unwrap();
    let query = url::Url::parse(&format!("http://fixture.invalid{uri}")).unwrap();
    assert!(
        !query.query_pairs().any(|(key, _)| key == "from"),
        "newest relations starts without a borrowed cursor"
    );
    fixture.server.abort();
    assert!(cache.refresh_latest(4).await.is_err());
    let (unchanged, _receiver) = cache.subscribe().await.unwrap();
    assert_eq!(
        fresh.iter().filter_map(|event| event.event_id()).collect::<Vec<_>>(),
        unchanged.iter().filter_map(|event| event.event_id()).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn held_newest_thread_response_cannot_reorder_a_concurrent_live_sync() {
    let fixture = Fixture::with_threading(true).await;
    fixture
        .sync("first", vec![event("$root", 0, "root"), threaded_event(1)], vec![], true)
        .await;
    fixture.wait_event(room_id!("!a:example.org"), event_id!("$root")).await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .thread(room_id!("!a:example.org"), event_id!("$root"))
        .await
        .unwrap();
    let (_, mut updates) = cache.subscribe().await.unwrap();
    *fixture.gates.relations_body.lock().unwrap() =
        json!({"chunk":[threaded_event(2)],"next_batch":"older-relations"});
    fixture.gates.page.store(true, Ordering::SeqCst);
    let pending = tokio::spawn({
        let cache = cache.clone();
        async move { cache.refresh_latest(4).await }
    });
    tokio::time::timeout(Duration::from_secs(5), fixture.gates.page_seen.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    fixture.sync("second", vec![threaded_event(3)], vec![], false).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let _ = updates.recv().await.unwrap();
            let (events, _) = cache.subscribe().await.unwrap();
            if events.last().and_then(|event| event.event_id()) == Some(event_id!("$reply3")) {
                break;
            }
        }
    })
    .await
    .unwrap();
    fixture.gates.page_release.add_permits(1);
    let result = tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        result,
        Err(matrix_sdk::event_cache::EventCacheError::FocusChangedDuringRequest)
    ));
    let (events, _receiver) = cache.subscribe().await.unwrap();
    assert_eq!(events.last().unwrap().event_id(), Some(event_id!("$reply3")));
    assert!(!events.iter().any(|event| event.event_id() == Some(event_id!("$reply2"))));
}
