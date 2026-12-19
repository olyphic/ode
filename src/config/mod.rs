// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! Loading shared account, storage, and Matrix settings.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, btree_map};
use std::fmt;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::anyhow;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::{ClientId, OAuthSession, UserSession};
use matrix_sdk::media::MediaRetentionPolicy;
use matrix_sdk::reqwest::header::{HeaderMap, HeaderValue};
use matrix_sdk::ruma::{
    DeviceId,
    OwnedDeviceId,
    OwnedRoomAliasId,
    OwnedRoomId,
    OwnedUserId,
    UserId,
};
use matrix_sdk::{AuthSession, SessionMeta, SessionTokens};
use serde::de::{Error as SerdeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use url::Url;

use crate::base::OdeError;

macro_rules! merge_options {
    ($a: expr, $b: expr) => {
        match ($a, $b) {
            (None, None) => None,
            (Some(v), None) | (None, Some(v)) => Some(v),
            (Some(a), Some(b)) => Some(a.merge(b)),
        }
    };
}

const DEFAULT_REQ_TIMEOUT: u64 = 120;
const DEFAULT_SYNC_RETRY_DELAY: u64 = 250;

fn is_profile_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '-'
}

pub(crate) fn validate_profile_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }

    let mut chars = name.chars();

    if !chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return false;
    }

    name.chars().all(is_profile_char)
}

fn deserialize_from_str_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::de::Deserializer<'de>,
    T: FromStr,
    <T as FromStr>::Err: fmt::Display,
{
    <Option<String>>::deserialize(deserializer)?
        .map(|s| {
            let t = T::from_str(&s);
            t.map_err(|e| D::Error::custom(format!("failed to parse string: {e}")))
        })
        .transpose()
}

mod history;
mod loader;
mod policy;

pub use history::{HistoryPolicy, HistorySettings};
pub(crate) use loader::{ConfigLocation, LoadedConfig};
pub use policy::{CachePolicy, Logging, LoggingValues};

macro_rules! deserialize_str_with_visitor {
    ($t: ident, $v: ident) => {
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                deserializer.deserialize_str($v)
            }
        }
    };
}

deserialize_str_with_visitor!(ProxyUrl, ProxyUrlVisitor);

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct Session {
    access_token: String,
    refresh_token: Option<String>,
    user_id: OwnedUserId,
    device_id: OwnedDeviceId,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<ClientId>,
}

impl Session {
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    pub fn device_id(&self) -> &DeviceId {
        &self.device_id
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Session")
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .field("client_id", &self.client_id)
            .field("tokens", &"[REDACTED]")
            .finish()
    }
}

impl From<Session> for AuthSession {
    fn from(session: Session) -> Self {
        if let Some(client_id) = session.client_id {
            AuthSession::OAuth(Box::new(OAuthSession {
                client_id,
                user: UserSession {
                    meta: SessionMeta {
                        user_id: session.user_id,
                        device_id: session.device_id,
                    },
                    tokens: SessionTokens {
                        access_token: session.access_token,
                        refresh_token: session.refresh_token,
                    },
                },
            }))
        } else {
            AuthSession::Matrix(session.into())
        }
    }
}

/// A device ID saved at logout so that the next login can reuse it.
///
/// The SDK store is keyed by user and device ID, so logging back in with
/// a freshly issued device ID would leave the existing store unusable
/// (#775). Saving the ID lets the next login ask the homeserver for the
/// same device and keep using that store.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SavedDevice {
    OAuth {
        user_id: OwnedUserId,
        device_id: OwnedDeviceId,
        client_id: ClientId,
    },
    MatrixAuth {
        user_id: OwnedUserId,
        device_id: OwnedDeviceId,
    },
}

impl SavedDevice {
    pub fn device_id(&self) -> &DeviceId {
        match self {
            SavedDevice::OAuth { device_id, .. } => device_id,
            SavedDevice::MatrixAuth { device_id, .. } => device_id,
        }
    }
    pub fn is_user(&self, user: &UserId) -> bool {
        match self {
            SavedDevice::OAuth { user_id, .. } => user == user_id,
            SavedDevice::MatrixAuth { user_id, .. } => user == user_id,
        }
    }
}

impl From<Session> for MatrixSession {
    fn from(session: Session) -> Self {
        MatrixSession {
            tokens: matrix_sdk::authentication::SessionTokens {
                access_token: session.access_token,
                refresh_token: session.refresh_token,
            },
            meta: matrix_sdk::SessionMeta {
                user_id: session.user_id,
                device_id: session.device_id,
            },
        }
    }
}

impl From<MatrixSession> for Session {
    fn from(session: MatrixSession) -> Self {
        Session {
            access_token: session.tokens.access_token,
            refresh_token: session.tokens.refresh_token,
            user_id: session.meta.user_id,
            device_id: session.meta.device_id,
            client_id: None,
        }
    }
}

