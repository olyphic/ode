use matrix_sdk::ruma::events::room::MediaSource;
use opentui::testing::TestApp;
use tokio::sync::mpsc;

use super::*;

fn descriptor() -> audio::AudioAttachment {
    audio::AudioAttachment {
        source: MediaSource::Plain("mxc://example.org/voice".into()),
        filename: "voice.ogg".into(),
        caption: None,
        caption_revision: [0; 32],
        mime: Some("audio/ogg".into()),
        size: Some(100),
        duration_ms: Some(20_000),
        voice: true,
        waveform: vec![20, 80, 180, 255, 100],
    }
}
fn setup() -> (TestApp, ClientUi, mpsc::UnboundedReceiver<Intent>, ViewKey) {
    let app = TestApp::with_options(110, 38, appearance::options());
    let (tx, rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let mut snapshot = super::super::super::demo::snapshot();
    let view = ViewKey { room: snapshot.rooms[0].id.clone(), thread: None };
    snapshot.view = Some(view.clone());
    snapshot.messages = vec![MessageItem {
        id: Some("$audio".into()),
        body: "Voice message".into(),
        audio: Some(descriptor()),
        has_attachment: true,
        ..Default::default()
    }];
    ui.select_view(&app, view.clone());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    (app, ui, rx, view)
}
fn play_at(
    rx: &mut mpsc::UnboundedReceiver<Intent>,
) -> (audio::Target, audio::AudioAttachment, u64) {
    while let Ok(intent) = rx.try_recv() {
        if let Intent::PlayAudio { target, audio, start_position_ms } = intent {
            return (target, audio, start_position_ms);
        }
    }
    panic!("missing explicit PlayAudio")
}
fn play(rx: &mut mpsc::UnboundedReceiver<Intent>) -> (audio::Target, audio::AudioAttachment) {
    let (target, audio, _) = play_at(rx);
    (target, audio)
}

#[test]
fn metadata_render_never_plays_and_explicit_play_has_exact_conversation_target() {
    let (app, ui, mut rx, view) = setup();
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. }))
    );
    ui.open_message_audio(&app, &view, "$audio", None);
    let (target, attachment) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::PlayAudio { target, audio, .. } = intent {
                Some((target, audio))
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(target.view, view);
    assert_eq!(target.event, "$audio");
    assert_eq!(attachment, descriptor());
    ui.receive_audio(&app, target.clone(), attachment.clone(), audio::AudioUpdate::State {
        state: audio::PlaybackState::Playing,
        position_ms: 5000,
        duration_ms: Some(20_000),
        muted: false,
    });
    app.press("space");
    let toggles: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|intent| {
            matches!(intent, Intent::ControlAudio { control: audio::AudioControl::Pause, .. })
        })
        .collect();
    assert_eq!(
        toggles.len(),
        1,
        "canvas Space emits exactly one pause through the integrated key route"
    );
    ui.audio_action(&app, AudioAction::SeekForward);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| {
        matches!(intent, Intent::ControlAudio {
            control: audio::AudioControl::Seek { position_ms: 15000 },
            ..
        })
    }));
    ui.close_dialog(&app);
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent,Intent::StopAudio{owner} if owner==target.owner))
    );
}
#[test]
fn stale_stopped_ack_cannot_release_current_owner_and_failure_is_not_an_ack() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    ui.open_message_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.release_audio(&app);
    let mut stale = target.clone();
    stale.owner += 1;
    ui.receive_audio(&app, stale, attachment.clone(), audio::AudioUpdate::Stopped);
    assert!(!ui.audio.borrow().session.as_ref().unwrap().stopped);
    ui.receive_audio(
        &app,
        target.clone(),
        attachment.clone(),
        audio::AudioUpdate::Failed("device retirement failed".into()),
    );
    assert!(!ui.audio.borrow().session.as_ref().unwrap().stopped);
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::Stopped);
    assert!(ui.audio.borrow().session.as_ref().unwrap().stopped);
}
#[test]
fn same_room_other_thread_and_changed_descriptor_cannot_play() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    let thread = ViewKey {
        room: view.room.clone(),
        thread: Some("$thread".into()),
    };
    ui.open_message_audio(&app, &thread, "$audio", None);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. }))
    );
    ui.open_message_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.model.borrow_mut().snapshot.messages[0]
        .audio
        .as_mut()
        .unwrap()
        .caption_revision = [1; 32];
    ui.audio_action(&app, AudioAction::Toggle);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::ControlAudio { .. }))
    );
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::Stopped);
}

