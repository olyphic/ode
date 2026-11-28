//! The SDK owns event history. This worker only owns a bounded live projection and
//! a finite number of already-admitted transitions that must settle on shutdown.
use matrix_sdk::event_cache::{EventFocusThreadMode, EventFocusedCache};

use super::*;
use crate::base::{HistoryAction, HistoryRequest};

const MAX_TRANSITIONS: usize = 4;

fn supported_overlay_relation(event_type: &str, relation: &str) -> bool {
    match relation {
        "m.replace" => {
            matches!(
                event_type,
                "m.room.message" | "m.poll.start" | "org.matrix.msc3381.poll.start"
            )
        },
        "m.annotation" => event_type == "m.reaction",
        "m.reference" => {
            matches!(
                event_type,
                "m.poll.response" |
                    "m.poll.end" |
                    "org.matrix.msc3381.poll.response" |
                    "org.matrix.msc3381.poll.end"
            )
        },
        _ => false,
    }
}

/// Keep historical navigation positions separate from live relations affecting
/// those positions. Focused SDK snapshots append their bounded relation cache
/// after the context corridor, so truncating the combined list loses new edits.
pub(super) fn historical_projection_events(
    room: &MatrixRoom,
    mut events: Vec<TimelineEvent>,
    relations: Vec<TimelineEvent>,
    limit: usize,
    root: Option<&EventId>,
) -> (Vec<TimelineEvent>, Vec<TimelineEvent>) {
    let mut remainder = events.split_off(events.len().min(limit));
    remainder.extend(relations);
    let mut anchors = events
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect::<HashSet<_>>();
    anchors.extend(root.map(ToOwned::to_owned));
    let rules = room.clone_info().room_version_rules_or_default();
    let candidates = remainder
        .into_iter()
        .filter_map(|event| {
            let id = event.event_id()?;
            let event_type = event.raw().get_field::<String>("type").ok().flatten()?;
            if event
                .raw()
                .get_field::<serde_json::Value>("state_key")
                .ok()
                .flatten()
                .is_some()
            {
                return None;
            }
            let target = matrix_sdk_base::serde_helpers::extract_redaction_target(
                event.raw(),
                &rules.redaction,
            )
            .or_else(|| {
                matrix_sdk::event_cache::retained_relation(&event)
                    .filter(|relation| {
                        supported_overlay_relation(&event_type, &relation.relation_type)
                    })
                    .map(|relation| relation.target)
            })
            .or_else(|| {
                let content =
                    event.raw().get_field::<serde_json::Value>("content").ok().flatten()?;
                let relation = content.get("m.relates_to")?;
                supported_overlay_relation(&event_type, relation.get("rel_type")?.as_str()?)
                    .then(|| relation.get("event_id")?.as_str()?.try_into().ok())
                    .flatten()
            })?;
            Some((id.to_owned(), target, event))
        })
        .collect::<Vec<_>>();
    let targets = candidates
        .iter()
        .map(|(id, target, _)| (id, target))
        .collect::<HashMap<_, _>>();
    let mut resolved = HashMap::<&OwnedEventId, bool>::new();
    for (id, _, _) in &candidates {
        let mut cursor = id;
        let mut path = Vec::new();
        let mut visiting = HashSet::new();
        let belongs = loop {
            if anchors.contains(cursor) {
                break true;
            }
            if let Some(belongs) = resolved.get(cursor) {
                break *belongs;
            }
            if !visiting.insert(cursor) {
                break false;
            }
            path.push(cursor);
            let Some(target) = targets.get(cursor) else {
                break false;
            };
            cursor = target;
        };
        for id in path {
            resolved.insert(id, belongs);
        }
    }
    // The SDK's related-event cache has a separate bound. Enforce an explicit
    // projection bound too, keeping newest eligible relations in SDK order.
    let overlay_limit = limit.max(256).saturating_mul(2);
    let eligible = candidates
        .iter()
        .map(|(id, _, _)| resolved.get(id).copied().unwrap_or(false))
        .collect::<Vec<_>>();
    drop(targets);
    drop(resolved);
    let mut overlay = candidates
        .into_iter()
        .zip(eligible)
        .rev()
        .filter_map(|((_, _, event), belongs)| belongs.then_some(event))
        .take(overlay_limit)
        .collect::<Vec<_>>();
    overlay.reverse();
    (events, overlay)
}

