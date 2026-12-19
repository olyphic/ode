//! Application-owned notification records and activation admission, independent of UI/account workers.
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use futures::future::BoxFuture;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore, oneshot, watch};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(all(feature = "desktop", target_os = "linux"))]
mod linux;
#[cfg(all(feature = "desktop", target_os = "macos"))]
mod macos;
#[cfg(all(feature = "desktop", target_os = "windows"))]
mod windows;

pub const MAX_RECORDS: usize = 128;
pub const MAX_FRAME_BYTES: usize = 16 * 1024;
pub const MAX_TOKEN_BYTES: usize = 4096;
const MAX_PRESENTATION_BYTES: usize = 12 * 1024;
const MAX_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const NATIVE_DEADLINE: Duration = Duration::from_secs(120);
const CAPACITY_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NotificationId(String);

impl NotificationId {
    #[allow(dead_code)] // Platform adapters may use Display instead.
    pub fn as_str(&self) -> &str {
        &self.0
    }
    #[allow(dead_code)] // Needed only by native transports returning opaque strings.
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32 &&
            value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| Self(value.to_owned()))
    }
    fn random() -> Result<Self, String> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes)
            .map_err(|_| "Could not allocate a notification identity.".to_owned())?;
        Ok(Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect()))
    }
}
impl fmt::Display for NotificationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Debug for NotificationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NotificationId").field(&self.0).finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct AccountIdentity {
    pub registry: PathBuf,
    pub account_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ThreadScope {
    Main,
    Root(OwnedEventId),
    Unresolved,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationTarget {
    pub account: AccountIdentity,
    pub room: OwnedRoomId,
    pub event: Option<OwnedEventId>,
    pub thread: ThreadScope,
}

#[derive(Clone, Serialize)]
pub struct NotificationPresentation {
    pub summary: String,
    pub body: Option<String>,
    pub sound_hint: Option<String>,
    pub expires_at: SystemTime,
}

fn quoted_bytes(text: &str) -> usize {
    text.chars()
        .map(|c| {
            match c {
                '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                c if c < '\u{20}' => 6,
                c => c.len_utf8(),
            }
        })
        .sum()
}

fn fitted_text(text: &str, budget: usize) -> String {
    let mut bytes = 0;
    let mut end = 0;
    for (index, grapheme) in text.grapheme_indices(true) {
        let size = quoted_bytes(grapheme);
        if size > budget.saturating_sub(bytes) {
            break;
        }
        bytes += size;
        end = index + grapheme.len();
    }
    text[..end].to_owned()
}

impl NotificationPresentation {
    fn bounded(mut self) -> Result<Self, String> {
        if self.sound_hint.as_ref().is_some_and(|hint| hint.len() > 1024) {
            return Err("Notification sound metadata is too long.".into());
        }
        self.expires_at = self.expires_at.min(SystemTime::now() + MAX_LIFETIME);
        self.summary = fitted_text(&self.summary, 2048);
        let metadata = serde_json::to_vec(&Self {
            summary: self.summary.clone(),
            body: None,
            sound_hint: self.sound_hint.clone(),
            expires_at: self.expires_at,
        })
        .map_err(|_| "Could not encode notification metadata.".to_owned())?;
        let budget = MAX_PRESENTATION_BYTES.saturating_sub(metadata.len() + 32);
        self.body = self.body.as_deref().map(|body| fitted_text(body, budget));
        // No oversized input was serialized: previews have already been shortened.
        if serde_json::to_vec(&self)
            .map_err(|_| "Could not encode notification.".to_owned())?
            .len() >
            MAX_PRESENTATION_BYTES.min(MAX_FRAME_BYTES - 1024)
        {
            return Err("Notification metadata exceeds its bounded frame.".into());
        }
        Ok(self)
    }
}

#[derive(Clone)]
pub struct ActivationRequest {
    pub notification_id: NotificationId,
    pub generation: u64,
    pub target: NotificationTarget,
    pub activation_token: Option<String>,
}

#[cfg(any(test, all(feature = "desktop", target_os = "macos")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationPermission {
    Granted,
    Denied,
}