#[test]
fn video_handoff_waits_for_definitive_ack_and_keeps_original_gallery_ordinal() {
    let (app, ui, mut rx, view) = setup();
    let video = crate::backend::video::VideoAttachment {
        source: MediaSource::Plain("mxc://example.org/video".into()),
        filename: "video.mov".into(),
        caption_revision: [0; 32],
        thumbnail: None,
        width: Some(64),
        height: Some(32),
        duration_ms: Some(8000),
        size: Some(14000),
        mime: Some("video/quicktime".into()),
    };
    ui.model.borrow_mut().snapshot.messages[0].gallery.push(GalleryItem {
        index: 7,
        label: "Video".into(),
        image: None,
        full_image: None,
        audio: None,
        video: Some(video),
        export: None,
        metadata: None,
    });
    while rx.try_recv().is_ok() {}
    ui.open_message_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.open_gallery_video(&app, &view, "$audio", Some(7));
    let intents: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent,Intent::StopAudio{owner} if *owner==target.owner))
    );
    assert!(!intents.iter().any(|intent| matches!(intent, Intent::LoadVideo { .. })));
    ui.receive_audio(
        &app,
        target.clone(),
        attachment.clone(),
        audio::AudioUpdate::Failed("retiring".into()),
    );
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::LoadVideo { .. }))
    );
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::Stopped);
    assert!(std::iter::from_fn(||rx.try_recv().ok()).any(|intent|matches!(intent,Intent::LoadVideo {target,..} if target.view==view && target.item==Some(7))));
}
#[test]
fn focus_loss_continues_but_hiding_the_player_stops_its_owner() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    ui.open_message_audio(&app, &view, "$audio", None);
    let (target, _) = play(&mut rx);
    ui.composer.focus();
    app.advance(std::time::Duration::from_millis(200));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::StopAudio { .. }))
    );
    ui.audio_viewer.borrow().as_ref().unwrap().root.visible(false);
    app.advance(std::time::Duration::from_millis(200));
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent,Intent::StopAudio{owner} if owner==target.owner))
    );
}

