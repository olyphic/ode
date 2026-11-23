//! Original-image dialogs exercised through chat widgets and native rendering.
use std::io::Cursor;
use std::sync::Arc;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use matrix_sdk::ruma::events::room::MediaSource;
use opentui::native::{Capture, ImageProtocol};
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!pictures:example.org";
const EVENT: &str = "$picture";

fn descriptor(name: &str, width: u32, height: u32) -> media::ImageAttachment {
    media::ImageAttachment {
        source: MediaSource::Plain(format!("mxc://example.org/{name}").try_into().unwrap()),
        width: Some(width),
        height: Some(height),
        mime: Some("image/png".into()),
        size: Some(1000),
    }
}

fn png(width: u32, height: u32) -> Arc<Vec<u8>> {
    let picture =
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(width, height, Rgba([240, 40, 20, 255])));
    let mut bytes = Cursor::new(Vec::new());
    picture.write_to(&mut bytes, ImageFormat::Png).unwrap();
    Arc::new(bytes.into_inner())
}

fn setup() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(100, 50, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![
                RoomItem {
                    id: ROOM.into(),
                    name: "Pictures".into(),
                    ..Default::default()
                },
                RoomItem {
                    id: "!other:example.org".into(),
                    name: "Other conversation".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
    );
    ui.select_view(&app, ViewKey { room: ROOM.into(), thread: None });
    show(&ui, &app, descriptor("original", 1600, 1200));
    while rx.try_recv().is_ok() {}
    app.render();
    (app, ui, rx)
}

fn show(ui: &ClientUi, app: &App, original: media::ImageAttachment) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = vec![MessageItem {
        id: Some(EVENT.into()),
        sender: "Alice".into(),
        sender_id: "@alice:example.org".into(),
        body: "A landscape from Alice".into(),
        has_attachment: true,
        image: Some(descriptor("thumbnail", 16, 16)),
        full_image: Some(original),
        ..Default::default()
    }];
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}

fn ready_inline(ui: &ClientUi, app: &TestApp) -> ImageView {
    ui.receive(app, BackendEvent::ImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: descriptor("thumbnail", 16, 16),
        result: Ok(png(16, 16)),
    });
    let key = ImageTarget::new(ROOM, EVENT);
    let picture = match &ui.previews.borrow().get(&key).unwrap().state {
        PreviewState::Ready(picture) => picture.clone(),
        _ => panic!("inline image did not become ready"),
    };
    picture.protocol(ImageProtocol::Blocks);
    app.render();
    picture
}

fn full_requests(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
) -> Vec<(String, String, media::ImageAttachment)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::LoadFullImage { target: ImageTarget { room, event, .. }, image } => {
                    Some((room, event, image))
                },
                Intent::Send { .. } => panic!("image interaction must not send the chat draft"),
                _ => None,
            }
        })
        .collect()
}

fn find(frame: &Capture, text: &str) -> (u16, u16) {
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut found = String::new();
            for column in x..frame.width {
                found.push_str(&frame.cell(column, y).unwrap().symbol);
                if found == text {
                    return (x as u16, y as u16);
                }
                if !text.starts_with(&found) {
                    break;
                }
            }
        }
    }
    panic!("{text:?} is absent from:\n{}", frame.text());
}

#[test]
fn clicking_ready_inline_image_requests_original_and_escape_preserves_view_and_draft() {
    let (app, ui, mut rx) = setup();
    app.type_text("Keep my conversation draft");
    let view = ui.model.borrow().view.clone();
    let picture = ready_inline(&ui, &app);
    let bounds = picture.rect();
    app.click(bounds.screen_x as u16 + 1, bounds.screen_y as u16 + 1);
    let requests = full_requests(&mut rx);
    assert_eq!(requests, [(ROOM.into(), EVENT.into(), descriptor("original", 1600, 1200))]);
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Image)));
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    assert!(viewer.root.is_visible());
    let frame = app.render();
    assert!(frame.text().contains("Loading original image"));
    assert!(viewer.root.rect().width >= 90.0);
    app.press("escape");
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.model.borrow().view, view);
    assert!(ui.model.borrow().image_request.is_none());
    assert_eq!(ui.composer.text(), "Keep my conversation draft");
    assert!(picture.is_focused(), "closing the viewer restores its invoking inline image");
    assert!(!viewer.root.is_visible());
    assert!(full_requests(&mut rx).is_empty());
}

