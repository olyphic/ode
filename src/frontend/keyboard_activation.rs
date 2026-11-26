//! Actual-widget coverage of the cross-surface generation transaction.
use opentui::prelude::*;
use opentui::testing::TestApp;

use super::keyboard::{Argument, Interaction, Removal, Rule};
use super::keyboard_surfaces::{
    BindingSpec,
    SurfaceBindings,
    bind_input,
    bind_input_with_origin,
    ensure_current,
    prepare_all,
    query_all,
};

struct ResetProviders;
impl Drop for ResetProviders {
    fn drop(&mut self) {
        if let Ok(candidate) = prepare_all(&[], &[]) {
            let _ = candidate.activate();
        }
    }
}

fn origin(context: &str) -> Interaction {
    Interaction { path: vec![context.into()], ..Default::default() }
}
fn override_rule(context: &str) -> Rule {
    let mut rule = Rule::new(context, "alt+q", "editor.line_home");
    rule.provider = 1;
    rule.source = "test Rust provider".into();
    rule
}
fn removal(context: &str) -> Removal {
    Removal {
        context: context.into(),
        provider: 1,
        action: Some("editor.line_home".into()),
        key: Some("ctrl+a".into()),
    }
}

#[test]
fn complete_candidate_failure_retains_both_widget_maps_and_discovery() {
    let _reset = ResetProviders;
    let app = TestApp::new(60, 8);
    let first = Input::new(&app);
    let second = Input::new(&app);
    app.root().add(&first).add(&second);
    let _first_bindings = bind_input(&app, &first, "room_search");
    let _second_bindings = bind_input(&app, &second, "dialog.query");
    prepare_all(&[override_rule("room_search"), override_rule("dialog.query")], &[
        removal("room_search"),
        removal("dialog.query"),
    ])
    .unwrap()
    .activate()
    .unwrap();
    let query_origin = Interaction {
        app_instance: app.instance_id(),
        instance: u64::from(first.id()),
        ..origin("room_search")
    };
    let before = query_all(&query_origin)
        .into_iter()
        .map(|rule| (rule.key, rule.action))
        .collect::<Vec<_>>();
    let mut invalid = override_rule("dialog.query");
    invalid.argument = Argument::Integer(9);
    assert!(prepare_all(&[override_rule("room_search"), invalid], &[]).is_err());
    assert!(
        before.iter().any(|(key, _)| key == "alt+q"),
        "the focused Input is present in discovery"
    );
    let after = query_all(&query_origin)
        .into_iter()
        .map(|rule| (rule.key, rule.action))
        .collect::<Vec<_>>();
    assert_eq!(before, after, "failed complete validation preserves discovery");
    // A control opened after a failed replacement inherits the previous active
    // provider generation, rather than resurrecting hidden native defaults.
    let late = Input::new(&app);
    app.root().add(&late);
    let _late_bindings = bind_input(&app, &late, "room_search");
    for input in [&first, &second, &late] {
        input.set_value("abc");
        input.focus();
        app.press("end");
        app.press("alt+q");
        app.type_text("X");
        assert_eq!(input.value(), "Xabc", "both prior engine/native adapters remain usable");
        assert_eq!(
            input.keymap().iter().count(),
            0,
            "native defaults cannot restore removed bindings"
        );
    }
    prepare_all(&[], &[]).unwrap().activate().unwrap();
    first.set_value("abc");
    first.focus();
    app.press("end");
    app.press("ctrl+a");
    app.type_text("Y");
    assert_eq!(
        first.value(),
        "Yabc",
        "valid activation restores the complete Rust default generation"
    );
}

#[test]
fn unsupported_control_operation_fails_before_any_surface_changes() {
    let _reset = ResetProviders;
    let app = TestApp::new(40, 5);
    let input = Input::new(&app);
    app.root().add(&input);
    let _bindings = bind_input(&app, &input, "room_search");
    let unknown = Rule::new("room_search", "x", "extension.not_registered");
    assert!(prepare_all(&[unknown], &[]).is_err());
    input.focus();
    app.type_text("ordinary text");
    assert_eq!(input.value(), "ordinary text");
}

