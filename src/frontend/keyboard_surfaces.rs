//! Typed operation adapter for controls whose native mutation must run with a live Cx.
//! The registry selects an operation; the surface performs it synchronously, without
//! keeping widgets or sensitive values in a command closure.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Instant;

use opentui::input::KeyEvent;
use opentui::keymap::Disposer;
use opentui::prelude::{
    App,
    EditorAction,
    Input,
    ScrollAction,
    ScrollBox,
    Select,
    SelectAction,
    Widget,
};

use super::keyboard::{self, Argument, Dispatch, Generation, Interaction, Removal, Rule};

type CatalogueQuery = Box<dyn Fn(&Interaction) -> Option<Vec<Rule>>>;
type PrepareEndpoint =
    Box<dyn Fn(&[Rule], &[Removal]) -> Result<Option<Box<dyn FnOnce()>>, String>>;
struct CatalogueEntry {
    query: CatalogueQuery,
    prepare: PrepareEndpoint,
    actions: BTreeSet<String>,
    contexts: BTreeSet<String>,
    action_contexts: BTreeMap<String, BTreeSet<String>>,
    defaults: Vec<Rule>,
    cancel: Box<dyn Fn()>,
}

fn supported_context(context: &str, bases: &BTreeSet<String>) -> bool {
    bases.iter().any(|base| keyboard::context_inherits(context, base))
}
#[derive(Clone, Default)]
struct ProviderState {
    rules: Vec<Rule>,
    removals: Vec<Removal>,
}
thread_local! {
    static CATALOGUE: RefCell<Vec<CatalogueEntry>> = RefCell::new(Vec::new());
    static PROVIDERS: RefCell<ProviderState> = RefCell::new(ProviderState::default());
}

/// Every candidate is compiled before any runtime or discovery entry changes.
/// Strong references in prepared commits retain their exact registration lifetime.
pub(super) struct PreparedSurfaces {
    commits: Vec<Box<dyn FnOnce()>>,
    providers: ProviderState,
}
impl PreparedSurfaces {
    pub fn activate(self) {
        for commit in self.commits {
            commit();
        }
        PROVIDERS.with(|providers| *providers.borrow_mut() = self.providers);
    }
}

pub(super) fn prepare_all(
    rules: &[Rule],
    removals: &[Removal],
) -> Result<PreparedSurfaces, String> {
    CATALOGUE.with(|catalogue| {
        let mut catalogue = catalogue.borrow_mut();
        catalogue.retain(|entry| (entry.query)(&Interaction::default()).is_some());
        for rule in rules {
            let supported = catalogue.iter().any(|entry| {
                match &rule.action {
                    Some(action) => {
                        entry
                            .action_contexts
                            .get(action)
                            .is_some_and(|bases| supported_context(&rule.context, bases))
                    },
                    None => supported_context(&rule.context, &entry.contexts),
                }
            });
            if !supported {
                return Err(format!("{}: unsupported action/context binding", rule.source));
            }
        }
        for removal in removals {
            if !catalogue.iter().any(|entry| entry.actions.contains(&removal.action)) {
                return Err(format!("{}: unknown action {}", removal.context, removal.action));
            }
        }
        // Validate the union, not just each endpoint: two independently valid
        // maps must not tie according to callback installation order.
        let union = keyboard::Registry::default();
        let mut registrations = Vec::new();
        let action_names: BTreeSet<_> =
            catalogue.iter().flat_map(|entry| entry.actions.iter().cloned()).collect();
        for name in action_names {
            registrations.push(union.register(name.clone(), keyboard::Action {
                title: name,
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(|_| Ok(())),
            })?);
        }
        let mut defaults = BTreeMap::new();
        for rule in catalogue.iter().flat_map(|entry| &entry.defaults) {
            let canonical = format!("{:?}", keyboard::canonical_key(&rule.key)?);
            let identity = (
                rule.context.clone(),
                rule.capability.clone(),
                rule.facts.clone(),
                rule.provider,
                canonical,
                rule.action.clone(),
                format!("{:?}", rule.argument),
            );
            defaults.entry(identity).or_insert_with(|| rule.clone());
        }
        let mut candidate: Vec<_> = defaults.into_values().collect();
        candidate.extend_from_slice(rules);
        Generation::compile(&union, candidate, removals.to_vec())?;
        let mut commits = Vec::new();
        for entry in catalogue.iter() {
            if let Some(commit) = (entry.prepare)(rules, removals)? {
                commits.push(commit);
            }
        }
        Ok(PreparedSurfaces {
            commits,
            providers: ProviderState { rules: rules.to_vec(), removals: removals.to_vec() },
        })
    })
}