#[test]
fn native_view_image_menu_action_works_while_inline_preview_is_still_loading() {
    let (app, ui, mut rx) = setup();
    let frame = app.render();
    assert!(frame.text().contains("Loading image"));
    let (x, y) = find(&frame, "A landscape from Alice");
    app.click(x, y);
    assert!(
        !app.render().text().contains("View image"),
        "media controls stay out of the selected action strip"
    );
    let (x, y) = find(&app.render(), "More");
    app.click(x, y);
    let (x, y) = find(&app.render(), "View image");
    app.click(x, y);
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Image)));
    assert_eq!(full_requests(&mut rx), [(
        ROOM.into(),
        EVENT.into(),
        descriptor("original", 1600, 1200)
    )]);
}

#[test]
fn original_large_image_renders_and_native_keys_zoom_pan_fit_and_resize_without_reloading() {
    let (app, ui, mut rx) = setup();
    app.type_text("Draft survives image controls");
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: descriptor("original", 1600, 1200),
        result: Ok(png(1600, 1200)),
    });
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    let frame = app.render();
    assert!(!frame.text().contains("Loading original image"));
    assert_eq!(
        viewer.canvas.children().len(),
        1,
        "a full 1600×1200 source must pass the native original-image path"
    );
    let picture = viewer.canvas.children()[0].clone();
    let fitted = picture.rect();
    assert!(fitted.width > 0.0 && fitted.height > 0.0);
    app.type_text("+");
    app.render();
    assert!(picture.rect().width > fitted.width);
    assert!(picture.rect().height > fitted.height);
    for _ in 0..5 {
        app.press("right");
        app.press("down");
    }
    app.render();
    let panned = viewer.canvas.scroll_position();
    assert!(panned.0 > 0.0 && panned.1 > 0.0);
    app.type_text("0");
    app.render();
    assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    assert_eq!(picture.rect().width, fitted.width);
    assert_eq!(picture.rect().height, fitted.height);
    app.resize(72, 30);
    app.render();
    assert!(picture.rect().width <= viewer.canvas.rect().width);
    assert!(picture.rect().height <= viewer.canvas.rect().height);
    assert_eq!(ui.composer.text(), "Draft survives image controls");
    assert!(full_requests(&mut rx).is_empty(), "zoom and resize must reuse the loaded original");
}

#[test]
fn closed_or_replaced_image_requests_ignore_old_full_image_results() {
    let (app, ui, mut rx) = setup();
    let old = descriptor("original", 1600, 1200);
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    app.press("escape");
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: old.clone(),
        result: Ok(png(16, 16)),
    });
    assert!(ui.model.borrow().dialog.is_none());
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    assert!(!viewer.root.is_visible());
    assert!(viewer.canvas.children().is_empty());
    let edited = descriptor("edited-original", 1600, 1200);
    show(&ui, &app, edited.clone());
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx), [(ROOM.into(), EVENT.into(), edited.clone())]);
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: old,
        result: Ok(png(16, 16)),
    });
    assert!(viewer.canvas.children().is_empty());
    assert!(app.render().text().contains("Loading original image"));
    ui.select_view(&app, ViewKey { room: "!other:example.org".into(), thread: None });
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: edited,
        result: Ok(png(16, 16)),
    });
    assert!(
        viewer.canvas.children().is_empty(),
        "a response from the previous room must not paint into the new conversation"
    );
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!other:example.org");
}

