//! Account discovery and metadata persistence for native sign-in.
//!
//! Reading the account picker never creates a configuration file. Only `save`, called after
//! authentication, writes public account metadata; passwords and tokens do not belong here.
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use matrix_sdk::ruma::OwnedUserId;
use url::Url;

use crate::cli::Ode;
use crate::config::{
    ApplicationSettings,
    OdeConfig,
    load_config_includes,
    validate_profile_name,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub user_id: String,
    pub homeserver: String,
}

/// Ordered configuration layers, from shared XDG settings to platform-specific overrides.
#[derive(Clone, Debug)]
pub struct ConfigLocation {
    directories: Vec<PathBuf>,
}

impl ConfigLocation {
    pub fn from_cli(cli: &Ode) -> Result<Self, String> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| dirs::home_dir().map(|home| home.join(".config")));
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let native = dirs::config_dir();
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let native = None;
        Self::from_bases(cli.config_directory.clone(), xdg, native)
    }

    fn from_bases(
        explicit: Option<PathBuf>,
        xdg: Option<PathBuf>,
        native: Option<PathBuf>,
    ) -> Result<Self, String> {
        if let Some(base) = explicit {
            return Ok(Self { directories: vec![base.join("ode")] });
        }
        let mut directories = Vec::new();
        if let Some(base) = xdg {
            directories.push(base.join("ode"));
        }
        if let Some(base) = native {
            let directory = base.join("ode");
            if !directories.contains(&directory) {
                directories.push(directory);
            }
        }
        if directories.is_empty() {
            return Err("No configuration directory was found. Specify one with -C.".into());
        }
        Ok(Self { directories })
    }

    fn file_in(directory: &Path) -> PathBuf {
        let toml = directory.join("config.toml");
        let json = directory.join("config.json");
        if toml.is_file() || !json.is_file() {
            toml
        } else {
            json
        }
    }

    /// Update the highest-priority existing file; create in XDG (or AppData on Windows).
    fn path(&self) -> PathBuf {
        self.directories
            .iter()
            .rev()
            .map(|directory| Self::file_in(directory))
            .find(|path| path.exists())
            .unwrap_or_else(|| {
                let index = if cfg!(target_os = "windows") {
                    self.directories.len() - 1
                } else {
                    0
                };
                Self::file_in(&self.directories[index])
            })
    }

    fn read(&self) -> Result<(OdeConfig, Option<String>), String> {
        let mut config = OdeConfig::default();
        let mut preferred = None;
        for directory in &self.directories {
            let Some((layer, selection, removed)) = Self::read_layer(directory)? else {
                continue;
            };
            let selection = selection.or_else(|| layer.default_profile.clone());
            config = layer.merge(config);
            if selection.is_some() {
                preferred = selection;
            }
            // Removal in a higher layer must also mask accounts inherited from lower layers.
            for name in removed {
                config.profiles.remove(&name);
            }
        }
        if config
            .default_profile
            .as_ref()
            .is_some_and(|name| !config.profiles.contains_key(name))
        {
            config.default_profile = None;
        }
        preferred = preferred.filter(|name| config.profiles.contains_key(name));
        for name in config.profiles.keys() {
            check_profile(name)?;
        }
        Ok((config, preferred))
    }

    fn read_layer(directory: &Path) -> Result<Option<ConfigLayer>, String> {
        let path = Self::file_in(directory);
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
        };
        let (config, preferred, removed) =
            if path.extension().is_some_and(|extension| extension == "json") {
                let value: serde_json::Value = serde_json::from_str(&source)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                let preferred = value
                    .get("opentui")
                    .and_then(|value| value.get("default_profile"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let removed: Vec<String> = value
                    .get("opentui")
                    .and_then(|value| value.get("removed_profiles"))
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let config: OdeConfig = serde_json::from_value(value)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                (config, preferred, removed)
            } else {
                let config: OdeConfig = toml::from_str(&source)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                let value: toml::Value =
                    toml::from_str(&source).map_err(|error| error.to_string())?;
                let preferred = value
                    .get("opentui")
                    .and_then(|value| value.get("default_profile"))
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
                let removed: Vec<String> = value
                    .get("opentui")
                    .and_then(|value| value.get("removed_profiles"))
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_owned)
                    .collect();
                (config, preferred, removed)
            };
        let config = load_config_includes(config, directory);
        Ok(Some((config, preferred, removed)))
    }
}

type ConfigLayer = (OdeConfig, Option<String>, Vec<String>);

type Identity = (OwnedUserId, Option<Url>);

#[derive(Clone)]
pub struct Accounts {
    pub entries: Vec<Account>,
    pub selected: Option<String>,
    location: ConfigLocation,
    config: OdeConfig,
    // Reusing a failed sign-in's new store is safe only for exactly the same account/server.
    drafts: Rc<RefCell<HashMap<String, Identity>>>,
}

pub fn load(cli: &Ode) -> Result<Accounts, String> {
    Accounts::load(cli)
}

impl Accounts {
    pub fn load(cli: &Ode) -> Result<Self, String> {
        Self::at(ConfigLocation::from_cli(cli)?, cli.profile.as_deref())
    }

