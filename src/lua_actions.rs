//! Deferred, bounded Lua actions. The VM never receives widget or account handles.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, Table, Value, VmState};

use crate::frontend::keyboard::Argument;
use crate::keyboard_config::Signature;
use crate::lua_config::{failure, fields, host_function, origin, trusted_message};

pub(crate) const MAX_TEXT_BYTES: usize = 32 * 1024;
const MAX_ACTIONS: usize = 64;
const ACTION_INSTRUCTIONS: u64 = 100_000;
const ACTION_TIME: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub(crate) struct Definition {
    pub id: String,
    pub title: String,
    pub description: String,
    pub context: String,
    pub signature: Signature,
    pub default_argument: Argument,
}

#[derive(Clone)]
pub(crate) struct Registered {
    pub definition: Definition,
    run: Function,
    origin: String,
}

impl Registered {
    pub(crate) fn parse(
        lua: &Lua,
        id: String,
        run: Function,
        options: Table,
    ) -> mlua::Result<Self> {
        fields(&options, &["title", "description", "context", "argument"])?;
        let suffix = id.strip_prefix("user.").unwrap_or("");
        if id.len() > 128 ||
            suffix.is_empty() ||
            !suffix.split('.').all(|part| {
                !part.is_empty() &&
                    part.as_bytes()[0].is_ascii_alphabetic() &&
                    part.bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            })
        {
            return Err(failure(
                "custom action IDs must start with user. and contain named ASCII segments",
            ));
        }
        let title: String = options.get("title")?;
        let description: String = options.get::<Option<String>>("description")?.unwrap_or_default();
        if title.trim().is_empty() || title.len() > 128 || description.len() > 512 {
            return Err(failure(
                "custom action title must be nonempty and at most 128 bytes; description at most 512 bytes",
            ));
        }
        let context: String = options.get("context")?;
        if context != "composer" {
            return Err(failure("custom Lua actions currently support only the composer context"));
        }
        let (signature, default_argument) = match options.get::<Value>("argument")? {
            Value::Nil => (Signature::None, Argument::None),
            Value::Table(argument) => {
                fields(&argument, &["type", "default", "min", "max"])?;
                match argument.get::<String>("type")?.as_str() {
                    "string" => {
                        if !matches!(argument.get::<Value>("min")?, Value::Nil) ||
                            !matches!(argument.get::<Value>("max")?, Value::Nil)
                        {
                            return Err(failure(
                                "string action arguments do not accept integer bounds",
                            ));
                        }
                        let Value::String(value) = argument.get::<Value>("default")? else {
                            return Err(failure(
                                "string action arguments require a string default",
                            ));
                        };
                        if value.as_bytes().len() > MAX_TEXT_BYTES {
                            return Err(failure("custom action argument exceeds text limit"));
                        }
                        (Signature::Text, Argument::Text(value.to_str()?.to_owned()))
                    },
                    "integer" => {
                        let Value::Integer(value) = argument.get::<Value>("default")? else {
                            return Err(failure(
                                "integer action arguments require an integer default",
                            ));
                        };
                        let bound = |name, fallback| {
                            match argument.get::<Value>(name)? {
                                Value::Nil => Ok(fallback),
                                Value::Integer(value) => Ok(value),
                                _ => Err(failure("custom action integer bounds must be integers")),
                            }
                        };
                        let min = bound("min", i64::MIN)?;
                        let max = bound("max", i64::MAX)?;
                        if min > max || !(min..=max).contains(&value) {
                            return Err(failure(
                                "custom action default is outside its integer bounds",
                            ));
                        }
                        (Signature::Integer { min, max }, Argument::Integer(value))
                    },
                    _ => {
                        return Err(failure(
                            "custom action argument type must be string or integer",
                        ));
                    },
                }
            },
            _ => return Err(failure("custom action argument declaration must be a table")),
        };
        Ok(Self {
            definition: Definition {
                id,
                title,
                description,
                context,
                signature,
                default_argument,
            },
            run,
            origin: origin(lua),
        })
    }
}

pub(crate) fn check_registration_count(count: usize) -> mlua::Result<()> {
    if count >= MAX_ACTIONS {
        Err(failure("too many custom Lua actions"))
    } else {
        Ok(())
    }
}

/// Shared instruction hook state, reset separately for startup and every invocation.
pub(crate) struct Budget {
    started: Cell<Instant>,
    instructions: Cell<u64>,
    action: Cell<bool>,
}

