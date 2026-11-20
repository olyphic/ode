use std::path::PathBuf;

use opentui::testing::TestApp;

use super::*;

fn fixture(extension: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("scripts/fixtures/video-smoke.{extension}"))
}

fn setup(width: u16, height: u16) -> (TestApp, VideoViewer, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let app = TestApp::new(width, height);
    let closed = Rc::new(Cell::new(0));
    let external = Rc::new(Cell::new(0));
    let viewer = VideoViewer::new(
        &app,
        {
            let closed = closed.clone();
            move |_| closed.set(closed.get() + 1)
        },
        {
            let external = external.clone();
            move |_| external.set(external.get() + 1)
        },
    );
    app.root().add(&viewer.root);
    viewer.root.visible(true);
    let keys = viewer.clone();
    app.on_key_capture(move |cx, key| {
        if keys.key(cx, key) {
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    viewer.canvas.focus();
    app.render();
    (app, viewer, closed, external)
}

#[test]
fn supported_mp4_and_mov_decode_then_play_pause_seek_and_reset() {
    for extension in ["mp4", "mov"] {
        let (app, viewer, _, external) = setup(100, 30);
        viewer.set_video(&app, &fixture(extension)).unwrap();
        let video = viewer.state.borrow().video.clone().unwrap();
        let info = video.info().unwrap();
        assert_eq!((info.width, info.height), (64, 32));
        assert!(info.has_audio);
        assert!(info.duration >= Duration::from_secs(7));
        app.render();
        assert!(video.state().unwrap().has_frame);
        assert!(video.is_playing());
        app.press("space");
        assert!(!video.is_playing());
        app.press("right");
        assert!(video.state().unwrap().current_time >= Duration::from_secs(5));
        assert!(viewer.progress.text().contains("0:05 / 0:08"));
        app.press("left");
        assert!(video.state().unwrap().current_time < Duration::from_secs(1));
        app.press("right");
        app.press("0");
        assert_eq!(video.state().unwrap().current_time, Duration::ZERO);
        app.press("m");
        assert!(viewer.progress.text().contains("muted"));
        app.press("space");
        assert!(video.is_playing());
        app.press("o");
        assert_eq!(external.get(), 1);
        assert!(!video.is_playing(), "external playback pauses terminal audio first");
        viewer.reset(&app);
        assert!(viewer.canvas.children().is_empty());
        assert!(viewer.state.borrow().video.is_none());
        assert!(video.info().is_none());
        assert!(!video.is_playing());
        assert!(!viewer.play.is_focusable());
    }
}

#[test]
fn hiding_detaching_or_closing_stops_and_closes_the_native_player() {
    let (app, viewer, closed, _) = setup(80, 24);
    viewer.set_video(&app, &fixture("mp4")).unwrap();
    let player = viewer.state.borrow().video.clone().unwrap();
    viewer.root.visible(false);
    app.advance(Duration::from_millis(150));
    assert!(player.info().is_none());
    assert!(!player.is_playing());
    viewer.root.visible(true);
    viewer.set_video(&app, &fixture("mov")).unwrap();
    let player = viewer.state.borrow().video.clone().unwrap();
    viewer.root.detach();
    app.advance(Duration::from_millis(150));
    assert!(player.info().is_none());
    app.root().add(&viewer.root);
    viewer.set_video(&app, &fixture("mp4")).unwrap();
    let player = viewer.state.borrow().video.clone().unwrap();
    app.render();
    let rect = viewer.close.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert_eq!(closed.get(), 1);
    assert!(player.info().is_none());
    assert!(!player.is_playing());
}

#[test]
fn failed_replacement_clears_the_previous_frame_and_preserves_explicit_fallback() {
    let (app, viewer, _, external) = setup(80, 24);
    viewer.set_video(&app, &fixture("mp4")).unwrap();
    let previous = viewer.state.borrow().video.clone().unwrap();
    assert!(viewer.set_video(&app, &fixture("missing")).is_err());
    assert!(previous.info().is_none());
    assert!(viewer.state.borrow().video.is_none());
    assert!(viewer.canvas.children().is_empty());
    assert_eq!(viewer.status.text(), PLAYBACK_ERROR);
    assert!(viewer.external.is_focusable());
    assert_eq!(
        external.get(),
        0,
        "failed playback never launches an external player automatically"
    );
    app.press("o");
    assert_eq!(external.get(), 1);
    viewer.set_external_enabled(&app, false);
    app.press("o");
    assert_eq!(external.get(), 1);
}

#[test]
fn controls_fit_compact_viewports_and_explicit_theme_surfaces_stay_opaque() {
    let (app, viewer, _, _) = setup(100, 30);
    viewer.set_caption("A movie with a long file name.mov");
    for theme in [Theme::light(), Theme::dark(), Theme::terminal()] {
        app.set_theme(theme);
        for (width, height) in [(100, 30), (54, 20), (28, 12)] {
            app.resize(width, height);
            viewer.resize(&app);
            let frame = app.render();
            let root = viewer.root.rect();
            assert!(root.screen_y + f64::from(root.height) <= f64::from(height));
            assert!(viewer.canvas.rect().height >= 1.0);
            for control in [&viewer.play, &viewer.external, &viewer.close] {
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
            let background =
                frame.cell(root.screen_x as u32 + 1, root.screen_y as u32 + 1).unwrap().bg;
            assert_eq!(background.a, 255);
        }
    }
}

#[test]
fn space_activates_the_focused_control_instead_of_canvas_playback() {
    let (app, viewer, closed, external) = setup(80, 24);
    viewer.set_video(&app, &fixture("mp4")).unwrap();
    let player = viewer.state.borrow().video.clone().unwrap();
    viewer.play.focus();
    app.press("space");
    assert!(!player.is_playing(), "focused Play/Pause activates exactly once");
    viewer.canvas.focus();
    app.press("space");
    assert!(player.is_playing());
    viewer.external.focus();
    app.press("space");
    assert_eq!(external.get(), 1);
    assert!(!player.is_playing(), "external activation pauses local audio");
    viewer.close.focus();
    app.press("space");
    assert_eq!(closed.get(), 1);
    assert!(player.info().is_none());
    assert!(!player.is_playing());
}