pub trait NativeAdapter: Send + Sync {
    #[cfg(any(test, all(feature = "desktop", target_os = "macos")))]
    fn request_permission(&self) -> BoxFuture<'static, Result<NotificationPermission, String>> {
        Box::pin(async { Ok(NotificationPermission::Granted) })
    }
    fn show(
        &self,
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
    ) -> BoxFuture<'static, Result<(), String>>;
    fn close(&self, id: NotificationId) -> BoxFuture<'static, Result<(), String>>;
    fn shutdown(&self) -> BoxFuture<'static, Result<(), String>>;
}

#[cfg(not(all(
    feature = "desktop",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
struct NoDesktop;
#[cfg(not(all(
    feature = "desktop",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
impl NativeAdapter for NoDesktop {
    fn show(
        &self,
        _: NotificationId,
        _: NotificationPresentation,
        _: ResponseSink,
    ) -> BoxFuture<'static, Result<(), String>> {
        Box::pin(async { Err("Desktop notifications are unavailable in this build.".into()) })
    }
    fn close(&self, _: NotificationId) -> BoxFuture<'static, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

fn native_adapter() -> Arc<dyn NativeAdapter> {
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    {
        return linux::adapter();
    }
    #[cfg(all(feature = "desktop", target_os = "macos"))]
    {
        return macos::adapter();
    }
    #[cfg(all(feature = "desktop", target_os = "windows"))]
    {
        return windows::adapter();
    }
    #[cfg(not(all(
        feature = "desktop",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )))]
    {
        Arc::new(NoDesktop)
    }
}

struct Lease {
    active: AtomicBool,
}
struct Record {
    target: NotificationTarget,
    presentation: Option<NotificationPresentation>,
    expires: Instant,
    sequence: u64,
    activated: bool,
    closing: bool,
    completion: Option<oneshot::Sender<Result<(), String>>>,
}
#[derive(Default)]
struct State {
    records: HashMap<NotificationId, Record>,
    producers: HashMap<AccountIdentity, Weak<Lease>>,
    pending: Option<ActivationRequest>,
    sequence: u64,
    generation: u64,
    shutdown: bool,
}
struct Inner {
    #[cfg(any(test, all(feature = "desktop", target_os = "macos")))]
    permission_requested: AtomicBool,
    state: Mutex<State>,
    revision: watch::Sender<u64>,
    wake: Notify,
    changed: Notify,
    ingress: Arc<Semaphore>,
    adapter: Arc<dyn NativeAdapter>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn bump(&self, state: &mut State) {
        state.generation = state.generation.wrapping_add(1).max(1);
        self.revision.send_replace(state.generation);
    }
}

#[derive(Clone)]
pub struct Service(Arc<Inner>);
pub fn service() -> Service {
    static SERVICE: OnceLock<Service> = OnceLock::new();
    SERVICE.get_or_init(|| Service::with_adapter(native_adapter())).clone()
}

