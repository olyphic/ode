//! Observable shared state. Mutations publish an invalidation after releasing the lock.
//!
//! Revisions are invalidation tokens, not event counts. Receivers must subscribe before
//! reading state and use watch's borrow-and-update semantics to avoid missing changes.
use std::ops::{Deref, DerefMut};

use tokio::sync::{Mutex, MutexGuard, watch};

pub struct StateStore<T> {
    value: Mutex<T>,
    revision: watch::Sender<u64>,
}

impl<T> StateStore<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
            revision: watch::channel(0).0,
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }

    /// Publish a change in projection dependencies held outside this store, such as
    /// SDK metadata or view selection. Unchanged sync ticks must not invalidate.
    pub fn invalidate(&self) {
        self.revision.send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    pub async fn lock(&self) -> StateGuard<'_, T> {
        StateGuard {
            value: Some(self.value.lock().await),
            revision: &self.revision,
            dirty: false,
        }
    }

    /// Consume presentation effects without creating another projection invalidation.
    /// Rendered domain data must always be changed through the ordinary guard.
    pub async fn lock_quiet(&self) -> MutexGuard<'_, T> {
        self.value.lock().await
    }
}

pub struct StateGuard<'a, T> {
    value: Option<MutexGuard<'a, T>>,
    revision: &'a watch::Sender<u64>,
    dirty: bool,
}

impl<T> Deref for StateGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value.as_deref().expect("state guard remains owned until drop")
    }
}

impl<T> DerefMut for StateGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.dirty = true;
        self.value.as_deref_mut().expect("state guard remains owned until drop")
    }
}

impl<T> Drop for StateGuard<'_, T> {
    fn drop(&mut self) {
        drop(self.value.take());
        if self.dirty {
            self.revision.send_modify(|revision| *revision = revision.wrapping_add(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_only_locks_do_not_invalidate_and_writes_publish_after_unlock() {
        let store = StateStore::new(Vec::<u8>::new());
        let mut changes = store.subscribe();
        assert!(store.lock().await.is_empty());
        assert!(!changes.has_changed().unwrap());
        {
            let mut state = store.lock().await;
            state.extend([1, 2]);
            state.push(3);
            assert!(!changes.has_changed().unwrap());
        }
        changes.changed().await.unwrap();
        assert_eq!(*changes.borrow_and_update(), 1);
        assert_eq!(*store.lock().await, [1, 2, 3]);
        assert!(!changes.has_changed().unwrap());
    }

    #[tokio::test]
    async fn changes_coalesce_without_losing_a_write_after_the_observed_revision() {
        let store = StateStore::new(0);
        let mut changes = store.subscribe();
        *store.lock().await = 1;
        *store.lock().await = 2;
        changes.changed().await.unwrap();
        assert_eq!(*changes.borrow_and_update(), 2);
        *store.lock().await = 3;
        assert_eq!(*store.lock().await, 3);
        changes.changed().await.unwrap();
        assert_eq!(*changes.borrow_and_update(), 3);
    }

    #[tokio::test]
    async fn draining_presentation_effects_does_not_feed_back_into_projection() {
        let store = StateStore::new(Some("notice"));
        let changes = store.subscribe();
        assert_eq!(store.lock_quiet().await.take(), Some("notice"));
        assert!(!changes.has_changed().unwrap());
        assert_eq!(*store.lock().await, None);
    }

    #[tokio::test]
    async fn external_sdk_invalidation_wakes_an_existing_observer() {
        let store = StateStore::new(());
        let mut changes = store.subscribe();
        store.invalidate();
        changes.changed().await.unwrap();
        assert_eq!(*changes.borrow_and_update(), 1);
    }

    #[tokio::test]
    async fn cancelling_a_writer_still_publishes_its_committed_mutation() {
        let store = std::sync::Arc::new(StateStore::new(0));
        let mut changes = store.subscribe();
        let (ready, reached) = tokio::sync::oneshot::channel();
        let writer = tokio::spawn({
            let store = store.clone();
            async move {
                let mut value = store.lock().await;
                *value = 42;
                ready.send(()).unwrap();
                std::future::pending::<()>().await;
            }
        });
        reached.await.unwrap();
        assert!(!changes.has_changed().unwrap());
        writer.abort();
        assert!(writer.await.unwrap_err().is_cancelled());
        changes.changed().await.unwrap();
        assert_eq!(*store.lock().await, 42);
    }
}