fn request_matches(app: &ChatStore, request: &HistoryRequest) -> bool {
    app.history
        .request
        .as_ref()
        .is_some_and(|current| current.generation == request.generation)
}

fn projection_matches(app: &ChatStore, request: &HistoryRequest) -> bool {
    request_matches(app, request) || app.history.committed_generation == Some(request.generation)
}

async fn project(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    projection: (Vec<TimelineEvent>, Vec<TimelineEvent>),
    historical: bool,
    has_newer: bool,
    reached_start: bool,
) {
    let locked = store.lock().await;
    if !projection_matches(&locked.application, request) {
        return;
    }
    let limit = locked.application.history_window_limit();
    drop(locked);
    let (mut events, relations) = projection;
    let overlay = if historical {
        let selected = historical_projection_events(
            room,
            events,
            relations,
            limit,
            request.view.thread.as_deref(),
        );
        events = selected.0;
        selected.1
    } else {
        Vec::new()
    };
    if let Some(root) = &request.view.thread &&
        !events.iter().any(|event| event.event_id() == Some(root))
    {
        // One explicit context anchor is outside the conversation window bound.
        // Fetch through the SDK and persist its authoritative result for later reloads.
        if let Ok(anchor) = room.load_or_fetch_event(root, None).await {
            if let Ok((cache, _)) = room.event_cache().await {
                let _ = cache.remember_context_events([anchor.clone()]).await;
            }
            events.insert(0, anchor);
        }
    }
    project_cached_timeline_generation_with_overlay(
        room,
        store,
        events,
        Some(request.generation),
        Some((historical, has_newer, reached_start)),
        request.view.thread.clone(),
        overlay,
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
            .event_focused(&request.view.room, anchor, EventFocusThreadMode::Room, count)
            .await
            .map(|(cache, _)| cache)
    }
}

async fn publish_cached_thread_notice(
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    error: &matrix_sdk::event_cache::EventCacheError,
) {
    let mut locked = store.lock().await;
    if projection_matches(&locked.application, request) {
        locked.application.draw_error =
            Some(format!("Showing cached thread history. Latest could not refresh: {error}"));
    }
}

