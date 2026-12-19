//! Lua configuration evaluation into typed values and bounded deferred actions.
//!
//! Host-owned keymap values are immutable. Lua has no account/store/App handles;
//! evaluation never creates data directories or reads account secrets.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use mlua::{
    AnyUserData,
    FromLuaMulti,
    Function,
    IntoLuaMulti,
    Lua,
    LuaOptions,
    MaybeSend,
    MultiValue,
    StdLib,
    Table,
    UserData,
    Value,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value as JsonValue, json};

use crate::config::{Directories, OdeConfig, Tunables};
use crate::keyboard_config::{self, Document, Layer};

mod declarations;

const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_SOURCE_BYTES: usize = 4 * MAX_SOURCE_BYTES;
const MAX_MODULES: usize = 128;
const MAX_LAYERS: usize = 1024;
const MAX_BINDINGS: usize = 2048;
const MAX_PROFILES: usize = 64;
const MAX_JSON_ITEMS: usize = 100_000;
const MAX_LUA_MEMORY: usize = 32 * 1024 * 1024;
pub(crate) const DEFAULT_PROFILE: &str = "default";

#[derive(Clone)]
pub(crate) struct PreferenceProfile {
    pub id: String,
    pub label: String,
    /// Explicit preference defaults plus this profile; process policy is separate.
    pub settings: Tunables,
    pub keyboard_layers: Vec<Layer>,
    pub keyboard: keyboard_config::Compiled,
    /// Explicit preference fields; ordinary Lua values retain honest entry/scope provenance.
    pub origins: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(crate) struct Evaluated {
    /// Contains process policy only. Accounts and preference IDs are never stored here.
    pub process: OdeConfig,
    pub default_profile: Option<String>,
    pub profiles: BTreeMap<String, PreferenceProfile>,
    pub sources: Vec<PathBuf>,
    pub origins: BTreeMap<String, String>,
    pub actions: Rc<crate::lua_actions::Runtime>,
}

impl Evaluated {
    pub fn apply_profile(&self, id: &str) -> Result<OdeConfig, String> {
        let profile = self.profiles.get(id).ok_or("Unknown preference profile.")?;
        let mut process = self.process.clone();
        process.settings =
            Some(profile.settings.clone().merge(process.settings.unwrap_or_default()));
        Ok(process)
    }

    /// A missing remembered ID is recoverable; an invalid configured default is not.
    pub fn select(&self, remembered: Option<&str>) -> (String, Option<String>) {
        if let Some(id) = remembered.filter(|id| self.profiles.contains_key(*id)) {
            return (id.to_owned(), None);
        }
        let selected = self.default_profile.as_deref().unwrap_or(DEFAULT_PROFILE).to_owned();
        let notice = remembered.map(|_| {
            "The remembered preference profile is no longer defined; using the configured default.".into()
        });
        (selected, notice)
    }
}

#[derive(Clone)]
struct KeySet(Vec<Layer>);
impl UserData for KeySet {}

#[derive(Clone)]
struct CountValue(i64);
impl UserData for CountValue {}

#[derive(Clone)]
struct ActionValue {
    action: Option<String>,
    argument: Option<JsonValue>,
    count: Option<crate::keyboard_config::CountConfig>,
    when: BTreeMap<String, bool>,
    capability: Option<String>,
}
impl UserData for ActionValue {}

#[derive(Debug)]
struct ConfigurationError(String);
impl std::fmt::Display for ConfigurationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for ConfigurationError {}

pub(crate) fn failure(message: impl Into<String>) -> mlua::Error {
    mlua::Error::ExternalError(Arc::new(ConfigurationError(message.into())))
}

fn binding_count(layers: &[Layer]) -> usize {
    layers
        .iter()
        .map(|layer| {
            layer.document.bind.len() + layer.document.unbind.len() + layer.document.block.len()
        })
        .sum()
}

fn compile_layers(layers: &[Layer]) -> mlua::Result<keyboard_config::Compiled> {
    compile_layers_using(layers, keyboard_config::compile)
}

fn compile_layers_with_actions(
    layers: &[Layer],
    definitions: &[crate::lua_actions::Definition],
) -> mlua::Result<keyboard_config::Compiled> {
    if definitions.is_empty() {
        return compile_layers(layers);
    }
    compile_layers_using(layers, |layers| {
        keyboard_config::compile_actions(layers, definitions, true)
    })
}

fn compile_layers_using(
    layers: &[Layer],
    compile: impl Fn(&[Layer]) -> Result<keyboard_config::Compiled, String>,
) -> mlua::Result<keyboard_config::Compiled> {
    if layers.len() > MAX_LAYERS {
        return Err(failure("keymap composition budget exceeded"));
    }
    if binding_count(layers) > MAX_BINDINGS {
        return Err(failure("keymap binding budget exceeded"));
    }
    compile(layers).map_err(|error| {
        let mut locations = Vec::new();
        for layer in layers {
            for (name, length) in [
                ("bind", layer.document.bind.len()),
                ("unbind", layer.document.unbind.len()),
                ("block", layer.document.block.len()),
            ] {
                for index in 0..length {
                    let location = layer.operation_source(name, index);
                    if error.contains(&location) {
                        locations.push(location);
                    }
                }
            }
        }
        if locations.is_empty() {
            locations.push("keymap composition".into());
        }
        let category = if error.contains("unknown action") {
            "unknown action"
        } else if error.contains("context") {
            "unknown or unsupported context/action combination"
        } else if error.contains("prefix conflict") {
            "sequence prefix conflict"
        } else if error.contains("ambiguous") {
            "conflicting equal-priority binding"
        } else if error.contains("condition") {
            "invalid condition"
        } else if error.contains("capability") {
            "invalid capability selector"
        } else if error.contains("count") {
            "invalid count declaration"
        } else if error.contains("argument") {
            "invalid action argument"
        } else {
            "invalid keyboard declaration"
        };
        failure(format!("{}: {category}", locations.join(" / ")))
    })
}

pub(crate) fn host_function<A, R, F>(lua: &Lua, function: F) -> mlua::Result<Function>
where
    A: FromLuaMulti,
    R: IntoLuaMulti,
    F: Fn(&Lua, A) -> mlua::Result<R> + MaybeSend + 'static,
{
    lua.create_function(move |lua, arguments: MultiValue| {
        A::from_lua_multi(arguments, lua)
            .and_then(|arguments| function(lua, arguments))
            .map_err(|error| {
                failure(format!(
                    "{}: {}",
                    origin(lua),
                    trusted_message(&error).unwrap_or("invalid typed configuration value")
                ))
            })
    })
}

fn string(value: Value) -> mlua::Result<String> {
    match value {
        Value::String(value) => Ok(value.to_str()?.to_owned()),
        _ => Err(failure("expected a string")),
    }
}

fn optional_table(table: &Table, key: &str) -> mlua::Result<Option<Table>> {
    match table.get::<Value>(key)? {
        Value::Nil => Ok(None),
        Value::Table(value) => Ok(Some(value)),
        _ => Err(failure(format!("{key}: expected a table"))),
    }
}

pub(crate) fn fields(table: &Table, allowed: &[&str]) -> mlua::Result<()> {
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, _) = pair?;
        let key = string(key)?;
        if !allowed.contains(&key.as_str()) {
            // Do not echo arbitrary source values or unknown keys into diagnostics.
            return Err(failure("unknown configuration field"));
        }
    }
    Ok(())
}

pub(crate) fn origin(lua: &Lua) -> String {
    for level in 0..12 {
        if let Some(Some(location)) = lua.inspect_stack(level, |debug| {
            let source = debug.source();
            let file = source.source.as_deref()?.strip_prefix('@')?;
            Some(match debug.current_line() {
                Some(line) => format!("{file}:{line}"),
                None => file.to_owned(),
            })
        }) {
            return location;
        }
    }
    "Lua configuration".into()
}

