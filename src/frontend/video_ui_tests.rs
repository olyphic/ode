use matrix_sdk::ruma::events::room::MediaSource;
use opentui::testing::TestApp;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::*;
static VIDEO_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn target(room: impl Into<String>, event: impl Into<String>) -> crate::backend::audio::Target {
    crate::backend::audio::Target {
        view: ViewKey { room: room.into(), thread: None },
        event: event.into(),
        item: None,
        owner: 0,
    }
}

fn clip(name: &str, thumbnail: bool) -> VideoAttachment {
    VideoAttachment {
        source: MediaSource::Plain(format!("mxc://example.org/{name}").try_into().unwrap()),
        filename: name.into(),
        caption_revision: [0; 32],
        thumbnail: thumbnail.then(|| {
            media::ImageAttachment {
                source: MediaSource::Plain("mxc://example.org/poster".into()),
                width: Some(64),
                height: Some(32),
                size: Some(100),
                mime: Some("image/png".into()),
            }
        }),
        width: Some(64),
        height: Some(32),
        duration_ms: Some(8000),
        size: Some(14000),
        mime: Some("video/quicktime".into()),
    }
}

fn setup(video: VideoAttachment) -> (TestApp, ClientUi, UnboundedReceiver<Intent>, String) {
    let app = TestApp::with_options(110, 38, appearance::options());
    let (tx, rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let mut snapshot = super::super::super::demo::snapshot();
    let room = snapshot
        .rooms
        .iter()
        .find(|room| room.kind == RoomKind::Room)
        .unwrap()
        .id
        .clone();
    snapshot.view = Some(ViewKey { room: room.clone(), thread: None });
    snapshot.messages = vec![MessageItem {
        id: Some("$video".into()),
        sender: "Alex".into(),
        sender_id: "@alex:example.org".into(),
        body: format!("[Video: {}]", video.filename),
        has_attachment: true,
        video: Some(video),
        ..Default::default()
    }];
    ui.select_view(&app, snapshot.view.clone().unwrap());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    (app, ui, rx, room)
}

fn ready(
    ui: &ClientUi,
    app: &TestApp,
    room: &str,
    video: &VideoAttachment,
    valid: bool,
) -> Arc<VideoFile> {
    let bytes = if valid {
        include_bytes!("../../scripts/fixtures/video-smoke.mov").to_vec()
    } else {
        b"unsupported codec fixture".to_vec()
    };
    let file = VideoFile::from_attachment_bytes(bytes, video).unwrap();
    ui.receive(app, BackendEvent::VideoLoaded {
        target: target(room, "$video"),
        video: video.clone(),
        result: Ok(file.clone()),
    });
    app.render();
    file
}

fn drain(rx: &mut UnboundedReceiver<Intent>) -> Vec<Intent> {
    let mut result = vec![];
    while let Ok(intent) = rx.try_recv() {
        result.push(intent);
    }
    result
}

fn poster_pixels(app: &TestApp, poster: &VideoView) -> usize {
    let frame = app.render();
    let rect = poster.rect();
    let mut count = 0;
    for y in rect.screen_y.max(0.0) as u32..(rect.screen_y + f64::from(rect.height)).max(0.0) as u32
    {
        for x in
            rect.screen_x.max(0.0) as u32..(rect.screen_x + f64::from(rect.width)).max(0.0) as u32
        {
            if frame.cell(x, y).is_some_and(|cell| cell.symbol.contains(['▀', '▄', '█'])) {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn a_small_mov_gets_a_silent_paused_first_frame_and_click_opens_playback_without_sending_a_draft() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("screen recording.mov", false);
    let (app, ui, mut rx, room) = setup(video.clone());
    assert!(
        drain(&mut rx)
            .iter()
            .any(|intent| matches!(intent, Intent::LoadVideoPoster { allow_download: true, .. }))
    );
    let file = ready(&ui, &app, &room, &video, true);
    let poster = ui.videos.borrow().inline[0].0.clone();
    let state = poster.state().unwrap();
    assert!(state.has_frame && !state.playing && !state.audio);
    app.type_text("Keep this video draft");
    let rect = poster.rect();
    app.click(rect.screen_x as u16 + 1, rect.screen_y as u16 + 1);
    assert!(ui.model.borrow().dialog == Some(Dialog::Video));
    assert!(Arc::ptr_eq(ui.videos.borrow().viewer_file.as_ref().unwrap(), &file));
    assert!(ui.video_viewer.borrow().as_ref().unwrap().root.is_visible());
    assert_eq!(ui.composer.text(), "Keep this video draft");
    assert!(
        drain(&mut rx)
            .iter()
            .all(|intent| !matches!(intent, Intent::Upload { .. } | Intent::Send { .. }))
    );
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.videos.borrow().viewer_file.is_none());
    assert!(poster.is_focused(), "Escape restores the invoking thumbnail");
    assert_eq!(ui.composer.text(), "Keep this video draft");
}

#[test]
fn matrix_thumbnails_use_the_image_pipeline_and_large_or_unknown_clips_wait_for_an_explicit_play() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("movie.mp4", true);
    let (_app, _ui, mut rx, _) = setup(video);
    let intents = drain(&mut rx);
    assert!(intents.iter().any(|intent| matches!(intent, Intent::LoadImage { .. })));
    assert!(!intents.iter().any(|intent| matches!(intent, Intent::LoadVideo { .. })));
    for size in [None, Some(64 * 1024 * 1024)] {
        let mut video = clip("large.mov", false);
        video.size = size;
        let (app, ui, mut rx, room) = setup(video);
        assert!(
            !drain(&mut rx)
                .iter()
                .any(|intent| matches!(intent, Intent::LoadVideo { .. }))
        );
        assert!(app.render().text().contains("▶ Play · 0:08"));
        ui.open_message_video(&app, &room, "$video");
        assert!(
            drain(&mut rx)
                .iter()
                .any(|intent| matches!(intent, Intent::LoadVideo { .. }))
        );
        app.press("escape");
    }
}

#[test]
fn posters_are_suspended_for_every_dialog_and_stale_results_never_reopen_a_closed_viewer() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("clip.mov", false);
    let (app, ui, _rx, room) = setup(video.clone());
    let file = ready(&ui, &app, &room, &video, true);
    let poster = ui.videos.borrow().inline[0].0.clone();
    assert!(poster_pixels(&app, &poster) > 0);
    for kind in [Dialog::Palette, Dialog::Upload, Dialog::Help] {
        ui.open_dialog(&app, kind);
        app.render();
        ui.modal.visible(false);
        ui.backdrop.visible(false);
        assert_eq!(
            poster_pixels(&app, &poster),
            0,
            "the poster's own graphics disappear while any modal is active"
        );
        ui.modal.visible(true);
        ui.backdrop.visible(true);
        ui.close_dialog(&app);
        assert!(poster_pixels(&app, &poster) > 0);
    }
    ui.open_message_video(&app, &room, "$video");
    app.press("escape");
    ui.receive(&app, BackendEvent::VideoLoaded {
        target: target(room.clone(), "$video"),
        video: video.clone(),
        result: Ok(file),
    });
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.videos.borrow().viewer_file.is_none());
    ui.open_message_video(&app, &room, "$video");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages[0].video.as_mut().unwrap().source =
        MediaSource::Plain("mxc://example.org/replaced".into());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.videos.borrow().viewer_file.is_none());
}

