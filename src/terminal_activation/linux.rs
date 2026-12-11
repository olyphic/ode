//! Terminal-owned identifiers only: never guess a window from its title or recency.
use std::collections::HashMap;
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use super::Outcome;

#[derive(Clone)]
pub(super) enum Target {
    Gnome { service: String, uuid: String },
    Ptyxis { uuid: String },
    Unsupported(&'static str),
}

fn uuid(value: &str) -> Option<String> {
    let value = value.replace('_', "-");
    (value.len() == 36 &&
        value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        }))
    .then_some(value)
}

impl Target {
    pub(super) fn capture() -> Self {
        Self::capture_with(|name| {
            std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
        })
    }

    fn capture_with(mut environment: impl FnMut(&str) -> Option<String>) -> Self {
        // These identifiers may belong to an SSH origin or a multiplexer's first
        // client. They cannot establish which terminal currently displays Ode.
        if [
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "TMUX",
            "STY",
            "ZELLIJ",
            "ZELLIJ_SESSION_NAME",
        ]
        .iter()
        .any(|name| environment(name).is_some())
        {
            return Self::Unsupported(
                "Terminal foreground activation is unavailable for remote or multiplexed sessions.",
            );
        }
        if let (Some(service), Some(screen)) =
            (environment("GNOME_TERMINAL_SERVICE"), environment("GNOME_TERMINAL_SCREEN")) &&
            zbus::names::UniqueName::try_from(service.as_str()).is_ok() &&
            let Some(screen) = screen.strip_prefix("/org/gnome/Terminal/screen/") &&
            let Some(uuid) = uuid(screen)
        {
            return Self::Gnome { service, uuid };
        }
        // Available in newer Ptyxis; older releases export only the profile, which
        // cannot identify this process's tab and must never be used for activation.
        if let Some(tab) = environment("PTYXIS_TAB_UUID") &&
            let Some(uuid) = uuid(&tab)
        {
            return Self::Ptyxis { uuid };
        }
        Self::Unsupported("The terminal did not export a supported session identifier.")
    }

    pub(super) async fn request(&self, token: Option<&str>) -> Outcome {
        if let Self::Unsupported(reason) = self {
            return Outcome::Unsupported((*reason).into());
        }
        match tokio::time::timeout(Duration::from_secs(3), self.request_inner(token)).await {
            Ok(Ok(())) => Outcome::ExactSessionRequested,
            Ok(Err(zbus::Error::MethodError(name, _, _)))
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.AccessDenied" |
                        "org.freedesktop.DBus.Error.AuthFailed"
                ) =>
            {
                Outcome::Denied(
                    "The desktop denied the terminal session activation request.".into(),
                )
            },
            Ok(Err(_)) => {
                Outcome::Failed("The terminal rejected its session activation request.".into())
            },
            Err(_) => Outcome::Failed("The terminal session activation request timed out.".into()),
        }
    }

    async fn request_inner(&self, token: Option<&str>) -> zbus::Result<()> {
        let connection = Connection::session().await?;
        let mut platform_data: HashMap<&str, Value<'_>> = HashMap::new();
        if let Some(token) = token.filter(|token| token.len() <= 4096 && !token.is_empty()) {
            platform_data.insert("activation-token", Value::from(token));
            platform_data.insert("desktop-startup-id", Value::from(token));
        }
        match self {
            Self::Gnome { service, uuid } => {
                // GTK consumes platform data before dispatching application Activate.
                // GNOME Terminal's Activate is intentionally a no-op; the subsequent
                // SearchProvider request selects only the captured screen UUID.
                connection
                    .call_method(
                        Some(service.as_str()),
                        "/org/gnome/Terminal",
                        Some("org.gtk.Application"),
                        "Activate",
                        &(platform_data,),
                    )
                    .await?;
                connection
                    .call_method(
                        Some(service.as_str()),
                        "/org/gnome/Terminal/SearchProvider",
                        Some("org.gnome.Shell.SearchProvider2"),
                        "ActivateResult",
                        &(uuid.as_str(), Vec::<String>::new(), 0_u32),
                    )
                    .await?;
            },
            Self::Ptyxis { uuid } => {
                connection
                    .call_method(
                        Some("org.gnome.Ptyxis"),
                        "/org/gnome/Ptyxis",
                        Some("org.gtk.Actions"),
                        "Activate",
                        &("focus-tab-by-uuid", vec![Value::from(uuid.as_str())], platform_data),
                    )
                    .await?;
            },
            Self::Unsupported(_) => unreachable!("checked before connecting"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_ids_are_exact_uuids_and_not_profiles_or_paths() {
        assert_eq!(
            uuid("abcde123_4567_89ab_cdef_0123456789ab").as_deref(),
            Some("abcde123-4567-89ab-cdef-0123456789ab")
        );
        assert!(uuid("/org/gnome/Ptyxis/4").is_none());
        assert!(uuid("abcde123-4567-89ab-cdef-0123456789az").is_none());
    }

    #[test]
    fn capture_accepts_local_targets_and_rejects_inherited_remote_or_multiplexer_ids() {
        const UUID: &str = "abcde123-4567-89ab-cdef-0123456789ab";
        for host in ["gnome", "ptyxis"] {
            for indirect in [
                None,
                Some("SSH_CONNECTION"),
                Some("SSH_CLIENT"),
                Some("SSH_TTY"),
                Some("TMUX"),
                Some("STY"),
                Some("ZELLIJ"),
                Some("ZELLIJ_SESSION_NAME"),
            ] {
                let target = Target::capture_with(|name| {
                    if Some(name) == indirect {
                        return Some(String::new()); // Presence alone must reject inherited IDs.
                    }
                    match (host, name) {
                        ("gnome", "GNOME_TERMINAL_SERVICE") => Some(":1.123".into()),
                        ("gnome", "GNOME_TERMINAL_SCREEN") => {
                            Some(format!("/org/gnome/Terminal/screen/{UUID}"))
                        },
                        ("ptyxis", "PTYXIS_TAB_UUID") => Some(UUID.into()),
                        _ => None,
                    }
                });
                if indirect.is_some() {
                    assert!(matches!(target, Target::Unsupported(_)), "{host}: {indirect:?}");
                } else {
                    match target {
                        Target::Gnome { service, uuid } => {
                            assert_eq!(host, "gnome");
                            assert_eq!(service, ":1.123");
                            assert_eq!(uuid, UUID);
                        },
                        Target::Ptyxis { uuid } => {
                            assert_eq!(host, "ptyxis");
                            assert_eq!(uuid, UUID);
                        },
                        Target::Unsupported(reason) => {
                            panic!("local {host} unexpectedly unsupported: {reason}")
                        },
                    }
                }
            }
        }
    }
}
