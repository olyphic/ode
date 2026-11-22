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
