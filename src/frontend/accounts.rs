//! Account discovery and application-owned public metadata persistence.
//!
//! Configuration is read-only. Successful authentication updates the application
//! registry; session envelopes, keys and SDK stores retain their existing owners.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use matrix_sdk::ruma::OwnedUserId;
use url::Url;

use crate::account_registry::{AccountRegistry, Snapshot, StoredAccount};
use crate::cli::Ode;
use crate::config::{
    ApplicationSettings,
    ConfigLocation,
    Directories,
    OdeConfig,
    ProfileConfig,
    Tunables,
    validate_profile_name,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// Stable account alias, independent of the preference profile selection.
    pub name: String,
    pub user_id: String,
    pub homeserver: String,
}

type Identity = (OwnedUserId, Option<Url>);

/// Registry placement is process policy; each stored account retains its own original roots.
pub(crate) fn registry_path(config: &OdeConfig) -> Result<PathBuf, String> {
    Ok(config.global_directories()?.data.join("application.sqlite3"))
}

/// Bridge public account metadata into existing runtime settings without moving any stores.
/// The loader and `config check` deliberately do not call this function.
pub(crate) fn materialize_config(
    config: &mut OdeConfig,
    snapshot: &Snapshot,
) -> Result<(), String> {
    config.profiles.clear();
    config.default_profile = None;
    let globals = config.settings.get_or_insert_with(Tunables::default);
    if let Some(local) = snapshot.local_state.get("global") {
        apply_local(globals, local)?;
    }
    for account in snapshot.accounts.iter().filter(|account| !account.removed) {
        let identity = stored_identity(account)?;
        let mut settings = Tunables::default();
        if let Some(local) = snapshot.local_state.get(&format!("account:{}", account.storage_name))
        {
            apply_local(&mut settings, local)?;
        }
        config.profiles.insert(account.storage_name.clone(), ProfileConfig {
            user_id: Some(identity.0),
            url: identity.1,
            settings: Some(settings),
            dirs: Some(Directories {
                data: Some(path_text(&account.data_root)?.into()),
                cache: Some(path_text(&account.cache_root)?.into()),
                downloads: account
                    .downloads_root
                    .as_deref()
                    .map(path_text)
                    .transpose()?
                    .map(str::to_owned),
            }),
        });
    }
    Ok(())
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "Account storage paths must be valid UTF-8.".into())
}

fn apply_local(
    settings: &mut Tunables,
    local: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    if let Some(users) = local.get("users") {
        settings.users = Some(
            serde_json::from_str(users)
                .map_err(|_| "Stored user naming overrides are invalid.".to_owned())?,
        );
    }
    if let Some(rooms) = local.get("rooms") {
        settings.rooms = Some(
            serde_json::from_str(rooms)
                .map_err(|_| "Stored room naming overrides are invalid.".to_owned())?,
        );
    }
    if let Some(room) = local.get("last_room") {
        settings.default_room = Some(room.clone());
    }
    Ok(())
}

#[derive(Clone)]
pub struct Accounts {
    pub entries: Vec<Account>,
    pub selected: Option<String>,
    location: ConfigLocation,
    registry_path: PathBuf,
    config: OdeConfig,
    reserved: HashMap<String, StoredAccount>,
    drafts: Rc<RefCell<HashMap<String, Identity>>>,
}

pub fn load(cli: &Ode) -> Result<Accounts, String> {
    Accounts::load(cli)
}

impl Accounts {
    pub(super) fn for_notifications(location: &ConfigLocation) -> Result<Self, String> {
        Self::at(location.clone(), None)
    }
    pub(crate) fn notification_identity(
        &self,
        settings: &ApplicationSettings,
    ) -> Result<crate::desktop_notifications::AccountIdentity, String> {
        let account = self
            .reserved
            .get(&settings.profile_name)
            .filter(|account| {
                !account.removed &&
                    account.user_id == settings.user_id.as_str() &&
                    account.data_root == settings.dirs.data
            })
            .ok_or("The notification account is no longer available.")?;
        Ok(crate::desktop_notifications::AccountIdentity {
            registry: self.registry_path.clone(),
            account_id: account.id.clone(),
        })
    }

    pub(crate) fn notification_profile(
        &self,
        identity: &crate::desktop_notifications::AccountIdentity,
    ) -> Result<String, String> {
        if identity.registry != self.registry_path {
            return Err("This notification belongs to another account registry.".into());
        }
        self.reserved
            .values()
            .find(|account| !account.removed && account.id == identity.account_id)
            .map(|account| account.storage_name.clone())
            .ok_or_else(|| "The notification account is no longer available.".into())
    }