    fn at(location: ConfigLocation, requested: Option<&str>) -> Result<Self, String> {
        let (config, preferred) = location.read()?;
        let entries: Vec<_> = config
            .profiles
            .iter()
            .filter_map(|(name, profile)| {
                Some(Account {
                    name: name.clone(),
                    user_id: profile.user_id.as_ref()?.to_string(),
                    homeserver: profile.url.as_ref().map(Url::to_string).unwrap_or_default(),
                })
            })
            .collect();
        let selected = requested
            .map(str::to_owned)
            .or(preferred)
            .or(config.default_profile.clone())
            .filter(|name| entries.iter().any(|entry| &entry.name == name))
            .or_else(|| (entries.len() == 1).then(|| entries[0].name.clone()));
        if let Some(requested) = requested &&
            !entries.iter().any(|entry| entry.name == requested)
        {
            return Err(format!(
                "No configured account named {requested:?}. Open sign-in without -P to add it."
            ));
        }
        Ok(Self {
            entries,
            selected,
            location,
            config,
            drafts: Rc::new(RefCell::new(HashMap::new())),
        })
    }

    /// Validate identity fields without preparing directories, stores, or a network request.
    pub fn validate_account(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<(), String> {
        let identity = parse_identity(user_id, homeserver)?;
        if !profile.trim().is_empty() {
            check_profile(profile.trim())?;
            self.check_identity(profile.trim(), &identity)?;
        }
        Ok(())
    }

    pub fn settings(&self, profile: &str) -> Result<ApplicationSettings, String> {
        check_profile(profile)?;
        ApplicationSettings::from_config(self.config.clone(), profile)
            .map_err(|error| error.to_string())
    }

    /// Resolve a blank profile field once before authentication, then use this same returned name
    /// for `draft_settings` and `save`. Explicit names never switch an existing store's identity.
    pub fn profile_name(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<String, String> {
        let identity = parse_identity(user_id, homeserver)?;
        if !profile.trim().is_empty() {
            let profile = profile.trim();
            check_profile(profile)?;
            self.check_identity(profile, &identity)?;
            return Ok(profile.to_owned());
        }
        let source = format!("{}-{}", identity.0.localpart(), identity.0.server_name());
        let slug: String = source
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '.' {
                    character
                } else {
                    '-'
                }
            })
            .take(96)
            .collect();
        let slug = slug.trim_matches(|character: char| !character.is_ascii_alphanumeric());
        let base = if slug.is_empty() { "account" } else { slug };
        let mut suffix = 1;
        loop {
            let candidate = if suffix == 1 {
                base.to_owned()
            } else {
                format!("{base}-{suffix}")
            };
            if !self.config.profiles.contains_key(&candidate) &&
                !self.drafts.borrow().contains_key(&candidate)
            {
                // A removed profile may still own a crypto store; do not repurpose it implicitly.
                let settings = self.build_settings(&candidate, &identity)?;
                if !has_account_data(&settings) {
                    return Ok(candidate);
                }
            }
            suffix += 1;
        }
    }