/// Strict primitive conversion with explicit cycle, depth and host-work bounds.
fn to_json(value: Value) -> mlua::Result<JsonValue> {
    fn convert(
        value: Value,
        depth: usize,
        active: &mut BTreeSet<usize>,
        items: &mut usize,
    ) -> mlua::Result<JsonValue> {
        *items += 1;
        if depth > 32 || *items > MAX_JSON_ITEMS {
            return Err(failure("configuration value exceeds structural limits"));
        }
        Ok(match value {
            Value::Nil => JsonValue::Null,
            Value::Boolean(value) => value.into(),
            Value::Integer(value) => value.into(),
            Value::Number(value) => {
                serde_json::Number::from_f64(value)
                    .map(JsonValue::Number)
                    .ok_or_else(|| failure("non-finite configuration number"))?
            },
            Value::String(value) => value.to_str()?.as_ref().into(),
            Value::Table(table) => {
                let address = table.to_pointer() as usize;
                if !active.insert(address) {
                    return Err(failure("cyclic configuration table"));
                }
                let mut object = Map::new();
                let mut sequence = BTreeMap::new();
                for pair in table.pairs::<Value, Value>() {
                    let (key, value) = pair?;
                    let value = convert(value, depth + 1, active, items)?;
                    match key {
                        Value::String(key) => {
                            object.insert(key.to_str()?.to_owned(), value);
                        },
                        Value::Integer(index) if index > 0 => {
                            sequence.insert(index, value);
                        },
                        _ => return Err(failure("configuration table has unsupported keys")),
                    }
                }
                active.remove(&address);
                if !sequence.is_empty() {
                    if !object.is_empty() || sequence.keys().copied().ne(1..=sequence.len() as i64)
                    {
                        return Err(failure(
                            "configuration array must have consecutive integer keys",
                        ));
                    }
                    JsonValue::Array(sequence.into_values().collect())
                } else if object.is_empty() &&
                    table
                        .metatable()
                        .is_some_and(|meta| meta.get::<bool>("__ode_sequence").unwrap_or(false))
                {
                    JsonValue::Array(Vec::new())
                } else {
                    JsonValue::Object(object)
                }
            },
            _ => return Err(failure("configuration contains an unsupported value")),
        })
    }
    convert(value, 0, &mut BTreeSet::new(), &mut 0)
}

fn decode<T: DeserializeOwned>(value: JsonValue, context: &str) -> mlua::Result<T> {
    serde_json::from_value(value)
        .map_err(|_| failure(format!("{context}: invalid fields or values")))
}

fn userdata<T: UserData + Clone + 'static>(value: Value) -> mlua::Result<T> {
    match value {
        Value::UserData(value) => Ok(value.borrow::<T>()?.clone()),
        _ => Err(failure("expected a typed ode.keys value")),
    }
}

fn action_record(context: &str, keys: JsonValue, value: ActionValue) -> JsonValue {
    match value.action {
        Some(action) => {
            let mut record =
                json!({"context":context,"keys":keys,"action":action,"when":value.when});
            if let Some(argument) = value.argument {
                record["argument"] = argument;
            }
            if let Some(count) = value.count {
                record["count"] = json!(count);
            }
            if let Some(capability) = value.capability {
                record["capability"] = capability.into();
            }
            record
        },
        None => json!({"context":context,"keys":keys,"when":value.when}),
    }
}

fn key_module(lua: &Lua) -> mlua::Result<Table> {
    let module = lua.create_table()?;
    module.set(
        "count",
        host_function(lua, |lua, options: Option<Table>| {
            let default = if let Some(options) = options {
                fields(&options, &["default"])?;
                options.get::<Option<i64>>("default")?.unwrap_or(1)
            } else {
                1
            };
            lua.create_userdata(CountValue(default))
        })?,
    )?;
    module.set(
        "action",
        host_function(lua, |lua, (name, argument): (String, Option<Value>)| {
            let mut action = ActionValue {
                action: Some(name),
                argument: None,
                count: None,
                when: BTreeMap::new(),
                capability: None,
            };
            match argument {
                None | Some(Value::Nil) => {},
                Some(Value::UserData(value)) => {
                    action.count = Some(crate::keyboard_config::CountConfig::Legacy(
                        crate::keyboard_config::Count { default: value.borrow::<CountValue>()?.0 },
                    ))
                },
                Some(value @ (Value::Integer(_) | Value::String(_))) => {
                    action.argument = Some(to_json(value)?)
                },
                _ => {
                    return Err(failure(
                        "action argument must be an integer, string or count descriptor",
                    ));
                },
            }
            lua.create_userdata(action)
        })?,
    )?;
    module.set(
        "when",
        host_function(lua, |lua, (conditions, action): (Table, AnyUserData)| {
            let mut action = action.borrow::<ActionValue>()?.clone();
            action.when = decode(to_json(Value::Table(conditions))?, "when")?;
            lua.create_userdata(action)
        })?,
    )?;
    module.set(
        "capability",
        host_function(lua, |lua, (capability, action): (String, AnyUserData)| {
            let mut action = action.borrow::<ActionValue>()?.clone();
            action.capability = Some(capability);
            lua.create_userdata(action)
        })?,
    )?;
    module.set(
        "block",
        host_function(lua, |lua, ()| {
            lua.create_userdata(ActionValue {
                action: None,
                argument: None,
                count: None,
                when: BTreeMap::new(),
                capability: None,
            })
        })?,
    )?;
    module.set("map", host_function(lua,|lua, table: Table| {
        let source = format!("{}: keys.map", origin(lua));
        let mut document = json!({"bind":[],"block":[]});
        let mut bindings = Vec::new();
        let mut blocks = Vec::new();
        // Array records support repeated contextual keys/conditions without Lua's
        // duplicate-key overwrite semantics. Map shorthand is also accepted.
        if table.raw_len() != 0 {
            let mut length = 0;
            for pair in table.clone().pairs::<Value, Value>() {
                let (key, _) = pair?;
                if !matches!(key, Value::Integer(index) if index > 0 && index <= table.raw_len() as i64) {
                    return Err(failure("keys.map cannot mix record and shorthand forms"));
                }
                length += 1;
            }
            if length != table.raw_len() {
                return Err(failure("keys.map records must be consecutive"));
            }
            for record in table.sequence_values::<Table>() {
                let record = record?;
                fields(&record, &["context", "keys", "action", "argument", "count", "capability", "when", "block"])?;
                let mut value = to_json(Value::Table(record))?;
                let block = value.as_object_mut().unwrap().remove("block").unwrap_or(false.into());
                if block == true {
                    blocks.push(value);
                } else if block == false {
                    bindings.push(value);
                } else {
                    return Err(failure("block must be boolean"));
                }
            }
        } else {
            let mut contexts = BTreeMap::new();
            for pair in table.pairs::<String, Table>() {
                let (context, values) = pair?;
                contexts.insert(context, values);
            }
            for (context, values) in contexts {
                let mut keys = BTreeMap::new();
                for pair in values.pairs::<String, Value>() {
                    let (key, value) = pair?;
                    keys.insert(key, userdata::<ActionValue>(value)?);
                }
                for (key, action) in keys {
                    let block = action.action.is_none();
                    let record = action_record(&context, json!([key]), action);
                    if block { blocks.push(record) } else { bindings.push(record) }
                }
            }
        }
        document["bind"] = bindings.into();
        document["block"] = blocks.into();
        let document: Document = decode(document, "keys.map")?;
        if document.bind.len() + document.block.len() > MAX_BINDINGS { return Err(failure("keymap binding budget exceeded")); }
        lua.create_userdata(KeySet(vec![Layer { source, document, origins: Default::default() }]))
    })?)?;
    module.set(
        "records",
        host_function(lua, |lua, table: Table| {
            let mut value = to_json(Value::Table(table))?;
            // Empty Lua sequence tables have no intrinsic array/object distinction.
            for name in ["bind", "unbind", "block"] {
                if value
                    .get(name)
                    .is_some_and(|value| value.as_object().is_some_and(Map::is_empty))
                {
                    value[name] = json!([]);
                }
            }
            let document = decode(value, "keys.records")?;
            lua.create_userdata(KeySet(vec![Layer {
                origins: Default::default(),
                source: format!("{}: keys.records", origin(lua)),
                document,
            }]))
        })?,
    )?;
    module.set(
        "unbind_action",
        host_function(lua, |lua, (context, action): (String, String)| {
            let document =
                decode(json!({"unbind":[{"context":context,"action":action}]}), "unbind_action")?;
            lua.create_userdata(KeySet(vec![Layer {
                origins: Default::default(),
                source: format!("{}: keys.unbind_action", origin(lua)),
                document,
            }]))
        })?,
    )?;
    module.set(
        "unbind",
        host_function(lua, |lua, record: Table| {
            let document = decode(json!({"unbind":[to_json(Value::Table(record))?]}), "unbind")?;
            lua.create_userdata(KeySet(vec![Layer {
                origins: Default::default(),
                source: format!("{}: keys.unbind", origin(lua)),
                document,
            }]))
        })?,
    )?;
    module.set(
        "compose",
        host_function(lua, |lua, values: MultiValue| {
            let mut layers = Vec::new();
            for value in values {
                layers.extend(userdata::<KeySet>(value)?.0);
                if layers.len() > MAX_LAYERS || binding_count(&layers) > MAX_BINDINGS {
                    return Err(failure("keymap composition budget exceeded"));
                }
            }
            lua.create_userdata(KeySet(layers))
        })?,
    )?;
    Ok(module)
}