    pub fn load(cli: &Ode) -> Result<Self, String> {
        Self::at(ConfigLocation::from_cli(cli)?, cli.profile.as_deref())
    }

    fn at(location: ConfigLocation, requested: Option<&str>) -> Result<Self, String> {
        let mut config = location.load()?.config;
        let registry_path = registry_path(&config)?;
        let snapshot = AccountRegistry::read(&registry_path)?;
        materialize_config(&mut config, &snapshot)?;
        let entries: Vec<_> = snapshot
            .accounts
            .iter()
            .filter(|account| !account.removed)
            .map(|account| {
                Account {
                    name: account.storage_name.clone(),
                    user_id: account.user_id.clone(),
                    homeserver: account.homeserver.clone(),
                }
            })
            .collect();
        let exists = |name: &str| entries.iter().any(|entry| entry.name == name);
        if let Some(requested) = requested &&
            !exists(requested)
        {
            return Err(format!(
                "No saved account named {requested:?}. Open sign-in without -P to add it."
            ));
        }
        let selected = requested
            .map(str::to_owned)
            .or(snapshot.last_used.filter(|name| exists(name)));
        let reserved = snapshot
            .accounts
            .into_iter()
            .map(|account| (account.storage_name.clone(), account))
            .collect();
        Ok(Self {
            entries,
            selected,
            location,
            registry_path,
            config,
            reserved,
            drafts: Rc::new(RefCell::new(HashMap::new())),
        })
    }

