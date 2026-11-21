use opentui::testing::TestApp;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::*;

struct Files(PathBuf);
impl Files {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ode-picker-ui-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        image::RgbaImage::new(32, 24)
            .save(path.join("screenshot with spaces.png"))
            .unwrap();
        std::fs::write(path.join("report.txt"), "Hello attachment").unwrap();
        Self(path)
    }
    fn image(&self) -> PathBuf {
        self.0.join("screenshot with spaces.png")
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup() -> (TestApp, ClientUi, UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(110, 36, appearance::options());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::super::demo::snapshot()));
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn complete(ui: &ClientUi, app: &App) {
    let state = ui.attachment.borrow();
    let path = state.path.clone().unwrap();
    let message = Inspected {
        epoch: ui.model.borrow().dialog_epoch,
        generation: state.generation,
        result: attachment::inspect(&path),
        path,
    };
    drop(state);
    ui.attachment_inspected(app, message);
}

fn uploaded(rx: &mut UnboundedReceiver<Intent>) -> Vec<(ViewKey, String)> {
    let mut uploads = vec![];
    while let Ok(intent) = rx.try_recv() {
        if let Intent::Upload { view, path, .. } = intent {
            uploads.push((view, path));
        }
    }
    uploads
}

#[test]
fn native_selection_returns_to_preview_and_requires_explicit_confirmation() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    app.type_text("Keep this unsent draft");
    let chosen = files.image();
    let path = chosen.clone();
    let calls = Rc::new(Cell::new(0));
    let counted = calls.clone();
    ui.attachment.borrow_mut().picker = Rc::new(move |_| {
        counted.set(counted.get() + 1);
        Ok(Some(path.clone()))
    });
    app.press("ctrl+o");
    assert!(ui.modal_input.is_focused());
    app.press("tab");
    assert!(ui.upload_browse.is_focused());
    assert!(app.render().text().contains("› Browse…"));
    app.press("enter");
    assert_eq!(calls.get(), 1);
    assert_eq!(ui.modal_input.value(), chosen.to_str().unwrap());
    assert!(ui.modal_input.is_focused());
    complete(&ui, &app);
    let preview = app.render().text();
    assert!(preview.contains("screenshot with spaces.png"));
    assert!(preview.contains("image/png") && preview.contains("32 × 24"));
    assert!(ui.attachment.borrow().picture.is_some());
    assert!(uploaded(&mut rx).is_empty());
    assert_eq!(ui.composer.text(), "Keep this unsent draft");
    app.press("tab");
    app.press("tab");
    app.press("enter");
    assert_eq!(uploaded(&mut rx).len(), 1);
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Keep this unsent draft");
}

#[test]
fn browse_shortcut_is_modal_scoped_and_cancel_preserves_existing_path_and_preview() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    let calls = Rc::new(Cell::new(0));
    let called = calls.clone();
    ui.attachment.borrow_mut().picker = Rc::new(move |_| {
        called.set(called.get() + 1);
        Ok(None)
    });
    app.press("ctrl+b");
    ui.open_dialog(&app, Dialog::Join);
    app.press("ctrl+b");
    assert_eq!(calls.get(), 0);
    app.press("escape");
    app.press("ctrl+o");
    app.feed(format!("\x1b[200~{}\x1b[201~", files.image().display()).as_bytes());
    complete(&ui, &app);
    let picture = ui.attachment.borrow().picture.as_ref().unwrap().id();
    let before = ui.modal_input.value();
    for key in [b"\x02".as_slice(), b"\x1b[98;5u".as_slice()] {
        app.feed(key);
        assert_eq!(ui.modal_input.value(), before);
        assert_eq!(ui.attachment.borrow().picture.as_ref().unwrap().id(), picture);
        assert!(ui.modal_input.is_focused());
        assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    }
    assert_eq!(calls.get(), 2);
    app.render();
    let rect = ui.upload_browse.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert_eq!(calls.get(), 3);
    assert!(uploaded(&mut rx).is_empty());
}

#[test]
fn pasted_paths_share_preview_validation_and_early_enter_is_an_explicit_confirmation() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    app.press("ctrl+o");
    app.feed(format!("\x1b[200~{}\x1b[201~", files.image().display()).as_bytes());
    app.press("enter");
    assert!(uploaded(&mut rx).is_empty());
    complete(&ui, &app);
    let uploads = uploaded(&mut rx);
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].1, files.image().to_str().unwrap());
    assert!(ui.model.borrow().dialog.is_none());
    app.press("ctrl+o");
    app.type_text(files.0.join("missing.png").to_str().unwrap());
    app.press("enter");
    complete(&ui, &app);
    assert!(uploaded(&mut rx).is_empty());
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert!(app.render().text().contains("Could not find this attachment"));
    assert!(ui.modal_input.is_focused());
}

