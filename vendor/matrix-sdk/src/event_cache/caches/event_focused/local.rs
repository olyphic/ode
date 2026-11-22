// Copyright 2026 The Matrix.org Foundation C.I.C.
// SPDX-License-Identifier: Apache-2.0

//! Cache-first focus over the latest contiguous durable room segment.
//!
//! Positions below are local chunk coordinates, never HTTP tokens. The only
//! server cursor exported here comes from an actual persisted backward Gap.
//! Focused-only `/context` responses are not made durable by this module.

use matrix_sdk_base::event_cache::store::DynEventCacheStore;
use matrix_sdk_base::linked_chunk::{ChunkContent, ChunkIdentifier, LinkedChunkId, RawChunk};
use ruma::{EventId, RoomId};

use super::*;
use crate::paginators::PaginationTokens;

const MAX_READS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Position {
    chunk: ChunkIdentifier,
    /// Loading the predecessor of this identifier retrieves `chunk` directly.
    next: Option<ChunkIdentifier>,
    /// An exclusive boundary for backward reads, inclusive for forward reads.
    offset: usize,
}

#[derive(Default, Debug)]
pub(super) struct Cursors {
    pub before: Option<Position>,
    pub after: Option<Position>,
}

pub(super) struct Window {
    pub result: StartFromResult,
    pub tokens: PaginationTokens,
    pub cursors: Cursors,
}

struct Page {
    events: Vec<Event>,
    cursor: Option<Position>,
    backward_token: Option<String>,
}

/// An incomplete bounded read retains its real local cursor rather than
/// pretending to reach EOF. Store topology changes fail without clearing the view.
async fn read_chunk(
    store: &DynEventCacheStore,
    room: &RoomId,
    position: &Position,
    budget: &mut usize,
) -> Result<Option<RawChunk<Event, Gap>>> {
    if *budget == 0 {
        return Ok(None);
    }
    *budget -= 1;
    let chunk = if let Some(next) = position.next {
        store.load_previous_chunk(LinkedChunkId::Room(room), next).await?
    } else {
        store.load_last_chunk(LinkedChunkId::Room(room)).await?.0
    };
    let chunk = chunk.ok_or(EventCacheError::FocusChangedDuringRequest)?;
    if chunk.identifier != position.chunk {
        return Err(EventCacheError::FocusChangedDuringRequest);
    }
    Ok(Some(chunk))
}