#[test]
fn unsupported_video_retains_keyboard_access_to_external_and_close_and_never_opens_automatically() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("unsupported.mov", false);
    let (app, ui, mut rx, room) = setup(video.clone());
    let _file = ready(&ui, &app, &room, &video, false);
    ui.open_message_video(&app, &room, "$video");
    let screen = app.render().text();
    assert!(screen.contains("can’t play here"));
    assert!(screen.contains("Open externally"));
    assert!(
        drain(&mut rx)
            .iter()
            .all(|intent| !matches!(intent, Intent::OpenVideoExternally { .. }))
    );
    app.press("tab");
    let focused = app.focused().unwrap().id();
    let viewer = ui.video_viewer.borrow().as_ref().unwrap().clone();
    assert_ne!(
        focused,
        viewer.canvas.id(),
        "Tab skips disabled Play and reaches the external action"
    );
    app.press("o");
    let intents = drain(&mut rx);
    assert_eq!(
        intents
            .iter()
            .filter(|intent| matches!(intent, Intent::OpenVideoExternally { file: Some(_), .. }))
            .count(),
        1
    );
    app.press("escape");
}

#[test]
fn a_failed_download_can_still_request_external_playback_and_reports_the_guarded_result() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("remote.mov", false);
    let (app, ui, mut rx, room) = setup(video.clone());
    ui.open_message_video(&app, &room, "$video");
    drain(&mut rx);
    ui.receive(&app, BackendEvent::VideoLoaded {
        target: target(room.clone(), "$video"),
        video,
        result: Err("Could not load video".into()),
    });
    assert!(app.render().text().contains("Could not load this video"));
    assert!(drain(&mut rx).is_empty());
    app.press("o");
    assert!(
        drain(&mut rx)
            .iter()
            .any(|intent| matches!(intent, Intent::OpenVideoExternally { target, file: None, .. } if target.event == "$video"))
    );
    let owner = ui.model.borrow().dialog_epoch;
    ui.receive(&app, BackendEvent::VideoExternalOpened {
        target: target(room.clone(), "$video"),
        owner,
        result: Err("Could not download this video.".into()),
    });
    assert!(app.render().text().contains("Could not download this video"));
    app.press("escape");
    ui.open_message_video(&app, &room, "$video");
    ui.receive(&app, BackendEvent::VideoExternalOpened {
        target: target(room, "$video"),
        owner,
        result: Ok(()),
    });
    assert!(
        !app.render().text().contains("Opened externally"),
        "an old external completion does not affect a reopened viewer"
    );
}