#[test]
fn stale_inspection_cannot_replace_a_new_path_or_send_after_the_dialog_is_closed() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    app.press("ctrl+o");
    app.type_text(files.image().to_str().unwrap());
    let stale = Inspected {
        epoch: ui.model.borrow().dialog_epoch,
        generation: ui.attachment.borrow().generation,
        path: files.image(),
        result: attachment::inspect(&files.image()),
    };
    ui.modal_input.set_value(files.0.join("report.txt").to_str().unwrap());
    ui.attachment_path_changed(&app);
    ui.attachment_inspected(&app, stale.clone());
    assert!(ui.attachment.borrow().result.is_none());
    complete(&ui, &app);
    assert!(app.render().text().contains("text/plain"));
    assert!(ui.attachment.borrow().picture.is_none());
    app.press("escape");
    app.press("ctrl+o");
    ui.attachment_inspected(&app, stale);
    assert!(ui.modal_input.value().is_empty());
    assert!(ui.attachment.borrow().result.is_none());
    assert!(uploaded(&mut rx).is_empty());
}

#[test]
fn native_picker_failure_keeps_the_path_editable_and_preview_footer_fits_small_terminals() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    ui.attachment.borrow_mut().picker =
        Rc::new(|_| Err("Native browser unavailable; paste a file path instead.".into()));
    app.press("ctrl+o");
    app.press("ctrl+b");
    assert!(app.render().text().contains("Native browser unavailable"));
    assert!(ui.modal_input.is_focused());
    app.type_text(files.image().to_str().unwrap());
    complete(&ui, &app);
    assert!(ui.attachment.borrow().feedback.is_none());
    for (width, height) in [(110, 36), (50, 18), (28, 12), (28, 8)] {
        app.resize(width, height);
        app.render();
        let modal = ui.modal.rect();
        let footer = ui.modal_buttons.rect();
        assert!(modal.width <= 58.0);
        assert!(footer.screen_y + 1.0 <= f64::from(height));
        assert_eq!(footer.height, 1.0);
        for action in ui.modal_buttons.children() {
            let action = action.rect();
            assert!(action.screen_x >= modal.screen_x);
            assert!(
                action.screen_x + f64::from(action.width) <=
                    modal.screen_x + f64::from(modal.width)
            );
        }
        assert!(ui.modal_input.is_focused());
    }
    assert!(uploaded(&mut rx).is_empty());
}

#[test]
fn debounced_background_inspection_wakes_the_ui_without_any_more_keyboard_input() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    app.press("ctrl+o");
    app.type_text(files.image().to_str().unwrap());
    app.advance(Duration::from_millis(125));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while ui.attachment.borrow().result.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        app.advance(Duration::ZERO);
    }
    assert!(ui.attachment.borrow().result.as_ref().unwrap().is_ok());
    assert!(app.render().text().contains("32 × 24"));
    assert!(uploaded(&mut rx).is_empty());
}

#[test]
fn an_inspection_result_retries_a_full_ui_queue_and_still_reaches_review() {
    let files = Files::new();
    let (app, ui, mut rx) = setup();
    app.press("ctrl+o");
    app.type_text(files.image().to_str().unwrap());
    let message = Inspected {
        epoch: ui.model.borrow().dialog_epoch,
        generation: ui.attachment.borrow().generation,
        path: files.image(),
        result: attachment::inspect(&files.image()),
    };
    let proxy = app.proxy();
    for _ in 0..opentui::app::PROXY_CAPACITY {
        proxy.send(0_u8).unwrap();
    }
    assert_eq!(proxy.send(0_u8), Err(opentui::app::ProxyError::Full));
    let started = std::sync::Arc::new(std::sync::Barrier::new(2));
    let worker_started = started.clone();
    let worker = std::thread::spawn(move || {
        worker_started.wait();
        publish_inspection(&proxy, message);
    });
    started.wait();
    std::thread::sleep(Duration::from_millis(25));
    assert!(!worker.is_finished(), "the completion waits for UI capacity instead of being lost");
    app.advance(Duration::ZERO);
    worker.join().unwrap();
    app.advance(Duration::ZERO);
    assert!(app.render().text().contains("32 × 24"));
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert!(uploaded(&mut rx).is_empty());
}