    pub fn draft_settings(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<ApplicationSettings, String> {
        let identity = parse_identity(user_id, homeserver)?;
        let profile = self.profile_name(profile, user_id, homeserver)?;
        self.check_identity(&profile, &identity)?;
        let settings = self.build_settings(&profile, &identity)?;
        if !self.config.profiles.contains_key(&profile) &&
            !self.drafts.borrow().contains_key(&profile) &&
            has_account_data(&settings)
        {
            return Err(format!(
                "Profile {profile:?} already has account data. Choose a new profile name to keep its encryption keys separate."
            ));
        }
        self.drafts.borrow_mut().insert(profile, identity);
        Ok(settings)
    }

    fn check_identity(&self, profile: &str, identity: &Identity) -> Result<(), String> {
        if let Some(existing) = self.config.profiles.get(profile) {
            if existing.user_id.as_ref() != Some(&identity.0) || existing.url != identity.1 {
                return Err(format!(
                    "Profile {profile:?} belongs to another user or homeserver. Choose a new profile name."
                ));
            }
        } else if let Some(existing) = self.drafts.borrow().get(profile) &&
            existing != identity
        {
            return Err(format!(
                "Profile {profile:?} was prepared for another account. Choose a new profile name."
            ));
        }
        Ok(())
    }

    fn build_settings(
        &self,
        profile: &str,
        identity: &Identity,
    ) -> Result<ApplicationSettings, String> {
        let mut config = self.config.clone();
        let entry = config.profiles.entry(profile.to_owned()).or_default();
        entry.user_id = Some(identity.0.clone());
        entry.url = identity.1.clone();
        ApplicationSettings::from_config(config, profile).map_err(|error| error.to_string())
    }

    /// Remove public account metadata after its saved device session has been revoked.
    /// Encryption stores, device metadata, and included configuration files are preserved.
    pub fn remove(&mut self, profile: &str) -> Result<(), String> {
        check_profile(profile)?;
        let (latest, preferred) = self.location.read()?;
        let expected = self.config.profiles.get(profile);
        if latest.profiles.get(profile).map(|entry| (&entry.user_id, &entry.url)) !=
            expected.map(|entry| (&entry.user_id, &entry.url))
        {
            return Err("This account changed while removal was in progress. Reopen accounts and try again.".into());
        }
        let replacement = preferred
            .filter(|name| name != profile && latest.profiles.contains_key(name))
            .or_else(|| latest.default_profile.clone().filter(|name| name != profile))
            .or_else(|| {
                latest
                    .profiles
                    .iter()
                    .find(|(name, entry)| name.as_str() != profile && entry.user_id.is_some())
                    .map(|(name, _)| name.clone())
            });
        let path = self.location.path();
        let source = fs::read_to_string(&path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        let output = if path.extension().is_some_and(|extension| extension == "json") {
            remove_json(&source, profile, replacement.as_deref())?
        } else {
            remove_toml(&source, profile, replacement.as_deref())?
        };
        atomic_write(&path, output.as_bytes())?;
        let drafts = self.drafts.clone();
        drafts.borrow_mut().remove(profile);
        *self = Self::at(self.location.clone(), None)?;
        self.drafts = drafts;
        Ok(())
    }

    /// Persist metadata only after the Matrix worker reports an authenticated connection.
    pub fn save(&mut self, profile: &str, user_id: &str, homeserver: &str) -> Result<(), String> {
        let identity = parse_identity(user_id, homeserver)?;
        let profile = self.profile_name(profile, user_id, homeserver)?;
        self.check_identity(&profile, &identity)?;
        // Reload before editing so changes made by the user while signing in are preserved.
        let (latest, _) = self.location.read()?;
        if let Some(existing) = latest.profiles.get(&profile) &&
            (existing.user_id.as_ref() != Some(&identity.0) || existing.url != identity.1)
        {
            return Err(format!(
                "Profile {profile:?} changed while signing in. Choose a new profile name."
            ));
        }
        let path = self.location.path();
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
        };
        let output = if path.extension().is_some_and(|extension| extension == "json") {
            update_json(&source, &profile, &identity)?
        } else {
            update_toml(&source, &profile, &identity)?
        };
        atomic_write(&path, output.as_bytes())?;
        let drafts = self.drafts.clone();
        *self = Self::at(self.location.clone(), Some(&profile))?;
        self.drafts = drafts;
        Ok(())
    }
}

fn check_profile(profile: &str) -> Result<(), String> {
    if !validate_profile_name(profile) {
        return Err("Profile names must start with a letter or number and contain only letters, numbers, dots, and hyphens.".into());
    }
    Ok(())
}

fn parse_identity(user_id: &str, homeserver: &str) -> Result<Identity, String> {
    let user_id: OwnedUserId = user_id
        .trim()
        .parse()
        .map_err(|_| "Enter your full Matrix ID, such as @name:example.org.".to_owned())?;
    let server = homeserver.trim();
    if server.is_empty() {
        return Ok((user_id, None));
    }
    let endpoint = if server.contains("://") {
        server.to_owned()
    } else {
        format!("https://{server}")
    };
    let url = Url::parse(&endpoint).map_err(|_| {
        "Enter a valid homeserver URL, such as https://matrix.example.org.".to_owned()
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Homeservers need an HTTP or HTTPS URL.".into());
    }
    if !url.username().is_empty() ||
        url.password().is_some() ||
        url.query().is_some() ||
        url.fragment().is_some()
    {
        return Err(
            "The homeserver URL must not contain credentials, a query, or a fragment.".into()
        );
    }
    if url.scheme() == "http" && !is_loopback(&url) {
        return Err("Use HTTPS for a remote homeserver. HTTP is supported for localhost.".into());
    }
    Ok((user_id, Some(url)))
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn has_account_data(settings: &ApplicationSettings) -> bool {
    if settings
        .session_json
        .parent()
        .is_some_and(|directory| directory.join("vault.json").exists())
    {
        return true;
    }
    [
        &settings.sqlite_dir,
        &settings.sqlite_cache_dir,
        &settings.session_json,
        &settings.device_json,
    ]
    .into_iter()
    .any(|path| path.exists())
}

fn update_toml(source: &str, profile: &str, identity: &Identity) -> Result<String, String> {
    use toml_edit::{DocumentMut, InlineTable, Item, Table, value};
    fn set_string(item: &mut Item, text: &str) {
        if item.as_str() == Some(text) {
            return;
        }
        let decor = item.as_value().map(|value| value.decor().clone());
        *item = value(text);
        if let Some(decor) = decor {
            *item.as_value_mut().unwrap().decor_mut() = decor;
        }
    }
    let mut document: DocumentMut =
        source.parse().map_err(|error| format!("Could not update TOML: {error}"))?;
    for key in ["profiles", "opentui"] {
        if document.get(key).is_none() {
            document[key] = Item::Table(Table::new());
        }
        if !document[key].is_table_like() {
            return Err(format!("Configuration {key:?} must be a table."));
        }
    }
    if document["profiles"].get(profile).is_none() {
        document["profiles"][profile] = if document["profiles"].is_inline_table() {
            Item::Value(toml_edit::Value::InlineTable(InlineTable::new()))
        } else {
            Item::Table(Table::new())
        };
        document["profiles"][profile]["user_id"] = value(identity.0.as_str());
        if let Some(url) = &identity.1 {
            document["profiles"][profile]["url"] = value(url.as_str());
        }
    }
    if !document["profiles"][profile].is_table_like() {
        return Err(format!("Profile {profile:?} must be a table."));
    }
    if let Some(removed) = document["opentui"]["removed_profiles"].as_array_mut() {
        removed.retain(|value| value.as_str() != Some(profile));
    }
    set_string(&mut document["default_profile"], profile);
    set_string(&mut document["opentui"]["default_profile"], profile);
    let output = document.to_string();
    let _: OdeConfig = toml::from_str(&output)
        .map_err(|error| format!("Updated configuration is invalid: {error}"))?;
    Ok(output)
}

fn update_json(source: &str, profile: &str, identity: &Identity) -> Result<String, String> {
    use serde_json::{Map, Value};
    let mut document: Value = if source.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(source).map_err(|error| format!("Could not update JSON: {error}"))?
    };
    let root = document.as_object_mut().ok_or("Configuration must be a JSON object.")?;
    for key in ["profiles", "opentui"] {
        root.entry(key).or_insert_with(|| Value::Object(Map::new()));
        if !root[key].is_object() {
            return Err(format!("Configuration {key:?} must be an object."));
        }
    }
    let profiles = root.get_mut("profiles").and_then(Value::as_object_mut).unwrap();
    if !profiles.contains_key(profile) {
        let mut entry = Map::new();
        entry.insert("user_id".into(), Value::String(identity.0.to_string()));
        if let Some(url) = &identity.1 {
            entry.insert("url".into(), Value::String(url.to_string()));
        }
        profiles.insert(profile.to_owned(), Value::Object(entry));
    }
    if let Some(removed) = root
        .get_mut("opentui")
        .and_then(|item| item.get_mut("removed_profiles"))
        .and_then(Value::as_array_mut)
    {
        removed.retain(|value| value.as_str() != Some(profile));
    }
    root.insert("default_profile".into(), Value::String(profile.into()));
    root.get_mut("opentui")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("default_profile".into(), Value::String(profile.into()));
    let _: OdeConfig =
        serde_json::from_value(document.clone()).map_err(|error| error.to_string())?;
    serde_json::to_string_pretty(&document)
        .map(|mut output| {
            output.push('\n');
            output
        })
        .map_err(|error| error.to_string())
}

fn remove_toml(source: &str, profile: &str, replacement: Option<&str>) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table, value};
    let mut document: DocumentMut =
        source.parse().map_err(|error| format!("Could not update TOML: {error}"))?;
    if let Some(profiles) = document.get_mut("profiles").and_then(Item::as_table_like_mut) {
        profiles.remove(profile);
    }
    if document.get("opentui").is_none() {
        document["opentui"] = Item::Table(Table::new());
    }
    if !document["opentui"].is_table_like() {
        return Err("Configuration opentui must be a table.".into());
    }
    let mut removed = document
        .get("opentui")
        .and_then(|native| native.get("removed_profiles"))
        .and_then(Item::as_array)
        .cloned()
        .unwrap_or_default();
    if !removed.iter().any(|name| name.as_str() == Some(profile)) {
        removed.push(profile);
    }
    document["opentui"]["removed_profiles"] = value(removed);
    if let Some(replacement) = replacement {
        document["default_profile"] = value(replacement);
        document["opentui"]["default_profile"] = value(replacement);
    } else {
        document.remove("default_profile");
        document["opentui"].as_table_like_mut().unwrap().remove("default_profile");
    }
    Ok(document.to_string())
}

