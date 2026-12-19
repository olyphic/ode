//! Authenticated Matrix image loading and bounded thumbnail work, independent of terminal rendering.
//!
//! The SDK owns authenticated MXC fetching, encrypted-file hash checking, and decryption.
//! Its public media API buffers the response, so metadata is checked before fetching and
//! actual bytes immediately afterwards; this is not a hard streaming/network allocation cap.
//! Decoding and resizing happen on a blocking worker, never on the terminal event loop.
use std::collections::VecDeque;
use std::fmt;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::ruma::OwnedMxcUri;
use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::room::{ImageInfo, MediaSource, ThumbnailInfo};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};

use super::image_cache;
use super::model::{BackendEvent, GalleryItem, ImageTarget, MediaKind, MediaMetadata};
use super::publish::{Publisher, deliver};
use crate::message::MessageEvent;

pub const MAX_DOWNLOAD_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_CACHE_ITEMS: usize = 24;
pub const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODE_ALLOCATION: u64 = 64 * 1024 * 1024;
const PREVIEW_WIDTH: u32 = 960;
const PREVIEW_HEIGHT: u32 = 720;
const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
const MAX_FULL_BYTES: usize = 32 * 1024 * 1024;
const MAX_PENDING: usize = 64;
const MAX_AVATAR_PENDING: usize = 128;
const PARALLEL_LOADS: usize = 2;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);
const AVATAR_SIZE: u32 = 64;
const MAX_AVATAR_DOWNLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_AVATAR_BYTES: usize = 64 * 1024;
const MAX_AVATAR_CACHE_ITEMS: usize = 128;
const MAX_AVATAR_CACHE_BYTES: usize = 2 * 1024 * 1024;

/// The media source and event metadata needed to request an image or encrypted thumbnail.
#[derive(Clone)]
pub struct ImageAttachment {
    pub source: MediaSource,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub mime: Option<String>,
    pub size: Option<u64>,
}

impl fmt::Debug for ImageAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageAttachment")
            .field("source", &"[Matrix media source]")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("mime", &self.mime)
            .field("size", &self.size)
            .finish()
    }
}

// Ruma's MediaSource deliberately has no PartialEq. Compare its complete wire representation,
// including encrypted-file hashes/keys, so edited media cannot reuse a stale source's preview.
impl PartialEq for ImageAttachment {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width &&
            self.height == other.height &&
            self.mime == other.mime &&
            self.size == other.size &&
            match (&self.source, &other.source) {
                (MediaSource::Plain(a), MediaSource::Plain(b)) => a == b,
                (MediaSource::Encrypted(a), MediaSource::Encrypted(b)) => {
                    match (serde_json::to_value(a), serde_json::to_value(b)) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => false,
                    }
                },
                _ => false,
            }
    }
}
impl Eq for ImageAttachment {}

fn metadata(source: MediaSource, info: Option<&ImageInfo>) -> ImageAttachment {
    let thumbnail = info.and_then(|info| info.thumbnail_source.as_ref());
    let thumb_info = info.and_then(|info| info.thumbnail_info.as_deref());
    if let Some(source) = thumbnail {
        return thumbnail_metadata(source.clone(), thumb_info, info);
    }
    original_metadata(source, info)
}

fn original_metadata(source: MediaSource, info: Option<&ImageInfo>) -> ImageAttachment {
    ImageAttachment {
        source,
        width: info
            .and_then(|info| info.width)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        height: info
            .and_then(|info| info.height)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        mime: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| info.size).map(u64::from),
    }
}

fn thumbnail_metadata(
    source: MediaSource,
    thumbnail: Option<&ThumbnailInfo>,
    original: Option<&ImageInfo>,
) -> ImageAttachment {
    ImageAttachment {
        source,
        width: thumbnail
            .and_then(|info| info.width)
            .or_else(|| original.and_then(|info| info.width))
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        height: thumbnail
            .and_then(|info| info.height)
            .or_else(|| original.and_then(|info| info.height))
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        mime: thumbnail
            .and_then(|info| info.mimetype.clone())
            .or_else(|| original.and_then(|info| info.mimetype.clone())),
        // An original's size is not the thumbnail's size. Unknown thumbnail size is checked after fetch.
        size: thumbnail.and_then(|info| info.size).map(u64::from),
    }
}

/// Bounded technical facts and filenames, never terminal controls or raw payloads.
pub(super) fn bounded_metadata(value: &str) -> String {
    let mut result = String::new();
    for ch in value.chars().filter(|ch| !ch.is_control()) {
        if result.len() + ch.len_utf8() > 128 {
            break;
        }
        result.push(ch);
    }
    result
}

fn mime(value: Option<&str>) -> Option<String> {
    value.map(bounded_metadata).filter(|value| !value.is_empty())
}

fn image_facts(info: Option<&ImageInfo>) -> MediaMetadata {
    MediaMetadata {
        kind: MediaKind::Image,
        mime: mime(info.and_then(|info| info.mimetype.as_deref())),
        size_bytes: info.and_then(|info| info.size).map(u64::from),
        width: info.and_then(|info| info.width).map(u64::from),
        height: info.and_then(|info| info.height).map(u64::from),
        duration_ms: None,
    }
}

fn duration_ms(value: Option<Duration>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value.as_millis()).ok())
}

fn video_facts(info: Option<&matrix_sdk::ruma::events::room::message::VideoInfo>) -> MediaMetadata {
    MediaMetadata {
        kind: MediaKind::Video,
        mime: mime(info.and_then(|info| info.mimetype.as_deref())),
        size_bytes: info.and_then(|info| info.size).map(u64::from),
        width: info.and_then(|info| info.width).map(u64::from),
        height: info.and_then(|info| info.height).map(u64::from),
        duration_ms: duration_ms(info.and_then(|info| info.duration)),
    }
}

fn audio_facts(info: Option<&matrix_sdk::ruma::events::room::message::AudioInfo>) -> MediaMetadata {
    MediaMetadata {
        kind: MediaKind::Audio,
        mime: mime(info.and_then(|info| info.mimetype.as_deref())),
        size_bytes: info.and_then(|info| info.size).map(u64::from),
        duration_ms: duration_ms(info.and_then(|info| info.duration)),
        ..MediaMetadata::default()
    }
}