impl Service {
    pub fn with_adapter(adapter: Arc<dyn NativeAdapter>) -> Self {
        let (revision, _) = watch::channel(0);
        Self(Arc::new(Inner {
            #[cfg(any(test, all(feature = "desktop", target_os = "macos")))]
            permission_requested: AtomicBool::new(false),
            state: Mutex::new(State::default()),
            revision,
            wake: Notify::new(),
            changed: Notify::new(),
            ingress: Arc::new(Semaphore::new(64)),
            adapter,
            worker: Mutex::new(None),
        }))
    }
    /// Startup permission never creates a notification record or takes the delivery queue.
    #[cfg(any(test, all(feature = "desktop", target_os = "macos")))]
    pub async fn request_permission_once(
        &self,
        notifications: &crate::config::Notifications,
    ) -> Option<Result<NotificationPermission, String>> {
        #[cfg(feature = "desktop")]
        let desktop = notifications.channels.desktop;
        #[cfg(not(feature = "desktop"))]
        let desktop = false;
        if !notifications.enabled ||
            !desktop ||
            self.0.state().shutdown ||
            self.0.permission_requested.swap(true, Ordering::AcqRel)
        {
            return None;
        }
        Some(self.0.adapter.request_permission().await)
    }
    fn start(&self) -> Result<(), String> {
        let mut worker = self.0.worker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if worker.is_none() {
            let runtime = tokio::runtime::Handle::try_current()
                .map_err(|_| "No notification runtime is running.".to_owned())?;
            *worker = Some(runtime.spawn(run(self.0.clone())));
        }
        Ok(())
    }
    pub fn producer(&self, account: AccountIdentity) -> Producer {
        let lease = Arc::new(Lease { active: AtomicBool::new(true) });
        let mut state = self.0.state();
        state.producers.retain(|_, old| {
            old.upgrade().is_some_and(|lease| lease.active.load(Ordering::Acquire))
        });
        if let Some(old) = state
            .producers
            .insert(account.clone(), Arc::downgrade(&lease))
            .and_then(|old| old.upgrade())
        {
            old.active.store(false, Ordering::Release);
        }
        if state.shutdown {
            lease.active.store(false, Ordering::Release);
        }
        Producer { service: self.clone(), account, lease }
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.revision.subscribe()
    }
    pub fn peek_pending(&self) -> Option<ActivationRequest> {
        self.0.state().pending.clone()
    }
    pub fn ack(&self, id: &NotificationId, generation: u64) {
        let mut state = self.0.state();
        if state.pending.as_ref().is_some_and(|pending| {
            &pending.notification_id == id && pending.generation == generation
        }) {
            state.pending = None;
            self.0.bump(&mut state);
        }
    }
    pub fn sink(&self) -> ResponseSink {
        ResponseSink(Arc::downgrade(&self.0))
    }
    pub fn invalidate_account(&self, account: &AccountIdentity) {
        let mut state = self.0.state();
        if let Some(lease) = state.producers.remove(account).and_then(|lease| lease.upgrade()) {
            lease.active.store(false, Ordering::Release);
        }
        for record in state
            .records
            .values_mut()
            .filter(|record| &record.target.account == account)
        {
            record.closing = true;
        }
        if state
            .pending
            .as_ref()
            .is_some_and(|pending| &pending.target.account == account)
        {
            state.pending = None;
            self.0.bump(&mut state);
        }
        drop(state);
        self.0.wake.notify_one();
    }
    pub async fn shutdown(&self) {
        {
            let mut state = self.0.state();
            state.shutdown = true;
            state.pending = None;
            for lease in state.producers.values().filter_map(Weak::upgrade) {
                lease.active.store(false, Ordering::Release);
            }
            for record in state.records.values_mut() {
                record.closing = true;
            }
            self.0.bump(&mut state);
        }
        self.0.wake.notify_one();
        let worker = self
            .0
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(mut worker) = worker &&
            tokio::time::timeout(Duration::from_secs(5), &mut worker).await.is_err()
        {
            worker.abort();
        }
        let _ = tokio::time::timeout(Duration::from_secs(15), self.0.adapter.shutdown()).await;
        let mut state = self.0.state();
        for (_, mut record) in state.records.drain() {
            if let Some(completion) = record.completion.take() {
                let _ = completion.send(Err("Notification service shut down.".into()));
            }
        }
        state.producers.clear();
    }
}

/// Non-owning authorization for renderer output. No account/vault or service lifetime is retained.
#[derive(Clone)]
pub(crate) struct PublicationPermit {
    service: Weak<Inner>,
    lease: Weak<Lease>,
}

impl PublicationPermit {
    /// Serialize the final write with producer replacement, logout and retirement.
    pub(crate) fn with_active<T>(&self, write: impl FnOnce() -> T) -> Option<T> {
        let service = self.service.upgrade()?;
        let lease = self.lease.upgrade()?;
        let state = service.state();
        if state.shutdown || !lease.active.load(Ordering::Acquire) {
            return None;
        }
        Some(write())
    }
}

