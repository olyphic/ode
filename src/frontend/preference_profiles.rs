//! One evaluated configuration and the coordinated active preference generation.
use std::cell::RefCell;
use std::path::PathBuf;

use crate::account_registry::AccountRegistry;
use crate::config::ConfigLocation;
use crate::lua_config::Evaluated;

struct State {
    evaluated: Evaluated,
    entry: PathBuf,
    registry: PathBuf,
    selected: String,
    notice: Option<String>,
    account: Option<String>,
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub(super) fn initialize(location: &ConfigLocation) -> Result<(), String> {
    let loaded = location.load()?;
    let evaluated = loaded.lua.ok_or("Legacy configuration needs explicit migration. Run `ode config migrate` to preview, then `ode config migrate --apply`.")?;
    let registry = location.registry_path(&evaluated.process)?;
    let snapshot = AccountRegistry::read(&registry)?;
    let (selected, notice) = evaluated.select(snapshot.selected_profile.as_deref());
    let profile = &evaluated.profiles[&selected];
    super::keyboard_surfaces::prepare_configuration(&profile.keyboard)?.activate()?;
    let entry = location.lua_path().unwrap_or_else(|| location.lua_write_path());
    crate::profile_settings::remember_evaluation(&location.cache_identity(), &entry, &evaluated);
    crate::profile_settings::activate(&entry, &selected, &profile.settings);
    STATE.with_borrow_mut(|state| {
        *state = Some(State {
            evaluated,
            entry,
            registry,
            selected,
            notice,
            account: None,
        })
    });
    Ok(())
}

/// Clone the startup runtime without holding the profile state borrow while Lua runs.
pub(super) fn action_runtime() -> Option<std::rc::Rc<crate::lua_actions::Runtime>> {
    STATE.with_borrow(|state| state.as_ref().map(|state| state.evaluated.actions.clone()))
}

pub(super) fn available() -> bool {
    STATE.with_borrow(|state| state.is_some())
}

pub(super) fn entries() -> Vec<(String, String, bool)> {
    STATE.with_borrow(|state| {
        state
            .as_ref()
            .map(|state| {
                state
                    .evaluated
                    .profiles
                    .values()
                    .map(|profile| {
                        (profile.id.clone(), profile.label.clone(), profile.id == state.selected)
                    })
                    .collect()
            })
            .unwrap_or_else(|| vec![("default".into(), "Default".into(), true)])
    })
}

pub(super) fn active_label() -> String {
    STATE.with_borrow(|state| {
        state
            .as_ref()
            .map(|state| state.evaluated.profiles[&state.selected].label.clone())
            .unwrap_or_else(|| "Default".into())
    })
}

pub(super) fn notice() -> Option<String> {
    STATE.with_borrow_mut(|state| state.as_mut().and_then(|state| state.notice.take()))
}

pub(super) fn account(alias: Option<&str>) {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state.as_mut() {
            state.account = alias.map(str::to_owned);
        }
    });
}

pub(super) fn appearance() -> super::appearance::Appearance {
    STATE.with_borrow(|state| {
        state
            .as_ref()
            .and_then(|state| {
                AccountRegistry::read(&state.registry)
                    .ok()?
                    .local_state
                    .get("global")?
                    .get("appearance")
                    .cloned()
            })
            .map(|value| {
                match value.as_str() {
                    "light" => super::appearance::Appearance::Light,
                    "dark" => super::appearance::Appearance::Dark,
                    _ => super::appearance::Appearance::Auto,
                }
            })
            .unwrap_or_default()
    })
}

pub(super) fn remember_appearance(value: super::appearance::Appearance) -> Result<(), String> {
    STATE.with_borrow(|state| {
        if let Some(state) = state.as_ref() {
            let value = match value {
                super::appearance::Appearance::Auto => "auto",
                super::appearance::Appearance::Light => "light",
                super::appearance::Appearance::Dark => "dark",
            };
            AccountRegistry::open(&state.registry)?.set_local(
                "global",
                "appearance",
                Some(value),
            )?;
        }
        Ok(())
    })
}