fn environment_module(lua: &Lua) -> mlua::Result<Table> {
    let module = lua.create_table()?;
    module.set("os", std::env::consts::OS)?;
    module.set("arch", std::env::consts::ARCH)?;
    module.set(
        "getenv",
        host_function(lua, |_, name: String| {
            if name.is_empty() ||
                name.len() > 128 ||
                !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(failure("invalid environment variable name"));
            }
            Ok(std::env::var(name).ok())
        })?,
    )?;
    module.set(
        "hostname",
        host_function(lua, |_, ()| {
            #[cfg(unix)]
            {
                let mut buffer = [0u8; 256];
                // The host call writes at most the supplied bounded buffer length.
                if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0 {
                    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
                    return Ok(String::from_utf8_lossy(&buffer[..end]).into_owned());
                }
            }
            Ok(std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_default())
        })?,
    )?;
    Ok(module)
}

struct EvaluationState {
    directory: PathBuf,
    sources: Vec<PathBuf>,
    loading: BTreeSet<String>,
    bytes: usize,
}

fn read_source(path: &Path, state: &Rc<RefCell<EvaluationState>>) -> mlua::Result<String> {
    let metadata =
        std::fs::metadata(path).map_err(|_| failure("could not read configuration module"))?;
    if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES as u64 {
        return Err(failure("configuration source exceeds size limit or is not a file"));
    }
    let file =
        std::fs::File::open(path).map_err(|_| failure("could not read configuration source"))?;
    let mut source = String::new();
    file.take((MAX_SOURCE_BYTES + 1) as u64)
        .read_to_string(&mut source)
        .map_err(|_| failure("could not read configuration source"))?;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(failure("configuration source exceeds size limit"));
    }
    let mut state = state.borrow_mut();
    state.bytes += source.len();
    if state.bytes > MAX_TOTAL_SOURCE_BYTES || state.sources.len() >= MAX_MODULES {
        return Err(failure("configuration module budget exceeded"));
    }
    state.sources.push(path.to_owned());
    Ok(source)
}

fn runtime(
    path: &Path,
) -> mlua::Result<(Lua, Rc<RefCell<EvaluationState>>, declarations::Collector)> {
    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(MAX_LUA_MEMORY)?;
    crate::lua_actions::Budget::install(&lua)?;
    // pcall/xpcall could swallow instruction-limit errors indefinitely. Coroutines,
    // package/native loaders, OS/IO/debug libraries are never loaded.
    for name in [
        "dofile",
        "loadfile",
        "load",
        "collectgarbage",
        "print",
        "pcall",
        "xpcall",
    ] {
        lua.globals().set(name, Value::Nil)?;
    }
    let state = Rc::new(RefCell::new(EvaluationState {
        directory: path.parent().unwrap_or(Path::new(".")).to_owned(),
        sources: vec![],
        loading: BTreeSet::new(),
        bytes: 0,
    }));
    let cache = lua.create_table()?;
    let keys = key_module(&lua)?;
    let environment = environment_module(&lua)?;
    let (ode, collector) = declarations::install(&lua, keys)?;
    let keys = ode.get::<Table>("keys")?;
    let environment = collector.protect_module(&lua, environment, "ode.environment")?;
    cache.set("ode", ode)?;
    cache.set("ode.keys", keys)?;
    cache.set("ode.environment", environment)?;
    let require_state = state.clone();
    let require_phase = collector.clone();
    lua.globals().set(
        "require",
        host_function(&lua, move |lua, name: String| {
            let cached = cache.get::<Value>(name.as_str())?;
            if !matches!(cached, Value::Nil) {
                return Ok(cached);
            }
            if require_phase.is_sealed() {
                return Err(failure(
                    "local modules must be required during configuration evaluation",
                ));
            }
            if name.is_empty() ||
                name.len() > 128 ||
                !name.split('.').all(|part| {
                    !part.is_empty() &&
                        part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                })
            {
                return Err(failure("invalid local module name"));
            }
            let (directory, path) = {
                let state = require_state.borrow();
                let base = state.directory.join(name.replace('.', "/"));
                let file = base.with_extension("lua");
                let path = if file
                    .try_exists()
                    .map_err(|_| failure("could not inspect local configuration module"))?
                {
                    file
                } else {
                    base.join("init.lua")
                };
                (state.directory.clone(), path)
            };
            let path = path
                .canonicalize()
                .map_err(|_| failure("could not find local configuration module"))?;
            if !path.starts_with(&directory) {
                return Err(failure("configuration module is outside its root"));
            }
            {
                let mut state = require_state.borrow_mut();
                if !state.loading.insert(name.clone()) {
                    return Err(failure("cyclic configuration module dependency"));
                }
            }
            let source = read_source(&path, &require_state)?;
            let result = lua.load(source).set_name(format!("@{}", path.display())).eval::<Value>();
            require_state.borrow_mut().loading.remove(&name);
            let value = match result? {
                Value::Nil => Value::Boolean(true),
                value => value,
            };
            if !matches!(
                value,
                Value::Table(_) |
                    Value::UserData(_) |
                    Value::Function(_) |
                    Value::Boolean(_) |
                    Value::String(_) |
                    Value::Integer(_) |
                    Value::Number(_)
            ) {
                return Err(failure("unsupported local configuration module export"));
            }
            cache.set(name, value.clone())?;
            Ok(value)
        })?,
    )?;
    Ok((lua, state, collector))
}

/// Read a known schema path after structural scope validation.
fn setting_value(table: &Table, path: &str) -> mlua::Result<Value> {
    let mut value = Value::Table(table.clone());
    for part in path.split('.') {
        value = match value {
            Value::Nil => return Ok(Value::Nil),
            Value::Table(table) => table.get::<Value>(part)?,
            _ => return Err(failure("setting scope must be a table")),
        };
    }
    Ok(value)
}

fn validate_scope(table: &Table, scope: &str) -> mlua::Result<()> {
    if scope == "notifications" && table.contains_key("via")? {
        return Err(failure(
            "notifications.via was removed; use notifications.channels, e.g. channels = { 'terminal' }",
        ));
    }
    let allowed = crate::lua_schema::fields(scope);
    fields(table, &allowed)?;
    for field in allowed {
        let path = format!("{scope}.{field}");
        if crate::lua_schema::setting(&path).is_none() &&
            let Some(child) = optional_table(table, field)?
        {
            validate_scope(&child, &path)?;
        }
    }
    Ok(())
}

