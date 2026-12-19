//! Declaration authoring over the same candidate tables and typed keyboard layers.
//!
//! Nothing here mutates application state. Builders share a per-evaluation phase
//! guard, including handles retained by configuration callbacks.
use mlua::LuaSerdeExt;

use super::*;

#[derive(Clone)]
pub(super) struct Collector(Rc<RefCell<State>>);

struct State {
    sealed: bool,
    used: bool,
    root: Table,
    maps: BTreeMap<String, Rc<RefCell<Layer>>>,
    profiles: BTreeMap<String, Profile>,
    default_maps: Vec<MapReference>,
    origins: BTreeMap<String, String>,
    surfaces: Vec<(Table, String)>,
    actions: BTreeMap<String, crate::lua_actions::Registered>,
}

struct MapReference {
    name: String,
    origin: String,
}

struct Profile {
    table: Table,
    maps: Rc<RefCell<Vec<MapReference>>>,
    origins: Rc<RefCell<BTreeMap<String, String>>>,
}

impl Collector {
    pub(super) fn mark_used(&self) -> mlua::Result<()> {
        let mut state = self.0.borrow_mut();
        if state.sealed {
            return Err(failure("configuration declarations are only available during evaluation"));
        }
        state.used = true;
        Ok(())
    }

    pub(super) fn protect_module(
        &self,
        lua: &Lua,
        methods: Table,
        name: &'static str,
    ) -> mlua::Result<Table> {
        let names: &'static [&'static str] = match name {
            "ode.keys" => {
                &[
                    "action",
                    "count",
                    "map",
                    "when",
                    "capability",
                    "block",
                    "unbind_action",
                    "unbind",
                    "compose",
                    "records",
                ]
            },
            "ode.environment" => &["getenv", "hostname"],
            _ => &[],
        };
        readonly_surface(lua, self, methods, name, names)
    }

    pub(super) fn action_runtime(
        &self,
        lua: &Lua,
    ) -> mlua::Result<Rc<crate::lua_actions::Runtime>> {
        let actions = self.0.borrow().actions.values().cloned().collect();
        let owner = self.clone();
        crate::lua_actions::Runtime::new(lua, actions, Rc::new(move || owner.verify_surfaces()))
    }

    fn verify_surfaces(&self) -> mlua::Result<()> {
        let mut changed = None;
        for (surface, location) in &self.0.borrow().surfaces {
            if surface.pairs::<Value, Value>().next().is_some() {
                if changed.is_none() {
                    changed = Some(location.clone());
                }
                // Restore the empty proxy even on a failed callback, so a raw
                // shadow cannot poison later invocations of a valid generation.
                surface.clear()?;
            }
        }
        if let Some(location) = changed {
            return Err(failure(format!(
                "{location}: configuration API properties are read-only; use declaration methods"
            )));
        }
        Ok(())
    }

    pub(super) fn is_sealed(&self) -> bool {
        self.0.borrow().sealed
    }

    pub(super) fn seal(&self) {
        self.0.borrow_mut().sealed = true;
    }

    /// Replace coarse table provenance only for host declaration calls. Returned
    /// table configurations retain the honest scope-level provenance from assemble.
    pub(super) fn apply_origins(&self, evaluated: &mut Evaluated) {
        let state = self.0.borrow();
        for (path, location) in &state.origins {
            let Some(effective) = crate::lua_schema::effective_path(path) else {
                continue;
            };
            if path.starts_with("messaging.") ||
                path.starts_with("notifications.") ||
                path.starts_with("navigation.") ||
                path.starts_with("appearance.")
            {
                for profile in evaluated.profiles.values_mut() {
                    replace_origin(&mut profile.origins, effective, location);
                }
            } else {
                replace_origin(&mut evaluated.origins, effective, location);
            }
        }
        for (id, declaration) in &state.profiles {
            if let Some(profile) = evaluated.profiles.get_mut(id) {
                for (path, location) in declaration.origins.borrow().iter() {
                    if path == "label" {
                        replace_origin(&mut profile.origins, "label", location);
                    } else if let Some(effective) = crate::lua_schema::effective_path(path) {
                        replace_origin(&mut profile.origins, effective, location);
                    }
                }
            }
        }
    }

    pub(super) fn finish(&self, lua: &Lua, returned: Value) -> mlua::Result<Table> {
        self.seal();
        self.verify_surfaces()?;
        let state = self.0.borrow();
        match returned {
            Value::Table(table) if !state.used => return Ok(table),
            Value::Table(_) => {
                return Err(failure("cannot mix declarations with a returned configuration table"));
            },
            Value::Nil => {},
            _ => return Err(failure("configuration must return a table or use declarations")),
        }
        if let Some(id) = state.root.get::<Option<String>>("default_profile")? &&
            id != DEFAULT_PROFILE &&
            !state.profiles.contains_key(&id)
        {
            let location = state
                .origins
                .get("default_profile")
                .map(String::as_str)
                .unwrap_or("Lua configuration");
            return Err(failure(format!(
                "{location}: default_profile refers to an unknown preference profile"
            )));
        }
        // Validate unused sets too: a typo must not stay latent until a profile
        // starts using the declaration. This compiles only declared layers, so
        // each set need not be independently usable atop built-in defaults.
        let definitions: Vec<_> =
            state.actions.values().map(|action| action.definition.clone()).collect();
        for layer in state.maps.values() {
            compile_layers_using(&[layer.borrow().clone()], |layers| {
                keyboard_config::compile_actions(layers, &definitions, false)
            })?;
        }
        let defaults = child_table(lua, &state.root, "profile_defaults")?;
        defaults.set(
            "keys",
            lua.create_userdata(KeySet(resolve_maps(&state, &state.default_maps)?))?,
        )?;
        let profiles = lua.create_table()?;
        for (id, profile) in &state.profiles {
            let layers = resolve_maps(&state, &profile.maps.borrow())?;
            profile.table.set("keys", lua.create_userdata(KeySet(layers))?)?;
            profiles.set(id.as_str(), profile.table.clone())?;
        }
        state.root.set("profiles", profiles)?;
        Ok(state.root.clone())
    }
}