#[test]
fn releasing_a_chat_closes_native_players_and_releases_all_ui_temporary_files() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("cached.mov", false);
    let (app, ui, _rx, room) = setup(video.clone());
    let file = ready(&ui, &app, &room, &video, true);
    let path = file.path().to_owned();
    let poster = ui.videos.borrow().inline[0].0.clone();
    ui.open_message_video(&app, &room, "$video");
    drop(file);
    assert!(path.exists());
    ui.release_videos(&app);
    assert!(poster.info().is_none());
    assert!(ui.videos.borrow().entries.is_empty());
    assert!(
        !path.exists(),
        "the UI releases its file leases synchronously before backend shutdown"
    );
}

#[test]
fn message_action_menu_exposes_play_video_and_the_loading_viewer_closes_when_replaced() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("movie.mov", false);
    let (app, ui, mut rx, room) = setup(video);
    let view = ui.model.borrow().view.clone().unwrap();
    let message = ui.model.borrow().snapshot.messages[0].clone();
    assert!(
        message_interaction::actions(&message).contains(&message_interaction::Action::PlayVideo)
    );
    assert!(
        !message_interaction::actions(&message).contains(&message_interaction::Action::ViewImage)
    );
    let target = message_interaction::Target::new(&view, &message).unwrap();
    ui.execute_message_action(&app, &target, message_interaction::Action::PlayVideo);
    assert!(ui.model.borrow().dialog == Some(Dialog::Video));
    app.press("tab");
    app.press("tab");
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none(), "disabled Play is skipped so Tab reaches Close");
    ui.open_message_video(&app, &room, "$video");
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
    assert!(ui.videos.borrow().target.is_none());
    assert!(drain(&mut rx).iter().all(|intent| !matches!(intent, Intent::Send { .. })));
}

#[test]
fn selected_video_keeps_play_on_media_and_as_default_menu_action_with_a_compact_strip() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("first action.mov", false);
    let (app, ui, mut rx, _room) = setup(video);
    app.type_text("Keep the draft when choosing Play");
    let message = ui.model.borrow().snapshot.messages[0].clone();
    let view = ui.model.borrow().view.clone().unwrap();
    let target = message_interaction::Target::new(&view, &message).unwrap();
    let card = ui.message_cards.borrow().get(&target).unwrap().upgrade().unwrap();
    assert!(ui.select_message_target(&app, &target, Some(card), true));
    let actions = message_interaction::actions(&message);
    assert_eq!(actions.first(), Some(&message_interaction::Action::PlayVideo));
    // Play remains on the media and leads More; ordinary selected controls stay compact.
    let first = ui.message_actions.children().first().unwrap().clone();
    assert!(first.is_focused(), "keyboard action focus starts at Reply");
    assert_eq!(ui.message_actions.children().len(), 3);
    app.render();
    let rect = first.rect();
    let frame = app.render();
    let label: String = (rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32)
        .filter_map(|x| frame.cell(x, rect.screen_y as u32))
        .map(|cell| cell.symbol.as_str())
        .collect();
    assert!(label.contains("Reply"), "first selected-strip action: {label:?}");
    assert!(frame.text().contains("▶ Play"), "primary play action remains beside the media");
    assert!(!label.contains("Play video"));
    ui.open_message_actions(&app, target);
    assert_eq!(ui.modal_list.selected(), 0);
    assert_eq!(ui.model.borrow().message_action_choices[0], message_interaction::Action::PlayVideo);
    assert!(ui.modal_list.is_focused());
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::Video));
    assert_eq!(ui.composer.text(), "Keep the draft when choosing Play");
    assert!(
        drain(&mut rx)
            .iter()
            .all(|intent| !matches!(intent, Intent::Send { .. } | Intent::Upload { .. }))
    );
}

