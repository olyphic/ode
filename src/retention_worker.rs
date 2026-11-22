//! The SDK owns event history. This worker only owns a bounded live projection and
//! a finite number of already-admitted transitions that must settle on shutdown.
use matrix_sdk::event_cache::{EventFocusThreadMode, EventFocusedCache};

use super::*;
use crate::base::{HistoryAction, HistoryRequest};

const MAX_TRANSITIONS: usize = 4;

fn request_matches(app: &ChatStore, request: &HistoryRequest) -> bool {
    app.history
        .request
        .as_ref()
        .is_some_and(|current| current.generation == request.generation)
}

async fn project(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    mut events: Vec<TimelineEvent>,
    historical: bool,
    has_newer: bool,
    reached_start: bool,
) {
    if !request_matches(&store.lock().await.application, request) {
        return;
    }
    if let Some(root) = &request.view.thread {
        if !events.iter().any(|event| event.event_id() == Some(root)) {
            // One explicit context anchor is outside the conversation window bound.
            // Fetch through the SDK and persist its authoritative result for later reloads.
            if let Ok(anchor) = room.load_or_fetch_event(root, None).await {
                if let Ok((cache, _)) = room.event_cache().await {
                    let _ = cache.remember_context_events([anchor.clone()]).await;
                }
                events.insert(0, anchor);
            }
        }
    }
    project_cached_timeline_generation(
        room,
        store,
        events,
        Some(request.generation),
        Some((historical, has_newer, reached_start)),
    )
    .await;
}

async fn focused(
    client: &Client,
    request: &HistoryRequest,
    anchor: &EventId,
    count: u16,
) -> matrix_sdk::event_cache::Result<EventFocusedCache> {
    if let Some(root) = &request.view.thread {
        client
            .event_cache()
            .event_focused_in_thread(&request.view.room, anchor, root, count)
            .await
            .map(|(cache, _)| cache)
    } else {
        client
            .event_cache()
            .event_focused(&request.view.room, anchor, EventFocusThreadMode::Automatic, count)
            .await
            .map(|(cache, _)| cache)
    }
}

async fn drive(
    client: Client,
    store: AsyncProgramStore,
    request: HistoryRequest,
    stop: WorkerStop,
) -> OdeResult<()> {
    let Some(room) = client.get_room(&request.view.room) else {
        return Ok(());
    };
    let limit = store.lock().await.application.history_window_limit();
    match &request.action {
        HistoryAction::Latest => {
            let (cache, _keep_alive) = room.event_cache().await?;
            let (initial, mut receiver) = cache.subscribe().await?;
            let mut events: eyeball_im::Vector<_> = initial.into_iter().collect();
            let mut status = cache.pagination().status();
            let mut needs_projection = true;
            loop {
                if stop.stopped() {
                    return Ok(());
                }
                if needs_projection {
                    if cache.compact_live_cache(limit).await? {
                        let (snapshot, replacement) = cache.subscribe().await?;
                        receiver = replacement;
                        events = snapshot.into_iter().collect();
                    }
                    let visible = events
                        .iter()
                        .rev()
                        .take(limit)
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    project(
                        &room,
                        &store,
                        &request,
                        visible,
                        false,
                        false,
                        matches!(status.get(), PaginationStatus::Idle { hit_timeline_start: true }),
                    )
                    .await;
                    needs_projection = false;
                }
                let received = tokio::select! {
                    _ = stop.cancelled() => return Ok(()),
                    value = receiver.recv() => value,
                    value = status.next() => {
                        let Some(value) = value else { return Ok(()); };
                        let reached = matches!(value, PaginationStatus::Idle { hit_timeline_start: true });
                        let mut locked = store.lock().await;
                        if request_matches(&locked.application, &request)
                            && locked.application.rooms.get(room.room_id()).is_some_and(|info| info.reached_timeline_start != reached) {
                            locked.application.rooms.get_mut(room.room_id()).unwrap().reached_timeline_start = reached;
                        }
                        continue;
                    }
                };
                match received {
                    Ok(RoomEventCacheUpdate::UpdateTimelineEvents(update)) => {
                        let appended = apply_timeline_diffs(&mut events, update.diffs);
                        let handled = match appended {
                            Some(appended) if events.len() <= limit => {
                                append_cached_timeline_generation(
                                    &room,
                                    &store,
                                    appended,
                                    Some(request.generation),
                                )
                                .await
                            },
                            _ => false,
                        };
                        needs_projection = !handled;
                    },
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let (snapshot, replacement) = cache.subscribe().await?;
                        receiver = replacement;
                        events = snapshot.into_iter().collect();
                        needs_projection = true;
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                }
            }
        },
        HistoryAction::Older(_) | HistoryAction::Newer => {
            let anchor = match &request.action {
                HistoryAction::Older(Some(anchor)) => Some(anchor.clone()),
                _ => {
                    let locked = store.lock().await;
                    let messages = locked
                        .application
                        .rooms
                        .get(&request.view.room)
                        .and_then(|info| info.get_thread(request.view.thread.as_deref()));
                    messages.and_then(|messages| {
                        let key = if matches!(request.action, HistoryAction::Newer) {
                            messages.keys().next_back()
                        } else {
                            messages.keys().next()
                        }?;
                        match &key.id {
                            MessageId::Origin(id) => Some(id.clone()),
                            _ => None,
                        }
                    })
                },
            };
            let Some(anchor) = anchor.or_else(|| request.view.thread.clone()) else {
                return Ok(());
            };
            // A fresh bounded SDK view replaces the previous one only after context succeeds.
            let count = (limit / 2).min(u16::MAX as usize) as u16;
            let cache = focused(&client, &request, &anchor, count).await?;
            if stop.stopped() {
                return Ok(());
            }
            for _ in 0..16 {
                if stop.stopped() {
                    return Ok(());
                }
                let page = if matches!(request.action, HistoryAction::Newer) {
                    cache.paginate_forwards(MIN_MSG_LOAD).await?
                } else {
                    cache.paginate_backwards(MIN_MSG_LOAD).await?
                };
                if page.hit_end_of_timeline || !page.events.is_empty() {
                    break;
                }
            }
            let (initial, mut receiver) = cache.subscribe().await?;
            let mut events: eyeball_im::Vector<_> = initial.into_iter().collect();
            loop {
                if stop.stopped() {
                    return Ok(());
                }
                let visible = events.iter().take(limit).cloned().collect();
                project(
                    &room,
                    &store,
                    &request,
                    visible,
                    true,
                    !cache.hit_timeline_end().await?,
                    cache.hit_timeline_start().await?,
                )
                .await;
                match stop.idle(receiver.recv()).await {
                    Some(Ok(update)) => {
                        if matches!(update.origin, matrix_sdk::event_cache::EventsOrigin::Cache) {
                            events = cache.events().await?.into_iter().collect();
                        } else {
                            apply_timeline_diffs(&mut events, update.diffs);
                        }
                    },
                    Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                        let (snapshot, replacement) = cache.subscribe().await?;
                        receiver = replacement;
                        events = snapshot.into_iter().collect();
                    },
                    _ => return Ok(()),
                }
            }
        },
    }
}