#[test]
fn known_operation_cannot_be_granted_to_an_unsupported_control() {
    let _reset = ResetProviders;
    let app = TestApp::new(40, 5);
    let input = Input::new(&app);
    app.root().add(&input);
    let _input_bindings = bind_input(&app, &input, "room_search");
    let message_bindings =
        SurfaceBindings::new([BindingSpec::new("message", "message.reply", "r", ())]);
    let invalid = Rule::new("message", "z", "editor.line_home");
    assert!(
        prepare_all(&[invalid], &[]).is_err(),
        "known action does not grant unsupported editing capability"
    );
    assert_eq!(
        message_bindings.effective(&origin("message"))[0].action.as_deref(),
        Some("message.reply")
    );
}

#[test]
fn provider_collisions_across_endpoints_are_rejected_before_activation() {
    let _reset = ResetProviders;
    let editor = SurfaceBindings::new([BindingSpec::new("composer", "editor.undo", "ctrl+z", 1)]);
    let completion =
        SurfaceBindings::new([
            BindingSpec::new("composer", "completion.accept", "enter", 2)
                .when("completion_visible"),
        ]);
    let mut first = Rule::new("composer", "alt+q", "editor.undo");
    first.provider = 1;
    let mut second = Rule::new("composer", "alt+q", "completion.accept");
    second.provider = 1;
    assert!(prepare_all(&[first, second], &[]).is_err());
    assert!(
        editor
            .effective(&origin("composer"))
            .iter()
            .all(|rule| rule.key != "alt+q")
    );
    assert!(
        completion
            .effective(&origin("composer"))
            .iter()
            .all(|rule| rule.key != "alt+q")
    );
}

#[test]
fn finer_context_can_inherit_an_unbound_operation_without_granting_capabilities() {
    let _reset = ResetProviders;
    let editor = SurfaceBindings::new([BindingSpec::new("composer", "editor.undo", "ctrl+z", 7)]);
    let mut binding = Rule::new("composer.completion", "alt+q", "editor.undo");
    binding.provider = 1;
    prepare_all(&[binding], &[]).unwrap().activate().unwrap();
    let origin = Interaction {
        path: vec!["composer".into(), "composer.completion".into()],
        ..Default::default()
    };
    assert_eq!(
        editor.dispatch(&opentui::input::KeyEvent::from_shortcut("alt+q").unwrap(), origin),
        super::keyboard_surfaces::Selection::Action(7)
    );
}

#[test]
fn a_surface_added_after_preparation_joins_the_same_successful_generation() {
    let _reset = ResetProviders;
    let app = TestApp::new(60, 8);
    let first = Input::new(&app);
    app.root().add(&first);
    let _first = bind_input(&app, &first, "room_search");
    let prepared = prepare_all(&[override_rule("room_search")], &[removal("room_search")]).unwrap();
    let late = Input::new(&app);
    app.root().add(&late);
    let _late = bind_input(&app, &late, "room_search");
    prepared.activate().unwrap();
    for input in [&first, &late] {
        input.set_value("abc");
        input.focus();
        app.press("end");
        app.press("alt+q");
        app.type_text("X");
        assert_eq!(input.value(), "Xabc");
        let query = Interaction {
            app_instance: app.instance_id(),
            instance: u64::from(input.id()),
            ..origin("room_search")
        };
        assert!(query_all(&query).iter().any(|rule| rule.key == "alt+q"));
    }
}

#[test]
fn picker_query_inherits_the_shared_native_editor_adapter() {
    let _reset = ResetProviders;
    let app = TestApp::new(40, 5);
    let input = Input::new(&app);
    app.root().add(&input);
    let id = input.id();
    let session = u64::from(app.root().id());
    let _bindings = bind_input_with_origin(&app, &input, "dialog.query", move |app| {
        Interaction {
            app_instance: app.instance_id(),
            path: vec![
                "app".into(),
                "dialog".into(),
                "room_picker".into(),
                "dialog.query".into(),
                "room_picker.query".into(),
            ],
            capabilities: ["editable".into()].into_iter().collect(),
            instance: app.focus_generation().rotate_left(32) ^ u64::from(id),
            session,
            ..Default::default()
        }
    });
    let mut binding = override_rule("room_picker.query");
    binding.provider = 2;
    prepare_all(&[binding], &[]).unwrap().activate().unwrap();
    input.set_value("abc");
    input.focus();
    app.press("end");
    app.press("alt+q");
    app.type_text("X");
    assert_eq!(input.value(), "Xabc");
}