#[test]
fn keyboard_preview_open_and_tabbed_close_keep_the_draft_out_of_the_send_queue() {
    let (app, ui, mut rx) = setup();
    app.type_text("Do not send while viewing");
    let picture = ready_inline(&ui, &app);
    picture.focus();
    app.press("enter");
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Image)));
    assert_eq!(full_requests(&mut rx).len(), 1);
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    assert!(viewer.canvas.is_focused());
    for _ in 1..viewer.controls.len() {
        app.press("tab");
    }
    assert!(
        viewer.controls.last().unwrap().is_focused(),
        "Tab must stay in the viewer and reach Close"
    );
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Do not send while viewing");
    assert!(picture.is_focused(), "closing the viewer restores its invoking inline image");
    assert!(full_requests(&mut rx).is_empty());
}

fn inline_pixels(frame: &Capture) -> usize {
    frame
        .cells
        .iter()
        .filter(|cell| {
            [cell.fg, cell.bg]
                .iter()
                .any(|color| (color.r, color.g, color.b) == (240, 40, 20))
        })
        .count()
}

fn assert_inline_is_not_painted_under_modal(app: &TestApp, ui: &ClientUi) {
    // Inspect the background image's own paint rather than relying on cell backgrounds covering it:
    // Kitty placements can sit above those backgrounds even when Blocks look correctly occluded.
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    let viewer_visible = viewer.root.is_visible();
    let modal_visible = ui.modal.is_visible();
    viewer.root.visible(false);
    ui.modal.visible(false);
    ui.backdrop.visible(false);
    assert_eq!(inline_pixels(&app.render()), 0, "chat graphics must not paint below a modal");
    viewer.root.visible(viewer_visible);
    ui.modal.visible(modal_visible);
    ui.backdrop.visible(true);
    app.render();
}

#[test]
fn inline_graphics_are_suspended_through_viewer_zoom_pan_and_modal_switch_and_restored_on_close() {
    let (app, ui, mut rx) = setup();
    let inline = ready_inline(&ui, &app);
    let before = inline.rect();
    let cached_id = inline.id();
    assert!(inline_pixels(&app.render()) > 0);
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    assert_inline_is_not_painted_under_modal(&app, &ui);
    assert_eq!(inline.rect(), before, "suppressing paint must retain the chat's image space");
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: descriptor("original", 1600, 1200),
        result: Ok(png(1600, 1200)),
    });
    for _ in 0..3 {
        app.type_text("+");
        app.press("right");
        app.press("down");
        assert_inline_is_not_painted_under_modal(&app, &ui);
        assert_eq!(inline.rect(), before);
    }
    app.resize(82, 36);
    assert_inline_is_not_painted_under_modal(&app, &ui);
    ui.open_dialog(&app, Dialog::Palette);
    assert_inline_is_not_painted_under_modal(&app, &ui);
    app.press("escape");
    assert!(inline_pixels(&app.render()) > 0);
    let key = ImageTarget::new(ROOM, EVENT);
    assert!(
        matches!(&ui.previews.borrow()[&key].state, PreviewState::Ready(widget) if widget.id() == cached_id)
    );
    assert!(rx.try_recv().is_err(), "restoring the cached preview must not fetch it again");
}

#[test]
fn inline_images_arriving_or_rebuilding_while_the_viewer_is_open_stay_suspended() {
    let (app, ui, mut rx) = setup();
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    let inline = ready_inline(&ui, &app);
    assert_inline_is_not_painted_under_modal(&app, &ui);
    let bounds = inline.rect();
    show(&ui, &app, descriptor("original", 1600, 1200));
    assert_inline_is_not_painted_under_modal(&app, &ui);
    assert_eq!(inline.rect(), bounds);
    app.press("escape");
    assert!(inline_pixels(&app.render()) > 0);
    assert!(rx.try_recv().is_err());
}

