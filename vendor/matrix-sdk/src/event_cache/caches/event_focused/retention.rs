// Copyright 2026 The Matrix.org Foundation C.I.C.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Ode opt-in bounded focused views: fetch outside the global cache state lock.
use std::sync::atomic::Ordering;

use matrix_sdk_base::apply_redaction;
use matrix_sdk_base::serde_helpers::extract_redaction_target;
use ruma::EventId;
use ruma::events::room::redaction::SyncRoomRedactionEvent;

use super::*;
use crate::paginators::PaginationTokens;

fn retained_thread_root(event: &Event) -> Option<OwnedEventId> {
    extract_thread_root(event.raw()).or_else(|| {
        crate::event_cache::retention_hints::retained_relation(event)
            .filter(|relation| relation.relation_type == "m.thread")
            .map(|relation| relation.target)
    })
}

/// Duplicate sync deliveries must never restore erased payloads or discard decryption.
fn retention_accept_replacement(previous: &Event, incoming: &Event) -> bool {
    let redacted = |event: &Event| {
        event
            .raw()
            .get_field::<serde_json::Value>("unsigned")
            .ok()
            .flatten()
            .is_some_and(|u| u.get("redacted_because").is_some())
    };
    let loses_decryption = matches!(
        previous.kind,
        matrix_sdk_base::deserialized_responses::TimelineEventKind::Decrypted(_)
    ) && matches!(
        incoming.kind,
        matrix_sdk_base::deserialized_responses::TimelineEventKind::UnableToDecrypt { .. }
    );
    !(redacted(previous) && !redacted(incoming) || loses_decryption) &&
        previous.raw().json().get() != incoming.raw().json().get()
}

impl EventFocusedCacheState {
    pub(super) fn retention_filter_page(&self, events: &mut Vec<Event>) {
        match &self.pagination_mode {
            EventFocusedPaginationMode::Room { hide_thread_events: true } => {
                events.retain(|event| retained_thread_root(event).is_none());
            },
            EventFocusedPaginationMode::Thread { thread_root } => {
                events.retain(|event| {
                    event.event_id() == Some(thread_root) ||
                        retained_thread_root(event).as_ref() == Some(thread_root) ||
                        (self.known_thread_root.is_some() &&
                            event.event_id() == Some(&self.focused_event_id))
                });
            },
            _ => {},
        }
    }

    pub(super) fn retention_events(&self) -> Vec<Event> {
        self.chunk
            .events()
            .map(|(_, event)| event.clone())
            .chain(self.related.iter().cloned())
            .collect()
    }