#[test]
fn typed_providers_survive_rebuilding_an_action_before_its_handler_is_installed() {
    let _reset = ResetProviders;
    let first = SurfaceBindings::new([BindingSpec::unbound("composer", "selection.move", 0i64)]);
    first
        .set_argument_handler("selection.move", |argument| {
            match argument {
                Argument::Integer(steps) => Ok(*steps),
                _ => Err("Expected an integer".into()),
            }
        })
        .unwrap();
    let mut rule = Rule::new("composer", "alt+q", "selection.move");
    rule.argument = Argument::Integer(3);
    rule.provider = 2;
    prepare_all(&[rule], &[]).unwrap().activate().unwrap();
    let late = SurfaceBindings::new([BindingSpec::unbound("composer", "selection.move", 0i64)]);
    late.set_argument_handler("selection.move", |argument| {
        match argument {
            Argument::Integer(steps) => Ok(*steps),
            _ => Err("Expected an integer".into()),
        }
    })
    .unwrap();
    ensure_current().unwrap();
    assert_eq!(
        late.dispatch(
            &opentui::input::KeyEvent::from_shortcut("alt+q").unwrap(),
            origin("composer")
        ),
        super::keyboard_surfaces::Selection::Action(3)
    );
    let mut invalid = Rule::new("composer", "alt+w", "selection.move");
    invalid.argument = Argument::Text("wrong".into());
    invalid.provider = 2;
    assert!(prepare_all(&[invalid], &[]).is_err());
    assert_eq!(
        late.dispatch(
            &opentui::input::KeyEvent::from_shortcut("alt+q").unwrap(),
            origin("composer")
        ),
        super::keyboard_surfaces::Selection::Action(3)
    );
}

#[test]
fn explicit_editor_rule_on_toolbar_consumes_unavailable_without_capture_or_native_fallback() {
    let _reset = ResetProviders;
    let app = TestApp::new(50, 8);
    let input = Input::new(&app);
    input.set_value("abc");
    let toolbar = Text::new(&app, "Toolbar action").focusable(true);
    app.root().add(&input).add(&toolbar);
    let _editing = bind_input(&app, &input, "composer");
    let fallback = SurfaceBindings::new([BindingSpec::new("composer", "test.fallback", "x", ())]);
    fallback.set_target(toolbar.downgrade());
    let mut rule = Rule::new("composer", "x", "editor.move_left");
    rule.provider = 2;
    rule.source = "test explicit semantic editor binding".into();
    prepare_all(&[rule], &[]).unwrap().activate().unwrap();
    let fallback_calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let native_calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let reason = std::rc::Rc::new(std::cell::RefCell::new(None));
    let calls = native_calls.clone();
    toolbar.on_key(move |_, _| calls.set(calls.get() + 1));
    let calls = fallback_calls.clone();
    let report = reason.clone();
    app.on_key_capture(move |cx, key| {
        let origin = Interaction {
            app_instance: cx.instance_id(),
            path: vec!["app".into(), "chat".into(), "composer".into()],
            capabilities: ["activatable".into()].into_iter().collect(),
            instance: cx.focus_generation().rotate_left(32) ^
                cx.focused().map_or(0, |control| u64::from(control.id())),
            session: u64::from(cx.root().id()),
            ..Default::default()
        };
        super::keyboard_surfaces::begin_event(key, origin.clone());
        let selected = fallback.dispatch(key, origin);
        if selected.consumed() {
            match selected {
                super::keyboard_surfaces::Selection::Action(()) => calls.set(calls.get() + 1),
                super::keyboard_surfaces::Selection::Unavailable(message) => {
                    *report.borrow_mut() = Some(message)
                },
                _ => {},
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    toolbar.focus();
    app.press("x");
    assert_eq!(fallback_calls.get(), 0, "a lower executable binding must not run");
    assert_eq!(native_calls.get(), 0, "the unavailable winner must not propagate to native input");
    assert!(
        reason
            .borrow()
            .as_ref()
            .is_some_and(|reason: &String| reason.contains("control"))
    );
    assert_eq!(input.value(), "abc");
}

#[test]
fn rejected_late_registration_preserves_old_input_pending_chord_and_discovery() {
    use opentui::input::KeyEvent;

    use super::keyboard_surfaces::{Selection, activate_current, registered_actions};
    let _reset = ResetProviders;
    let first = SurfaceBindings::new([
        BindingSpec::new("composer", "first.x", "x", "x"),
        BindingSpec::new("composer", "first.edge", "gg", "gg"),
    ]);
    prepare_all(&[], &[]).unwrap().activate().unwrap();
    let origin = origin("composer");
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("x").unwrap(), origin.clone()),
        Selection::Action("x")
    );
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin.clone()),
        Selection::Pending
    );
    let bad = SurfaceBindings::new([BindingSpec::new("composer", "second.x", "x", "bad")]);
    assert!(prepare_all(&[], &[]).is_err());
    let active = query_all(&origin);
    assert!(active.iter().any(|rule| rule.action.as_deref() == Some("first.x")));
    assert!(active.iter().all(|rule| rule.action.as_deref() != Some("second.x")));
    assert!(!registered_actions().contains("second.x"));
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin.clone()),
        Selection::Action("gg")
    );
    assert!(matches!(
        bad.invoke("second.x", Argument::None, origin.clone()),
        Selection::Unavailable(_)
    ));
    assert!(activate_current().is_err(), "explicit activation must report a rejected candidate");
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("x").unwrap(), origin.clone()),
        Selection::Action("x")
    );
    drop(bad);
    let valid = SurfaceBindings::new([BindingSpec::new("composer", "second.y", "y", "y")]);
    ensure_current().unwrap();
    assert_eq!(
        valid.dispatch(&KeyEvent::from_shortcut("y").unwrap(), origin.clone()),
        Selection::Action("y")
    );
    assert!(registered_actions().contains("second.y"));
}

