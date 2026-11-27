//! One OpenTUI sequence engine for the union of all focused native adapters.
//!
//! The global registry selects an Invocation without executing a widget operation.
//! Its owning adapter then revalidates availability and invokes the real native
//! operation. Prefixes are never replayed or simulated as keys in another map.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use opentui::input::KeyEvent;
use opentui::keymap::Disposer;

use super::super::keyboard::{self, Interaction, Invocation, Rule, canonical_key};
use super::Selection;

struct Engine {
    keyboard: keyboard::Keyboard,
    rules: Vec<Rule>,
    queued: Rc<RefCell<Option<Invocation>>>,
    _registrations: Vec<Disposer>,
}
struct EventSnapshot {
    origin: Interaction,
    key: KeyEvent,
    selected: Selection<Invocation>,
    explicit: bool,
}
thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static EVENT: RefCell<Option<EventSnapshot>> = const { RefCell::new(None) };
}

fn precedence(rule: &Rule, origin: &Interaction) -> (Option<usize>, bool, usize, u16) {
    (
        origin.path.iter().position(|context| context == &rule.context),
        keyboard::is_local_binding(rule),
        keyboard::condition_specificity(rule),
        rule.provider,
    )
}

/// Discovery and input select from the same canonical union. Equal-priority
/// competing operations have already been rejected by complete activation.
pub(crate) fn query_winners(origin: &Interaction) -> Vec<Rule> {
    let mut rules = super::query_all(origin);
    rules.sort_by(|a, b| {
        precedence(b, origin)
            .cmp(&precedence(a, origin))
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.action.cmp(&b.action))
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut seen = Vec::new();
    rules
        .into_iter()
        .filter(|rule| {
            let key = canonical_key(&rule.key).expect("catalogue contains validated bindings");
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        })
        .collect()
}

fn clone_selection(selection: &Selection<Invocation>) -> Selection<Invocation> {
    match selection {
        Selection::Action(invocation) => Selection::Action(invocation.clone()),
        Selection::Pending => Selection::Pending,
        Selection::Blocked => Selection::Blocked,
        Selection::Unavailable(reason) => Selection::Unavailable(reason.clone()),
        Selection::NoMatch => Selection::NoMatch,
    }
}

fn build_engine(rules: Vec<Rule>) -> Result<Engine, String> {
    let registry = keyboard::Registry::default();
    let queued = Rc::new(RefCell::new(None));
    let mut registrations = Vec::new();
    let actions: std::collections::BTreeSet<_> =
        rules.iter().filter_map(|rule| rule.action.clone()).collect();
    for action in actions {
        let output = queued.clone();
        registrations.push(registry.register(action.clone(), keyboard::Action {
            title: action,
            // The complete candidate was validated against its actual adapters.
            // The real adapter also validates arguments/availability on execution.
            validate: Rc::new(|_| Ok(())),
            available: Rc::new(super::invocation_availability),
            invoke: Rc::new(move |invocation| {
                *output.borrow_mut() = Some(invocation.clone());
                Ok(())
            }),
        })?);
    }
    let generation = keyboard::Generation::compile(&registry, rules.clone(), vec![])?;
    Ok(Engine {
        keyboard: keyboard::Keyboard::new(registry, generation),
        rules,
        queued,
        _registrations: registrations,
    })
}

fn resolve(key: &KeyEvent, origin: &Interaction) -> Selection<Invocation> {
    if let Err(reason) = super::ensure_current() {
        return Selection::Unavailable(reason);
    }
    let rules = query_winners(origin);
    ENGINE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_none_or(|engine| engine.rules != rules) {
            let engine = match build_engine(rules) {
                Ok(engine) => engine,
                Err(reason) => return Selection::Unavailable(reason),
            };
            *slot = Some(engine);
        }
        let engine = slot.as_mut().expect("engine initialized");
        engine.queued.borrow_mut().take();
        let result = engine.keyboard.dispatch(key, origin.clone(), Instant::now());
        let queued = engine.queued.borrow_mut().take();
        match (result, queued) {
            (keyboard::Dispatch::Unavailable(reason), _) => Selection::Unavailable(reason),
            (keyboard::Dispatch::Pending, _) => Selection::Pending,
            (_, Some(invocation)) => Selection::Action(invocation),
            (keyboard::Dispatch::Consumed, _) => Selection::Blocked,
            _ => Selection::NoMatch,
        }
    })
}

