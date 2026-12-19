//! Reconcile retained local device identity after server-side logout/re-authentication.
use matrix_sdk::Client;
use matrix_sdk::ruma::api::client::keys::{get_keys, upload_keys};
use matrix_sdk_crypto::types::DeviceKeys;

const UNAVAILABLE: &str =
    "Could not confirm this device's encryption keys. Check your connection and sign in again.";
const CONFLICT: &str = "The homeserver has different encryption keys for this device. This account was not opened; its local encryption history has been preserved.";

async fn published(
    client: &Client,
    own: &DeviceKeys,
    cancellation: &super::Cancellation,
) -> Result<Option<DeviceKeys>, String> {
    cancellation.check()?;
    let mut request = get_keys::v3::Request::new();
    request
        .device_keys
        .insert(own.user_id.clone(), vec![own.device_id.clone()]);
    let response = client.send(request).await.map_err(|_| UNAVAILABLE.to_owned())?;
    cancellation.check()?;
    if !response.failures.is_empty() {
        return Err(UNAVAILABLE.into());
    }
    response
        .device_keys
        .get(&own.user_id)
        .and_then(|devices| devices.get(&own.device_id))
        .map(|raw| raw.deserialize_as().map_err(|_| CONFLICT.to_owned()))
        .transpose()
}

pub(super) fn matches_identity(own: &DeviceKeys, remote: &DeviceKeys) -> bool {
    let signing_key = matrix_sdk::ruma::DeviceKeyId::from_parts(
        matrix_sdk::ruma::DeviceKeyAlgorithm::Ed25519,
        &own.device_id,
    );
    let own_signature = own.signatures.get_signature(&own.user_id, &signing_key);
    own.user_id == remote.user_id &&
        own.device_id == remote.device_id &&
        own.algorithms == remote.algorithms &&
        own.keys == remote.keys &&
        own_signature.is_some() &&
        own_signature == remote.signatures.get_signature(&own.user_id, &signing_key)
}

/// Publish only the already-signed identity from the persistent crypto store. Never generate or
/// replace an identity here. Call before activating the account's sync/outgoing-request worker.
pub(super) async fn ensure_published(
    client: &Client,
    cancellation: &super::Cancellation,
) -> Result<(), String> {
    cancellation.check()?;
    let device = client
        .encryption()
        .get_own_device()
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?
        .ok_or_else(|| UNAVAILABLE.to_owned())?;
    let own = device.as_device_keys();
    if client.user_id() != Some(own.user_id.as_ref()) ||
        client.device_id() != Some(own.device_id.as_ref())
    {
        return Err(CONFLICT.into());
    }
    if let Some(remote) = published(client, own, cancellation).await? {
        return if matches_identity(own, &remote) {
            Ok(())
        } else {
            Err(CONFLICT.into())
        };
    }
    let mut request = upload_keys::v3::Request::new();
    request.device_keys = Some(own.to_raw());
    cancellation.check()?;
    client.send(request).await.map_err(|_| UNAVAILABLE.to_owned())?;
    match published(client, own, cancellation).await? {
        Some(remote) if matches_identity(own, &remote) => Ok(()),
        Some(_) => Err(CONFLICT.into()),
        None => Err(UNAVAILABLE.into()),
    }
}