fn file_facts(info: Option<&matrix_sdk::ruma::events::room::message::FileInfo>) -> MediaMetadata {
    MediaMetadata {
        kind: MediaKind::File,
        mime: mime(info.and_then(|info| info.mimetype.as_deref())),
        size_bytes: info.and_then(|info| info.size).map(u64::from),
        ..MediaMetadata::default()
    }
}

pub(super) fn facts(event: &MessageEvent) -> Option<MediaMetadata> {
    if let MessageEvent::Sticker(sticker) = event {
        return Some(image_facts(Some(&sticker.content.info)));
    }
    match event.msgtype()? {
        MessageType::Image(content) => Some(image_facts(content.info.as_deref())),
        MessageType::Video(content) => Some(video_facts(content.info.as_deref())),
        MessageType::Audio(content) => Some(audio_facts(content.info.as_deref())),
        MessageType::File(content) => Some(file_facts(content.info.as_deref())),
        _ => None,
    }
}

/// Project every ordered item under its real parent event. S7 owns non-image actions.
pub fn gallery(event: &MessageEvent) -> Vec<GalleryItem> {
    use matrix_sdk::ruma::events::room::message::GalleryItemType;
    let Some(MessageType::Gallery(gallery)) = event.msgtype() else {
        return Vec::new();
    };
    gallery
        .itemtypes
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let (label, image, full_image, facts) = match item {
                GalleryItemType::Image(image) => {
                    (
                        format!("[Image: {}]", bounded_metadata(image.filename())),
                        Some(metadata(image.source.clone(), image.info.as_deref())),
                        Some(original_metadata(image.source.clone(), image.info.as_deref())),
                        Some(image_facts(image.info.as_deref())),
                    )
                },
                GalleryItemType::Video(video) => {
                    (
                        format!("[Video: {}]", bounded_metadata(video.filename())),
                        None,
                        None,
                        Some(video_facts(video.info.as_deref())),
                    )
                },
                GalleryItemType::File(file) => {
                    (
                        format!("[File: {}]", bounded_metadata(file.filename())),
                        None,
                        None,
                        Some(file_facts(file.info.as_deref())),
                    )
                },
                GalleryItemType::Audio(audio) => {
                    (
                        format!("[Audio: {}]", bounded_metadata(audio.filename())),
                        None,
                        None,
                        Some(audio_facts(audio.info.as_deref())),
                    )
                },
                item => {
                    (
                        format!(
                            "[Unsupported gallery item: {}]",
                            bounded_metadata(item.itemtype())
                        ),
                        None,
                        None,
                        None,
                    )
                },
            };
            GalleryItem {
                metadata: facts,
                index,
                label,
                image,
                full_image,
                audio: super::audio::current(event, Some(index)),
                video: match item {
                    GalleryItemType::Video(content) => Some(super::video::from_content(content)),
                    _ => None,
                },
                export: super::attachments::current(event, Some(index)),
            }
        })
        .collect()
}

/// Resolve only the current requested descriptor, without allocating an entire gallery.
pub(super) fn current_image(
    event: &MessageEvent,
    item: Option<usize>,
    full: bool,
) -> Option<ImageAttachment> {
    if let Some(index) = item {
        use matrix_sdk::ruma::events::room::message::GalleryItemType;
        let MessageType::Gallery(gallery) = event.msgtype()? else {
            return None;
        };
        let GalleryItemType::Image(image) = gallery.itemtypes.get(index)? else {
            return None;
        };
        return Some(if full {
            original_metadata(image.source.clone(), image.info.as_deref())
        } else {
            metadata(image.source.clone(), image.info.as_deref())
        });
    }
    if full {
        original_attachment(event)
    } else {
        attachment(event).or_else(|| super::video::attachment(event)?.thumbnail)
    }
}

/// Extract image/sticker media from the latest message content, including encrypted sources.
pub fn attachment(event: &MessageEvent) -> Option<ImageAttachment> {
    if let MessageEvent::Sticker(sticker) = event {
        return Some(metadata(sticker.content.source.clone().into(), Some(&sticker.content.info)));
    }
    let MessageType::Image(content) = event.msgtype()? else {
        return None;
    };
    Some(metadata(content.source.clone(), content.info.as_deref()))
}

/// Extract the original image/sticker source, even when the event supplies a thumbnail.
pub fn original_attachment(event: &MessageEvent) -> Option<ImageAttachment> {
    if let MessageEvent::Sticker(sticker) = event {
        return Some(original_metadata(
            sticker.content.source.clone().into(),
            Some(&sticker.content.info),
        ));
    }
    let MessageType::Image(content) = event.msgtype()? else {
        return None;
    };
    Some(original_metadata(content.source.clone(), content.info.as_deref()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadKind {
    Preview,
    Full,
    Avatar,
}

fn avatar_attachment(uri: &str) -> Result<ImageAttachment, String> {
    let source: OwnedMxcUri = uri.into();
    if uri.len() > 2048 || !source.is_valid() {
        return Err("Invalid Matrix avatar URI.".into());
    }
    Ok(ImageAttachment {
        source: MediaSource::Plain(source),
        width: Some(AVATAR_SIZE),
        height: Some(AVATAR_SIZE),
        mime: None,
        size: None,
    })
}

/// Fit pixel aspect ratio into terminal cells, approximating a cell as twice as high as wide.
pub fn dimensions(image: &ImageAttachment, max_width: u16, max_height: u16) -> (u16, u16) {
    if max_width == 0 || max_height == 0 {
        return (0, 0);
    }
    let (Some(width), Some(height)) =
        (image.width.filter(|n| *n > 0), image.height.filter(|n| *n > 0))
    else {
        return (max_width, max_height);
    };
    let (width, height) = (u64::from(width), u64::from(height));
    let rows = (u64::from(max_width) * height).div_ceil(width * 2).max(1);
    if rows <= u64::from(max_height) {
        (max_width, rows as u16)
    } else {
        let columns = (u64::from(max_height) * width * 2)
            .div_ceil(height)
            .clamp(1, u64::from(max_width));
        (columns as u16, max_height)
    }
}

fn geometry(width: u32, height: u32) -> Result<(), String> {
    if width == 0 ||
        height == 0 ||
        width > MAX_DIMENSION ||
        height > MAX_DIMENSION ||
        u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err("Image is too large to preview. Download it to view the original.".into());
    }
    Ok(())
}

fn check_metadata(image: &ImageAttachment) -> Result<(), String> {
    if image.size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES as u64) {
        return Err("Image is too large to preview. Download it to view the original.".into());
    }
    if image.width.is_some_and(|n| n > MAX_DIMENSION) ||
        image.height.is_some_and(|n| n > MAX_DIMENSION)
    {
        return Err("Image dimensions are too large to preview.".into());
    }
    if let (Some(width), Some(height)) = (image.width, image.height) {
        geometry(width, height)?;
    }
    Ok(())
}

fn encoded_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Could not read this image.".to_owned())?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)
    ) {
        return Err(
            "This image format cannot be previewed. Download the attachment to view it.".into()
        );
    }
    reader.into_dimensions().map_err(|_| "Could not read this image.".into())
}

