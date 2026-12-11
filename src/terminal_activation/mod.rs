//! Capture the originating terminal once; activate only a verifiable host/session.
use std::fmt;

#[cfg(all(feature = "desktop", target_os = "linux"))]
mod linux;
#[cfg(all(feature = "desktop", target_os = "linux"))]
use linux as platform;
#[cfg(all(feature = "desktop", target_os = "macos"))]
mod macos;
#[cfg(all(feature = "desktop", target_os = "macos"))]
use macos as platform;
#[cfg(all(feature = "desktop", target_os = "windows"))]
mod windows;
#[cfg(all(feature = "desktop", target_os = "windows"))]
use windows as platform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    ExactSessionRequested,
    #[cfg_attr(not(all(feature = "desktop", target_os = "windows")), allow(dead_code))]
    HostRequested,
    Unsupported(String),
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    Denied(String),
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    Failed(String),
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExactSessionRequested => {
                f.write_str("Requested the originating terminal session")
            },
            Self::HostRequested => f.write_str("Requested the originating terminal window"),
            Self::Unsupported(reason) => write!(f, "Terminal activation unavailable: {reason}"),
            Self::Denied(reason) => write!(f, "Terminal activation denied: {reason}"),
            Self::Failed(reason) => write!(f, "Terminal activation failed: {reason}"),
        }
    }
}

#[derive(Clone)]
pub(crate) struct TerminalActivation(platform::Target);

impl TerminalActivation {
    pub(crate) fn capture() -> Self {
        Self(platform::Target::capture())
    }

    pub(crate) async fn request(&self, token: Option<&str>) -> Outcome {
        self.0.request(token).await
    }
}

#[cfg(not(all(
    feature = "desktop",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
mod platform {
    #[derive(Clone)]
    pub(super) struct Target;
    impl Target {
        pub(super) fn capture() -> Self {
            Self
        }
        pub(super) async fn request(&self, _token: Option<&str>) -> super::Outcome {
            super::Outcome::Unsupported("This build has no desktop terminal integration.".into())
        }
    }
}
