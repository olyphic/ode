//! Local attachment metadata and optional previews; no terminal or Matrix state is needed.
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use crate::backend::media::{MAX_DOWNLOAD_BYTES, thumbnail};

#[derive(Clone, Debug)]
pub(super) struct Inspection {
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub dimensions: Option<(u32, u32)>,
    pub thumbnail: Option<Vec<u8>>,
    pub preview_error: Option<String>,
}

/// Call on the main UI thread: non-windowed macOS applications cannot open a dialog elsewhere.
#[cfg(feature = "desktop")]
pub(super) fn browse(initial: Option<&Path>) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "macos")]
    let _foreground = macos::Foreground::acquire()?;
    let mut dialog = rfd::FileDialog::new().set_title("Choose attachment");
    if let Some(directory) = initial.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    Ok(dialog.pick_file())
}

#[cfg(all(feature = "desktop", target_os = "macos"))]
mod macos {
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSApplication,
        NSApplicationActivationOptions,
        NSApplicationActivationPolicy,
        NSRunningApplication,
        NSWorkspace,
    };

    /// Owns foreground activation for the synchronous picker, including cancellation/unwinding.
    pub(super) struct Foreground {
        app: Retained<NSApplication>,
        original_policy: NSApplicationActivationPolicy,
        previous: Option<Retained<NSRunningApplication>>,
    }

    impl Foreground {
        pub(super) fn acquire() -> Result<Self, String> {
            let main = MainThreadMarker::new()
                .ok_or("Native file browsing must run on the main UI thread.")?;
            let previous = NSWorkspace::sharedWorkspace().frontmostApplication();
            let app = NSApplication::sharedApplication(main);
            let original_policy = app.activationPolicy();
            if original_policy == NSApplicationActivationPolicy::Prohibited &&
                !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory)
            {
                return Err(
                    "Could not activate the file browser. Enter the attachment path instead."
                        .into(),
                );
            }
            let foreground = Self { app, original_policy, previous };
            // AppKit normally finishes launch from NSApplication::run. Our terminal event loop
            // enters only a modal panel loop, so complete that one-time initialization explicitly.
            if !NSRunningApplication::currentApplication().isFinishedLaunching() {
                foreground.app.finishLaunching();
            }
            // An unbundled terminal process cannot ask the terminal to yield activation. The
            // cooperative `activate` API can leave its modal panel hidden behind that terminal.
            #[allow(deprecated)]
            foreground.app.activateIgnoringOtherApps(true);
            Ok(foreground)
        }
    }

    impl Drop for Foreground {
        fn drop(&mut self) {
            self.app.setActivationPolicy(self.original_policy);
            if let Some(previous) = &self.previous {
                previous.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
    }
}

#[cfg(not(feature = "desktop"))]
pub(super) fn browse(_initial: Option<&Path>) -> Result<Option<PathBuf>, String> {
    Err("Native file browsing requires a desktop build. Enter the attachment path instead.".into())
}

/// Opens a regular file and reads only image candidates, with a strict preview byte limit.
/// Preview failures do not prevent uploading an otherwise readable attachment.
pub(super) fn inspect(path: &Path) -> Result<Inspection, String> {
    if path.as_os_str().is_empty() {
        return Err("Choose a file to attach.".into());
    }
    let metadata =
        std::fs::metadata(path).map_err(|_| "Could not find this attachment.".to_owned())?;
    if !metadata.is_file() {
        return Err("Choose a regular file to attach.".into());
    }
    let mut options = File::options();
    options.read(true);
    // Prevent a symlink or file replacement from turning inspection into a blocking FIFO open.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| "Could not open this attachment.".to_owned())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not inspect this attachment.".to_owned())?;
    if !metadata.is_file() {
        return Err("Choose a regular file to attach.".into());
    }
    let mut inspection = Inspection {
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        size: metadata.len(),
        mime: mime_guess::from_path(path).first_or_octet_stream().to_string(),
        dimensions: None,
        thumbnail: None,
        preview_error: None,
    };
    if !inspection.mime.starts_with("image/") {
        return Ok(inspection);
    }
    if inspection.size > MAX_DOWNLOAD_BYTES as u64 {
        inspection.preview_error =
            Some("Image is too large to preview; it can still be attached.".into());
        return Ok(inspection);
    }
    let mut bytes = Vec::new();
    if file.take(MAX_DOWNLOAD_BYTES as u64 + 1).read_to_end(&mut bytes).is_err() {
        inspection.preview_error = Some("Could not read the image preview.".into());
        return Ok(inspection);
    }
    if bytes.len() > MAX_DOWNLOAD_BYTES {
        inspection.preview_error =
            Some("Image is too large to preview; it can still be attached.".into());
        return Ok(inspection);
    }
    inspection.dimensions = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    match thumbnail(bytes) {
        Ok(preview) => inspection.thumbnail = Some(preview),
        Err(_) => {
            inspection.preview_error =
                Some("This image cannot be previewed; it can still be attached.".into())
        },
    }
    Ok(inspection)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "ode-attachment-{}-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&directory).unwrap();
            Self(directory)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn png(path: &Path, width: u32, height: u32) {
        image::RgbaImage::new(width, height).save(path).unwrap();
    }

    #[test]
    fn png_preview_has_original_dimensions_and_a_bounded_normalized_thumbnail() {
        let directory = Directory::new();
        let path = directory.file("photo.png");
        png(&path, 1600, 1200);
        let info = inspect(&path).unwrap();
        assert_eq!(info.name, "photo.png");
        assert_eq!(info.size, std::fs::metadata(&path).unwrap().len());
        assert_eq!(info.mime, "image/png");
        assert_eq!(info.dimensions, Some((1600, 1200)));
        assert!(info.preview_error.is_none());
        let preview = image::load_from_memory(&info.thumbnail.unwrap()).unwrap();
        assert_eq!((preview.width(), preview.height()), (960, 720));
    }

    #[test]
    fn ordinary_files_are_metadata_only_even_when_larger_than_the_preview_limit() {
        let directory = Directory::new();
        let path = directory.file("report.txt");
        let file = File::create(&path).unwrap();
        file.set_len(MAX_DOWNLOAD_BYTES as u64 + 1).unwrap();
        let info = inspect(&path).unwrap();
        assert_eq!(info.mime, "text/plain");
        assert_eq!(info.size, MAX_DOWNLOAD_BYTES as u64 + 1);
        assert!(
            info.dimensions.is_none() && info.thumbnail.is_none() && info.preview_error.is_none()
        );
    }

    #[test]
    fn empty_missing_and_directory_paths_are_rejected() {
        let directory = Directory::new();
        assert!(inspect(Path::new("")).is_err());
        assert!(inspect(&directory.file("missing")).is_err());
        assert!(inspect(&directory.0).is_err());
    }

    #[test]
    fn oversized_corrupt_unsupported_and_excessive_dimension_images_remain_attachable() {
        let directory = Directory::new();
        let oversized = directory.file("large.png");
        File::create(&oversized)
            .unwrap()
            .set_len(MAX_DOWNLOAD_BYTES as u64 + 1)
            .unwrap();
        let corrupt = directory.file("corrupt.jpg");
        std::fs::write(&corrupt, "not an image").unwrap();
        let unsupported = directory.file("vector.svg");
        std::fs::write(&unsupported, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#).unwrap();
        let dimensions = directory.file("wide.png");
        png(&dimensions, 8193, 1);
        for path in [&oversized, &corrupt, &unsupported, &dimensions] {
            let info = inspect(path).unwrap();
            assert!(info.thumbnail.is_none());
            assert!(info.preview_error.is_some());
        }
        assert_eq!(inspect(&dimensions).unwrap().dimensions, Some((8193, 1)));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_to_files_are_allowed_but_special_files_are_rejected() {
        use std::os::unix::fs::symlink;
        let directory = Directory::new();
        let file = directory.file("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let link = directory.file("linked.txt");
        symlink(&file, &link).unwrap();
        assert_eq!(inspect(&link).unwrap().size, 5);
        assert!(inspect(Path::new("/dev/null")).is_err());
    }

    #[cfg(all(feature = "desktop", target_os = "macos"))]
    #[test]
    fn native_browser_rejects_background_threads_before_opening_any_panel() {
        let message = std::thread::spawn(|| browse(None).unwrap_err()).join().unwrap();
        assert!(message.contains("main UI thread"));
    }

    #[cfg(not(feature = "desktop"))]
    #[test]
    fn headless_builds_explain_the_path_fallback() {
        assert!(browse(None).unwrap_err().contains("attachment path"));
    }
}