#[test]
fn inline_play_pause_expand_and_collapse_share_owner_without_restarting() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    assert_eq!(ui.model.borrow().dialog, None);
    ui.receive_audio(&app, target.clone(), attachment.clone(), audio::AudioUpdate::State {
        state: audio::PlaybackState::Playing,
        position_ms: 6500,
        duration_ms: Some(20000),
        muted: false,
    });
    app.render();
    assert!(app.text().contains("Pause"));
    assert!(app.text().contains("0:06 / 0:20"));
    ui.play_inline_audio(&app, &view, "$audio", None);
    assert!(std::iter::from_fn(||rx.try_recv().ok()).any(|intent|matches!(intent,Intent::ControlAudio {target:current,control:audio::AudioControl::Pause,..} if current==target)));
    ui.expand_audio(&app, &target, &attachment);
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Audio));
    assert_eq!(ui.audio.borrow().session.as_ref().unwrap().target, target);
    assert_eq!(ui.audio.borrow().session.as_ref().unwrap().position, 6500);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. } | Intent::StopAudio { .. }))
    );
    ui.close_dialog(&app);
    assert_eq!(ui.model.borrow().dialog, None);
    assert_eq!(ui.audio.borrow().session.as_ref().unwrap().target, target);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. } | Intent::StopAudio { .. }))
    );
    app.advance(std::time::Duration::from_millis(200));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::StopAudio { .. }))
    );
}
#[test]
fn expanding_idle_audio_is_presentation_only_and_first_play_allocates_live_owner() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    let target = audio::Target {
        view: view.clone(),
        event: "$audio".into(),
        item: None,
        owner: 0,
    };
    ui.expand_audio(&app, &target, &descriptor());
    let idle = ui.audio.borrow().session.as_ref().unwrap().target.owner;
    assert!(ui.audio.borrow().session.as_ref().unwrap().stopped);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. } | Intent::StopAudio { .. }))
    );
    ui.audio_action(&app, AudioAction::Toggle);
    let (live, _) = play(&mut rx);
    assert!(live.owner > idle);
}
#[test]
fn inline_progress_and_rerender_preserve_focus_scroll_owner_and_no_extra_io() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages.extend((0..30).map(|index| {
        MessageItem {
            id: Some(format!("$text{index}")),
            sender: "Maya".into(),
            body: format!(
                "Surrounding conversation message {index} with enough text to fill the viewport."
            ),
            ..Default::default()
        }
    }));
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.composer.focus();
    let focus = app.focused().unwrap().id();
    ui.timeline.scroll_to(0.0, 100.0);
    app.render();
    let position = ui.timeline.scroll_position();
    assert!(
        position.1 > 0.0,
        "the scroll preservation check must use an overflowing, scrolled timeline"
    );
    ui.receive_audio(&app, target.clone(), attachment.clone(), audio::AudioUpdate::Progress {
        position_ms: 4500,
        consumed_frames: 2000,
        buffered_frames: 1000,
        underflows: 0,
    });
    assert_eq!(app.focused().unwrap().id(), focus);
    assert_eq!(ui.timeline.scroll_position(), position);
    ui.render_timeline(&app);
    app.render();
    assert_eq!(ui.audio.borrow().session.as_ref().unwrap().target, target);
    ui.timeline.scroll_to(0.0, 0.0);
    assert!(app.text().contains("0:04 / 0:20"));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. } | Intent::StopAudio { .. }))
    );
    ui.open_dialog(&app, Dialog::Help);
    ui.close_dialog(&app);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::StopAudio { .. }))
    );
    ui.select_view(&app, ViewKey { room: view.room, thread: Some("$thread".into()) });
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent,Intent::StopAudio{owner} if owner==target.owner))
    );
}

#[test]
fn actual_inline_buttons_keep_focus_during_loading_pause_and_expand_without_second_player() {
    let (app, ui, mut rx, _view) = setup();
    while rx.try_recv().is_ok() {}
    let row = ui.audio.borrow().controls[0].root.upgrade().unwrap();
    let play_button = ui.audio.borrow().controls[0].play_control.upgrade().unwrap();
    let expand_button = ui.audio.borrow().controls[0].expand_control.upgrade().unwrap();
    play_button.focus();
    app.press("space");
    let (target, attachment) = play(&mut rx);
    assert_eq!(
        app.focused().unwrap().id(),
        play_button.id(),
        "Loading must not evict the focused Play control"
    );
    assert_eq!(ui.model.borrow().dialog, None);
    ui.receive_audio(&app, target.clone(), attachment.clone(), audio::AudioUpdate::State {
        state: audio::PlaybackState::Playing,
        position_ms: 7000,
        duration_ms: Some(20000),
        muted: false,
    });
    assert_eq!(
        ui.audio.borrow().controls[0].root.upgrade().unwrap().id(),
        row.id(),
        "progress updates existing widgets"
    );
    app.press("space");
    assert_eq!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|intent| {
                matches!(intent, Intent::ControlAudio { control: audio::AudioControl::Pause, .. })
            })
            .count(),
        1
    );
    expand_button.focus();
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Audio));
    assert_eq!(ui.audio.borrow().session.as_ref().unwrap().target, target);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. } | Intent::StopAudio { .. }))
    );
}
#[test]
fn decoder_unknown_duration_stays_unknown_and_redaction_retires_inline_owner() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.receive_audio(&app, target.clone(), attachment, audio::AudioUpdate::Ready {
        duration_ms: None,
    });
    assert!(app.text().contains("0:00 / ?"));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].audio = None;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent,Intent::StopAudio{owner} if owner==target.owner))
    );
}