#[derive(Clone)]
pub struct Producer {
    service: Service,
    account: AccountIdentity,
    lease: Arc<Lease>,
}
impl Producer {
    pub fn account(&self) -> &AccountIdentity {
        &self.account
    }
    pub(crate) fn publication_permit(&self) -> PublicationPermit {
        PublicationPermit {
            service: Arc::downgrade(&self.service.0),
            lease: Arc::downgrade(&self.lease),
        }
    }
    pub fn retire(&self) {
        let _state = self.service.0.state();
        self.lease.active.store(false, Ordering::Release);
    }
    pub async fn show(
        &self,
        target: NotificationTarget,
        presentation: NotificationPresentation,
    ) -> Result<DismissalHandle, String> {
        if target.account != self.account {
            return Err("Notification target belongs to another account.".into());
        }
        let _ingress = self
            .service
            .0
            .ingress
            .clone()
            .try_acquire_owned()
            .map_err(|_| "Notification admission is busy.".to_owned())?;
        let presentation = presentation.bounded()?;
        let lifetime = presentation
            .expires_at
            .duration_since(SystemTime::now())
            .map_err(|_| "Notification has expired.".to_owned())?
            .min(MAX_LIFETIME);
        self.service.start()?;
        let id = NotificationId::random()?;
        let (completion, completed) = oneshot::channel();
        let mut completion = Some(completion);
        let deadline = Instant::now() + CAPACITY_DEADLINE;
        loop {
            let capacity_changed = self.service.0.changed.notified();
            tokio::pin!(capacity_changed);
            capacity_changed.as_mut().enable();
            {
                let mut state = self.service.0.state();
                let current = state.producers.get(&self.account).and_then(Weak::upgrade);
                if state.shutdown ||
                    !self.lease.active.load(Ordering::Acquire) ||
                    !current.as_ref().is_some_and(|lease| Arc::ptr_eq(lease, &self.lease))
                {
                    return Err("Notification producer has retired.".into());
                }
                if state.records.len() < MAX_RECORDS {
                    state.sequence = state.sequence.wrapping_add(1);
                    let sequence = state.sequence;
                    let expires = Instant::now() +
                        lifetime.min(
                            presentation
                                .expires_at
                                .duration_since(SystemTime::now())
                                .unwrap_or_default(),
                        );
                    state.records.insert(id.clone(), Record {
                        target,
                        presentation: Some(presentation),
                        expires,
                        sequence,
                        activated: false,
                        closing: false,
                        completion: completion.take(),
                    });
                    break;
                }
                if let Some((_, oldest)) = state
                    .records
                    .iter_mut()
                    .filter(|(_, record)| !record.closing)
                    .min_by_key(|(_, record)| record.sequence)
                {
                    oldest.closing = true;
                }
            }
            self.service.0.wake.notify_one();
            if tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), capacity_changed)
                .await
                .is_err()
            {
                return Err("Notification capacity did not become available.".into());
            }
        }
        self.service.0.wake.notify_one();
        let handle = DismissalHandle { service: Arc::downgrade(&self.service.0), id };
        match tokio::time::timeout(NATIVE_DEADLINE + Duration::from_secs(1), completed).await {
            Ok(Ok(Ok(()))) => Ok(handle),
            Ok(Ok(Err(error))) => Err(error),
            _ => {
                handle.dismiss();
                Err("Notification delivery did not finish.".into())
            },
        }
    }
}

/// Dropping an account-local reference never withdraws an application-owned notification.
pub struct DismissalHandle {
    service: Weak<Inner>,
    id: NotificationId,
}
impl DismissalHandle {
    #[allow(dead_code)] // Correlation is optional for account-local dismissal indices.
    pub fn id(&self) -> &NotificationId {
        &self.id
    }
    pub fn is_active(&self) -> bool {
        self.service.upgrade().is_some_and(|inner| {
            inner.state().records.get(&self.id).is_some_and(|record| {
                !record.closing && !record.activated && record.expires > Instant::now()
            })
        })
    }
    pub fn dismiss(&self) {
        if let Some(inner) = self.service.upgrade() {
            if let Some(record) = inner.state().records.get_mut(&self.id) {
                record.closing = true;
            }
            inner.wake.notify_one();
        }
    }
}