impl From<OAuthSession> for Session {
    fn from(session: OAuthSession) -> Self {
        Session {
            access_token: session.user.tokens.access_token,
            refresh_token: session.user.tokens.refresh_token,
            user_id: session.user.meta.user_id,
            device_id: session.user.meta.device_id,
            client_id: Some(session.client_id),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UserDisplayTunables {
    pub name: Option<String>,
}

pub type UserOverrides = HashMap<OwnedUserId, UserDisplayTunables>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Hash)]
#[serde(untagged)]
pub enum RoomOverrideKey {
    User(OwnedUserId),
    Room(OwnedRoomId),
    Alias(OwnedRoomAliasId),
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RoomOverrideTunables {
    pub name: Option<String>,
}

pub type RoomOverrides = HashMap<RoomOverrideKey, RoomOverrideTunables>;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct RoomOverrideValues {
    pub rooms: HashMap<OwnedRoomId, RoomOverrideTunables>,
    pub aliases: HashMap<OwnedRoomAliasId, RoomOverrideTunables>,
    pub dms: HashMap<OwnedUserId, RoomOverrideTunables>,
}

impl From<RoomOverrides> for RoomOverrideValues {
    fn from(value: RoomOverrides) -> Self {
        let mut rooms = HashMap::new();
        let mut aliases = HashMap::new();
        let mut dms = HashMap::new();

        for (key, value) in value {
            match key {
                RoomOverrideKey::User(user_id) => dms.insert(user_id, value),
                RoomOverrideKey::Room(room_id) => rooms.insert(room_id, value),
                RoomOverrideKey::Alias(alias_id) => aliases.insert(alias_id, value),
            };
        }

        Self { rooms, aliases, dms }
    }
}

fn merge_maps<M, K, V>(profile: Option<M>, global: Option<M>) -> Option<M>
where
    M: Extend<(K, V)> + IntoIterator<Item = (K, V)>,
{
    match (global, profile) {
        (Some(m), None) | (None, Some(m)) => Some(m),
        (Some(mut global), Some(profile)) => {
            global.extend(profile);
            Some(global)
        },
        (None, None) => None,
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum UserDisplayStyle {
    // The Matrix username for the sender (e.g., "@user:example.com").
    #[default]
    Username,

    // The localpart of the Matrix username (e.g., "@user").
    LocalPart,

    // The display name for the Matrix user, calculated according to the rules from the spec.
    //
    // This is usually something like "Ada Lovelace" if the user has configured a display name, but
    // it can wind up being the Matrix username if there are display name collisions in the room,
    // in order to avoid any confusion.
    DisplayName,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotificationChannels {
    pub desktop: bool,
    pub terminal: bool,
    pub bell: bool,
}

impl NotificationChannels {
    pub fn names(self) -> Vec<&'static str> {
        [
            ("desktop", self.desktop),
            ("terminal", self.terminal),
            ("bell", self.bell),
        ]
        .into_iter()
        .filter_map(|(name, enabled)| enabled.then_some(name))
        .collect()
    }
}

impl Default for NotificationChannels {
    fn default() -> Self {
        Self {
            desktop: cfg!(feature = "desktop"),
            terminal: false,
            bell: cfg!(not(feature = "desktop")),
        }
    }
}

impl<'de> Deserialize<'de> for NotificationChannels {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        let mut channels = Self { desktop: false, terminal: false, bell: false };
        for name in names {
            let selected = match name.as_str() {
                "desktop" if cfg!(feature = "desktop") => &mut channels.desktop,
                "desktop" => {
                    return Err(D::Error::custom("desktop notification support was compiled out"));
                },
                "terminal" => &mut channels.terminal,
                "bell" => &mut channels.bell,
                _ => {
                    return Err(D::Error::custom(
                        "expected desktop, terminal or bell notification channel",
                    ));
                },
            };
            if *selected {
                return Err(D::Error::custom("duplicate notification channel"));
            }
            *selected = true;
        }
        Ok(channels)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ProxyUrl {
    Disabled,
    Endpoint(Url),
    #[default]
    System,
}

pub struct ProxyUrlVisitor;

impl Visitor<'_> for ProxyUrlVisitor {
    type Value = ProxyUrl;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a valid proxy URL (e.g. \"socks5://localhost:9050\")")
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: SerdeError,
    {
        if value.is_empty() {
            return Ok(ProxyUrl::Disabled);
        }

        match Url::from_str(value) {
            Ok(uri) => {
                if !matches!(
                    uri.scheme(),
                    "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
                ) || uri.host_str().is_none()
                {
                    return Err(E::custom("unsupported proxy URL"));
                }
                Ok(ProxyUrl::Endpoint(uri))
            },
            Err(_) => Err(E::custom("invalid proxy URL")),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    /// How and where to proxy the client's requests to the homeserver.
    url: Option<ProxyUrl>,

    /// An optional value to include in the `Proxy-Authorization` header.
    #[serde(default, deserialize_with = "deserialize_from_str_opt")]
    auth: Option<HeaderValue>,

    /// Optional headers to include in requests sent to the proxy.
    #[serde(default, with = "http_serde::header_map")]
    headers: HeaderMap,
}

impl Proxy {
    pub fn values(self) -> ProxyValues {
        ProxyValues {
            url: self.url.unwrap_or_default(),
            auth: self.auth,
            headers: self.headers,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProxyValues {
    pub url: ProxyUrl,
    pub auth: Option<HeaderValue>,
    pub headers: HeaderMap,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(from = "NotificationSettings")]
pub struct Notifications {
    pub enabled: bool,
    pub channels: NotificationChannels,
    pub show_message: bool,
    pub sound_hint: Option<String>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: false,
            channels: NotificationChannels::default(),
            show_message: true,
            sound_hint: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(from = "NotificationSettingsInput")]
pub struct NotificationSettings {
    pub enabled: Option<bool>,
    pub channels: Option<NotificationChannels>,
    pub show_message: Option<bool>,
    pub sound_hint: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotificationSettingsInput {
    enabled: Option<bool>,
    channels: Option<NotificationChannels>,
    show_message: Option<bool>,
    sound_hint: Option<String>,
    #[serde(default, deserialize_with = "removed_notification_via")]
    via: (),
}

fn removed_notification_via<'de, D: serde::Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(D::Error::custom(
        "notifications.via was removed; use notifications.channels with a list such as [\"terminal\"]",
    ))
}

impl From<NotificationSettingsInput> for NotificationSettings {
    fn from(input: NotificationSettingsInput) -> Self {
        let NotificationSettingsInput {
            enabled,
            channels,
            show_message,
            sound_hint,
            via: (),
        } = input;
        Self { enabled, channels, show_message, sound_hint }
    }
}

impl From<NotificationSettings> for Notifications {
    fn from(settings: NotificationSettings) -> Self {
        settings.values()
    }
}

impl NotificationSettings {
    fn merge(self, other: Self) -> Self {
        Self {
            enabled: self.enabled.or(other.enabled),
            channels: self.channels.or(other.channels),
            show_message: self.show_message.or(other.show_message),
            sound_hint: self.sound_hint.or(other.sound_hint),
        }
    }

    pub(crate) fn values(self) -> Notifications {
        Notifications {
            enabled: self.enabled.unwrap_or(false),
            channels: self.channels.unwrap_or_default(),
            show_message: self.show_message.unwrap_or(true),
            sound_hint: self.sound_hint,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretProvider {
    #[default]
    Keyring,
    Passphrase,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecuritySettings {
    #[serde(default)]
    pub provider: SecretProvider,
}

/// A fixed scroll distance, or a distance computed from the live viewport.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NavigationScrollLines {
    #[default]
    Auto,
    Lines(u16),
}

impl NavigationScrollLines {
    pub fn lines(self) -> Option<i64> {
        match self {
            Self::Auto => None,
            Self::Lines(lines) => Some(i64::from(lines)),
        }
    }
}

impl<'de> Deserialize<'de> for NavigationScrollLines {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Lines(u16),
            Auto(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Lines(lines @ 1..=10000) => Ok(Self::Lines(lines)),
            Raw::Auto(value) if value == "auto" => Ok(Self::Auto),
            _ => Err(D::Error::custom("expected an integer from 1 to 10000 or 'auto'")),
        }
    }
}

impl Serialize for NavigationScrollLines {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Lines(lines) => serializer.serialize_u16(*lines),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavigationSettings {
    pub scroll_lines: Option<NavigationScrollLines>,
}

impl NavigationSettings {
    fn merge(self, other: Self) -> Self {
        Self {
            scroll_lines: self.scroll_lines.or(other.scroll_lines),
        }
    }
    fn values(self) -> NavigationValues {
        NavigationValues {
            scroll_lines: self.scroll_lines.unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NavigationValues {
    pub scroll_lines: NavigationScrollLines,
}

/// Renderer-independent accent override; ANSI colors retain terminal palette intent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AccentColor {
    #[default]
    Terminal,
    Ansi(u8),
    Rgb(u8, u8, u8),
}

const ANSI_ACCENT_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];

impl Serialize for AccentColor {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminal => serializer.serialize_str("terminal"),
            Self::Ansi(index) => {
                serializer.serialize_str(
                    ANSI_ACCENT_NAMES
                        .get(usize::from(*index))
                        .ok_or_else(|| serde::ser::Error::custom("invalid ANSI accent index"))?,
                )
            },
            Self::Rgb(red, green, blue) => {
                serializer.serialize_str(&format!("#{red:02x}{green:02x}{blue:02x}"))
            },
        }
    }
}

impl<'de> Deserialize<'de> for AccentColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == "terminal" {
            return Ok(Self::Terminal);
        }
        if let Some(index) = ANSI_ACCENT_NAMES.iter().position(|name| *name == text) {
            return Ok(Self::Ansi(index as u8));
        }
        if text.len() == 7 &&
            text.starts_with('#') &&
            text.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            let component =
                |start| u8::from_str_radix(&text[start..start + 2], 16).expect("validated hex");
            return Ok(Self::Rgb(component(1), component(3), component(5)));
        }
        Err(D::Error::custom("expected terminal, a standard ANSI color name, or #RRGGBB"))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSettings {
    pub accent: Option<AccentColor>,
}
impl AppearanceSettings {
    fn merge(self, other: Self) -> Self {
        Self { accent: self.accent.or(other.accent) }
    }
    fn values(self) -> AppearanceValues {
        AppearanceValues { accent: self.accent.unwrap_or_default() }
    }
}
#[derive(Clone, Debug, Default)]
pub struct AppearanceValues {
    pub accent: AccentColor,
}

/// Effective account settings after applying per-profile overrides.
#[derive(Clone)]
pub struct TunableValues {
    pub default_markup: MarkupFormat,
    pub proxy: ProxyValues,
    pub read_receipt_send: bool,
    pub read_receipt_display: bool,
    pub request_timeout: u64,
    pub state_event_display: bool,
    pub sync_retry_delay_ms: u64,
    pub typing_notice_send: bool,
    pub typing_notice_display: bool,
    pub users: UserOverrides,
    pub rooms: RoomOverrideValues,
    pub username_display: UserDisplayStyle,
    pub default_room: Option<String>,
    pub notifications: Notifications,
    pub navigation: NavigationValues,
    pub appearance: AppearanceValues,
    pub ssl_verify: bool,
    pub cache_policy: MediaRetentionPolicy,
    pub history: HistoryPolicy,
    pub security: SecuritySettings,
}

impl Default for TunableValues {
    fn default() -> Self {
        Tunables::default().values()
    }
}

/// Optional account settings before global and per-profile inheritance.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tunables {
    pub default_markup: Option<MarkupFormat>,
    pub proxy: Option<Proxy>,
    pub read_receipt_send: Option<bool>,
    pub read_receipt_display: Option<bool>,
    pub request_timeout: Option<u64>,
    pub state_event_display: Option<bool>,
    pub sync_retry_delay_ms: Option<u64>,
    pub typing_notice_send: Option<bool>,
    pub typing_notice_display: Option<bool>,
    pub users: Option<UserOverrides>,
    pub rooms: Option<RoomOverrides>,
    pub username_display: Option<UserDisplayStyle>,
    pub default_room: Option<String>,
    pub notifications: Option<NotificationSettings>,
    pub navigation: Option<NavigationSettings>,
    pub appearance: Option<AppearanceSettings>,
    pub ssl_verify: Option<bool>,
    pub cache_policy: Option<CachePolicy>,
    pub history: Option<HistorySettings>,
    pub security: Option<SecuritySettings>,
}

impl Tunables {
    pub(crate) fn merge(self, other: Self) -> Self {
        Self {
            default_markup: self.default_markup.or(other.default_markup),
            // A profile proxy replaces all global auth/headers with its own.
            proxy: self.proxy.or(other.proxy),
            read_receipt_send: self.read_receipt_send.or(other.read_receipt_send),
            read_receipt_display: self.read_receipt_display.or(other.read_receipt_display),
            request_timeout: self.request_timeout.or(other.request_timeout),
            state_event_display: self.state_event_display.or(other.state_event_display),
            sync_retry_delay_ms: self.sync_retry_delay_ms.or(other.sync_retry_delay_ms),
            typing_notice_send: self.typing_notice_send.or(other.typing_notice_send),
            typing_notice_display: self.typing_notice_display.or(other.typing_notice_display),
            users: merge_maps(self.users, other.users),
            rooms: merge_maps(self.rooms, other.rooms),
            username_display: self.username_display.or(other.username_display),
            default_room: self.default_room.or(other.default_room),
            notifications: merge_options!(self.notifications, other.notifications),
            navigation: merge_options!(self.navigation, other.navigation),
            appearance: merge_options!(self.appearance, other.appearance),
            ssl_verify: self.ssl_verify.or(other.ssl_verify),
            cache_policy: merge_options!(self.cache_policy, other.cache_policy),
            history: merge_options!(self.history, other.history),
            security: self.security.or(other.security),
        }
    }

    pub(crate) fn values(self) -> TunableValues {
        TunableValues {
            default_markup: self.default_markup.unwrap_or_default(),
            proxy: self.proxy.unwrap_or_default().values(),
            read_receipt_send: self.read_receipt_send.unwrap_or(true),
            read_receipt_display: self.read_receipt_display.unwrap_or(true),
            request_timeout: self.request_timeout.unwrap_or(DEFAULT_REQ_TIMEOUT),
            state_event_display: self.state_event_display.unwrap_or(true),
            sync_retry_delay_ms: self.sync_retry_delay_ms.unwrap_or(DEFAULT_SYNC_RETRY_DELAY),
            typing_notice_send: self.typing_notice_send.unwrap_or(true),
            typing_notice_display: self.typing_notice_display.unwrap_or(true),
            users: self.users.unwrap_or_default(),
            rooms: self.rooms.unwrap_or_default().into(),
            username_display: self.username_display.unwrap_or_default(),
            default_room: self.default_room,
            notifications: self.notifications.unwrap_or_default().values(),
            navigation: self.navigation.unwrap_or_default().values(),
            appearance: self.appearance.unwrap_or_default().values(),
            ssl_verify: self.ssl_verify.unwrap_or(true),
            cache_policy: self.cache_policy.unwrap_or_default().values(),
            history: self.history.unwrap_or_default().values(),
            security: self.security.unwrap_or_default(),
        }
    }
}

#[derive(Copy, Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum MarkupFormat {
    Html,
    #[default]
    Markdown,
    Plaintext,
}

#[derive(Clone)]
pub struct DirectoryValues {
    pub cache: PathBuf,
    pub data: PathBuf,
    pub downloads: Option<PathBuf>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Directories {
    pub cache: Option<String>,
    pub data: Option<String>,
    pub downloads: Option<String>,
}

impl Directories {
    pub(crate) fn merge(self, other: Self) -> Self {
        Directories {
            cache: self.cache.or(other.cache),
            data: self.data.or(other.data),
            downloads: self.downloads.or(other.downloads),
        }
    }

    pub(crate) fn try_values(self) -> Result<DirectoryValues, Box<dyn std::error::Error>> {
        fn directory(
            value: Option<String>,
            fallback: Option<PathBuf>,
            label: &str,
        ) -> Result<PathBuf, Box<dyn std::error::Error>> {
            if let Some(value) = value {
                // The source-aware loader expands and resolves configured paths exactly once.
                return Ok(PathBuf::from(value));
            }
            let directory = fallback.ok_or_else(|| anyhow!("No dirs.{label} value configured"))?;
            Ok(directory.join("ode"))
        }
        let cache = directory(self.cache, dirs::cache_dir(), "cache")?;
        let data = directory(self.data, dirs::data_dir(), "data")?;
        let downloads = match self.downloads {
            Some(path) => Some(PathBuf::from(path)),
            None => dirs::download_dir(),
        };
        Ok(DirectoryValues { cache, data, downloads })
    }
}

#[derive(Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfig {
    pub user_id: Option<OwnedUserId>,
    pub url: Option<Url>,
    pub settings: Option<Tunables>,
    pub dirs: Option<Directories>,
}

impl ProfileConfig {
    fn merge(self, other: Self) -> Self {
        let user_id = self.user_id.or(other.user_id);
        let url = self.url.or(other.url);
        let settings = merge_options!(self.settings, other.settings);
        let dirs = merge_options!(self.dirs, other.dirs);

        Self { user_id, url, settings, dirs }
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OdeConfig {
    #[serde(default)]
    include: Vec<String>,

    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
    pub default_profile: Option<String>,
    pub settings: Option<Tunables>,
    pub dirs: Option<Directories>,
    pub logging: Option<Logging>,
    /// Source-local keyboard declarations; ordered loading retains every document separately.
    pub keyboard: Option<crate::keyboard_config::Document>,
}

impl OdeConfig {
    pub(crate) fn global_tunables(&self) -> TunableValues {
        self.settings.clone().unwrap_or_default().values()
    }

    pub(crate) fn global_directories(&self) -> Result<DirectoryValues, String> {
        self.dirs
            .clone()
            .unwrap_or_default()
            .try_values()
            .map_err(|error| error.to_string())
    }

    pub(crate) fn logging_values(&self) -> Result<LoggingValues, String> {
        self.logging.clone().unwrap_or_default().values()
    }

    pub(crate) fn global_cache_policy(&self) -> serde_json::Value {
        self.settings
            .as_ref()
            .and_then(|settings| settings.cache_policy.clone())
            .unwrap_or_default()
            .inspection()
    }

    /// If a value is present in both configs, `self` is preferred.
    pub(crate) fn merge(self, other: Self) -> Self {
        // transitive includes are not supported
        let include = vec![];

        let mut profiles = self.profiles;
        for (name, profile) in other.profiles {
            match profiles.entry(name) {
                btree_map::Entry::Vacant(entry) => {
                    entry.insert(profile);
                },
                btree_map::Entry::Occupied(mut entry) => {
                    let profile = std::mem::take(entry.get_mut()).merge(profile);
                    entry.insert(profile);
                },
            }
        }

        let default_profile = self.default_profile.or(other.default_profile);
        let settings = merge_options!(self.settings, other.settings);
        let dirs = merge_options!(self.dirs, other.dirs);

        let logging = merge_options!(self.logging, other.logging);
        let keyboard = self.keyboard.or(other.keyboard);

        Self {
            include,
            profiles,
            default_profile,
            settings,
            dirs,
            logging,
            keyboard,
        }
    }
}

#[derive(Clone)]
pub struct ApplicationSettings {
    pub session_json: PathBuf,
    pub device_json: PathBuf,
    pub sqlite_dir: PathBuf,
    pub sqlite_cache_dir: PathBuf,
    pub profile_name: String,
    pub user_id: OwnedUserId,
    pub profile: ProfileConfig,
    pub tunables: TunableValues,
    pub dirs: DirectoryValues,
    /// Holds the account's process lock and unlocked key until its connection is released.
    pub unlocked: Option<std::sync::Arc<crate::secrets::UnlockedAccount>>,
    /// One generation-scoped writer shared by authentication, callbacks, and logout.
    pub persistence: Option<std::sync::Arc<crate::session_persistence::Persistence>>,
}

impl ApplicationSettings {
    pub(crate) fn effective_tunables(&self) -> TunableValues {
        let mut values = self.tunables.clone();
        crate::profile_settings::apply(&mut values);
        values
    }

    /// Build one explicitly selected profile without reading stdin or terminating the process.
    pub fn from_config(
        config: OdeConfig,
        profile_name: &str,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        for name in config.profiles.keys() {
            if !validate_profile_name(name) {
                return Err(anyhow!("Invalid profile name {name:?}").into_boxed_dyn_error());
            }
        }
        let OdeConfig { mut profiles, dirs, settings: global, .. } = config;
        let profile_name = profile_name.to_owned();
        let mut profile = profiles
            .remove(&profile_name)
            .ok_or_else(|| anyhow!("No configured profile named {profile_name:?}"))?;
        let user_id = profile
            .user_id
            .clone()
            .ok_or_else(|| anyhow!("Profile {profile_name:?} does not have a Matrix user ID"))?;

        let tunables = global.unwrap_or_default();
        let tunables = profile.settings.take().unwrap_or_default().merge(tunables);
        let tunables = tunables.values();

        let dirs = dirs.unwrap_or_default();
        let dirs = profile.dirs.take().unwrap_or_default().merge(dirs);
        let dirs = dirs.try_values()?;

        // Set up paths that live inside the profile's data directory.
        let mut profile_data_dir = dirs.data.clone();
        profile_data_dir.push("profiles");
        profile_data_dir.push(profile_name.as_str());

        let mut sqlite_dir = profile_data_dir.clone();
        sqlite_dir.push("sqlite");

        let mut session_json = profile_data_dir.clone();
        session_json.push("session.json");

        let mut device_json = profile_data_dir;
        device_json.push("device.json");

        // Set up paths that live inside the profile's cache directory.
        let mut cache_dir = dirs.cache.clone();
        cache_dir.push("profiles");
        cache_dir.push(profile_name.as_str());

        let mut sqlite_cache_dir = cache_dir;
        sqlite_cache_dir.push("sqlite");

        let settings = ApplicationSettings {
            session_json,
            device_json,
            sqlite_dir,
            sqlite_cache_dir,
            profile_name,
            user_id,
            profile,
            tunables,
            dirs,
            unlocked: None,
            persistence: None,
        };

        Ok(settings)
    }

    pub fn read_session(&self, path: impl AsRef<Path>) -> Result<Session, OdeError> {
        self.unlocked_account()?
            .read_session(path.as_ref())
            .map_err(|error| OdeError::Custom(error.to_string()))
    }

    pub fn write_session(&self, session: impl Into<Session>) -> Result<(), OdeError> {
        let unlocked = self.unlocked_account()?;
        let session: Session = session.into();
        if session.user_id() != self.user_id {
            return Err(OdeError::Custom("The saved session belongs to another account.".into()));
        }
        if let Some(persistence) = &self.persistence {
            persistence.validate_settings(self)?;
            return persistence.save(session);
        }
        unlocked
            .write_session(&self.session_json, &session)
            .map_err(|error| OdeError::Custom(error.to_string()))
    }

    pub fn has_saved_session(&self) -> bool {
        self.session_json.is_file()
    }

    pub fn clear_session(&self) -> Result<(), OdeError> {
        if let Some(persistence) = &self.persistence {
            persistence.validate_settings(self)?;
            return persistence.revoke();
        }
        self.unlocked_account()?
            .clear_sessions(&[&self.session_json])
            .map_err(|error| OdeError::Custom(error.to_string()))
    }

    pub fn unlocked_account(
        &self,
    ) -> Result<&std::sync::Arc<crate::secrets::UnlockedAccount>, OdeError> {
        let unlocked = self.unlocked.as_ref().ok_or_else(|| {
            OdeError::Custom("Unlock secure storage to access this account.".into())
        })?;
        let expected = self.secret_context().map_err(OdeError::Custom)?;
        let actual = unlocked.context();
        if actual.cache_directory != expected.cache_directory ||
            actual.directory != expected.directory ||
            actual.user_id != expected.user_id ||
            actual.homeserver.trim_end_matches('/') != expected.homeserver.trim_end_matches('/')
        {
            return Err(OdeError::Custom(
                "Unlock secure storage for this account and homeserver.".into(),
            ));
        }
        Ok(unlocked)
    }

    pub fn secret_context(&self) -> Result<crate::secrets::SecretContext, String> {
        Ok(crate::secrets::SecretContext {
            cache_directory: Some(self.sqlite_cache_dir.clone()),
            directory: self
                .session_json
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .ok_or("This account has no secure storage directory.")?
                .to_owned(),
            user_id: self.user_id.to_string(),
            homeserver: self
                .profile
                .url
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("https://{}/", self.user_id.server_name())),
        })
    }

    #[cfg(test)]
    pub fn unlock_for_test(&mut self) {
        self.unlocked =
            Some(crate::secrets::UnlockedAccount::for_test(self.secret_context().unwrap()));
    }

    /// The device ID saved at logout, if it was saved for this profile's
    /// user. A missing or stale file is not an error: the next login then
    /// simply gets a fresh device ID from the homeserver.
    pub fn read_saved_device(&self) -> Option<SavedDevice> {
        let file = File::open(self.device_json.as_path()).ok()?;
        let reader = BufReader::new(file);
        let saved: SavedDevice = serde_json::from_reader(reader).ok()?;

        if saved.is_user(&self.user_id) {
            Some(saved)
        } else {
            None
        }
    }

    pub fn write_saved_device(
        &self,
        device_id: &DeviceId,
        client_id: Option<ClientId>,
    ) -> Result<(), OdeError> {
        let file = File::create(self.device_json.as_path())?;
        let writer = BufWriter::new(file);

        let saved = match client_id {
            Some(client) => {
                SavedDevice::OAuth {
                    user_id: self.user_id.clone(),
                    device_id: device_id.to_owned(),
                    client_id: client,
                }
            },
            None => {
                SavedDevice::MatrixAuth {
                    user_id: self.user_id.clone(),
                    device_id: device_id.to_owned(),
                }
            },
        };
        serde_json::to_writer(writer, &saved).map_err(OdeError::from)?;
        Ok(())
    }

    /// Resolve a notification/display name without depending on terminal widgets.
    pub fn get_user_name<'a>(
        &self,
        user_id: &'a UserId,
        display_name: Option<Cow<'a, str>>,
    ) -> Cow<'a, str> {
        if let Some(name) = self.tunables.users.get(user_id).and_then(|user| user.name.clone()) {
            return Cow::Owned(name);
        }
        match self.effective_tunables().username_display {
            UserDisplayStyle::Username => Cow::Borrowed(user_id.as_str()),
            UserDisplayStyle::LocalPart => Cow::Borrowed(user_id.localpart()),
            UserDisplayStyle::DisplayName => {
                display_name.unwrap_or(Cow::Borrowed(user_id.as_str()))
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use matrix_sdk::ruma::user_id;

    use super::*;
    use crate::cli::Ode;

    #[test]
    fn accent_values_are_strict_and_profile_reset_beats_inheritance() {
        for (index, name) in ANSI_ACCENT_NAMES.iter().enumerate() {
            assert_eq!(
                serde_json::from_value::<AccentColor>(serde_json::json!(name)).unwrap(),
                AccentColor::Ansi(index as u8)
            );
        }
        assert_eq!(
            serde_json::from_str::<AccentColor>(r##""#Ab12Ef""##).unwrap(),
            AccentColor::Rgb(171, 18, 239)
        );
        for value in [
            serde_json::json!("#abc"),
            serde_json::json!("#12345g"),
            serde_json::json!("RED"),
            serde_json::json!("rgb(1,2,3)"),
            serde_json::json!(7),
            serde_json::json!(false),
        ] {
            assert!(serde_json::from_value::<AccentColor>(value).is_err());
        }
        let base: Tunables =
            serde_json::from_value(serde_json::json!({"appearance":{"accent":"cyan"}})).unwrap();
        assert_eq!(
            Tunables::default().merge(base.clone()).values().appearance.accent,
            AccentColor::Ansi(6)
        );
        let reset: Tunables =
            serde_json::from_value(serde_json::json!({"appearance":{"accent":"terminal"}}))
                .unwrap();
        assert_eq!(reset.merge(base).values().appearance.accent, AccentColor::Terminal);
        assert_eq!(Tunables::default().values().appearance.accent, AccentColor::Terminal);
        assert!(
            serde_json::from_value::<Tunables>(serde_json::json!({"appearance":{"theme":"old"}}))
                .is_err()
        );
    }

    #[test]
    fn navigation_scroll_distance_has_strict_portable_values_and_inheritance() {
        for value in [
            serde_json::json!(1),
            serde_json::json!(10000),
            serde_json::json!("auto"),
        ] {
            let parsed: NavigationScrollLines = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), value);
        }
        for value in [
            serde_json::json!(0),
            serde_json::json!(-1),
            serde_json::json!(10001),
            serde_json::json!(1.5),
            serde_json::json!(true),
            serde_json::json!("10"),
            serde_json::Value::Null,
        ] {
            assert!(serde_json::from_value::<NavigationScrollLines>(value).is_err());
        }
        let fixed: Tunables =
            serde_json::from_value(serde_json::json!({"navigation":{"scroll_lines":10}})).unwrap();
        let auto: Tunables =
            serde_json::from_value(serde_json::json!({"navigation":{"scroll_lines":"auto"}}))
                .unwrap();
        assert_eq!(
            Tunables::default()
                .merge(fixed.clone())
                .values()
                .navigation
                .scroll_lines
                .lines(),
            Some(10)
        );
        assert_eq!(auto.merge(fixed).values().navigation.scroll_lines.lines(), None);
        assert_eq!(Tunables::default().values().navigation.scroll_lines.lines(), None);
    }

    #[test]
    fn test_profile_name_invalid() {
        assert_eq!(validate_profile_name(""), false);
        assert_eq!(validate_profile_name(" "), false);
        assert_eq!(validate_profile_name("a b"), false);
        assert_eq!(validate_profile_name("foo^bar"), false);
        assert_eq!(validate_profile_name("FOO/BAR"), false);
        assert_eq!(validate_profile_name("-b-c"), false);
        assert_eq!(validate_profile_name("-B-c"), false);
        assert_eq!(validate_profile_name(".b-c"), false);
        assert_eq!(validate_profile_name(".B-c"), false);
    }

    #[test]
    fn test_profile_name_valid() {
        assert_eq!(validate_profile_name("foo"), true);
        assert_eq!(validate_profile_name("FOO"), true);
        assert_eq!(validate_profile_name("a-b-c"), true);
        assert_eq!(validate_profile_name("a-B-c"), true);
        assert_eq!(validate_profile_name("a.b-c"), true);
        assert_eq!(validate_profile_name("a.B-c"), true);
    }

    #[test]
    fn test_merge_users() {
        let a = None;
        let b = vec![(user_id!("@a:b.c").to_owned(), UserDisplayTunables {
            name: Some("Hello".into()),
        })]
        .into_iter()
        .collect::<HashMap<_, _>>();
        let c = vec![(user_id!("@a:b.c").to_owned(), UserDisplayTunables {
            name: Some("World".into()),
        })]
        .into_iter()
        .collect::<HashMap<_, _>>();

        let res = merge_maps(a.clone(), a.clone());
        assert_eq!(res, None);

        let res = merge_maps(a.clone(), Some(b.clone()));
        assert_eq!(res, Some(b.clone()));

        let res = merge_maps(Some(b.clone()), a.clone());
        assert_eq!(res, Some(b.clone()));

        let res = merge_maps(Some(b.clone()), Some(b.clone()));
        assert_eq!(res, Some(b.clone()));

        let res = merge_maps(Some(b.clone()), Some(c.clone()));
        assert_eq!(res, Some(b.clone()));

        let res = merge_maps(Some(c.clone()), Some(b.clone()));
        assert_eq!(res, Some(c.clone()));
    }

    #[test]
    fn test_parse_tunables() {
        let res: Tunables = serde_json::from_str("{}").unwrap();
        assert_eq!(res.typing_notice_send, None);
        assert_eq!(res.typing_notice_display, None);
        assert_eq!(res.users, None);

        let res: Tunables = serde_json::from_str("{\"typing_notice_send\": true}").unwrap();
        assert_eq!(res.typing_notice_send, Some(true));
        assert_eq!(res.typing_notice_display, None);
        assert_eq!(res.users, None);

        let res: Tunables = serde_json::from_str("{\"typing_notice_send\": false}").unwrap();
        assert_eq!(res.typing_notice_send, Some(false));
        assert_eq!(res.typing_notice_display, None);
        assert_eq!(res.users, None);

        let res: Tunables = serde_json::from_str("{\"users\": {}}").unwrap();
        assert_eq!(res.typing_notice_send, None);
        assert_eq!(res.typing_notice_display, None);
        assert_eq!(res.users, Some(HashMap::new()));
    }

    #[test]
    fn test_parse_tunables_username_display() {
        let res: Tunables = serde_json::from_str("{\"username_display\": \"username\"}").unwrap();
        assert_eq!(res.username_display, Some(UserDisplayStyle::Username));

        let res: Tunables = serde_json::from_str("{\"username_display\": \"localpart\"}").unwrap();
        assert_eq!(res.username_display, Some(UserDisplayStyle::LocalPart));

        let res: Tunables =
            serde_json::from_str("{\"username_display\": \"displayname\"}").unwrap();
        assert_eq!(res.username_display, Some(UserDisplayStyle::DisplayName));
    }

    #[test]
    fn test_parse_tunables_proxy_invalid() {
        let res =
            serde_json::from_str::<Tunables>(r#"{"proxy": {"url": "localhost"}}"#).unwrap_err();

        // Should result in a validation error:
        assert_eq!(res.classify(), serde_json::error::Category::Data);
    }

    #[test]
    fn test_parse_tunables_proxy_empty() {
        let res: Tunables = serde_json::from_str(r#"{"proxy": {"url": ""}}"#).unwrap();
        let proxy = res.proxy.unwrap();
        assert_eq!(proxy.url.unwrap(), ProxyUrl::Disabled);
    }

    #[test]
    fn test_parse_tunables_proxy_socks5() {
        let res: Tunables =
            serde_json::from_str(r#"{"proxy": {"url": "socks5://localhost:1080"}}"#).unwrap();
        let proxy = res.proxy.unwrap();
        let ProxyUrl::Endpoint(url) = proxy.url.unwrap() else {
            panic!("should parse ProxyUrl::Endpoint")
        };

        assert_eq!(url.scheme(), "socks5");
        assert_eq!(url.host_str().unwrap(), "localhost");
        assert_eq!(url.port().unwrap(), 1080);
        assert_eq!(url.authority(), "localhost:1080");
    }

    #[test]
    fn test_parse_tunables_proxy_https() {
        let res: Tunables = serde_json::from_str(
            r#"{"proxy": {"url": "https://localhost:8080","auth": "Bearer abcd1234","headers":{"User-Agent": "ode"}}}"#
        ).unwrap();
        let proxy = res.proxy.unwrap();
        let ProxyUrl::Endpoint(url) = proxy.url.unwrap() else {
            panic!("should parse ProxyUrl::Endpoint")
        };

        // Verify URL fields:
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str().unwrap(), "localhost");
        assert_eq!(url.port().unwrap(), 8080);
        assert_eq!(url.authority(), "localhost:8080");

        // Verify our `Proxy-Authorization` value:
        assert_eq!(proxy.auth.unwrap(), "Bearer abcd1234");

        // Verify our custom header is present:
        assert_eq!(proxy.headers.len(), 1);
        assert_eq!(proxy.headers.get("user-agent").unwrap(), "ode");
    }

    #[test]
    fn test_parse_tunables_proxy_merge() {
        let global: Tunables = serde_json::from_str(
            r#"{"proxy": {"url": "https://localhost:8080","auth": "Bearer abcd1234","headers":{"User-Agent": "ode"}}}"#
        ).unwrap();
        let profile: Tunables =
            serde_json::from_str(r#"{"proxy": {"url": "socks5://localhost:1080"}}"#).unwrap();

        // The configuration merge should select the entirety of the profile proxy config,
        // and not merge subfields, to ensure that things like `auth` and `headers` are
        // not ever sent to a `url` they were meant for.
        let merged = profile.merge(global).values();
        let ProxyUrl::Endpoint(url) = merged.proxy.url else {
            panic!("should parse ProxyUrl::Endpoint")
        };
        assert_eq!(url.scheme(), "socks5");
        assert_eq!(url.authority(), "localhost:1080");
        assert_eq!(merged.proxy.auth, None);
        assert_eq!(merged.proxy.headers.is_empty(), true);
    }

    #[test]
    fn retired_and_misspelled_settings_are_rejected() {
        for source in [
            "[opentui]\ndefault_profile='work'",
            "[settings]\nrequest_timout=1",
            "[settings]\nsync_delay_ms=250",
            "[settings]\nlog_level='warn'",
            "[dirs]\nlogs='logs'",
            "[profiles.work]\ntheme='old'",
            "[settings.users.\"@alice:example.org\"]\ncolor='old'",
        ] {
            assert!(toml::from_str::<OdeConfig>(source).is_err(), "{source}");
        }
        assert!(serde_json::from_str::<OdeConfig>(r#"{"settings":{"typo":true}}"#).is_err());
    }

    #[test]
    fn partial_notifications_keep_inherited_properties() {
        let config: OdeConfig = toml::from_str(
            r#"
            [settings.notifications]
            enabled = true
            channels = ["bell"]
            sound_hint = "message"
            [profiles.work.settings.notifications]
            show_message = false
        "#,
        )
        .unwrap();
        let values = config.profiles["work"]
            .settings
            .clone()
            .unwrap()
            .merge(config.settings.unwrap())
            .values();
        assert!(values.notifications.enabled);
        assert!(values.notifications.channels.bell);
        assert!(!values.notifications.show_message);
        assert_eq!(values.notifications.sound_hint.as_deref(), Some("message"));
        assert!(Tunables::default().values().notifications.show_message);
    }

    #[test]
    fn logging_is_application_wide_and_profile_logging_is_rejected() {
        let config: OdeConfig = toml::from_str("[logging]\nlevel='warn'\nmax_files=3").unwrap();
        let values = config.logging_values().unwrap();
        assert_eq!(values.level, "warn");
        assert_eq!(values.max_files, 3);
        assert!(toml::from_str::<OdeConfig>("[profiles.work.logging]\nlevel='warn'").is_err());
        assert!(toml::from_str::<OdeConfig>("[profiles.work.settings]\nmax_log_files=3").is_err());
    }

    #[test]
    fn profile_storage_paths_and_encrypted_session_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let config: OdeConfig = serde_json::from_value(serde_json::json!({
            "profiles":{"work":{"user_id":"@alice:example.org"}},
            "dirs": {
                "data":root.path().join("data"),
                "cache":root.path().join("cache"),
                "downloads":root.path().join("downloads")
            }
        }))
        .unwrap();
        let mut settings = ApplicationSettings::from_config(config, "work").unwrap();
        assert!(!root.path().join("data").exists());
        assert!(!root.path().join("cache").exists());
        assert!(!root.path().join("downloads").exists());
        assert_eq!(settings.session_json, root.path().join("data/profiles/work/session.json"));
        assert_eq!(settings.device_json, root.path().join("data/profiles/work/device.json"));
        assert_eq!(settings.sqlite_dir, root.path().join("data/profiles/work/sqlite"));
        assert_eq!(settings.sqlite_cache_dir, root.path().join("cache/profiles/work/sqlite"));
        std::fs::create_dir_all(settings.session_json.parent().unwrap()).unwrap();
        let session: Session = serde_json::from_value(serde_json::json!({
            "access_token":"synthetic-only", "refresh_token":null,
            "user_id":"@alice:example.org", "device_id":"SYNTHETIC"
        }))
        .unwrap();
        settings.unlock_for_test();
        settings.write_session(session.clone()).unwrap();
        assert!(
            !std::fs::read_to_string(&settings.session_json)
                .unwrap()
                .contains("synthetic-only")
        );
        assert!(!format!("{session:?}").contains("synthetic-only"));
        assert_eq!(settings.read_session(&settings.session_json).unwrap(), session);
        settings.write_saved_device(session.device_id.as_ref(), None).unwrap();
        assert_eq!(settings.read_saved_device().unwrap().device_id(), &*session.device_id);
    }

    #[test]
    fn secure_storage_defaults_to_the_os_vault_and_allows_explicit_profile_passphrases() {
        assert_eq!(Tunables::default().values().security.provider, SecretProvider::Keyring);
        let config: OdeConfig = toml::from_str(
            r#"
            [settings.security]
            provider = "keyring"
            [profiles.work]
            user_id = "@alice:example.org"
            [profiles.work.settings.security]
            provider = "passphrase"
        "#,
        )
        .unwrap();
        let values = config.profiles["work"]
            .settings
            .clone()
            .unwrap()
            .merge(config.settings.unwrap())
            .values();
        assert_eq!(values.security.provider, SecretProvider::Passphrase);
        assert!(
            toml::from_str::<OdeConfig>(
                r#"[settings.security]
            provider = "plaintext""#
            )
            .is_err()
        );
    }

    #[test]
    fn unlocked_account_cannot_be_reused_after_changing_the_profile_or_server() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.session_json = root.path().join("session.json");
        settings.unlock_for_test();
        assert!(settings.unlocked_account().is_ok());
        settings.profile.url = Some(Url::parse("https://other.example.org").unwrap());
        assert!(settings.unlocked_account().is_err());
        settings.profile.url = None;
        settings.session_json = root.path().join("other/session.json");
        assert!(settings.unlocked_account().is_err());
    }

    #[test]
    fn names_keep_overrides_display_names_and_borrowed_fallbacks() {
        let mut settings = crate::tests::mock_settings();
        let user = user_id!("@alice:example.org");
        assert!(matches!(settings.get_user_name(user, None), Cow::Borrowed("@alice:example.org")));
        settings.tunables.username_display = UserDisplayStyle::LocalPart;
        assert_eq!(settings.get_user_name(user, None), "alice");
        settings.tunables.username_display = UserDisplayStyle::DisplayName;
        assert_eq!(settings.get_user_name(user, Some(Cow::Borrowed("Alice"))), "Alice");
        assert_eq!(settings.get_user_name(user, None), user.as_str());
        settings
            .tunables
            .users
            .insert(user.to_owned(), UserDisplayTunables { name: Some("Local name".into()) });
        assert_eq!(settings.get_user_name(user, None), "Local name");
    }

    #[test]
    fn notification_destinations_and_explicit_message_visibility() {
        let bell: NotificationChannels = serde_json::from_str(r#"["bell"]"#).unwrap();
        assert!(bell.bell);
        for invalid in [
            r#""bell""#,
            r#"["unknown"]"#,
            r#"["bell","bell"]"#,
            r#"[true]"#,
        ] {
            assert!(serde_json::from_str::<NotificationChannels>(invalid).is_err());
        }
        let all: NotificationChannels = serde_json::from_str(r#"["terminal","bell"]"#).unwrap();
        assert_eq!(all.names(), vec!["terminal", "bell"]);
        let empty: NotificationChannels = serde_json::from_str("[]").unwrap();
        assert!(empty.names().is_empty());
        for value in [
            r#"{"via":"bell"}"#,
            r#"{"channels":["terminal"],"via":"bell"}"#,
        ] {
            assert!(
                serde_json::from_str::<NotificationSettings>(value)
                    .unwrap_err()
                    .to_string()
                    .contains("notifications.via was removed")
            );
            assert!(
                serde_json::from_str::<Notifications>(value)
                    .unwrap_err()
                    .to_string()
                    .contains("notifications.via was removed")
            );
        }
        let notifications: Notifications =
            serde_json::from_str(r#"{"enabled":true,"channels":["bell"]}"#).unwrap();
        assert!(notifications.enabled && notifications.show_message);
    }

    #[test]
    fn bundled_configuration_examples_use_supported_settings() {
        for source in [
            include_str!("../../config.example.toml"),
            include_str!("../../config.full.toml"),
        ] {
            let config: OdeConfig = toml::from_str(source).unwrap();
            assert_eq!(
                config.profiles["default"].user_id.as_deref(),
                Some(user_id!("@user:matrix.org"))
            );
            assert_eq!(config.settings.unwrap().values().default_markup, MarkupFormat::Markdown);
        }
    }

    #[test]
    fn cli_exposes_only_native_interface() {
        use clap::CommandFactory;
        assert_eq!(Ode::command().get_name(), "ode");
        assert!(Ode::try_parse_from(["ode", "--vim"]).is_err());
        assert!(Ode::try_parse_from(["ode", "--login", "--demo"]).is_err());
        assert!(Ode::try_parse_from(["ode", "--login", "-P", "work"]).unwrap().login);
    }

    #[test]
    fn default_data_and_cache_directories_use_ode_namespace() {
        let directories = Directories::default().try_values().unwrap();
        assert_eq!(directories.data.file_name().unwrap(), "ode");
        assert_eq!(directories.cache.file_name().unwrap(), "ode");
        let logging = Logging::default().values().unwrap();
        assert_eq!(logging.directory, dirs::cache_dir().unwrap().join("ode/logs"));
    }
}