#[test]
fn rendered_inline_message_snapshots() {
    let Ok(directory) = std::env::var("ODE_INLINE_SNAPSHOTS") else {
        return;
    };
    std::fs::create_dir_all(&directory).unwrap();
    let (app, ui, mut rx, view) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    let text = |id: &str, sender: &str, time: &str, body: &str| {
        MessageItem {
            id: Some(id.into()),
            sender: sender.into(),
            sender_id: format!("@{}:example.org", sender.to_lowercase()),
            time: time.into(),
            body: body.into(),
            groupable: true,
            ..Default::default()
        }
    };
    let mut voice = descriptor();
    voice.duration_ms = Some(32000);
    voice.waveform = vec![
        14, 32, 90, 166, 118, 62, 38, 90, 210, 255, 192, 116, 74, 22, 50, 150, 236, 172, 102, 44,
        12, 36, 86, 138, 202, 170, 90, 54, 18, 48, 116, 72,
    ];
    let mut file = descriptor();
    file.voice = false;
    file.waveform.clear();
    file.filename = "station-announcement.wav".into();
    file.duration_ms = Some(48000);
    snapshot.messages = vec![
        text("$before", "Maya", "10:41", "Are we still meeting outside the station?"),
        MessageItem {
            audio: Some(voice),
            has_attachment: true,
            ..text("$audio", "Alex", "10:42", "Quick update before we meet")
        },
        text("$after", "Maya", "10:43", "Got it. I'll bring coffee for the walk."),
        MessageItem {
            audio: Some(file),
            has_attachment: true,
            ..text("$file", "Alex", "10:44", "Here's the station announcement too.")
        },
        MessageItem {
            gallery: vec![GalleryItem {
                index: 3,
                label: "Voice note · alternate route".into(),
                image: None,
                full_image: None,
                audio: Some(descriptor()),
                video: None,
                export: None,
                metadata: None,
            }],
            has_attachment: true,
            ..text("$gallery", "Maya", "10:45", "And one more route option, if the gate is busy.")
        },
    ];
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::State {
        state: audio::PlaybackState::Playing,
        position_ms: 12400,
        duration_ms: Some(32000),
        muted: false,
    });
    ui.play_inline_audio(&app, &view, "$file", None);
    let (target, attachment) = play(&mut rx);
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::State {
        state: audio::PlaybackState::Playing,
        position_ms: 7000,
        duration_ms: Some(48000),
        muted: false,
    });
    ui.composer.set_text("Sounds good — see you there!");
    for (name, theme) in [
        ("light", Appearance::Light),
        ("dark", Appearance::Dark),
        ("auto", Appearance::Auto),
    ] {
        ui.model.borrow_mut().appearance = theme;
        ui.retheme(&app);
        for (size, width, height) in [("wide", 110, 34), ("narrow", 56, 32)] {
            app.resize(width, height);
            ui.responsive(&app);
            ui.render_timeline(&app);
            app.render();
            ui.timeline.scroll_to(0.0, 0.0);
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
                    let bg = super::super::super::appearance::color_snapshot(&app, cell.bg);
                    let fg = super::super::super::appearance::color_snapshot(&app, cell.fg);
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
            std::fs::write(format!("{directory}/inline-{name}-{size}.svg"), svg).unwrap();
            std::fs::write(format!("{directory}/inline-{name}-{size}.txt"), frame.text()).unwrap();
        }
    }
}

#[test]
fn actual_gallery_inline_play_keeps_original_item_ordinal() {
    let (app, ui, mut rx, view) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].audio = None;
    snapshot.messages[0].gallery = vec![GalleryItem {
        index: 5,
        label: "Voice note".into(),
        image: None,
        full_image: None,
        audio: Some(descriptor()),
        video: None,
        export: None,
        metadata: None,
    }];
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    while rx.try_recv().is_ok() {}
    let control = ui
        .audio
        .borrow()
        .controls
        .iter()
        .find(|control| control.target.item == Some(5))
        .unwrap()
        .play_control
        .upgrade()
        .unwrap();
    control.focus();
    app.press("enter");
    let (target, attachment) = play(&mut rx);
    assert_eq!(target.view, view);
    assert_eq!(target.item, Some(5));
    assert_eq!(attachment, descriptor());
    assert_eq!(ui.model.borrow().dialog, None);
}