fn remove_json(source: &str, profile: &str, replacement: Option<&str>) -> Result<String, String> {
    use serde_json::{Map, Value};
    let mut document: Value =
        serde_json::from_str(source).map_err(|error| format!("Could not update JSON: {error}"))?;
    let root = document.as_object_mut().ok_or("Configuration must be a JSON object.")?;
    if let Some(profiles) = root.get_mut("profiles").and_then(Value::as_object_mut) {
        profiles.remove(profile);
    }
    let native = root
        .entry("opentui")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("Configuration opentui must be an object.")?;
    let removed = native
        .entry("removed_profiles")
        .or_insert_with(|| Value::Array(vec![]))
        .as_array_mut()
        .ok_or("Removed profiles must be an array.")?;
    if !removed.iter().any(|name| name.as_str() == Some(profile)) {
        removed.push(Value::String(profile.into()));
    }
    if let Some(replacement) = replacement {
        native.insert("default_profile".into(), Value::String(replacement.into()));
        root.insert("default_profile".into(), Value::String(replacement.into()));
    } else {
        native.remove("default_profile");
        root.remove("default_profile");
    }
    serde_json::to_string_pretty(&document)
        .map(|mut output| {
            output.push('\n');
            output
        })
        .map_err(|error| error.to_string())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("Configuration path has no parent directory.")?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temporary = parent.join(format!(
        ".ode-config-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut created = false;
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        created = true;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error: std::io::Error| format!("Could not save {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    struct Fixture {
        base: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "ode-accounts-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(base.join("ode")).unwrap();
            Self { base }
        }
        fn location(&self) -> ConfigLocation {
            ConfigLocation { directories: vec![self.base.join("ode")] }
        }
        fn path(&self) -> PathBuf {
            self.location().path()
        }
        fn directories(&self) -> String {
            format!(
                "[dirs]\ncache = {:?}\ndata = {:?}\nlogs = {:?}\ndownloads = {:?}\n",
                self.base.join("cache").to_str().unwrap(),
                self.base.join("data").to_str().unwrap(),
                self.base.join("logs").to_str().unwrap(),
                self.base.join("downloads").to_str().unwrap()
            )
        }
        fn write(&self, source: &str) {
            fs::write(
                self.base.join("ode/config.toml"),
                format!("{source}\n{}", self.directories()),
            )
            .unwrap();
        }
        fn accounts(&self) -> Accounts {
            Accounts::at(self.location(), None).unwrap()
        }
        fn layers(&self) -> (ConfigLocation, PathBuf, PathBuf) {
            let xdg = self.base.join("xdg");
            let native = self.base.join("native");
            fs::create_dir_all(xdg.join("ode")).unwrap();
            fs::create_dir_all(native.join("ode")).unwrap();
            let location =
                ConfigLocation::from_bases(None, Some(xdg.clone()), Some(native.clone())).unwrap();
            (location, xdg.join("ode").join("config.toml"), native.join("ode").join("config.toml"))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn config_discovery_merges_xdg_then_native_and_preserves_inherited_settings() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(
            &xdg,
            r#"
default_profile = "alice"
[profiles.alice]
user_id = "@alice:example.org"
[profiles.bob]
user_id = "@bob:example.org"
[settings]
request_timeout = 37
typing_notice_send = true
[opentui]
default_profile = "alice"
"#,
        )
        .unwrap();
        fs::write(
            &native,
            r#"
default_profile = "bob"
[profiles.alice.settings]
request_timeout = 11
[settings]
typing_notice_send = false
"#,
        )
        .unwrap();
        let accounts = Accounts::at(location.clone(), None).unwrap();
        assert_eq!(accounts.entries.len(), 2);
        assert_eq!(accounts.selected.as_deref(), Some("bob"));
        assert_eq!(
            accounts.config.profiles["alice"].user_id.as_ref().unwrap().as_str(),
            "@alice:example.org"
        );
        let settings = accounts.config.settings.clone().unwrap().values();
        assert_eq!(settings.request_timeout, 37);
        assert!(!settings.typing_notice_send);
        assert_eq!(
            accounts.config.profiles["alice"]
                .settings
                .clone()
                .unwrap()
                .values()
                .request_timeout,
            11
        );
        assert_eq!(location.path(), native);
    }

    #[test]
    fn config_layers_resolve_includes_relative_to_each_source() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        for path in [&xdg, &native] {
            fs::write(path, "include = [\"options.toml\"]\n").unwrap();
        }
        fs::write(
            xdg.with_file_name("options.toml"),
            "[settings]\nlog_level = \"warn\"\nrequest_timeout = 19\n",
        )
        .unwrap();
        fs::write(native.with_file_name("options.toml"), "[settings]\nlog_level = \"error\"\n")
            .unwrap();
        let (config, _) = location.read().unwrap();
        let settings = config.settings.unwrap().values();
        assert_eq!(settings.log_level, "error");
        assert_eq!(settings.request_timeout, 19);
    }

    #[test]
    fn account_saves_update_only_highest_existing_layer_and_preserve_comments() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        let lower = "# portable account\n[profiles.alice]\nuser_id = \"@alice:example.org\"\n";
        let upper = "# machine options\n[settings]\nrequest_timeout = 17\n";
        fs::write(&xdg, lower).unwrap();
        fs::write(&native, upper).unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert_eq!(fs::read_to_string(&xdg).unwrap(), lower);
        let saved = fs::read_to_string(&native).unwrap();
        assert!(saved.contains("# machine options"));
        assert!(saved.contains("request_timeout = 17"));
        assert!(saved.contains("@alice:example.org"));
        assert_eq!(Accounts::at(location, None).unwrap().selected.as_deref(), Some("alice"));
    }

    #[test]
    fn removing_and_readding_inherited_account_does_not_edit_lower_layer() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        let lower = "[profiles.alice]\nuser_id = \"@alice:example.org\"\n[profiles.bob]\nuser_id = \"@bob:example.org\"\n";
        fs::write(&xdg, lower).unwrap();
        fs::write(&native, "# local account changes\n").unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.remove("alice").unwrap();
        let reloaded = Accounts::at(location.clone(), None).unwrap();
        assert_eq!(reloaded.entries.len(), 1);
        assert_eq!(reloaded.entries[0].name, "bob");
        assert_eq!(fs::read_to_string(&xdg).unwrap(), lower);
        assert!(fs::read_to_string(&native).unwrap().contains("removed_profiles"));
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert_eq!(Accounts::at(location, None).unwrap().entries.len(), 2);
        assert_eq!(fs::read_to_string(&xdg).unwrap(), lower);
    }

    #[test]
    fn fresh_installation_writes_xdg_or_windows_appdata_without_touching_other_layer() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        let (expected, untouched) = if cfg!(target_os = "windows") {
            (&native, &xdg)
        } else {
            (&xdg, &native)
        };
        assert_eq!(&location.path(), expected);
        assert!(!xdg.exists() && !native.exists());
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert!(expected.exists());
        assert!(!untouched.exists());
        assert_eq!(&location.path(), expected);
    }

    #[test]
    fn xdg_only_installation_keeps_its_existing_write_location() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(&xdg, "# portable configuration\n").unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert!(xdg.exists());
        assert!(!native.exists());
        assert_eq!(location.path(), xdg);
    }

    #[test]
    fn account_identity_changed_in_higher_layer_cannot_be_overwritten_on_save() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(&xdg, "[profiles.alice]\nuser_id = \"@alice:example.org\"\n").unwrap();
        fs::write(&native, "# local overrides\n").unwrap();
        let mut accounts = Accounts::at(location, None).unwrap();
        let changed = "[profiles.alice]\nuser_id = \"@other:example.org\"\n";
        fs::write(&native, changed).unwrap();
        assert!(accounts.save("alice", "@alice:example.org", "").is_err());
        assert_eq!(fs::read_to_string(&native).unwrap(), changed);
    }

    #[test]
    fn native_only_installation_keeps_its_existing_write_location() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(&native, "# existing native config\n").unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert!(!xdg.exists());
        assert_eq!(location.path(), native);
        assert!(fs::read_to_string(&native).unwrap().contains("# existing native config"));
    }

    #[test]
    fn explicit_config_directory_ignores_other_discovery_locations() {
        let fixture = Fixture::new();
        let (_, xdg, native) = fixture.layers();
        fs::write(&xdg, "[profiles.xdg]\nuser_id = \"@xdg:example.org\"\n").unwrap();
        fs::write(&native, "[profiles.native]\nuser_id = \"@native:example.org\"\n").unwrap();
        let location = ConfigLocation::from_bases(
            Some(fixture.base.clone()),
            Some(fixture.base.join("xdg")),
            Some(fixture.base.join("native")),
        )
        .unwrap();
        assert_eq!(location.directories, vec![fixture.base.join("ode")]);
        assert!(Accounts::at(location, None).unwrap().entries.is_empty());
    }

    #[test]
    fn malformed_higher_layer_is_reported_without_falling_back_or_writing() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(&xdg, "[profiles.alice]\nuser_id = \"@alice:example.org\"\n").unwrap();
        fs::write(&native, "invalid = [").unwrap();
        let error = location.read().err().expect("invalid native file must fail");
        assert!(error.contains(native.to_str().unwrap()));
        assert_eq!(fs::read_to_string(&native).unwrap(), "invalid = [");
    }

    #[test]
    fn json_native_override_stays_json_and_inherits_toml_accounts() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        let json = native.with_extension("json");
        fs::write(
            &xdg,
            "[profiles.alice]\nuser_id = \"@alice:example.org\"\n[settings]\nrequest_timeout = 7\n",
        )
        .unwrap();
        fs::write(&json, r#"{"settings":{"request_timeout":13},"custom":"preserve"}"#).unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        assert_eq!(accounts.config.settings.clone().unwrap().values().request_timeout, 13);
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert_eq!(location.path(), json);
        assert!(!native.exists());
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(json).unwrap()).unwrap();
        assert_eq!(saved["custom"], "preserve");
        assert_eq!(saved["profiles"]["alice"]["user_id"], "@alice:example.org");
    }

    #[test]
    fn discovery_deduplicates_locations_and_requires_one_usable_base() {
        let fixture = Fixture::new();
        let same = ConfigLocation::from_bases(
            None,
            Some(fixture.base.clone()),
            Some(fixture.base.clone()),
        )
        .unwrap();
        assert_eq!(same.directories.len(), 1);
        assert!(ConfigLocation::from_bases(None, None, None).is_err());
    }

    #[test]
    fn ode_does_not_discover_or_change_an_iamb_installation() {
        let fixture = Fixture::new();
        fs::remove_dir(fixture.base.join("ode")).unwrap();
        let legacy = fixture.base.join("iamb");
        fs::create_dir_all(&legacy).unwrap();
        let original = "[profiles.old]\nuser_id = \"@old:example.org\"\n";
        fs::write(legacy.join("config.toml"), original).unwrap();
        let cli = Ode::try_parse_from(["ode", "-C", fixture.base.to_str().unwrap()]).unwrap();
        let location = ConfigLocation::from_cli(&cli).unwrap();
        assert_eq!(location.path().parent().unwrap(), fixture.base.join("ode"));
        let accounts = Accounts::load(&cli).unwrap();
        assert!(accounts.entries.is_empty());
        assert_eq!(fs::read_to_string(legacy.join("config.toml")).unwrap(), original);
        assert!(!fixture.base.join("ode").exists());
    }

    #[test]
    fn discovering_missing_configuration_is_read_only_and_uses_explicit_location() {
        let fixture = Fixture::new();
        fs::remove_dir(fixture.base.join("ode")).unwrap();
        let cli = Ode::try_parse_from(["ode", "-C", fixture.base.to_str().unwrap()]).unwrap();
        let accounts = Accounts::load(&cli).unwrap();
        assert!(accounts.entries.is_empty());
        assert!(accounts.selected.is_none());
        assert!(!fixture.base.join("ode").exists());
        assert!(!fixture.base.join("cache").exists());
    }

    #[test]
    fn invalid_account_fields_do_not_prepare_any_data_directories() {
        let fixture = Fixture::new();
        fixture.write("");
        let accounts = fixture.accounts();
        for (profile, user, server) in [
            ("../escape", "@alice:example.org", ""),
            ("work", "alice", ""),
            ("work", "@alice:example.org", "ftp://example.org"),
            ("work", "@alice:example.org", "https://user:secret@example.org"),
            ("work", "@alice:example.org", "https://example.org/?access_token=secret"),
            ("work", "@alice:example.org", "https://example.org/#fragment"),
        ] {
            assert!(accounts.draft_settings(profile, user, server).is_err());
        }
        assert!(!fixture.base.join("cache").exists());
        assert!(!fixture.base.join("data").exists());
    }

    #[test]
    fn valid_homeservers_support_delegation_subpaths_and_local_test_servers() {
        for server in [
            "",
            "https://matrix.example.org/matrix/",
            "http://localhost:8008",
            "http://127.0.0.1:8008",
            "http://[::1]:8008",
        ] {
            assert!(parse_identity("@alice:example.org", server).is_ok(), "{server}");
        }
        assert!(parse_identity("@alice:example.org", "http://matrix.example.org").is_err());
        assert_eq!(
            parse_identity("@alice:example.org", "matrix.example.org")
                .unwrap()
                .1
                .unwrap()
                .as_str(),
            "https://matrix.example.org/"
        );
        assert_eq!(
            parse_identity("@alice:example.org", "matrix.example.org/subpath")
                .unwrap()
                .1
                .unwrap()
                .as_str(),
            "https://matrix.example.org/subpath"
        );
    }

    #[test]
    fn saving_preserves_toml_comments_includes_other_profiles_and_options() {
        let fixture = Fixture::new();
        fixture.write("# Personal configuration\ninclude = ['included.toml'] # Keep this include\n[settings]\nlog_level = 'warn' # Keep this option\n[profiles.work]\nuser_id = '@alice:example.org'\n");
        let included = "# Managed elsewhere\ndefault_profile = 'work'\n[profiles.second]\nuser_id = '@bob:example.org'\n";
        fs::write(fixture.base.join("ode/included.toml"), included).unwrap();
        let mut accounts = fixture.accounts();
        let settings = accounts
            .draft_settings(
                "new-account",
                "@carol:example.net",
                "https://matrix.example.net/subpath",
            )
            .unwrap();
        assert_eq!(settings.user_id.as_str(), "@carol:example.net");
        accounts
            .save("new-account", "@carol:example.net", "https://matrix.example.net/subpath")
            .unwrap();
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("# Personal configuration"));
        assert!(output.contains("include = ['included.toml'] # Keep this include"));
        assert!(output.contains("log_level = 'warn' # Keep this option"));
        assert_eq!(fs::read_to_string(fixture.base.join("ode/included.toml")).unwrap(), included);
        let reloaded = fixture.accounts();
        assert_eq!(reloaded.entries.len(), 3);
        assert_eq!(reloaded.selected.as_deref(), Some("new-account"));
        assert_eq!(reloaded.settings("work").unwrap().user_id.as_str(), "@alice:example.org");
        assert!(!output.contains("password"));
        assert!(!output.contains("access_token"));
    }

    #[test]
    fn saved_account_switching_changes_preference_only_on_save_and_keeps_other_accounts() {
        let fixture = Fixture::new();
        fixture.write("default_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let mut accounts = fixture.accounts();
        let before = fs::read_to_string(fixture.path()).unwrap();
        accounts.settings("second").unwrap();
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), before);
        assert_eq!(fixture.accounts().selected.as_deref(), Some("first"));
        accounts.save("second", "@bob:example.org", "").unwrap();
        let reloaded = fixture.accounts();
        assert_eq!(reloaded.selected.as_deref(), Some("second"));
        assert_eq!(reloaded.entries.len(), 2);
        assert!(reloaded.entries.iter().any(|entry| entry.name == "first"));
    }

    #[test]
    fn saving_json_keeps_unknown_options_includes_and_existing_profile_settings() {
        let fixture = Fixture::new();
        let source = serde_json::json!({
            "include": [], "custom_option": {"keep": true}, "profiles": {
                "first": {"user_id": "@alice:example.org", "settings": {"log_level": "warn"}}
            }
        });
        fs::write(
            fixture.base.join("ode/config.json"),
            serde_json::to_string_pretty(&source).unwrap(),
        )
        .unwrap();
        let mut accounts = fixture.accounts();
        accounts
            .save("second", "@bob:example.org", "https://matrix.example.org")
            .unwrap();
        assert!(!fixture.base.join("ode/config.toml").exists());
        let output: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fixture.path()).unwrap()).unwrap();
        assert_eq!(output["custom_option"], source["custom_option"]);
        assert_eq!(output["include"], source["include"]);
        assert_eq!(output["profiles"]["first"], source["profiles"]["first"]);
        assert_eq!(fixture.accounts().entries.len(), 2);
    }

    #[test]
    fn a_profile_cannot_reuse_another_users_or_homeservers_crypto_store() {
        let fixture = Fixture::new();
        fixture.write(
            "[profiles.work]\nuser_id = '@alice:example.org'\nurl = 'https://matrix.example.org'\n",
        );
        let accounts = fixture.accounts();
        assert!(
            accounts
                .draft_settings("work", "@bob:example.org", "https://matrix.example.org")
                .is_err()
        );
        assert!(
            accounts
                .draft_settings("work", "@alice:example.org", "https://elsewhere.example.org")
                .is_err()
        );
        assert!(!fixture.base.join("data").exists());
        let settings = accounts
            .draft_settings("work", "@alice:example.org", "https://matrix.example.org")
            .unwrap();
        assert!(settings.sqlite_dir.ends_with("profiles/work/sqlite"));
    }

    #[test]
    fn failed_signin_retries_keep_their_store_but_cannot_change_identity() {
        let fixture = Fixture::new();
        fixture.write("");
        let accounts = fixture.accounts();
        let first = accounts.draft_settings("fresh", "@alice:example.org", "").unwrap();
        fs::create_dir_all(&first.sqlite_dir).unwrap();
        let retry = accounts.draft_settings("fresh", "@alice:example.org", "").unwrap();
        assert_eq!(first.sqlite_dir, retry.sqlite_dir);
        assert!(accounts.draft_settings("fresh", "@bob:example.org", "").is_err());
        assert!(fixture.accounts().entries.is_empty());
    }

    #[test]
    fn a_vault_without_a_session_still_reserves_its_profile_identity() {
        let fixture = Fixture::new();
        fixture.write("");
        let directory = fixture.base.join("data/profiles/alice-example.org");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("vault.json"), b"reserved account vault").unwrap();
        let accounts = fixture.accounts();
        assert_eq!(
            accounts.profile_name("", "@alice:example.org", "").unwrap(),
            "alice-example.org-2"
        );
        assert!(
            accounts
                .draft_settings("alice-example.org", "@bob:example.org", "")
                .is_err()
        );
    }

    #[test]
    fn automatic_names_skip_reserved_profiles_and_removed_profiles_with_data() {
        let fixture = Fixture::new();
        fixture.write("");
        fs::create_dir_all(fixture.base.join("data/profiles/alice-example.org/sqlite")).unwrap();
        let accounts = fixture.accounts();
        let profile = accounts.profile_name("", "@alice:example.org", "").unwrap();
        assert_eq!(profile, "alice-example.org-2");
        assert!(
            accounts
                .draft_settings("alice-example.org", "@alice:example.org", "")
                .is_err()
        );
        let first = accounts.draft_settings(&profile, "@alice:example.org", "").unwrap();
        assert_ne!(
            first.profile_name,
            accounts.profile_name("", "@alice:example.org", "").unwrap()
        );
    }

    #[test]
    fn account_settings_keep_profile_paths_and_option_merges() {
        let fixture = Fixture::new();
        fixture.write("[settings]\nlog_level = 'error'\n[profiles.work]\nuser_id = '@alice:example.org'\n[profiles.work.settings]\nlog_level = 'warn'\n");
        let native = fixture.accounts().settings("work").unwrap();
        assert!(native.sqlite_dir.ends_with("profiles/work/sqlite"));
        assert!(native.sqlite_cache_dir.ends_with("profiles/work/sqlite"));
        assert_ne!(native.sqlite_dir, native.sqlite_cache_dir);
        assert!(native.session_json.ends_with("profiles/work/session.json"));
        assert_eq!(native.tunables.log_level, "warn");
    }

    #[test]
    fn concurrent_user_edits_are_retained_and_saved_metadata_is_private() {
        let fixture = Fixture::new();
        fixture.write("");
        let mut accounts = fixture.accounts();
        accounts.draft_settings("work", "@alice:example.org", "").unwrap();
        let mut source = fs::read_to_string(fixture.path()).unwrap();
        source.push_str("\n# Added while sign-in was in progress\n");
        fs::write(fixture.path(), source).unwrap();
        accounts.save("work", "@alice:example.org", "").unwrap();
        assert!(
            fs::read_to_string(fixture.path())
                .unwrap()
                .contains("# Added while sign-in was in progress")
        );
        assert!(
            fs::read_dir(fixture.base.join("ode"))
                .unwrap()
                .all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn inline_profile_tables_and_existing_identity_comments_survive_account_updates() {
        let fixture = Fixture::new();
        fixture.write("default_profile = 'first' # Preferred account\nprofiles = { first = { user_id = '@alice:example.org' } } # Inline configuration\n");
        let mut accounts = fixture.accounts();
        accounts.save("second", "@bob:example.net", "").unwrap();
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("# Preferred account"));
        assert!(output.contains("# Inline configuration"));
        assert_eq!(fixture.accounts().entries.len(), 2);

        fixture.write("[profiles.first]\nuser_id = '@alice:example.org' # Keep identity note\nurl = 'https://matrix.example.org' # Keep server note\n");
        let mut accounts = fixture.accounts();
        accounts
            .save("first", "@alice:example.org", "https://matrix.example.org")
            .unwrap();
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("user_id = '@alice:example.org' # Keep identity note"));
        assert!(output.contains("url = 'https://matrix.example.org' # Keep server note"));
    }
    #[test]
    fn removing_root_metadata_preserves_comments_other_accounts_and_encryption_data() {
        let fixture = Fixture::new();
        fixture.write("# Keep this note\ndefault_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.net'\n[opentui]\ncustom_option = 'keep'\n");
        let mut accounts = fixture.accounts();
        let settings = accounts.settings("first").unwrap();
        fs::create_dir_all(&settings.sqlite_dir).unwrap();
        fs::write(settings.sqlite_dir.join("crypto-marker"), b"preserved").unwrap();
        fs::create_dir_all(settings.device_json.parent().unwrap()).unwrap();
        fs::write(&settings.device_json, b"preserved-device").unwrap();
        accounts.remove("first").unwrap();
        assert_eq!(accounts.entries.len(), 1);
        assert_eq!(accounts.selected.as_deref(), Some("second"));
        assert_eq!(fs::read(settings.sqlite_dir.join("crypto-marker")).unwrap(), b"preserved");
        assert_eq!(fs::read(&settings.device_json).unwrap(), b"preserved-device");
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("# Keep this note"));
        assert!(output.contains("custom_option = 'keep'"));
        assert!(!output.contains("[profiles.first]"));
        assert_eq!(fixture.accounts().entries[0].name, "second");
    }

    #[test]
    fn removing_included_account_uses_native_tombstone_and_preserves_include_source() {
        let fixture = Fixture::new();
        let included = "# Shared configuration\n[profiles.team]\nuser_id = '@alice:example.org'\n[profiles.team.settings]\nlog_level = 'warn'\n";
        fs::write(fixture.base.join("ode/team.toml"), included).unwrap();
        fixture.write("include = ['team.toml'] # Keep include\ndefault_profile = 'team'\n[profiles.personal]\nuser_id = '@bob:example.net'\n");
        let mut accounts = fixture.accounts();
        assert_eq!(accounts.entries.len(), 2);
        accounts.remove("team").unwrap();
        assert_eq!(fs::read_to_string(fixture.base.join("ode/team.toml")).unwrap(), included);
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("include = ['team.toml'] # Keep include"));
        assert!(output.contains("removed_profiles"));
        assert_eq!(fixture.accounts().entries.len(), 1);
        assert!(fixture.accounts().settings("team").is_err());
        assert_eq!(fixture.accounts().selected.as_deref(), Some("personal"));
    }

    #[test]
    fn removing_last_json_account_preserves_unknown_fields_and_clears_default() {
        let fixture = Fixture::new();
        let path = fixture.base.join("ode/config.json");
        fs::write(&path, r#"{"default_profile":"first","profiles":{"first":{"user_id":"@alice:example.org"}},"opentui":{"custom":42},"future":{"keep":true}}"#).unwrap();
        let mut accounts = fixture.accounts();
        accounts.remove("first").unwrap();
        let output: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert!(output.get("default_profile").is_none());
        assert_eq!(output["opentui"]["custom"], 42);
        assert_eq!(output["future"]["keep"], true);
        assert!(fixture.accounts().entries.is_empty());
        assert!(fixture.accounts().selected.is_none());
    }
}