#[test]
fn supplied_video_thumbnail_reuses_the_shared_image_preview_cache_on_rerender() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("cached thumbnail.mp4", true);
    let (app, ui, mut rx, room) = setup(video.clone());
    let requests = drain(&mut rx);
    assert_eq!(
        requests
            .iter()
            .filter(|intent| matches!(intent, Intent::LoadImage { .. }))
            .count(),
        1
    );
    assert!(!requests.iter().any(|intent| matches!(intent, Intent::LoadVideo { .. })));
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([30, 120, 220, 255]),
    ))
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: room.clone(),
            event: "$video".into(),
            item: None,
        },
        image: video.thumbnail.unwrap(),
        result: Ok(Arc::new(png.into_inner())),
    });
    let key = ImageTarget::new(room, "$video");
    let cached_id = match &ui.previews.borrow().get(&key).unwrap().state {
        PreviewState::Ready(picture) => picture.id(),
        _ => panic!("video thumbnail did not enter the shared ready-image cache"),
    };
    for _ in 0..2 {
        ui.render_timeline(&app);
        app.render();
        let previews = ui.previews.borrow();
        let PreviewState::Ready(picture) = &previews.get(&key).unwrap().state else {
            panic!("cached thumbnail was lost")
        };
        assert_eq!(picture.id(), cached_id);
    }
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|intent| matches!(intent, Intent::LoadImage { .. } | Intent::LoadVideo { .. })),
        "rerendering a supplied video thumbnail must reuse the image cache"
    );
}

fn poster_png() -> Arc<Vec<u8>> {
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        64,
        image::Rgba([240, 40, 20, 255]),
    ))
    .write_to(&mut output, image::ImageFormat::Png)
    .unwrap();
    Arc::new(output.into_inner())
}

fn png_ready(ui: &ClientUi, app: &TestApp, room: &str, video: &VideoAttachment) {
    ui.receive(app, BackendEvent::VideoPosterLoaded {
        target: target(room, "$video"),
        video: video.clone(),
        result: Ok(Some(poster_png())),
    });
    app.render();
}

#[test]
fn fifteen_mib_video_previews_before_play_and_cached_png_does_not_claim_an_original_download() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let mut video = clip("recording.mov", false);
    video.size = Some(15 * 1024 * 1024);
    let (app, ui, mut rx, room) = setup(video.clone());
    let requests = drain(&mut rx);
    assert!(
        requests
            .iter()
            .any(|intent| matches!(intent, Intent::LoadVideoPoster { allow_download: true, .. }))
    );
    assert!(!requests.iter().any(|intent| matches!(intent, Intent::LoadVideo { .. })));
    assert!(app.render().text().contains("Loading video preview…"));
    app.type_text("Keep this draft while previewing");
    png_ready(&ui, &app, &room, &video);
    let picture = ui.videos.borrow().inline_posters[0].clone();
    assert!(ui.videos.borrow().entries.is_empty(), "a disk PNG hit did not fetch an original");
    let id = picture.id();
    for _ in 0..2 {
        ui.render_timeline(&app);
        app.render();
        assert_eq!(ui.videos.borrow().inline_posters[0].id(), id);
    }
    // Typing the preserved draft emits independent typing indicators, not media requests.
    assert!(
        !drain(&mut rx).iter().any(|intent| {
            matches!(
                intent,
                Intent::LoadVideoPoster { .. } |
                    Intent::LoadVideo { .. } |
                    Intent::LoadImage { .. } |
                    Intent::LoadFullImage { .. } |
                    Intent::Send { .. } |
                    Intent::Upload { .. }
            )
        }),
        "rerenders reuse the generated image without reloading media or sending the draft"
    );
    picture.focus();
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::Video));
    assert_eq!(
        drain(&mut rx)
            .iter()
            .filter(|intent| matches!(intent, Intent::LoadVideo { .. }))
            .count(),
        1,
        "Play after a persisted PNG hit must fetch the missing original"
    );
    let _file = ready(&ui, &app, &room, &video, true);
    assert!(ui.videos.borrow().viewer_file.is_some());
    app.press("escape");
    assert_eq!(ui.composer.text(), "Keep this draft while previewing");
    let snapshot = ui.model.borrow().snapshot.clone();
    ui.select_view(&app, ViewKey { room: "!other:example.org".into(), thread: None });
    ui.select_view(&app, ViewKey { room: room.clone(), thread: None });
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert_eq!(ui.videos.borrow().inline_posters[0].id(), id);
    assert!(!drain(&mut rx).iter().any(|intent| {
        matches!(intent, Intent::LoadVideoPoster { .. } | Intent::LoadVideo { .. })
    }));
}

