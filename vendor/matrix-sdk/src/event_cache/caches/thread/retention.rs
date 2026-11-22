// Copyright 2026 The Matrix.org Foundation C.I.C.
// SPDX-License-Identifier: Apache-2.0

//! Refresh a durable thread's latest corridor through the SDK's relations API.
use ruma::api::Direction;

use super::*;
use crate::event_cache::EventCacheError;
use crate::room::{IncludeRelations, RelationsOptions};

impl ThreadEventCache {
    /// Whether a limited room sync invalidated the thread's latest corridor.
    pub async fn latest_refresh_needed(&self) -> Result<bool> {
        Ok(self.inner.state.read().await?.needs_latest_refresh)
    }

    /// Fetch a bounded newest page using genuine relations pagination tokens.
    ///
    /// Cached cardinality does not prove freshness after reconnect. Preparation
    /// holds no cache state/store/registry guard over HTTP. Concurrent timeline
    /// changes reject this response, preserving the current live view and store.
    /// Successful ingestion reuses the SDK's limited-sync deduplication and
    /// durable gap handling; it never clears durable thread history.
    pub async fn refresh_latest(&self, count: u16) -> Result<()> {
        let revision = self.inner.state.read().await?.retention_revision;
        let room = self.inner.weak_room.get().ok_or(EventCacheError::ClientDropped)?;
        let response = room
            .relations(self.inner.thread_id.clone(), RelationsOptions {
                from: None,
                dir: Direction::Backward,
                limit: Some(count.max(1).into()),
                include_relations: IncludeRelations::AllRelations,
                recurse: true,
            })
            .await
            .map_err(|error| EventCacheError::PaginationError(Arc::new(error)))?;
        let mut events = response.chunk;
        if response.next_batch_token.is_none() {
            let root = room
                .load_or_fetch_event(&self.inner.thread_id, None)
                .await
                .map_err(|error| EventCacheError::PaginationError(Arc::new(error)))?;
            events.push(root);
        }
        // Relations returns newest first. A limited sync corridor is oldest first.
        events.reverse();
        let mut state = self.inner.state.write().await?;
        if state.retention_revision != revision {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let (has_token, diffs) = state
            .handle_sync(
                Timeline {
                    limited: true,
                    prev_batch: response.next_batch_token,
                    events,
                },
                &MaybeReceiptEventContent::none(),
            )
            .await?;
        // Even an all-duplicate page settles a refresh epoch. Two prepared
        // responses must not both commit against an unchanged tail snapshot.
        state.retention_revision = state.retention_revision.wrapping_add(1);
        state.needs_latest_refresh = false;
        drop(state);
        if has_token {
            self.inner.pagination_batch_token_notifier.notify_one();
        }
        if !diffs.is_empty() {
            self.inner.update_sender.send(
                ThreadEventCacheUpdate::UpdateTimelineEvents(TimelineVectorDiffs {
                    diffs,
                    origin: EventsOrigin::Pagination,
                }),
                Some(RoomEventCacheGenericUpdate { room_id: self.inner.room_id.clone() }),
            );
        }
        Ok(())
    }

    pub(in crate::event_cache) async fn retention_invalidate_latest(&self) -> Result<()> {
        let mut state = self.inner.state.write().await?;
        state.retention_revision = state.retention_revision.wrapping_add(1);
        let notify = !state.needs_latest_refresh;
        state.needs_latest_refresh = true;
        drop(state);
        if notify {
            self.inner.update_sender.send(ThreadEventCacheUpdate::RefreshNeeded, None);
        }
        Ok(())
    }
}