fn insert_setting(output: &mut Map<String, JsonValue>, path: &str, value: JsonValue) {
    let (head, tail) = path.split_once('.').unwrap_or((path, ""));
    if tail.is_empty() {
        output.insert(head.into(), value);
    } else {
        let child = output.entry(head).or_insert_with(|| json!({}));
        insert_setting(
            child.as_object_mut().expect("schema targets have object scopes"),
            tail,
            value,
        );
    }
}

fn preferences(table: &Table, context: &str) -> mlua::Result<Tunables> {
    let mut result = Map::new();
    for scope in ["messaging", "notifications", "navigation", "appearance"] {
        if let Some(value) = optional_table(table, scope)? {
            validate_scope(&value, scope)?;
            if scope == "notifications" {
                result.insert("notifications".into(), json!({}));
            }
        }
    }
    for setting in crate::lua_schema::settings().iter().filter(|setting| setting.profile) {
        if let value @ (Value::Boolean(_) |
        Value::Integer(_) |
        Value::Number(_) |
        Value::String(_) |
        Value::Table(_)) = setting_value(table, setting.path)?
        {
            let mut value = to_json(value)?;
            if setting.path == "notifications.channels" &&
                value.as_object().is_some_and(|table| table.is_empty())
            {
                value = json!([]);
            }
            crate::lua_schema::validate_setting(setting.path, &value, true).map_err(failure)?;
            insert_setting(
                &mut result,
                setting.target.strip_prefix("settings.").expect("preference target"),
                value,
            );
        } else if !matches!(setting_value(table, setting.path)?, Value::Nil) {
            return Err(failure(format!("{context}: invalid preference value")));
        }
    }
    decode(result.into(), context)
}

/// Lua can compute and copy ordinary tables without invoking a host helper. We know
/// explicit presence and the evaluation entry/scope, not an exact assignment module
/// or line. Typed keymap helpers separately retain their actual call-site origins.
fn remember_origin(
    table: &Table,
    field: &str,
    effective: &str,
    scope: &str,
    entry: &Path,
    output: &mut BTreeMap<String, String>,
) -> mlua::Result<()> {
    let value = table.get::<Value>(field)?;
    if matches!(value, Value::Nil) {
        return Ok(());
    }
    fn walk(
        value: Value,
        effective: &str,
        scope: &str,
        entry: &Path,
        output: &mut BTreeMap<String, String>,
        depth: usize,
        budget: &mut usize,
    ) -> mlua::Result<()> {
        *budget += 1;
        if depth > 32 || *budget > MAX_JSON_ITEMS {
            return Err(failure("provenance structure limit exceeded"));
        }
        if let Value::Table(table) = value {
            // A proxy declaration replaces the entire inherited proxy, including
            // omitted/empty authorization and header fields.
            if effective == "settings.proxy" {
                output.insert(
                    effective.into(),
                    format!(
                        "{}: {scope} (Lua value; assignment module/line unavailable)",
                        entry.display()
                    ),
                );
            }
            if table.raw_len() > 0 {
                output.insert(
                    effective.into(),
                    format!(
                        "{}: {scope} (Lua value; assignment module/line unavailable)",
                        entry.display()
                    ),
                );
                return Ok(());
            }
            for pair in table.pairs::<String, Value>() {
                let (key, value) = pair?;
                let normalized = if effective == "settings.proxy.headers" {
                    key.to_ascii_lowercase()
                } else {
                    key.clone()
                };
                walk(
                    value,
                    &format!("{effective}.{normalized}"),
                    &format!("{scope}.{key}"),
                    entry,
                    output,
                    depth + 1,
                    budget,
                )?;
            }
        } else if !matches!(value, Value::Nil) {
            output.insert(
                effective.into(),
                format!(
                    "{}: {scope} (Lua value; assignment module/line unavailable)",
                    entry.display()
                ),
            );
        }
        Ok(())
    }
    walk(value, effective, &format!("{scope}.{field}"), entry, output, 0, &mut 0)
}

fn preference_origins(
    table: &Table,
    scope: &str,
    entry: &Path,
) -> mlua::Result<BTreeMap<String, String>> {
    let mut output = BTreeMap::new();
    if let Some(messaging) = optional_table(table, "messaging")? {
        remember_origin(
            &messaging,
            "default_markup",
            "settings.default_markup",
            &format!("{scope}.messaging"),
            entry,
            &mut output,
        )?;
        for (name, send, display) in [
            ("typing_notices", "typing_notice_send", "typing_notice_display"),
            ("read_receipts", "read_receipt_send", "read_receipt_display"),
        ] {
            if let Some(values) = optional_table(&messaging, name)? {
                for (from, to) in [("send", send), ("display", display)] {
                    remember_origin(
                        &values,
                        from,
                        &format!("settings.{to}"),
                        &format!("{scope}.messaging.{name}"),
                        entry,
                        &mut output,
                    )?;
                }
            }
        }
    }
    if let Some(appearance) = optional_table(table, "appearance")? {
        remember_origin(
            &appearance,
            "accent",
            "settings.appearance.accent",
            &format!("{scope}.appearance"),
            entry,
            &mut output,
        )?;
    }
    if let Some(navigation) = optional_table(table, "navigation")? {
        remember_origin(
            &navigation,
            "scroll_lines",
            "settings.navigation.scroll_lines",
            &format!("{scope}.navigation"),
            entry,
            &mut output,
        )?;
    }
    if let Some(notifications) = optional_table(table, "notifications")? {
        for field in ["enabled", "channels", "show_message", "sound_hint"] {
            remember_origin(
                &notifications,
                field,
                &format!("settings.notifications.{field}"),
                &format!("{scope}.notifications"),
                entry,
                &mut output,
            )?;
        }
        remember_origin(
            &notifications,
            "name_format",
            "settings.username_display",
            &format!("{scope}.notifications"),
            entry,
            &mut output,
        )?;
    }
    Ok(output)
}

fn process_origins(root: &Table, entry: &Path) -> mlua::Result<BTreeMap<String, String>> {
    let mut output = BTreeMap::new();
    if let Some(storage) = optional_table(root, "storage")? {
        for (from, to) in [
            ("data_directory", "dirs.data"),
            ("cache_directory", "dirs.cache"),
            ("downloads_directory", "dirs.downloads"),
            ("new_vault_provider", "settings.security.provider"),
        ] {
            remember_origin(&storage, from, to, "storage", entry, &mut output)?;
        }
    }
    if let Some(network) = optional_table(root, "network")? {
        for (from, to) in [
            ("request_timeout", "settings.request_timeout"),
            ("sync_retry_delay_ms", "settings.sync_retry_delay_ms"),
            ("verify_tls", "settings.ssl_verify"),
            ("proxy", "settings.proxy"),
        ] {
            remember_origin(&network, from, to, "network", entry, &mut output)?;
        }
    }
    if let Some(events) = optional_table(root, "events")? {
        remember_origin(
            &events,
            "show_state_events",
            "settings.state_event_display",
            "events",
            entry,
            &mut output,
        )?;
    }
    for (from, to) in [
        ("logging", "logging"),
        ("cache", "settings.cache_policy"),
        ("history", "settings.history"),
    ] {
        remember_origin(root, from, to, "root", entry, &mut output)?;
    }
    remember_origin(root, "default_profile", "default_profile", "root", entry, &mut output)?;
    Ok(output)
}