fn replace_origin(origins: &mut BTreeMap<String, String>, key: &str, location: &str) {
    // Structured leaves such as proxy headers were walked into individual keys
    // by assemble. Their precise declaration supersedes every coarse child.
    let prefix = format!("{key}.");
    origins.retain(|existing, _| !existing.starts_with(&prefix));
    origins.insert(key.into(), location.into());
}

/// Expose methods through an empty proxy, so ordinary property writes cannot
/// shadow methods. The protected metatable keeps the backing table private;
/// finish also checks raw writes made through Lua's rawset primitive.
fn readonly_surface(
    lua: &Lua,
    collector: &Collector,
    methods: Table,
    scope: &'static str,
    names: &'static [&'static str],
) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.set("__index", methods)?;
    metatable.set("__metatable", false)?;
    metatable.set(
        "__newindex",
        host_function(lua, move |_, (_, key, _): (Table, Value, Value)| {
            let known = match key {
                Value::String(key) => {
                    names
                        .iter()
                        .copied()
                        .find(|name| key.to_str().is_ok_and(|key| key.as_ref() == *name))
                },
                _ => None,
            };
            let message = match known {
                Some(name) if scope.starts_with("ode") => {
                    format!("{scope} properties are read-only; use {scope}.{name}(...)")
                },
                Some(name) => format!("{scope} properties are read-only; use {scope}:{name}(...)"),
                None => format!("{scope} properties are read-only; use its declaration methods"),
            };
            Err::<(), _>(failure(message))
        })?,
    )?;
    proxy.set_metatable(Some(metatable))?;
    collector.0.borrow_mut().surfaces.push((proxy.clone(), origin(lua)));
    Ok(proxy)
}

fn resolve_maps(state: &State, names: &[MapReference]) -> mlua::Result<Vec<Layer>> {
    let mut layers = Vec::new();
    for reference in names {
        let layer = state.maps.get(&reference.name).ok_or_else(|| {
            failure(format!("{}: unknown keymap set reference", reference.origin))
        })?;
        layers.push(layer.borrow().clone());
        if layers.len() > MAX_LAYERS || binding_count(&layers) > MAX_BINDINGS {
            return Err(failure("keymap composition budget exceeded"));
        }
    }
    Ok(layers)
}

fn set_path(lua: &Lua, table: &Table, path: &str, value: Value, profile: bool) -> mlua::Result<()> {
    let mut json = to_json(value.clone())?;
    if path == "notifications.channels" && json.as_object().is_some_and(|v| v.is_empty()) {
        json = json!([]);
    }
    crate::lua_schema::validate_setting(path, &json, profile).map_err(failure)?;
    let parts: Vec<_> = path.split('.').collect();
    if parts.is_empty() || parts.len() > 8 || parts.iter().any(|part| part.is_empty()) {
        return Err(failure("invalid setting path"));
    }
    let preference =
        matches!(parts[0], "messaging" | "notifications" | "navigation" | "appearance");
    if profile && !preference {
        return Err(failure(
            "profile settings must be messaging, notifications, navigation or appearance preferences",
        ));
    }
    if !preference &&
        !matches!(
            parts[0],
            "storage" | "network" | "logging" | "cache" | "history" | "events" | "default_profile"
        )
    {
        return Err(failure("unknown setting scope"));
    }
    // Header names are opaque keys (including periods), and header values may
    // be arrays. This one structured leaf is copied through bounded JSON so a
    // caller cannot later mutate the collected configuration through an alias.
    let value = if path == "notifications.channels" {
        let copy = lua.to_value(&json)?;
        if let Value::Table(table) = &copy {
            let marker = lua.create_table()?;
            marker.set("__ode_sequence", true)?;
            table.set_metatable(Some(marker))?;
        }
        copy
    } else if path == "network.proxy.headers" {
        if !matches!(value, Value::Table(_)) {
            return Err(failure("proxy headers must be a table"));
        }
        let headers = to_json(value)?;
        let _: crate::config::Proxy = decode(json!({"headers": headers}), "proxy headers")?;
        lua.to_value(&headers)?
    } else {
        if path.starts_with("network.proxy.headers.") {
            return Err(failure("assign proxy headers as one table to preserve header names"));
        }
        // Other settings require scalar leaves, preventing accidental scope
        // replacement and mutable aliases to caller-owned nested tables.
        if matches!(value, Value::Nil | Value::Table(_) | Value::Function(_) | Value::UserData(_)) {
            return Err(failure("set expects a scalar preference or policy value"));
        }
        to_json(value.clone())?;
        value
    };
    if (parts[0] == "default_profile" && parts.len() != 1) ||
        (parts[0] != "default_profile" && parts.len() < 2)
    {
        return Err(failure("set expects a complete setting path"));
    }
    let mut destination = table.clone();
    if !profile && preference {
        destination = child_table(lua, &destination, "profile_defaults")?;
    }
    for part in &parts[..parts.len() - 1] {
        destination = child_table(lua, &destination, part)?;
    }
    destination.set(parts[parts.len() - 1], value)
}

