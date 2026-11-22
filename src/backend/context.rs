//! Cache-only selected-room permission and cryptographic identity warnings.
use futures::stream::BoxStream;
use futures::{StreamExt, future};
use matrix_sdk::ruma::events::MessageLikeEventType;
use matrix_sdk::ruma::events::room::member::SyncRoomMemberEvent;
use matrix_sdk::ruma::events::room::power_levels::SyncRoomPowerLevelsEvent;
use matrix_sdk::{Room, RoomState};
use matrix_sdk_base::crypto::{RoomIdentityProvider, UserIdentity as CryptoIdentity};
use matrix_sdk_base::{EncryptionState, RoomMemberships};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::model::{BackendEvent, ComposePermission, TrustWarning, ViewKey};
use super::publish::{Publisher, deliver};
use crate::prelude::AsyncProgramStore;

pub(super) const SESSION_EXPIRED: &str = "Your session expired. Sign in again to continue.";
const READ_ONLY: &str = "You do not have permission to send messages in this room.";

/// Incomplete cached state is not a fabricated denial; SDK/server checks remain authoritative.
/// No member synchronization or encryption-state HTTP is issued by this helper.
pub(super) async fn compose_permission(room: &Room) -> ComposePermission {
    if room.state() != RoomState::Joined {
        return ComposePermission::ReadOnly("Join this room before sending messages.".into());
    }
    let Ok(Some(member)) = room.get_member_no_sync(room.own_user_id()).await else {
        return ComposePermission::Allowed;
    };
    let event_type = match room.encryption_state() {
        EncryptionState::Encrypted => MessageLikeEventType::RoomEncrypted,
        EncryptionState::NotEncrypted => MessageLikeEventType::RoomMessage,
        _ => {
            return if !member.can_send_message(MessageLikeEventType::RoomMessage) &&
                !member.can_send_message(MessageLikeEventType::RoomEncrypted)
            {
                ComposePermission::ReadOnly(READ_ONLY.into())
            } else {
                ComposePermission::Allowed
            };
        },
    };
    if member.can_send_message(event_type) {
        ComposePermission::Allowed
    } else {
        ComposePermission::ReadOnly(READ_ONLY.into())
    }
}

pub(super) async fn require_composition(room: &Room) -> Result<(), String> {
    match compose_permission(room).await {
        ComposePermission::Allowed => Ok(()),
        ComposePermission::ReadOnly(reason) => Err(reason),
    }
}

fn identity_needs_warning(identity: &CryptoIdentity) -> bool {
    if identity.is_verified() {
        return false;
    }
    identity.has_verification_violation() ||
        matches!(identity, CryptoIdentity::Other(other)
            if other.identity_needs_user_approval())
}

async fn warnings(client: &matrix_sdk::Client, room: Option<&Room>) -> Vec<TrustWarning> {
    let mut warnings = Vec::new();
    if let Some(own) = client.user_id() &&
        let Ok(Some(identity)) = client.encryption().get_user_identity(own).await &&
        identity.has_verification_violation()
    {
        warnings.push(TrustWarning {
            user_id: own.to_string(),
            display_name: own.localpart().into(),
            own: true,
        });
    }
    if let Some(room) = room &&
        let Ok(members) =
            room.members_no_sync(RoomMemberships::JOIN | RoomMemberships::INVITE).await
    {
        for member in members {
            if Some(member.user_id()) == client.user_id() {
                continue;
            }
            // Use only the cache-only identity accessor of this SDK provider. Its membership
            // helpers may synchronize over HTTP and are unsuitable for this cancellable observer.
            if let Some(identity) =
                RoomIdentityProvider::user_identity(room, member.user_id()).await &&
                identity_needs_warning(&identity)
            {
                warnings.push(TrustWarning {
                    user_id: member.user_id().to_string(),
                    display_name: member
                        .display_name()
                        .unwrap_or(member.user_id().localpart())
                        .into(),
                    own: false,
                });
            }
        }
    }
    warnings.sort_by(|a, b| b.own.cmp(&a.own).then_with(|| a.user_id.cmp(&b.user_id)));
    warnings
}

fn fingerprint(room: &Room) -> (RoomState, u64, u64, bool, bool, bool) {
    (
        room.state(),
        room.joined_members_count(),
        room.invited_members_count(),
        room.are_members_synced(),
        room.encryption_state().is_unknown(),
        room.encryption_state().is_encrypted(),
    )
}

async fn room_update(stream: &mut Option<BoxStream<'static, ()>>) -> Option<()> {
    match stream {
        Some(stream) => stream.next().await,
        None => future::pending().await,
    }
}

