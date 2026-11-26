//! Account discovery and metadata persistence for native sign-in.
//!
//! Discovery is read-only. Successful authentication records last-used state and only writes
//! configuration for a new public account identity; passwords and tokens do not belong here.
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use matrix_sdk::ruma::OwnedUserId;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::cli::Ode;
use crate::config::{ApplicationSettings, ConfigLocation, OdeConfig, validate_profile_name};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub user_id: String,
    pub homeserver: String,
}

/// Public UI state, independent of configured defaults and encrypted credentials.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AccountState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used: Option<String>,
    #[serde(default)]
    removed_profiles: BTreeSet<String>,
}

impl AccountState {
    fn read(location: &ConfigLocation) -> Result<Self, String> {
        let path = location.state_path();
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            },
            Err(error) => {
                return Err(format!("Could not read account state {}: {error}", path.display()));
            },
        };
        let state: Self = serde_json::from_str(&source)
            .map_err(|error| format!("Could not read account state {}: {error}", path.display()))?;
        for name in state.last_used.iter().chain(state.removed_profiles.iter()) {
            check_profile(name)
                .map_err(|error| format!("Invalid account state {}: {error}", path.display()))?;
        }
        Ok(state)
    }

    fn write(&self, location: &ConfigLocation) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        atomic_write(&location.state_path(), &bytes)
    }

    fn apply(&self, config: &mut OdeConfig) {
        for name in &self.removed_profiles {
            config.profiles.remove(name);
        }
        // Explicit account removal also masks a default inherited from an untouched include.
        if config
            .default_profile
            .as_ref()
            .is_some_and(|name| self.removed_profiles.contains(name))
        {
            config.default_profile = None;
        }
    }
}

/// Serialize ode's account metadata/state edits across accounts and processes.
/// The lock is only created for an actual save or removal, never for discovery.
fn edit_lock(location: &ConfigLocation) -> Result<fs::File, String> {
    let path = location.state_path().with_extension("lock");
    let parent = path.parent().ok_or("Account state path has no parent directory.")?;
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory
        .create(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|error| {
        format!("Could not open account state lock {}: {error}", path.display())
    })?;
    file.lock()
        .map_err(|error| format!("Could not lock account state {}: {error}", path.display()))?;
    Ok(file)
}

type Identity = (OwnedUserId, Option<Url>);