fn child_table(lua: &Lua, parent: &Table, key: &str) -> mlua::Result<Table> {
    match parent.get::<Value>(key)? {
        Value::Nil => {
            let child = lua.create_table()?;
            parent.set(key, child.clone())?;
            Ok(child)
        },
        Value::Table(table) => Ok(table),
        _ => Err(failure("setting path crosses a scalar value")),
    }
}

fn binding_action(action: Value, options: Option<Value>) -> mlua::Result<ActionValue> {
    let mut action = match action {
        Value::String(name) => {
            ActionValue {
                action: Some(name.to_str()?.to_owned()),
                argument: None,
                count: None,
                when: BTreeMap::new(),
                capability: None,
            }
        },
        value => userdata::<ActionValue>(value)?,
    };
    match options {
        None | Some(Value::Nil) => {},
        Some(Value::UserData(value)) => {
            action.count =
                Some(crate::keyboard_config::CountConfig::Legacy(crate::keyboard_config::Count {
                    default: value.borrow::<CountValue>()?.0,
                }))
        },
        Some(value @ (Value::Integer(_) | Value::String(_))) => {
            action.argument = Some(to_json(value)?)
        },
        Some(Value::Table(options)) => {
            fields(&options, &["argument", "count", "when", "capability"])?;
            if let value @ (Value::Integer(_) | Value::String(_)) =
                options.get::<Value>("argument")?
            {
                action.argument = Some(to_json(value)?);
            } else if !matches!(options.get::<Value>("argument")?, Value::Nil) {
                return Err(failure("action argument must be an integer or string"));
            }
            match options.get::<Value>("count")? {
                Value::Nil => {},
                Value::Boolean(false) => {
                    action.count = Some(crate::keyboard_config::CountConfig::Enabled(false))
                },
                Value::Table(value) => {
                    action.count = Some(decode(to_json(Value::Table(value))?, "count")?)
                },
                Value::UserData(value) => {
                    action.count = Some(crate::keyboard_config::CountConfig::Legacy(
                        crate::keyboard_config::Count { default: value.borrow::<CountValue>()?.0 },
                    ))
                },
                _ => return Err(failure("count must be false or a typed count descriptor")),
            }
            if let Some(when) = optional_table(&options, "when")? {
                action.when = decode(to_json(Value::Table(when))?, "when")?;
            }
            if let Some(capability) = options.get::<Option<String>>("capability")? {
                action.capability = Some(capability);
            }
        },
        _ => return Err(failure("invalid binding options")),
    }
    if action.action.is_none() {
        return Err(failure("bind requires an action; use block to consume a key"));
    }
    if action.argument.is_some() &&
        matches!(action.count, Some(crate::keyboard_config::CountConfig::Legacy(_)))
    {
        return Err(failure("binding cannot have both an argument and a count"));
    }
    Ok(action)
}

fn reserve_operation(layer: &Layer) -> mlua::Result<()> {
    let document = &layer.document;
    if document.bind.len() + document.unbind.len() + document.block.len() >= MAX_BINDINGS {
        Err(failure("keymap binding budget exceeded"))
    } else {
        Ok(())
    }
}