fn profile(
    table: Table,
    id: &str,
    defaults: &Tunables,
    base_layers: &[Layer],
    default_origins: &BTreeMap<String, String>,
    entry: &Path,
    definitions: &[crate::lua_actions::Definition],
) -> mlua::Result<PreferenceProfile> {
    fields(&table, &[
        "label",
        "messaging",
        "notifications",
        "navigation",
        "appearance",
        "keys",
    ])?;
    let settings = preferences(&table, "profile preferences")?.merge(defaults.clone());
    let mut keyboard_layers = base_layers.to_vec();
    if let value @ Value::UserData(_) = table.get::<Value>("keys")? {
        keyboard_layers.extend(userdata::<KeySet>(value)?.0);
    } else if !matches!(table.get::<Value>("keys")?, Value::Nil) {
        return Err(failure("profile keys must be a typed keymap value"));
    }
    let keyboard = compile_layers_with_actions(&keyboard_layers, definitions)?;
    let mut origins = default_origins.clone();
    origins.extend(preference_origins(&table, &format!("profiles.{id}"), entry)?);
    remember_origin(&table, "label", "label", &format!("profiles.{id}"), entry, &mut origins)?;
    if !origins.contains_key("label") {
        origins.insert(
            "label".into(),
            format!("{}: profiles.{id} (label derived from profile ID)", entry.display()),
        );
    }
    Ok(PreferenceProfile {
        id: id.into(),
        label: table.get::<Option<String>>("label")?.unwrap_or_else(|| id.into()),
        settings,
        keyboard_layers,
        keyboard,
        origins,
    })
}

fn process(root: &Table, directory: &Path) -> mlua::Result<OdeConfig> {
    let mut output = Map::new();
    output.insert("settings".into(), json!({}));
    output.insert("dirs".into(), json!({}));
    for scope in [
        "storage", "network", "logging", "cache", "history", "events",
    ] {
        if let Some(table) = optional_table(root, scope)? {
            validate_scope(&table, scope)?;
        }
    }
    // Empty structured declarations have replacement semantics too. Preserve
    // them before projecting known leaves through the shared settings catalogue.
    for (scope, target) in [
        ("network.proxy", "settings.proxy"),
        ("cache", "settings.cache_policy"),
        ("history", "settings.history"),
        ("logging", "logging"),
    ] {
        if let value @ Value::Table(_) = setting_value(root, scope)? {
            insert_setting(&mut output, target, to_json(value)?);
        }
    }
    for setting in crate::lua_schema::settings()
        .iter()
        .filter(|setting| !setting.profile && setting.path != "default_profile")
    {
        let value = setting_value(root, setting.path)?;
        if matches!(value, Value::Nil) {
            continue;
        }
        let mut value = to_json(value)?;
        if setting.target.starts_with("dirs.") || setting.path == "logging.directory" {
            let raw = value.as_str().ok_or_else(|| failure("directory path must be a string"))?;
            let expanded =
                shellexpand::full(raw).map_err(|_| failure("unable to expand directory path"))?;
            value = directory.join(expanded.as_ref()).to_string_lossy().into_owned().into();
        }
        insert_setting(&mut output, setting.target, value);
    }
    let mut result = OdeConfig::default();
    result.dirs = Some(decode::<Directories>(output.remove("dirs").unwrap(), "storage")?);
    result.settings = Some(decode(output.remove("settings").unwrap(), "process policy")?);
    result.logging = output
        .remove("logging")
        .map(|value| decode(value, "logging"))
        .transpose()?;
    result.logging_values().map_err(failure)?;
    result.global_directories().map_err(failure)?;
    Ok(result)
}

fn assemble(root: Table, path: &Path, sources: Vec<PathBuf>) -> mlua::Result<Evaluated> {
    assemble_with_actions(root, path, sources, crate::lua_actions::Runtime::empty())
}

fn assemble_with_actions(
    root: Table,
    path: &Path,
    sources: Vec<PathBuf>,
    actions: Rc<crate::lua_actions::Runtime>,
) -> mlua::Result<Evaluated> {
    let definitions = actions.definitions();
    fields(&root, &[
        "default_profile",
        "storage",
        "network",
        "logging",
        "cache",
        "history",
        "events",
        "profile_defaults",
        "profiles",
    ])?;
    let process = process(&root, path.parent().unwrap_or(Path::new(".")))?;
    let origins = process_origins(&root, path)?;
    let default_origins = if let Some(defaults) = optional_table(&root, "profile_defaults")? {
        preference_origins(&defaults, "profile_defaults", path)?
    } else {
        BTreeMap::new()
    };
    let (defaults, base_layers) = if let Some(defaults) = optional_table(&root, "profile_defaults")?
    {
        fields(&defaults, &[
            "messaging",
            "notifications",
            "navigation",
            "appearance",
            "keys",
        ])?;
        let preferences = preferences(&defaults, "profile_defaults")?;
        let layers = match defaults.get::<Value>("keys")? {
            Value::Nil => vec![],
            value => userdata::<KeySet>(value)?.0,
        };
        (preferences, layers)
    } else {
        (Tunables::default(), vec![])
    };
    let mut profiles = BTreeMap::new();
    let default = PreferenceProfile {
        id: DEFAULT_PROFILE.into(),
        label: "Default".into(),
        settings: defaults.clone(),
        keyboard: compile_layers_with_actions(&base_layers, &definitions)?,
        keyboard_layers: base_layers.clone(),
        origins: default_origins.clone(),
    };
    profiles.insert(DEFAULT_PROFILE.into(), default);
    if let Some(values) = optional_table(&root, "profiles")? {
        for pair in values.pairs::<String, Table>() {
            let (id, table) = pair?;
            if id == DEFAULT_PROFILE || !crate::config::validate_profile_name(&id) {
                return Err(failure("invalid or reserved preference profile ID"));
            }
            if profiles.len() >= MAX_PROFILES {
                return Err(failure("too many preference profiles"));
            }
            let parsed =
                profile(table, &id, &defaults, &base_layers, &default_origins, path, &definitions)
                    .map_err(|error| {
                        failure(format!(
                            "profile {id}: {}",
                            trusted_message(&error)
                                .unwrap_or("invalid preferences or keymap declarations")
                        ))
                    })?;
            profiles.insert(id, parsed);
        }
    }
    let default_profile: Option<String> = root.get("default_profile")?;
    if default_profile.as_ref().is_some_and(|id| !profiles.contains_key(id)) {
        return Err(failure("default_profile refers to an unknown preference profile"));
    }
    Ok(Evaluated {
        process,
        default_profile,
        profiles,
        sources,
        origins,
        actions,
    })
}

/// Errors retain only a trusted source location and a static diagnostic category.
/// Runtime `error(...)`, syntax snippets and serde errors may contain secrets.
pub(crate) fn trusted_message(error: &mlua::Error) -> Option<&str> {
    match error {
        mlua::Error::ExternalError(error) => {
            error.downcast_ref::<ConfigurationError>().map(|error| error.0.as_str())
        },
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            trusted_message(cause)
        },
        _ => None,
    }
}

fn diagnostic(path: &Path, error: mlua::Error) -> String {
    let category = trusted_message(&error).unwrap_or(match &error {
        mlua::Error::SyntaxError { .. } => "Lua syntax error",
        mlua::Error::MemoryError(_) => "Lua memory limit exceeded",
        _ => "Lua evaluation or configuration validation failed",
    });
    format!("{}: {category}", path.display())
}

pub(crate) fn load(path: &Path) -> Result<Evaluated, String> {
    let path = path
        .canonicalize()
        .map_err(|_| format!("{}: could not read Lua configuration", path.display()))?;
    let (lua, state, collector) = runtime(&path).map_err(|error| diagnostic(&path, error))?;
    let source = read_source(&path, &state).map_err(|error| diagnostic(&path, error))?;
    let root = lua
        .load(source)
        .set_name(format!("@{}", path.display()))
        .eval::<Value>()
        .map_err(|error| diagnostic(&path, error))?;
    let root = collector.finish(&lua, root).map_err(|error| diagnostic(&path, error))?;
    let sources = state.borrow().sources.clone();
    let actions = collector.action_runtime(&lua).map_err(|error| diagnostic(&path, error))?;
    let mut evaluated = assemble_with_actions(root, &path, sources, actions)
        .map_err(|error| diagnostic(&path, error))?;
    collector.apply_origins(&mut evaluated);
    Ok(evaluated)
}