#[test]
fn modal_occlusion_includes_attached_images_evicted_from_the_preview_cache() {
    let (app, ui, mut rx) = setup();
    let inline = ready_inline(&ui, &app);
    let before = inline.rect();
    // Eviction releases the cache's handle; a card can still own this rendered image.
    ui.previews.borrow_mut().clear();
    ui.preview_order.borrow_mut().clear();
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    assert_inline_is_not_painted_under_modal(&app, &ui);
    assert_eq!(inline.rect(), before);
    app.press("escape");
    assert!(inline_pixels(&app.render()) > 0);
    assert_eq!(inline.rect(), before);
    assert!(rx.try_recv().is_err());
}

const MOUSE_DRAFT: &str = "Do not send while using image mouse controls";

fn ready_mouse_viewer() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let (app, ui, mut rx) = setup();
    app.type_text(MOUSE_DRAFT);
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: descriptor("original", 1600, 1200),
        result: Ok(png(1600, 1200)),
    });
    app.render();
    assert!(rx.try_recv().is_err());
    (app, ui, rx)
}

fn sgr(app: &TestApp, button: u8, point: (u16, u16), release: bool) {
    app.feed(
        format!(
            "\x1b[<{button};{};{}{}",
            point.0 + 1,
            point.1 + 1,
            if release { 'm' } else { 'M' }
        )
        .as_bytes(),
    );
}

fn canvas_point(ui: &ClientUi) -> (u16, u16) {
    let rect = ui.viewer.borrow().as_ref().unwrap().canvas.rect();
    (
        rect.screen_x as u16 + (rect.width * 0.65) as u16,
        rect.screen_y as u16 + (rect.height * 0.6) as u16,
    )
}

fn assert_mouse_did_not_touch_chat(
    ui: &ClientUi,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
    timeline: (f64, f64),
) {
    assert!(matches!(ui.model.borrow().dialog, Some(Dialog::Image)));
    assert_eq!(ui.model.borrow().view, Some(ViewKey { room: ROOM.into(), thread: None }));
    assert_eq!(ui.composer.text(), MOUSE_DRAFT);
    assert_eq!(ui.timeline.scroll_position(), timeline);
    assert!(
        rx.try_recv().is_err(),
        "viewer mouse controls must not load media, send text, or navigate chat"
    );
}

#[test]
fn raw_sgr_wheel_zooms_at_the_pointer_caps_at_eight_and_never_scrolls_the_chat() {
    let (app, ui, mut rx) = ready_mouse_viewer();
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    let picture = viewer.canvas.children()[0].clone();
    let fitted = picture.rect();
    let timeline = ui.timeline.scroll_position();
    let point = canvas_point(&ui);
    let fraction = (
        (f64::from(point.0) - fitted.screen_x) / f64::from(fitted.width),
        (f64::from(point.1) - fitted.screen_y) / f64::from(fitted.height),
    );
    sgr(&app, 64, point, false);
    app.render();
    let zoomed = picture.rect();
    assert_eq!(zoomed.width, fitted.width * 2.0);
    assert_eq!(zoomed.height, fitted.height * 2.0);
    assert!(
        (fraction.0 * f64::from(zoomed.width) - (f64::from(point.0) - zoomed.screen_x)).abs() <=
            2.0
    );
    assert!(
        (fraction.1 * f64::from(zoomed.height) - (f64::from(point.1) - zoomed.screen_y)).abs() <=
            2.0
    );
    for _ in 0..2 {
        sgr(&app, 64, point, false);
        app.render();
    }
    assert_eq!(picture.rect().width, fitted.width * 8.0);
    let capped_pan = viewer.canvas.scroll_position();
    sgr(&app, 64, point, false);
    app.render();
    assert_eq!(
        viewer.canvas.scroll_position(),
        capped_pan,
        "wheel at max zoom must preserve the pan"
    );
    for _ in 0..5 {
        sgr(&app, 65, point, false);
        app.render();
    }
    assert_eq!(picture.rect().width, fitted.width);
    assert_eq!(picture.rect().height, fitted.height);
    assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    sgr(&app, 0, point, false);
    sgr(&app, 32, (point.0 - 9, point.1 - 6), false);
    sgr(&app, 0, (point.0 - 9, point.1 - 6), true);
    app.render();
    assert_eq!(
        viewer.canvas.scroll_position(),
        (0.0, 0.0),
        "dragging at fit must not expose scrollbar overflow"
    );
    assert_mouse_did_not_touch_chat(&ui, &mut rx, timeline);
}

