//! Read-only, bounded reconciliation for visible cards bridging history corridors.
//! A generic SDK receiver has no room-observer side effects. Room cache handles
//! exist only during a cancellable local/durable read, never across idle waits.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::super::model::{BackendEvent, MessageItem, Snapshot, ViewKey};
use super::super::publish::{PublishError, Publisher};
use super::{Client, PreparedRich, ProgramStore, message_item};
use crate::base::HistoryPin;
use crate::message::Message;
use crate::prelude::{AsyncProgramStore, EventId, OwnedEventId, ReceiptThread};

pub(crate) const MAX_PINS: usize = 128;
const MAX_RAW_EVENTS: usize = 4096;
const MAX_PIN_BYTES: usize = 2 * 1024 * 1024;
const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct Request {
    view: ViewKey,
    request: u64,
    events: Vec<String>,
}

type WeakStore = Weak<crate::store::StateStore<ProgramStore>>;

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Service {
    desired: watch::Sender<Option<Request>>,
    task: JoinHandle<()>,
    store: WeakStore,
    owner: u64,
}

impl Service {
    pub(crate) fn start(client: Client, store: &AsyncProgramStore, publisher: Publisher) -> Self {
        let (desired, receiver) = watch::channel(None);
        let owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let store = Arc::downgrade(store);
        let task_store = store.clone();
        let task = tokio::spawn(async move {
            run(client, task_store.clone(), publisher, receiver, owner).await;
            expire_owned(&task_store, owner, None).await;
        });
        Self { desired, task, store, owner }
    }

    pub(crate) fn request(&self, view: ViewKey, request: u64, mut events: Vec<String>) {
        events.truncate(MAX_PINS);
        let mut seen = HashSet::new();
        events.retain(|event| {
            event.len() <= 1024 &&
                <&EventId>::try_from(event.as_str()).is_ok() &&
                seen.insert(event.clone())
        });
        if events.is_empty() {
            self.clear();
            return;
        }
        events.shrink_to_fit();
        let desired = Some(Request { view, request, events });
        self.desired.send_if_modified(|current| {
            if *current == desired {
                false
            } else {
                *current = desired;
                true
            }
        });
    }

    pub(crate) fn clear(&self) {
        self.desired.send_if_modified(|current| current.take().is_some());
    }

    #[cfg(test)]
    pub(crate) fn is_idle_for_test(&self) -> bool {
        self.desired.borrow().is_none()
    }

    pub(crate) async fn shutdown(&mut self) {
        self.clear();
        self.task.abort();
        let _ = (&mut self.task).await;
        expire_owned(&self.store, self.owner, None).await;
    }
}