#[test]
fn attachment_shortcut_rejects_unsupported_targets_before_opening_a_picker() {
    let (app, ui, mut rx) = setup();
    let calls = Rc::new(Cell::new(0));
    let called = calls.clone();
    ui.attachment.borrow_mut().picker = Rc::new(move |_| {
        called.set(called.get() + 1);
        Ok(None)
    });
    ui.model.borrow_mut().view.as_mut().unwrap().thread = Some("$thread".into());
    app.press("ctrl+o");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.status.text().contains("Open the main room"));
    let room = ui.model.borrow().view.as_ref().unwrap().room.clone();
    {
        let mut model = ui.model.borrow_mut();
        model.view.as_mut().unwrap().thread = None;
        model
            .snapshot
            .rooms
            .iter_mut()
            .find(|entry| entry.id == room)
            .unwrap()
            .kind = RoomKind::Invite;
    }
    app.press("ctrl+o");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.status.text().contains("joined conversation"));
    assert_eq!(calls.get(), 0);
    assert!(uploaded(&mut rx).is_empty());
}

fn real_setup() -> (TestApp, ClientUi, UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(110, 36, appearance::options());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let snapshot = super::super::super::demo::snapshot();
    let room = snapshot
        .rooms
        .iter()
        .find(|room| room.kind == RoomKind::Room)
        .unwrap()
        .id
        .clone();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.select_view(&app, ViewKey { room, thread: None });
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn open_limit_check(app: &TestApp, ui: &ClientUi, rx: &mut UnboundedReceiver<Intent>) -> u64 {
    app.press("ctrl+o");
    let mut owner = None;
    while let Ok(intent) = rx.try_recv() {
        match intent {
            Intent::CheckUploadLimit { owner: requested } => owner = Some(requested),
            Intent::Upload { .. } => panic!("opening attachment review must not upload"),
            _ => {},
        }
    }
    let owner = owner.expect("real account attachment review requests its server limit");
    assert_eq!(owner, ui.model.borrow().dialog_epoch);
    owner
}

fn sparse_movie(files: &Files) -> PathBuf {
    let path = files.0.join("oversized recording.mov");
    std::fs::File::create(&path).unwrap().set_len(40_473_229).unwrap();
    path
}

fn attach_action(ui: &ClientUi) -> Text {
    ui.dialog_actions
        .borrow()
        .iter()
        .find(|(_, role, _)| *role == ActionRole::Primary)
        .expect("attachment confirmation has a primary action")
        .0
        .clone()
}

#[test]
fn oversized_movie_is_blocked_and_browsing_a_small_replacement_reuses_the_confirmation() {
    let files = Files::new();
    let movie = sparse_movie(&files);
    let (app, ui, mut rx) = real_setup();
    app.type_text("Keep my draft across attachment validation");
    let owner = open_limit_check(&app, &ui, &mut rx);
    let chosen = movie.clone();
    ui.attachment.borrow_mut().picker = Rc::new(move |_| Ok(Some(chosen.clone())));
    app.press("ctrl+b");
    ui.receive(&app, BackendEvent::UploadLimit { owner, result: Ok(Some(25_165_824)) });
    complete(&ui, &app);
    let screen = app.render().text();
    assert!(screen.contains("24 MiB") && screen.contains("38.6 MiB"), "{screen}");
    let attach = attach_action(&ui);
    assert!(!attach.is_focusable());
    assert!(ui.attachment.borrow().picture.is_none(), "MOV preflight is metadata-only");
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert!(uploaded(&mut rx).is_empty());
    let small = files.image();
    let chosen = small.clone();
    ui.attachment.borrow_mut().picker = Rc::new(move |_| Ok(Some(chosen.clone())));
    app.press("ctrl+b");
    complete(&ui, &app);
    app.render();
    assert_eq!(
        attach_action(&ui).id(),
        attach.id(),
        "validation updates the existing confirmation"
    );
    assert!(attach.is_focusable());
    assert!(ui.attachment.borrow().picture.is_some());
    assert!(ui.modal_input.is_focused());
    assert!(uploaded(&mut rx).is_empty());
    let rect = attach.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    let uploads = uploaded(&mut rx);
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].1, small.to_str().unwrap());
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert!(ui.attachment.borrow().preparing);
    ui.receive(&app, BackendEvent::UploadPrepared { owner, result: Ok(()) });
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Keep my draft across attachment validation");
}