async fn drive_thread_latest(
    client: &Client,
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    stop: &WorkerStop,
    limit: usize,
) -> OdeResult<()> {
    use matrix_sdk::event_cache::ThreadEventCacheUpdate;
    let root = request.view.thread.as_ref().expect("thread latest request");
    let (cache, _keep_alive) = client.event_cache().thread(room.room_id(), root).await?;
    let (initial, mut receiver) = cache.subscribe().await?;
    let mut events: eyeball_im::Vector<_> = initial.into_iter().collect();
    let mut fresh = match cache.refresh_latest(limit.min(200) as u16).await {
        Ok(()) => true,
        Err(error) => {
            let (snapshot, replacement) = cache.subscribe().await?;
            receiver = replacement;
            events = snapshot.into_iter().collect();
            if events.is_empty() {
                return Err(error.into());
            }
            publish_cached_thread_notice(store, request, &error).await;
            false
        },
    };
    if fresh {
        let (snapshot, replacement) = cache.subscribe().await?;
        receiver = replacement;
        events = snapshot.into_iter().collect();
    }
    for _ in 0..16 {
        if stop.stopped() {
            return Ok(());
        }
        if !fresh || events.len() >= limit.min(200) || cache.hit_timeline_start().await? {
            break;
        }
        // SDK ThreadPagination's own status is not shared. An extra subscriber
        // protects every admitted page from application compaction until settlement.
        let (_, pagination_pin) = cache.subscribe().await?;
        let outcome = cache.pagination().run_backwards_once(MIN_MSG_LOAD).await?;
        drop(pagination_pin);
        let (snapshot, replacement) = cache.subscribe().await?;
        receiver = replacement;
        events = snapshot.into_iter().collect();
        if outcome.reached_start {
            break;
        }
    }
    let mut needs_projection = true;
    let mut handoff_pending = true;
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
            let visible: Vec<_> = events
                .iter()
                .rev()
                .take(limit)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if handoff_pending && !handoff_overlaps(request, &visible) {
                return continue_forward_handoff(client, room, store, request, stop, limit).await;
            }
            project(
                room,
                store,
                request,
                (visible, Vec::new()),
                !fresh,
                !fresh,
                fresh && cache.hit_timeline_start().await?,
            )
            .await;
            handoff_pending = false;
            needs_projection = false;
        }
        let received = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_millis(250)), if events.len() > limit.saturating_add(127) => {
                if cache.compact_live_cache(limit).await? {
                    let (snapshot, replacement) = cache.subscribe().await?;
                    receiver = replacement; events = snapshot.into_iter().collect();
                    needs_projection = true;
                }
                continue;
            }
            value = receiver.recv() => Some(value),
        };
        match received {
            Some(Ok(ThreadEventCacheUpdate::RefreshNeeded)) => {
                if stop.stopped() {
                    return Ok(());
                }
                fresh = match cache.refresh_latest(limit.min(200) as u16).await {
                    Ok(()) => true,
                    Err(error) => {
                        publish_cached_thread_notice(store, request, &error).await;
                        false
                    },
                };
                let (snapshot, replacement) = cache.subscribe().await?;
                receiver = replacement;
                events = snapshot.into_iter().collect();
                needs_projection = true;
            },
            Some(Ok(ThreadEventCacheUpdate::UpdateTimelineEvents(update))) => {
                let appended = apply_timeline_diffs(&mut events, update.diffs);
                let handled = match appended {
                    Some(appended) if events.len() <= limit => {
                        append_cached_timeline_generation(
                            room,
                            store,
                            appended,
                            Some(request.generation),
                            Some(root),
                        )
                        .await
                    },
                    _ => false,
                };
                needs_projection = !handled;
            },
            Some(Ok(_)) => {},
            Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                let (snapshot, replacement) = cache.subscribe().await?;
                receiver = replacement;
                events = snapshot.into_iter().collect();
                needs_projection = true;
            },
            _ => return Ok(()),
        }
    }
}

/// Hidden relations can fill an entire raw window. They still provide SDK
/// positions for reaching older/newer history when there is no rendered message.
fn raw_anchor(info: &RoomInfo, thread: Option<&EventId>, newer: bool) -> Option<OwnedEventId> {
    info.raw_history_anchor(thread, newer)
}