#[derive(Clone)]
pub struct Accounts {
    pub entries: Vec<Account>,
    pub selected: Option<String>,
    location: ConfigLocation,
    config: OdeConfig,
    // Retain raw identities for idempotent cleanup of a profile hidden by removal state.
    configured_identities: HashMap<String, Identity>,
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
        let mut config = location.load()?.config;
        let state = AccountState::read(&location)?;
        let configured_identities = config
            .profiles
            .iter()
            .filter_map(|(name, entry)| {
                Some((name.clone(), (entry.user_id.clone()?, entry.url.clone())))
            })
            .collect();
        state.apply(&mut config);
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
        let exists = |name: &str| entries.iter().any(|entry| entry.name == name);
        if let Some(requested) = requested &&
            !exists(requested)
        {
            return Err(format!(
                "No configured account named {requested:?}. Open sign-in without -P to add it."
            ));
        }
        if let Some(default) = &config.default_profile &&
            !exists(default)
        {
            return Err(format!(
                "Configured default_profile {default:?} does not name an available account."
            ));
        }
        let selected = requested
            .map(str::to_owned)
            .or(config.default_profile.clone())
            .or(state.last_used.filter(|name| exists(name)));
        Ok(Self {
            entries,
            selected,
            location,
            config,
            configured_identities,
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
        self.remove_with_writer(profile, write_config)
    }

    fn remove_with_writer(
        &mut self,
        profile: &str,
        write: impl FnOnce(&Path, Option<&str>, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        check_profile(profile)?;
        let _lock = edit_lock(&self.location)?;
        let latest = self.location.load()?.config;
        let mut state = AccountState::read(&self.location)?;
        let expected = self.configured_identities.get(profile);
        let current = latest
            .profiles
            .get(profile)
            .and_then(|entry| Some((entry.user_id.clone()?, entry.url.clone())));
        if state.removed_profiles.contains(profile) &&
            (expected.is_none() || current.as_ref() != expected)
        {
            // Cleanup may already have removed the overriding entry before its caller stopped.
            // The inherited/replaced identity is masked; never delete it as a retry side effect.
            let drafts = self.drafts.clone();
            *self = Self::at(self.location.clone(), None)?;
            self.drafts = drafts;
            return Ok(());
        }
        if expected.is_none() || current.as_ref() != expected {
            return Err("This account changed while removal was in progress. Reopen accounts and try again.".into());
        }
        // Persist the logical removal before optional config cleanup: an interruption must not
        // expose a same-name profile inherited from an include or lower-priority config file.
        state.removed_profiles.insert(profile.to_owned());
        if state.last_used.as_deref() == Some(profile) {
            state.last_used = None;
        }
        state.write(&self.location)?;
        let path = self.location.write_path();
        let source = read_config_snapshot(&path)?;
        if let Some(source) = source.as_deref() {
            let writable: OdeConfig =
                if path.extension().is_some_and(|extension| extension == "json") {
                    serde_json::from_str(source)
                        .map_err(|error| format!("Could not read {}: {error}", path.display()))?
                } else {
                    toml::from_str(source)
                        .map_err(|error| format!("Could not read {}: {error}", path.display()))?
                };
            let expected = expected.expect("validated identity");
            if let Some(entry) = writable.profiles.get(profile) &&
                (entry.user_id.as_ref().is_some_and(|user| user != &expected.0) ||
                    entry.url.as_ref().is_some_and(|url| Some(url) != expected.1.as_ref()))
            {
                return Err("This account changed while removal was in progress. Reopen accounts and try again.".into());
            }
        }
        let output = if path.extension().is_some_and(|extension| extension == "json") {
            remove_json(source.as_deref().unwrap_or_default(), profile)?
        } else {
            remove_toml(source.as_deref().unwrap_or_default(), profile)?
        };
        if output != source.as_deref().unwrap_or_default() {
            write(&path, source.as_deref(), &output)?;
        }
        let drafts = self.drafts.clone();
        drafts.borrow_mut().remove(profile);
        *self = Self::at(self.location.clone(), None)?;
        self.drafts = drafts;
        Ok(())
    }

    /// Persist metadata only after the Matrix worker reports an authenticated connection.
    pub fn save(&mut self, profile: &str, user_id: &str, homeserver: &str) -> Result<(), String> {
        self.save_with_writer(profile, user_id, homeserver, write_config)
    }

    fn save_with_writer(
        &mut self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
        write: impl FnOnce(&Path, Option<&str>, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let identity = parse_identity(user_id, homeserver)?;
        let profile = self.profile_name(profile, user_id, homeserver)?;
        self.check_identity(&profile, &identity)?;
        let _lock = edit_lock(&self.location)?;
        // Reload before editing so changes made by the user while signing in are preserved.
        let latest = self.location.load()?.config;
        let mut state = AccountState::read(&self.location)?;
        if let Some(existing) = latest.profiles.get(&profile) &&
            (existing.user_id.as_ref() != Some(&identity.0) || existing.url != identity.1)
        {
            return Err(format!(
                "Profile {profile:?} changed while signing in. Choose a new profile name."
            ));
        }
        // An existing identity needs no config write, including profiles supplied by includes.
        // Restoring or switching only updates remembered state, never the configured default.
        if !latest.profiles.contains_key(&profile) {
            let path = self.location.write_path();
            let source = read_config_snapshot(&path)?;
            let output = if path.extension().is_some_and(|extension| extension == "json") {
                update_json(source.as_deref().unwrap_or_default(), &profile, &identity)?
            } else {
                update_toml(source.as_deref().unwrap_or_default(), &profile, &identity)?
            };
            write(&path, source.as_deref(), &output)?;
        }
        let verified = self.location.load()?.config;
        verify_saved_identity(&verified, &profile, &identity)?;
        state.last_used = Some(profile.clone());
        state.removed_profiles.remove(&profile);
        state.write(&self.location)?;
        let drafts = self.drafts.clone();
        let reloaded = Self::at(self.location.clone(), Some(&profile))?;
        verify_saved_identity(&reloaded.config, &profile, &identity)?;
        *self = reloaded;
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

fn identity_changed(profile: &str) -> String {
    format!("Profile {profile:?} changed while signing in. Choose a new profile name.")
}

fn verify_saved_identity(
    config: &OdeConfig,
    profile: &str,
    identity: &Identity,
) -> Result<(), String> {
    match config.profiles.get(profile) {
        Some(entry) if entry.user_id.as_ref() == Some(&identity.0) && entry.url == identity.1 => {
            Ok(())
        },
        _ => Err(identity_changed(profile)),
    }
}

fn validate_source_identity(
    config: &OdeConfig,
    profile: &str,
    identity: &Identity,
) -> Result<(), String> {
    if let Some(entry) = config.profiles.get(profile) &&
        (entry.user_id.as_ref().is_some_and(|user| user != &identity.0) ||
            entry.url.as_ref().is_some_and(|url| Some(url) != identity.1.as_ref()) ||
            (entry.user_id.is_some() && entry.url != identity.1))
    {
        return Err(identity_changed(profile));
    }
    Ok(())
}

fn read_config_snapshot(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read {}: {error}", path.display())),
    }
}

fn write_config(path: &Path, source: Option<&str>, output: &str) -> Result<(), String> {
    atomic_write_checked(path, output.as_bytes(), Some(source.map(str::as_bytes)))
}

fn update_toml(source: &str, profile: &str, identity: &Identity) -> Result<String, String> {
    use toml_edit::{DocumentMut, InlineTable, Item, Table, value};
    let parsed: OdeConfig =
        toml::from_str(source).map_err(|error| format!("Could not update TOML: {error}"))?;
    validate_source_identity(&parsed, profile, identity)?;
    let mut document: DocumentMut =
        source.parse().map_err(|error| format!("Could not update TOML: {error}"))?;
    if document.get("profiles").is_none() {
        document["profiles"] = Item::Table(Table::new());
    }
    if !document["profiles"].is_table_like() {
        return Err("Configuration profiles must be a table.".into());
    }
    if document["profiles"].get(profile).is_none() {
        document["profiles"][profile] = if document["profiles"].is_inline_table() {
            Item::Value(toml_edit::Value::InlineTable(InlineTable::new()))
        } else {
            Item::Table(Table::new())
        };
    }
    if !document["profiles"][profile].is_table_like() {
        return Err(format!("Profile {profile:?} must be a table."));
    }
    if document["profiles"][profile].get("user_id").is_none() {
        document["profiles"][profile]["user_id"] = value(identity.0.as_str());
    }
    if let Some(url) = &identity.1 &&
        document["profiles"][profile].get("url").is_none()
    {
        document["profiles"][profile]["url"] = value(url.as_str());
    }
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
    let parsed: OdeConfig = serde_json::from_value(document.clone())
        .map_err(|error| format!("Could not update JSON: {error}"))?;
    validate_source_identity(&parsed, profile, identity)?;
    let root = document.as_object_mut().ok_or("Configuration must be a JSON object.")?;
    root.entry("profiles").or_insert_with(|| Value::Object(Map::new()));
    if !root["profiles"].is_object() {
        return Err("Configuration profiles must be an object.".into());
    }
    let profiles = root.get_mut("profiles").and_then(Value::as_object_mut).unwrap();
    let entry = profiles
        .entry(profile)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| format!("Profile {profile:?} must be an object."))?;
    entry
        .entry("user_id")
        .or_insert_with(|| Value::String(identity.0.to_string()));
    if let Some(url) = &identity.1 {
        entry.entry("url").or_insert_with(|| Value::String(url.to_string()));
    }
    let _: OdeConfig =
        serde_json::from_value(document.clone()).map_err(|error| error.to_string())?;
    serde_json::to_string_pretty(&document)
        .map(|mut output| {
            output.push('\n');
            output
        })
        .map_err(|error| error.to_string())
}

fn remove_toml(source: &str, profile: &str) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item};
    let mut document: DocumentMut =
        source.parse().map_err(|error| format!("Could not update TOML: {error}"))?;
    let mut preserved_prefix = String::new();
    if let Some(table) = document
        .get("profiles")
        .and_then(|item| item.get(profile))
        .and_then(Item::as_table) &&
        let Some(prefix) = table.decor().prefix().and_then(|prefix| prefix.as_str())
    {
        preserved_prefix.push_str(prefix);
    }
    if let Some(profiles) = document.get_mut("profiles").and_then(Item::as_table_like_mut) {
        profiles.remove(profile);
    }
    if document.get("default_profile").and_then(Item::as_str) == Some(profile) {
        if let Some((key, _)) = document.as_table().get_key_value("default_profile") &&
            let Some(prefix) = key.leaf_decor().prefix().and_then(|prefix| prefix.as_str())
        {
            preserved_prefix.push_str(prefix);
        }
        document.remove("default_profile");
    }
    Ok(format!("{preserved_prefix}{document}"))
}

fn remove_json(source: &str, profile: &str) -> Result<String, String> {
    use serde_json::{Map, Value};
    if source.trim().is_empty() {
        return Ok(String::new());
    }
    let mut document: Value =
        serde_json::from_str(source).map_err(|error| format!("Could not update JSON: {error}"))?;
    let root = document.as_object_mut().ok_or("Configuration must be a JSON object.")?;
    if let Some(profiles) = root.get_mut("profiles").and_then(Value::as_object_mut) {
        profiles.remove(profile);
    }
    if root.get("default_profile").and_then(Value::as_str) == Some(profile) {
        root.remove("default_profile");
    }
    // Avoid reformatting a file that supplied neither this account nor its default.
    let before: Map<String, Value> =
        serde_json::from_str(source).map_err(|error| error.to_string())?;
    if *root == before {
        return Ok(source.to_owned());
    }
    serde_json::to_string_pretty(&document)
        .map(|mut output| {
            output.push('\n');
            output
        })
        .map_err(|error| error.to_string())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_write_checked(path, bytes, None)
}

fn atomic_write_checked(
    path: &Path,
    bytes: &[u8],
    expected: Option<Option<&[u8]>>,
) -> Result<(), String> {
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
        if let Some(expected) = expected {
            let current = match fs::read(path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            if current.as_deref() != expected {
                return Err(std::io::Error::other(
                    "Configuration changed while editing. Retry the account operation.",
                ));
            }
        }
        fs::rename(&temporary, path)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error: std::io::Error| format!("Could not save {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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
            ConfigLocation::from_bases(Some(self.base.join("ode")), None, None).unwrap()
        }
        fn path(&self) -> PathBuf {
            self.location().write_path()
        }
        fn directories(&self) -> String {
            format!(
                "[dirs]\ncache = {:?}\ndata = {:?}\ndownloads = {:?}\n",
                self.base.join("cache").to_str().unwrap(),
                self.base.join("data").to_str().unwrap(),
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
                ConfigLocation::from_bases(None, Some(xdg.clone()), Some(native.clone()))
                    .unwrap()
                    .with_state_path(self.base.join("state/account-state.json"));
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
        assert_eq!(location.write_path(), native);
    }

    #[test]
    fn config_layers_resolve_includes_relative_to_each_source() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        for path in [&xdg, &native] {
            fs::write(path, "include = [\"options.toml\"]\n").unwrap();
        }
        fs::write(xdg.with_file_name("options.toml"), "[settings]\nrequest_timeout = 19\n")
            .unwrap();
        fs::write(
            native.with_file_name("options.toml"),
            "[settings]\ntyping_notice_send = false\n",
        )
        .unwrap();
        let config = location.load().unwrap().config;
        let settings = config.settings.unwrap().values();
        assert!(!settings.typing_notice_send);
        assert_eq!(settings.request_timeout, 19);
    }

    #[test]
    fn restoring_inherited_account_leaves_every_config_layer_unchanged() {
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
        assert_eq!(saved, upper);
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
        assert!(
            fs::read_to_string(location.state_path())
                .unwrap()
                .contains("removed_profiles")
        );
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
        assert_eq!(&location.write_path(), expected);
        assert!(!xdg.exists() && !native.exists());
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert!(expected.exists());
        assert!(!untouched.exists());
        assert_eq!(&location.write_path(), expected);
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
        assert_eq!(location.write_path(), xdg);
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
        assert_eq!(location.write_path(), native);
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
        assert_eq!(location.paths(), vec![fixture.base.join("config.toml")]);
        assert!(Accounts::at(location, None).unwrap().entries.is_empty());
    }

    #[test]
    fn malformed_higher_layer_is_reported_without_falling_back_or_writing() {
        let fixture = Fixture::new();
        let (location, xdg, native) = fixture.layers();
        fs::write(&xdg, "[profiles.alice]\nuser_id = \"@alice:example.org\"\n").unwrap();
        fs::write(&native, "invalid = [").unwrap();
        let error = location.load().err().expect("invalid native file must fail");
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
        fs::write(&json, r#"{"settings":{"request_timeout":13}}"#).unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        assert_eq!(accounts.config.settings.clone().unwrap().values().request_timeout, 13);
        accounts.save("alice", "@alice:example.org", "").unwrap();
        assert_eq!(location.write_path(), json);
        assert!(!native.exists());
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(json).unwrap()).unwrap();
        assert_eq!(saved["settings"]["request_timeout"], 13);
        assert!(saved.get("profiles").is_none());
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
        assert_eq!(same.paths().len(), 1);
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
        assert_eq!(location.write_path().parent().unwrap(), fixture.base);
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
        let keyboard = "[keyboard]\nversion = 1 # Keep keyboard version\n[[keyboard.bind]]\ncontext = 'composer'\nkeys = ['ctrl+enter']\naction = 'composer.send'\n";
        fixture.write(&format!("# Personal configuration\ninclude = ['included.toml'] # Keep this include\n[settings]\nrequest_timeout = 23 # Keep this option\n[profiles.work]\nuser_id = '@alice:example.org'\n{keyboard}"));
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
        assert!(output.contains("request_timeout = 23 # Keep this option"));
        assert!(output.contains(keyboard));
        assert_eq!(fixture.location().load().unwrap().keyboard_layers.len(), 1);
        assert_eq!(fs::read_to_string(fixture.base.join("ode/included.toml")).unwrap(), included);
        let reloaded = fixture.accounts();
        assert_eq!(reloaded.entries.len(), 3);
        assert_eq!(reloaded.selected.as_deref(), Some("work"));
        assert_eq!(reloaded.settings("work").unwrap().user_id.as_str(), "@alice:example.org");
        assert!(!output.contains("password"));
        assert!(!output.contains("access_token"));
    }

    #[test]
    fn saved_account_switching_updates_state_without_changing_configured_default() {
        let fixture = Fixture::new();
        fixture.write("default_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let mut accounts = fixture.accounts();
        let before = fs::read_to_string(fixture.path()).unwrap();
        accounts.settings("second").unwrap();
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), before);
        assert_eq!(fixture.accounts().selected.as_deref(), Some("first"));
        accounts.save("second", "@bob:example.org", "").unwrap();
        let reloaded = fixture.accounts();
        assert_eq!(reloaded.selected.as_deref(), Some("first"));
        assert_eq!(
            AccountState::read(&fixture.location()).unwrap().last_used.as_deref(),
            Some("second")
        );
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), before);
        assert_eq!(reloaded.entries.len(), 2);
        assert!(reloaded.entries.iter().any(|entry| entry.name == "first"));
    }

    #[test]
    fn saving_json_keeps_includes_and_existing_profile_settings() {
        let fixture = Fixture::new();
        let source = serde_json::json!({
            "include": [], "profiles": {
                "first": {"user_id": "@alice:example.org", "settings": {"request_timeout": 17}}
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
        fixture.write("[settings]\nrequest_timeout = 31\n[profiles.work]\nuser_id = '@alice:example.org'\n[profiles.work.settings]\nrequest_timeout = 17\n");
        let native = fixture.accounts().settings("work").unwrap();
        assert!(native.sqlite_dir.ends_with("profiles/work/sqlite"));
        assert!(native.sqlite_cache_dir.ends_with("profiles/work/sqlite"));
        assert_ne!(native.sqlite_dir, native.sqlite_cache_dir);
        assert!(native.session_json.ends_with("profiles/work/session.json"));
        assert_eq!(native.tunables.request_timeout, 17);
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
        fixture.write("# Keep this note\ndefault_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.net'\n");
        let mut accounts = fixture.accounts();
        let settings = accounts.settings("first").unwrap();
        fs::create_dir_all(&settings.sqlite_dir).unwrap();
        fs::write(settings.sqlite_dir.join("crypto-marker"), b"preserved").unwrap();
        fs::create_dir_all(settings.device_json.parent().unwrap()).unwrap();
        fs::write(&settings.device_json, b"preserved-device").unwrap();
        accounts.remove("first").unwrap();
        assert_eq!(accounts.entries.len(), 1);
        assert!(accounts.selected.is_none());
        assert_eq!(fs::read(settings.sqlite_dir.join("crypto-marker")).unwrap(), b"preserved");
        assert_eq!(fs::read(&settings.device_json).unwrap(), b"preserved-device");
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("# Keep this note"));
        assert!(!output.contains("[profiles.first]"));
        assert_eq!(fixture.accounts().entries[0].name, "second");
    }

    #[test]
    fn removing_included_account_masks_in_state_and_preserves_include_source() {
        let fixture = Fixture::new();
        let included = "# Shared configuration\n[profiles.team]\nuser_id = '@alice:example.org'\n[profiles.team.settings]\nrequest_timeout = 17\n";
        fs::write(fixture.base.join("ode/team.toml"), included).unwrap();
        fixture.write("include = ['team.toml'] # Keep include\ndefault_profile = 'team'\n[profiles.personal]\nuser_id = '@bob:example.net'\n");
        let mut accounts = fixture.accounts();
        assert_eq!(accounts.entries.len(), 2);
        accounts.remove("team").unwrap();
        assert_eq!(fs::read_to_string(fixture.base.join("ode/team.toml")).unwrap(), included);
        let output = fs::read_to_string(fixture.path()).unwrap();
        assert!(output.contains("include = ['team.toml'] # Keep include"));
        assert!(!output.contains("removed_profiles"));
        assert!(
            AccountState::read(&fixture.location())
                .unwrap()
                .removed_profiles
                .contains("team")
        );
        assert_eq!(fixture.accounts().entries.len(), 1);
        assert!(fixture.accounts().settings("team").is_err());
        assert!(fixture.accounts().selected.is_none());
    }

    #[test]
    fn removing_last_json_account_preserves_settings_and_clears_default() {
        let fixture = Fixture::new();
        let path = fixture.base.join("ode/config.json");
        fs::write(&path, r#"{"default_profile":"first","profiles":{"first":{"user_id":"@alice:example.org"}},"settings":{"request_timeout":19}}"#).unwrap();
        let mut accounts = fixture.accounts();
        accounts.remove("first").unwrap();
        let output: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert!(output.get("default_profile").is_none());
        assert_eq!(output["settings"]["request_timeout"], 19);
        assert!(fixture.accounts().entries.is_empty());
        assert!(fixture.accounts().selected.is_none());
    }
    #[test]
    fn selection_precedence_is_explicit_then_configured_then_remembered_then_picker() {
        let fixture = Fixture::new();
        fixture.write("default_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let location = fixture.location();
        AccountState {
            last_used: Some("second".into()),
            ..AccountState::default()
        }
        .write(&location)
        .unwrap();
        assert_eq!(
            Accounts::at(location.clone(), Some("second")).unwrap().selected.as_deref(),
            Some("second")
        );
        assert_eq!(
            Accounts::at(location.clone(), None).unwrap().selected.as_deref(),
            Some("first")
        );
        fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        assert_eq!(
            Accounts::at(location.clone(), None).unwrap().selected.as_deref(),
            Some("second")
        );
        fs::remove_file(location.state_path()).unwrap();
        assert!(Accounts::at(location.clone(), None).unwrap().selected.is_none());
        fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n");
        assert!(
            Accounts::at(location, None).unwrap().selected.is_none(),
            "a single account still uses the picker without a preference"
        );
    }

    #[test]
    fn explicit_profile_override_and_restore_do_not_rewrite_default_or_profile_metadata() {
        let fixture = Fixture::new();
        fixture.write("# Stay on first at startup\ndefault_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let before = fs::read(fixture.path()).unwrap();
        let mut accounts = Accounts::at(fixture.location(), Some("second")).unwrap();
        assert_eq!(accounts.selected.as_deref(), Some("second"));
        for _ in 0..2 {
            accounts.save("second", "@bob:example.org", "").unwrap();
            assert_eq!(fs::read(fixture.path()).unwrap(), before);
        }
        assert_eq!(fixture.accounts().selected.as_deref(), Some("first"));
        assert_eq!(
            AccountState::read(&fixture.location()).unwrap().last_used.as_deref(),
            Some("second")
        );
    }

    #[test]
    fn missing_requested_and_configured_accounts_error_but_stale_state_uses_picker() {
        let fixture = Fixture::new();
        fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n");
        let location = fixture.location();
        assert!(
            Accounts::at(location.clone(), Some("missing"))
                .err()
                .unwrap()
                .contains("missing")
        );
        AccountState {
            last_used: Some("missing".into()),
            ..AccountState::default()
        }
        .write(&location)
        .unwrap();
        assert!(Accounts::at(location.clone(), None).unwrap().selected.is_none());
        fixture.write(
            "default_profile = 'missing'\n[profiles.first]\nuser_id = '@alice:example.org'\n",
        );
        assert!(Accounts::at(location, None).err().unwrap().contains("default_profile"));
    }

    #[test]
    fn missing_state_is_read_only_and_malformed_or_unknown_state_is_reported() {
        let fixture = Fixture::new();
        fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n");
        let location = fixture.location();
        assert!(!location.state_path().exists());
        assert!(Accounts::at(location.clone(), None).is_ok());
        assert!(!location.state_path().exists());
        assert!(!location.state_path().with_extension("lock").exists());
        let config = fs::read(fixture.path()).unwrap();
        for source in [
            "{",
            r#"{"last_used":false}"#,
            r#"{"unexpected":true}"#,
            r#"{"last_used":"../escape"}"#,
        ] {
            fs::write(location.state_path(), source).unwrap();
            let error = Accounts::at(location.clone(), None).err().unwrap();
            assert!(error.contains(location.state_path().to_str().unwrap()), "{error}");
            assert_eq!(fs::read_to_string(location.state_path()).unwrap(), source);
            assert_eq!(fs::read(fixture.path()).unwrap(), config);
        }
    }

    #[test]
    fn new_account_writes_public_identity_and_state_without_a_default() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts
            .save("first", "@alice:example.org", "https://matrix.example.org")
            .unwrap();
        let source = fs::read_to_string(fixture.path()).unwrap();
        assert!(source.contains("@alice:example.org"));
        assert!(!source.contains("default_profile"));
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(fixture.location().state_path()).unwrap()).unwrap();
        assert_eq!(state["last_used"], "first");
        assert_eq!(state.as_object().unwrap().len(), 2);
        assert_eq!(fixture.accounts().selected.as_deref(), Some("first"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(fixture.location().state_path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(
            fs::read_dir(fixture.base.join("ode"))
                .unwrap()
                .all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        );
    }

    #[test]
    fn removing_an_inherited_default_masks_it_without_rewriting_shared_source() {
        let fixture = Fixture::new();
        let included =
            "default_profile = 'team'\n[profiles.team]\nuser_id = '@alice:example.org'\n";
        fs::write(fixture.base.join("ode/team.toml"), included).unwrap();
        fixture
            .write("include = ['team.toml']\n[profiles.personal]\nuser_id = '@bob:example.org'\n");
        let before = fs::read(fixture.path()).unwrap();
        let mut accounts = fixture.accounts();
        assert_eq!(accounts.selected.as_deref(), Some("team"));
        accounts.remove("team").unwrap();
        assert!(accounts.selected.is_none());
        assert!(Accounts::at(fixture.location(), Some("team")).is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), before);
        assert_eq!(fs::read_to_string(fixture.base.join("ode/team.toml")).unwrap(), included);
        assert!(fixture.accounts().config.default_profile.is_none());
    }

    #[test]
    fn removing_another_account_preserves_default_and_remembered_selection() {
        let fixture = Fixture::new();
        fixture.write("default_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let mut accounts = fixture.accounts();
        accounts.save("first", "@alice:example.org", "").unwrap();
        accounts.remove("second").unwrap();
        assert_eq!(fixture.accounts().selected.as_deref(), Some("first"));
        assert_eq!(fixture.accounts().config.default_profile.as_deref(), Some("first"));
        let state = AccountState::read(&fixture.location()).unwrap();
        assert_eq!(state.last_used.as_deref(), Some("first"));
        assert!(state.removed_profiles.contains("second"));
    }

    #[test]
    fn explicit_config_scopes_do_not_share_account_state() {
        let first = Fixture::new();
        let second = Fixture::new();
        for fixture in [&first, &second] {
            fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n");
        }
        first.accounts().save("first", "@alice:example.org", "").unwrap();
        let path = second.path();
        let cli = Ode::parse_from(["ode", "--config", path.to_str().unwrap()]);
        let accounts = Accounts::load(&cli).unwrap();
        assert!(accounts.selected.is_none());
        assert_ne!(first.location().state_path(), second.location().state_path());
        assert!(!second.location().state_path().exists());
    }

    #[test]
    fn concurrent_account_removals_preserve_both_masks() {
        let fixture = Fixture::new();
        fixture.write("[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.org'\n");
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|profile| {
                let location = fixture.location();
                let start = start.clone();
                std::thread::spawn(move || {
                    let mut accounts = Accounts::at(location, None).unwrap();
                    start.wait();
                    accounts.remove(profile).unwrap();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let state = AccountState::read(&fixture.location()).unwrap();
        assert_eq!(state.removed_profiles, BTreeSet::from(["first".into(), "second".into()]));
        assert!(fixture.accounts().entries.is_empty());
    }
    #[test]
    fn failed_config_cleanup_keeps_removal_mask_and_retry_cannot_resurrect_inherited_identity() {
        let fixture = Fixture::new();
        let (location, lower, upper) = fixture.layers();
        fs::write(&lower, "[profiles.work]\nuser_id='@other:example.org'\n").unwrap();
        fs::write(
            &upper,
            "default_profile='work'\n[profiles.work]\nuser_id='@alice:example.org'\n",
        )
        .unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let original = fs::read(&upper).unwrap();
        let error = accounts
            .remove_with_writer("work", |_, _, _| Err("injected config cleanup failure".into()))
            .unwrap_err();
        assert!(error.contains("injected config cleanup failure"));
        assert_eq!(fs::read(&upper).unwrap(), original);
        let state = AccountState::read(&location).unwrap();
        assert!(state.removed_profiles.contains("work"));
        assert!(state.last_used.is_none());
        let mut restarted = Accounts::at(location.clone(), None).unwrap();
        assert!(
            restarted.entries.is_empty(),
            "the durable mask applies even before config cleanup"
        );
        restarted.remove("work").unwrap();
        restarted.remove("work").unwrap();
        assert!(!fs::read_to_string(&upper).unwrap().contains("@alice:example.org"));
        assert_eq!(
            location.load().unwrap().config.profiles["work"]
                .user_id
                .as_ref()
                .unwrap()
                .as_str(),
            "@other:example.org"
        );
        assert!(
            Accounts::at(location, None).unwrap().entries.is_empty(),
            "cleanup must not reveal the lower-layer account"
        );
    }

    #[test]
    fn metadata_updates_reject_foreign_identities_in_the_writable_snapshot() {
        let identity = parse_identity("@alice:example.org", "https://matrix.example.org").unwrap();
        for source in [
            "[profiles.work]\nuser_id='@other:example.org'\nurl='https://matrix.example.org'\n",
            "[profiles.work]\nuser_id='@alice:example.org'\nurl='https://elsewhere.example.org'\n",
            "[profiles.work]\nuser_id='@alice:example.org'\n",
        ] {
            assert!(
                update_toml(source, "work", &identity)
                    .unwrap_err()
                    .contains("changed while signing in")
            );
        }
        for source in [
            r#"{"profiles":{"work":{"user_id":"@other:example.org","url":"https://matrix.example.org"}}}"#,
            r#"{"profiles":{"work":{"user_id":"@alice:example.org","url":"https://elsewhere.example.org"}}}"#,
        ] {
            assert!(
                update_json(source, "work", &identity)
                    .unwrap_err()
                    .contains("changed while signing in")
            );
        }
    }

    #[test]
    fn save_detects_config_edits_before_replacement_without_overwriting_them() {
        let fixture = Fixture::new();
        fixture.write("");
        let mut accounts = fixture.accounts();
        let changed = format!(
            "# concurrent editor\n[profiles.work]\nuser_id='@other:example.org'\n{}",
            fixture.directories()
        );
        let error = accounts
            .save_with_writer("work", "@alice:example.org", "", |path, source, output| {
                fs::write(path, &changed).unwrap();
                write_config(path, source, output)
            })
            .unwrap_err();
        assert!(error.contains("Configuration changed while editing"), "{error}");
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), changed);
        assert!(!fixture.location().state_path().exists());
        assert!(
            fs::read_dir(fixture.base.join("ode"))
                .unwrap()
                .all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        );
    }

    #[test]
    fn save_verifies_resolved_identity_after_writing_and_before_remembering_it() {
        let fixture = Fixture::new();
        fixture.write("");
        let mut accounts = fixture.accounts();
        let changed =
            format!("[profiles.work]\nuser_id='@other:example.org'\n{}", fixture.directories());
        let error = accounts
            .save_with_writer("work", "@alice:example.org", "", |path, source, output| {
                write_config(path, source, output)?;
                fs::write(path, &changed).unwrap();
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("changed while signing in"), "{error}");
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), changed);
        assert!(!fixture.location().state_path().exists());
        assert!(accounts.entries.is_empty());
    }
    #[test]
    fn removal_retry_after_cleanup_committed_does_not_delete_the_inherited_identity() {
        let fixture = Fixture::new();
        let (location, lower, upper) = fixture.layers();
        let inherited = "[profiles.work]\nuser_id='@other:example.org'\n";
        fs::write(&lower, inherited).unwrap();
        fs::write(&upper, "[profiles.work]\nuser_id='@alice:example.org'\n").unwrap();
        let mut accounts = Accounts::at(location.clone(), None).unwrap();
        let error = accounts
            .remove_with_writer("work", |path, source, output| {
                write_config(path, source, output)?;
                Err("interrupted after cleanup".into())
            })
            .unwrap_err();
        assert!(error.contains("interrupted after cleanup"));
        accounts.remove("work").unwrap();
        assert!(accounts.entries.is_empty());
        assert_eq!(fs::read_to_string(lower).unwrap(), inherited);
        assert!(AccountState::read(&location).unwrap().removed_profiles.contains("work"));
    }
}