fn map_builder(lua: &Lua, collector: &Collector, layer: Rc<RefCell<Layer>>) -> mlua::Result<Table> {
    let builder = lua.create_table()?;
    let owner = collector.clone();
    let target = layer.clone();
    builder.set(
        "bind",
        host_function(
            lua,
            move |lua,
                  (_, context, key, action, options): (
                Table,
                String,
                String,
                Value,
                Option<Value>,
            )| {
                owner.mark_used()?;
                let value = binding_action(action, options)?;
                let record = decode(action_record(&context, json!([key]), value), "bind")?;
                let mut target = target.borrow_mut();
                reserve_operation(&target)?;
                let index = target.document.bind.len();
                target.origins.insert(format!("bind[{index}]"), origin(lua));
                target.document.bind.push(record);
                Ok(())
            },
        )?,
    )?;
    let owner = collector.clone();
    let target = layer.clone();
    builder.set(
        "unbind",
        host_function(lua, move |lua, (_, context, selector): (Table, String, Table)| {
            owner.mark_used()?;
            fields(&selector, &["action", "keys"])?;
            let mut record = to_json(Value::Table(selector))?;
            if let Some(keys) = record.get("keys").and_then(JsonValue::as_str).map(str::to_owned) {
                record["keys"] = json!([keys]);
            }
            record["context"] = context.into();
            let record = decode(record, "unbind")?;
            let mut target = target.borrow_mut();
            reserve_operation(&target)?;
            let index = target.document.unbind.len();
            target.origins.insert(format!("unbind[{index}]"), origin(lua));
            target.document.unbind.push(record);
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    builder.set(
        "block",
        host_function(
            lua,
            move |lua, (_, context, key, options): (Table, String, String, Option<Table>)| {
                owner.mark_used()?;
                let mut record = json!({"context":context,"keys":[key]});
                if let Some(options) = options {
                    fields(&options, &["when"])?;
                    if let Some(when) = optional_table(&options, "when")? {
                        record["when"] = to_json(Value::Table(when))?;
                    }
                }
                let record = decode(record, "block")?;
                let mut target = layer.borrow_mut();
                reserve_operation(&target)?;
                let index = target.document.block.len();
                target.origins.insert(format!("block[{index}]"), origin(lua));
                target.document.block.push(record);
                Ok(())
            },
        )?,
    )?;
    readonly_surface(lua, collector, builder, "map", &["bind", "unbind", "block"])
}

fn profile_builder(
    lua: &Lua,
    collector: &Collector,
    table: Table,
    maps: Rc<RefCell<Vec<MapReference>>>,
    origins: Rc<RefCell<BTreeMap<String, String>>>,
) -> mlua::Result<Table> {
    let builder = lua.create_table()?;
    let owner = collector.clone();
    let destination = table.clone();
    let setting_origins = origins.clone();
    builder.set(
        "set",
        host_function(lua, move |lua, (_, path, value): (Table, String, Value)| {
            owner.mark_used()?;
            set_path(lua, &destination, &path, value, true)?;
            setting_origins.borrow_mut().insert(path, origin(lua));
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    builder.set(
        "label",
        host_function(lua, move |lua, (_, label): (Table, String)| {
            owner.mark_used()?;
            table.set("label", label)?;
            origins.borrow_mut().insert("label".into(), origin(lua));
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    builder.set(
        "use_keymaps",
        host_function(lua, move |lua, mut names: MultiValue| {
            owner.mark_used()?;
            if !matches!(names.pop_front(), Some(Value::Table(_))) {
                return Err(failure("use_keymaps must be called as a profile method"));
            }
            let names = names.into_iter().map(string).collect::<mlua::Result<Vec<_>>>()?;
            let mut target = maps.borrow_mut();
            if target.len() + names.len() > MAX_LAYERS {
                return Err(failure("keymap composition budget exceeded"));
            }
            let location = origin(lua);
            target.extend(
                names
                    .into_iter()
                    .map(|name| MapReference { name, origin: location.clone() }),
            );
            Ok(())
        })?,
    )?;
    readonly_surface(lua, collector, builder, "profile", &["set", "label", "use_keymaps"])
}

pub(super) fn install(lua: &Lua, keys: Table) -> mlua::Result<(Table, Collector)> {
    let collector = Collector(Rc::new(RefCell::new(State {
        sealed: false,
        used: false,
        root: lua.create_table()?,
        maps: BTreeMap::new(),
        profiles: BTreeMap::new(),
        default_maps: Vec::new(),
        origins: BTreeMap::new(),
        surfaces: Vec::new(),
        actions: BTreeMap::new(),
    })));
    let module = lua.create_table()?;
    module.set("keys", collector.protect_module(lua, keys, "ode.keys")?)?;
    let owner = collector.clone();
    module.set(
        "action",
        host_function(lua, move |lua, (id, run, options): (String, Function, Table)| {
            owner.mark_used()?;
            let registered = crate::lua_actions::Registered::parse(lua, id, run, options)?;
            let mut state = owner.0.borrow_mut();
            crate::lua_actions::check_registration_count(state.actions.len())?;
            if state.actions.contains_key(&registered.definition.id) {
                return Err(failure("duplicate custom action ID"));
            }
            state.actions.insert(registered.definition.id.clone(), registered);
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    module.set(
        "use_keymaps",
        host_function(lua, move |lua, names: MultiValue| {
            owner.mark_used()?;
            let names = names.into_iter().map(string).collect::<mlua::Result<Vec<_>>>()?;
            let mut state = owner.0.borrow_mut();
            if state.default_maps.len() + names.len() > MAX_LAYERS {
                return Err(failure("keymap composition budget exceeded"));
            }
            let location = origin(lua);
            state.default_maps.extend(
                names
                    .into_iter()
                    .map(|name| MapReference { name, origin: location.clone() }),
            );
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    module.set(
        "set",
        host_function(lua, move |lua, (path, value): (String, Value)| {
            owner.mark_used()?;
            let root = owner.0.borrow().root.clone();
            set_path(lua, &root, &path, value, false)?;
            owner.0.borrow_mut().origins.insert(path, origin(lua));
            Ok(())
        })?,
    )?;
    let owner = collector.clone();
    module.set(
        "keymap",
        host_function(lua, move |lua, (name, define): (String, Function)| {
            owner.mark_used()?;
            let layer = Rc::new(RefCell::new(Layer {
                source: format!("{}: keymap", origin(lua)),
                document: Document::default(),
                origins: BTreeMap::new(),
            }));
            {
                let mut state = owner.0.borrow_mut();
                if name.is_empty() || state.maps.contains_key(&name) {
                    return Err(failure("empty or duplicate keymap set name"));
                }
                if state.maps.len() >= MAX_LAYERS {
                    return Err(failure("too many keymap sets"));
                }
                state.maps.insert(name, layer.clone());
            }
            define.call::<()>(map_builder(lua, &owner, layer)?)
        })?,
    )?;
    let owner = collector.clone();
    module.set(
        "profile",
        host_function(lua, move |lua, (name, define): (String, Function)| {
            owner.mark_used()?;
            let table = lua.create_table()?;
            let maps = Rc::new(RefCell::new(Vec::new()));
            let origins = Rc::new(RefCell::new(BTreeMap::new()));
            {
                let mut state = owner.0.borrow_mut();
                if name == DEFAULT_PROFILE ||
                    !crate::config::validate_profile_name(&name) ||
                    state.profiles.contains_key(&name)
                {
                    return Err(failure("invalid, reserved or duplicate preference profile ID"));
                }
                if state.profiles.len() >= MAX_PROFILES - 1 {
                    return Err(failure("too many preference profiles"));
                }
                state.profiles.insert(name, Profile {
                    table: table.clone(),
                    maps: maps.clone(),
                    origins: origins.clone(),
                });
            }
            define.call::<()>(profile_builder(lua, &owner, table, maps, origins)?)
        })?,
    )?;
    let module = readonly_surface(lua, &collector, module, "ode", &[
        "set",
        "keymap",
        "profile",
        "use_keymaps",
        "action",
    ])?;
    Ok((module, collector))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Lua, Collector) {
        let lua = Lua::new();
        let keys = key_module(&lua).unwrap();
        let (ode, collector) = install(&lua, keys).unwrap();
        lua.globals().set("ode", ode).unwrap();
        (lua, collector)
    }

    fn candidate(lua: &Lua, collector: &Collector, source: &str) -> mlua::Result<Table> {
        let returned = lua.load(source).set_name("@declarations-test.lua").eval::<Value>()?;
        collector.finish(lua, returned)
    }

    #[test]
    fn readonly_api_surfaces_reject_silent_assignment_and_raw_shadowing() {
        for source in [
            "ode.profile('c', function(p) p.label = 'secret-canary' end)",
            "ode.profile('c', function(p) p.unknown = 'secret-canary' end)",
            "ode.keymap('a', function(m) m.bind = 'secret-canary' end)",
            "ode.keymap('a', function(m) m.unknown = 'secret-canary' end)",
            "ode.set = 'secret-canary'",
            "ode.keys.count = 'secret-canary'",
            "rawset(ode, 'set', 'secret-canary')",
            "rawset(ode.keys, 'count', 'secret-canary')",
            "ode.profile('c', function(p) rawset(p, 'label', 'secret-canary') end)",
            "ode.keymap('a', function(m) rawset(m, 'bind', 'secret-canary') end)",
        ] {
            let (lua, collector) = setup();
            let error = candidate(&lua, &collector, source).expect_err("read-only API surface");
            let message = trusted_message(&error).unwrap();
            assert!(message.contains("read-only"), "{message}");
            assert!(!message.contains("secret-canary"));
        }
        let (lua, collector) = setup();
        let error = candidate(&lua, &collector, "ode.profile('c', function(p) p.label = 'X' end)")
            .unwrap_err();
        assert!(trusted_message(&error).unwrap().contains("profile:label(...)"));
    }

    #[test]
    fn protected_metatables_keep_backing_methods_inaccessible() {
        let (lua, collector) = setup();
        candidate(
            &lua,
            &collector,
            r#"
            assert(getmetatable(ode) == false)
            assert(getmetatable(ode.keys) == false)
            ode.profile('c', function(p)
                assert(getmetatable(p) == false)
                p:label('Custom')
            end)
            ode.keymap('a', function(m)
                assert(getmetatable(m) == false)
                m:bind('composer', 'alt+x', 'editor.newline')
            end)
        "#,
        )
        .unwrap();
        let (lua, collector) = setup();
        assert!(candidate(&lua, &collector, "setmetatable(ode, {})").is_err());
    }

    #[test]
    fn setting_calls_validate_immediately_at_their_own_source_without_payloads() {
        for source in [
            "\node.set('notifications.enabeld', false)",
            "\node.set('notifications.enabled', 'secret-canary')",
            "\node.profile('c', function(p) p:set('network.verify_tls', false) end)",
        ] {
            let (lua, collector) = setup();
            let error = candidate(&lua, &collector, source).err().unwrap();
            let message = trusted_message(&error).unwrap();
            assert!(message.contains("declarations-test.lua:2"), "{message}");
            assert!(!message.contains("secret-canary"));
        }
    }

    #[test]
    fn unresolved_references_point_to_their_own_declarations_without_names() {
        for source in [
            "\node.set('default_profile', 'missing')",
            "\node.use_keymaps('secret-canary')",
            "ode.profile('c', function(p)\n p:use_keymaps('secret-canary')\nend)",
        ] {
            let (lua, collector) = setup();
            let error = candidate(&lua, &collector, source).err().unwrap();
            let message = trusted_message(&error).unwrap();
            assert!(message.contains("declarations-test.lua:2"), "{message}");
            assert!(!message.contains("secret-canary"));
        }
    }

    #[test]
    fn operation_origins_point_to_calls_and_precise_settings_origins_follow_inheritance() {
        let (lua, collector) = setup();
        let root = candidate(&lua, &collector, "ode.set('notifications.enabled', true)\node.profile('c', function(p)\n p:set('notifications.enabled', false)\n p:label('Custom')\nend)\node.keymap('a', function(m)\n m:bind('composer', 'alt+x', 'editor.newline')\n m:unbind('composer', {action='composer.send'})\n m:block('composer', 'alt+z')\nend)\node.use_keymaps('a')").unwrap();
        let mut evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
        collector.apply_origins(&mut evaluated);
        assert!(
            evaluated.profiles["default"].origins["settings.notifications.enabled"]
                .contains("declarations-test.lua:1")
        );
        assert!(
            evaluated.profiles["c"].origins["settings.notifications.enabled"]
                .contains("declarations-test.lua:3")
        );
        assert!(evaluated.profiles["c"].origins["label"].contains("declarations-test.lua:4"));
        let layer = &evaluated.profiles["default"].keyboard_layers[0];
        assert!(layer.operation_source("bind", 0).contains("declarations-test.lua:7"));
        assert!(layer.operation_source("unbind", 0).contains("declarations-test.lua:8"));
        assert!(layer.operation_source("block", 0).contains("declarations-test.lua:9"));
        let (lua, collector) = setup();
        let error = candidate(
            &lua,
            &collector,
            "ode.keymap('a', function(m)\n m:bind('composer', 'alt+x', 'editor.newline', 5)\nend)",
        )
        .err()
        .unwrap();
        assert!(trusted_message(&error).unwrap().contains("declarations-test.lua:2"));
    }

    #[test]
    fn structured_setting_origins_replace_coarse_descendant_origins() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            "\node.set('network.proxy.headers', {['X.Example']={'one','two'}})",
        )
        .unwrap();
        let mut evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
        collector.apply_origins(&mut evaluated);
        assert!(evaluated.origins["settings.proxy.headers"].contains("declarations-test.lua:2"));
        assert!(
            !evaluated
                .origins
                .keys()
                .any(|key| key.starts_with("settings.proxy.headers."))
        );
    }

    #[test]
    fn forward_references_compose_sets_and_keep_same_document_removals() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            ode.set('default_profile', 'c')
            ode.set('notifications.enabled', true)
            ode.set('notifications.enabled', false)
            ode.profile('c', function(p)
                p:label('Custom')
                p:set('messaging.default_markup', 'markdown')
                p:use_keymaps('shared', 'a')
            end)
            ode.keymap('shared', function(m)
                m:bind('message', 'alt+y', 'message.copy')
            end)
            ode.keymap('a', function(m)
                m:unbind('composer', { action = 'composer.send' })
                m:bind('composer', 'enter', 'editor.newline')
                m:bind('composer', 'ctrl+enter', 'composer.send')
            end)
        "#,
        )
        .unwrap();
        let evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
        assert_eq!(evaluated.default_profile.as_deref(), Some("c"));
        assert!(evaluated.profiles["default"].keyboard_layers.is_empty());
        let profile = &evaluated.profiles["c"];
        assert_eq!(profile.label, "Custom");
        assert_eq!(profile.keyboard_layers.len(), 2);
        let document = &profile.keyboard_layers[1].document;
        assert_eq!(document.bind.len(), 2);
        assert_eq!(document.unbind.len(), 1);
        assert!(profile.keyboard_layers[0].source.contains("declarations-test.lua:"));
    }

    #[test]
    fn shared_default_maps_inherit_before_profile_maps_and_resolve_forward_references() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            ode.use_keymaps('shared')
            ode.profile('c', function(p) p:use_keymaps('override') end)
            ode.keymap('shared', function(m)
                m:bind('composer', 'alt+enter', 'editor.newline')
            end)
            ode.keymap('override', function(m)
                m:unbind('composer', {keys='alt+enter'})
                m:bind('composer', 'alt+enter', 'composer.send')
            end)
        "#,
        )
        .unwrap();
        let evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
        assert_eq!(evaluated.profiles["default"].keyboard_layers.len(), 1);
        let layers = &evaluated.profiles["c"].keyboard_layers;
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].document.bind[0].action, "editor.newline");
        assert_eq!(layers[1].document.bind[0].action, "composer.send");
        let (lua, collector) = setup();
        assert!(candidate(&lua, &collector, "ode.use_keymaps('missing')").is_err());
        let (lua, collector) = setup();
        assert!(candidate(&lua, &collector, "ode.use_keymaps('shared'); return {}").is_err());
    }

    #[test]
    fn inherited_and_profile_maps_share_one_composition_budget() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            ode.keymap('empty', function(m) end)
            for i=1,1024 do ode.use_keymaps('empty') end
            ode.profile('c', function(p) p:use_keymaps('empty') end)
        "#,
        )
        .unwrap();
        assert!(assemble(root, Path::new("config.lua"), vec![]).is_err());
    }

    #[test]
    fn settings_last_assignment_wins_without_aliases() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            ode.set('notifications.enabled', true)
            ode.set('notifications.enabled', false)
            ode.set('network.request_timeout', 50)
        "#,
        )
        .unwrap();
        let defaults: Table = root.get("profile_defaults").unwrap();
        let notifications: Table = defaults.get("notifications").unwrap();
        assert!(!notifications.get::<bool>("enabled").unwrap());
        let network: Table = root.get("network").unwrap();
        assert_eq!(network.get::<i64>("request_timeout").unwrap(), 50);
    }

    #[test]
    fn duplicate_and_unknown_set_declarations_fail() {
        for source in [
            "ode.keymap('a', function(m) end); ode.keymap('a', function(m) end)",
            "ode.profile('c', function(p) end); ode.profile('c', function(p) end)",
            "ode.profile('c', function(p) p:use_keymaps('missing') end)",
            "ode.keymap('a', function(m) m:bind('message','alt+y','missing.action') end)",
        ] {
            let (lua, collector) = setup();
            assert!(candidate(&lua, &collector, source).is_err());
        }
    }

    #[test]
    fn normalized_duplicates_remain_one_source_and_fail() {
        let (lua, collector) = setup();
        assert!(
            candidate(
                &lua,
                &collector,
                r#"
            ode.keymap('a', function(m)
                m:bind('message', 'alt+y', 'message.copy')
                m:bind('message', 'alt+y', 'message.copy')
            end)
        "#
            )
            .is_err()
        );
    }

    #[test]
    fn options_preserve_argument_count_guards_and_capability() {
        let action = Lua::new();
        let options = action.create_table().unwrap();
        options.set("argument", 3).unwrap();
        options.set("capability", "editor").unwrap();
        let conditions = action.create_table().unwrap();
        conditions.set("completion_visible", true).unwrap();
        options.set("when", conditions).unwrap();
        let value = binding_action(
            Value::String(action.create_string("selection.move").unwrap()),
            Some(Value::Table(options)),
        )
        .unwrap();
        assert_eq!(value.argument, Some(json!(3)));
        assert_eq!(value.capability.as_deref(), Some("editor"));
        assert_eq!(value.when.get("completion_visible"), Some(&true));
        let value = binding_action(
            Value::String(action.create_string("selection.move").unwrap()),
            Some(Value::UserData(action.create_userdata(CountValue(1)).unwrap())),
        )
        .unwrap();
        assert!(matches!(
            value.count,
            Some(crate::keyboard_config::CountConfig::Legacy(crate::keyboard_config::Count {
                default: 1
            }))
        ));
    }

    #[test]
    fn fixed_binding_argument_accepts_false_and_legacy_counts_stay_compatible() {
        let lua = Lua::new();
        for source in [
            "return {argument=4,count=false}",
            "return {count={default=-1}}",
        ] {
            let options: Table = lua.load(source).eval().unwrap();
            let value = binding_action(
                Value::String(lua.create_string("selection.next").unwrap()),
                Some(Value::Table(options)),
            )
            .unwrap();
            if source.contains("false") {
                assert_eq!(value.argument, Some(json!(4)));
                assert!(matches!(
                    value.count,
                    Some(crate::keyboard_config::CountConfig::Enabled(false))
                ));
            } else {
                assert!(matches!(
                    value.count,
                    Some(crate::keyboard_config::CountConfig::Legacy(
                        crate::keyboard_config::Count { default: -1 }
                    ))
                ));
            }
        }
        for source in [
            "return {count=true}",
            "return {argument=4,count={default=1}}",
        ] {
            let options: Table = lua.load(source).eval().unwrap();
            assert!(
                binding_action(
                    Value::String(lua.create_string("selection.next").unwrap()),
                    Some(Value::Table(options))
                )
                .is_err()
            );
        }
    }

    #[test]
    fn returned_tables_remain_compatible_and_mixing_fails() {
        let (lua, collector) = setup();
        let table = candidate(&lua, &collector, "return {default_profile = 'default'}").unwrap();
        assert_eq!(table.get::<String>("default_profile").unwrap(), "default");
        let (lua, collector) = setup();
        assert!(
            candidate(&lua, &collector, "ode.set('default_profile', 'default'); return {}")
                .is_err()
        );
        let (lua, collector) = setup();
        assert!(candidate(&lua, &collector, "return 1").is_err());
    }

    #[test]
    fn global_and_escaped_builder_calls_are_sealed_after_evaluation() {
        let (lua, collector) = setup();
        candidate(
            &lua,
            &collector,
            r#"
            ode.keymap('a', function(m) escaped_map = m end)
            ode.profile('c', function(p) escaped_profile = p end)
        "#,
        )
        .unwrap();
        for source in [
            "ode.set('notifications.enabled', false)",
            "ode.use_keymaps('a')",
            "ode.keymap('b', function(m) end)",
            "ode.profile('d', function(p) end)",
            "escaped_map:bind('message', 'alt+y', 'message.copy')",
            "escaped_map:unbind('composer', {action='composer.send'})",
            "escaped_map:block('message', 'alt+y')",
            "escaped_profile:set('notifications.enabled', false)",
            "escaped_profile:label('Changed')",
            "escaped_profile:use_keymaps('a')",
        ] {
            assert!(lua.load(source).exec().is_err());
        }
    }

    #[test]
    fn conditional_block_preserves_guards_and_validates_the_candidate() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            ode.keymap('a', function(m)
                m:block('composer', 'alt+x', {when={completion_visible=true}})
            end)
            ode.profile('c', function(p) p:use_keymaps('a') end)
        "#,
        )
        .unwrap();
        let evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
        assert_eq!(
            evaluated.profiles["c"].keyboard_layers[0].document.block[0]
                .when
                .get("completion_visible"),
            Some(&true)
        );
        for source in [
            "ode.keymap('a', function(m) m:block('composer', 'alt+x', {when={unknown_condition=true}}) end)",
            "ode.keymap('a', function(m) m:block('composer', 'alt+x', {when={completion_visible='secret-canary'}}) end)",
            "ode.keymap('a', function(m) m:block('composer', 'alt+x', {when=true}) end)",
            "ode.keymap('a', function(m) m:block('composer', 'alt+x', {unknown=true}) end)",
        ] {
            let (lua, collector) = setup();
            let error = candidate(&lua, &collector, source).unwrap_err();
            assert!(!diagnostic(Path::new("config.lua"), error).contains("secret-canary"));
        }
    }

    #[test]
    fn proxy_headers_preserve_opaque_names_and_multiple_values_without_aliases() {
        let (lua, collector) = setup();
        let root = candidate(
            &lua,
            &collector,
            r#"
            local values = {'one', 'two'}
            local headers = { ['X.Trace'] = values, ['X-Single'] = 'original' }
            ode.set('network.proxy.headers', headers)
            values[1] = 'mutated'
            headers['X-Single'] = 'mutated'
            headers['X-New'] = 'mutated'
        "#,
        )
        .unwrap();
        let network: Table = root.get("network").unwrap();
        let proxy: Table = network.get("proxy").unwrap();
        assert_eq!(
            to_json(proxy.get("headers").unwrap()).unwrap(),
            json!({
                "X.Trace": ["one", "two"], "X-Single": "original"
            })
        );
        assemble(root, Path::new("config.lua"), vec![]).unwrap();
    }

    #[test]
    fn invalid_proxy_headers_fail_with_redacted_errors() {
        for source in [
            "ode.set('network.proxy.headers', 'secret-canary')",
            "ode.set('network.proxy.headers', {['secret-canary'] = 7})",
            "ode.set('network.proxy.headers', {['X-Test'] = {'secret-canary', 7}})",
            "ode.set('network.proxy.headers', {['X-Test'] = 'secret-canary\\ninvalid'})",
            "local t={}; t.loop=t; ode.set('network.proxy.headers', t)",
            "ode.set('network.proxy.headers.X.Trace', 'secret-canary')",
        ] {
            let (lua, collector) = setup();
            let error = candidate(&lua, &collector, source).unwrap_err();
            let message = diagnostic(Path::new("config.lua"), error);
            assert!(!message.contains("secret-canary"));
        }
    }

    #[test]
    fn profile_process_settings_and_non_scalar_assignments_fail() {
        for source in [
            "ode.profile('c', function(p) p:set('network.proxy', 'example') end)",
            "ode.set('notifications', {enabled=false})",
            "ode.set('notifications.enabled', nil)",
            "ode.set('default_profile.extra', 'c')",
            "ode.set('unknown.field', true)",
        ] {
            let (lua, collector) = setup();
            assert!(candidate(&lua, &collector, source).is_err());
        }
    }
}