pub(super) fn registered_actions() -> BTreeSet<String> {
    CATALOGUE.with(|catalogue| {
        catalogue
            .borrow()
            .iter()
            .flat_map(|entry| entry.actions.iter().cloned())
            .collect()
    })
}
pub(super) fn contexts() -> BTreeSet<String> {
    CATALOGUE.with(|catalogue| {
        catalogue
            .borrow()
            .iter()
            .flat_map(|entry| entry.contexts.iter().cloned())
            .collect()
    })
}

/// Cancel input across every live adapter when the application replaces an
/// account/entity under surviving controls, without changing semantic selectors.
pub(super) fn cancel_all_pending() {
    CATALOGUE.with(|catalogue| {
        for entry in catalogue.borrow().iter() {
            (entry.cancel)();
        }
    });
}

/// Query captured origin descriptors against all live surface generations. Weak
/// catalogue entries neither retain controls nor survive disposed UI sessions.
pub(super) fn query_all(origin: &Interaction) -> Vec<Rule> {
    CATALOGUE.with(|catalogue| {
        let mut rules = BTreeMap::new();
        catalogue.borrow_mut().retain(|entry| {
            let Some(effective) = (entry.query)(origin) else {
                return false;
            };
            for rule in effective {
                let identity = (
                    rule.context.clone(),
                    rule.key.clone(),
                    rule.action.clone(),
                    rule.facts.clone(),
                    rule.provider,
                );
                rules.entry(identity).or_insert(rule);
            }
            true
        });
        rules.into_values().collect()
    })
}

pub(super) struct BindingSpec<A> {
    pub context: &'static str,
    pub action: String,
    pub key: Option<String>,
    pub operation: A,
    pub facts: BTreeSet<String>,
    pub provider: u16,
}
impl<A> BindingSpec<A> {
    pub fn new(
        context: &'static str,
        action: impl Into<String>,
        key: impl Into<String>,
        operation: A,
    ) -> Self {
        Self {
            context,
            action: action.into(),
            key: Some(key.into()),
            operation,
            facts: BTreeSet::new(),
            provider: 0,
        }
    }
    pub fn unbound(context: &'static str, action: impl Into<String>, operation: A) -> Self {
        Self {
            context,
            action: action.into(),
            key: None,
            operation,
            facts: BTreeSet::new(),
            provider: 0,
        }
    }

    pub fn provider(mut self, provider: u16) -> Self {
        self.provider = provider;
        self
    }

