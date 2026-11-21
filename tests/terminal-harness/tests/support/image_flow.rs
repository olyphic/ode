//! Identical, real PNG pixels for Kitty and cell/block image regression tests.
use std::collections::BTreeMap;
use std::io::Cursor;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media};
use serde_json::json;

pub const THUMBNAIL_ID: &str = "fixture-image-thumbnail";
pub const ORIGINAL_ID: &str = "fixture-image-original";
pub const BODY: &str = "fixture-preview.png";
pub const THUMBNAIL: (u32, u32) = (32, 16);
pub const ORIGINAL: (u32, u32) = (1600, 1200);
pub const RED: [u8; 4] = [240, 40, 20, 255];
pub const BLUE: [u8; 4] = [20, 100, 240, 255];
pub const ORIGINAL_RED: [u8; 4] = [210, 35, 75, 255];
pub const ORIGINAL_BLUE: [u8; 4] = [45, 120, 215, 255];

fn png((width, height): (u32, u32)) -> Result<Vec<u8>> {
    let palette = if (width, height) == ORIGINAL {
        (ORIGINAL_RED, ORIGINAL_BLUE)
    } else {
        (RED, BLUE)
    };
    let pixels = image::RgbaImage::from_fn(width, height, |_, y| {
        image::Rgba(if y < height / 2 { palette.0 } else { palette.1 })
    });
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut output, image::ImageFormat::Png)?;
    Ok(output.into_inner())
}

pub fn options() -> Result<MatrixOptions> {
    let thumbnail = png(THUMBNAIL)?;
    let original = png(ORIGINAL)?;
    Ok(MatrixOptions {
        extra_messages: vec![json!({
            "msgtype":"m.image", "body":BODY,
            "url":format!("mxc://example.invalid/{ORIGINAL_ID}"),
            "info": {
                "mimetype":"image/png", "w":ORIGINAL.0,"h":ORIGINAL.1,"size":original.len(),
                "thumbnail_url":format!("mxc://example.invalid/{THUMBNAIL_ID}"),
                "thumbnail_info":{"mimetype":"image/png","w":THUMBNAIL.0,"h":THUMBNAIL.1,"size":thumbnail.len()}
            }
        })],
        media: BTreeMap::from([
            (THUMBNAIL_ID.into(), Media { content_type: "image/png".into(), bytes: thumbnail }),
            (ORIGINAL_ID.into(), Media { content_type: "image/png".into(), bytes: original }),
        ]),
        ..Default::default()
    })
}

pub fn start(corrupt_first: bool) -> Result<MatrixFixture> {
    let server = MatrixFixture::start(options()?)?;
    if corrupt_first {
        server.corrupt_next_media(THUMBNAIL_ID, b"not a PNG: one-shot corrupt fixture".to_vec())?;
    }
    Ok(server)
}

pub fn counts(server: &MatrixFixture) -> (Vec<bool>, Vec<bool>) {
    let snapshot = server.snapshot();
    (
        snapshot.media_requests[THUMBNAIL_ID].clone(),
        snapshot.media_requests[ORIGINAL_ID].clone(),
    )
}
