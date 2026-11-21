// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
use std::future::{Future, IntoFuture};
use std::net::{Ipv4Addr, Ipv6Addr};

use matrix_sdk::authentication::oauth::OAuthAuthorizationData;
use matrix_sdk::authentication::oauth::registration::{
    ApplicationType,
    ClientMetadata,
    Localized,
    OAuthGrantType,
};
use matrix_sdk::ruma;
use matrix_sdk::ruma::UserId;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::utils::UrlOrQuery;
use matrix_sdk::utils::local_server::{LocalServerBuilder, LocalServerRedirectHandle};

use crate::config::SavedDevice;
use crate::prelude::*;

/// Native sign-in has exactly one terminal reader: OpenTUI. Browser redirects and text pasted
/// into its redirect widget arrive here without ever touching process stdin.
pub async fn oauth_login_native<F, Fut, C>(
    client: Client,
    user_hint: &UserId,
    saved_device: Option<SavedDevice>,
    redirects: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    publish_url: F,
    cancelled: C,
) -> Result<(), String>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = ()>,
    C: Fn() -> bool,
{
    let oauth = client.oauth();
    oauth.server_metadata().await.map_err(|error| {
        if error.is_not_supported() {
            "This server does not support native OAuth. Try password or SSO sign-in.".to_owned()
        } else {
            format!("Could not discover the server's OAuth settings: {error}")
        }
    })?;
    if cancelled() {
        return Err("Sign-in cancelled.".into());
    }
    let device = if let Some(SavedDevice::OAuth { device_id, client_id, .. }) = saved_device {
        oauth.restore_registered_client(client_id);
        Some(device_id)
    } else {
        None
    };
    let (redirect_uri, server_handle) = LocalServerBuilder::new()
        .spawn()
        .await
        .map_err(|error| error.to_string())?;
    let OAuthAuthorizationData { url, .. } = oauth
        .login(redirect_uri, device, Some(client_metadata().into()), None)
        .user_id_hint(user_hint)
        .build()
        .await
        .map_err(|error| error.to_string())?;
    publish_url(url.to_string()).await;
    if cancelled() {
        return Err("Sign-in cancelled.".into());
    }
    let response = wait_native_redirect(server_handle, redirects).await?;
    if cancelled() {
        return Err("Sign-in cancelled.".into());
    }
    // The SDK checks OAuth state, issuer, and the authorization response before exchanging the code.
    oauth.finish_login(response).await.map_err(|error| error.to_string())?;
    Ok(())
}

pub fn parse_native_redirect(input: &str) -> Result<UrlOrQuery, String> {
    let input = input.trim();
    if let Ok(url) = Url::parse(input) {
        if matches!(url.scheme(), "http" | "https") && url.query().is_some() {
            return Ok(UrlOrQuery::Url(url));
        }
    } else {
        let query = input.trim_start_matches('?');
        if !query.is_empty() && query.contains('=') && !query.contains(char::is_whitespace) {
            return Ok(UrlOrQuery::Query(query.to_owned()));
        }
    }
    Err("Paste the complete browser redirect URL or its query string.".into())
}

pub async fn wait_native_redirect(
    server_handle: LocalServerRedirectHandle,
    redirects: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
) -> Result<UrlOrQuery, String> {
    let server = server_handle.into_future();
    tokio::pin!(server);
    tokio::select! {
        response = &mut server => response.map(Into::into)
            .ok_or_else(|| "The browser callback ended before sign-in completed. Try again.".to_owned()),
        manual = redirects.recv() => manual.ok_or_else(|| "Sign-in cancelled.".to_owned())
            .and_then(|input| parse_native_redirect(&input)),
        _ = tokio::time::sleep(Duration::from_secs(600)) => Err("Browser sign-in timed out. Try again.".into()),
    }
    // Dropping the unselected server future shuts down its listener, including on cancellation.
}

// Taken from the sdk's example
fn client_metadata() -> Raw<ClientMetadata> {
    let ipv4_localhost_uri = Url::parse(&format!("http://{}/", Ipv4Addr::LOCALHOST))
        .expect("Couldn't parse IPv4 redirect URI");
    let ipv6_localhost_uri = Url::parse(&format!("http://[{}]/", Ipv6Addr::LOCALHOST))
        .expect("Couldn't parse IPv6 redirect URI");
    // Until this fork has a project website, link to the protocol rather than inventing one.
    let client_uri =
        Localized::new(Url::parse("https://matrix.org").expect("Couldn't parse client URI"), None);

    let metadata = ruma::assign!(
        ClientMetadata::new(
            ApplicationType::Native,
            vec![OAuthGrantType::AuthorizationCode {
                    redirect_uris: vec![ipv4_localhost_uri, ipv6_localhost_uri],
                }],
        client_uri), {
            client_name: Some(Localized::new("ode".to_owned(), []))
    });

    Raw::new(&metadata).expect("Couldn't serialize client metadata")
}

#[cfg(test)]
mod native_tests {
    use matrix_sdk::utils::local_server::LocalServerIpAddress;

    use super::*;

    #[test]
    fn registration_uses_ode_identity_without_an_invented_project_site_or_logo() {
        let metadata: serde_json::Value =
            serde_json::from_str(client_metadata().json().get()).unwrap();
        assert_eq!(metadata["client_name"], "ode");
        assert_eq!(metadata["client_uri"], "https://matrix.org/");
        assert!(metadata.get("logo_uri").is_none());
    }

    async fn assert_listener_closed(address: std::net::SocketAddr) {
        // Windows can take over a second to report a refused localhost connection.
        // A timed-out connect is not proof of shutdown: require an actual refusal.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if matches!(
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        tokio::net::TcpStream::connect(address),
                    )
                    .await,
                    Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused
                ) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a cancelled browser listener should release its port");
    }

    #[tokio::test]
    async fn native_pasted_redirect_shuts_down_the_unused_browser_listener() {
        let (url, listener) = LocalServerBuilder::new()
            .ip_address(LocalServerIpAddress::Localhostv4)
            .spawn()
            .await
            .unwrap();
        let address = url.socket_addrs(|| None).unwrap()[0];
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send("?code=fixture-code&state=fixture-state".into()).unwrap();
        let redirect = wait_native_redirect(listener, &mut rx).await.unwrap();
        assert_eq!(redirect.query(), Some("code=fixture-code&state=fixture-state"));
        assert_listener_closed(address).await;
    }

    #[tokio::test]
    async fn aborting_browser_auth_releases_the_callback_port() {
        let (url, listener) = LocalServerBuilder::new()
            .ip_address(LocalServerIpAddress::Localhostv4)
            .spawn()
            .await
            .unwrap();
        let address = url.socket_addrs(|| None).unwrap()[0];
        let (_tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move { wait_native_redirect(listener, &mut rx).await });
        tokio::task::yield_now().await;
        task.abort();
        let _ = task.await;
        assert_listener_closed(address).await;
    }

    #[test]
    fn native_redirect_accepts_callback_urls_and_queries_but_not_other_input() {
        assert_eq!(
            parse_native_redirect("http://localhost:23456/?loginToken=fixture")
                .unwrap()
                .query(),
            Some("loginToken=fixture")
        );
        assert_eq!(
            parse_native_redirect("?code=fixture&state=fixture").unwrap().query(),
            Some("code=fixture&state=fixture")
        );
        for invalid in [
            "",
            "hello",
            "javascript:alert(1)",
            "https://example.org/",
            "not a query",
        ] {
            assert!(parse_native_redirect(invalid).is_err());
        }
    }
}