    fn retention_apply_context(
        &mut self,
        result: StartFromResult,
        tokens: PaginationTokens,
        num_context_events: u16,
        thread_mode: EventFocusThreadMode,
    ) -> Result<StartFromResult> {
        self.initial_num_context_events = num_context_events;
        self.thread_mode = thread_mode;
        self.local = local::Cursors::default();
        // Detect if the focused event is part of a thread.
        let thread_root = match thread_mode {
            EventFocusThreadMode::Room => None,
            EventFocusThreadMode::ForceThread => {
                // Try to extract a thread root from the focused event, first.
                let focused_event = result
                    .events
                    .iter()
                    .find(|event| event.event_id() == Some(&self.focused_event_id));

                // If the focused event has a thread root, use it.
                let mut thread_root = self
                    .known_thread_root
                    .clone()
                    .or_else(|| focused_event.and_then(retained_thread_root));

                // If there's no thread root, consider that the focused event itself is the
                // thread root.
                if thread_root.is_none() {
                    thread_root = Some(self.focused_event_id.clone());
                }

                trace!("force thread mode enabled, treating focused event as thread root");
                thread_root
            },

            EventFocusThreadMode::Automatic => {
                trace!(
                    "automatic thread mode enabled, checking if focused event is part of a thread"
                );
                result
                    .events
                    .iter()
                    .find(|event| event.event_id() == Some(&self.focused_event_id))
                    .and_then(retained_thread_root)
            },
        };

        if let Some(root_id) = thread_root {
            trace!(thread_root = %root_id, "focused event is part of a thread, setting up thread pagination");

            // Check if the thread root is included in the response. Start from the
            // beginning, since it's more likely to be around there, in that
            // case.
            let includes_root =
                result.events.iter().any(|event| event.event_id() == Some(&root_id));

            self.pagination_mode =
                EventFocusedPaginationMode::Thread { thread_root: root_id.clone() };

            // Filter events to only include those in the thread.
            let thread_events = result
                .events
                .iter()
                .filter(|event| {
                    retained_thread_root(event).as_ref() == Some(&root_id) ||
                        event.event_id() == Some(&root_id) ||
                        (self.known_thread_root.is_some() &&
                            event.event_id() == Some(&self.focused_event_id))
                })
                .cloned()
                .collect();

            // Determine backward token (only if we don't have the thread root).
            let backward_token = if includes_root {
                // We have the root, no need for backward pagination.
                None
            } else {
                tokens.previous.into_token()
            };

            // Forward token.
            let forward_token = tokens.next.into_token();

            self.add_initial_events_with_gaps(thread_events, backward_token, forward_token);
        } else {
            trace!("focused event is not part of a thread, setting up room pagination");

            let backward_token = tokens.previous.into_token();
            let forward_token = tokens.next.into_token();

            let hide_thread_events =
                matches!(thread_mode, EventFocusThreadMode::Automatic) && thread_root.is_none();

            self.pagination_mode = EventFocusedPaginationMode::Room { hide_thread_events };

            let events = if hide_thread_events {
                result
                    .events
                    .iter()
                    .filter(|event| retained_thread_root(event).is_none())
                    .cloned()
                    .collect()
            } else {
                result.events.clone()
            };

            self.add_initial_events_with_gaps(events, backward_token, forward_token);
        }

        self.related.clear();
        self.needs_refresh = false;
        self.propagate_changes();

        Ok(result)
    }

    fn retention_merge_sync(&mut self, incoming: &[Event]) -> Result<()> {
        let rules = self
            .room
            .get()
            .ok_or(EventCacheError::ClientDropped)?
            .clone_info()
            .room_version_rules_or_default();
        let mut changed = false;
        for event in incoming {
            let Some(id) = event.event_id() else {
                continue;
            };
            if let Some((position, previous)) = self.chunk.find_event(&id) {
                if retention_accept_replacement(&previous, event) {
                    self.chunk
                        .replace_event_at(position, event.clone())
                        .map_err(|_| EventCacheError::FocusChangedDuringRequest)?;
                    changed = true;
                }
            }
            if let Some(target) = extract_redaction_target(event.raw(), &rules.redaction) {
                if let Some((position, mut previous)) = self.chunk.find_event(&target) {
                    if let Some(raw) = apply_redaction(
                        previous.raw(),
                        event.raw().cast_ref_unchecked::<SyncRoomRedactionEvent>(),
                        &rules.redaction,
                    ) {
                        let raw = crate::event_cache::retention_hints::preserve_relation(
                            previous.raw(),
                            raw,
                        );
                        previous.replace_raw(raw.cast_unchecked());
                        self.chunk
                            .replace_event_at(position, previous)
                            .map_err(|_| EventCacheError::FocusChangedDuringRequest)?;
                        changed = true;
                    }
                }
                for previous in &mut self.related {
                    if previous.event_id().as_deref() == Some(&target) {
                        if let Some(raw) = apply_redaction(
                            previous.raw(),
                            event.raw().cast_ref_unchecked::<SyncRoomRedactionEvent>(),
                            &rules.redaction,
                        ) {
                            let raw = crate::event_cache::retention_hints::preserve_relation(
                                previous.raw(),
                                raw,
                            );
                            previous.replace_raw(raw.cast_unchecked());
                            changed = true;
                        }
                    }
                }
            }
            let relation = event
                .raw()
                .get_field::<serde_json::Value>("content")
                .ok()
                .flatten()
                .and_then(|content| content.get("m.relates_to").cloned());
            let target: Option<&EventId> = relation
                .as_ref()
                .and_then(|r| r.get("event_id"))
                .and_then(|id| id.as_str())
                .and_then(|id| id.try_into().ok());
            let is_relation = relation
                .as_ref()
                .and_then(|r| r.get("rel_type"))
                .and_then(|r| r.as_str())
                .is_some_and(|r| matches!(r, "m.replace" | "m.annotation" | "m.reference"));
            if is_relation &&
                target.is_some_and(|target| {
                    self.chunk.find_event(target).is_some() ||
                        self.related.iter().any(|e| e.event_id().as_deref() == Some(target))
                })
            {
                if let Some(previous) =
                    self.related.iter_mut().find(|e| e.event_id().as_deref() == Some(&id))
                {
                    if retention_accept_replacement(previous, event) {
                        *previous = event.clone();
                        changed = true;
                    }
                } else {
                    self.related.push(event.clone());
                    changed = true;
                }
            }
        }
        if changed {
            // Relation payloads are bounded separately from the context window. They
            // describe only loaded targets; paginated history remains the backing truth.
            let limit = usize::from(self.initial_num_context_events).max(256).saturating_mul(2);
            let excess = self.related.len().saturating_sub(limit);
            if excess > 0 {
                self.related.drain(..excess);
            }
            self.revision = self.revision.wrapping_add(1);
            self.propagate_changes();
            let _ = self.chunk.updates_as_vector_diffs();
            let _ = self.update_sender.send(TimelineVectorDiffs {
                diffs: vec![VectorDiff::Reset {
                    values: self.retention_events().into_iter().collect(),
                }],
                origin: EventsOrigin::Sync,
            });
        }
        Ok(())
    }
}