pub(super) fn remember_room(room: &str) -> Result<(), String> {
    STATE.with_borrow(|state| {
        if let Some(state) = state.as_ref() &&
            let Some(account) = &state.account
        {
            let namespace = format!("account:{account}");
            let mut registry = AccountRegistry::open(&state.registry)?;
            if registry.get_local(&namespace, "last_room")?.as_deref() != Some(room) {
                registry.set_local(&namespace, "last_room", Some(room))?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
pub(super) fn reset_for_test() {
    STATE.with_borrow_mut(|state| *state = None);
    crate::profile_settings::clear();
    if let Ok(prepared) = super::keyboard_surfaces::prepare_configuration(
        &crate::keyboard_config::compile(&[]).unwrap(),
    ) {
        prepared.activate().unwrap();
    }
}

pub(super) fn switch(id: &str) -> Result<String, String> {
    STATE.with_borrow_mut(|runtime| {
        let state = runtime.as_mut().ok_or("Preference profiles are not initialized.")?;
        let profile = state.evaluated.profiles.get(id).ok_or("Unknown preference profile.")?;
        if id == state.selected {
            AccountRegistry::open(&state.registry)?.select_profile(Some(id))?;
            return Ok(profile.label.clone());
        }
        let prepared = super::keyboard_surfaces::prepare_configuration(&profile.keyboard)?;
        // Complete fallible persistence before committing maps. SQLite calls cannot
        // pump the UI event thread, so prepared topology remains unchanged here.
        // A rejected write leaves the previous generation and pending input intact.
        let mut registry = AccountRegistry::open(&state.registry)?;
        let remembered = registry.snapshot()?.selected_profile;
        registry.select_profile(Some(id))?;
        if let Err(reason) = prepared.activate() {
            registry.select_profile(remembered.as_deref()).map_err(|_| {
                "Profile activation failed and the remembered selection could not be restored. The previous live profile remains active.".to_owned()
            })?;
            return Err(reason);
        }
        crate::profile_settings::activate(&state.entry, id, &profile.settings);
        state.selected = id.into();
        Ok(profile.label.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            reset_for_test();
        }
    }

    #[test]
    fn initialized_location_does_not_rediscover_lua_when_files_change() {
        let _reset = Reset;
        let root = tempfile::tempdir().unwrap();
        let xdg = root.path().join("xdg");
        let native = root.path().join("native");
        std::fs::create_dir_all(xdg.join("ode")).unwrap();
        let entry = xdg.join("ode/config.lua");
        let data = root.path().join("data");
        std::fs::write(
            &entry,
            format!(
                "return {{storage={{data_directory={:?},cache_directory={:?}}}}}",
                data,
                root.path().join("cache")
            ),
        )
        .unwrap();
        let location = ConfigLocation::from_bases(None, Some(xdg), Some(native.clone())).unwrap();
        initialize(&location).unwrap();
        std::fs::remove_file(&entry).unwrap();
        std::fs::create_dir_all(native.join("ode")).unwrap();
        std::fs::write(native.join("ode/config.lua"), "error('must not rediscover')").unwrap();
        let loaded = location.load().unwrap();
        assert_eq!(loaded.config.global_directories().unwrap().data, data);
        assert_eq!(active_label(), "Default");
        assert!(!data.exists());
    }

    #[test]
    fn composed_profiles_switch_without_reexecuting_lua_or_changing_accounts() {
        let _reset = Reset;
        crate::profile_settings::clear();
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("config.lua");
        std::fs::write(&entry, format!(r#"
local keys = require('ode.keys')
local shared = keys.map {{ message = {{ ['alt+y'] = keys.action('message.copy') }} }}
return {{ storage = {{ data_directory = {data:?}, cache_directory = {cache:?} }},
default_profile='c', profiles={{
c={{label='C',notifications={{enabled=false}},keys=keys.compose(shared,keys.map{{message={{['alt+j']=keys.action('selection.move',3)}}}})}},
d={{label='D',notifications={{enabled=true}},keys=keys.compose(shared,keys.map{{message={{['alt+k']=keys.action('selection.move',4)}}}})}}
}} }}
"#, data=root.path().join("data"),cache=root.path().join("cache"))).unwrap();
        let cli = <crate::cli::Ode as clap::Parser>::parse_from([
            "ode",
            "--config",
            entry.to_str().unwrap(),
        ]);
        let location = ConfigLocation::from_cli(&cli).unwrap();
        initialize(&location).unwrap();
        assert_eq!(active_label(), "C");
        assert!(!crate::tests::mock_settings().effective_tunables().notifications.enabled);
        std::fs::write(&entry, "error('must not execute again')").unwrap();
        switch("d").unwrap();
        assert_eq!(active_label(), "D");
        assert!(crate::tests::mock_settings().effective_tunables().notifications.enabled);
        let registry = AccountRegistry::read(
            &location.registry_path(&location.load().unwrap().config).unwrap(),
        )
        .unwrap();
        assert_eq!(registry.selected_profile.as_deref(), Some("d"));
        assert!(registry.accounts.is_empty());
        assert!(switch("missing").is_err());
        assert_eq!(active_label(), "D");
        STATE.with_borrow_mut(|state| *state = None);
        crate::profile_settings::clear();
        super::super::keyboard_surfaces::prepare_configuration(
            &crate::keyboard_config::compile(&[]).unwrap(),
        )
        .unwrap()
        .activate()
        .unwrap();
    }
}