#[derive(Clone)]
pub struct ResponseSink(Weak<Inner>);
impl ResponseSink {
    /// Accept before any native close/expiry can discard the immutable target.
    pub fn activate(&self, id: &NotificationId, token: Option<String>) -> bool {
        let Some(inner) = self.0.upgrade() else {
            return false;
        };
        let mut state = inner.state();
        if state.shutdown {
            return false;
        }
        let Some(record) = state.records.get_mut(id) else {
            return false;
        };
        if record.activated || record.closing || record.expires <= Instant::now() {
            return false;
        }
        record.activated = true;
        record.closing = true;
        let target = record.target.clone();
        inner.bump(&mut state);
        state.pending = Some(ActivationRequest {
            notification_id: id.clone(),
            generation: state.generation,
            target,
            activation_token: token.filter(|token| token.len() <= MAX_TOKEN_BYTES),
        });
        drop(state);
        inner.wake.notify_one();
        true
    }
    pub fn closed(&self, id: &NotificationId) {
        if let Some(inner) = self.0.upgrade() {
            if let Some(record) = inner.state().records.get_mut(id) {
                record.closing = true;
            }
            inner.wake.notify_one();
        }
    }
    pub fn failed(&self, id: &NotificationId) {
        self.closed(id);
    }
}

enum Work {
    Show(NotificationId, NotificationPresentation),
    Close(NotificationId),
}

struct InFlight {
    id: NotificationId,
    future: BoxFuture<'static, Result<(), String>>,
}

