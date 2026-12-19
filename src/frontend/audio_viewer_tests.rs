use opentui::testing::TestApp;

use super::*;

fn setup(width: u16, height: u16) -> (TestApp, AudioViewer, Rc<RefCell<Vec<AudioAction>>>) {
    let app = TestApp::new(width, height);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let viewer = AudioViewer::new(&app, {
        let calls = calls.clone();
        move |_, action| calls.borrow_mut().push(action)
    });
    app.root().add(&viewer.root);
    viewer.root.visible(true);
    viewer.canvas.focus();
    let keys = viewer.clone();
    app.on_key_capture(move |cx, key| {
        if keys.key(cx, key) {
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    app.render();
    (app, viewer, calls)
}

#[test]
fn rendering_metadata_and_backend_updates_never_issue_playback_or_fetch_actions() {
    let (app, viewer, calls) = setup(100, 30);
    viewer.set_caption("Voice message · greetings.ogg");
    viewer.set_waveform(&[0, 32, 64, 128, 255]);
    viewer.set_state(&app, AudioViewerState::Loading);
    viewer.set_progress(0, None);
    viewer.resize(&app);
    app.render();
    viewer.set_state(&app, AudioViewerState::Playing);
    viewer.set_progress(7250, Some(20_000));
    app.advance(std::time::Duration::from_secs(30));
    assert!(calls.borrow().is_empty());
    assert_eq!(viewer.progress.text(), "0:07 / 0:20");
    viewer.set_state(&app, AudioViewerState::Buffering);
    app.advance(std::time::Duration::from_secs(30));
    assert_eq!(viewer.progress.text(), "0:07 / 0:20");
    assert_eq!(viewer.status.text(), "Buffering…");
    assert!(calls.borrow().is_empty(), "there is no fabricated playback timer");
}

#[test]
fn focused_controls_activate_once_and_canvas_space_stays_local() {
    let (app, viewer, calls) = setup(100, 30);
    viewer.set_state(&app, AudioViewerState::Playing);
    viewer.set_seek_enabled(&app, true);
    viewer.set_export_enabled(&app, true, true);
    app.press("space");
    assert_eq!(&*calls.borrow(), &[AudioAction::Toggle]);
    let close = &viewer
        .actions
        .iter()
        .find(|(action, _)| *action == AudioAction::Close)
        .unwrap()
        .1;
    close.focus();
    app.press("space");
    assert_eq!(&*calls.borrow(), &[AudioAction::Toggle, AudioAction::Close]);
    viewer.canvas.focus();
    app.press("right");
    app.press("left");
    app.press("home");
    app.press("m");
    assert_eq!(&calls.borrow()[2..], &[
        AudioAction::SeekForward,
        AudioAction::SeekBack,
        AudioAction::Start,
        AudioAction::Mute,
    ]);
    viewer.set_muted(&app, true);
    assert!(viewer.progress.text().ends_with(" · muted"));
}

#[test]
fn loading_unknown_duration_and_explicit_export_capabilities_remain_truthful() {
    let (app, viewer, calls) = setup(80, 24);
    viewer.set_state(&app, AudioViewerState::Loading);
    viewer.set_export_enabled(&app, true, false);
    app.press("space");
    app.press("right");
    app.press("o");
    assert!(calls.borrow().is_empty());
    viewer.set_state(&app, AudioViewerState::Ready);
    viewer.set_progress(1500, None);
    assert_eq!(viewer.progress.text(), "0:01 / unknown duration");
    app.press("right");
    assert!(calls.borrow().is_empty(), "unknown/unseekable audio does not invent a seek");
    let save = &viewer
        .actions
        .iter()
        .find(|(action, _)| *action == AudioAction::Save)
        .unwrap()
        .1;
    save.focus();
    app.press("space");
    assert_eq!(&*calls.borrow(), &[AudioAction::Save]);
    assert!(
        !viewer
            .actions
            .iter()
            .find(|(action, _)| *action == AudioAction::External)
            .unwrap()
            .1
            .is_focusable()
    );
}

#[test]
fn reset_and_hidden_or_detached_viewers_reject_captured_origins() {
    let (app, viewer, _) = setup(80, 24);
    viewer.set_export_enabled(&app, true, true);
    let captured = interaction(&app, viewer.canvas.id(), viewer.binding_identity());
    assert!(
        viewer
            .bindings
            .availability("audio.open_external", captured.clone())
            .is_ok()
    );
    viewer.reset(&app);
    viewer.set_export_enabled(&app, true, true);
    assert!(viewer.bindings.availability("audio.open_external", captured).is_err());
    let captured = interaction(&app, viewer.canvas.id(), viewer.binding_identity());
    viewer.root.visible(false);
    assert!(
        viewer
            .bindings
            .availability("audio.open_external", captured.clone())
            .is_err()
    );
    viewer.root.visible(true).detach();
    assert!(viewer.bindings.availability("audio.open_external", captured).is_err());
}

#[test]
fn bounded_supplied_waveforms_and_controls_fit_narrow_themed_viewports() {
    let (app, viewer, _) = setup(100, 30);
    viewer.set_waveform(&vec![255; 8192]);
    assert_eq!(viewer.state.borrow().waveform.len(), 256);
    assert!(viewer.waveform.text().chars().count() <= 64);
    viewer.set_state(&app, AudioViewerState::Paused);
    viewer.set_seek_enabled(&app, true);
    viewer.set_export_enabled(&app, true, true);
    viewer.set_caption("A long received audio caption that should stay on a single row");
    for theme in [Theme::light(), Theme::dark(), Theme::terminal()] {
        app.set_theme(theme);
        for (width, height) in [(100, 30), (54, 20), (28, 12)] {
            app.resize(width, height);
            viewer.resize(&app);
            app.render();
            let root = viewer.root.rect();
            for (_, control) in &viewer.actions {
                let rect = control.rect();
                assert!(rect.screen_x >= root.screen_x);
                assert!(
                    rect.screen_x + f64::from(rect.width) <= root.screen_x + f64::from(root.width)
                );
                assert!(
                    rect.screen_y + f64::from(rect.height) <=
                        root.screen_y + f64::from(root.height)
                );
            }
            assert!(viewer.canvas.rect().height >= 1.0);
        }
    }
    viewer.set_waveform(&[]);
    assert!(viewer.waveform.text().chars().all(|c| c == '─'));
}

#[test]
fn rendered_audio_snapshots() {
    let Ok(directory) = std::env::var("ODE_AUDIO_SNAPSHOTS") else {
        return;
    };
    std::fs::create_dir_all(&directory).unwrap();
    let (app, viewer, _) = setup(100, 26);
    viewer.set_caption("Voice message · See you at the station");
    viewer.set_waveform(&[
        14, 32, 90, 166, 118, 62, 38, 90, 210, 255, 192, 116, 74, 22, 50, 150, 236, 172, 102, 44,
        12, 36, 86, 138, 202, 170, 90, 54, 18, 48, 116, 72,
    ]);
    viewer.set_state(&app, AudioViewerState::Playing);
    viewer.set_progress(12_400, Some(32_000));
    viewer.set_seek_enabled(&app, true);
    viewer.set_export_enabled(&app, true, true);
    for (name, theme) in [
        ("light", Theme::light()),
        ("dark", Theme::dark()),
        ("auto", Theme::terminal()),
    ] {
        app.set_theme(theme);
        for (size, width, height) in [("wide", 100, 26), ("narrow", 38, 14)] {
            app.resize(width, height);
            viewer.resize(&app);
            app.render();
            viewer.resize(&app);
            let frame = app.render();
            let mut svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\"><g font-family=\"Menlo,monospace\" font-size=\"15\">",
                frame.width * 10,
                frame.height * 20,
                frame.width * 10,
                frame.height * 20
            );
            for y in 0..frame.height {
                for x in 0..frame.width {
                    let cell = frame.cell(x, y).unwrap();
                    let bg = super::super::appearance::color_snapshot(&app, cell.bg);
                    let fg = super::super::appearance::color_snapshot(&app, cell.fg);
                    svg.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"10\" height=\"20\" fill=\"#{:02x}{:02x}{:02x}\"/>",x*10,y*20,bg.r,bg.g,bg.b));
                    let text =
                        cell.symbol.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                    if !text.trim().is_empty() {
                        svg.push_str(&format!(
                            "<text x=\"{}\" y=\"{}\" fill=\"#{:02x}{:02x}{:02x}\">{text}</text>",
                            x * 10,
                            y * 20 + 15,
                            fg.r,
                            fg.g,
                            fg.b
                        ));
                    }
                }
            }
            svg.push_str("</g></svg>");
            std::fs::write(format!("{directory}/audio-{name}-{size}.svg"), svg).unwrap();
        }
    }
}
