//! Upload preflight using the SDK's authenticated, per-client cached media configuration.
use std::time::Duration;

use matrix_sdk::Client;

const TIMEOUT: Duration = Duration::from_secs(10);
const UNAVAILABLE: &str = "Could not check this server’s upload limit. Try again when connected.";
/// File preparation is serialized; this also bounds buffering when server discovery is unavailable.
pub(super) const MAX_ATTACHMENT_BYTES: u64 = 128 * 1024 * 1024;

/// Unknown/unavailable configuration is an error, not a fabricated limit. Callers may choose to
/// continue without a limit, but must still check a known limit before adding work to the send queue.
pub async fn maximum(client: &Client) -> Result<Option<u64>, String> {
    bounded_maximum(client, TIMEOUT).await
}

async fn bounded_maximum(client: &Client, timeout: Duration) -> Result<Option<u64>, String> {
    tokio::time::timeout(timeout, client.load_or_fetch_max_upload_size())
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?
        .map(|size| Some(u64::from(size)))
        .map_err(|_| UNAVAILABLE.to_owned())
}

pub(super) fn binary_size(bytes: u64) -> String {
    for (unit, name) in [
        (1 << 60, "EiB"),
        (1 << 50, "PiB"),
        (1 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ] {
        if bytes >= unit {
            return if bytes.is_multiple_of(unit) {
                format!("{} {name}", bytes / unit)
            } else {
                format!("{:.1} {name}", bytes as f64 / unit as f64)
            };
        }
    }
    format!("{bytes} B")
}

/// Equality is allowed; a zero server limit is meaningful and rejects every nonempty file.
pub fn check(size: u64, maximum: Option<u64>) -> Result<(), String> {
    match maximum {
        Some(maximum) if size > maximum => {
            Err(format!(
                "File exceeds this server’s {} upload limit (file: {}).",
                binary_size(maximum),
                binary_size(size),
            ))
        },
        _ => Ok(()),
    }
}

/// The effective limit is the lower of ode's preparation cap and the homeserver's limit.
pub(super) fn check_attachment(size: u64, maximum: Option<u64>) -> Result<(), String> {
    check(size, maximum)?;
    if size > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "File exceeds ode’s {} attachment limit (file: {}).",
            binary_size(MAX_ATTACHMENT_BYTES),
            binary_size(size),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use matrix_sdk::authentication::matrix::MatrixSession;
    use matrix_sdk::ruma::api::MatrixVersion;
    use matrix_sdk::ruma::{owned_device_id, user_id};
    use matrix_sdk::{SessionMeta, SessionTokens};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;

    struct Server {
        client: Client,
        requests: Arc<Mutex<Vec<String>>>,
        task: JoinHandle<()>,
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn server(
        version: MatrixVersion,
        status: &'static str,
        body: &'static str,
        delay: Duration,
    ) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut bytes = [0u8; 4096];
                loop {
                    let count = stream.read(&mut bytes).await.unwrap_or(0);
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&bytes[..count]);
                    if request.windows(4).any(|part| part == b"\r\n\r\n") {
                        break;
                    }
                }
                recorded
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).into_owned());
                tokio::time::sleep(delay).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder()
            .homeserver_url(address)
            .server_versions([version])
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: user_id!("@fixture:example.org").to_owned(),
                    device_id: owned_device_id!("UPLOAD_TEST"),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-upload-limit-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        Server { client, requests, task }
    }

    #[tokio::test]
    async fn authenticated_configuration_is_requested_once_and_cached_by_the_sdk() {
        let server =
            server(MatrixVersion::V1_11, "200 OK", r#"{"m.upload.size":25165824}"#, Duration::ZERO)
                .await;
        assert_eq!(maximum(&server.client).await.unwrap(), Some(25_165_824));
        assert_eq!(maximum(&server.client).await.unwrap(), Some(25_165_824));
        let requests = server.requests.lock().unwrap();
        // Restoring authentication can also start unrelated SDK discovery requests.
        let configurations: Vec<_> =
            requests.iter().filter(|request| media_configuration(request)).collect();
        assert_eq!(
            configurations.len(),
            1,
            "request lines: {:?}",
            requests
                .iter()
                .filter_map(|request| request.lines().next())
                .collect::<Vec<_>>()
        );
        assert!(configurations[0].starts_with("GET /_matrix/client/v1/media/config HTTP/1.1"));
        assert!(
            configurations[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer synthetic-upload-limit-token")
        );
    }

    #[tokio::test]
    async fn legacy_homeservers_use_the_sdks_supported_media_endpoint() {
        let server =
            server(MatrixVersion::V1_10, "200 OK", r#"{"m.upload.size":1048576}"#, Duration::ZERO)
                .await;
        assert_eq!(maximum(&server.client).await.unwrap(), Some(1_048_576));
        let requests = server.requests.lock().unwrap();
        let configurations: Vec<_> =
            requests.iter().filter(|request| media_configuration(request)).collect();
        assert_eq!(configurations.len(), 1);
        let request = configurations[0];
        assert!(
            request.starts_with("GET /_matrix/media/v3/config HTTP/1.1") ||
                request.starts_with("GET /_matrix/media/r0/config HTTP/1.1"),
            "request line: {}",
            request.lines().next().unwrap_or_default()
        );
    }

    fn media_configuration(request: &str) -> bool {
        request.lines().next().is_some_and(|line| {
            line.starts_with("GET /_matrix/") &&
                line.split_whitespace()
                    .nth(1)
                    .is_some_and(|path| path.contains("/media/") && path.ends_with("/config"))
        })
    }

    #[tokio::test]
    async fn missing_malformed_denied_and_timed_out_limits_are_unavailable() {
        for (status, body) in [
            ("200 OK", "{}"),
            ("200 OK", r#"{"m.upload.size":"invalid"}"#),
            ("403 Forbidden", r#"{"errcode":"M_FORBIDDEN","error":"fixture denied"}"#),
        ] {
            let server = server(MatrixVersion::V1_11, status, body, Duration::ZERO).await;
            assert_eq!(maximum(&server.client).await.unwrap_err(), UNAVAILABLE);
        }
        let server = server(
            MatrixVersion::V1_11,
            "200 OK",
            r#"{"m.upload.size":10}"#,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(
            bounded_maximum(&server.client, Duration::from_millis(30))
                .await
                .unwrap_err(),
            UNAVAILABLE
        );
    }

    #[test]
    fn known_limit_is_checked_before_upload_with_accurate_binary_units() {
        assert_eq!(
            check(40_473_229, Some(25_165_824)).unwrap_err(),
            "File exceeds this server’s 24 MiB upload limit (file: 38.6 MiB)."
        );
        assert!(check(25_165_824, Some(25_165_824)).is_ok());
        assert!(check(25_165_825, Some(25_165_824)).is_err());
        assert!(check(u64::MAX, None).is_ok());
        assert!(check(u64::MAX, Some(u64::MAX)).is_ok());
        assert!(check(0, Some(0)).is_ok());
        assert!(check(1, Some(0)).is_err());
        assert_eq!(binary_size(1024), "1 KiB");
        assert_eq!(binary_size(1_073_741_824), "1 GiB");
    }

    #[tokio::test]
    async fn a_zero_advertised_limit_is_not_treated_as_unknown() {
        let server =
            server(MatrixVersion::V1_11, "200 OK", r#"{"m.upload.size":0}"#, Duration::ZERO).await;
        let limit = maximum(&server.client).await.unwrap();
        assert_eq!(limit, Some(0));
        assert!(check(1, limit).is_err());
    }
}