#[test]
fn topology_change_after_prepare_failure_does_not_replace_old_generation_or_prefix() {
    use opentui::input::KeyEvent;

    use super::keyboard_surfaces::Selection;
    let _reset = ResetProviders;
    let first = SurfaceBindings::new([
        BindingSpec::new("composer", "first.x", "x", "x"),
        BindingSpec::new("composer", "first.edge", "gg", "gg"),
    ]);
    prepare_all(&[], &[]).unwrap().activate().unwrap();
    let origin = origin("composer");
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin.clone()),
        Selection::Pending
    );
    let prepared = prepare_all(&[], &[]).unwrap();
    let _bad = SurfaceBindings::new([BindingSpec::new("composer", "second.x", "x", "bad")]);
    assert!(prepared.activate().is_err());
    assert!(
        query_all(&origin)
            .iter()
            .all(|rule| rule.action.as_deref() != Some("second.x"))
    );
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin),
        Selection::Action("gg")
    );
}

#[test]
fn initial_invalid_union_is_not_admitted_even_after_a_previous_app_was_disposed() {
    use opentui::input::KeyEvent;

    use super::keyboard_surfaces::{Selection, activate_current, registered_actions};
    let old = SurfaceBindings::new([BindingSpec::new("composer", "old", "o", 0)]);
    prepare_all(&[], &[]).unwrap().activate().unwrap();
    drop(old);
    let first = SurfaceBindings::new([BindingSpec::new("composer", "first", "x", 1)]);
    let _second = SurfaceBindings::new([BindingSpec::new("composer", "second", "x", 2)]);
    assert!(ensure_current().is_err());
    assert!(activate_current().is_err());
    assert!(registered_actions().is_empty());
    assert!(matches!(
        first.dispatch(&KeyEvent::from_shortcut("x").unwrap(), origin("composer")),
        Selection::Unavailable(_)
    ));
}

#[test]
fn failed_dirty_scope_restores_committed_scope_without_cancelling_pending_input() {
    use opentui::input::KeyEvent;

    use super::keyboard_surfaces::Selection;
    let _reset = ResetProviders;
    let first = SurfaceBindings::new([
        BindingSpec::new("composer", "first.x", "x", "x"),
        BindingSpec::new("composer", "first.edge", "gg", "gg"),
    ]);
    first.set_app_instance(1);
    let _second = SurfaceBindings::new([BindingSpec::new("composer", "second.x", "x", "bad")]);
    _second.set_app_instance(2);
    prepare_all(&[], &[]).unwrap().activate().unwrap();
    let origin = Interaction { app_instance: 1, ..origin("composer") };
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin.clone()),
        Selection::Pending
    );
    first.set_app_instance(2);
    ensure_current().unwrap();
    assert!(
        query_all(&origin)
            .iter()
            .all(|rule| rule.action.as_deref() != Some("second.x"))
    );
    assert_eq!(
        first.dispatch(&KeyEvent::from_shortcut("g").unwrap(), origin),
        Selection::Action("gg")
    );
}
