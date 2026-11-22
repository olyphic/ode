//! Bounded, account-owned receipt admission and scheduling. No SDK work runs under its lock.
use std::sync::{Arc, Mutex, Weak};

use indexmap::IndexMap;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::{RECEIPT_RETRY_INTERVAL, ReceiptKey, ReceiptUpdate};
use crate::prelude::OwnedEventId;

pub(crate) const OUTSTANDING_CAPACITY: usize = 256;
pub(crate) const SUCCESS_CAPACITY: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptAdmission {
    Queued,
    Coalesced,
    /// This observation is already represented or superseded for its scoped key.
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptError {
    Full,
    Closed,
    /// Ordering evidence for this old, currently unknown key has been evicted.
    Obsolete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseReason {
    Retired,
    LoggedOut,
    SessionExpired,
    ReceiverDropped,
    SendersDropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Retirement {
    pub reason: CloseReason,
    pub pending_keys: usize,
    pub in_flight: bool,
}

#[derive(Clone)]
struct Pending {
    event: OwnedEventId,
    sequence: u64,
    ready_at: Instant,
}

struct Successful {
    event: OwnedEventId,
    sequence: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct ReceiptRequest {
    pub update: ReceiptUpdate,
    generation: u64,
}

struct Flight {
    request: ReceiptRequest,
    // Later same-target observations can advance order without mutating the issued request.
    watermark: u64,
}

struct State {
    pending: IndexMap<ReceiptKey, Pending>,
    successful: IndexMap<ReceiptKey, Successful>,
    flight: Option<Flight>,
    retired: Option<Retirement>,
    next_generation: u64,
    // A forgotten key cannot be ordered against an arbitrarily delayed observation. Reject
    // unknown old observations explicitly instead of pretending they were ever delivered.
    eviction_floor: Option<u64>,
    #[cfg(test)]
    high_water: (usize, usize, usize),
}

impl State {
    fn new() -> Self {
        Self {
            pending: IndexMap::new(),
            successful: IndexMap::new(),
            flight: None,
            retired: None,
            next_generation: 0,
            eviction_floor: None,
            #[cfg(test)]
            high_water: (0, 0, 0),
        }
    }

    fn outstanding(&self) -> usize {
        self.pending.len() +
            usize::from(
                self.flight
                    .as_ref()
                    .is_some_and(|flight| !self.pending.contains_key(&key(&flight.request.update))),
            )
    }

    fn observe_bounds(&mut self) {
        debug_assert!(self.outstanding() <= OUTSTANDING_CAPACITY);
        debug_assert!(self.successful.len() <= SUCCESS_CAPACITY);
        #[cfg(test)]
        {
            self.high_water.0 = self.high_water.0.max(self.outstanding());
            self.high_water.1 = self.high_water.1.max(self.pending.len());
            self.high_water.2 = self.high_water.2.max(self.successful.len());
        }
    }

    fn admit(
        &mut self,
        update: ReceiptUpdate,
        sequence: u64,
        now: Instant,
    ) -> Result<ReceiptAdmission, ReceiptError> {
        if self.retired.is_some() {
            return Err(ReceiptError::Closed);
        }
        let key = key(&update);
        let flight = self.flight.as_ref().filter(|flight| key == super_key(flight));
        let previous = self.pending.get(&key);
        let successful = self.successful.get(&key);
        let watermark = previous
            .map(|pending| pending.sequence)
            .into_iter()
            .chain(flight.map(|flight| flight.watermark))
            .chain(successful.map(|sent| sent.sequence))
            .max();
        if watermark.is_some_and(|watermark| sequence <= watermark) {
            return Ok(ReceiptAdmission::Duplicate);
        }
        if watermark.is_none() && self.eviction_floor.is_some_and(|floor| sequence <= floor) {
            return Err(ReceiptError::Obsolete);
        }
        let known_target = previous.is_some_and(|pending| pending.event == update.3) ||
            flight.is_some_and(|flight| flight.request.update.3 == update.3) ||
            successful.is_some_and(|sent| sent.event == update.3);
        if known_target {
            // A repeated older target cannot overwrite a newer pending target, but its newer
            // observation sequence must remain represented after this request completes.
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.sequence = sequence;
            } else if let Some(flight) = self.flight.as_mut().filter(|f| key == super_key(f)) {
                flight.watermark = sequence;
            } else if let Some(mut sent) = self.successful.shift_remove(&key) {
                sent.sequence = sequence;
                self.successful.insert(key, sent);
            }
            return Ok(ReceiptAdmission::Duplicate);
        }
        let outcome = if let Some(pending) = self.pending.get_mut(&key) {
            pending.event = update.3;
            pending.sequence = sequence;
            // Retain its fairness position and retry deadline under supersession.
            ReceiptAdmission::Coalesced
        } else {
            let replaces_flight = self.flight.as_ref().is_some_and(|f| key == super_key(f));
            if !replaces_flight && self.outstanding() >= OUTSTANDING_CAPACITY {
                return Err(ReceiptError::Full);
            }
            self.pending
                .insert(key, Pending { event: update.3, sequence, ready_at: now });
            if replaces_flight {
                ReceiptAdmission::Coalesced
            } else {
                ReceiptAdmission::Queued
            }
        };
        self.observe_bounds();
        Ok(outcome)
    }

    fn claim(&mut self, now: Instant) -> Option<ReceiptRequest> {
        if self.retired.is_some() || self.flight.is_some() {
            return None;
        }
        let index = self.pending.iter().position(|(_, pending)| pending.ready_at <= now)?;
        let (key, pending) = self.pending.shift_remove_index(index).unwrap();
        self.next_generation = self.next_generation.wrapping_add(1);
        let request = ReceiptRequest {
            update: (key.0, key.1, key.2, pending.event),
            generation: self.next_generation,
        };
        self.flight = Some(Flight {
            request: request.clone(),
            watermark: pending.sequence,
        });
        self.observe_bounds();
        Some(request)
    }

    fn complete(&mut self, request: &ReceiptRequest, success: bool, now: Instant) {
        if self.flight.as_ref().is_none_or(|flight| {
            flight.request.generation != request.generation ||
                flight.request.update != request.update
        }) {
            return;
        }
        let flight = self.flight.take().unwrap();
        if self.retired.is_some() {
            return;
        }
        let key = key(&request.update);
        if success {
            self.successful.shift_remove(&key);
            if self.successful.len() == SUCCESS_CAPACITY {
                let (_, sent) = self.successful.shift_remove_index(0).unwrap();
                self.eviction_floor = Some(self.eviction_floor.unwrap_or(0).max(sent.sequence));
            }
            self.successful.insert(key, Successful {
                event: request.update.3.clone(),
                sequence: flight.watermark,
            });
        } else {
            let deadline = now + RECEIPT_RETRY_INTERVAL;
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.ready_at = pending.ready_at.max(deadline);
            } else {
                self.pending.insert(key, Pending {
                    event: request.update.3.clone(),
                    sequence: flight.watermark,
                    ready_at: deadline,
                });
            }
        }
        self.observe_bounds();
    }

    fn deadline(&self) -> Option<Instant> {
        if self.flight.is_some() {
            return None;
        }
        self.pending.values().map(|pending| pending.ready_at).min()
    }

    fn close(&mut self, reason: CloseReason) -> Retirement {
        if let Some(retired) = self.retired {
            return retired;
        }
        let retired = Retirement {
            reason,
            pending_keys: self.pending.len(),
            in_flight: self.flight.is_some(),
        };
        self.pending.clear();
        self.successful.clear();
        self.retired = Some(retired);
        retired
    }
}

fn key(update: &ReceiptUpdate) -> ReceiptKey {
    (update.0.clone(), update.1.clone(), update.2.clone())
}

fn super_key(flight: &Flight) -> ReceiptKey {
    key(&flight.request.update)
}

struct Shared {
    state: Mutex<State>,
    wake: Notify,
}

impl Shared {
    fn close(&self, reason: CloseReason) -> Retirement {
        let (retired, newly_closed) = {
            let mut state = self.state.lock().unwrap();
            let newly_closed = state.retired.is_none();
            (state.close(reason), newly_closed)
        };
        self.wake.notify_waiters();
        if newly_closed {
            tracing::debug!(
                reason = ?retired.reason,
                pending_keys = retired.pending_keys,
                in_flight = retired.in_flight,
                "Receipt admission sealed; queued work retired while issued work settles"
            );
        }
        retired
    }
}

struct SenderLifetime(Weak<Shared>);

impl Drop for SenderLifetime {
    fn drop(&mut self) {
        if let Some(shared) = self.0.upgrade() {
            shared.close(CloseReason::SendersDropped);
        }
    }
}

#[derive(Clone)]
pub struct ReceiptSender {
    shared: Arc<Shared>,
    _lifetime: Arc<SenderLifetime>,
    #[cfg(test)]
    _fixture_receiver: Option<Arc<ReceiptReceiver>>,
}

pub(crate) struct ReceiptReceiver {
    shared: Arc<Shared>,
}

pub(crate) fn channel() -> (ReceiptSender, ReceiptReceiver) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State::new()),
        wake: Notify::new(),
    });
    (
        ReceiptSender {
            shared: shared.clone(),
            _lifetime: Arc::new(SenderLifetime(Arc::downgrade(&shared))),
            #[cfg(test)]
            _fixture_receiver: None,
        },
        ReceiptReceiver { shared },
    )
}

