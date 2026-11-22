//! Image requests and responses through the actual chat widgets and native renderer.
use std::io::Cursor;
use std::sync::Arc;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use matrix_sdk::ruma::events::room::MediaSource;
use opentui::native::{Capture, ImageProtocol};
use opentui::testing::TestApp;

use super::*;

fn descriptor(name: &str) -> media::ImageAttachment {
    media::ImageAttachment {
        source: MediaSource::Plain(format!("mxc://example.org/{name}").try_into().unwrap()),
        width: Some(16),
        height: Some(16),
        mime: Some("image/png".into()),
        size: Some(100),
    }
}

fn png() -> Arc<Vec<u8>> {
    let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba([240, 40, 20, 255])));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    Arc::new(bytes.into_inner())
}

fn setup() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(100, 50, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: "!pictures:example.org".into(),
                name: "Pictures".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    while rx.try_recv().is_ok() {}
    app.render();
    (app, ui, rx)
}

fn show(ui: &ClientUi, app: &App, image: media::ImageAttachment) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = vec![MessageItem {
        id: Some("$picture".into()),
        sender: "Alice".into(),
        sender_id: "@alice:example.org".into(),
        body: "A picture from Alice".into(),
        image: Some(image),
        has_attachment: true,
        ..Default::default()
    }];
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}

fn loads(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
) -> Vec<(String, String, media::ImageAttachment)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::LoadImage { target: ImageTarget { room, event, .. }, image } => {
                    Some((room, event, image))
                },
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
fn automatic_image_request_is_deduplicated_and_success_really_paints_in_chat() {
    let (app, ui, mut rx) = setup();
    let image = descriptor("photo");
    show(&ui, &app, image.clone());
    let requests = loads(&mut rx);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        (&requests[0].0, &requests[0].1),
        (&"!pictures:example.org".to_owned(), &"$picture".to_owned())
    );
    assert_eq!(requests[0].2, image);
    assert!(app.render().text().contains("Loading image…"));
    ui.render_timeline(&app);
    assert!(loads(&mut rx).is_empty());
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: "!pictures:example.org".into(),
            event: "$picture".into(),
            item: None,
        },
        image,
        result: Ok(png()),
    });
    let key = ImageTarget::new("!pictures:example.org", "$picture");
    let widget = match &ui.previews.borrow().get(&key).unwrap().state {
        PreviewState::Ready(widget) => widget.clone(),
        _ => panic!("successful image did not become ready"),
    };
    widget.protocol(ImageProtocol::Blocks);
    let frame = app.render();
    assert!(frame.text().contains("A picture from Alice"));
    assert!(!frame.text().contains("Loading image…"));
    assert!(
        frame
            .cells
            .iter()
            .any(|cell| cell.fg.r > 200 && cell.fg.g < 70 && cell.fg.b < 70)
    );
    ui.render_timeline(&app);
    assert!(loads(&mut rx).is_empty());
}

#[test]
fn edited_attachment_reloads_and_an_old_response_cannot_replace_the_new_preview() {
    let (app, ui, mut rx) = setup();
    let old = descriptor("old-photo");
    let edited = descriptor("edited-photo");
    show(&ui, &app, old.clone());
    assert_eq!(loads(&mut rx).len(), 1);
    show(&ui, &app, edited.clone());
    let requests = loads(&mut rx);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].2, edited);
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: "!pictures:example.org".into(),
            event: "$picture".into(),
            item: None,
        },
        image: old,
        result: Ok(png()),
    });
    let key = ImageTarget::new("!pictures:example.org", "$picture");
    assert!(matches!(ui.previews.borrow().get(&key).unwrap().state, PreviewState::Loading));
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: "!pictures:example.org".into(),
            event: "$picture".into(),
            item: None,
        },
        image: edited.clone(),
        result: Ok(png()),
    });
    assert!(matches!(ui.previews.borrow().get(&key).unwrap().state, PreviewState::Ready(_)));
    assert_eq!(ui.previews.borrow().get(&key).unwrap().image, edited);
}

#[test]
fn failed_image_keeps_its_caption_and_native_retry_requests_it_again() {
    let (app, ui, mut rx) = setup();
    let image = descriptor("retry-photo");
    show(&ui, &app, image.clone());
    assert_eq!(loads(&mut rx).len(), 1);
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: "!pictures:example.org".into(),
            event: "$picture".into(),
            item: None,
        },
        image: image.clone(),
        result: Err("Private server diagnostic".into()),
    });
    let frame = app.render();
    assert!(frame.text().contains("A picture from Alice"));
    assert!(frame.text().contains("Image preview unavailable"));
    assert!(!frame.text().contains("Private server diagnostic"));
    let (x, y) = find(&frame, "Retry image");
    app.click(x, y);
    let requests = loads(&mut rx);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].2, image);
    assert!(app.render().text().contains("Loading image…"));
}

#[test]
fn image_cache_retains_loaded_picture_across_room_changes_without_painting_it_in_another_room() {
    let (app, ui, mut rx) = setup();
    let image = descriptor("cached-photo");
    show(&ui, &app, image.clone());
    assert_eq!(loads(&mut rx).len(), 1);
    ui.select_view(&app, ViewKey { room: "!another:example.org".into(), thread: None });
    ui.receive(&app, BackendEvent::ImageLoaded {
        target: ImageTarget {
            room: "!pictures:example.org".into(),
            event: "$picture".into(),
            item: None,
        },
        image: image.clone(),
        result: Ok(png()),
    });
    assert!(!app.render().text().contains("A picture from Alice"));
    ui.select_view(&app, ViewKey { room: "!pictures:example.org".into(), thread: None });
    show(&ui, &app, image);
    assert!(loads(&mut rx).is_empty());
    assert!(app.render().text().contains("A picture from Alice"));
    assert!(matches!(
        ui.previews
            .borrow()
            .get(&ImageTarget::new("!pictures:example.org", "$picture"))
            .unwrap()
            .state,
        PreviewState::Ready(_)
    ));
}
