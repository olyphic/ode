//! Account-owned, single-flight direct message creation through the SDK.
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use matrix_sdk::Client;
use matrix_sdk::ruma::OwnedUserId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinHandle;

use super::model::BackendEvent;
use super::publish::{Publisher, deliver};

const DEADLINE: Duration = Duration::from_secs(60);
const INVALID_USER: &str = "Enter a full Matrix user ID, such as @alice:example.org.";

pub(crate) fn validate_user(value: &str) -> Result<OwnedUserId, String> {
    let value = value.trim();
    if value.len() > 1024 {
        return Err(INVALID_USER.into());
    }
    let user = OwnedUserId::try_from(value).map_err(|_| INVALID_USER.to_owned())?;
    if user.localpart().is_empty() {
        return Err(INVALID_USER.into());
    }
    Ok(user)
}

/// SDK creation supplies encryption, invitation, private preset and m.direct metadata.
pub(crate) async fn open(client: &Client, value: &str) -> Result<String, String> {
    let user = validate_user(value)?;
    if let Some(room) = client.get_dm_room(&user) {
        return Ok(room.room_id().to_string());
    }
    client
        .create_dm(&user)
        .await
        .map(|room| room.room_id().to_string())
        .map_err(|error| format!("Could not open this direct message: {error}"))
}

struct Request {
    user: String,
    request: u64,
    // Held through response delivery, including backpressure; no second creation can overlap.
    _permit: OwnedSemaphorePermit,
}

pub(crate) struct Service {
    sender: mpsc::Sender<Request>,
    slot: Arc<Semaphore>,
    task: JoinHandle<()>,
}

impl Service {
    pub(crate) fn start(client: Client, publisher: Publisher) -> Self {
        let (sender, mut receiver) = mpsc::channel::<Request>(1);
        let task = tokio::spawn(async move {
            while let Some(job) = receiver.recv().await {
                let result = std::panic::AssertUnwindSafe(async {
                    tokio::time::timeout(DEADLINE, open(&client, &job.user)).await
                        .unwrap_or_else(|_| Err("Opening this direct message timed out. The server may have created it; let rooms sync before trying again.".into()))
                }).catch_unwind().await.unwrap_or_else(|_| {
                    Err("Could not open this direct message. Try again.".into())
                });
                if !deliver(&publisher, BackendEvent::DirectMessageOpened {
                    request: job.request,
                    result,
                })
                .await
                {
                    return;
                }
                drop(job);
            }
        });
        Self { sender, slot: Arc::new(Semaphore::new(1)), task }
    }

    pub(crate) fn request(&self, user: String, request: u64) -> bool {
        let Ok(permit) = self.slot.clone().try_acquire_owned() else {
            return false;
        };
        self.sender.try_send(Request { user, request, _permit: permit }).is_ok()
    }

    pub(crate) async fn shutdown(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
#[path = "direct_messages_tests.rs"]
mod tests;
