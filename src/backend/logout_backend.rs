//! Sign out through the account worker so token persistence and logout are serialized.
use crate::prelude::{ApplicationSettings, AsyncProgramStore};

pub async fn logout(
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
) -> Result<(), String> {
    let requester = store.lock().await.application.worker.clone();
    let user = settings.user_id.to_string();
    match tokio::task::spawn_blocking(move || requester.logout(user)).await {
        Ok(Ok(_)) => Ok(()),
        // Never expose SDK errors containing request/session details.
        _ => Err("Could not finish logging out. Check your connection and try again.".into()),
    }
}