impl Budget {
    pub(crate) fn install(lua: &Lua) -> mlua::Result<Rc<Self>> {
        if let Some(budget) = lua.app_data_ref::<Rc<Self>>() {
            return Ok(budget.clone());
        }
        let budget = Rc::new(Self {
            started: Cell::new(Instant::now()),
            instructions: Cell::new(0),
            action: Cell::new(false),
        });
        let hook = budget.clone();
        lua.set_hook(HookTriggers::new().every_nth_instruction(1000), move |_, _| {
            let count = hook.instructions.get() + 1000;
            hook.instructions.set(count);
            let (limit, duration) = if hook.action.get() {
                (ACTION_INSTRUCTIONS, ACTION_TIME)
            } else {
                (2_000_000, Duration::from_secs(2))
            };
            if count > limit || hook.started.get().elapsed() > duration {
                return Err(failure(if hook.action.get() {
                    "custom action execution limit exceeded"
                } else {
                    "configuration execution limit exceeded"
                }));
            }
            Ok(VmState::Continue)
        })?;
        lua.set_app_data(budget.clone());
        Ok(budget)
    }

    fn check_action(&self) -> mlua::Result<()> {
        if self.instructions.get() > ACTION_INSTRUCTIONS ||
            self.started.get().elapsed() > ACTION_TIME
        {
            return Err(failure("custom action execution limit exceeded"));
        }
        Ok(())
    }

    fn begin_action(&self) {
        self.action.set(true);
        self.started.set(Instant::now());
        self.instructions.set(0);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    ComposerInsert(String),
}

type Verify = Rc<dyn Fn() -> mlua::Result<()>>;

pub(crate) struct Runtime {
    // Function/Table values use WeakLua; retain the owning VM explicitly.
    lua: Option<Lua>,
    budget: Option<Rc<Budget>>,
    registered: BTreeMap<String, Registered>,
    verify: Option<Verify>,
    invoking: Cell<bool>,
}

impl Runtime {
    pub(crate) fn empty() -> Rc<Self> {
        Rc::new(Self {
            lua: None,
            budget: None,
            registered: BTreeMap::new(),
            verify: None,
            invoking: Cell::new(false),
        })
    }

    pub(crate) fn new(
        lua: &Lua,
        actions: Vec<Registered>,
        verify: Verify,
    ) -> mlua::Result<Rc<Self>> {
        if actions.is_empty() {
            return Ok(Self::empty());
        }
        let budget = Budget::install(lua)?;
        Ok(Rc::new(Self {
            lua: Some(lua.clone()),
            budget: Some(budget),
            registered: actions
                .into_iter()
                .map(|action| (action.definition.id.clone(), action))
                .collect(),
            verify: Some(verify),
            invoking: Cell::new(false),
        }))
    }

    pub(crate) fn definitions(&self) -> Vec<Definition> {
        self.registered.values().map(|action| action.definition.clone()).collect()
    }

    pub(crate) fn invoke(&self, id: &str, argument: &Argument) -> Result<Vec<Effect>, String> {
        let action = self.registered.get(id).ok_or("Unknown custom Lua action.")?;
        let argument = if *argument == Argument::None {
            &action.definition.default_argument
        } else {
            argument
        };
        action.definition.signature.validate(argument)?;
        if matches!(argument, Argument::Text(text) if text.len() > MAX_TEXT_BYTES) {
            return Err("Custom action argument exceeds text limit.".into());
        }
        if self.invoking.replace(true) {
            return Err("Custom Lua actions cannot invoke recursively.".into());
        }
        let active = Rc::new(Cell::new(true));
        let _guard = InvocationGuard { invoking: &self.invoking, active: active.clone() };
        let lua = self.lua.as_ref().ok_or("Custom Lua action runtime is unavailable.")?;
        self.budget.as_ref().unwrap().begin_action();
        let state = Rc::new(RefCell::new(InvocationState { effects: Vec::new(), bytes: 0 }));
        let outcome = (|| -> mlua::Result<()> {
            let methods = lua.create_table()?;
            let insert_state = state.clone();
            let insert_active = active.clone();
            methods.set(
                "insert",
                host_function(lua, move |_, (_, text): (Table, Value)| {
                    if !insert_active.get() {
                        return Err(failure("composer action context has expired"));
                    }
                    let Value::String(text) = text else {
                        return Err(failure("composer insert expects a string"));
                    };
                    let bytes = text.as_bytes().len();
                    let mut state = insert_state.borrow_mut();
                    if state.bytes.saturating_add(bytes) > MAX_TEXT_BYTES ||
                        state.effects.len() >= 128
                    {
                        return Err(failure("composer action exceeds its insertion limit"));
                    }
                    let text = text.to_str()?.to_owned();
                    state.bytes += bytes;
                    state.effects.push(Effect::ComposerInsert(text));
                    Ok(())
                })?,
            )?;
            let composer = readonly_context(lua, methods)?;
            let methods = lua.create_table()?;
            methods.set("composer", composer.clone())?;
            let context = readonly_context(lua, methods)?;
            let value = match argument {
                Argument::None => Value::Nil,
                Argument::Integer(value) => Value::Integer(*value),
                Argument::Text(value) => Value::String(lua.create_string(value)?),
            };
            action.run.call::<()>((context.clone(), value))?;
            self.budget.as_ref().unwrap().check_action()?;
            if context.pairs::<Value, Value>().next().is_some() ||
                composer.pairs::<Value, Value>().next().is_some()
            {
                return Err(failure("custom action context properties are read-only"));
            }
            Ok(())
        })();
        // Audit/restore host proxies even if Lua failed before returning.
        let verification = self.verify.as_ref().map_or(Ok(()), |verify| verify());
        let outcome = outcome.and(verification);
        match outcome {
            Ok(()) => Ok(std::mem::take(&mut state.borrow_mut().effects)),
            Err(error) => {
                state.borrow_mut().effects.clear();
                let reason = trusted_message(&error).unwrap_or(match &error {
                    mlua::Error::MemoryError(_) => "Lua memory limit exceeded",
                    _ => "callback failed",
                });
                Err(format!("Lua action failed at {}: {reason}", action.origin))
            },
        }
    }
}

struct InvocationState {
    effects: Vec<Effect>,
    bytes: usize,
}

struct InvocationGuard<'a> {
    invoking: &'a Cell<bool>,
    active: Rc<Cell<bool>>,
}

