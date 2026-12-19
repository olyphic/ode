//! Gallery items share event actions, but never share a preview or original-image request slot.
use std::io::Cursor;
use std::sync::Arc;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use matrix_sdk::ruma::events::room::MediaSource;
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!gallery:example.org";
const EVENT: &str = "$album";
fn descriptor(name: &str) -> media::ImageAttachment {
    media::ImageAttachment {
        source: MediaSource::Plain(format!("mxc://example.org/{name}").try_into().unwrap()),
        width: Some(16),
        height: Some(16),
        mime: Some("image/png".into()),
        size: Some(100),
    }
}
fn item(index: usize, name: &str) -> GalleryItem {
    GalleryItem {
        metadata: None,
        index,
        label: format!("[Image: {name}]"),
        image: Some(descriptor(name)),
        full_image: Some(descriptor(name)),
        audio: None,
        video: None,
        export: None,
    }
}
fn target(index: usize) -> ImageTarget {
    ImageTarget {
        room: ROOM.into(),
        event: EVENT.into(),
        item: Some(index),
    }
}
fn png(color: [u8; 4]) -> Arc<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba(color)))
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    Arc::new(out.into_inner())
}
fn setup(count: usize) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(100, 50, appearance::options());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Gallery".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = vec![MessageItem {
        id: Some(EVENT.into()),
        body: format!("[Gallery: {count} items]"),
        gallery: (0..count).map(|i| item(i, &format!("photo-{i}.png"))).collect(),
        ..Default::default()
    }];
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.composer.set_text("keep gallery draft");
    app.render();
    (app, ui, rx)
}
fn loads(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
) -> Vec<(ImageTarget, media::ImageAttachment)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::LoadImage { target, image } => Some((target, image)),
                Intent::Send { .. } => panic!("gallery must not send"),
                _ => None,
            }
        })
        .collect()
}
#[test]
fn reversed_item_completions_keep_two_distinct_previews_and_keyboard_selects_second_original() {
    let (app, ui, mut rx) = setup(2);
    assert_eq!(loads(&mut rx).iter().map(|(t, _)| t.item).collect::<Vec<_>>(), [Some(0), Some(1)]);
    for (i, color) in [(1, [20, 100, 240, 255]), (0, [240, 40, 20, 255])] {
        ui.receive(&app, BackendEvent::ImageLoaded {
            target: target(i),
            image: descriptor(&format!("photo-{i}.png")),
            result: Ok(png(color)),
        });
    }
    app.render();
    let previews = ui.previews.borrow();
    let PreviewState::Ready(first) = &previews[&target(0)].state else {
        panic!()
    };
    let PreviewState::Ready(second) = &previews[&target(1)].state else {
        panic!()
    };
    assert_ne!(first.id(), second.id());
    drop(previews);
    ui.open_message_image(&app, ROOM, EVENT);
    assert!(app.render().text().contains("Gallery images"));
    assert_eq!(ui.inline_image_opacity(), 0.0);
    app.press("down");
    app.press("enter");
    let request = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            match intent {
                Intent::LoadFullImage { target, image } => Some((target, image)),
                _ => None,
            }
        })
        .unwrap();
    assert_eq!(request, (target(1), descriptor("photo-1.png")));
    assert!(ui.model.borrow().dialog == Some(Dialog::Image));
    ui.close_dialog(&app);
    assert_eq!(ui.composer.text(), "keep gallery draft");
    assert_eq!(ui.model.borrow().snapshot.messages[0].id.as_deref(), Some(EVENT));
    assert!(
        message_interaction::actions(&ui.model.borrow().snapshot.messages[0])
            .contains(&message_interaction::Action::ViewImage)
    );
}
#[test]
fn reorder_edit_and_redaction_reject_stale_previews_and_close_the_stale_viewer() {
    let (app, ui, mut rx) = setup(2);
    loads(&mut rx);
    ui.open_target_image(&app, &target(0));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].gallery[0] = item(0, "replacement.png");
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.model.borrow().dialog.is_none());
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: target(0),
        image: descriptor("photo-0.png"),
        result: Ok(png([240, 40, 20, 255])),
    });
    assert!(matches!(ui.previews.borrow()[&target(0)].state, PreviewState::Loading));
    assert_eq!(ui.previews.borrow()[&target(0)].image, descriptor("replacement.png"));
    ui.open_message_image(&app, ROOM, EVENT);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[0].gallery.clear();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(!ui.previews.borrow().contains_key(&target(0)));
    assert!(!ui.previews.borrow().contains_key(&target(1)));
    assert_eq!(ui.composer.text(), "keep gallery draft");
}
#[test]
fn large_gallery_bounds_inline_requests_and_widgets_but_keeps_all_keyboard_choices() {
    let (app, ui, mut rx) = setup(1000);
    assert_eq!(loads(&mut rx).len(), 4);
    let frame = app.render().text();
    assert!(frame.contains("View all 1000 images"));
    assert!(!frame.contains("[Image: photo-4.png]"));
    ui.open_message_image(&app, ROOM, EVENT);
    assert_eq!(ui.model.borrow().gallery_choices.len(), 1000);
    assert!(ui.modal.rect().width <= 50.0);
}
