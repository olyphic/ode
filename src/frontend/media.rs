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
