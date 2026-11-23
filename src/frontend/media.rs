//! Native terminal image construction. Authentication, decoding, and caches belong to the backend.
use opentui::app::App;
use opentui::native::ImageFit;
use opentui::widget::{ImageView, Widget};

pub(crate) use crate::backend::media::{
    ImageAttachment,
    MAX_CACHE_BYTES,
    MAX_CACHE_ITEMS,
    dimensions,
};
use crate::backend::media::{validate_full_picture, validate_preview};

/// The backend has already normalized and bounded these PNG bytes. Terminal capability detection
/// chooses Kitty, Sixel, or blocks for the final native image.
pub fn preview(app: &App, bytes: &[u8], width: u16, height: u16) -> Result<ImageView, String> {
    validate_preview(bytes, width, height)?;
    ImageView::new(app)
        .size(width, height)
        .shrink(0.0)
        .fit(ImageFit::Contain)
        .load(bytes)
        .map_err(|_| "Could not display this image.".into())
}

/// Fit in physical pixels, then fill the cell box. Native Contain rounds a small image to
/// whole rows, stretching circles when a square occupies a fractional number of rows.
pub(super) fn rail_pixels(
    app: &App,
    bytes: &[u8],
    width: u16,
    height: u16,
) -> Result<Vec<u8>, String> {
    validate_preview(bytes, width, height)?;
    let aspect =
        app.session()
            .image_resolution()
            .map_or(2.0, |(cols, rows, pixels_w, pixels_h)| {
                f64::from(pixels_h) * f64::from(cols) / (f64::from(pixels_w) * f64::from(rows))
            });
    let canvas_width = 128;
    let canvas_height = (128.0 * f64::from(height) * aspect / f64::from(width))
        .round()
        .clamp(1.0, 512.0) as u32;
    let source = image::load_from_memory(bytes).map_err(|_| "Could not read rail artwork.")?;
    let fitted = source
        .resize(canvas_width, canvas_height, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let mut canvas = image::RgbaImage::new(canvas_width, canvas_height);
    image::imageops::overlay(
        &mut canvas,
        &fitted,
        i64::from((canvas_width - fitted.width()) / 2),
        i64::from((canvas_height - fitted.height()) / 2),
    );
    let mut png = std::io::Cursor::new(Vec::new());
    canvas
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| "Could not prepare rail artwork.")?;
    Ok(png.into_inner())
}

pub(super) fn rail_preview(
    app: &App,
    bytes: &[u8],
    width: u16,
    height: u16,
) -> Result<ImageView, String> {
    preview(app, &rail_pixels(app, bytes, width, height)?, width, height)
        .map(|picture| picture.fit(ImageFit::Fill))
}

/// Upload bounded normalized original pixels to the terminal image renderer.
pub fn full_picture(app: &App, bytes: &[u8], width: u16, height: u16) -> Result<ImageView, String> {
    validate_full_picture(bytes, width, height)?;
    ImageView::new(app)
        .size(width, height)
        .shrink(0.0)
        .fit(ImageFit::Contain)
        .load(bytes)
        .map_err(|_| "Could not display this image.".into())
}

#[cfg(test)]
mod rail_tests {
    use opentui::testing::TestApp;

    use super::*;

    #[test]
    fn rail_artwork_preserves_circles_at_fractional_cell_heights_and_after_font_changes() {
        let app = TestApp::new(120, 40);
        let source = crate::frontend::demo::space_avatar();
        for (cell_width, cell_height) in [(8, 16), (9, 21), (10, 25), (12, 19)] {
            app.session()
                .set_image_resolution(120, 40, 120 * cell_width, 40 * cell_height)
                .unwrap();
            assert_eq!(
                app.session().clone().image_resolution(),
                Some((120, 40, 120 * cell_width, 40 * cell_height))
            );
            let png = rail_pixels(&app, &source, 4, 3).unwrap();
            let image = image::load_from_memory(&png).unwrap().to_rgba8();
            let mut bounds = (u32::MAX, u32::MAX, 0, 0);
            for (x, y, pixel) in image.enumerate_pixels() {
                if pixel.0[3] > 127 {
                    bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
                }
            }
            let width = f64::from(bounds.2 - bounds.0 + 1) / f64::from(image.width()) *
                f64::from(4 * cell_width);
            let height = f64::from(bounds.3 - bounds.1 + 1) / f64::from(image.height()) *
                f64::from(3 * cell_height);
            assert!(
                (width - height).abs() < 1.0,
                "circle became {width}×{height} pixels at cells {cell_width}×{cell_height}"
            );
        }
        app.session().set_image_resolution(0, 0, 0, 0).unwrap();
        assert_eq!(app.session().image_resolution(), None);
    }
}