impl Drop for InvocationGuard<'_> {
    fn drop(&mut self) {
        self.active.set(false);
        self.invoking.set(false);
    }
}

fn readonly_context(lua: &Lua, methods: Table) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.set("__index", methods)?;
    metatable.set("__metatable", false)?;
    metatable.set(
        "__newindex",
        host_function(lua, |_, _: (Value, Value, Value)| {
            Err::<(), _>(failure("custom action context properties are read-only"))
        })?,
    )?;
    proxy.set_metatable(Some(metatable))?;
    Ok(proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evaluate(source: &str) -> crate::lua_config::Evaluated {
        let directory = tempfile::tempdir().unwrap();
        crate::lua_config::evaluate_source(&directory.path().join("config.lua"), source).unwrap()
    }

    #[test]
    fn callbacks_are_deferred_and_retained_with_typed_defaults_and_override_bindings() {
        let evaluated = evaluate(
            r#"
            local ode=require('ode')
            local calls=0
            ode.action('user.insert',function(ctx,text)
                calls=calls+1
                ctx.composer:insert(tostring(calls)..text)
            end,{title='Insert',context='composer',argument={type='string',default=' default'}})
            ode.keymap('custom',function(map)
                map:bind('composer','alt+s','user.insert')
                map:bind('composer','alt+a','user.insert',{argument=' override'})
            end)
            ode.use_keymaps('custom')
        "#,
        );
        let runtime = evaluated.actions.clone();
        let rules = evaluated.profiles["default"].keyboard.rules();
        assert!(rules.iter().any(|rule| rule.argument == Argument::Text(" default".into())));
        assert!(
            rules
                .iter()
                .any(|rule| rule.argument == Argument::Text(" override".into()))
        );
        drop(evaluated);
        // A runtime cannot keep the original startup deadline: invocation may
        // occur much later, and every invocation receives a fresh budget.
        runtime
            .budget
            .as_ref()
            .unwrap()
            .started
            .set(Instant::now() - Duration::from_secs(10));
        assert_eq!(runtime.invoke("user.insert", &Argument::None).unwrap(), vec![
            Effect::ComposerInsert("1 default".into())
        ]);
        assert_eq!(
            runtime.invoke("user.insert", &Argument::Text(" override".into())).unwrap(),
            vec![Effect::ComposerInsert("2 override".into())]
        );
        assert!(runtime.invoke("user.insert", &Argument::Integer(1)).is_err());
    }

    #[test]
    fn custom_integer_bounds_reject_coercible_strings_and_fractions() {
        let root = tempfile::tempdir().unwrap();
        for (field, bound) in [
            ("min", "'1'"),
            ("min", "1.5"),
            ("max", "2.5"),
            ("max", "false"),
        ] {
            let source = format!(
                "local o=require('ode');o.action('user.x',function() end,{{title='X',context='composer',argument={{type='integer',default=2,{field}={bound}}}}})"
            );
            let result =
                crate::lua_config::evaluate_source(&root.path().join("config.lua"), &source);
            assert!(result.is_err());
        }
    }

    #[test]
    fn callback_failures_limits_and_expired_contexts_discard_effects_and_recover() {
        let evaluated = evaluate(
            r#"
            local ode=require('ode')
            local previous
            ode.action('user.fail',function(ctx)
                previous=ctx
                ctx.composer:insert('DISCARDED_INSERT')
                error('lua-runtime-private-canary')
            end,{title='Fail',context='composer'})
            ode.action('user.stale',function(ctx)
                previous.composer:insert('DISCARDED_STALE')
            end,{title='Stale',context='composer'})
            ode.action('user.loop',function(ctx) while true do end end,{title='Loop',context='composer'})
            ode.action('user.large',function(ctx) ctx.composer:insert(string.rep('x',32769)) end,{title='Large',context='composer'})
            ode.action('user.ok',function(ctx) ctx.composer:insert('ok') end,{title='Okay',context='composer'})
        "#,
        );
        for id in ["user.fail", "user.stale", "user.loop", "user.large"] {
            let error = evaluated.actions.invoke(id, &Argument::None).unwrap_err();
            assert!(error.starts_with("Lua action failed"), "{error}");
            assert!(!error.contains("lua-runtime-private-canary"));
            assert!(!error.contains("DISCARDED"));
            assert_eq!(evaluated.actions.invoke("user.ok", &Argument::None).unwrap(), vec![
                Effect::ComposerInsert("ok".into())
            ]);
        }
    }

    #[test]
    fn captured_contexts_are_expired_even_during_a_later_successful_callback() {
        let evaluated = evaluate(
            r#"
            local ode=require('ode')
            local old
            ode.action('user.capture',function(ctx) old=ctx;ctx.composer:insert('first') end,{title='Capture',context='composer'})
            ode.action('user.reuse',function(ctx) old.composer:insert('old') end,{title='Reuse',context='composer'})
        "#,
        );
        assert_eq!(evaluated.actions.invoke("user.capture", &Argument::None).unwrap(), vec![
            Effect::ComposerInsert("first".into())
        ]);
        assert!(
            evaluated
                .actions
                .invoke("user.reuse", &Argument::None)
                .unwrap_err()
                .contains("context has expired")
        );
    }

    #[test]
    fn declaration_api_is_sealed_and_raw_shadows_do_not_poison_later_actions() {
        let evaluated = evaluate(
            r#"
            local ode=require('ode')
            ode.action('user.declare',function(ctx)
                ctx.composer:insert('discarded')
                ode.set('notifications.enabled',true)
            end,{title='Declare',context='composer'})
            ode.action('user.raw',function(ctx)
                ctx.composer:insert('discarded')
                rawset(ode,'set',function() end)
                error('private-canary')
            end,{title='Raw',context='composer'})
            ode.action('user.ok',function(ctx) ctx.composer:insert('ok') end,{title='Okay',context='composer'})
        "#,
        );
        assert!(
            evaluated
                .actions
                .invoke("user.declare", &Argument::None)
                .unwrap_err()
                .contains("only available during evaluation")
        );
        assert!(evaluated.actions.invoke("user.raw", &Argument::None).is_err());
        assert_eq!(evaluated.actions.invoke("user.ok", &Argument::None).unwrap(), vec![
            Effect::ComposerInsert("ok".into())
        ]);
    }

    #[test]
    fn local_modules_cannot_be_loaded_for_the_first_time_from_an_action() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("later.lua"), "return 'not loaded'").unwrap();
        let source = r#"
            local ode=require('ode')
            ode.action('user.require',function(ctx)
                ctx.composer:insert(require('later'))
            end,{title='Require',context='composer'})
        "#;
        let evaluated =
            crate::lua_config::evaluate_source(&directory.path().join("config.lua"), source)
                .unwrap();
        assert!(
            evaluated
                .actions
                .invoke("user.require", &Argument::None)
                .unwrap_err()
                .contains("must be required during configuration evaluation")
        );
        assert_eq!(evaluated.sources.len(), 1);
    }

    #[test]
    fn invalid_inactive_custom_metadata_and_arguments_fail_before_activation() {
        let directory = tempfile::tempdir().unwrap();
        for source in [
            "local o=require('ode');o.action('builtin.overwrite',function() end,{title='No',context='composer'})",
            "local o=require('ode');o.action('user.a',function() end,{title='No',context='secret'})",
            "local o=require('ode');o.action('user.a',function() end,{title='No',context='composer',argument={type='string'}})",
            "local o=require('ode');o.action('user.a',function() end,{title='No',context='composer',argument={type='integer',default=4,min=5}})",
            "local o=require('ode');o.action('user.a',function() end,{title='No',context='composer'});o.action('user.a',function() end,{title='No',context='composer'})",
            "local o=require('ode');o.action('user.a',function() end,{title='No',context='composer',argument={type='string',default='x'}});o.keymap('a',function(m)m:bind('composer','alt+a','user.a',{argument=3})end)",
        ] {
            assert!(
                crate::lua_config::evaluate_source(&directory.path().join("config.lua"), source)
                    .is_err()
            );
        }
    }
}
