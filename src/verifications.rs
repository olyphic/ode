// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
use matrix_sdk::encryption::verification::Verification;
use matrix_sdk::ruma::OwnedDeviceId;
use matrix_sdk::ruma::events::key::verification::VerificationMethod;

use crate::prelude::*;

async fn maybe_autostart(request: &VerificationRequest) -> Result<(), matrix_sdk::Error> {
    if let Some(theirs) = request.their_supported_methods() {
        if theirs.contains(&VerificationMethod::QrCodeScanV1) &&
            theirs.contains(&VerificationMethod::ReciprocateV1)
        {
            // Generate a QR code to show. This doesn't actually mean we select
            // this flow.
            request.generate_qr_code().await?;
        } else if theirs.contains(&VerificationMethod::SasV1) {
            // We only have one method in common and don't need to query the
            // user.
            request.start_sas().await?;
        }
    }

    Ok(())
}

pub async fn handle_request(
    flow_id: String,
    other_user_id: OwnedUserId,
    other_device_id: OwnedDeviceId,
    client: Client,
    store: AsyncProgramStore,
) {
    let own_user_id = client.user_id().unwrap();
    let own_device_id = client.device_id().unwrap();
    if other_user_id == own_user_id && other_device_id == own_device_id {
        tracing::debug!("ignoring the verification request we sent");
        return;
    }

    let Some(request) = client
        .encryption()
        .get_verification_request(&other_user_id, &flow_id)
        .await
    else {
        tracing::warn!("couldn't find verification request in crypto store");
        return;
    };

    tracing::debug!("received a verification request");

    store.lock().await.application.verifications.insert(flow_id, request);
}

pub async fn handle_ready(
    flow_id: String,
    other_user_id: OwnedUserId,
    client: Client,
    store: AsyncProgramStore,
) {
    let Some(request) = client
        .encryption()
        .get_verification_request(&other_user_id, &flow_id)
        .await
    else {
        tracing::warn!("couldn't find verification request in crypto store");
        return;
    };

    if let Err(err) = maybe_autostart(&request).await {
        tracing::warn!("unable to start verification process: {err}");
    }

    // Insert the request in case we missed it. Not sure if this is needed.
    // Might happen with room verification requests if the client is restarted.
    store.lock().await.application.verifications.insert(flow_id, request);
}

pub async fn handle_start(flow_id: String, other_user_id: OwnedUserId, client: Client) {
    match client.encryption().get_verification(&other_user_id, &flow_id).await {
        Some(Verification::SasV1(sas)) => {
            tracing::debug!("accepting SAS verification flow");
            if let Err(err) = sas.accept().await {
                tracing::warn!("unable to accept SAS verification flow: {err}");
            }
        },
        Some(_) => {
            tracing::info!("ignoring verification start with unsupported method");
        },
        None => {
            tracing::warn!("couldn't find verification request in crypto store");
        },
    }
}