#[test]
fn ended_inline_waveform_keeps_its_playhead_at_the_end() {
    let (app, ui, mut rx, view) = setup();
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, attachment) = play(&mut rx);
    ui.receive_audio(&app, target, attachment, audio::AudioUpdate::State {
        state: audio::PlaybackState::Ended,
        position_ms: 20000,
        duration_ms: Some(20000),
        muted: false,
    });
    assert!(app.text().contains("┃ 0:20 / 0:20"));
}

fn two_clips(ui: &ClientUi) {
    let mut message = ui.model.borrow().snapshot.messages[0].clone();
    message.id = Some("$second".into());
    message.body = "Second voice note".into();
    ui.model.borrow_mut().snapshot.messages.push(message);
}
fn actual_position(
    ui: &ClientUi,
    app: &App,
    target: &audio::Target,
    attachment: &audio::AudioAttachment,
    position: u64,
    state: audio::PlaybackState,
) {
    ui.receive_audio(app, target.clone(), attachment.clone(), audio::AudioUpdate::State {
        state,
        position_ms: position,
        duration_ms: Some(20000),
        muted: false,
    });
}
#[test]
fn switching_remembers_actual_position_and_resumes_new_owner_without_autoresuming_other_clips() {
    let (app, ui, mut rx, view) = setup();
    two_clips(&ui);
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (first, attachment, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
    actual_position(&ui, &app, &first, &attachment, 6500, audio::PlaybackState::Playing);
    ui.play_inline_audio(&app, &view, "$second", None);
    let (second, second_audio, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
    ui.render_timeline(&app);
    assert!(app.text().contains("Resume"));
    assert!(app.text().contains("0:06 / 0:20"));
    actual_position(&ui, &app, &second, &second_audio, 20000, audio::PlaybackState::Ended);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. }))
    );
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (resumed, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 6500);
    assert_ne!(resumed.owner, first.owner);
    ui.play_inline_audio(&app, &view, "$second", None);
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 0, "Ended clips replay from zero");
}
#[test]
fn expanded_remembered_clip_starts_new_owner_but_ordinary_pause_keeps_owner_and_explicit_stop_resets()
 {
    let (app, ui, mut rx, view) = setup();
    two_clips(&ui);
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (first, attachment, _) = play_at(&mut rx);
    actual_position(&ui, &app, &first, &attachment, 6500, audio::PlaybackState::Paused);
    ui.play_inline_audio(&app, &view, "$audio", None);
    assert!(std::iter::from_fn(||rx.try_recv().ok()).any(|intent|matches!(intent,Intent::ControlAudio {target,control:audio::AudioControl::Play,..} if target==first)));
    ui.play_inline_audio(&app, &view, "$second", None);
    let (second, second_audio, _) = play_at(&mut rx);
    ui.release_audio(&app);
    ui.receive_audio(&app, second, second_audio, audio::AudioUpdate::Stopped);
    while rx.try_recv().is_ok() {}
    ui.expand_audio(&app, &first, &attachment);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. }))
    );
    ui.audio_action(&app, AudioAction::Toggle);
    let (resumed, resumed_audio, offset) = play_at(&mut rx);
    assert_eq!(offset, 6500);
    assert_ne!(resumed.owner, first.owner);
    actual_position(&ui, &app, &resumed, &resumed_audio, 8000, audio::PlaybackState::Playing);
    ui.audio_action(&app, AudioAction::Stop);
    ui.receive_audio(&app, resumed, resumed_audio, audio::AudioUpdate::Stopped);
    ui.audio_action(&app, AudioAction::Toggle);
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 0, "explicit Stop resets resume point; Pause does not");
}
#[test]
fn remembered_positions_survive_room_navigation_but_not_descriptor_changes_or_account_identity() {
    let (app, ui, mut rx, view) = setup();
    two_clips(&ui);
    let initial = ui.model.borrow().snapshot.clone();
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (first, attachment, _) = play_at(&mut rx);
    actual_position(&ui, &app, &first, &attachment, 6500, audio::PlaybackState::Playing);
    let other = ViewKey { room: "!other:example.org".into(), thread: None };
    ui.select_view(&app, other.clone());
    ui.receive_audio(&app, first.clone(), attachment.clone(), audio::AudioUpdate::Stopped);
    let mut away = initial.clone();
    away.view = Some(other);
    ui.receive(&app, BackendEvent::Snapshot(away));
    ui.select_view(&app, view.clone());
    ui.receive(&app, BackendEvent::Snapshot(initial.clone()));
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (resumed, audio, offset) = play_at(&mut rx);
    assert_eq!(offset, 6500);
    actual_position(&ui, &app, &resumed, &audio, 9000, audio::PlaybackState::Playing);
    let mut edited = initial.clone();
    edited.messages[0].audio.as_mut().unwrap().caption_revision = [9; 32];
    ui.receive(&app, BackendEvent::Snapshot(edited));
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (changed, audio, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
    actual_position(&ui, &app, &changed, &audio, 4000, audio::PlaybackState::Playing);
    ui.model.borrow_mut().user_id = "@different:example.org".into();
    ui.play_inline_audio(&app, &view, "$second", None);
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
    assert!(ui.audio.borrow().remembered.is_empty());
    ui.receive(&app, BackendEvent::LoggedOut);
    assert!(ui.audio.borrow().remembered.is_empty());
}
#[test]
fn remembered_cache_is_bounded_and_gallery_ordinals_have_independent_positions() {
    let (app, ui, mut rx, view) = setup();
    let mut gallery = ui.model.borrow().snapshot.messages[0].clone();
    gallery.audio = None;
    gallery.gallery = [2, 5]
        .into_iter()
        .map(|index| {
            GalleryItem {
                index,
                label: format!("Voice {index}"),
                image: None,
                full_image: None,
                audio: Some(descriptor()),
                video: None,
                export: None,
                metadata: None,
            }
        })
        .collect();
    ui.model.borrow_mut().snapshot.messages[0] = gallery;
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", Some(5));
    let (target, audio, _) = play_at(&mut rx);
    actual_position(&ui, &app, &target, &audio, 6500, audio::PlaybackState::Playing);
    ui.play_inline_audio(&app, &view, "$audio", Some(2));
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
    ui.play_inline_audio(&app, &view, "$audio", Some(5));
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 6500);
    for index in 0..(MAX_REMEMBERED_AUDIO + 2) {
        let mut message = MessageItem {
            id: Some(format!("$clip{index}")),
            audio: Some(descriptor()),
            ..Default::default()
        };
        message.body = "Voice".into();
        ui.model.borrow_mut().snapshot.messages.push(message);
        ui.play_inline_audio(&app, &view, &format!("$clip{index}"), None);
        let (target, audio, _) = play_at(&mut rx);
        actual_position(&ui, &app, &target, &audio, 1000, audio::PlaybackState::Playing);
    }
    assert_eq!(ui.audio.borrow().remembered.len(), MAX_REMEMBERED_AUDIO);
    assert!(
        ui.audio
            .borrow()
            .remembered
            .iter()
            .all(|entry| entry.target.event != "$clip0")
    );
}