/// A bounded latest-view observer; cancellation is safe because every SDK query is cache-only.
pub(super) fn start(
    store: AsyncProgramStore,
    proxy: Publisher,
    mut selected: watch::Receiver<Option<ViewKey>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let client = store.lock().await.application.worker.client.clone();
        drop(store);
        let (invalidate, mut changed) = watch::channel(0u64);
        let selection = selected.clone();
        let wake = invalidate.clone();
        let levels = client.add_event_handler(move |_: SyncRoomPowerLevelsEvent, room: Room| {
            let selection = selection.clone();
            let wake = wake.clone();
            async move {
                if selection
                    .borrow()
                    .as_ref()
                    .is_some_and(|view| view.room == room.room_id().as_str())
                {
                    wake.send_modify(|revision| *revision = revision.wrapping_add(1));
                }
            }
        });
        let _levels = client.event_handler_drop_guard(levels);
        let selection = selected.clone();
        let members = client.add_event_handler(move |_: SyncRoomMemberEvent, room: Room| {
            let selection = selection.clone();
            let wake = invalidate.clone();
            async move {
                if selection
                    .borrow()
                    .as_ref()
                    .is_some_and(|view| view.room == room.room_id().as_str())
                {
                    wake.send_modify(|revision| *revision = revision.wrapping_add(1));
                }
            }
        });
        let _members = client.event_handler_drop_guard(members);
        // Subscribe before initial reads so concurrent cryptographic updates remain observable.
        let mut identities = client
            .encryption()
            .user_identities_stream()
            .await
            .ok()
            .map(|stream| Box::pin(stream) as BoxStream<'static, _>);
        let mut current: Option<ViewKey> = None;
        let mut room = None;
        let mut room_info = None;
        let mut previous_fingerprint = None;
        let mut previous_permission = None;
        let mut previous_warnings = None;
        let mut rebuild = true;
        loop {
            if rebuild {
                let next = selected.borrow_and_update().clone();
                if next != current {
                    room = next
                        .as_ref()
                        .and_then(|view| client.get_room(view.room.as_str().try_into().ok()?));
                    room_info = room.as_ref().map(|room| {
                        Box::pin(room.subscribe_info().map(|_| ())) as BoxStream<'static, ()>
                    });
                    previous_permission = None;
                    previous_warnings = None;
                    current = next;
                }
                changed.borrow_and_update();
                previous_fingerprint = room.as_ref().map(fingerprint);
                if let (Some(view), Some(room)) = (current.clone(), room.as_ref()) {
                    let permission = compose_permission(room).await;
                    if previous_permission.as_ref() != Some(&permission) {
                        if !deliver(&proxy, BackendEvent::RoomAccess {
                            view,
                            permission: permission.clone(),
                        })
                        .await
                        {
                            return;
                        }
                        previous_permission = Some(permission);
                    }
                }
                let visible = warnings(&client, room.as_ref()).await;
                if previous_warnings.as_ref() != Some(&visible) {
                    if !deliver(&proxy, BackendEvent::TrustWarnings {
                        view: current.clone(),
                        warnings: visible.clone(),
                    })
                    .await
                    {
                        return;
                    }
                    previous_warnings = Some(visible);
                }
            }
            tokio::select! {
                result = selected.changed() => {
                    if result.is_err() { return; }
                    rebuild = true;
                },
                result = changed.changed() => {
                    if result.is_err() { return; }
                    rebuild = true;
                },
                updates = async {
                    match &mut identities {
                        Some(stream) => stream.next().await,
                        None => future::pending().await,
                    }
                } => {
                    if updates.is_none() { identities = None; }
                    rebuild = true;
                },
                update = room_update(&mut room_info) => {
                    if update.is_none() { room_info = None; }
                    rebuild = previous_fingerprint != room.as_ref().map(fingerprint);
                },
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::api::client::keys::get_keys;
    use matrix_sdk::ruma::{TransactionId, device_id, user_id};
    use matrix_sdk_crypto::OlmMachine;

    use super::*;

    #[tokio::test]
    async fn a_real_own_identity_reset_warns_without_accepting_the_new_identity() {
        let user = user_id!("@identity-reset:example.org");
        let machine = OlmMachine::new(user, device_id!("FIRST")).await;
        machine.bootstrap_cross_signing(false).await.unwrap();
        let original = machine.get_identity(user, None).await.unwrap().unwrap();
        assert!(original.is_verified());
        assert!(!identity_needs_warning(&original));

        let replacement = OlmMachine::new(user, device_id!("SECOND")).await;
        let keys = replacement
            .bootstrap_cross_signing(false)
            .await
            .unwrap()
            .upload_signing_keys_req;
        let mut response = get_keys::v3::Response::new();
        response.master_keys.insert(
            user.to_owned(),
            serde_json::from_value(serde_json::to_value(keys.master_key.unwrap()).unwrap())
                .unwrap(),
        );
        response.self_signing_keys.insert(
            user.to_owned(),
            serde_json::from_value(serde_json::to_value(keys.self_signing_key.unwrap()).unwrap())
                .unwrap(),
        );
        response.user_signing_keys.insert(
            user.to_owned(),
            serde_json::from_value(serde_json::to_value(keys.user_signing_key.unwrap()).unwrap())
                .unwrap(),
        );
        machine
            .mark_request_as_sent(&TransactionId::new(), &response)
            .await
            .unwrap();
        let changed = machine.get_identity(user, None).await.unwrap().unwrap();
        assert!(!changed.is_verified());
        assert!(changed.has_verification_violation());
        assert!(identity_needs_warning(&changed));
        assert!(
            changed.has_verification_violation(),
            "formatting a warning must not acknowledge keys"
        );
        changed.withdraw_verification().await.unwrap();
        assert!(!identity_needs_warning(&changed));
    }
}