    /// Validate identity fields without preparing directories, stores or a network request.
    pub fn validate_account(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<(), String> {
        let identity = self.supplied_identity(profile, user_id, homeserver)?;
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

    /// Resolve a blank alias once, then reuse it for draft settings and authenticated save.
    pub fn profile_name(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<String, String> {
        let identity = self.supplied_identity(profile, user_id, homeserver)?;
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
        for suffix in 1_u64.. {
            let candidate = if suffix == 1 {
                base.to_owned()
            } else {
                format!("{base}-{suffix}")
            };
            if !self.reserved.contains_key(&candidate) &&
                !self.drafts.borrow().contains_key(&candidate) &&
                !has_account_data(&self.build_settings(&candidate, &identity)?)
            {
                return Ok(candidate);
            }
        }
        Err("Could not allocate an account name.".into())
    }

    pub fn draft_settings(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<ApplicationSettings, String> {
        let identity = self.supplied_identity(profile, user_id, homeserver)?;
        let profile = self.profile_name(profile, user_id, homeserver)?;
        self.check_identity(&profile, &identity)?;
        let settings = self.build_settings(&profile, &identity)?;
        if !self.reserved.contains_key(&profile) &&
            !self.drafts.borrow().contains_key(&profile) &&
            has_account_data(&settings)
        {
            return Err(format!(
                "Account {profile:?} already has account data. Choose a new account name to keep its encryption keys separate."
            ));
        }
        self.drafts.borrow_mut().insert(profile, identity);
        Ok(settings)
    }

    /// Existing imported identities may use a remote HTTP endpoint. Trust only the
    /// exact reserved identity; this must not relax the policy for a new account,
    /// a changed server/user, or a blank/generated account alias.
    fn supplied_identity(
        &self,
        profile: &str,
        user_id: &str,
        homeserver: &str,
    ) -> Result<Identity, String> {
        match parse_identity(user_id, homeserver) {
            Ok(identity) => Ok(identity),
            Err(reason) => {
                let Some(account) = self.reserved.get(profile.trim()) else {
                    return Err(reason);
                };
                let trusted = stored_identity(account)?;
                let Ok(user) = user_id.trim().parse::<OwnedUserId>() else {
                    return Err(reason);
                };
                let server = homeserver.trim();
                let supplied = if server.is_empty() {
                    None
                } else {
                    let endpoint = if server.contains("://") {
                        server.to_owned()
                    } else {
                        format!("https://{server}")
                    };
                    let Ok(url) = Url::parse(&endpoint) else {
                        return Err(reason);
                    };
                    Some(url)
                };
                if trusted == (user, supplied) {
                    Ok(trusted)
                } else {
                    Err(reason)
                }
            },
        }
    }

    fn check_identity(&self, profile: &str, identity: &Identity) -> Result<(), String> {
        if let Some(existing) = self.reserved.get(profile) {
            let stored = stored_identity(existing)?;
            if &stored != identity {
                return Err(format!(
                    "Account {profile:?} belongs to another user or homeserver. Choose a new account name."
                ));
            }
        } else if self
            .drafts
            .borrow()
            .get(profile)
            .is_some_and(|existing| existing != identity)
        {
            return Err(format!(
                "Account {profile:?} was prepared for another account. Choose a new account name."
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
        if let Some(account) = self.reserved.get(profile) {
            entry.dirs = Some(Directories {
                data: Some(path_text(&account.data_root)?.into()),
                cache: Some(path_text(&account.cache_root)?.into()),
                downloads: account
                    .downloads_root
                    .as_deref()
                    .map(path_text)
                    .transpose()?
                    .map(str::to_owned),
            });
        }
        ApplicationSettings::from_config(config, profile).map_err(|error| error.to_string())
    }

    /// Remove registry metadata only after revoking the saved device session.
    pub fn remove(&mut self, profile: &str) -> Result<(), String> {
        check_profile(profile)?;
        let expected = self.reserved.get(profile).ok_or(
            "This account changed while removal was in progress. Reopen accounts and try again.",
        )?;
        AccountRegistry::open(&self.registry_path)?.remove(
            &expected.name,
            &expected.user_id,
            &expected.homeserver,
        )?;
        crate::desktop_notifications::service().invalidate_account(
            &crate::desktop_notifications::AccountIdentity {
                registry: self.registry_path.clone(),
                account_id: expected.id.clone(),
            },
        );
        let drafts = self.drafts.clone();
        drafts.borrow_mut().remove(profile);
        *self = Self::at(self.location.clone(), None)?;
        self.drafts = drafts;
        Ok(())
    }

    /// Persist public identity only after authentication; never edit user configuration.
    pub fn save(&mut self, profile: &str, user_id: &str, homeserver: &str) -> Result<(), String> {
        let identity = self.supplied_identity(profile, user_id, homeserver)?;
        let profile = self.profile_name(profile, user_id, homeserver)?;
        self.check_identity(&profile, &identity)?;
        let settings = self.build_settings(&profile, &identity)?;
        let mut account = StoredAccount::from_settings(&profile, &settings);
        if let Some(existing) = self.reserved.get(&profile) {
            account.id = existing.id.clone();
            account.name = existing.name.clone();
            account.nickname = existing.nickname.clone();
        }
        AccountRegistry::open(&self.registry_path)?.save(account)?;
        let drafts = self.drafts.clone();
        *self = Self::at(self.location.clone(), Some(&profile))?;
        self.drafts = drafts;
        Ok(())
    }
}

// Existing account metadata already passed registry validation. Preserve a valid legacy
// HTTP endpoint rather than applying the stricter new-signin loopback rule on restore.
fn stored_identity(account: &StoredAccount) -> Result<Identity, String> {
    account.validate()?;
    let user = account
        .user_id
        .parse()
        .map_err(|_| "Stored account identity is invalid.".to_owned())?;
    let server = if account.homeserver.is_empty() {
        None
    } else {
        Some(
            Url::parse(&account.homeserver)
                .map_err(|_| "Stored account homeserver is invalid.".to_owned())?,
        )
    };
    Ok((user, server))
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;

    use super::*;

    struct Fixture {
        root: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("config")).unwrap();
            let source = format!(
                "return {{ storage = {{ data_directory = {:?}, cache_directory = {:?}, downloads_directory = {:?} }} }}\n",
                root.path().join("data").to_str().unwrap(),
                root.path().join("cache").to_str().unwrap(),
                root.path().join("downloads").to_str().unwrap(),
            );
            fs::write(root.path().join("config/config.lua"), source).unwrap();
            Self { root }
        }

        fn location(&self) -> ConfigLocation {
            ConfigLocation::from_bases(Some(self.root.path().join("config")), None, None).unwrap()
        }

        fn accounts(&self) -> Accounts {
            Accounts::at(self.location(), None).unwrap()
        }

        fn registry(&self) -> PathBuf {
            self.root.path().join("data/application.sqlite3")
        }

        fn original(&self) -> Vec<u8> {
            fs::read(self.root.path().join("config/config.lua")).unwrap()
        }
    }

    #[test]
    fn notification_identity_uses_registry_id_and_rejects_removed_or_different_registry() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let settings = accounts.settings("work").unwrap();
        let identity = accounts.notification_identity(&settings).unwrap();
        assert_eq!(accounts.notification_profile(&identity).unwrap(), "work");
        let mut wrong_registry = identity.clone();
        wrong_registry.registry = fixture.root.path().join("other/application.sqlite3");
        assert!(accounts.notification_profile(&wrong_registry).is_err());
        let mut wrong_settings = settings.clone();
        wrong_settings.user_id = "@other:example.org".try_into().unwrap();
        assert!(accounts.notification_identity(&wrong_settings).is_err());
        let mut registry = AccountRegistry::open(&fixture.registry()).unwrap();
        registry.rename("work", "Renamed account").unwrap();
        let accounts = fixture.accounts();
        assert_eq!(accounts.notification_identity(&settings).unwrap(), identity);
        assert_eq!(accounts.notification_profile(&identity).unwrap(), "work");
        drop(registry);
        let mut accounts = fixture.accounts();
        accounts.remove("work").unwrap();
        assert!(accounts.notification_profile(&identity).is_err());
        assert!(accounts.notification_identity(&settings).is_err());
    }

    #[test]
    fn discovery_and_validation_do_not_write_registry_config_or_account_data() {
        let fixture = Fixture::new();
        let before = fixture.original();
        let accounts = fixture.accounts();
        assert!(accounts.entries.is_empty());
        assert!(accounts.selected.is_none());
        assert!(!fixture.registry().exists());
        assert!(!fixture.root.path().join("data").exists());
        for (user, server) in [
            ("alice", ""),
            ("@alice:example.org", "ftp://example.org"),
            ("@alice:example.org", "https://alice:secret@example.org"),
            ("@alice:example.org", "http://remote.example.org"),
        ] {
            assert!(accounts.validate_account("work", user, server).is_err());
        }
        assert!(!fixture.root.path().join("data").exists());
        assert_eq!(fixture.original(), before);
    }

    #[test]
    fn saving_and_switching_accounts_update_database_without_touching_lua() {
        let fixture = Fixture::new();
        let original = fixture.original();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "https://example.org").unwrap();
        accounts.save("personal", "@bob:example.org", "").unwrap();
        assert_eq!(accounts.selected.as_deref(), Some("personal"));
        assert_eq!(accounts.entries.len(), 2);
        accounts.save("work", "@alice:example.org", "https://example.org").unwrap();
        assert_eq!(fixture.accounts().selected.as_deref(), Some("work"));
        assert_eq!(fixture.original(), original);
        let snapshot = AccountRegistry::read(&fixture.registry()).unwrap();
        assert_eq!(snapshot.accounts.len(), 2);
        assert_eq!(snapshot.last_used.as_deref(), Some("work"));
    }

    #[test]
    fn explicit_account_selection_does_not_change_remembered_selection() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        accounts.save("personal", "@bob:example.org", "").unwrap();
        let explicit = Accounts::at(fixture.location(), Some("work")).unwrap();
        assert_eq!(explicit.selected.as_deref(), Some("work"));
        assert_eq!(fixture.accounts().selected.as_deref(), Some("personal"));
        assert!(Accounts::at(fixture.location(), Some("missing")).is_err());
    }

    #[test]
    fn removing_metadata_preserves_config_stores_and_other_accounts() {
        let fixture = Fixture::new();
        let original = fixture.original();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let settings = accounts.settings("work").unwrap();
        fs::create_dir_all(&settings.sqlite_dir).unwrap();
        fs::write(settings.sqlite_dir.join("crypto-marker"), b"preserved encrypted fixture")
            .unwrap();
        accounts.save("personal", "@bob:example.org", "").unwrap();
        accounts.remove("work").unwrap();
        assert_eq!(accounts.entries.len(), 1);
        assert_eq!(accounts.selected.as_deref(), Some("personal"));
        assert_eq!(
            fs::read(settings.sqlite_dir.join("crypto-marker")).unwrap(),
            b"preserved encrypted fixture"
        );
        assert_eq!(fixture.original(), original);
        accounts.remove("work").unwrap(); // Revocation/metadata cleanup retries are idempotent.
        assert_eq!(accounts.entries.len(), 1);
    }

    #[test]
    fn reserved_identity_cannot_be_reused_after_removal_even_without_saved_session() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "https://example.org").unwrap();
        accounts.remove("work").unwrap();
        assert!(
            accounts
                .draft_settings("work", "@bob:example.org", "https://example.org")
                .is_err()
        );
        assert!(
            accounts
                .draft_settings("work", "@alice:example.org", "https://elsewhere.example.org")
                .is_err()
        );
        accounts.save("work", "@alice:example.org", "https://example.org").unwrap();
        assert_eq!(accounts.entries.len(), 1);
    }