/// The store API has no load-next operation. Resolve the next chunk by a bounded
/// tail scan, keeping at most one chunk payload alive and no growing index.
async fn next_chunk(
    store: &DynEventCacheStore,
    room: &RoomId,
    target: ChunkIdentifier,
    budget: &mut usize,
) -> Result<Option<RawChunk<Event, Gap>>> {
    if *budget == 0 {
        return Ok(None);
    }
    *budget -= 1;
    let mut chunk = store.load_last_chunk(LinkedChunkId::Room(room)).await?.0;
    while let Some(current) = chunk {
        if current.identifier == target {
            return Ok(Some(current));
        }
        if matches!(current.content, ChunkContent::Gap(_)) || current.previous.is_none() {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        if *budget == 0 {
            return Ok(None);
        }
        *budget -= 1;
        chunk = store
            .load_previous_chunk(LinkedChunkId::Room(room), current.identifier)
            .await?;
    }
    Err(EventCacheError::FocusChangedDuringRequest)
}

async fn page(
    store: &DynEventCacheStore,
    room: &RoomId,
    mut cursor: Position,
    count: usize,
    backwards: bool,
) -> Result<Page> {
    let initial = cursor.clone();
    let mut budget = MAX_READS;
    let mut events = Vec::new();
    let mut loaded = None;
    loop {
        if events.len() >= count {
            return Ok(Page { events, cursor: Some(cursor), backward_token: None });
        }
        let chunk = if let Some(chunk) = loaded.take() {
            chunk
        } else if let Some(chunk) = read_chunk(store, room, &cursor, &mut budget).await? {
            chunk
        } else {
            return Ok(Page { events, cursor: Some(cursor), backward_token: None });
        };
        let ChunkContent::Items(items) = chunk.content else {
            return Err(EventCacheError::FocusChangedDuringRequest);
        };
        if cursor.offset > items.len() {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let remaining = count.saturating_sub(events.len());
        if backwards {
            let start = cursor.offset.saturating_sub(remaining);
            events.splice(0..0, items[start..cursor.offset].iter().cloned());
            cursor.offset = start;
            if start > 0 {
                continue;
            }
            if chunk.previous.is_none() {
                return Ok(Page { events, cursor: None, backward_token: None });
            }
            // Preserve the current boundary if the read budget is exhausted.
            if budget == 0 {
                return Ok(Page { events, cursor: Some(cursor), backward_token: None });
            }
            budget -= 1;
            let previous = store
                .load_previous_chunk(LinkedChunkId::Room(room), chunk.identifier)
                .await?
                .ok_or(EventCacheError::FocusChangedDuringRequest)?;
            match &previous.content {
                ChunkContent::Gap(gap) => {
                    return Ok(Page {
                        events,
                        cursor: None,
                        backward_token: Some(gap.token.clone()),
                    });
                },
                ChunkContent::Items(items) => {
                    cursor = Position {
                        chunk: previous.identifier,
                        next: previous.next,
                        offset: items.len(),
                    };
                    loaded = Some(previous);
                },
            }
        } else {
            let end = items.len().min(cursor.offset.saturating_add(remaining));
            events.extend(items[cursor.offset..end].iter().cloned());
            cursor.offset = end;
            if end < items.len() {
                continue;
            }
            let Some(next) = chunk.next else {
                return Ok(Page { events, cursor: None, backward_token: None });
            };
            let Some(next) = next_chunk(store, room, next, &mut budget).await? else {
                if events.is_empty() && cursor == initial {
                    // The durable tail may have advanced beyond the bounded
                    // lookup corridor. Reanchor on retry, never loop forever
                    // on the same zero-progress cursor or report a fake end.
                    return Err(EventCacheError::FocusChangedDuringRequest);
                }
                return Ok(Page { events, cursor: Some(cursor), backward_token: None });
            };
            if !matches!(next.content, ChunkContent::Items(_)) {
                // A backward-only gap cannot safely seed a forward corridor.
                return Err(EventCacheError::FocusChangedDuringRequest);
            }
            cursor = Position { chunk: next.identifier, next: next.next, offset: 0 };
            loaded = Some(next);
        }
    }
}

pub(super) async fn initialize(
    store: &DynEventCacheStore,
    room: &RoomId,
    anchor: &EventId,
    count: u16,
) -> Result<Option<Window>> {
    let mut chunk = store.load_last_chunk(LinkedChunkId::Room(room)).await?.0;
    for scanned in 0..MAX_READS {
        let Some(current) = chunk else {
            return Ok(None);
        };
        let ChunkContent::Items(items) = &current.content else {
            // Older disconnected segments have no valid local forward corridor.
            return Ok(None);
        };
        if let Some(index) = items.iter().position(|event| event.event_id() == Some(anchor)) {
            let before = Position {
                chunk: current.identifier,
                next: current.next,
                offset: index,
            };
            let mut after = before.clone();
            after.offset += 1;
            let previous = page(store, room, before.clone(), usize::from(count) / 2, true).await?;
            let next = page(store, room, after, usize::from(count).div_ceil(2), false).await?;
            let mut events = previous.events;
            events.push(items[index].clone());
            events.extend(next.events);
            // Zero-sized contexts still know the true boundary of the anchor chunk.
            let cursors = Cursors {
                before: if count == 0 && index == 0 && current.previous.is_none() {
                    None
                } else {
                    previous.cursor
                },
                after: if count == 0 && index + 1 == items.len() && current.next.is_none() {
                    None
                } else {
                    next.cursor
                },
            };
            let has_prev = cursors.before.is_some() || previous.backward_token.is_some();
            let has_next = cursors.after.is_some();
            return Ok(Some(Window {
                result: StartFromResult { events, has_prev, has_next },
                tokens: PaginationTokens {
                    previous: previous.backward_token.into(),
                    next: None.into(),
                },
                cursors,
            }));
        }
        if current.previous.is_none() || scanned + 1 == MAX_READS {
            return Ok(None);
        }
        chunk = store
            .load_previous_chunk(LinkedChunkId::Room(room), current.identifier)
            .await?;
    }
    Ok(None)
}

impl EventFocusedCache {
    pub(super) async fn retention_local_page(
        &self,
        count: u16,
        backwards: bool,
    ) -> Result<Option<PaginationResult>> {
        let (room, cursor, revision, store) = {
            let state = self.inner.read().await?;
            let cursor = if backwards {
                &state.local.before
            } else {
                &state.local.after
            };
            let Some(cursor) = cursor.clone() else {
                return Ok(None);
            };
            (
                state.room.get().ok_or(EventCacheError::ClientDropped)?,
                cursor,
                state.revision,
                state.store.clone(),
            )
        };
        let result =
            page(&*store, room.room_id(), cursor.clone(), usize::from(count).max(1), backwards)
                .await;
        drop(store);
        let mut state = self.inner.write().await?;
        if state.revision != revision {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let current = if backwards {
            &state.local.before
        } else {
            &state.local.after
        };
        if current.as_ref() != Some(&cursor) {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let mut result = match result {
            Ok(result) => result,
            Err(error) => {
                state.needs_refresh = true;
                return Err(error);
            },
        };
        state.retention_filter_page(&mut result.events);
        let hit_end = result.cursor.is_none() && result.backward_token.is_none();
        if backwards {
            state.local.before = result.cursor;
            state.chunk.push_backwards_pagination_events(
                None,
                result.backward_token.map(|token| Gap { token }),
                &result.events,
            );
        } else {
            state.local.after = result.cursor;
            state.chunk.push_forwards_pagination_events(None, None, &result.events);
        }
        state.revision = state.revision.wrapping_add(1);
        state.propagate_changes();
        state.notify_subscribers(EventsOrigin::Pagination);
        Ok(Some(PaginationResult {
            events: result.events,
            hit_end_of_timeline: hit_end,
        }))
    }
}