pub(super) async fn run(
    client: &Client,
    store: &AsyncProgramStore,
    mut updates: tokio::sync::broadcast::Receiver<RoomEventCacheGenericUpdate>,
    stop: &WorkerStop,
) {
    let notify = store.lock().await.application.history.notifier();
    let mut tasks = tokio::task::JoinSet::new();
    let mut current: Option<(u64, WorkerStop)> = None;
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    loop {
        let (request, released) = {
            let mut locked = store.lock().await;
            let request = locked.application.history.request.clone();
            let released = if locked.application.history.recent.len() >
                locked.application.settings.tunables.history.cached_rooms
            {
                locked.application.release_dormant_history()
            } else {
                Vec::new()
            };
            (request, released)
        };
        // Large message/member trees are destroyed outside the UI lock.
        drop(released);
        if let Some(request) = request {
            if current
                .as_ref()
                .is_none_or(|(generation, _)| *generation != request.generation)
            {
                if let Some((_, previous)) = current.take() {
                    previous.stop();
                }
                if tasks.len() < MAX_TRANSITIONS && !stop.stopped() {
                    let task_stop = WorkerStop::default();
                    current = Some((request.generation, task_stop.clone()));
                    let client = client.clone();
                    let store = store.clone();
                    tasks.spawn(async move {
                        let result =
                            drive(client.clone(), store.clone(), request.clone(), task_stop).await;
                        if let Err(error) = result {
                            let mut locked = store.lock().await;
                            if request_matches(&locked.application, &request) {
                                locked.application.draw_error =
                                    Some(format!("Could not load history: {error}"));
                            }
                        }
                        let _ =
                            client.event_cache().release_unused_focused(&request.view.room).await;
                    });
                }
            }
        }
        // Dormant SDK buffers can be re-opened from durable cache. Refusal means an
        // admitted task or observer still owns it; retry after it naturally settles.
        for room in client.joined_rooms() {
            let active = store
                .lock()
                .await
                .application
                .history
                .request
                .as_ref()
                .is_some_and(|r| r.view.room == room.room_id());
            if !active {
                let _ = client.event_cache().release_room_memory(room.room_id()).await;
            }
        }
        if stop.stopped() {
            if let Some((_, current)) = current.take() {
                current.stop();
            }
            while tasks.join_next().await.is_some() {}
            return;
        }
        tokio::select! {
            _ = stop.cancelled() => {},
            _ = notify.notified() => {},
            _ = retry.tick() => {},
            _ = tasks.join_next(), if !tasks.is_empty() => {},
            event = updates.recv() => { if event.is_err_and(|error| matches!(error, tokio::sync::broadcast::error::RecvError::Closed)) { return; } }
        }
    }
}