/// Validate, orient, resize, and normalize to a small static PNG off the UI thread.
pub(crate) fn thumbnail(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    normalize(bytes, LoadKind::Preview)
}

fn full_image(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    normalize(bytes, LoadKind::Full)
}

fn normalize(bytes: Vec<u8>, kind: LoadKind) -> Result<Vec<u8>, String> {
    let download_limit = if kind == LoadKind::Avatar {
        MAX_AVATAR_DOWNLOAD_BYTES
    } else {
        MAX_DOWNLOAD_BYTES
    };
    if bytes.is_empty() || bytes.len() > download_limit {
        return Err("Image is empty or too large to preview.".into());
    }
    let (width, height) = encoded_dimensions(&bytes)?;
    geometry(width, height)?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Could not read this image.".to_owned())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOCATION);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| "Could not decode this image.".to_owned())?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|_| "Could not decode this image.".to_owned())?;
    image.apply_orientation(orientation);
    let image = if kind == LoadKind::Avatar {
        // Center crop in pixels, then encode real alpha so terminal image renderers retain the
        // circle independently of the selected row/background color.
        let mut avatar = image
            .resize_to_fill(AVATAR_SIZE, AVATAR_SIZE, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        let center = f64::from(AVATAR_SIZE) / 2.0;
        for (x, y, pixel) in avatar.enumerate_pixels_mut() {
            let distance = ((f64::from(x) + 0.5 - center).powi(2) +
                (f64::from(y) + 0.5 - center).powi(2))
            .sqrt();
            let coverage = (center - distance + 0.5).clamp(0.0, 1.0);
            pixel.0[3] = (f64::from(pixel.0[3]) * coverage).round() as u8;
        }
        DynamicImage::ImageRgba8(avatar)
    } else if kind == LoadKind::Preview &&
        (image.width() > PREVIEW_WIDTH || image.height() > PREVIEW_HEIGHT)
    {
        image.thumbnail(PREVIEW_WIDTH, PREVIEW_HEIGHT)
    } else {
        image
    };
    let limit = match kind {
        LoadKind::Preview => MAX_PREVIEW_BYTES,
        LoadKind::Full => MAX_FULL_BYTES,
        LoadKind::Avatar => MAX_AVATAR_BYTES,
    };
    let mut png = BoundedOutput { cursor: Cursor::new(Vec::new()), limit };
    image
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| "Could not prepare this image for preview.".to_owned())?;
    Ok(png.cursor.into_inner())
}

// Bound encoding while it writes, rather than allocating an oversized PNG and rejecting it later.
struct BoundedOutput {
    cursor: Cursor<Vec<u8>>,
    limit: usize,
}
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.cursor.position().saturating_add(bytes.len() as u64) > self.limit as u64 {
            return Err(std::io::Error::other("image output limit"));
        }
        self.cursor.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for BoundedOutput {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let previous = self.cursor.position();
        let position = self.cursor.seek(position)?;
        if position > self.limit as u64 {
            self.cursor.set_position(previous);
            return Err(std::io::Error::other("image output limit"));
        }
        Ok(position)
    }
}

/// Validate normalized preview bytes before a renderer uploads them to its native decoder.
pub(crate) fn validate_preview(bytes: &[u8], width: u16, height: u16) -> Result<(), String> {
    if width == 0 || height == 0 || bytes.len() > MAX_PREVIEW_BYTES {
        return Err("Image preview exceeds the display limit.".into());
    }
    let (pixel_width, pixel_height) = encoded_dimensions(bytes)?;
    if pixel_width > PREVIEW_WIDTH ||
        pixel_height > PREVIEW_HEIGHT ||
        pixel_width == 0 ||
        pixel_height == 0
    {
        return Err("Image preview exceeds the display limit.".into());
    }
    Ok(())
}

/// Validate normalized full-resolution bytes before a renderer uploads them to its native decoder.
pub(crate) fn validate_full_picture(bytes: &[u8], width: u16, height: u16) -> Result<(), String> {
    if width == 0 || height == 0 || bytes.len() > MAX_FULL_BYTES {
        return Err("Image preview exceeds the display limit.".into());
    }
    let (pixel_width, pixel_height) = encoded_dimensions(bytes)?;
    geometry(pixel_width, pixel_height)?;
    Ok(())
}

/// A cache hit is decoded off-thread as well: valid dimensions alone do not detect corrupt IDAT.
fn validated_cached_png(bytes: Vec<u8>, kind: LoadKind) -> Result<Vec<u8>, String> {
    let limit = match kind {
        LoadKind::Preview => MAX_PREVIEW_BYTES,
        LoadKind::Full => MAX_FULL_BYTES,
        LoadKind::Avatar => MAX_AVATAR_BYTES,
    };
    if bytes.len() > limit || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Invalid cached image".into());
    }
    let (width, height) = encoded_dimensions(&bytes)?;
    geometry(width, height)?;
    if kind == LoadKind::Preview && (width > PREVIEW_WIDTH || height > PREVIEW_HEIGHT) {
        return Err("Invalid cached image".into());
    }
    if kind == LoadKind::Avatar && (width != AVATAR_SIZE || height != AVATAR_SIZE) {
        return Err("Invalid cached avatar".into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes.as_slice()), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOCATION);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| "Invalid cached image".to_owned())?;
    if kind == LoadKind::Avatar {
        let rgba = decoded.to_rgba8();
        if [
            (0, 0),
            (0, AVATAR_SIZE - 1),
            (AVATAR_SIZE - 1, 0),
            (AVATAR_SIZE - 1, AVATAR_SIZE - 1),
        ]
        .into_iter()
        .any(|(x, y)| rgba.get_pixel(x, y).0[3] != 0)
        {
            return Err("Invalid cached avatar".into());
        }
    }
    Ok(bytes)
}