async fn refresh(
    client: &Client,
    store: &WeakStore,
    request: &Request,
) -> (Vec<MessageItem>, HashMap<OwnedEventId, HistoryPin>) {
    use matrix_sdk::ruma::events::receipt::ReceiptType;

    let Ok(room) = super::room(client, &request.view.room) else {
        return (Vec::new(), HashMap::new());
    };
    let Ok((cache, handle)) = room.event_cache().await else {
        return (Vec::new(), HashMap::new());
    };
    let settings = {
        let Some(store) = store.upgrade() else {
            return (Vec::new(), HashMap::new());
        };
        let locked = store.lock().await;
        locked.application.settings.clone()
    };
    let mut snapshot = Snapshot {
        view: Some(request.view.clone()),
        ..Default::default()
    };
    let mut rich = PreparedRich::default();
    let mut semantic = HashMap::new();
    let mut remaining = MAX_BATCH_BYTES;
    for id in &request.events {
        let Ok(id) = <&EventId>::try_from(id.as_str()) else {
            continue;
        };
        // The SDK currently returns an owned transitive relation closure. Keep
        // only one such lookup alive; bound accepted source before projection.
        let Ok(Some((original, relations))) = cache.find_event_with_relations(id, None).await
        else {
            continue;
        };
        if original.event_id() != Some(id) || relations.len() >= MAX_RAW_EVENTS {
            continue;
        }
        let bytes = std::iter::once(&original)
            .chain(&relations)
            .try_fold(0usize, |size, event| size.checked_add(event.raw().json().get().len()));
        let Some(bytes) = bytes.filter(|bytes| *bytes <= MAX_PIN_BYTES && *bytes <= remaining)
        else {
            continue;
        };
        remaining -= bytes;
        let mut info = crate::worker::reply_context_projection(
            &room,
            std::iter::once(original).chain(relations).collect(),
            &settings,
        );
        let category = info.get_receipt_thread(id);
        let scope_matches = match (request.view.thread.as_deref(), &category) {
            (None, Some(ReceiptThread::Main)) => true,
            (Some(root), _) if id.as_str() == root => true,
            (Some(root), Some(ReceiptThread::Thread(actual))) => actual.as_str() == root,
            _ => false,
        };
        if !scope_matches || info.get_event(id).is_none() {
            continue;
        }
        if settings.effective_tunables().read_receipt_display {
            let mut categories = vec![
                category.unwrap_or(ReceiptThread::Main),
                ReceiptThread::Unthreaded,
            ];
            if request.view.thread.is_none() {
                categories.push(ReceiptThread::Thread(id.to_owned()));
            }
            for category in categories {
                if let Ok(receipts) =
                    room.load_event_receipts(ReceiptType::Read, &category, id).await
                {
                    for (user, _) in receipts {
                        info.set_receipt(category.clone(), user, id.to_owned());
                    }
                }
            }
        }
        let users: HashSet<_> = info
            .get_event(id)
            .map(|message| message.sender.clone())
            .into_iter()
            .chain(
                info.reactions
                    .values()
                    .flat_map(|reactions| reactions.values().map(|(_, user, _)| user.clone())),
            )
            .chain(info.user_receipts.values().flat_map(|users| users.keys().cloned()))
            .collect();
        if let Some(store) = store.upgrade() {
            let locked = store.lock().await;
            if let Some(current) = locked.application.rooms.get(room.room_id()) {
                for user in users {
                    let active =
                        current.memberships.get(&user).is_some_and(|member| member.is_active());
                    info.display_names.set(
                        user.clone(),
                        current.display_names.get(&user).map(|name| name.into_owned()),
                        active,
                    );
                    if let Some(member) = current.memberships.get(&user) {
                        info.memberships.insert(user, member.clone());
                    }
                }
            }
        }
        let Some(message) = info.get_event(id) else {
            continue;
        };
        let pinned = Message {
            event: message.event.clone(),
            sender: message.sender.clone(),
            timestamp: message.timestamp,
            was_encrypted: message.was_encrypted,
        };
        let scope = info.get_receipt_thread(id).unwrap_or(ReceiptThread::Main);
        semantic.insert(id.to_owned(), HistoryPin {
            message: pinned,
            scope,
            reactions: info.reactions.get(id).cloned().unwrap_or_default(),
        });
        let index = snapshot.messages.len();
        rich.collect_primary(index, message);
        rich.collect_reply(index, message, &info);
        let mut item = message_item(message, &info, &settings);
        if settings.effective_tunables().read_receipt_display {
            let thread =
                request.view.thread.as_deref().and_then(|id| <&EventId>::try_from(id).ok());
            super::project_read_receipts(
                std::slice::from_mut(&mut item),
                &info,
                thread,
                &settings.user_id,
            );
        }
        snapshot.messages.push(item);
        // info and its relation projection are dropped before the next lookup.
    }
    drop(cache);
    drop(handle);
    let mut formatting = super::super::formatted::Cache::default();
    (rich.finish(snapshot, &mut formatting).messages, semantic)
}

fn drain_updates(
    updates: &mut tokio::sync::broadcast::Receiver<
        matrix_sdk::event_cache::RoomEventCacheGenericUpdate,
    >,
    request: Option<&Request>,
) -> Result<bool, ()> {
    let mut dirty = false;
    for _ in 0..256 {
        match updates.try_recv() {
            Ok(update) => {
                dirty |=
                    request.is_some_and(|request| request.view.room == update.room_id.as_str());
            },
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => dirty = true,
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return Ok(dirty),
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => return Err(()),
        }
    }
    Ok(true)
}

fn selected_domain(app: &crate::base::ChatStore, request: &Request) -> bool {
    app.history.request.as_ref().is_some_and(|current| {
        current.view.room.as_str() == request.view.room &&
            current.view.thread.as_ref().map(|id| id.as_str()) == request.view.thread.as_deref()
    })
}

async fn expire_owned(store: &WeakStore, owner: u64, desired: Option<&Request>) {
    let Some(store) = store.upgrade() else {
        return;
    };
    let mut locked = store.lock().await;
    let valid = desired.is_some_and(|request| selected_domain(&locked.application, request));
    let affected: Vec<_> = locked
        .application
        .rooms
        .iter()
        .filter_map(|(room, info)| {
            if info.history_pin_owner != Some(owner) {
                return None;
            }
            let keep = desired.filter(|request| valid && request.view.room == room.as_str());
            let changed = info.history_pins.keys().any(|id| {
                !keep.is_some_and(|request| request.events.iter().any(|event| event == id.as_str()))
            });
            changed.then(|| room.clone())
        })
        .collect();
    for room in affected {
        let info = locked.application.rooms.get_mut(&room).expect("owned pin room exists");
        let keep = desired.filter(|request| valid && request.view.room == room.as_str());
        info.history_pins.retain(|id, _| {
            keep.is_some_and(|request| request.events.iter().any(|event| event == id.as_str()))
        });
        if info.history_pins.is_empty() {
            info.history_pin_owner = None;
        }
    }
}