impl EventFocusedCache {
    /// Reanchor an existing focused view to a bounded window, retaining known thread scope.
    /// The replacement is committed only after local or HTTP preparation succeeds.
    pub async fn reset_window(&self, count: u16) -> Result<StartFromResult> {
        let _operation = self.operation.lock().await;
        let mode = self.inner.read().await?.thread_mode;
        self.retention_context(count, mode).await
    }

    pub(in crate::event_cache) async fn retention_initialize_known(
        &self,
        count: u16,
        root: OwnedEventId,
    ) -> Result<StartFromResult> {
        let _operation = self.operation.lock().await;
        {
            let mut state = self.inner.write().await?;
            if state.known_thread_root.as_ref() == Some(&root) &&
                self.initialized.load(Ordering::Acquire)
            {
                return Ok(StartFromResult {
                    events: state.retention_events(),
                    has_prev: state.local.before.is_some() || state.first_chunk_as_gap().is_some(),
                    has_next: state.local.after.is_some() || state.last_chunk_as_gap().is_some(),
                });
            }
            state.known_thread_root = Some(root);
            state.revision = state.revision.wrapping_add(1);
        }
        self.retention_context(count, EventFocusThreadMode::ForceThread).await
    }
    pub(super) async fn retention_initialize(
        &self,
        count: u16,
        mode: EventFocusThreadMode,
    ) -> Result<StartFromResult> {
        let _operation = self.operation.lock().await;
        if self.initialized.load(Ordering::Acquire) {
            let state = self.inner.read().await?;
            return Ok(StartFromResult {
                events: state.retention_events(),
                has_prev: state.local.before.is_some() || state.first_chunk_as_gap().is_some(),
                has_next: state.local.after.is_some() || state.last_chunk_as_gap().is_some(),
            });
        }
        self.retention_context(count, mode).await
    }