#[test]
fn raw_sgr_drag_pans_both_axes_and_release_over_close_does_not_activate_it() {
    let (app, ui, mut rx) = ready_mouse_viewer();
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    let timeline = ui.timeline.scroll_position();
    app.press("+");
    app.render();
    let from = canvas_point(&ui);
    let to = (from.0 - 9, from.1 - 6);
    let before = viewer.canvas.scroll_position();
    sgr(&app, 0, from, false);
    assert!(viewer.canvas.is_focused());
    sgr(&app, 32, to, false);
    app.render();
    let panned = viewer.canvas.scroll_position();
    assert!(panned.0 > before.0 && panned.1 > before.1);
    let close = viewer.controls.last().unwrap().rect();
    let outside = (close.screen_x as u16 + 1, close.screen_y as u16);
    sgr(&app, 32, outside, false);
    sgr(&app, 0, outside, true);
    app.render();
    assert_mouse_did_not_touch_chat(&ui, &mut rx, timeline);
    let released = viewer.canvas.scroll_position();
    sgr(&app, 32, (to.0 - 3, to.1 - 2), false);
    app.render();
    assert_eq!(
        viewer.canvas.scroll_position(),
        released,
        "stale motion after release must not keep panning"
    );
    assert_mouse_did_not_touch_chat(&ui, &mut rx, timeline);
}

#[test]
fn raw_sgr_wheel_over_toolbar_or_backdrop_does_not_zoom_or_navigate_the_chat() {
    let (app, ui, mut rx) = ready_mouse_viewer();
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    let picture = viewer.canvas.children()[0].clone();
    let fitted = picture.rect();
    let timeline = ui.timeline.scroll_position();
    let close = viewer.controls.last().unwrap().rect();
    for point in [(close.screen_x as u16 + 1, close.screen_y as u16), (0, 10)] {
        sgr(&app, 64, point, false);
        sgr(&app, 65, point, false);
        app.render();
        assert_eq!(picture.rect().width, fitted.width);
        assert_eq!(picture.rect().height, fitted.height);
    }
    assert_mouse_did_not_touch_chat(&ui, &mut rx, timeline);
}

#[test]
fn closing_mid_drag_and_reopening_clears_the_old_sgr_gesture() {
    let (app, ui, mut rx) = ready_mouse_viewer();
    let viewer = ui.viewer.borrow().as_ref().unwrap().clone();
    app.press("+");
    app.render();
    let from = canvas_point(&ui);
    sgr(&app, 0, from, false);
    sgr(&app, 32, (from.0 - 5, from.1 - 3), false);
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), MOUSE_DRAFT);
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(full_requests(&mut rx).len(), 1);
    ui.receive(&app, BackendEvent::FullImageLoaded {
        target: ImageTarget { room: ROOM.into(), event: EVENT.into(), item: None },
        image: descriptor("original", 1600, 1200),
        result: Ok(png(1600, 1200)),
    });
    app.render();
    assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    let point = canvas_point(&ui);
    sgr(&app, 64, point, false);
    app.render();
    let zoomed = viewer.canvas.scroll_position();
    sgr(&app, 32, (point.0 - 8, point.1 - 5), false);
    app.render();
    assert_eq!(
        viewer.canvas.scroll_position(),
        zoomed,
        "reopened viewer must ignore old drag packets without a fresh press"
    );
    let close = viewer.controls.last().unwrap().rect();
    sgr(&app, 0, (close.screen_x as u16 + 1, close.screen_y as u16), true);
    app.render();
    assert_mouse_did_not_touch_chat(&ui, &mut rx, ui.timeline.scroll_position());
}