/// Validate generated/imported configuration before any publication or registry write.
pub(crate) fn evaluate_source(path: &Path, source: &str) -> Result<Evaluated, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!("{}: configuration source exceeds size limit", path.display()));
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|_| "Configuration source directory is unavailable.")?;
    let path = parent.join(path.file_name().ok_or("Configuration source needs a file name.")?);
    let (lua, state, collector) = runtime(&path).map_err(|error| diagnostic(&path, error))?;
    state.borrow_mut().bytes = source.len();
    state.borrow_mut().sources.push(path.clone());
    let root = lua
        .load(source)
        .set_name(format!("@{}", path.display()))
        .eval::<Value>()
        .map_err(|error| diagnostic(&path, error))?;
    let root = collector.finish(&lua, root).map_err(|error| diagnostic(&path, error))?;
    let sources = state.borrow().sources.clone();
    let actions = collector.action_runtime(&lua).map_err(|error| diagnostic(&path, error))?;
    let mut evaluated = assemble_with_actions(root, &path, sources, actions)
        .map_err(|error| diagnostic(&path, error))?;
    collector.apply_origins(&mut evaluated);
    Ok(evaluated)
}

pub(crate) fn builtins() -> Result<Evaluated, String> {
    let lua = Lua::new();
    assemble(
        lua.create_table().map_err(|_| "Could not create default configuration")?,
        Path::new("config.lua"),
        vec![],
    )
    .map_err(|error| diagnostic(Path::new("config.lua"), error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(directory: &Path, name: &str, source: &str) -> PathBuf {
        let path = directory.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, source).unwrap();
        path
    }

    #[test]
    fn declarations_resolve_forward_references_and_cache_side_effect_modules_once() {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "shared.lua",
            r#"
            local ode = require('ode')
            ode.keymap('shared', function(map)
                map:bind('message', 'alt+y', 'message.copy')
            end)
        "#,
        );
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local ode = require('ode')
            ode.set('network.request_timeout', 42)
            ode.set('messaging.typing_notices.send', false)
            ode.set('notifications.enabled', true)
            ode.set('notifications.enabled', false)
            ode.profile('c', function(profile)
                profile:use_keymaps('shared', 'a')
                profile:set('notifications.show_message', false)
            end)
            require('shared')
            require('shared')
            ode.keymap('a', function(map)
                map:unbind('composer', {action='composer.send'})
                map:bind('composer', 'enter', 'editor.newline')
                map:bind('composer', 'ctrl+enter', 'composer.send')
            end)
            ode.set('default_profile', 'c')
        "#,
        );
        let evaluated = load(&path).unwrap();
        assert_eq!(evaluated.sources.len(), 2);
        assert_eq!(evaluated.select(None).0, "c");
        assert_eq!(evaluated.process.settings.as_ref().unwrap().request_timeout, Some(42));
        let c = &evaluated.profiles["c"];
        assert_eq!(c.settings.typing_notice_send, Some(false));
        assert_eq!(c.settings.notifications.as_ref().unwrap().enabled, Some(false));
        assert_eq!(c.settings.notifications.as_ref().unwrap().show_message, Some(false));
        assert_eq!(c.keyboard_layers.len(), 2);
        assert!(c.keyboard_layers[0].source.contains("shared.lua"));
        assert_eq!(c.keyboard_layers[1].document.bind.len(), 2);
        assert_eq!(c.keyboard_layers[1].document.unbind.len(), 1);
        assert!(evaluated.profiles[DEFAULT_PROFILE].keyboard_layers.is_empty());
    }

    #[test]
    fn reusable_declarations_validate_without_assuming_builtin_prefixes_remain() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local ode = require('ode')
            ode.keymap('shared', function(map)
                map:unbind('message', {action='selection.first'})
            end)
            ode.keymap('a', function(map)
                map:bind('message', 'g', 'message.copy')
            end)
            ode.profile('c', function(profile)
                profile:use_keymaps('shared', 'a')
            end)
        "#,
        );
        assert!(load(&path).is_ok(), "prior unbind must resolve the inherited gg prefix");
        let source = std::fs::read_to_string(&path).unwrap().replace("'shared', 'a'", "'a'");
        write(directory.path(), "config.lua", &source);
        assert!(load(&path).is_err(), "full profiles must still validate inherited conflicts");
    }

    #[test]
    fn declarations_reject_mixed_models_unknown_references_and_invalid_inactive_profiles() {
        let directory = tempfile::tempdir().unwrap();
        for source in [
            "local o=require('ode'); o.set('notifications.enabled',false); return {}",
            "local o=require('ode'); o.profile('c',function(p) p:use_keymaps('missing') end)",
            "local o=require('ode'); o.keymap('a',function(m) end); o.keymap('a',function(m) end)",
            "local o=require('ode'); o.profile('c',function(p) end); o.profile('c',function(p) end)",
            "local o=require('ode'); o.profile('c',function(p) p:set('network.verify_tls',false) end)",
            "local o=require('ode'); o.set('messaging.unknown',true)",
            "local o=require('ode'); o.keymap('a',function(m) m:bind('unknown','x','message.copy') end); o.profile('inactive',function(p) p:use_keymaps('a') end)",
            "local o=require('ode'); o.keymap('a',function(m) m:bind('composer','alt+x','editor.newline'); m:bind('composer','alt+x','editor.newline') end); o.profile('inactive',function(p) p:use_keymaps('a') end)",
        ] {
            let path = write(directory.path(), "config.lua", source);
            assert!(load(&path).is_err(), "unexpected valid declaration candidate");
        }
        let path = write(
            directory.path(),
            "config.lua",
            "local o=require('ode'); o.set('notifications.enabled',false)",
        );
        assert!(load(&path).is_ok(), "a failed load must not leak its collector to a replacement");
    }

    #[test]
    fn helper_modules_export_scalars_and_directory_init_runs_once() {
        let directory = tempfile::tempdir().unwrap();
        write(directory.path(), "flag.lua", "flag_loads=(flag_loads or 0)+1; return false");
        write(directory.path(), "timeout/init.lua", "return 42");
        write(directory.path(), "markup.lua", "return 'plaintext'");
        write(directory.path(), "markup/init.lua", "return 'markdown'");
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local ode=require('ode')
            assert(require('flag')==false)
            assert(require('flag')==false and flag_loads==1)
            ode.set('network.request_timeout',require('timeout'))
            ode.set('messaging.default_markup',require('markup'))
        "#,
        );
        let evaluated = load(&path).unwrap();
        assert_eq!(evaluated.sources.len(), 4);
        assert_eq!(evaluated.process.settings.as_ref().unwrap().request_timeout, Some(42));
        assert_eq!(
            evaluated.profiles[DEFAULT_PROFILE].settings.default_markup,
            Some(crate::config::MarkupFormat::Plaintext)
        );
        write(directory.path(), "timeout/init.lua", "return require('timeout')");
        assert!(load(&path).err().unwrap().contains("cyclic"));
    }

    #[cfg(unix)]
    #[test]
    fn directory_modules_cannot_escape_root_through_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "init.lua", "return 42");
        std::os::unix::fs::symlink(outside.path(), directory.path().join("escape")).unwrap();
        let path = write(directory.path(), "config.lua", "local value=require('escape')");
        assert!(load(&path).err().unwrap().contains("outside its root"));
    }

    #[test]
    fn every_catalogue_setting_projects_to_its_typed_effective_target() {
        use mlua::LuaSerdeExt;

        use crate::lua_schema::Kind;
        let defaults = builtins().unwrap();
        let baseline = crate::config_inspect::effective_config(
            &defaults.apply_profile(DEFAULT_PROFILE).unwrap(),
        )
        .unwrap();
        for setting in crate::lua_schema::settings() {
            let pointer = format!("/{}", setting.target.replace('.', "/"));
            let before = baseline.pointer(&pointer).cloned().unwrap_or(JsonValue::Null);
            let value = match setting.path {
                "default_profile" => json!(DEFAULT_PROFILE),
                "appearance.accent" => json!("#123abc"),
                "network.proxy.url" => json!("http://127.0.0.1:9"),
                "network.proxy.auth" => json!("Bearer synthetic"),
                "network.proxy.headers" => json!({"X.Example":["one","two"]}),
                "logging.level" => json!("debug"),
                "cache.max_size" | "cache.max_file_size" | "cache.max_idle" => json!("unlimited"),
                "cache.cleanup_interval" => json!("disabled"),
                _ => {
                    match setting.kind {
                        Kind::Boolean => json!(!before.as_bool().unwrap()),
                        Kind::IntegerOrAuto { min, .. } => json!(min),
                        Kind::Integer { min, max } => {
                            json!(if before.as_u64() == Some(min) && min < max {
                                min + 1
                            } else {
                                min
                            })
                        },
                        Kind::Choices(choices) => {
                            json!(
                                choices
                                    .iter()
                                    .find(|choice| before.as_str() != Some(**choice))
                                    .unwrap()
                            )
                        },
                        Kind::String => json!("schema-test"),
                        Kind::Headers => unreachable!(),
                        Kind::Channels => json!(["terminal"]),
                    }
                },
            };
            let lua = Lua::new();
            let (ode, collector) = declarations::install(&lua, key_module(&lua).unwrap()).unwrap();
            ode.get::<Function>("set")
                .unwrap()
                .call::<()>((setting.path, lua.to_value(&value).unwrap()))
                .unwrap();
            let root = collector.finish(&lua, Value::Nil).unwrap();
            let evaluated = assemble(root, Path::new("config.lua"), vec![]).unwrap();
            if setting.path == "default_profile" {
                assert_eq!(evaluated.default_profile.as_deref(), Some(DEFAULT_PROFILE));
            } else {
                let effective = crate::config_inspect::effective_config(
                    &evaluated.apply_profile(DEFAULT_PROFILE).unwrap(),
                )
                .unwrap();
                assert_ne!(
                    effective.pointer(&pointer),
                    Some(&before),
                    "{} was accepted but did not affect its target",
                    setting.path
                );
            }
        }
    }

    #[test]
    fn notification_channels_are_copied_replaced_and_validated() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local ode = require('ode')
            local channels = {'terminal', 'bell'}
            ode.set('notifications.channels', channels)
            channels[1] = 'invalid'
            ode.profile('quiet', function(p) p:set('notifications.channels', {}) end)
            ode.profile('loud', function(p) end)
        "#,
        );
        let evaluated = load(&path).unwrap();
        assert!(
            evaluated.profiles["quiet"]
                .settings
                .clone()
                .values()
                .notifications
                .channels
                .names()
                .is_empty()
        );
        assert_eq!(
            evaluated.profiles["loud"]
                .settings
                .clone()
                .values()
                .notifications
                .channels
                .names(),
            vec!["terminal", "bell"]
        );
        for value in [
            "'terminal'",
            "{'terminal','terminal'}",
            "{[2]='terminal'}",
            "{[1]='terminal', other='bell'}",
            "{true}",
            "{'unknown'}",
        ] {
            let path = write(
                directory.path(),
                "config.lua",
                &format!("local ode = require('ode'); ode.set('notifications.channels', {value})"),
            );
            assert!(load(&path).is_err(), "{value}");
        }
        let path = write(
            directory.path(),
            "config.lua",
            "local ode = require('ode'); ode.set('notifications.via', 'bell')",
        );
        assert!(load(&path).err().unwrap().contains("notifications.via was removed"));
    }

    #[test]
    fn notification_raw_tables_reject_removed_via_and_allow_empty_channels() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            "return { profile_defaults = { notifications = { via = 'bell' } } }",
        );
        assert!(load(&path).err().unwrap().contains("notifications.via was removed"));
        let path = write(
            directory.path(),
            "config.lua",
            "return { profile_defaults = { notifications = { channels = {} } } }",
        );
        assert!(
            load(&path).unwrap().profiles[DEFAULT_PROFILE]
                .settings
                .clone()
                .values()
                .notifications
                .channels
                .names()
                .is_empty()
        );
    }

    #[test]
    fn appearance_accent_supports_tables_declarations_inheritance_and_reset() {
        use crate::config::AccentColor;
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r##"
            local ode = require('ode')
            ode.set('appearance.accent', '#123aBc')
            ode.profile('inherited', function(p) end)
            ode.profile('reset', function(p) p:set('appearance.accent', 'terminal') end)
            ode.profile('ansi', function(p) p:set('appearance.accent', 'bright-blue') end)
        "##,
        );
        let evaluated = load(&path).unwrap();
        assert_eq!(
            evaluated.profiles["inherited"].settings.clone().values().appearance.accent,
            AccentColor::Rgb(18, 58, 188)
        );
        assert_eq!(
            evaluated.profiles["reset"].settings.clone().values().appearance.accent,
            AccentColor::Terminal
        );
        assert_eq!(
            evaluated.profiles["ansi"].settings.clone().values().appearance.accent,
            AccentColor::Ansi(12)
        );
        assert!(
            evaluated.profiles["ansi"]
                .origins
                .contains_key("settings.appearance.accent")
        );
        let table = write(
            directory.path(),
            "table.lua",
            r##"return {profile_defaults={appearance={accent='red'}},profiles={custom={appearance={accent='#aabbcc'}}}}"##,
        );
        let evaluated = load(&table).unwrap();
        assert_eq!(
            evaluated.profiles["default"].settings.clone().values().appearance.accent,
            AccentColor::Ansi(1)
        );
        assert_eq!(
            evaluated.profiles["custom"].settings.clone().values().appearance.accent,
            AccentColor::Rgb(170, 187, 204)
        );
        for source in [
            "local o=require('ode'); o.set('appearance.accent','#123')",
            "local o=require('ode'); o.profile('bad',function(p) p:set('appearance.accent',42) end)",
            "return {profile_defaults={appearance={accent='purple'}}}",
            "return {profile_defaults={theme='old'}}",
        ] {
            let path = write(directory.path(), "invalid.lua", source);
            assert!(load(&path).is_err(), "invalid or retired appearance value accepted");
        }
    }

    #[test]
    fn navigation_preference_inherits_and_explicit_auto_resets_root_distance() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local ode = require('ode')
            ode.set('navigation.scroll_lines', 10)
            ode.profile('inherited', function(p) end)
            ode.profile('adaptive', function(p) p:set('navigation.scroll_lines', 'auto') end)
            ode.keymap('navigation', function(map)
                map:bind('room_list', 'j', 'selection.next')
                map:bind('room_list', 'alt+j', 'selection.next', {argument=4, count=false})
            end)
            ode.use_keymaps('navigation')
        "#,
        );
        let value = load(&path).unwrap();
        assert_eq!(
            value.profiles["inherited"]
                .settings
                .clone()
                .values()
                .navigation
                .scroll_lines
                .lines(),
            Some(10)
        );
        assert_eq!(
            value.profiles["adaptive"]
                .settings
                .clone()
                .values()
                .navigation
                .scroll_lines
                .lines(),
            None
        );
        assert!(
            value.profiles["adaptive"].origins["settings.navigation.scroll_lines"]
                .contains("config.lua:")
        );
        for invalid in ["0", "10001", "-1", "1.5", "true", "'private-canary'"] {
            let path = write(
                directory.path(),
                "config.lua",
                &format!("local o=require('ode'); o.set('navigation.scroll_lines', {invalid})"),
            );
            let error = load(&path).err().unwrap();
            assert!(error.contains("navigation.scroll_lines"), "{error}");
            assert!(!error.contains("private-canary"));
        }
    }

    #[test]
    fn typed_host_argument_errors_retain_the_callsite_and_redact_values() {
        let directory = tempfile::tempdir().unwrap();
        for source in [
            "local o=require('ode')\no.set({}, 'private-canary')",
            "local o=require('ode')\no.keymap('x',function(m)\n m:bind(false,'private-canary','editor.newline')\nend)",
            "local o=require('ode')\nlocal e=require('ode.environment')\ne.getenv({secret='private-canary'})",
        ] {
            let path = write(directory.path(), "config.lua", source);
            let error = load(&path).err().unwrap();
            let line = if source.contains("o.set") { 2 } else { 3 };
            assert!(error.contains(&format!("config.lua:{line}")), "{error}");
            assert!(!error.contains("private-canary"), "{error}");
        }
    }

    #[test]
    fn explicit_modules_compose_shared_maps_and_keep_profile_defaults_and_process_policy_separate()
    {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "keymaps/shared.lua",
            r#"
            local keys = require('ode.keys')
            return keys.map { message = { ['alt+y'] = keys.action('message.copy') } }
        "#,
        );
        write(
            directory.path(),
            "profiles/c.lua",
            r#"
            local keys = require('ode.keys')
            local shared = require('keymaps.shared')
            return {
                notifications = { enabled = false },
                keys = keys.compose(shared, keys.unbind_action('composer','composer.send'),
                    keys.map { composer = {
                        enter = keys.action('editor.newline'),
                        ['ctrl+enter'] = keys.action('composer.send'),
                    } }),
            }
        "#,
        );
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local keys = require('ode.keys')
            return {
                default_profile = 'c',
                network = { request_timeout = 42 },
                storage = { data_directory = 'account-data' },
                profile_defaults = {
                    messaging = { default_markup = 'plaintext', typing_notices = { send = false } },
                    notifications = { enabled = true, show_message = false },
                },
                profiles = {
                    c = require('profiles.c'),
                    d = { keys = keys.compose(require('keymaps.shared'),
                        keys.map { message = { ['g 3'] = keys.action('selection.move',3) } }) },
                },
            }
        "#,
        );
        let evaluated = load(&path).unwrap();
        assert_eq!(evaluated.sources.len(), 3);
        assert_eq!(evaluated.profiles.len(), 3);
        assert!(evaluated.process.profiles.is_empty());
        assert!(evaluated.process.default_profile.is_none());
        assert_eq!(evaluated.process.settings.as_ref().unwrap().request_timeout, Some(42));
        assert!(evaluated.process.settings.as_ref().unwrap().default_markup.is_none());
        assert_eq!(
            evaluated.process.dirs.as_ref().unwrap().data.as_deref(),
            Some(
                directory
                    .path()
                    .canonicalize()
                    .unwrap()
                    .join("account-data")
                    .to_str()
                    .unwrap()
            )
        );
        let c = &evaluated.profiles["c"];
        assert_eq!(c.settings.typing_notice_send, Some(false));
        assert_eq!(c.settings.notifications.as_ref().unwrap().enabled, Some(false));
        assert_eq!(c.settings.notifications.as_ref().unwrap().show_message, Some(false));
        assert_eq!(c.keyboard_layers.len(), 3);
        assert!(c.keyboard_layers[0].source.contains("keymaps/shared.lua"));
        assert_eq!(evaluated.profiles["d"].keyboard_layers.len(), 2);
        assert_eq!(
            evaluated.apply_profile("c").unwrap().settings.unwrap().request_timeout,
            Some(42)
        );
        assert_eq!(evaluated.select(Some("d")), ("d".into(), None));
        assert_eq!(evaluated.select(None), ("c".into(), None));
        assert!(evaluated.select(Some("removed")).1.is_some());
        assert!(!directory.path().join("account-data").exists());
    }

    #[test]
    fn count_condition_block_and_record_values_normalize_without_executing_widgets() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local keys = require('ode.keys')
            return { profiles = { navigation = { keys = keys.compose(
                keys.map { message = {
                    j = keys.action('selection.move',keys.count{default=1}),
                    ['alt+r'] = keys.when({failed_send=true},keys.action('message.send.retry')),
                    ['ctrl+d'] = keys.block(),
                } },
                keys.map {
                    { context='composer',keys={'alt+z'},action='editor.newline' },
                    { context='composer',keys={'alt+x'},block=true },
                },
                keys.records { unbind = { { context='composer',action='composer.send' } } }
            ) } } }
        "#,
        );
        let evaluated = load(&path).unwrap();
        let layers = &evaluated.profiles["navigation"].keyboard_layers;
        assert_eq!(layers.len(), 3);
        let movement = layers[0]
            .document
            .bind
            .iter()
            .find(|binding| binding.action == "selection.move")
            .unwrap();
        assert!(matches!(
            movement.count,
            Some(crate::keyboard_config::CountConfig::Legacy(crate::keyboard_config::Count {
                default: 1
            }))
        ));
        assert!(movement.argument.is_none());
        assert_eq!(layers[0].document.block.len(), 1);
        assert_eq!(layers[1].document.bind.len(), 1);
        assert_eq!(layers[1].document.block.len(), 1);
        assert_eq!(layers[2].document.unbind.len(), 1);
    }

    #[test]
    fn inactive_profile_invalid_types_unknown_contexts_and_duplicates_fail_at_startup() {
        let directory = tempfile::tempdir().unwrap();
        for source in [
            "return {default_profile='missing'}",
            "return {profiles={default={}}}",
            "return {profiles={inactive={network={verify_tls=false}}}}",
            "return {profiles={inactive={notifications={enabled='invalid'}}}}",
            "return {accounts={work={user_id='@a:example.org'}}}",
            "local k=require('ode.keys'); return {profiles={inactive={keys=k.map{unknown={x=k.action('message.copy')}}}}}",
            "local k=require('ode.keys'); return {profiles={inactive={keys=k.map{{context='composer',keys={'alt+z'},action='editor.newline'},{context='composer',keys={'alt+z'},action='editor.newline'}}}}}",
        ] {
            let path = write(directory.path(), "config.lua", source);
            assert!(load(&path).is_err(), "unexpected valid candidate");
        }
    }

    #[test]
    fn runtime_errors_are_redacted_and_disabled_libraries_cannot_escape_evaluation() {
        let directory = tempfile::tempdir().unwrap();
        for source in [
            "error('lua-secret-canary',0)",
            "error('profile lua-secret-canary',0)",
            "return {network={proxy={url='http://user:lua-secret-canary@host:999999'}}}",
            "os.execute('lua-secret-canary')",
            "io.open('lua-secret-canary','w')",
            "require('../lua-secret-canary')",
            "return {network={request_timeout=function() return 'lua-secret-canary' end}}",
        ] {
            let path = write(directory.path(), "config.lua", source);
            let error = load(&path).err().expect("invalid candidate");
            assert!(!error.contains("lua-secret-canary"), "{error}");
            assert!(error.contains("config.lua"));
        }
        let path = write(directory.path(), "config.lua", "while true do end");
        assert!(load(&path).err().unwrap().contains("execution limit"));
    }

    #[test]
    fn cycles_nonlocal_modules_and_structural_cycles_fail_without_account_side_effects() {
        let directory = tempfile::tempdir().unwrap();
        write(directory.path(), "a.lua", "return require('b')");
        write(directory.path(), "b.lua", "return require('a')");
        let path = write(directory.path(), "config.lua", "return require('a')");
        assert!(load(&path).err().unwrap().contains("cyclic"));
        let path =
            write(directory.path(), "config.lua", "local t={};t.loop=t;return {network={proxy=t}}");
        assert!(load(&path).is_err());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 3);
    }

    #[test]
    fn environment_computation_and_missing_config_defaults_need_no_registry() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(
            directory.path(),
            "config.lua",
            r#"
            local env=require('ode.environment')
            assert(type(env.hostname())=='string')
            assert(type(env.os)=='string')
            assert(type(env.arch)=='string')
            assert(env.getenv('ODE_UNDEFINED_LUA_CONFIG_TEST_VARIABLE')==nil)
            return {logging={level='off'}, profiles={quiet={notifications={enabled=false}}}}
        "#,
        );
        let evaluated = load(&path).unwrap();
        assert_eq!(evaluated.select(None), (DEFAULT_PROFILE.into(), None));
        let defaults = builtins().unwrap();
        assert_eq!(defaults.profiles.len(), 1);
        assert!(defaults.process.profiles.is_empty());
        assert!(defaults.sources.is_empty());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