fn retained_anchor(info: &RoomInfo, thread: Option<&EventId>, newer: bool) -> Option<OwnedEventId> {
    // Once historical, advance through the raw corridor even when its sparse
    // rendered messages have not changed. Otherwise a long hidden stretch can
    // repeatedly reanchor at the same body and reset before crossing the cap.
    if info.history_is_historical &&
        let Some(anchor) = raw_anchor(info, thread, newer)
    {
        return Some(anchor);
    }
    let remote = |key: &MessageKey| {
        match &key.id {
            MessageId::Origin(id) => Some(id.clone()),
            _ => None,
        }
    };
    info.get_thread(thread)
        .and_then(|messages| {
            if newer {
                messages.keys().rev().find_map(remote)
            } else {
                messages.keys().find_map(remote)
            }
        })
        .or_else(|| raw_anchor(info, thread, newer))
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
        HistoryAction::Latest | HistoryAction::Follow(_) => {
            if request.view.thread.is_some() {
                return drive_thread_latest(&client, &room, &store, &request, &stop, limit).await;
            }
            let (cache, _keep_alive) = room.event_cache().await?;
            let (initial, mut receiver) = cache.subscribe().await?;
            let mut events: eyeball_im::Vector<_> = initial.into_iter().collect();
            let mut status = cache.pagination().status();
            let mut needs_projection = true;
            let mut handoff_pending = true;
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
                    let visible: Vec<_> = events
                        .iter()
                        .rev()
                        .take(limit)
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    if handoff_pending && !handoff_overlaps(&request, &visible) {
                        return continue_forward_handoff(
                            &client, &room, &store, &request, &stop, limit,
                        )
                        .await;
                    }
                    project(
                        &room,
                        &store,
                        &request,
                        (visible, Vec::new()),
                        false,
                        false,
                        matches!(status.get(), PaginationStatus::Idle { hit_timeline_start: true }),
                    )
                    .await;
                    handoff_pending = false;
                    needs_projection = false;
                }
                let received = tokio::select! {
                    _ = stop.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_millis(250)), if events.len() > limit.saturating_add(127) => {
                        if cache.compact_live_cache(limit).await? {
                            let (snapshot, replacement) = cache.subscribe().await?;
                            receiver = replacement; events = snapshot.into_iter().collect();
                            needs_projection = true;
                        }
                        continue;
                    }
                    value = receiver.recv() => value,
                    value = status.next() => {
                        let Some(value) = value else { return Ok(()); };
                        let reached = matches!(value, PaginationStatus::Idle { hit_timeline_start: true });
                        let mut locked = store.lock().await;
                        if projection_matches(&locked.application, &request)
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
                                    None,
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
        HistoryAction::Focus(_) | HistoryAction::Older(_) | HistoryAction::Newer => {
            let anchor = match &request.action {
                HistoryAction::Focus(anchor) => Some(anchor.clone()),
                HistoryAction::Older(Some(anchor)) => {
                    let locked = store.lock().await;
                    locked
                        .application
                        .rooms
                        .get(&request.view.room)
                        .filter(|info| info.history_is_historical)
                        .and_then(|info| raw_anchor(info, request.view.thread.as_deref(), false))
                        .or_else(|| Some(anchor.clone()))
                },
                _ => {
                    let locked = store.lock().await;
                    locked.application.rooms.get(&request.view.room).and_then(|info| {
                        retained_anchor(
                            info,
                            request.view.thread.as_deref(),
                            matches!(request.action, HistoryAction::Newer),
                        )
                    })
                },
            };
            let Some(anchor) = anchor.or_else(|| request.view.thread.clone()) else {
                return Ok(());
            };
            drive_focused(&client, &room, &store, &request, &stop, limit, FocusedTransition {
                anchor,
                newer: matches!(request.action, HistoryAction::Newer),
                paginate: !matches!(request.action, HistoryAction::Focus(_)),
                refresh: false,
            })
            .await
        },
    }
}

struct FocusedTransition {
    anchor: OwnedEventId,
    newer: bool,
    paginate: bool,
    refresh: bool,
}