async fn run(inner: Arc<Inner>) {
    let mut showing: Option<InFlight> = None;
    loop {
        let wake = inner.wake.notified();
        let work = {
            let mut state = inner.state();
            for record in state.records.values_mut() {
                if record.expires <= Instant::now() {
                    record.closing = true;
                }
            }
            if showing.as_ref().is_some_and(|inflight| {
                state.records.get(&inflight.id).is_none_or(|record| record.closing)
            }) {
                // Native close below must cancel any queued or late delivery for this ID.
                showing = None;
            }
            if let Some((id, _)) = state.records.iter_mut().find(|(_, record)| record.closing) {
                Some(Work::Close(id.clone()))
            } else if showing.is_none() {
                if let Some((id, record)) = state
                    .records
                    .iter_mut()
                    .filter(|(_, record)| record.presentation.is_some())
                    .min_by_key(|(_, record)| record.sequence)
                {
                    Some(Work::Show(
                        id.clone(),
                        record.presentation.take().expect("selected queued presentation"),
                    ))
                } else if state.shutdown {
                    return;
                } else {
                    None
                }
            } else {
                None
            }
        };
        match work {
            Some(Work::Show(id, presentation)) => {
                let sink = Service(inner.clone()).sink();
                let future = inner.adapter.show(id.clone(), presentation, sink);
                showing = Some(InFlight {
                    id,
                    future: Box::pin(async move {
                        tokio::time::timeout(NATIVE_DEADLINE, future).await.unwrap_or_else(|_| {
                            Err("Native notification delivery timed out.".into())
                        })
                    }),
                });
                continue;
            },
            Some(Work::Close(id)) => {
                let _ =
                    tokio::time::timeout(Duration::from_secs(3), inner.adapter.close(id.clone()))
                        .await;
                {
                    let mut state = inner.state();
                    if let Some(mut record) = state.records.remove(&id) &&
                        let Some(completion) = record.completion.take()
                    {
                        let _ = completion
                            .send(Err("Notification was retired before delivery.".into()));
                    }
                }
                inner.changed.notify_waiters();
                continue;
            },
            None => {},
        }
        if let Some(inflight) = showing.as_mut() {
            let result = tokio::select! {
                result = &mut inflight.future => Some(result),
                _ = wake => None,
                _ = tokio::time::sleep(Duration::from_secs(1)) => None,
            };
            if let Some(result) = result {
                let completed = showing.take().expect("completed native delivery");
                let mut state = inner.state();
                if let Some(record) = state.records.get_mut(&completed.id) {
                    if result.is_err() {
                        record.closing = true;
                    }
                    if let Some(completion) = record.completion.take() {
                        let _ = completion.send(result);
                    }
                }
            }
        } else {
            tokio::select! { _ = wake => {}, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[derive(Default)]
    struct Fake {
        sent: Mutex<Vec<(NotificationId, ResponseSink)>>,
        closed: AtomicUsize,
        permission_calls: AtomicUsize,
        permission_denied: AtomicBool,
        permission_hang: AtomicBool,
        hang: AtomicBool,
        changed: Notify,
    }
    impl NativeAdapter for Fake {
        fn request_permission(&self) -> BoxFuture<'static, Result<NotificationPermission, String>> {
            self.permission_calls.fetch_add(1, Ordering::AcqRel);
            self.changed.notify_one();
            let denied = self.permission_denied.load(Ordering::Acquire);
            let hang = self.permission_hang.load(Ordering::Acquire);
            Box::pin(async move {
                if hang {
                    futures::future::pending().await
                } else {
                    Ok(if denied {
                        NotificationPermission::Denied
                    } else {
                        NotificationPermission::Granted
                    })
                }
            })
        }
        fn show(
            &self,
            id: NotificationId,
            _: NotificationPresentation,
            sink: ResponseSink,
        ) -> BoxFuture<'static, Result<(), String>> {
            self.sent.lock().unwrap().push((id, sink));
            self.changed.notify_one();
            let hang = self.hang.load(Ordering::Acquire);
            Box::pin(async move {
                if hang {
                    futures::future::pending().await
                } else {
                    Ok(())
                }
            })
        }
        fn close(&self, _: NotificationId) -> BoxFuture<'static, Result<(), String>> {
            self.closed.fetch_add(1, Ordering::AcqRel);
            self.changed.notify_one();
            Box::pin(async { Ok(()) })
        }
        fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }
    #[test]
    fn publication_and_retirement_have_one_serial_order_without_retaining_owners() {
        let service = Service::with_adapter(Arc::new(Fake::default()));
        let producer = service.producer(account());
        let permit = producer.publication_permit();
        let after = permit.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let writer = std::thread::spawn(move || {
            permit.with_active(|| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                42
            })
        });
        entered_rx.recv().unwrap();
        assert!(
            matches!(service.0.state.try_lock(), Err(std::sync::TryLockError::WouldBlock)),
            "write holds the same lock used by retirement"
        );
        let (retiring_tx, retiring_rx) = std::sync::mpsc::sync_channel(1);
        let (retired_tx, retired_rx) = std::sync::mpsc::sync_channel(1);
        let retiring = std::thread::spawn(move || {
            retiring_tx.send(()).unwrap();
            producer.retire();
            retired_tx.send(()).unwrap();
            producer
        });
        retiring_rx.recv().unwrap();
        assert!(matches!(retired_rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        release_tx.send(()).unwrap();
        assert_eq!(writer.join().unwrap(), Some(42));
        let producer = retiring.join().unwrap();
        assert_eq!(after.with_active(|| panic!("retired")), None::<()>);
        let weak_lease = Arc::downgrade(&producer.lease);
        let weak_service = Arc::downgrade(&service.0);
        drop(producer);
        drop(service);
        assert!(weak_lease.upgrade().is_none());
        assert!(weak_service.upgrade().is_none());
        assert_eq!(after.with_active(|| panic!("dropped")), None::<()>);
    }

    #[tokio::test]
    async fn replacement_and_shutdown_revoke_unwritten_publication_permits() {
        let service = Service::with_adapter(Arc::new(Fake::default()));
        let old = service.producer(account());
        let stale = old.publication_permit();
        let current = service.producer(account());
        assert_eq!(stale.with_active(|| panic!("replaced")), None::<()>);
        let permit = current.publication_permit();
        assert_eq!(permit.with_active(|| 7), Some(7));
        service.shutdown().await;
        assert_eq!(permit.with_active(|| panic!("shutdown")), None::<()>);
        let after_shutdown = service.producer(account());
        assert_eq!(
            after_shutdown.publication_permit().with_active(|| panic!("shutdown")),
            None::<()>
        );
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn startup_permission_is_gated_once_and_does_not_send_a_notification() {
        let fake = Arc::new(Fake::default());
        fake.permission_denied.store(true, Ordering::Release);
        let service = Service::with_adapter(fake.clone());
        let mut settings = crate::config::Notifications::default();
        assert_eq!(service.request_permission_once(&settings).await, None);
        settings.enabled = true;
        settings.channels.desktop = false;
        settings.channels.terminal = true;
        assert_eq!(service.request_permission_once(&settings).await, None);
        settings.channels.desktop = true;
        assert_eq!(
            service.request_permission_once(&settings).await,
            Some(Ok(NotificationPermission::Denied))
        );
        assert_eq!(service.clone().request_permission_once(&settings).await, None);
        assert_eq!(fake.permission_calls.load(Ordering::Acquire), 1);
        assert!(fake.sent.lock().unwrap().is_empty());
        assert!(service.0.state().records.is_empty());
        service.shutdown().await;
        let retired = Service::with_adapter(fake.clone());
        retired.shutdown().await;
        assert_eq!(retired.request_permission_once(&settings).await, None);
        assert_eq!(fake.permission_calls.load(Ordering::Acquire), 1);
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn pending_startup_permission_does_not_block_shutdown_or_create_toast_records() {
        let fake = Arc::new(Fake::default());
        fake.permission_hang.store(true, Ordering::Release);
        let service = Service::with_adapter(fake.clone());
        let settings = crate::config::Notifications { enabled: true, ..Default::default() };
        let owner = service.clone();
        let permission =
            tokio::spawn(async move { owner.request_permission_once(&settings).await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while fake.permission_calls.load(Ordering::Acquire) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_millis(500), service.shutdown())
            .await
            .unwrap();
        assert!(service.0.state().records.is_empty());
        assert!(fake.sent.lock().unwrap().is_empty());
        assert_eq!(
            service
                .request_permission_once(&crate::config::Notifications {
                    enabled: true,
                    ..Default::default()
                })
                .await,
            None
        );
        permission.abort();
        assert!(permission.await.unwrap_err().is_cancelled());
    }

    fn account() -> AccountIdentity {
        AccountIdentity {
            registry: PathBuf::from("/synthetic/registry.sqlite3"),
            account_id: "synthetic-account-id".into(),
        }
    }
    fn target(number: usize) -> NotificationTarget {
        NotificationTarget {
            account: account(),
            room: "!synthetic:test.invalid".try_into().unwrap(),
            event: Some(format!("$event{number}").try_into().unwrap()),
            thread: ThreadScope::Main,
        }
    }
    fn presentation() -> NotificationPresentation {
        NotificationPresentation {
            summary: "Synthetic notification".into(),
            body: Some("Synthetic body".into()),
            sound_hint: None,
            expires_at: SystemTime::now() + Duration::from_secs(60),
        }
    }

    #[tokio::test]
    async fn accepted_click_survives_close_and_retirement_but_logout_invalidates_it() {
        let fake = Arc::new(Fake::default());
        let service = Service::with_adapter(fake.clone());
        let producer = service.producer(account());
        let expected = target(1);
        let handle = producer.show(expected.clone(), presentation()).await.unwrap();
        let id = handle.id().clone();
        drop(handle); // Local index/store retirement must not close the native record.
        producer.retire();
        assert!(service.sink().activate(&id, Some("synthetic-token".into())));
        service.sink().closed(&id);
        assert_eq!(service.peek_pending().unwrap().target, expected);
        assert!(!service.sink().activate(&id, None));
        service.invalidate_account(&account());
        assert!(service.peek_pending().is_none());
        service.shutdown().await;
    }

    #[tokio::test]
    async fn producer_generation_and_account_equality_reject_late_show() {
        let service = Service::with_adapter(Arc::new(Fake::default()));
        let old = service.producer(account());
        let current = service.producer(account());
        assert!(old.show(target(1), presentation()).await.is_err());
        let mut other = target(2);
        other.account.account_id = "another-account".into();
        assert!(current.show(other, presentation()).await.is_err());
        let handle = current.show(target(3), presentation()).await.unwrap();
        current.retire();
        assert!(handle.is_active());
        assert!(current.show(target(4), presentation()).await.is_err());
        service.shutdown().await;
    }

    #[tokio::test]
    async fn activation_latch_is_independent_of_full_show_ingress_and_ack_is_correlated() {
        let service = Service::with_adapter(Arc::new(Fake::default()));
        let producer = service.producer(account());
        let first = producer.show(target(1), presentation()).await.unwrap();
        let second = producer.show(target(2), presentation()).await.unwrap();
        let permits: Vec<_> = (0..64)
            .map(|_| service.0.ingress.clone().try_acquire_owned().unwrap())
            .collect();
        assert!(service.sink().activate(first.id(), None));
        let old = service.peek_pending().unwrap();
        assert!(service.sink().activate(second.id(), None));
        service.ack(&old.notification_id, old.generation);
        service.sink().closed(second.id());
        let current = service.peek_pending().unwrap();
        assert_eq!(current.notification_id, *second.id());
        service.ack(&current.notification_id, current.generation);
        assert!(service.peek_pending().is_none());
        drop(permits);
        service.shutdown().await;
    }

    #[tokio::test]
    async fn oldest_native_record_is_withdrawn_before_capacity_is_reused() {
        let fake = Arc::new(Fake::default());
        let service = Service::with_adapter(fake.clone());
        let producer = service.producer(account());
        let mut handles = Vec::new();
        for number in 0..MAX_RECORDS {
            handles.push(producer.show(target(number), presentation()).await.unwrap());
        }
        let newest = tokio::time::timeout(
            Duration::from_secs(2),
            producer.show(target(MAX_RECORDS), presentation()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!handles[0].is_active());
        assert!(handles[1].is_active());
        assert!(newest.is_active());
        assert_eq!(service.0.state().records.len(), MAX_RECORDS);
        assert!(fake.closed.load(Ordering::Acquire) >= 1);
        service.shutdown().await;
    }

    #[tokio::test]
    async fn a_permission_wait_does_not_block_close_logout_or_shutdown() {
        let fake = Arc::new(Fake::default());
        let service = Service::with_adapter(fake.clone());
        let producer = service.producer(account());
        let visible = producer.show(target(1), presentation()).await.unwrap();
        fake.hang.store(true, Ordering::Release);
        let waiting_producer = producer.clone();
        let waiting =
            tokio::spawn(async move { waiting_producer.show(target(2), presentation()).await });
        while fake.sent.lock().unwrap().len() < 2 {
            fake.changed.notified().await;
        }
        visible.dismiss();
        tokio::time::timeout(Duration::from_secs(1), async {
            while fake.closed.load(Ordering::Acquire) < 1 {
                fake.changed.notified().await;
            }
        })
        .await
        .unwrap();
        service.invalidate_account(&account());
        assert!(
            tokio::time::timeout(Duration::from_secs(1), waiting)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), service.shutdown())
            .await
            .unwrap();
        assert!(service.0.state().records.is_empty());
    }

    #[test]
    fn preview_budget_counts_json_expansion_and_preserves_graphemes() {
        let mut value = presentation();
        value.summary = "\"".repeat(10_000);
        value.body = Some("👨‍👩‍👧‍👦\n\"".repeat(10_000));
        let bounded = value.bounded().unwrap();
        assert!(serde_json::to_vec(&bounded).unwrap().len() <= MAX_PRESENTATION_BYTES);
        let text = bounded.body.unwrap();
        assert!(!text.ends_with('\u{200d}'));
        assert_eq!(bounded.summary.len(), 1024);
    }
}