#[test]
fn concealed_spoiler_discards_remembered_position_before_reveal_or_source_reuse() {
    use crate::backend::rich_text::{RichBody, RichRun};
    let (app, ui, mut rx, view) = setup();
    two_clips(&ui);
    while rx.try_recv().is_ok() {}
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (target, audio, _) = play_at(&mut rx);
    actual_position(&ui, &app, &target, &audio, 6500, audio::PlaybackState::Playing);
    ui.play_inline_audio(&app, &view, "$second", None);
    let _ = play_at(&mut rx);
    let mut hidden = ui.model.borrow().snapshot.clone();
    hidden.messages[0].rich_body = Some(std::sync::Arc::new(RichBody {
        revision: [4; 32],
        runs: vec![RichRun {
            text: "Concealed voice caption".into(),
            spoiler: true,
            ..Default::default()
        }],
    }));
    ui.receive(&app, BackendEvent::Snapshot(hidden.clone()));
    assert!(
        ui.audio
            .borrow()
            .remembered
            .iter()
            .all(|entry| entry.target.event != "$audio")
    );
    ui.play_inline_audio(&app, &view, "$audio", None);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::PlayAudio { .. }))
    );
    hidden.messages[0].rich_body = None;
    ui.receive(&app, BackendEvent::Snapshot(hidden));
    ui.play_inline_audio(&app, &view, "$audio", None);
    let (_, _, offset) = play_at(&mut rx);
    assert_eq!(offset, 0);
}