async fn drive_focused(
    client: &Client,
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    stop: &WorkerStop,
    limit: usize,
    transition: FocusedTransition,
) -> OdeResult<()> {
    // A fresh bounded SDK view replaces the previous one only after context succeeds.
    let count = (limit / 2).min(u16::MAX as usize) as u16;
    let cache = focused(client, request, &transition.anchor, count).await?;
    if transition.refresh ||
        cache.events().await?.len() > limit.saturating_sub(MIN_MSG_LOAD as usize)
    {
        cache.reset_window(count).await?;
    }
    if stop.stopped() {
        return Ok(());
    }
    for _ in 0..if transition.paginate { 16 } else { 0 } {
        if stop.stopped() {
            return Ok(());
        }
        let page = if transition.newer {
            cache.paginate_forwards(MIN_MSG_LOAD).await?
        } else {
            cache.paginate_backwards(MIN_MSG_LOAD).await?
        };
        if page.hit_end_of_timeline || !page.events.is_empty() {
            break;
        }
    }
    let (_, mut receiver) = cache.subscribe().await?;
    loop {
        if stop.stopped() {
            return Ok(());
        }
        let projection = cache.projection_snapshot().await?;
        project(
            room,
            store,
            request,
            projection,
            true,
            !cache.hit_timeline_end().await?,
            cache.hit_timeline_start().await?,
        )
        .await;
        match stop.idle(receiver.recv()).await {
            Some(Ok(_)) => {},
            Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                let (_, replacement) = cache.subscribe().await?;
                receiver = replacement;
            },
            _ => return Ok(()),
        }
    }
}

fn handoff_overlaps(request: &HistoryRequest, events: &[TimelineEvent]) -> bool {
    match &request.action {
        HistoryAction::Follow(anchor) => {
            events.iter().any(|event| event.event_id() == Some(anchor))
        },
        _ => true,
    }
}

async fn continue_forward_handoff(
    client: &Client,
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    request: &HistoryRequest,
    stop: &WorkerStop,
    limit: usize,
) -> OdeResult<()> {
    let HistoryAction::Follow(anchor) = &request.action else {
        unreachable!("automatic handoff only")
    };
    drive_focused(client, room, store, request, stop, limit, FocusedTransition {
        anchor: anchor.clone(),
        newer: true,
        paginate: true,
        refresh: true,
    })
    .await
}

/// Rotate bounded cleanup batches so long-lived pins never starve later rooms.
fn cleanup_batch(
    rooms: &BTreeSet<OwnedRoomId>,
    after: &mut Option<OwnedRoomId>,
) -> Vec<OwnedRoomId> {
    use std::ops::Bound::{Excluded, Unbounded};
    let mut batch = match after.as_ref() {
        Some(previous) => {
            rooms
                .range((Excluded(previous.clone()), Unbounded))
                .take(32)
                .cloned()
                .collect::<Vec<_>>()
        },
        None => rooms.iter().take(32).cloned().collect(),
    };
    if batch.is_empty() {
        batch = rooms.iter().take(32).cloned().collect();
    }
    *after = batch.last().cloned();
    batch
}