    async fn retention_context(
        &self,
        count: u16,
        mode: EventFocusThreadMode,
    ) -> Result<StartFromResult> {
        let (room, event, revision, store) = {
            let mut state = self.inner.write().await?;
            state.initial_num_context_events = count;
            (
                state.room.get().ok_or(EventCacheError::ClientDropped)?,
                state.focused_event_id.clone(),
                state.revision,
                state.store.clone(),
            )
        };
        // Clone only the scoped store lease; never hold global cache state over
        // bounded disk reads, and release the lease before state updates or HTTP.
        let stored = local::initialize(&*store, room.room_id(), &event, count).await;
        drop(store);
        let (result, tokens, cursors) = if let Some(window) = stored? {
            (window.result, window.tokens, window.cursors)
        } else {
            let paginator = Paginator::new(room);
            let mut result = paginator.start_from(&event, UInt::from(count)).await?;
            crate::event_cache::retention_hints::sanitize_network_events(&mut result.events);
            (result, paginator.tokens(), local::Cursors::default())
        };
        let mut state = self.inner.write().await?;
        if state.revision != revision {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let mut result = state.retention_apply_context(result, tokens, count, mode)?;
        state.local = cursors;
        if let EventFocusedPaginationMode::Thread { thread_root } = &state.pagination_mode {
            if state.chunk.find_event(thread_root).is_some() {
                state.local.before = None;
            }
        }
        result.has_prev = state.local.before.is_some() || state.first_chunk_as_gap().is_some();
        result.has_next = state.local.after.is_some() || state.last_chunk_as_gap().is_some();
        let pending = std::mem::take(&mut state.pending_sync);
        state.retention_merge_sync(&pending)?;
        // A reset is authoritative for existing receivers. New receivers get an atomic snapshot.
        let _ = state.chunk.updates_as_vector_diffs();
        let _ = state.update_sender.send(TimelineVectorDiffs {
            diffs: vec![VectorDiff::Reset {
                values: state.retention_events().into_iter().collect(),
            }],
            origin: EventsOrigin::Cache,
        });
        self.initialized.store(true, Ordering::Release);
        Ok(result)
    }

    pub(super) async fn retention_refresh_if_needed(&self) -> Result<()> {
        let needed = self.inner.read().await?.needs_refresh;
        if needed {
            let _operation = self.operation.lock().await;
            let (needed, count, mode) = {
                let state = self.inner.read().await?;
                (state.needs_refresh, state.initial_num_context_events, state.thread_mode)
            };
            if needed {
                self.retention_context(count, mode).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn retention_paginate(
        &self,
        count: u16,
        backwards: bool,
    ) -> Result<PaginationResult> {
        self.retention_refresh_if_needed().await?;
        let _operation = self.operation.lock().await;
        if let Some(result) = self.retention_local_page(count, backwards).await? {
            return Ok(result);
        }
        let (room, gap_id, token, revision) = {
            let state = self.inner.read().await?;
            let gap = if backwards {
                state.first_chunk_as_gap()
            } else {
                state.last_chunk_as_gap()
            };
            let Some((id, gap)) = gap else {
                return Ok(PaginationResult { events: Vec::new(), hit_end_of_timeline: true });
            };
            (state.room.get().ok_or(EventCacheError::ClientDropped)?, id, gap.token, state.revision)
        };
        // /context cursors are /messages cursors, not /relations cursors.
        // A filtered page can be empty while its real room cursor still advances.
        let (mut events, next) = if backwards {
            EventFocusedCacheState::fetch_room_backwards(&room, count, &token).await?
        } else {
            EventFocusedCacheState::fetch_room_forwards(&room, count, &token).await?
        };
        crate::event_cache::retention_hints::sanitize_network_events(&mut events);
        if backwards {
            events.reverse();
        }
        let hit_end = next.is_none();
        let mut state = self.inner.write().await?;
        if state.revision != revision {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        let current = if backwards {
            state.first_chunk_as_gap()
        } else {
            state.last_chunk_as_gap()
        };
        if !current.is_some_and(|(id, gap)| id == gap_id && gap.token == token) {
            return Err(EventCacheError::FocusChangedDuringRequest);
        }
        state.retention_filter_page(&mut events);
        if backwards {
            state.chunk.push_backwards_pagination_events(
                Some(gap_id),
                next.map(|token| Gap { token }),
                &events,
            );
        } else {
            state.chunk.push_forwards_pagination_events(
                Some(gap_id),
                next.map(|token| Gap { token }),
                &events,
            );
        }
        state.propagate_changes();
        state.notify_subscribers(EventsOrigin::Pagination);
        Ok(PaginationResult { events, hit_end_of_timeline: hit_end })
    }

    pub(in crate::event_cache) async fn retention_apply_sync(
        &self,
        incoming: &[Event],
    ) -> Result<()> {
        let mut state = self.inner.write().await?;
        if !self.initialized.load(Ordering::Acquire) {
            state.pending_sync.extend(incoming.iter().cloned());
            let limit = usize::from(state.initial_num_context_events).max(256).saturating_mul(2);
            if state.pending_sync.len() > limit {
                state.pending_sync.clear();
                state.revision = state.revision.wrapping_add(1);
            }
            return Ok(());
        }
        state.retention_merge_sync(incoming)
    }
}
