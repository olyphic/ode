//! Actual-widget coverage of the cross-surface generation transaction.
use opentui::prelude::*;
use opentui::testing::TestApp;

use super::keyboard::{Argument, Interaction, Removal, Rule};
use super::keyboard_surfaces::{BindingSpec, SurfaceBindings, bind_input, prepare_all, query_all};

struct ResetProviders;
impl Drop for ResetProviders {
    fn drop(&mut self) {
        if let Ok(candidate) = prepare_all(&[], &[]) {
            candidate.activate();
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
        action: "editor.line_home".into(),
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
    .activate();
    let before = query_all(&origin("room_search"))
        .into_iter()
        .map(|rule| (rule.key, rule.action))
        .collect::<Vec<_>>();
    let mut invalid = override_rule("dialog.query");
    invalid.argument = Argument::Integer(9);
    assert!(prepare_all(&[override_rule("room_search"), invalid], &[]).is_err());
    let after = query_all(&origin("room_search"))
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
    prepare_all(&[], &[]).unwrap().activate();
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
    prepare_all(&[binding], &[]).unwrap().activate();
    let origin = Interaction {
        path: vec!["composer".into(), "composer.completion".into()],
        ..Default::default()
    };
    assert_eq!(
        editor.dispatch(&opentui::input::KeyEvent::from_shortcut("alt+q").unwrap(), origin),
        super::keyboard_surfaces::Selection::Action(7)
    );
}