pub(super) async fn run(
    client: &Client,
    store: &AsyncProgramStore,
    mut updates: tokio::sync::broadcast::Receiver<RoomEventCacheGenericUpdate>,
    stop: &WorkerStop,
) {
    let notify = store.lock().await.application.history.notifier();
    let mut tasks = tokio::task::JoinSet::new();
    let mut stops: BTreeMap<u64, WorkerStop> = BTreeMap::new();
    let mut started = None;
    let mut revisions = store.subscribe();
    let mut cleanup_after = None;
    let mut cleanup: BTreeSet<OwnedRoomId> = client
        .joined_rooms()
        .into_iter()
        .map(|room| room.room_id().to_owned())
        .collect();
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    loop {
        let (request, committed, released) = {
            let mut locked = store.lock().await;
            let request = locked.application.history.request.clone();
            let committed = locked.application.history.committed_generation;
            let released = if locked.application.history.recent.len() >
                locked.application.settings.tunables.history.cached_rooms
            {
                locked.application.release_dormant_history()
            } else {
                Vec::new()
            };
            (request, committed, released)
        };
        drop(released);
        for (generation, previous) in &stops {
            if Some(*generation) != committed &&
                request.as_ref().is_none_or(|request| request.generation != *generation)
            {
                previous.stop();
            }
        }
        // Restoring a failed explicit focus must reuse its still-live committed
        // observer, not spawn a duplicate and lose its original stop handle.
        if request.as_ref().is_some_and(|request| {
            Some(request.generation) == committed && stops.contains_key(&request.generation)
        }) {
            started = committed;
        }
        if let Some(request) = request &&
            started != Some(request.generation) &&
            tasks.len() < MAX_TRANSITIONS &&
            !stop.stopped()
        {
            let task_stop = WorkerStop::default();
            started = Some(request.generation);
            stops.insert(request.generation, task_stop.clone());
            cleanup.insert(request.view.room.clone());
            let client = client.clone();
            let store = store.clone();
            tasks.spawn(async move {
                let result = drive(client.clone(), store.clone(), request.clone(), task_stop).await;
                if result.is_ok() {
                    store.lock().await.application.history.settle_request(request.generation);
                }
                if let Err(error) = result {
                    let mut locked = store.lock().await;
                    if request_matches(&locked.application, &request) {
                        locked.application.history.failed_generation = Some(request.generation);
                        locked.application.draw_error =
                            Some(format!("Could not load history: {error}"));
                        if let Some(info) = locked.application.rooms.get_mut(&request.view.room) {
                            info.fetching = false;
                        }
                    }
                }
                let _ = client.event_cache().release_unused_focused(&request.view.room).await;
                let _ = client.event_cache().release_unused_threads(&request.view.room).await;
                (request.generation, request.view.room)
            });
        }
        // Dormant SDK buffers can be re-opened from durable cache. Refusal means an
        // admitted task or observer still owns it; retry after it naturally settles.
        let desired = store
            .lock()
            .await
            .application
            .history
            .request
            .as_ref()
            .map(|r| r.view.room.clone());
        let candidates = cleanup_batch(&cleanup, &mut cleanup_after);
        for room in candidates {
            cleanup.remove(&room);
            reconcile_acknowledged_room(client, store, &room).await;
            if desired.as_ref() == Some(&room) {
                let _ = client.event_cache().release_unused_threads(&room).await;
                let _ = client.event_cache().release_unused_focused(&room).await;
                if !client.event_cache().compact_unobserved_room(&room).await.unwrap_or(false) {
                    // Transient latest-event readers can refuse a shrink; retry after
                    // they settle. A live subscriber likewise deliberately pins it.
                    cleanup.insert(room);
                }
            } else if !client.event_cache().release_room_memory(&room).await.unwrap_or(false) {
                cleanup.insert(room);
            }
        }
        if stop.stopped() {
            for previous in stops.values() {
                previous.stop();
            }
            while tasks.join_next().await.is_some() {}
            return;
        }
        tokio::select! {
            _ = stop.cancelled() => {},
            _ = notify.notified() => {},
            _ = retry.tick() => {},
            result = tasks.join_next(), if !tasks.is_empty() => {
                if let Some(Ok((generation, room))) = result { stops.remove(&generation); cleanup.insert(room); }
            },
            _ = revisions.changed() => {},
            event = updates.recv() => match event {
                Ok(update) => { cleanup.insert(update.room_id); },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { cleanup.extend(client.joined_rooms().into_iter().map(|room|room.room_id().to_owned())); },
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    for previous in stops.values() { previous.stop(); }
                    while tasks.join_next().await.is_some() {}
                    return;
                },
            }
        }
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    fn permanently_pinned_early_rooms_do_not_starve_later_cleanup() {
        let rooms = (0..80)
            .map(|index| format!("!room{index:03}:example.org").try_into().unwrap())
            .collect::<BTreeSet<OwnedRoomId>>();
        let mut after = None;
        let first = cleanup_batch(&rooms, &mut after);
        let second = cleanup_batch(&rooms, &mut after);
        let third = cleanup_batch(&rooms, &mut after);
        assert_eq!(first.len(), 32);
        assert_eq!(second.len(), 32);
        assert_eq!(third.len(), 16);
        assert_eq!(first.iter().chain(&second).chain(&third).collect::<BTreeSet<_>>().len(), 80);
    }
}