async fn fetch(
    client: Client,
    image: ImageAttachment,
    kind: LoadKind,
) -> Result<Arc<Vec<u8>>, String> {
    check_metadata(&image)?;
    let disk_key = image_cache::key(&client, &image, kind);
    if let Some(request) = &disk_key &&
        let Some(bytes) = image_cache::read(&client, request).await
    {
        match tokio::task::spawn_blocking(move || validated_cached_png(bytes, kind)).await {
            Ok(Ok(bytes)) => return Ok(Arc::new(bytes)),
            _ => image_cache::remove(&client, request).await,
        }
    }
    // Download without the SDK's source cache: invalid/corrupt payloads must never become hits.
    let format = if kind == LoadKind::Avatar {
        MediaFormat::Thumbnail(MediaThumbnailSettings::with_method(
            Method::Crop,
            AVATAR_SIZE.into(),
            AVATAR_SIZE.into(),
        ))
    } else {
        MediaFormat::File
    };
    let bytes = tokio::time::timeout(
        DOWNLOAD_TIMEOUT,
        client
            .media()
            .get_media_content(&MediaRequestParameters { source: image.source, format }, false),
    )
    .await
    .map_err(|_| "Image download timed out. Try again.".to_owned())?
    .map_err(|_| {
        "Could not download or decrypt this image. Try again or download the attachment.".to_owned()
    })?;
    let bytes = tokio::task::spawn_blocking(move || {
        match kind {
            LoadKind::Preview => thumbnail(bytes),
            LoadKind::Full => full_image(bytes),
            LoadKind::Avatar => normalize(bytes, LoadKind::Avatar),
        }
    })
    .await
    .map_err(|_| "Could not prepare this image for preview.".to_owned())??;
    if let Some(request) = &disk_key {
        image_cache::write(&client, request, &bytes).await;
    }
    Ok(Arc::new(bytes))
}

#[derive(Clone)]
struct Request {
    kind: LoadKind,
    room: String,
    event: String,
    item: Option<usize>,
    image: ImageAttachment,
}
impl Request {
    fn same(&self, other: &Self) -> bool {
        self.kind == other.kind &&
            self.room == other.room &&
            self.event == other.event &&
            self.item == other.item &&
            self.image == other.image
    }
}

type Loaded = Result<Arc<Vec<u8>>, String>;
struct Entry {
    request: Request,
    result: Loaded,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    bytes: usize,
}
impl Cache {
    fn get(&mut self, request: &Request) -> Option<Loaded> {
        let index = self.entries.iter().position(|entry| entry.request.same(request))?;
        let entry = self.entries.remove(index)?;
        let result = entry.result.clone();
        self.entries.push_back(entry);
        Some(result)
    }
    fn put(&mut self, request: Request, result: Loaded) {
        // A manual retry must reach the server again after a transient failure.
        if result.is_err() {
            return;
        }
        if let Some(index) = self.entries.iter().position(|entry| entry.request.same(&request)) {
            let old = self.entries.remove(index).unwrap();
            self.bytes -= old.result.as_ref().map_or(0, |bytes| bytes.len());
        }
        let (max_items, max_bytes) = if request.kind == LoadKind::Avatar {
            (MAX_AVATAR_CACHE_ITEMS, MAX_AVATAR_CACHE_BYTES)
        } else {
            (MAX_CACHE_ITEMS, MAX_CACHE_BYTES)
        };
        self.bytes += result.as_ref().map_or(0, |bytes| bytes.len());
        self.entries.push_back(Entry { request, result });
        while self.entries.len() > max_items || self.bytes > max_bytes {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.result.as_ref().map_or(0, |bytes| bytes.len());
            } else {
                break;
            }
        }
    }
}

/// One account's loader. A bounded command queue, two jobs, and a byte/item-bounded LRU prevent
/// a timeline full of images from starting unlimited work. Dropping it cancels queued/network work.
pub struct Service {
    tx: mpsc::Sender<Request>,
    avatar_tx: mpsc::Sender<Request>,
    task: JoinHandle<()>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Service {
    pub fn start(client: Client, proxy: Publisher) -> Self {
        let (tx, mut rx) = mpsc::channel::<Request>(MAX_PENDING);
        let (avatar_tx, mut avatar_rx) = mpsc::channel::<Request>(MAX_AVATAR_PENDING);
        let task = tokio::spawn(async move {
            let mut queue = VecDeque::<Request>::new();
            let mut avatars = VecDeque::<Request>::new();
            let mut running = Vec::<Request>::new();
            let mut jobs = JoinSet::new();
            let mut cache = Cache::default();
            let mut avatar_cache = Cache::default();
            loop {
                while jobs.len() < PARALLEL_LOADS {
                    // Keep one network lane available for actual message images. Avatar requests
                    // have their own bounded mailbox so a large room cannot fill the image queue.
                    let request = queue.pop_front().or_else(|| {
                        if running.iter().any(|request| request.kind == LoadKind::Avatar) {
                            None
                        } else {
                            avatars.pop_front()
                        }
                    });
                    let Some(request) = request else {
                        break;
                    };
                    running.push(request.clone());
                    let client = client.clone();
                    jobs.spawn(async move {
                        let result = std::panic::AssertUnwindSafe(fetch(
                            client,
                            request.image.clone(),
                            request.kind,
                        ))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err("Could not prepare this image for preview.".into())
                        });
                        (request, result)
                    });
                }
                tokio::select! {
                    biased;
                    request = rx.recv(), if queue.len() < MAX_PENDING => {
                        let Some(request) = request else { return };
                        if let Some(result) = cache.get(&request) {
                            if !publish(&proxy, request, result).await { return; }
                        } else if !running.iter().chain(queue.iter()).any(|other| other.same(&request)) {
                            // An explicitly opened image takes priority over background timeline previews.
                            if request.kind == LoadKind::Full {
                                queue.push_front(request);
                            } else {
                                queue.push_back(request);
                            }
                        }
                    },
                    result = jobs.join_next(), if !jobs.is_empty() => {
                        if let Some(Ok((request, result))) = result {
                            running.retain(|other| !other.same(&request));
                            if request.kind == LoadKind::Avatar {
                                avatar_cache.put(request.clone(), result.clone());
                            } else {
                                cache.put(request.clone(), result.clone());
                            }
                            if !publish(&proxy, request, result).await { return; }
                        }
                    },
                    request = avatar_rx.recv(), if avatars.len() < MAX_AVATAR_PENDING => {
                        let Some(request) = request else { return };
                        if let Some(result) = avatar_cache.get(&request) {
                            if !publish(&proxy, request, result).await { return; }
                        } else if !running.iter().chain(avatars.iter()).any(|other| other.same(&request)) {
                            avatars.push_back(request);
                        }
                    },
                }
            }
        });
        Self { tx, avatar_tx, task }
    }

    #[cfg(test)]
    pub(super) fn queued_image_requests(&self) -> usize {
        MAX_PENDING - self.tx.capacity()
    }

    pub fn load_avatar(&self, uri: String) -> Result<(), String> {
        let image = avatar_attachment(&uri)?;
        self.avatar_tx
            .try_send(Request {
                room: String::new(),
                event: uri,
                item: None,
                image,
                kind: LoadKind::Avatar,
            })
            .map_err(|_| "Avatar loading is unavailable.".into())
    }

    pub fn load(&self, target: ImageTarget, image: ImageAttachment) -> Result<(), String> {
        self.enqueue(target, image, LoadKind::Preview)
    }

    pub fn load_full(&self, target: ImageTarget, image: ImageAttachment) -> Result<(), String> {
        self.enqueue(target, image, LoadKind::Full)
    }

    fn enqueue(
        &self,
        target: ImageTarget,
        image: ImageAttachment,
        kind: LoadKind,
    ) -> Result<(), String> {
        self.tx
            .try_send(Request {
                room: target.room,
                event: target.event,
                item: target.item,
                image,
                kind,
            })
            .map_err(|error| {
                match error {
                    mpsc::error::TrySendError::Full(_) => {
                        "Too many image previews are loading. Try again.".into()
                    },
                    mpsc::error::TrySendError::Closed(_) => {
                        "Image preview loading stopped. Reconnect to try again.".into()
                    },
                }
            })
    }
}