/// Root capture supplies the complete live context before the event reaches any
/// adapter. This is the sole key dispatch for an application event, including
/// branching chords whose actions belong to different native controls.
pub(crate) fn begin_event(key: &KeyEvent, origin: Interaction) {
    let selected = resolve(key, &origin);
    EVENT.with(|event| {
        *event.borrow_mut() = Some(EventSnapshot { origin, key: *key, selected, explicit: true })
    });
}

fn shared_local_surface(root: &Interaction, local: &Interaction) -> bool {
    if root.capabilities.contains("activatable") && local.capabilities.contains("activatable") {
        return true;
    }
    [
        "image",
        "video",
        "gallery",
        "secret",
        "unlock.secret",
        "room_list",
    ]
    .iter()
    .any(|surface| {
        root.path.iter().any(|context| context == surface) &&
            local.path.iter().any(|context| context == surface)
    })
}
fn matching_origin(snapshot: &EventSnapshot, local: &Interaction) -> bool {
    snapshot.explicit &&
        snapshot.origin.app_instance == local.app_instance &&
        snapshot.origin.instance == local.instance &&
        (local.instance != 0 || snapshot.origin == *local) &&
        (snapshot.origin.session == local.session ||
            shared_local_surface(&snapshot.origin, local))
}

/// Standalone controls without an application capture still dispatch one fresh
/// event per call. A temporary standalone origin never retargets a later call.
pub(crate) fn selection(key: &KeyEvent, local: Interaction) -> Selection<Invocation> {
    let cached = EVENT.with(|event| {
        event
            .borrow()
            .as_ref()
            .filter(|snapshot| snapshot.key == *key && matching_origin(snapshot, &local))
            .map(|snapshot| clone_selection(&snapshot.selected))
    });
    if let Some(selected) = cached {
        return selected;
    }
    let selected = resolve(key, &local);
    EVENT.with(|event| {
        *event.borrow_mut() = Some(EventSnapshot {
            origin: local,
            key: *key,
            selected: clone_selection(&selected),
            explicit: false,
        })
    });
    selected
}