#[test]
fn inspector_tab_reaches_standalone_and_sixth_gallery_audio_in_both_layouts() {
    for width in [110, 76] {
        for item in [None, Some(5)] {
            let (app, ui, mut rx, view) = setup();
            app.resize(width, 26);
            let mut snapshot = ui.model.borrow().snapshot.clone();
            if item.is_some() {
                snapshot.messages[0].audio = None;
                snapshot.messages[0].gallery = (0..6)
                    .map(|index| {
                        GalleryItem {
                            index,
                            label: format!("Attachment {}", index + 1),
                            image: None,
                            full_image: None,
                            video: None,
                            export: None,
                            metadata: None,
                            audio: matches!(index, 2 | 5).then(descriptor),
                        }
                    })
                    .collect();
            }
            let message = snapshot.messages[0].clone();
            ui.receive(&app, BackendEvent::Snapshot(snapshot));
            ui.composer.set_text("Keep unsent gallery draft");
            ui.inspect_message(&app, message_interaction::Target::new(&view, &message).unwrap());
            app.render();
            while rx.try_recv().is_ok() {}
            let (sixth_play, sixth_expand) = {
                let audio = ui.audio.borrow();
                let control = audio
                    .controls
                    .iter()
                    .rev()
                    .find(|control| control.target.item == item)
                    .unwrap();
                (control.play_control.upgrade().unwrap(), control.expand_control.upgrade().unwrap())
            };
            let body = if width < 100 {
                &ui.modal_body
            } else {
                &ui.details_body
            };
            body.focus();
            for _ in 0..40 {
                if sixth_play.is_focused() {
                    break;
                }
                app.press("tab");
                app.render();
            }
            assert!(sixth_play.is_focused(), "Tab must reach nested item six at width {width}");
            if item.is_some() {
                assert!(body.scroll_position().1 > 0.0, "Tab scrolls the nested action into view");
            }
            let action_rect = sixth_play.rect();
            let viewport = body.rect();
            assert!(
                action_rect.screen_y >= viewport.screen_y &&
                    action_rect.screen_y + f64::from(action_rect.height) <=
                        viewport.screen_y + f64::from(viewport.height),
                "nested Play must be painted inside inspector viewport: width={width}, item={item:?}, action={action_rect:?}, viewport={viewport:?}",
            );
            app.press("enter");
            let (target, attachment) = play(&mut rx);
            assert_eq!(target.item, item);
            ui.receive_audio(&app, target.clone(), attachment, audio::AudioUpdate::State {
                state: audio::PlaybackState::Playing,
                position_ms: 7_000,
                duration_ms: Some(20_000),
                muted: false,
            });
            app.press("tab");
            app.render();
            assert!(sixth_expand.is_focused());
            let action_rect = sixth_expand.rect();
            let viewport = body.rect();
            assert!(
                action_rect.screen_y >= viewport.screen_y &&
                    action_rect.screen_y + f64::from(action_rect.height) <=
                        viewport.screen_y + f64::from(viewport.height),
                "nested Expand must be painted inside inspector viewport",
            );
            app.press("enter");
            app.render();
            assert_eq!(ui.model.borrow().dialog, Some(Dialog::Audio));
            assert_eq!(ui.audio.borrow().session.as_ref().unwrap().target.owner, target.owner);
            app.press("escape");
            app.render();
            assert_eq!(ui.model.borrow().dialog, (width < 100).then_some(Dialog::MessageDetails));
            assert!(ui.inspector_visible());
            assert_eq!(ui.composer.text(), "Keep unsent gallery draft");
            assert!(!std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| {
                matches!(
                    intent,
                    Intent::PlayAudio { .. } | Intent::StopAudio { .. } | Intent::Send { .. }
                )
            }));
        }
    }
}