#[test]
fn recent_cache_probes_include_large_videos_and_misses_do_not_create_rerender_loops() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let (app, ui, mut rx, _) = setup(clip("initial.mov", false));
    drain(&mut rx);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = (0..16)
        .map(|index| {
            let mut video = clip(&format!("clip-{index}.mov"), false);
            video.size = Some(if index >= 14 {
                15 * 1024 * 1024
            } else {
                100 * 1024 * 1024
            });
            MessageItem {
                id: Some(format!("$clip-{index}")),
                video: Some(video),
                ..Default::default()
            }
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    let requests: Vec<_> = drain(&mut rx)
        .into_iter()
        .filter_map(|intent| {
            if let Intent::LoadVideoPoster { target, video, allow_download } = intent {
                Some((target, video, allow_download))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(requests.len(), 12);
    assert_eq!(requests.iter().filter(|(_, _, download)| *download).count(), 2);
    assert!(
        requests
            .iter()
            .any(|(_, video, download)| !download && video.size == Some(100 * 1024 * 1024))
    );
    for (target, video, _) in requests {
        ui.receive(&app, BackendEvent::VideoPosterLoaded { target, video, result: Ok(None) });
    }
    for _ in 0..3 {
        ui.render_timeline(&app);
        app.render();
    }
    assert!(
        !drain(&mut rx).iter().any(|intent| {
            matches!(intent, Intent::LoadVideoPoster { .. } | Intent::LoadVideo { .. })
        }),
        "memoized misses must not refetch on every scene rebuild"
    );
    assert!(ui.videos.borrow().posters.len() <= media::MAX_CACHE_ITEMS);
    assert!(ui.videos.borrow().entries.is_empty());
}

#[test]
fn generated_png_replaces_and_closes_native_fallback_and_suspends_actual_pixels_for_modals() {
    let _serial = VIDEO_TESTS.lock().unwrap_or_else(|error| error.into_inner());
    let video = clip("rotated.mov", false);
    let (app, ui, _rx, room) = setup(video.clone());
    let _file = ready(&ui, &app, &room, &video, true);
    let native = ui.videos.borrow().inline[0].0.clone();
    native.focus();
    png_ready(&ui, &app, &room, &video);
    assert!(native.info().is_none());
    assert!(ui.videos.borrow().inline.is_empty());
    let picture = ui.videos.borrow().inline_posters[0].clone();
    assert!(picture.is_focused(), "late generation preserves the focused preview target");
    let red_pixels = |frame: &opentui::native::Capture| {
        frame
            .cells
            .iter()
            .filter(|cell| {
                [cell.fg, cell.bg]
                    .iter()
                    .any(|color| (color.r, color.g, color.b) == (240, 40, 20))
            })
            .count()
    };
    assert!(red_pixels(&app.render()) > 0);
    ui.open_dialog(&app, Dialog::Palette);
    assert_eq!(red_pixels(&app.render()), 0);
    ui.close_dialog(&app);
    assert!(red_pixels(&app.render()) > 0);
    ui.receive(&app, BackendEvent::VideoPosterLoaded {
        target: target(room.clone(), "$video"),
        video: video.clone(),
        result: Ok(None),
    });
    assert_eq!(ui.videos.borrow().inline_posters[0].id(), picture.id());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages[0].video.as_mut().unwrap().source =
        MediaSource::Plain("mxc://example.org/edited".into());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    png_ready(&ui, &app, &room, &video);
    assert!(
        ui.videos.borrow().inline_posters.is_empty(),
        "old-descriptor PNG cannot paint into an edited attachment"
    );
}