async fn publish(proxy: &Publisher, request: Request, result: Loaded) -> bool {
    let event = match request.kind {
        LoadKind::Preview => {
            BackendEvent::ImageLoaded {
                target: ImageTarget {
                    room: request.room,
                    event: request.event,
                    item: request.item,
                },
                image: request.image,
                result,
            }
        },
        LoadKind::Full => {
            BackendEvent::FullImageLoaded {
                target: ImageTarget {
                    room: request.room,
                    event: request.event,
                    item: request.item,
                },
                image: request.image,
                result,
            }
        },
        LoadKind::Avatar => BackendEvent::AvatarLoaded { uri: request.event, result },
    };
    deliver(proxy, event).await
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};
    use opentui::native::ImageProtocol;
    use opentui::testing::TestApp;
    use opentui::widget::Container;

    use super::*;
    use crate::frontend::media::{full_picture, preview};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            width,
            height,
            Rgba([240, 40, 20, 255]),
        ));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }
    fn descriptor(event: usize) -> Request {
        Request {
            kind: LoadKind::Preview,
            room: "!room:example.org".into(),
            event: format!("${event}"),
            item: None,
            image: ImageAttachment {
                source: MediaSource::Plain("mxc://example.org/image".into()),
                width: Some(32),
                height: Some(16),
                mime: Some("image/png".into()),
                size: Some(100),
            },
        }
    }

    #[test]
    fn encrypted_descriptor_equality_is_complete_but_debug_does_not_expose_keys() {
        let source: MediaSource = serde_json::from_value(serde_json::json!({"file": {
            "url":"mxc://example.org/private", "key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","ext":true},
            "iv":"AAAAAAAAAAAAAAAAAAAAAA", "hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}, "v":"v2"
        }})).unwrap();
        let mut a = descriptor(0).image;
        a.source = source;
        assert_eq!(a, a.clone());
        assert!(!format!("{a:?}").contains("AAAAAAAA"));
        let mut b = a.clone();
        b.width = Some(1);
        assert_ne!(a, b);
    }

    #[test]
    fn aspect_ratio_fits_landscape_and_portrait_terminal_cells() {
        let mut image = descriptor(0).image;
        image.width = Some(1600);
        image.height = Some(900);
        assert_eq!(dimensions(&image, 36, 10), (36, 10));
        image.width = Some(600);
        image.height = Some(1200);
        assert_eq!(dimensions(&image, 36, 10), (10, 10));
        assert_eq!(dimensions(&image, 0, 10), (0, 0));
    }

    #[test]
    fn normalization_rejects_malformed_overlarge_and_huge_pixel_canvases() {
        assert!(thumbnail(b"not an image".to_vec()).is_err());
        assert!(thumbnail(vec![0; MAX_DOWNLOAD_BYTES + 1]).is_err());
        assert!(geometry(8192, 8192).is_err());
        assert!(geometry(0, 16).is_err());
        let mut image = descriptor(0).image;
        image.size = Some(MAX_DOWNLOAD_BYTES as u64 + 1);
        assert!(check_metadata(&image).is_err());
    }

    #[test]
    fn normalization_bounds_the_png_that_reaches_the_native_decoder() {
        let bytes = thumbnail(png(2000, 1000)).unwrap();
        let (width, height) = encoded_dimensions(&bytes).unwrap();
        assert_eq!((width, height), (960, 480));
        assert!(bytes.len() <= MAX_PREVIEW_BYTES);
        assert!(preview(&TestApp::new(5, 3), &png(961, 10), 5, 3).is_err());
        assert_eq!(encoded_dimensions(&thumbnail(png(12, 8)).unwrap()).unwrap(), (12, 8));
    }

    #[test]
    fn avatars_center_crop_to_a_bounded_antialiased_transparent_circle() {
        let mut image = RgbaImage::from_pixel(128, 64, Rgba([0, 0, 255, 255]));
        for x in 32..96 {
            for y in 0..64 {
                image.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let bytes = normalize(bytes.into_inner(), LoadKind::Avatar).unwrap();
        assert!(bytes.len() <= MAX_AVATAR_BYTES);
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (64, 64));
        assert_eq!(image.get_pixel(0, 0).0[3], 0);
        assert_eq!(image.get_pixel(32, 32).0, [255, 0, 0, 255]);
        assert!(image.pixels().any(|pixel| (1..255).contains(&pixel.0[3])));
        assert!(validated_cached_png(bytes, LoadKind::Avatar).is_ok());
        assert!(validated_cached_png(png(64, 64), LoadKind::Avatar).is_err());
        assert!(validated_cached_png(png(63, 64), LoadKind::Avatar).is_err());
        assert!(normalize(vec![0; MAX_AVATAR_DOWNLOAD_BYTES + 1], LoadKind::Avatar).is_err());
        for invalid in [
            "https://example.org/a.png",
            "file:///tmp/avatar",
            "mxc://bad",
            "",
        ] {
            assert!(avatar_attachment(invalid).is_err());
        }
        assert!(avatar_attachment("mxc://example.org/avatar").is_ok());
    }

    #[tokio::test]
    async fn avatar_mailbox_is_bounded_and_cannot_fill_the_message_image_mailbox() {
        let client = Client::builder()
            .homeserver_url("http://localhost:1")
            .build()
            .await
            .unwrap();
        let app = TestApp::new(8, 3);
        let service = Service::start(client, app.proxy().into());
        for index in 0..MAX_AVATAR_PENDING {
            service.load_avatar(format!("mxc://example.org/{index}")).unwrap();
        }
        assert!(service.load_avatar("mxc://example.org/overflow".into()).is_err());
        assert!(
            service
                .load(ImageTarget::new("!room:example.org", "$image"), descriptor(0).image)
                .is_ok()
        );
        drop(service);
    }

    #[tokio::test]
    async fn avatars_authenticate_deduplicate_leave_an_image_lane_and_reopen_offline() {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::RequestConfig;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::{SessionMeta, SessionTokens};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = requests.clone();
        let gate = Arc::new(tokio::sync::Notify::new());
        let blocked_avatar = gate.clone();
        let avatar_bytes = Arc::new(png(128, 64));
        let picture_bytes = Arc::new(png(16, 8));
        let server = tokio::spawn(async move {
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { return };
                        let captured = captured.clone();
                        let gate = blocked_avatar.clone();
                        let avatar = avatar_bytes.clone();
                        let picture = picture_bytes.clone();
                        jobs.spawn(async move {
                            let mut request = Vec::new();
                            let mut chunk = [0; 4096];
                            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                                let size = socket.read(&mut chunk).await.unwrap_or(0);
                                if size == 0 || request.len() > 64 * 1024 { return; }
                                request.extend_from_slice(&chunk[..size]);
                            }
                            let header = String::from_utf8_lossy(&request);
                            let path = header.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("").to_owned();
                            let payload = if path.contains("/media/thumbnail/") {
                                captured.lock().unwrap().push((path, header.to_ascii_lowercase().contains("authorization: bearer avatar-token")));
                                gate.notified().await;
                                avatar.as_ref().clone()
                            } else if path.contains("/media/download/") {
                                captured.lock().unwrap().push((path, header.to_ascii_lowercase().contains("authorization: bearer avatar-token")));
                                picture.as_ref().clone()
                            } else { b"{}".to_vec() };
                            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len());
                            let _ = socket.write_all(reply.as_bytes()).await;
                            let _ = socket.write_all(&payload).await;
                        });
                    },
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                }
            }
        });
        let build_client = || {
            Client::builder()
                .homeserver_url(&url)
                .server_versions([MatrixVersion::V1_11])
                .request_config(RequestConfig::new().retry_limit(0))
                .sqlite_store_with_cache_path(
                    directory.path().join("state"),
                    directory.path().join("cache"),
                    None,
                )
                .build()
        };
        let session = MatrixSession {
            meta: SessionMeta {
                user_id: "@reader:example.org".try_into().unwrap(),
                device_id: "AVATAR".into(),
            },
            tokens: SessionTokens {
                access_token: "avatar-token".into(),
                refresh_token: None,
            },
        };
        let client = build_client().await.unwrap();
        client.restore_session(session.clone()).await.unwrap();
        let app = TestApp::new(10, 3);
        let avatars = Arc::new(std::sync::Mutex::new(Vec::new()));
        let images = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_avatars = avatars.clone();
        let observed_images = images.clone();
        app.on_message(move |_, event: &BackendEvent| {
            match event {
                BackendEvent::AvatarLoaded { uri, result } => {
                    observed_avatars.lock().unwrap().push((uri.clone(), result.clone()))
                },
                BackendEvent::ImageLoaded { result, .. } => {
                    observed_images.lock().unwrap().push(result.clone())
                },
                _ => {},
            }
        });
        let service = Service::start(client.clone(), app.proxy().into());
        let uri = "mxc://example.org/reader-avatar";
        service.load_avatar(uri.into()).unwrap();
        service.load_avatar(uri.into()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while requests.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let mut image = descriptor(0).image;
        image.width = Some(16);
        image.height = Some(8);
        image.size = None;
        service
            .load(ImageTarget::new("!room:example.org", "$image"), image)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                app.advance(Duration::ZERO);
                if !images.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a blocked avatar must leave a lane for message images");
        assert!(images.lock().unwrap()[0].is_ok());
        assert!(avatars.lock().unwrap().is_empty());
        gate.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                app.advance(Duration::ZERO);
                if !avatars.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let normalized = avatars.lock().unwrap()[0].1.as_ref().unwrap().clone();
        assert_eq!(encoded_dimensions(&normalized).unwrap(), (64, 64));
        assert_eq!(avatars.lock().unwrap().len(), 1, "duplicate URI shares one load");
        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert!(requests.iter().all(|(_, authenticated)| *authenticated));
            let path = &requests.iter().find(|(path, _)| path.contains("/thumbnail/")).unwrap().0;
            assert!(path.contains("/_matrix/client/v1/media/thumbnail/example.org/reader-avatar"));
            assert!(
                path.contains("width=64") &&
                    path.contains("height=64") &&
                    path.contains("method=crop")
            );
        }
        drop(service);
        server.abort();
        let _ = server.await;
        client.media_store().close().await.unwrap();
        drop(client);
        let reopened = build_client().await.unwrap();
        reopened.restore_session(session).await.unwrap();
        let cached = tokio::time::timeout(
            Duration::from_secs(3),
            fetch(reopened.clone(), avatar_attachment(uri).unwrap(), LoadKind::Avatar),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(cached, normalized);
        assert_eq!(requests.lock().unwrap().len(), 2, "restart must not fetch the avatar again");
        reopened.media_store().close().await.unwrap();
    }

    #[test]
    fn gallery_preserves_encrypted_item_metadata_and_routes_identical_sources_per_ordinal() {
        use matrix_sdk::ruma::events::room::EncryptedFile;
        use matrix_sdk_crypto::AttachmentEncryptor;
        let mut input = Cursor::new(png(16, 16));
        let mut encryptor = AttachmentEncryptor::new(&mut input);
        std::io::Read::read_to_end(&mut encryptor, &mut Vec::new()).unwrap();
        let encrypted = encryptor.finish();
        let file = EncryptedFile::new(
            "mxc://example.org/private".into(),
            encrypted.encryption_info,
            encrypted.hashes,
        );
        let event=MessageEvent::Original(Box::new(serde_json::from_value(serde_json::json!({
            "type":"m.room.message","room_id":"!room:example.org","event_id":"$album",
            "sender":"@user:example.org","origin_server_ts":1700000000000u64,
            "content":{"msgtype":"dm.filament.gallery","body":"","itemtypes":[
                {"itemtype":"m.image","body":"private.png","file":file,"info":{"w":16,"h":16,"size":100}},
                {"itemtype":"m.image","body":"repeated.png","file":file,"info":{"w":16,"h":16,"size":100}}
            ]}
        })).unwrap()),Default::default());
        let items = gallery(&event);
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0].image.as_ref().unwrap().source, MediaSource::Encrypted(_)));
        assert_eq!(items[0].image, items[1].image);
        let mut first = descriptor(0);
        first.item = Some(0);
        first.image = items[0].image.clone().unwrap();
        let mut second = first.clone();
        second.item = Some(1);
        assert!(!first.same(&second), "identical bytes still require both item callbacks");
        assert!(first.same(&first.clone()));
    }

    #[test]
    fn original_source_bypasses_a_supplied_thumbnail_and_keeps_its_metadata() {
        let event = MessageEvent::Original(Box::new(serde_json::from_value(serde_json::json!({
            "type": "m.room.message", "room_id": "!room:example.org", "event_id": "$image",
            "sender": "@user:example.org", "origin_server_ts": 1700000000000u64,
            "content": {"msgtype": "m.image", "body": "photo.jpg", "url": "mxc://example.org/original",
                "info": {"w": 1600, "h": 1200, "mimetype": "image/jpeg", "size": 34567,
                    "thumbnail_url": "mxc://example.org/thumbnail",
                    "thumbnail_info": {"w": 160, "h": 120, "mimetype": "image/png", "size": 1200}}}
        })).unwrap()), Default::default());
        let preview = attachment(&event).unwrap();
        let original = original_attachment(&event).unwrap();
        assert!(
            matches!(preview.source, MediaSource::Plain(ref uri) if uri.as_str() == "mxc://example.org/thumbnail")
        );
        assert_eq!(
            (preview.width, preview.height, preview.size),
            (Some(160), Some(120), Some(1200))
        );
        assert!(
            matches!(original.source, MediaSource::Plain(ref uri) if uri.as_str() == "mxc://example.org/original")
        );
        assert_eq!(
            (original.width, original.height, original.size),
            (Some(1600), Some(1200), Some(34567))
        );
        assert_eq!(original.mime.as_deref(), Some("image/jpeg"));
    }

    #[test]
    fn full_resolution_picture_preserves_pixels_and_has_a_separate_bounded_cache_key() {
        let bytes = full_image(png(1600, 1200)).unwrap();
        assert_eq!(encoded_dimensions(&bytes).unwrap(), (1600, 1200));
        assert_eq!(encoded_dimensions(&thumbnail(png(1600, 1200)).unwrap()).unwrap(), (960, 720));
        let app = TestApp::new(8, 6);
        assert!(preview(&app, &bytes, 8, 6).is_err());
        let picture = full_picture(&app, &bytes, 8, 6).unwrap().protocol(ImageProtocol::Blocks);
        app.root().add(&picture);
        assert!(app.render().cells.iter().any(|cell| cell.fg.r > 200 && cell.fg.g < 70));
        let preview_request = descriptor(7);
        let mut full_request = preview_request.clone();
        full_request.kind = LoadKind::Full;
        let mut cache = Cache::default();
        cache.put(preview_request.clone(), Ok(Arc::new(vec![1])));
        assert!(cache.get(&full_request).is_none());
        cache.put(full_request.clone(), Ok(Arc::new(vec![2])));
        assert_eq!(cache.get(&preview_request).unwrap().unwrap().as_slice(), &[1]);
        assert_eq!(cache.get(&full_request).unwrap().unwrap().as_slice(), &[2]);
    }

    #[test]
    fn normalized_png_writer_never_allocates_past_its_output_limit() {
        let mut output = BoundedOutput { cursor: Cursor::new(Vec::new()), limit: 8 };
        output.write_all(&[1; 8]).unwrap();
        assert!(output.write_all(&[2]).is_err());
        assert!(output.seek(SeekFrom::Start(9)).is_err());
        assert_eq!(output.cursor.get_ref().len(), 8);
        assert_eq!(output.cursor.position(), 8);
    }

    #[test]
    fn cached_png_validation_rejects_bad_payloads_and_wrong_mode_geometry() {
        let preview = thumbnail(png(12, 8)).unwrap();
        assert_eq!(validated_cached_png(preview.clone(), LoadKind::Preview).unwrap(), preview);
        let full = full_image(png(1600, 1200)).unwrap();
        assert!(validated_cached_png(full.clone(), LoadKind::Preview).is_err());
        assert!(validated_cached_png(full, LoadKind::Full).is_ok());
        assert!(validated_cached_png(b"not a PNG".to_vec(), LoadKind::Full).is_err());
        let mut bad = preview;
        bad.truncate(bad.len() / 2);
        assert!(validated_cached_png(bad, LoadKind::Preview).is_err());
        assert!(validated_cached_png(vec![0; MAX_PREVIEW_BYTES + 1], LoadKind::Preview).is_err());
    }

    #[test]
    fn native_picture_really_paints_in_a_headless_block_terminal() {
        let app = TestApp::new(12, 6);
        let bytes = thumbnail(png(12, 12)).unwrap();
        let image = preview(&app, &bytes, 12, 6).unwrap().protocol(ImageProtocol::Blocks);
        app.root().add(&image);
        let frame = app.render();
        assert!(
            frame
                .cells
                .iter()
                .any(|cell| cell.fg.r > 200 && cell.fg.g < 70 && cell.bg.b < 100)
        );
    }

    #[test]
    fn cache_bounds_bytes_and_items_and_keeps_recent_entries() {
        let mut cache = Cache::default();
        for index in 0..40 {
            cache.put(descriptor(index), Ok(Arc::new(vec![0; 2 * 1024 * 1024])));
        }
        assert_eq!(cache.entries.len(), 16);
        assert!(cache.bytes <= MAX_CACHE_BYTES);
        assert!(cache.get(&descriptor(0)).is_none());
        assert!(cache.get(&descriptor(39)).is_some());
        for index in 0..40 {
            cache.put(descriptor(index), Ok(Arc::new(vec![0])));
        }
        assert_eq!(cache.entries.len(), MAX_CACHE_ITEMS);
        cache.put(descriptor(999), Err("failed".into()));
        assert!(cache.get(&descriptor(999)).is_none(), "failed loads must be retryable");
    }

    #[tokio::test]
    async fn sdk_fetch_authenticates_decrypts_and_rejects_a_tampered_encrypted_image() {
        use std::collections::HashMap;
        use std::io::Read;

        use matrix_sdk::SessionMeta;
        use matrix_sdk::authentication::SessionTokens;
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::ruma::events::room::EncryptedFile;
        use matrix_sdk_crypto::AttachmentEncryptor;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let original = png(20, 10);
        let mut input = Cursor::new(original.clone());
        let mut encryptor = AttachmentEncryptor::new(&mut input);
        let mut encrypted = Vec::new();
        encryptor.read_to_end(&mut encrypted).unwrap();
        let encryption = encryptor.finish();
        let encrypted_file = EncryptedFile::new(
            "mxc://example.org/encrypted".into(),
            encryption.encryption_info,
            encryption.hashes,
        );
        let mut corrupt = encrypted.clone();
        corrupt[0] ^= 1;
        let bodies = Arc::new(HashMap::from([
            ("plain", original),
            ("encrypted", encrypted),
            ("corrupt", corrupt),
            ("large", png(1600, 1200)),
        ]));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let captured = requests.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let bodies = bodies.clone();
                let captured = captured.clone();
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut chunk = [0; 4096];
                    while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                        let size = socket.read(&mut chunk).await.unwrap_or(0);
                        if size == 0 || bytes.len() > 64 * 1024 {
                            return;
                        }
                        bytes.extend_from_slice(&chunk[..size]);
                    }
                    let header = String::from_utf8_lossy(&bytes);
                    let path =
                        header.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                    let name =
                        path.split('?').next().unwrap_or(path).rsplit('/').next().unwrap_or("");
                    let payload = if let Some(body) = bodies.get(name) {
                        captured.lock().unwrap().push((
                            path.to_owned(),
                            header
                                .to_ascii_lowercase()
                                .contains("authorization: bearer media-fixture-token"),
                        ));
                        body.clone()
                    } else {
                        b"{}".to_vec()
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.write_all(&payload).await;
                });
            }
        });
        let directory = std::env::temp_dir().join(format!(
            "ode-image-fetch-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let client = Client::builder()
            .homeserver_url(url.clone())
            .server_versions([MatrixVersion::V1_11])
            .sqlite_store_with_cache_path(directory.join("state"), directory.join("cache"), None)
            .build()
            .await
            .unwrap();
        let session = MatrixSession {
            meta: SessionMeta {
                user_id: "@user:example.org".try_into().unwrap(),
                device_id: "MEDIAFIXTURE".into(),
            },
            tokens: SessionTokens {
                access_token: "media-fixture-token".into(),
                refresh_token: None,
            },
        };
        client.restore_session(session.clone()).await.unwrap();
        client
            .media()
            .set_media_retention_policy(Default::default())
            .await
            .unwrap();
        let mut image = descriptor(0).image;
        image.width = Some(20);
        image.height = Some(10);
        image.size = None;
        image.source = MediaSource::Plain("mxc://example.org/plain".into());
        let plain_descriptor = image.clone();
        let plain_key = image_cache::key(&client, &image, LoadKind::Preview).unwrap();
        image_cache::write(&client, &plain_key, b"corrupt cached PNG").await;
        let plain = fetch(client.clone(), image.clone(), LoadKind::Preview).await.unwrap();
        let count_after_repair = requests.lock().unwrap().len();
        let cached = fetch(client.clone(), image.clone(), LoadKind::Preview).await.unwrap();
        assert_eq!(cached, plain);
        assert_eq!(
            requests.lock().unwrap().len(),
            count_after_repair,
            "a validated disk hit must avoid HTTP"
        );
        assert_eq!(encoded_dimensions(&plain).unwrap(), (20, 10));
        image.source = MediaSource::Encrypted(Box::new(encrypted_file.clone()));
        let decrypted = fetch(client.clone(), image.clone(), LoadKind::Preview).await.unwrap();
        assert_eq!(plain.as_ref(), decrypted.as_ref());
        let mut large = image.clone();
        large.source = MediaSource::Plain("mxc://example.org/large".into());
        large.width = Some(1600);
        large.height = Some(1200);
        let full = fetch(client.clone(), large, LoadKind::Full).await.unwrap();
        assert_eq!(encoded_dimensions(&full).unwrap(), (1600, 1200));
        let mut file = encrypted_file;
        file.url = "mxc://example.org/corrupt".into();
        image.source = MediaSource::Encrypted(Box::new(file));
        assert!(fetch(client.clone(), image.clone(), LoadKind::Preview).await.is_err());
        let count = requests.lock().unwrap().len();
        image.size = Some(MAX_DOWNLOAD_BYTES as u64 + 1);
        assert!(fetch(client.clone(), image, LoadKind::Preview).await.is_err());
        {
            let requests = requests.lock().unwrap();
            assert_eq!(
                requests.len(),
                count,
                "oversized metadata must be rejected before download"
            );
            assert_eq!(requests.len(), 4);
            assert!(requests.iter().all(|(path, authenticated)| {
                path.contains("/_matrix/client/v1/media/download/") && *authenticated
            }));
        }
        server.abort();
        let _ = server.await;
        client.media_store().close().await.unwrap();
        drop(client);
        let reopened = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .sqlite_store_with_cache_path(directory.join("state"), directory.join("cache"), None)
            .build()
            .await
            .unwrap();
        reopened.restore_session(session).await.unwrap();
        let offline = tokio::time::timeout(
            Duration::from_secs(2),
            fetch(reopened.clone(), plain_descriptor, LoadKind::Preview),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            offline, plain,
            "reopening SQLite must reuse a validated image without any server"
        );
        assert_eq!(requests.lock().unwrap().len(), count);
        reopened.media_store().close().await.unwrap();
        drop(reopened);
        let _ = std::fs::remove_dir_all(directory);
    }
}