    #[test]
    fn failed_signin_can_retry_its_own_store_but_not_change_identity() {
        let fixture = Fixture::new();
        let accounts = fixture.accounts();
        let first = accounts.draft_settings("work", "@alice:example.org", "").unwrap();
        fs::create_dir_all(&first.sqlite_dir).unwrap();
        let retry = accounts.draft_settings("work", "@alice:example.org", "").unwrap();
        assert_eq!(first.sqlite_dir, retry.sqlite_dir);
        assert!(accounts.draft_settings("work", "@bob:example.org", "").is_err());
        assert!(
            accounts
                .draft_settings("work", "@alice:example.org", "https://other.example.org")
                .is_err()
        );
    }

    #[test]
    fn unregistered_vault_and_data_reserve_generated_names() {
        let fixture = Fixture::new();
        let accounts = fixture.accounts();
        let reserved = accounts
            .build_settings("alice-example.org", &parse_identity("@alice:example.org", "").unwrap())
            .unwrap();
        let directory = reserved.session_json.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join("vault.json"), b"reserved fixture metadata").unwrap();
        assert_eq!(
            accounts.profile_name("", "@alice:example.org", "").unwrap(),
            "alice-example.org-2"
        );
        assert!(
            accounts
                .draft_settings("alice-example.org", "@alice:example.org", "")
                .is_err()
        );
    }

    #[test]
    fn imported_storage_roots_and_vault_binding_survive_global_root_changes() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let before = accounts.settings("work").unwrap();
        let registry = AccountRegistry::read(&fixture.registry()).unwrap();
        let mut config = fixture.location().load().unwrap().config;
        config.dirs.as_mut().unwrap().data =
            Some(fixture.root.path().join("new-data").to_str().unwrap().into());
        config.dirs.as_mut().unwrap().cache =
            Some(fixture.root.path().join("new-cache").to_str().unwrap().into());
        materialize_config(&mut config, &registry).unwrap();
        let after = ApplicationSettings::from_config(config, "work").unwrap();
        assert_eq!(before.session_json, after.session_json);
        assert_eq!(before.sqlite_dir, after.sqlite_dir);
        assert_eq!(before.sqlite_cache_dir, after.sqlite_cache_dir);
        assert_eq!(
            before.secret_context().unwrap().directory,
            after.secret_context().unwrap().directory
        );
        assert_eq!(before.profile_name, after.profile_name);
    }

    #[test]
    fn nickname_changes_leave_storage_alias_and_vault_identity_unchanged() {
        let fixture = Fixture::new();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let before = accounts.settings("work").unwrap();
        AccountRegistry::open(&fixture.registry())
            .unwrap()
            .rename("work", "New display name")
            .unwrap();
        let after = fixture.accounts().settings("work").unwrap();
        assert_eq!(before.session_json, after.session_json);
        assert_eq!(before.profile_name, after.profile_name);
        assert_eq!(fixture.accounts().entries[0].name, "work");
    }

    #[test]
    fn imported_local_names_and_last_room_are_materialized_as_data() {
        let fixture = Fixture::new();
        let original = fixture.original();
        let mut accounts = fixture.accounts();
        accounts.save("work", "@alice:example.org", "").unwrap();
        let mut registry = AccountRegistry::open(&fixture.registry()).unwrap();
        registry
            .set_local("global", "users", Some("{\"@alex:example.org\":{\"name\":\"Alex\"}}"))
            .unwrap();
        registry
            .set_local("account:work", "rooms", Some("{\"#team:example.org\":{\"name\":\"Team\"}}"))
            .unwrap();
        registry
            .set_local("account:work", "last_room", Some("#team:example.org"))
            .unwrap();
        let settings = fixture.accounts().settings("work").unwrap();
        assert_eq!(
            settings.tunables.users[&OwnedUserId::try_from("@alex:example.org").unwrap()]
                .name
                .as_deref(),
            Some("Alex")
        );
        assert_eq!(settings.tunables.default_room.as_deref(), Some("#team:example.org"));
        assert_eq!(fixture.original(), original);
    }

    #[test]
    fn concurrent_account_removals_preserve_both_reservations() {
        let fixture = Fixture::new();
        let mut original = fixture.accounts();
        original.save("work", "@alice:example.org", "").unwrap();
        original.save("personal", "@bob:example.org", "").unwrap();
        let mut first = fixture.accounts();
        let mut second = fixture.accounts();
        first.remove("work").unwrap();
        second.remove("personal").unwrap();
        assert!(fixture.accounts().entries.is_empty());
        let snapshot = AccountRegistry::read(&fixture.registry()).unwrap();
        assert!(snapshot.accounts.iter().all(|account| account.removed));
    }

    #[test]
    fn stale_save_cannot_overwrite_a_foreign_identity_or_its_paths() {
        let fixture = Fixture::new();
        let mut stale = fixture.accounts();
        stale.draft_settings("work", "@alice:example.org", "").unwrap();
        let mut current = fixture.accounts();
        current.save("work", "@bob:example.org", "").unwrap();
        assert!(stale.save("work", "@alice:example.org", "").is_err());
        assert_eq!(fixture.accounts().entries[0].user_id, "@bob:example.org");
    }

    #[test]
    fn import_honors_removal_masks_without_editing_legacy_sources() {
        let fixture = Fixture::new();
        let accounts = fixture.accounts();
        let alice = accounts
            .build_settings("work", &parse_identity("@alice:example.org", "").unwrap())
            .unwrap();
        let bob = accounts
            .build_settings("personal", &parse_identity("@bob:example.org", "").unwrap())
            .unwrap();
        let mut registry = AccountRegistry::open(&fixture.registry()).unwrap();
        registry
            .import_with_state(
                &[
                    StoredAccount::from_settings("work", &alice),
                    StoredAccount::from_settings("personal", &bob),
                ],
                Some("work"),
                &BTreeSet::from(["work".into()]),
                &BTreeMap::new(),
                "fixture-import",
            )
            .unwrap();
        let imported = fixture.accounts();
        assert_eq!(imported.entries.len(), 1);
        assert_eq!(imported.entries[0].name, "personal");
        assert!(imported.selected.is_none());
    }

    #[test]
    fn valid_homeservers_allow_delegation_subpaths_and_loopback_http() {
        for server in [
            "matrix.example.org",
            "https://matrix.example.org/delegated/",
            "http://localhost:1234",
            "http://127.0.0.1:1234",
            "http://[::1]:1234",
        ] {
            assert!(parse_identity("@alice:example.org", server).is_ok());
        }
        assert!(
            parse_identity("@alice:example.org", "https://example.org/?auth=private-canary")
                .is_err()
        );
        let error =
            parse_identity("@alice:example.org", "https://private-canary@example.org").unwrap_err();
        assert!(!error.contains("private-canary"));
    }

    #[test]
    fn restored_legacy_http_account_can_validate_and_save_only_its_exact_reserved_identity() {
        let fixture = Fixture::new();
        let original = fixture.original();
        let identity = (
            "@alice:example.org".parse().unwrap(),
            Some(Url::parse("http://legacy.example.org/delegated/").unwrap()),
        );
        let settings = fixture.accounts().build_settings("work", &identity).unwrap();
        let saved = AccountRegistry::open(&fixture.registry())
            .unwrap()
            .save(StoredAccount::from_settings("work", &settings))
            .unwrap();
        let mut accounts = fixture.accounts();
        let server = "http://legacy.example.org/delegated/";
        accounts.validate_account("work", "@alice:example.org", server).unwrap();
        let restored = accounts.draft_settings("work", "@alice:example.org", server).unwrap();
        accounts.save("work", "@alice:example.org", server).unwrap();
        assert_eq!(restored.session_json, settings.session_json);
        assert_eq!(AccountRegistry::read(&fixture.registry()).unwrap().accounts[0].id, saved.id);
        for (name, user, endpoint) in [
            ("new", "@alice:example.org", server),
            ("", "@alice:example.org", server),
            ("work", "@bob:example.org", server),
            ("work", "@alice:example.org", "http://other.example.org/delegated/"),
        ] {
            assert!(accounts.validate_account(name, user, endpoint).is_err());
            assert!(accounts.draft_settings(name, user, endpoint).is_err());
            assert!(accounts.save(name, user, endpoint).is_err());
        }
        assert_eq!(fixture.original(), original);
    }
}