impl ReceiptSender {
    pub fn try_send(
        &self,
        update: ReceiptUpdate,
        sequence: u64,
    ) -> Result<ReceiptAdmission, ReceiptError> {
        let result = self.shared.state.lock().unwrap().admit(update, sequence, Instant::now());
        if result.is_ok() {
            self.shared.wake.notify_one();
        }
        result
    }

    pub fn is_closed(&self) -> bool {
        self.shared.state.lock().unwrap().retired.is_some()
    }

    pub(super) fn close(&self, reason: CloseReason) -> Retirement {
        self.shared.close(reason)
    }

    /// Ordinary model tests retain a real bounded receiver without running SDK work.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let (mut sender, receiver) = channel();
        sender._fixture_receiver = Some(Arc::new(receiver));
        sender
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> Stats {
        let state = self.shared.state.lock().unwrap();
        Stats {
            outstanding_keys: state.outstanding(),
            pending_keys: state.pending.len(),
            flight: usize::from(state.flight.is_some()),
            successful_keys: state.successful.len(),
            closed: state.retired.is_some(),
            max_outstanding_keys: state.high_water.0,
            max_pending_keys: state.high_water.1,
            max_successful_keys: state.high_water.2,
            retired_keys: state.retired.map_or(0, |retired| retired.pending_keys),
        }
    }
}