    pub fn when(mut self, fact: impl Into<String>) -> Self {
        self.facts.insert(fact.into());
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Selection<A> {
    Action(A),
    Pending,
    Blocked,
    Unavailable(String),
    NoMatch,
}
impl<A> Selection<A> {
    pub fn operation(self) -> Option<A> {
        if let Self::Action(action) = self {
            Some(action)
        } else {
            None
        }
    }
    pub fn consumed(&self) -> bool {
        !matches!(self, Self::NoMatch)
    }
}

type OperationAvailability<A> = Rc<dyn Fn(&A, &keyboard::Invocation) -> Result<(), String>>;

struct Inner<A> {
    keyboard: keyboard::Keyboard,
    registry: keyboard::Registry,
    selected: Rc<RefCell<Option<A>>>,
    defaults: Vec<Rule>,
    availability: Rc<RefCell<OperationAvailability<A>>>,
    action_contexts: BTreeMap<String, BTreeSet<String>>,
    contexts: BTreeSet<String>,
    _registrations: Vec<Disposer>,
}
#[derive(Clone)]
pub(super) struct SurfaceBindings<A>(Rc<RefCell<Inner<A>>>);

impl<A: Clone + 'static> SurfaceBindings<A> {
    pub fn new(specs: impl IntoIterator<Item = BindingSpec<A>>) -> Self {
        let registry = keyboard::Registry::default();
        let selected = Rc::new(RefCell::new(None));
        let availability: Rc<RefCell<OperationAvailability<A>>> =
            Rc::new(RefCell::new(Rc::new(|_, _| Ok(()))));
        let mut operations: BTreeMap<String, BTreeMap<String, A>> = BTreeMap::new();
        let mut registrations = Vec::new();
        let mut rules = Vec::new();
        let mut declared_contexts = BTreeSet::new();
        let mut declared_actions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for spec in specs {
            declared_contexts.insert(spec.context.to_owned());
            declared_actions
                .entry(spec.action.clone())
                .or_default()
                .insert(spec.context.to_owned());
            operations
                .entry(spec.action.clone())
                .or_default()
                .entry(spec.context.into())
                .or_insert(spec.operation);
            if let Some(key) = spec.key {
                rules.push(Rule {
                    context: spec.context.into(),
                    capability: None,
                    facts: spec.facts,
                    key,
                    action: Some(spec.action.clone()),
                    argument: Argument::None,
                    provider: spec.provider,
                    source: format!("Rust defaults: {}", spec.action),
                });
            }
        }
        for (action, operations) in operations {
            let output = selected.clone();
            let operations = Rc::new(operations);
            let availability_operations = operations.clone();
            let check = availability.clone();
            registrations.push(
                registry
                    .register(action.clone(), keyboard::Action {
                        title: action,
                        validate: Rc::new(|argument| {
                            if *argument == Argument::None {
                                Ok(())
                            } else {
                                Err("This operation takes no arguments".into())
                            }
                        }),
                        available: Rc::new(move |invocation| {
                            let operation = invocation
                                .origin
                                .path
                                .iter()
                                .rev()
                                .find_map(|context| availability_operations.get(context))
                                .ok_or_else(|| {
                                    "The originating control is no longer available.".to_owned()
                                })?;
                            (check.borrow())(operation, invocation)
                        }),
                        invoke: Rc::new(move |invocation| {
                            let operation = invocation
                                .origin
                                .path
                                .iter()
                                .rev()
                                .find_map(|context| operations.get(context));
                            let Some(operation) = operation else {
                                return Err(
                                    "The originating control is no longer available.".into()
                                );
                            };
                            *output.borrow_mut() = Some(operation.clone());
                            Ok(())
                        }),
                    })
                    .expect("surface actions must be unique"),
            );
        }
        let defaults = rules.clone();
        let generation =
            Generation::compile(&registry, rules, vec![]).expect("surface defaults must validate");
        let inner = Rc::new(RefCell::new(Inner {
            keyboard: keyboard::Keyboard::new(registry.clone(), generation),
            registry,
            selected,
            defaults,
            availability,
            action_contexts: declared_actions.clone(),
            contexts: declared_contexts.clone(),
            _registrations: registrations,
        }));
        let actions: BTreeSet<_> = inner
            .borrow()
            .registry
            .actions()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let contexts = declared_contexts;
        let action_contexts = declared_actions;
        let weak = Rc::downgrade(&inner);
        let query = Box::new(move |origin: &Interaction| {
            let inner = weak.upgrade()?;
            let rules = inner.borrow().keyboard.effective(origin).into_iter().cloned().collect();
            Some(rules)
        });
        let weak = Rc::downgrade(&inner);
        let prepare: PrepareEndpoint = Box::new(move |rules, removals| {
            let Some(inner) = weak.upgrade() else {
                return Ok(None);
            };
            let candidate = {
                let active = inner.borrow();
                let actions: BTreeSet<_> =
                    active.registry.actions().into_iter().map(|(name, _)| name).collect();
                let action_contexts = &active.action_contexts;
                let contexts = &active.contexts;
                let mut candidate = active.defaults.clone();
                candidate.extend(
                    rules
                        .iter()
                        .filter(|rule| {
                            match &rule.action {
                                Some(action) => {
                                    action_contexts.get(action).is_some_and(|bases| {
                                        supported_context(&rule.context, bases)
                                    })
                                },
                                None => supported_context(&rule.context, &contexts),
                            }
                        })
                        .cloned(),
                );
                let removals = removals
                    .iter()
                    .filter(|removal| actions.contains(&removal.action))
                    .cloned()
                    .collect();
                Generation::compile(&active.registry, candidate, removals)?
            };
            Ok(Some(Box::new(move || inner.borrow_mut().keyboard.replace(candidate))))
        });
        // Providers remain in force when a modal/control is created after activation.
        PROVIDERS.with(|providers| {
            let providers = providers.borrow();
            if !providers.rules.is_empty() || !providers.removals.is_empty() {
                if let Some(commit) = prepare(&providers.rules, &providers.removals)
                    .expect("active provider must support a new surface")
                {
                    commit();
                }
            }
        });
        let weak = Rc::downgrade(&inner);
        let cancel = Box::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.borrow_mut().keyboard.cancel_pending();
            }
        });
        CATALOGUE.with(|catalogue| {
            catalogue.borrow_mut().push(CatalogueEntry {
                query,
                prepare,
                actions,
                contexts,
                action_contexts,
                defaults: inner.borrow().defaults.clone(),
                cancel,
            })
        });
        Self(inner)
    }

    /// Availability stays live without exposing native widgets to the registry.
    pub fn set_availability(
        &self,
        check: impl Fn(&A, &keyboard::Invocation) -> Result<(), String> + 'static,
    ) {
        *self.0.borrow().availability.borrow_mut() = Rc::new(check);
    }

    pub fn availability(&self, action: &str, origin: Interaction) -> Result<(), String> {
        self.0.borrow().registry.availability(&keyboard::Invocation {
            action: action.into(),
            argument: Argument::None,
            target: origin.target.clone(),
            origin,
        })
    }

    pub fn dispatch(&self, key: &KeyEvent, interaction: Interaction) -> Selection<A> {
        let mut inner = self.0.borrow_mut();
        inner.selected.borrow_mut().take();
        let result = inner.keyboard.dispatch(key, interaction, Instant::now());
        let selected = inner.selected.borrow_mut().take();
        match (result, selected) {
            (Dispatch::Unavailable(reason), _) => Selection::Unavailable(reason),
            (Dispatch::Pending, _) => Selection::Pending,
            (_, Some(operation)) => Selection::Action(operation),
            (Dispatch::Consumed, _) => Selection::Blocked,
            _ => Selection::NoMatch,
        }
    }

    pub fn replace(&self, rules: Vec<Rule>, removals: Vec<Removal>) -> Result<(), String> {
        let mut inner = self.0.borrow_mut();
        let candidate = Generation::compile(&inner.registry, rules, removals)?;
        inner.keyboard.replace(candidate);
        Ok(())
    }

    pub fn synchronize(&self, interaction: Interaction) {
        self.0.borrow_mut().keyboard.synchronize(interaction);
    }

    pub fn cancel_pending(&self) {
        self.0.borrow_mut().keyboard.cancel_pending();
    }

    pub fn effective(&self, origin: &Interaction) -> Vec<Rule> {
        self.0.borrow().keyboard.effective(origin).into_iter().cloned().collect()
    }
}

