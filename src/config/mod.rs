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
use clap::Parser;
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
const DEFAULT_SYNC_FREQUENCY: u64 = 250;
const DEFAULT_LOG_LEVEL: &str = "off";

fn is_profile_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '-'
}

fn default_true() -> bool {
    true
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
    <Option<&'de str>>::deserialize(deserializer)?
        .map(|s| {
            let t = T::from_str(s);
            t.map_err(|e| D::Error::custom(format!("failed to parse string: {e}")))
        })
        .transpose()
}

/// Load one level of includes with the established precedence, without writing to the terminal.
pub(crate) fn load_config_includes(mut config: OdeConfig, config_dir: &Path) -> OdeConfig {
    for include in std::mem::take(&mut config.include) {
        let expanded = match shellexpand::full(&include) {
            Ok(expanded) => expanded,
            Err(error) => {
                tracing::warn!("Unable to expand config include {include:?}: {error}");
                continue;
            },
        };

        let path = config_dir.join(&*expanded);

        if path.is_dir() {
            let dir = match path.read_dir() {
                Ok(dir) => dir,
                Err(e) => {
                    tracing::warn!("Unable to read config files in {path:?}: {e}");
                    continue;
                },
            };

            // get paths in lexicographic order
            let mut paths: Vec<_> = dir
                .flat_map(|entry| {
                    match entry {
                        Ok(file) => Some(file),
                        Err(e) => {
                            tracing::warn!("Unable to read config file in {path:?}: {e}");
                            None
                        },
                    }
                })
                .collect();
            paths.sort_unstable_by_key(|file| file.file_name());

            for file in paths {
                let path = file.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }

                match OdeConfig::load_toml(&path) {
                    Ok(include) => {
                        if !include.include.is_empty() {
                            tracing::warn!("Ignoring nested includes in {path:?}");
                        }
                        config = include.merge(config);
                    },
                    Err(e) => {
                        tracing::warn!("Unable to load config file in {path:?}: {e}");
                    },
                };
            }
        } else {
            match OdeConfig::load_toml(&path) {
                Ok(include) => {
                    if !include.include.is_empty() {
                        tracing::warn!("Ignoring nested includes in {path:?}");
                    }
                    config = include.merge(config);
                },
                Err(e) => {
                    tracing::warn!("Unable to load config file in {path:?}: {e}");
                },
            };
        }
    }

    config
}

struct OdeVersion;

impl From<OdeVersion> for clap::builder::Str {
    fn from(_: OdeVersion) -> Self {
        let version: Cow<'static, str> = match option_env!("VERGEN_GIT_SHA") {
            None => env!("CARGO_PKG_VERSION").into(),
            Some(sha) => format!("{} ({sha})", env!("CARGO_PKG_VERSION")).into(),
        };

        version.into()
    }
}

#[derive(Parser)]
#[clap(version = OdeVersion, about, long_about = None)]
#[clap(propagate_version = true)]
pub struct Ode {
    /// Open an offline, interactive preview without a Matrix account.
    #[clap(long)]
    pub demo: bool,

    /// Open account setup and sign in through the TUI.
    #[clap(long, conflicts_with = "demo")]
    pub login: bool,

    #[clap(long, value_parser)]
    pub completions: Option<clap_complete::Shell>,

    #[clap(short = 'P', long, value_parser)]
    pub profile: Option<String>,

    /// Load only DIRECTORY/ode, bypassing other configuration locations.
    #[clap(short = 'C', long, value_parser, value_name = "DIRECTORY")]
    pub config_directory: Option<PathBuf>,

    /// `matrix:` uri or `https://matrix.to` link to open
    pub uri: Option<String>,
}