/// Successful activation, paste, focus invalidation and registration changes all
/// invalidate the global prefix and cached event; failed validation calls neither.
pub(crate) fn cancel_pending() {
    EVENT.with(|event| *event.borrow_mut() = None);
    ENGINE.with(|engine| {
        if let Some(engine) = engine.borrow_mut().as_mut() {
            engine.keyboard.cancel_pending();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::{BindingSpec, SurfaceBindings, prepare_all};
    use super::*;

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            if let Ok(candidate) = prepare_all(&[], &[]) {
                let _ = candidate.activate();
            }
            cancel_pending();
        }
    }
    fn origin(context: &str, instance: u64) -> Interaction {
        Interaction {
            path: vec!["app".into(), "chat".into(), context.into()],
            instance,
            session: 42,
            ..Default::default()
        }
    }
    fn key(key: &str) -> KeyEvent {
        KeyEvent::from_shortcut(key).unwrap()
    }

    #[test]
    fn counts_share_capture_selection_and_cancel_on_successful_profile_activation() {
        let _reset = Reset;
        let surface =
            SurfaceBindings::new([BindingSpec::unbound("message", "selection.move", 0_i64)]);
        surface
            .set_argument_handler("selection.move", |argument| {
                match argument {
                    keyboard::Argument::Integer(value) if (1..=10000).contains(value) => Ok(*value),
                    _ => Err("expected a count".into()),
                }
            })
            .unwrap();
        let mut binding = Rule::new("message", "j", "selection.move");
        binding.argument = keyboard::Argument::Integer(1);
        binding.count = Some(keyboard::Count { default: Some(1), min: 1, max: 10000 });
        prepare_all(std::slice::from_ref(&binding), &[])
            .unwrap()
            .activate()
            .unwrap();
        let origin = origin("message", 91);
        begin_event(&key("3"), origin.clone());
        assert_eq!(surface.dispatch(&key("3"), origin.clone()), Selection::Pending);
        assert_eq!(surface.dispatch(&key("3"), origin.clone()), Selection::Pending);
        begin_event(&key("j"), origin.clone());
        assert_eq!(surface.dispatch(&key("j"), origin.clone()), Selection::Action(3));
        begin_event(&key("2"), origin.clone());
        assert_eq!(surface.dispatch(&key("2"), origin.clone()), Selection::Pending);
        prepare_all(&[binding], &[]).unwrap().activate().unwrap();
        begin_event(&key("j"), origin.clone());
        assert_eq!(surface.dispatch(&key("j"), origin), Selection::Action(1));
    }

    #[test]
    fn contextual_provider_winner_is_shared_by_capture_and_native_adapter() {
        let _reset = Reset;
        let capture =
            SurfaceBindings::new([
                BindingSpec::new("composer", "rooms.picker", "ctrl+p", 1).provider(1)
            ]);
        let editor =
            SurfaceBindings::new([BindingSpec::new("composer", "editor.move_left", "left", 2)]);
        let mut binding = Rule::new("composer", "ctrl+p", "editor.move_left");
        binding.provider = 2;
        prepare_all(&[binding], &[]).unwrap().activate().unwrap();
        let origin = origin("composer", 91);
        begin_event(&key("ctrl+p"), origin.clone());
        assert_eq!(capture.dispatch(&key("ctrl+p"), origin.clone()), Selection::NoMatch);
        assert_eq!(editor.dispatch(&key("ctrl+p"), origin.clone()), Selection::Action(2));
        assert!(query_winners(&origin).iter().any(|rule| {
            rule.key == "ctrl+p" && rule.action.as_deref() == Some("editor.move_left")
        }));
    }

    #[test]
    fn branches_sharing_a_prefix_can_invoke_different_native_adapters() {
        let _reset = Reset;
        // `gt` is OpenTUI's reserved greater-than alias, not a g,t chord.
        // Use an unambiguous textual sequence to test cross-adapter branching.
        assert_eq!(canonical_key("gt").unwrap().len(), 1);
        assert_eq!(canonical_key("gz").unwrap().len(), 2);
        let first = SurfaceBindings::new([BindingSpec::new("composer", "editor.undo", "gg", 1)]);
        let second = SurfaceBindings::new([BindingSpec::new("composer", "rooms.picker", "gz", 2)]);
        prepare_all(&[], &[]).unwrap().activate().unwrap();
        let origin = origin("composer", 91);
        begin_event(&key("g"), origin.clone());
        assert_eq!(first.dispatch(&key("g"), origin.clone()), Selection::Pending);
        begin_event(&key("z"), origin.clone());
        assert_eq!(first.dispatch(&key("z"), origin.clone()), Selection::NoMatch);
        assert_eq!(second.dispatch(&key("z"), origin.clone()), Selection::Action(2));
        begin_event(&key("g"), origin.clone());
        assert_eq!(second.dispatch(&key("g"), origin.clone()), Selection::Pending);
        begin_event(&key("g"), origin.clone());
        assert_eq!(first.dispatch(&key("g"), origin), Selection::Action(1));
    }

    #[test]
    fn a_temporary_standalone_origin_never_retargets_the_next_dispatch() {
        let _reset = Reset;
        let first = SurfaceBindings::new([BindingSpec::new("composer", "first", "x", 1)]);
        let second = SurfaceBindings::new([BindingSpec::new("room_list", "second", "x", 2)]);
        begin_event(&key("x"), origin("composer", 91));
        assert_eq!(second.dispatch(&key("x"), origin("room_list", 92)), Selection::Action(2));
        assert_eq!(first.dispatch(&key("x"), origin("composer", 91)), Selection::Action(1));
    }
    #[test]
    fn generic_activation_adapter_retains_semantic_root_context_across_session_adapters() {
        let _reset = Reset;
        let button =
            SurfaceBindings::new([
                BindingSpec::new("app", "control.activate", "enter", 1).capability("activatable")
            ]);
        let mut binding = Rule::new("image", "x", "control.activate");
        binding.capability = Some("activatable".into());
        binding.provider = 2;
        prepare_all(&[binding], &[]).unwrap().activate().unwrap();
        let root = Interaction {
            path: vec!["app".into(), "dialog".into(), "image".into()],
            capabilities: ["activatable".into()].into_iter().collect(),
            instance: 91,
            session: 42,
            ..Default::default()
        };
        begin_event(&key("x"), root);
        let local = Interaction {
            path: vec!["app".into()],
            capabilities: ["activatable".into()].into_iter().collect(),
            instance: 91,
            session: 7,
            ..Default::default()
        };
        assert_eq!(button.dispatch(&key("x"), local), Selection::Action(1));
    }
    #[test]
    fn specific_same_action_adapter_wins_over_coarse_capture_and_unavailable_does_not_fall_back() {
        let _reset = Reset;
        let coarse = SurfaceBindings::new([BindingSpec::new(
            "chat",
            "message.reactions.show",
            "alt+enter",
            "all",
        )]);
        let specific = SurfaceBindings::new([BindingSpec::new(
            "message.reaction",
            "message.reactions.show",
            "alt+enter",
            "filtered",
        )]);
        let coarse_checks = Rc::new(std::cell::Cell::new(0));
        let checks = coarse_checks.clone();
        coarse.set_availability(move |_, _| {
            checks.set(checks.get() + 1);
            Ok(())
        });
        let origin = Interaction {
            path: vec![
                "app".into(),
                "chat".into(),
                "timeline".into(),
                "message.reaction".into(),
            ],
            instance: 91,
            session: 42,
            ..Default::default()
        };
        begin_event(&key("alt+enter"), origin.clone());
        assert_eq!(coarse.dispatch(&key("alt+enter"), origin.clone()), Selection::NoMatch);
        assert_eq!(
            specific.dispatch(&key("alt+enter"), origin.clone()),
            Selection::Action("filtered")
        );
        assert_eq!(coarse_checks.get(), 0);
        specific.set_availability(|_, _| Err("Reaction target changed".into()));
        begin_event(&key("alt+enter"), origin.clone());
        assert_eq!(
            coarse.dispatch(&key("alt+enter"), origin),
            Selection::Unavailable("Reaction target changed".into())
        );
        assert_eq!(
            coarse_checks.get(),
            0,
            "coarse same-ID availability must not hide a specific failure"
        );
    }

    #[test]
    fn same_action_entity_adapter_can_own_toolbar_invocation_when_native_target_mismatches() {
        use opentui::prelude::{Container, Input, Text, Widget};
        use opentui::testing::TestApp;
        let _reset = Reset;
        let app = TestApp::new(40, 5);
        let input = Input::new(&app);
        let toolbar = Text::new(&app, "Send").focusable(true);
        app.root().add(&input).add(&toolbar);
        let native = SurfaceBindings::new([BindingSpec::new(
            "composer",
            "composer.send",
            "enter",
            "native",
        )
        .capability("editable")]);
        native.set_target(input.downgrade());
        native.set_app_instance(app.instance_id());
        let shared =
            SurfaceBindings::new([BindingSpec::new("chat", "composer.send", "x", "entity")]);
        shared.set_app_instance(app.instance_id());
        toolbar.focus();
        let origin = Interaction {
            app_instance: app.instance_id(),
            path: vec!["app".into(), "chat".into(), "composer".into()],
            instance: u64::from(toolbar.id()),
            ..Default::default()
        };
        begin_event(&key("x"), origin.clone());
        assert_eq!(native.dispatch(&key("x"), origin.clone()), Selection::NoMatch);
        assert_eq!(shared.dispatch(&key("x"), origin), Selection::Action("entity"));
    }

    #[test]
    fn cached_event_never_crosses_application_lifetimes_with_reused_control_identity() {
        let _reset = Reset;
        let _first = SurfaceBindings::new([BindingSpec::new("composer", "first", "x", 1)]);
        let second = SurfaceBindings::new([BindingSpec::new("room_list", "second", "x", 2)]);
        let first_origin = Interaction {
            app_instance: 1,
            capabilities: ["activatable".into()].into_iter().collect(),
            ..origin("composer", 91)
        };
        begin_event(&key("x"), first_origin);
        let second_origin = Interaction {
            app_instance: 2,
            capabilities: ["activatable".into()].into_iter().collect(),
            ..origin("room_list", 91)
        };
        assert_eq!(second.dispatch(&key("x"), second_origin), Selection::Action(2));
    }
    #[test]
    fn scoped_apps_validate_and_route_independently_while_wildcard_extensions_still_compete() {
        let _reset = Reset;
        let first = SurfaceBindings::new([BindingSpec::new("composer", "first", "x", 1)]);
        first.set_app_instance(1);
        let second = SurfaceBindings::new([BindingSpec::new("composer", "second", "x", 2)]);
        second.set_app_instance(2);
        prepare_all(&[], &[]).unwrap().activate().unwrap();
        let second_origin = Interaction { app_instance: 2, ..origin("composer", 91) };
        begin_event(&key("x"), second_origin.clone());
        assert_eq!(first.dispatch(&key("x"), second_origin.clone()), Selection::NoMatch);
        assert_eq!(second.dispatch(&key("x"), second_origin.clone()), Selection::Action(2));
        assert!(matches!(
            first.invoke("first", keyboard::Argument::None, second_origin),
            Selection::Unavailable(_)
        ));
        let _wildcard =
            SurfaceBindings::new([BindingSpec::new("composer", "extension.global", "x", 3)]);
        assert!(
            prepare_all(&[], &[]).is_err(),
            "wildcard defaults participate in every scoped generation"
        );
    }
}