/// Native defaults are imported as Rust rules and then removed from the widget,
/// so removal never uncovers a second editing keymap. Text and paste remain native.
pub(super) fn bind_input(
    app: &App,
    input: &Input,
    context: &'static str,
) -> SurfaceBindings<EditorAction> {
    let instance = u64::from(input.id());
    let session = u64::from(app.root().id());
    bind_input_with_origin(app, input, context, move |_| {
        Interaction {
            path: vec![context.into()],
            instance,
            session,
            ..Default::default()
        }
    })
}

pub(super) fn bind_input_with_origin(
    _app: &App,
    input: &Input,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<EditorAction> {
    let map = Input::default_keymap()
        .bind("ctrl+z", EditorAction::Undo)
        .bind("ctrl+shift+z", EditorAction::Redo);
    let specs = map.iter().map(|(key, operation)| {
        BindingSpec::new(context, editor_action_name(operation), key.to_string(), operation)
    });
    let specs = specs.chain(std::iter::once(BindingSpec::unbound(
        context,
        "editor.paste",
        EditorAction::Paste,
    )));
    let bindings = SurfaceBindings::new(specs);
    input.set_keymap(opentui::input::Keymap::new());
    let control = input.clone();
    let input_bindings = bindings.clone();
    input.on_paste(move |_, _| input_bindings.cancel_pending());
    let input_bindings = bindings.clone();
    input.on_focus(move |_, _| input_bindings.cancel_pending());
    let input_bindings = bindings.clone();
    input.on_key(move |cx, key| {
        let selection = input_bindings.dispatch(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action(operation) = selection {
                control.perform(operation);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

pub(super) fn editor_action_name(action: EditorAction) -> String {
    let debug = format!("{action:?}");
    let mut name = String::from("editor.");
    for (index, character) in debug.chars().enumerate() {
        if index > 0 && character.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(character.to_ascii_lowercase());
    }
    name
}

/// Move the entire current native Select map into the configurable foundation.
/// Installing this once after surface setup retains local Rust default additions.
pub(super) fn bind_select(
    app: &App,
    select: &Select,
    context: &'static str,
) -> SurfaceBindings<SelectAction> {
    let instance = u64::from(select.id());
    let session = u64::from(app.root().id());
    bind_select_with_origin(app, select, context, move |_| {
        Interaction {
            path: vec![context.into()],
            instance,
            session,
            ..Default::default()
        }
    })
}

pub(super) fn bind_select_with_origin(
    _app: &App,
    select: &Select,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<SelectAction> {
    let map = select.keymap();
    let specs = map.iter().map(|(key, operation)| {
        BindingSpec::new(context, select_action_name(operation), key.to_string(), operation)
    });
    let bindings = SurfaceBindings::new(specs);
    select.set_keymap(opentui::input::Keymap::new());
    let control = select.clone();
    let select_bindings = bindings.clone();
    select.on_focus(move |_, _| select_bindings.cancel_pending());
    let select_bindings = bindings.clone();
    select.on_key(move |cx, key| {
        let selection = select_bindings.dispatch(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action(operation) = selection {
                control.perform(operation);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

pub(super) fn bind_scroll_with_origin(
    _app: &App,
    scroll: &ScrollBox,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<ScrollAction> {
    let map = scroll.keymap();
    let specs = map.iter().map(|(key, operation)| {
        BindingSpec::new(context, scroll_action_name(operation), key.to_string(), operation)
    });
    let bindings = SurfaceBindings::new(specs);
    scroll.set_keymap(opentui::input::Keymap::new());
    let control = scroll.clone();
    let scroll_bindings = bindings.clone();
    scroll.on_focus(move |_, _| scroll_bindings.cancel_pending());
    let scroll_bindings = bindings.clone();
    scroll.on_key(move |cx, key| {
        let selection = scroll_bindings.dispatch(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action(operation) = selection {
                control.perform(operation);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

pub(super) fn bind_scroll(
    app: &App,
    scroll: &ScrollBox,
    context: &'static str,
) -> SurfaceBindings<ScrollAction> {
    let instance = u64::from(scroll.id());
    let session = u64::from(app.root().id());
    bind_scroll_with_origin(app, scroll, context, move |_| {
        Interaction {
            path: vec![context.into()],
            instance,
            session,
            ..Default::default()
        }
    })
}

pub(super) fn scroll_action_name(action: ScrollAction) -> &'static str {
    match action {
        ScrollAction::Up => "scroll.native_up",
        ScrollAction::Down => "scroll.native_down",
        ScrollAction::Left => "scroll.native_left",
        ScrollAction::Right => "scroll.native_right",
        ScrollAction::PageUp => "scroll.native_page_up",
        ScrollAction::PageDown => "scroll.native_page_down",
        ScrollAction::Top => "scroll.top",
        ScrollAction::Bottom => "scroll.bottom",
    }
}

pub(super) fn select_action_name(action: SelectAction) -> &'static str {
    match action {
        SelectAction::MoveUp => "selection.previous",
        SelectAction::MoveDown => "selection.next",
        SelectAction::MoveUpFast => "selection.previous_fast",
        SelectAction::MoveDownFast => "selection.next_fast",
        SelectAction::PageUp => "selection.page_up",
        SelectAction::PageDown => "selection.page_down",
        SelectAction::First => "selection.first",
        SelectAction::Last => "selection.last",
        SelectAction::SelectCurrent => "control.activate",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_named_operation_uses_the_matching_context_adapter() {
        let bindings = SurfaceBindings::new([
            BindingSpec::new("login.accounts", "selection.next", "down", 1),
            BindingSpec::new("login.methods", "selection.next", "right", 2),
        ]);
        let origin = |context: &str| {
            Interaction {
                path: vec!["login".into(), context.into()],
                ..Default::default()
            }
        };
        assert_eq!(
            bindings.dispatch(&KeyEvent::from_shortcut("down").unwrap(), origin("login.accounts")),
            Selection::Action(1)
        );
        assert_eq!(
            bindings.dispatch(&KeyEvent::from_shortcut("right").unwrap(), origin("login.methods")),
            Selection::Action(2)
        );
    }
}