impl ReceiptReceiver {
    pub(crate) async fn next(&mut self) -> Option<ReceiptRequest> {
        loop {
            // Register before reading the predicate. An enqueue/close between the lock and
            // await must already have a waiter to notify.
            let notified = self.shared.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let deadline = {
                let mut state = self.shared.state.lock().unwrap();
                if state.retired.is_some() {
                    return None;
                }
                if let Some(request) = state.claim(Instant::now()) {
                    return Some(request);
                }
                state.deadline()
            };
            match deadline {
                Some(deadline) => {
                    tokio::select! {
                        _ = &mut notified => {},
                        _ = tokio::time::sleep_until(deadline) => {},
                    }
                },
                None => notified.await,
            }
        }
    }

    pub(crate) fn complete(&mut self, request: &ReceiptRequest, success: bool) {
        self.shared
            .state
            .lock()
            .unwrap()
            .complete(request, success, Instant::now());
        self.shared.wake.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn try_next(&mut self) -> Option<ReceiptRequest> {
        self.shared.state.lock().unwrap().claim(Instant::now())
    }
}

impl Drop for ReceiptReceiver {
    fn drop(&mut self) {
        self.shared.close(CloseReason::ReceiverDropped);
        // No scheduling consumer remains. An independently owned issued SDK operation must
        // still settle under its worker owner; this removes only its scheduling descriptor.
        self.shared.state.lock().unwrap().flight = None;
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Stats {
    pub outstanding_keys: usize,
    pub pending_keys: usize,
    pub flight: usize,
    pub successful_keys: usize,
    pub closed: bool,
    pub max_outstanding_keys: usize,
    pub max_pending_keys: usize,
    pub max_successful_keys: usize,
    pub retired_keys: usize,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};

    use super::*;

    fn update(room: usize, event: usize) -> ReceiptUpdate {
        (
            format!("!receipt-{room}:example.org").try_into().unwrap(),
            ReceiptThread::Main,
            ReceiptType::Read,
            format!("$event-{event}").try_into().unwrap(),
        )
    }

    #[test]
    fn held_flight_and_ten_thousand_updates_stay_within_one_record_per_key() {
        let now = Instant::now();
        let mut state = State::new();
        state.admit(update(0, 0), 1, now).unwrap();
        let first = state.claim(now).unwrap();
        for index in 1..=10_000 {
            assert_eq!(
                state.admit(update(0, index), index as u64 + 1, now),
                Ok(ReceiptAdmission::Coalesced)
            );
            assert_eq!(state.outstanding(), 1);
            assert_eq!(state.pending.len(), 1);
            assert_eq!(state.flight.as_ref().unwrap().request.update, update(0, 0));
        }
        for room in 1..OUTSTANDING_CAPACITY {
            assert_eq!(
                state.admit(update(room, room), 20_000 + room as u64, now),
                Ok(ReceiptAdmission::Queued)
            );
        }
        assert_eq!(state.outstanding(), OUTSTANDING_CAPACITY);
        assert_eq!(
            state.admit(update(OUTSTANDING_CAPACITY, 1), 30_000, now),
            Err(ReceiptError::Full)
        );
        // The in-flight key retains admission even at full capacity.
        assert_eq!(state.admit(update(0, 10_001), 30_001, now), Ok(ReceiptAdmission::Coalesced));
        state.complete(&first, true, now);
        let latest = state.claim(now).unwrap();
        assert_eq!(latest.update, update(0, 10_001));
        state.complete(&latest, true, now);
        let mut sent = 1;
        while let Some(request) = state.claim(now) {
            state.complete(&request, true, now);
            sent += 1;
        }
        assert_eq!(sent, OUTSTANDING_CAPACITY);
        assert_eq!(state.outstanding(), 0);
        assert_eq!(state.high_water.0, OUTSTANDING_CAPACITY);
        assert_eq!(state.high_water.1, OUTSTANDING_CAPACITY);
    }

    #[test]
    fn failures_preserve_newer_targets_and_backoff_without_blocking_other_keys() {
        let now = Instant::now();
        let mut state = State::new();
        state.admit(update(0, 1), 1, now).unwrap();
        let first = state.claim(now).unwrap();
        state.admit(update(0, 2), 2, now).unwrap();
        state.complete(&first, false, now);
        state.admit(update(0, 3), 3, now + Duration::from_secs(1)).unwrap();
        state.admit(update(1, 4), 4, now).unwrap();
        let unrelated = state.claim(now).unwrap();
        assert_eq!(unrelated.update, update(1, 4));
        state.complete(&unrelated, true, now);
        assert!(state.claim(now + Duration::from_secs(1)).is_none());
        let latest = state.claim(now + RECEIPT_RETRY_INTERVAL).unwrap();
        assert_eq!(latest.update, update(0, 3));
        state.complete(&latest, true, now + RECEIPT_RETRY_INTERVAL);
        assert!(state.pending.is_empty());
    }

    #[test]
    fn duplicate_observations_advance_order_without_rolling_pending_targets_backwards() {
        let now = Instant::now();
        let mut state = State::new();
        state.admit(update(0, 1), 1, now).unwrap();
        let first = state.claim(now).unwrap();
        state.complete(&first, true, now);
        state.admit(update(0, 2), 2, now).unwrap();
        let second = state.claim(now).unwrap();
        state.admit(update(0, 3), 3, now).unwrap();
        assert_eq!(state.admit(update(0, 1), 5, now), Ok(ReceiptAdmission::Duplicate));
        assert_eq!(state.admit(update(0, 2), 6, now), Ok(ReceiptAdmission::Duplicate));
        assert_eq!(state.admit(update(0, 4), 4, now), Ok(ReceiptAdmission::Duplicate));
        assert_eq!(state.pending.values().next().unwrap().event, update(0, 3).3);
        assert_eq!(state.pending.values().next().unwrap().sequence, 6);
        state.complete(&second, true, now);
        let third = state.claim(now).unwrap();
        assert_eq!(third.update, update(0, 3));
        state.complete(&third, true, now);
        assert_eq!(state.admit(update(0, 3), 10, now), Ok(ReceiptAdmission::Duplicate));
        assert_eq!(state.admit(update(0, 4), 9, now), Ok(ReceiptAdmission::Duplicate));
        assert!(state.claim(now).is_none());
        assert_eq!(state.successful.len(), 1);
    }

    #[test]
    fn evicted_watermarks_reject_unknown_old_observations_but_preserve_accepted_pending_keys() {
        let now = Instant::now();
        let mut state = State::new();
        state.admit(update(10_000, 0), 1, now).unwrap();
        let old = state.claim(now).unwrap();
        state.complete(&old, false, now);
        for index in 0..SUCCESS_CAPACITY + 32 {
            state.admit(update(index, index), 100 + index as u64, now).unwrap();
            let request = state.claim(now).unwrap();
            state.complete(&request, true, now);
        }
        assert_eq!(state.successful.len(), SUCCESS_CAPACITY);
        assert_eq!(state.high_water.2, SUCCESS_CAPACITY);
        assert_eq!(state.admit(update(0, 9), 100, now), Err(ReceiptError::Obsolete));
        assert_eq!(
            state.admit(update(99_999, 9), 2, now),
            Err(ReceiptError::Obsolete),
            "an unknown old observation must not be reported as delivered or superseded"
        );
        assert_eq!(
            state.admit(update(10_000, 1), 2, now),
            Ok(ReceiptAdmission::Coalesced),
            "the global floor must not discard accepted pending keys with retained order evidence"
        );
        let retry = state.claim(now + RECEIPT_RETRY_INTERVAL).unwrap();
        assert_eq!(retry.update, update(10_000, 1));
        state.complete(&retry, true, now + RECEIPT_RETRY_INTERVAL);
        assert_eq!(state.admit(update(0, 10), 50_000, now), Ok(ReceiptAdmission::Queued));
    }

    #[test]
    fn late_completion_cannot_consume_a_later_retry_flight() {
        let now = Instant::now();
        let mut state = State::new();
        state.admit(update(0, 1), 1, now).unwrap();
        let first = state.claim(now).unwrap();
        state.complete(&first, false, now);
        let retry = state.claim(now + RECEIPT_RETRY_INTERVAL).unwrap();
        assert_ne!(first.generation, retry.generation);
        state.complete(&first, true, now + RECEIPT_RETRY_INTERVAL);
        assert_eq!(state.flight.as_ref().unwrap().request.generation, retry.generation);
        assert!(state.successful.is_empty());
        state.complete(&retry, true, now + RECEIPT_RETRY_INTERVAL);
        assert_eq!(state.successful.len(), 1);
    }

    #[test]
    fn privacy_and_thread_keys_remain_independent() {
        let now = Instant::now();
        let mut state = State::new();
        let public = update(0, 1);
        let mut private = public.clone();
        private.2 = ReceiptType::ReadPrivate;
        let mut thread = public.clone();
        thread.1 = ReceiptThread::Thread("$thread-root".try_into().unwrap());
        for (sequence, update) in
            [public.clone(), private.clone(), thread.clone()].into_iter().enumerate()
        {
            state.admit(update, sequence as u64 + 1, now).unwrap();
        }
        for update in [public, private, thread] {
            let request = state.claim(now).unwrap();
            assert_eq!(request.update, update);
            state.complete(&request, true, now);
        }
        assert_eq!(state.successful.len(), 3);
    }

    #[tokio::test]
    async fn idle_receiver_wakes_on_enqueue_and_last_sender_drop() {
        let (sender, mut receiver) = channel();
        let producer = sender.clone();
        let enqueue = tokio::spawn(async move {
            tokio::task::yield_now().await;
            producer.try_send(update(0, 1), 1).unwrap();
        });
        let request = tokio::time::timeout(Duration::from_secs(1), receiver.next())
            .await
            .unwrap()
            .unwrap();
        enqueue.await.unwrap();
        assert_eq!(request.update, update(0, 1));
        receiver.complete(&request, true);
        drop(sender);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), receiver.next())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn receiver_drop_seals_pending_work_and_account_state_is_isolated() {
        let (sender, mut receiver) = channel();
        let (other, _other_receiver) = channel();
        sender.try_send(update(0, 1), 1).unwrap();
        let request = receiver.try_next().unwrap();
        sender.try_send(update(0, 2), 2).unwrap();
        assert_eq!(sender.stats().flight, 1);
        drop(receiver);
        assert_eq!(sender.try_send(update(0, 3), 3), Err(ReceiptError::Closed));
        let stats = sender.stats();
        assert!(stats.closed);
        assert_eq!(
            (stats.outstanding_keys, stats.pending_keys, stats.flight, stats.successful_keys),
            (0, 0, 0, 0)
        );
        assert_eq!(stats.retired_keys, 1);
        assert_eq!(stats.max_outstanding_keys, 1);
        assert_eq!(stats.max_pending_keys, 1);
        assert_eq!(stats.max_successful_keys, 0);
        assert_eq!(request.update, update(0, 1), "issued descriptor remains immutable");
        assert_eq!(other.try_send(update(0, 3), 1), Ok(ReceiptAdmission::Queued));
    }

    #[test]
    fn retirement_retires_queued_keys_while_the_issued_request_settles() {
        let (sender, mut receiver) = channel();
        sender.try_send(update(0, 1), 1).unwrap();
        let issued = receiver.try_next().unwrap();
        sender.try_send(update(1, 2), 2).unwrap();
        let retired = sender.close(CloseReason::Retired);
        assert_eq!(retired.pending_keys, 1);
        assert!(retired.in_flight);
        assert_eq!((sender.stats().pending_keys, sender.stats().flight), (0, 1));
        assert_eq!(sender.try_send(update(0, 3), 3), Err(ReceiptError::Closed));
        receiver.complete(&issued, true);
        assert_eq!((sender.stats().flight, sender.stats().successful_keys), (0, 0));
        assert!(receiver.try_next().is_none());
    }
}