#[test]
fn early_confirmation_waits_for_both_results_and_old_limits_cannot_authorize_a_reopened_dialog() {
    let files = Files::new();
    let movie = sparse_movie(&files);
    for metadata_first in [true, false] {
        let (app, ui, mut rx) = real_setup();
        let owner = open_limit_check(&app, &ui, &mut rx);
        app.paste(movie.to_str().unwrap());
        app.press("enter");
        assert!(uploaded(&mut rx).is_empty());
        if metadata_first {
            complete(&ui, &app);
            assert!(uploaded(&mut rx).is_empty());
            assert!(app.render().text().contains("Checking server upload limit"));
            ui.receive(&app, BackendEvent::UploadLimit { owner, result: Ok(Some(25_165_824)) });
        } else {
            ui.receive(&app, BackendEvent::UploadLimit { owner, result: Ok(Some(25_165_824)) });
            assert!(uploaded(&mut rx).is_empty());
            complete(&ui, &app);
        }
        assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
        assert!(!attach_action(&ui).is_focusable());
        assert!(uploaded(&mut rx).is_empty());
        app.press("escape");
        let current_owner = open_limit_check(&app, &ui, &mut rx);
        assert_ne!(owner, current_owner);
        ui.receive(&app, BackendEvent::UploadLimit { owner, result: Ok(Some(0)) });
        app.paste(files.image().to_str().unwrap());
        app.press("enter");
        complete(&ui, &app);
        assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
        assert!(app.render().text().contains("Checking server upload limit"));
        assert!(uploaded(&mut rx).is_empty());
        ui.receive(&app, BackendEvent::UploadLimit {
            owner: current_owner,
            result: Ok(Some(25_165_824)),
        });
        assert_eq!(
            uploaded(&mut rx).len(),
            1,
            "only the current owner's checked limit releases explicit confirmation"
        );
        ui.receive(&app, BackendEvent::UploadPrepared { owner: current_owner, result: Ok(()) });
        assert!(ui.model.borrow().dialog.is_none());
    }
}

#[test]
fn unavailable_server_limit_releases_a_pending_normal_upload_instead_of_hanging() {
    let files = Files::new();
    let (app, ui, mut rx) = real_setup();
    let owner = open_limit_check(&app, &ui, &mut rx);
    app.paste(files.image().to_str().unwrap());
    app.press("enter");
    complete(&ui, &app);
    assert!(uploaded(&mut rx).is_empty());
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    ui.receive(&app, BackendEvent::UploadLimit {
        owner,
        result: Err("fixture: server config unavailable".into()),
    });
    let uploads = uploaded(&mut rx);
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].1, files.image().to_str().unwrap());
    ui.receive(&app, BackendEvent::UploadPrepared { owner, result: Ok(()) });
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn overload_keeps_the_reviewed_attachment_and_reenables_confirmation() {
    let files = Files::new();
    let app = TestApp::with_options(110, 36, appearance::options());
    let (tx, _rx) = super::super::super::command_queue::channel();
    for _ in 0..super::super::super::command_queue::CAPACITY {
        tx.send(Intent::Join("queued".into())).unwrap();
    }
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx), false);
    let snapshot = super::super::super::demo::snapshot();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.select_view(&app, ViewKey { room: "!studio:example.org".into(), thread: None });
    app.press("ctrl+o");
    app.advance(Duration::ZERO);
    assert!(ui.attachment.borrow().limit_checked);
    let path = files.image();
    app.paste(path.to_str().unwrap());
    complete(&ui, &app);
    app.press("enter");
    app.advance(Duration::ZERO);
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    assert_eq!(ui.modal_input.value(), path.to_str().unwrap());
    assert!(!ui.attachment.borrow().preparing);
    assert!(attach_action(&ui).is_focusable());
    assert!(app.render().text().contains("Too many requests"));

    // A rejection after admission (the ordered upload lane or file preparation) has the same
    // recovery behavior and never clears a newer attachment dialog.
    let owner = ui.model.borrow().dialog_epoch;
    ui.attachment.borrow_mut().preparing = true;
    ui.receive(&app, BackendEvent::UploadPrepared {
        owner,
        result: Err("fixture: preparation failed".into()),
    });
    assert!(!ui.attachment.borrow().preparing);
    assert_eq!(ui.modal_input.value(), path.to_str().unwrap());
    ui.receive(&app, BackendEvent::UploadPrepared { owner: owner.wrapping_sub(1), result: Ok(()) });
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
}

#[test]
fn unknown_server_limit_still_explains_the_local_attachment_cap() {
    let files = Files::new();
    let path = files.0.join("large.mov");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(super::super::super::upload_limits::MAX_ATTACHMENT_BYTES + 1)
        .unwrap();
    let (app, ui, mut rx) = real_setup();
    let owner = open_limit_check(&app, &ui, &mut rx);
    app.paste(path.to_str().unwrap());
    complete(&ui, &app);
    ui.receive(&app, BackendEvent::UploadLimit {
        owner,
        result: Err("fixture unavailable".into()),
    });
    let screen = app.render().text();
    assert!(screen.contains("ode’s 128 MiB attachment limit"), "{screen}");
    assert!(!attach_action(&ui).is_focusable());
    app.press("enter");
    assert!(uploaded(&mut rx).is_empty());
}