/// Observe only domain selection/generation and semantic ownership. Pin writes
/// cannot feed this service back into an endless projection/refresh loop.
async fn domain_stamp(store: &WeakStore, desired: Option<&Request>) -> Option<(u64, Option<u64>)> {
    let request = desired?;
    let store = store.upgrade()?;
    let locked = store.lock().await;
    if !selected_domain(&locked.application, request) {
        return None;
    }
    let room = <&crate::prelude::RoomId>::try_from(request.view.room.as_str()).ok()?;
    let info = locked.application.rooms.get(room)?;
    Some((locked.application.history.request.as_ref()?.generation, info.history_pin_owner))
}

async fn install(
    store: &WeakStore,
    desired: &watch::Receiver<Option<Request>>,
    owner: u64,
    request: &Request,
    semantic: HashMap<OwnedEventId, HistoryPin>,
) -> bool {
    let Some(store) = store.upgrade() else {
        return false;
    };
    let mut locked = store.lock().await;
    let current = desired.borrow();
    if current.as_ref() != Some(request) || !selected_domain(&locked.application, request) {
        return false;
    }
    let Ok(room) = <&crate::prelude::RoomId>::try_from(request.view.room.as_str()) else {
        return false;
    };
    let Some(info) = locked.application.rooms.get_mut(room) else {
        return false;
    };
    info.history_pins = semantic;
    info.history_pin_owner = (!info.history_pins.is_empty()).then_some(owner);
    true
}

async fn run(
    client: Client,
    store: WeakStore,
    publisher: Publisher,
    mut desired: watch::Receiver<Option<Request>>,
    owner: u64,
) {
    // Subscribe before the first read: updates arriving during a refresh remain
    // queued and force another read. Lag means refresh current durable truth.
    let mut updates = client.event_cache().subscribe_to_room_generic_updates();
    let Some(strong) = store.upgrade() else {
        return;
    };
    let mut domain_changes = strong.subscribe();
    drop(strong);
    let mut observed_domain = None;
    let mut dirty = true;
    let mut pending = None;
    loop {
        let request = desired.borrow_and_update().clone();
        if dirty {
            // Mark the revision before reading; an intervening writer remains observable.
            domain_changes.borrow_and_update();
            let selected = domain_stamp(&store, request.as_ref()).await.is_some();
            expire_owned(&store, owner, request.as_ref()).await;
            if drain_updates(&mut updates, request.as_ref()).is_err() {
                return;
            }
            pending = None;
            if let Some(request) = request.as_ref().filter(|_| selected) {
                let (messages, semantic) = tokio::select! {
                    biased;
                    changed = desired.changed() => {
                        if changed.is_err() { return; }
                        continue;
                    },
                    messages = refresh(&client, &store, request) => messages,
                };
                if desired.has_changed().unwrap_or(true) {
                    continue;
                }
                if install(&store, &desired, owner, request, semantic).await {
                    pending = Some(BackendEvent::HistoryPinsUpdated {
                        view: request.view.clone(),
                        request: request.request,
                        messages,
                    });
                }
            }
            observed_domain = domain_stamp(&store, request.as_ref()).await;
            dirty = match drain_updates(&mut updates, request.as_ref()) {
                Ok(dirty) => dirty,
                Err(()) => return,
            };
        }
        let retry = if let Some(event) = &pending {
            match publisher.send(event.clone()) {
                Ok(()) => {
                    pending = None;
                    false
                },
                Err(PublishError::Full) => true,
                Err(PublishError::Closed) => return,
            }
        } else {
            false
        };
        if dirty {
            continue;
        }
        tokio::select! {
            biased;
            changed = desired.changed() => {
                if changed.is_err() { return; }
                dirty = true;
            },
            changed = domain_changes.changed() => {
                if changed.is_err() { return; }
                let current = domain_stamp(&store, request.as_ref()).await;
                if current != observed_domain { observed_domain = current; dirty = true; }
            },
            update = updates.recv() => {
                match update {
                    Ok(update) => {
                        if request.as_ref().is_some_and(|request| request.view.room == update.room_id.as_str()) { dirty = true; }
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => dirty = true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            },
            _ = tokio::time::sleep(Duration::from_millis(20)), if retry => {},
        }
    }
}