#[derive(thiserror::Error, Debug)]
pub enum ConfigError {
    #[error("Error reading configuration file: {0}")]
    IO(#[from] std::io::Error),

    #[error("Error loading configuration file: {0}")]
    Invalid(#[from] toml::de::Error),
}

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

deserialize_str_with_visitor!(NotifyVia, NotifyViaVisitor);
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
pub struct NotifyVia {
    /// Deliver notifications via terminal bell.
    pub bell: bool,
    /// Deliver notifications via desktop mechanism.
    #[cfg(feature = "desktop")]
    pub desktop: bool,
}
pub struct NotifyViaVisitor;

impl Default for NotifyVia {
    fn default() -> Self {
        Self {
            bell: cfg!(not(feature = "desktop")),
            #[cfg(feature = "desktop")]
            desktop: true,
        }
    }
}

impl Visitor<'_> for NotifyViaVisitor {
    type Value = NotifyVia;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a valid notify destination (e.g. \"bell\" or \"desktop\")")
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: SerdeError,
    {
        let mut via = NotifyVia {
            bell: false,
            #[cfg(feature = "desktop")]
            desktop: false,
        };

        for value in value.split('|') {
            match value.to_ascii_lowercase().as_str() {
                "bell" => {
                    via.bell = true;
                },
                #[cfg(feature = "desktop")]
                "desktop" => {
                    via.desktop = true;
                },
                #[cfg(not(feature = "desktop"))]
                "desktop" => {
                    return Err(E::custom("desktop notification support was compiled out"));
                },
                _ => return Err(E::custom("could not parse into a notify destination")),
            };
        }

        Ok(via)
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
            Ok(uri) => Ok(ProxyUrl::Endpoint(uri)),
            Err(e) => Err(E::custom(format!("could not parse {value:?}: {e}"))),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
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

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct Notifications {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub via: NotifyVia,
    #[serde(default = "default_true")]
    pub show_message: bool,
    #[serde(default)]
    pub sound_hint: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretProvider {
    #[default]
    Keyring,
    Passphrase,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SecuritySettings {
    #[serde(default)]
    pub provider: SecretProvider,
}

/// Effective account settings after applying per-profile overrides.
#[derive(Clone)]
pub struct TunableValues {
    pub default_markup: MarkupFormat,
    pub log_level: String,
    pub max_log_files: usize,
    pub proxy: ProxyValues,
    pub read_receipt_send: bool,
    pub read_receipt_display: bool,
    pub request_timeout: u64,
    pub state_event_display: bool,
    pub sync_delay_ms: u64,
    pub typing_notice_send: bool,
    pub typing_notice_display: bool,
    pub users: UserOverrides,
    pub rooms: RoomOverrideValues,
    pub username_display: UserDisplayStyle,
    pub default_room: Option<String>,
    pub notifications: Notifications,
    pub ssl_verify: bool,
    pub cache_policy: MediaRetentionPolicy,
    pub security: SecuritySettings,
}

impl Default for TunableValues {
    fn default() -> Self {
        Tunables::default().values()
    }
}

/// Unknown historical interface settings are intentionally ignored during loading.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Tunables {
    pub default_markup: Option<MarkupFormat>,
    pub log_level: Option<String>,
    pub max_log_files: Option<usize>,
    pub proxy: Option<Proxy>,
    pub read_receipt_send: Option<bool>,
    pub read_receipt_display: Option<bool>,
    pub request_timeout: Option<u64>,
    pub state_event_display: Option<bool>,
    pub sync_delay_ms: Option<u64>,
    pub typing_notice_send: Option<bool>,
    pub typing_notice_display: Option<bool>,
    pub users: Option<UserOverrides>,
    pub rooms: Option<RoomOverrides>,
    pub username_display: Option<UserDisplayStyle>,
    pub default_room: Option<String>,
    pub notifications: Option<Notifications>,
    pub ssl_verify: Option<bool>,
    pub cache_policy: Option<MediaRetentionPolicy>,
    pub security: Option<SecuritySettings>,
}

impl Tunables {
    fn merge(self, other: Self) -> Self {
        Self {
            default_markup: self.default_markup.or(other.default_markup),
            log_level: self.log_level.or(other.log_level),
            max_log_files: self.max_log_files.or(other.max_log_files),
            // A profile proxy replaces all global auth/headers with its own.
            proxy: self.proxy.or(other.proxy),
            read_receipt_send: self.read_receipt_send.or(other.read_receipt_send),
            read_receipt_display: self.read_receipt_display.or(other.read_receipt_display),
            request_timeout: self.request_timeout.or(other.request_timeout),
            state_event_display: self.state_event_display.or(other.state_event_display),
            sync_delay_ms: self.sync_delay_ms.or(other.sync_delay_ms),
            typing_notice_send: self.typing_notice_send.or(other.typing_notice_send),
            typing_notice_display: self.typing_notice_display.or(other.typing_notice_display),
            users: merge_maps(self.users, other.users),
            rooms: merge_maps(self.rooms, other.rooms),
            username_display: self.username_display.or(other.username_display),
            default_room: self.default_room.or(other.default_room),
            notifications: self.notifications.or(other.notifications),
            ssl_verify: self.ssl_verify.or(other.ssl_verify),
            cache_policy: self.cache_policy.or(other.cache_policy),
            security: self.security.or(other.security),
        }
    }

    pub(crate) fn values(self) -> TunableValues {
        TunableValues {
            default_markup: self.default_markup.unwrap_or_default(),
            log_level: self.log_level.unwrap_or_else(|| DEFAULT_LOG_LEVEL.to_owned()),
            max_log_files: self.max_log_files.unwrap_or(7),
            proxy: self.proxy.unwrap_or_default().values(),
            read_receipt_send: self.read_receipt_send.unwrap_or(true),
            read_receipt_display: self.read_receipt_display.unwrap_or(true),
            request_timeout: self.request_timeout.unwrap_or(DEFAULT_REQ_TIMEOUT),
            state_event_display: self.state_event_display.unwrap_or(true),
            sync_delay_ms: self.sync_delay_ms.unwrap_or(DEFAULT_SYNC_FREQUENCY),
            typing_notice_send: self.typing_notice_send.unwrap_or(true),
            typing_notice_display: self.typing_notice_display.unwrap_or(true),
            users: self.users.unwrap_or_default(),
            rooms: self.rooms.unwrap_or_default().into(),
            username_display: self.username_display.unwrap_or_default(),
            default_room: self.default_room,
            notifications: self.notifications.unwrap_or_default(),
            ssl_verify: self.ssl_verify.unwrap_or(true),
            cache_policy: self.cache_policy.unwrap_or_default(),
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
    pub logs: PathBuf,
    pub downloads: Option<PathBuf>,
}

impl DirectoryValues {
    fn create_dir_all(&self) -> std::io::Result<()> {
        use std::fs::create_dir_all;

        let Self { cache, data, logs, downloads } = self;

        create_dir_all(cache)?;
        create_dir_all(data)?;
        create_dir_all(logs)?;

        if let Some(downloads) = downloads {
            create_dir_all(downloads)?;
        }

        Ok(())
    }
}

#[derive(Clone, Default, Deserialize)]
pub struct Directories {
    pub cache: Option<String>,
    pub data: Option<String>,
    pub logs: Option<String>,
    pub downloads: Option<String>,
}

impl Directories {
    fn merge(self, other: Self) -> Self {
        Directories {
            cache: self.cache.or(other.cache),
            data: self.data.or(other.data),
            logs: self.logs.or(other.logs),
            downloads: self.downloads.or(other.downloads),
        }
    }

    fn try_values(self) -> Result<DirectoryValues, Box<dyn std::error::Error>> {
        fn directory(
            value: Option<String>,
            fallback: Option<PathBuf>,
            label: &str,
        ) -> Result<PathBuf, Box<dyn std::error::Error>> {
            if let Some(value) = value {
                let expanded = shellexpand::full(&value)
                    .map_err(|error| anyhow!("Unable to expand dirs.{label}: {error}"))?;
                return Ok(PathBuf::from(expanded.as_ref()));
            }
            let directory = fallback.ok_or_else(|| anyhow!("No dirs.{label} value configured"))?;
            Ok(directory.join("ode"))
        }
        let cache = directory(self.cache, dirs::cache_dir(), "cache")?;
        let data = directory(self.data, dirs::data_dir(), "data")?;
        let logs = match self.logs {
            Some(path) => {
                let expanded = shellexpand::full(&path)
                    .map_err(|error| anyhow!("Unable to expand dirs.logs: {error}"))?;
                PathBuf::from(expanded.as_ref())
            },
            None => cache.join("logs"),
        };
        let downloads = match self.downloads {
            Some(path) => {
                let expanded = shellexpand::full(&path)
                    .map_err(|error| anyhow!("Unable to expand dirs.downloads: {error}"))?;
                Some(PathBuf::from(expanded.as_ref()))
            },
            None => dirs::download_dir(),
        };
        Ok(DirectoryValues { cache, data, logs, downloads })
    }
}

#[derive(Default, Clone, Deserialize)]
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
pub struct OdeConfig {
    #[serde(default)]
    include: Vec<String>,

    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
    pub default_profile: Option<String>,
    pub settings: Option<Tunables>,
    pub dirs: Option<Directories>,
}

impl OdeConfig {
    pub fn load_toml(path: &Path) -> Result<Self, ConfigError> {
        let s = std::fs::read_to_string(path)?;
        let config = toml::from_str(&s)?;

        Ok(config)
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

        Self { include, profiles, default_profile, settings, dirs }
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

        // Create directories
        dirs.create_dir_all()?;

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
        if actual.directory != expected.directory ||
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
        match self.tunables.username_display {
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
    use matrix_sdk::ruma::user_id;

    use super::*;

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
    fn retired_interface_options_do_not_block_existing_profiles() {
        let config: OdeConfig = toml::from_str(
            r##"
            default_profile = "work"
            aliases = { old = "/old-command" }
            macros = { normal = { "<broken>" = "<broken>" } }
            theme = { invalid_old_style = ["ignored"] }
            layout = { style = "config", tabs = [{ window = "old-window" }] }
            [settings]
            default_via = ["retired-invalid-server"]
            default_register = "not-a-register"
            date_format = "%invalid-retired-format"
            cursor_shape = "retired"
            theme = "missing-theme"
            image_preview = { protocol = { type = "retired" } }
            sort = { rooms = ["old-field"] }
            terminal = { enable_extended_keys = true }
            request_timeout = 42
            read_receipt_send = false
            read_receipt_trigger = "retired-value"
            send_on_enter = false
            [settings.users."@alice:example.org"]
            color = "old-non-native-color"
            name = "Alice"
            [profiles.work]
            user_id = "@alice:example.org"
            url = "https://matrix.example.org"
            theme = { old = "ignored" }
            layout = { style = "restore" }
            [profiles.work.settings]
            request_timeout = 9
            typing_notice_send = false
        "##,
        )
        .unwrap();
        let profile = config.profiles.get("work").unwrap();
        assert_eq!(profile.user_id.as_deref(), Some(user_id!("@alice:example.org")));
        assert_eq!(profile.url.as_ref().unwrap().host_str(), Some("matrix.example.org"));
        let effective = profile.settings.clone().unwrap().merge(config.settings.unwrap()).values();
        assert_eq!(effective.request_timeout, 9);
        assert!(!effective.read_receipt_send);
        assert!(!effective.typing_notice_send);
        assert_eq!(effective.users[user_id!("@alice:example.org")].name.as_deref(), Some("Alice"));
    }

    #[test]
    fn json_profiles_also_ignore_retired_fields() {
        let config: OdeConfig = serde_json::from_value(serde_json::json!({
            "layout": {"style":"old"},
            "theme": {"invalid":"ignored"},
            "profiles": {"home": {
                "user_id":"@alice:example.org",
                "macros":{"normal":{"old":"old"}},
                "settings":{"default_register":"retired", "ssl_verify":false}
            }}
        }))
        .unwrap();
        let values = config.profiles["home"].settings.clone().unwrap().values();
        assert!(!values.ssl_verify);
        assert_eq!(values.request_timeout, DEFAULT_REQ_TIMEOUT);
        assert!(values.cache_policy.max_cache_size.is_some());
    }

    #[test]
    fn includes_keep_sorted_precedence_and_profile_overrides() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("parts")).unwrap();
        std::fs::write(
            root.path().join("parts/01-first.toml"),
            r#"
            include = ["ignored-nested.toml"]
            [settings]
            request_timeout = 11
            typing_notice_send = false
            [profiles.work]
            user_id = "@alice:example.org"
        "#,
        )
        .unwrap();
        std::fs::write(
            root.path().join("parts/02-second.toml"),
            r#"
            [settings]
            request_timeout = 22
            [profiles.work.settings]
            read_receipt_send = false
        "#,
        )
        .unwrap();
        let config: OdeConfig = toml::from_str(
            r#"
            include = ["parts"]
            [settings]
            request_timeout = 1
        "#,
        )
        .unwrap();
        let config = load_config_includes(config, root.path());
        assert!(config.include.is_empty());
        let values = config.profiles["work"]
            .settings
            .clone()
            .unwrap()
            .merge(config.settings.unwrap())
            .values();
        assert_eq!(values.request_timeout, 22);
        assert!(!values.typing_notice_send);
        assert!(!values.read_receipt_send);
    }

    #[test]
    fn profile_storage_paths_and_session_device_round_trip_remain_compatible() {
        let root = tempfile::tempdir().unwrap();
        let config: OdeConfig = serde_json::from_value(serde_json::json!({
            "profiles":{"work":{"user_id":"@alice:example.org"}},
            "dirs": {
                "data":root.path().join("data"),
                "cache":root.path().join("cache"),
                "logs":root.path().join("logs"),
                "downloads":root.path().join("downloads")
            }
        }))
        .unwrap();
        let mut settings = ApplicationSettings::from_config(config, "work").unwrap();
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
        let bell: NotifyVia = serde_json::from_str(r#""bell""#).unwrap();
        assert!(bell.bell);
        assert!(serde_json::from_str::<NotifyVia>(r#""unknown""#).is_err());
        let notifications: Notifications =
            serde_json::from_str(r#"{"enabled":true,"via":"bell"}"#).unwrap();
        assert!(notifications.enabled);
        assert!(notifications.show_message);
        #[cfg(feature = "desktop")]
        {
            let both: NotifyVia = serde_json::from_str(r#""desktop|bell""#).unwrap();
            assert!(both.bell && both.desktop);
        }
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
        assert_eq!(directories.logs, directories.cache.join("logs"));
    }
}
