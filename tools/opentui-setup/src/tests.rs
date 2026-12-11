use std::cell::Cell;
use std::io::{Cursor, ErrorKind};
use std::net::TcpListener;
use std::thread;
use std::time::Instant;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::*;

fn archive(path: &Path, files: &[(&str, &[u8])]) {
    let mut writer = ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in files {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Stored)
                    .unix_permissions(0o644),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

fn fixture_pin(path: &Path) -> (String, u64) {
    (
        file_digest(path, MAX_ARCHIVE).unwrap(),
        b"test header".iter().fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        }),
    )
}

fn fixture_archive(path: &Path) {
    archive(path, &[
        ("opentui.h", b"test header"),
        ("libopentui.a", b"test archive"),
        ("libopentui.dylib", b"test shared library"),
        ("LICENSE", b"test license"),
        ("licenses/THIRD-PARTY", b"third party license"),
    ]);
}

fn old_install(root: &Path) -> PathBuf {
    let destination = root.join("native");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("keep"), "old installation").unwrap();
    fs::write(destination.join(MARKER), "old marker needing repair").unwrap();
    destination
}

fn preserved(destination: &Path) {
    assert_eq!(fs::read_to_string(destination.join("keep")).unwrap(), "old installation");
    assert_eq!(fs::read_to_string(destination.join(MARKER)).unwrap(), "old marker needing repair");
    assert_eq!(fs::read_dir(destination).unwrap().count(), 2);
}

#[test]
fn native_inventory_matches_rust_bindings() {
    let bindings = include_str!("../../../vendor/opentui/packages/rust/Cargo.toml");
    assert!(bindings.lines().any(|line| line == format!("version = {VERSION:?}")));
    let workspace = include_str!("../../../Cargo.toml");
    assert!(workspace.lines().any(|line| {
        line.starts_with("opentui = {") && line.contains(&format!("version = \"={VERSION}\""))
    }));
    let generated =
        include_str!("../../../vendor/opentui/packages/rust/crates/opentui-sys/src/generated.rs");
    assert!(generated.lines().any(|line| {
        line == format!("pub const OPENTUI_HEADER_FNV1A64: u64 = 0x{HEADER_FNV1A64:016x};")
    }));
}

#[test]
fn detects_supported_hosts_musl_and_all_ten_aliases() {
    assert_eq!(host("Darwin", "arm64", false).unwrap(), "darwin-arm64");
    assert_eq!(host("Windows", "AMD64", false).unwrap(), "windows-x64");
    assert_eq!(host("Linux", "x86_64", true).unwrap(), "linux-x64-musl");
    assert_eq!(host("Linux", "aarch64", false).unwrap(), "linux-arm64");
    assert!(host("FreeBSD", "x86_64", false).is_err());
    assert!(host("Darwin", "powerpc", false).is_err());
    for (alias, platform) in TARGETS {
        assert_eq!(target(alias).unwrap(), platform);
    }
    for (platform, hash) in SHA256 {
        assert_eq!(target(platform).unwrap(), platform);
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
    assert!(target("not-a-release").is_err());
    assert_eq!(required_files("windows-x64"), [
        "opentui.h",
        "opentui-static.lib",
        "opentui.dll",
        "opentui.lib"
    ]);
}

#[test]
fn hash_algorithms_match_known_vectors() {
    assert_eq!(
        digest(Cursor::new(b"abc"), None, 3).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let root = tempfile::tempdir().unwrap();
    let header = root.path().join("header");
    fs::write(&header, "hello").unwrap();
    assert_eq!(header_hash(&header).unwrap(), 0xa430d84680aabd0b);
}

#[test]
fn rejects_traversal_links_special_files_and_windows_path_aliases_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("stage");
    fs::create_dir(&destination).unwrap();
    for name in [
        "../outside",
        "/outside",
        "dir\\outside",
        "C:/outside",
        "a/../outside",
        "./outside",
        "CON",
        "dir/NUL.txt",
        "a.",
        "a ",
        "a//b",
        MARKER,
    ] {
        let path = root.path().join("bad.zip");
        archive(&path, &[(name, b"payload")]);
        assert!(extract(&path, &destination).is_err(), "accepted unsafe name {name}");
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }
    let path = root.path().join("link.zip");
    let mut writer = ZipWriter::new(File::create(&path).unwrap());
    writer
        .add_symlink("link", "../outside", SimpleFileOptions::default())
        .unwrap();
    writer.finish().unwrap();
    assert!(extract(&path, &destination).is_err());
    archive(&path, &[("pipe", b"payload")]);
    let mut bytes = fs::read(&path).unwrap();
    let central = bytes.windows(4).position(|part| part == b"PK\x01\x02").unwrap();
    bytes[central + 38..central + 42].copy_from_slice(&(0o010644u32 << 16).to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert!(extract(&path, &destination).is_err());
    assert!(!root.path().join("outside").exists());
    assert!(fs::read_dir(destination).unwrap().next().is_none());
}

#[test]
fn rejects_duplicate_case_conflicting_and_file_parent_paths() {
    let root = tempfile::tempdir().unwrap();
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    for files in [
        vec![("same", b"a".as_slice()), ("SAME", b"b")],
        vec![("a", b"a"), ("a/b", b"b")],
        vec![("a/b", b"a"), ("a", b"b")],
        vec![("dir/a", b"a"), ("DIR/b", b"b")],
    ] {
        let path = root.path().join("conflict.zip");
        archive(&path, &files);
        assert!(extract(&path, &stage).is_err());
        assert!(fs::read_dir(&stage).unwrap().next().is_none());
    }
    let path = root.path().join("duplicate.zip");
    archive(&path, &[("first", b"a"), ("other", b"b")]);
    let mut bytes = fs::read(&path).unwrap();
    for offset in (0..bytes.len().saturating_sub(4)).collect::<Vec<_>>() {
        if &bytes[offset..offset + 5] == b"other" {
            bytes[offset..offset + 5].copy_from_slice(b"first");
        }
    }
    fs::write(&path, bytes).unwrap();
    assert!(extract(&path, &stage).unwrap_err().to_string().contains("Duplicate"));
}

#[test]
fn rejects_zip_bombs_and_oversized_directory_metadata() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bomb.zip");
    let mut writer = ZipWriter::new(File::create(&path).unwrap());
    writer
        .start_file(
            "zeros",
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
    writer.write_all(&vec![0; 2 * 1024 * 1024]).unwrap();
    writer.finish().unwrap();
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    assert!(extract(&path, &stage).unwrap_err().to_string().contains("ratio"));
    assert!(fs::read_dir(&stage).unwrap().next().is_none());
    archive(&path, &[("small", b"data")]);
    let mut bytes = fs::read(&path).unwrap();
    let central = bytes.windows(4).position(|part| part == b"PK\x01\x02").unwrap();
    bytes[central + 24..central + 28].copy_from_slice(&((MAX_FILE + 1) as u32).to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert!(extract(&path, &stage).is_err());
    let end = bytes.windows(4).rposition(|part| part == b"PK\x05\x06").unwrap();
    bytes[end + 8..end + 12].copy_from_slice(&[0xff; 4]);
    fs::write(&path, bytes).unwrap();
    assert!(directory_count(&path).is_err());
}

#[test]
fn rejects_total_expansion_and_entry_count_before_extracting_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("metadata.zip");
    archive(&path, &[("one", b"a"), ("two", b"b"), ("three", b"c")]);
    let mut bytes = fs::read(&path).unwrap();
    let entries: Vec<_> = bytes
        .windows(4)
        .enumerate()
        .filter_map(|(at, part)| (part == b"PK\x01\x02").then_some(at))
        .collect();
    for at in entries {
        bytes[at + 20..at + 24].copy_from_slice(&(200 * 1024 * 1024u32).to_le_bytes());
        bytes[at + 24..at + 28].copy_from_slice(&(200 * 1024 * 1024u32).to_le_bytes());
    }
    fs::write(&path, &bytes).unwrap();
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    assert!(extract(&path, &stage).is_err());
    assert!(fs::read_dir(&stage).unwrap().next().is_none());
    let end = bytes.windows(4).rposition(|part| part == b"PK\x05\x06").unwrap();
    bytes[end + 8..end + 10].copy_from_slice(&5000u16.to_le_bytes());
    bytes[end + 10..end + 12].copy_from_slice(&5000u16.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert!(directory_count(&path).unwrap_err().to_string().contains("too many"));
}

#[test]
fn invalid_checksum_preserves_existing_install_without_extraction() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    let path = root.path().join("bad.zip");
    fs::write(&path, "not the release").unwrap();
    assert!(
        install(&path, &destination, "darwin-arm64")
            .unwrap_err()
            .to_string()
            .contains("SHA256")
    );
    preserved(&destination);
}

#[test]
fn valid_install_reuses_marker_keeps_licenses_and_detects_all_artifact_tampering() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("release.zip");
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    let pin = Pin { platform: "darwin-arm64", sha256: &sha, header };
    let destination = old_install(root.path());
    install_with_pin(&path, &destination, pin).unwrap();
    assert!(!destination.join("keep").exists());
    assert!(checked_install(&destination, pin).unwrap());
    assert!(checked_install(&destination, Pin { platform: "darwin-x64", ..pin }).is_err());
    assert_eq!(fs::read_to_string(destination.join("LICENSE")).unwrap(), "test license");
    assert_eq!(
        fs::read_to_string(destination.join("licenses/THIRD-PARTY")).unwrap(),
        "third party license"
    );
    for name in [
        "opentui.h",
        "libopentui.a",
        "libopentui.dylib",
        "LICENSE",
        "licenses/THIRD-PARTY",
    ] {
        let original = fs::read(destination.join(name)).unwrap();
        fs::write(destination.join(name), "damaged").unwrap();
        assert!(
            !checked_install(&destination, pin).unwrap_or(false),
            "missed tampered file {name}"
        );
        fs::write(destination.join(name), original).unwrap();
        assert!(checked_install(&destination, pin).unwrap());
    }
    // Legacy Python markers record only the required native artifacts; preserve that schema.
    let mut metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(destination.join(MARKER)).unwrap()).unwrap();
    metadata["files"]
        .as_object_mut()
        .unwrap()
        .retain(|name, _| required_files(pin.platform).contains(&name.as_str()));
    fs::write(destination.join(MARKER), serde_json::to_vec(&metadata).unwrap()).unwrap();
    assert!(checked_install(&destination, pin).unwrap());
    metadata["archive_sha256"] = "not the pinned release".into();
    fs::write(destination.join(MARKER), serde_json::to_vec(&metadata).unwrap()).unwrap();
    assert!(checked_install(&destination, pin).is_err());
}

#[test]
fn missing_artifacts_header_mismatch_and_bad_crc_leave_old_install_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    let path = root.path().join("release.zip");
    archive(&path, &[("opentui.h", b"test header"), ("LICENSE", b"license")]);
    let (sha, header) = fixture_pin(&path);
    assert!(
        install_with_pin(&path, &destination, Pin {
            platform: "darwin-arm64",
            sha256: &sha,
            header
        })
        .is_err()
    );
    preserved(&destination);
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    assert!(
        install_with_pin(&path, &destination, Pin {
            platform: "darwin-arm64",
            sha256: &sha,
            header: header ^ 1
        })
        .is_err()
    );
    preserved(&destination);
    let mut bytes = fs::read(&path).unwrap();
    let payload = bytes.windows(12).position(|part| part == b"test archive").unwrap();
    bytes[payload] ^= 1;
    fs::write(&path, bytes).unwrap();
    let sha = file_digest(&path, MAX_ARCHIVE).unwrap();
    assert!(
        install_with_pin(&path, &destination, Pin {
            platform: "darwin-arm64",
            sha256: &sha,
            header
        })
        .is_err()
    );
    preserved(&destination);
}

#[test]
fn windows_install_requires_and_preserves_all_four_link_artifacts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("windows.zip");
    archive(&path, &[
        ("opentui.h", b"test header"),
        ("opentui-static.lib", b"static"),
        ("opentui.dll", b"dynamic"),
        ("opentui.lib", b"import"),
        ("LICENSE", b"license"),
    ]);
    let (sha, header) = fixture_pin(&path);
    let pin = Pin { platform: "windows-x64", sha256: &sha, header };
    let destination = root.path().join("native");
    fs::create_dir(&destination).unwrap(); // An existing empty custom output directory is valid.
    install_with_pin(&path, &destination, pin).unwrap();
    assert!(checked_install(&destination, pin).unwrap());
    fs::remove_file(destination.join("opentui.dll")).unwrap();
    assert!(!checked_install(&destination, pin).unwrap_or(false));
}

#[test]
fn valid_archive_cannot_replace_unrelated_or_protected_directories() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("release.zip");
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    let pin = Pin { platform: "darwin-arm64", sha256: &sha, header };
    let destination = root.path().join("photos");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("sentinel"), "irreplaceable unrelated data").unwrap();
    assert!(install_with_pin(&path, &destination, pin).is_err());
    assert_eq!(
        fs::read_to_string(destination.join("sentinel")).unwrap(),
        "irreplaceable unrelated data"
    );
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
    // A coincidental marker must not make a Cargo project a native install.
    fs::write(destination.join(MARKER), "marker").unwrap();
    fs::write(destination.join("Cargo.toml"), "[package]").unwrap();
    assert!(install_with_pin(&path, &destination, pin).is_err());
    assert_eq!(
        fs::read_to_string(destination.join("sentinel")).unwrap(),
        "irreplaceable unrelated data"
    );
    assert!(check_destination(&std::env::current_dir().unwrap()).is_err());
    assert!(check_destination(Path::new(env!("CARGO_MANIFEST_DIR"))).is_err());
    assert!(check_destination(Path::new(std::path::MAIN_SEPARATOR_STR)).is_err());
}

#[test]
fn unmarked_native_custom_directory_is_recognized_by_header_and_static_library() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("release.zip");
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    let pin = Pin { platform: "darwin-arm64", sha256: &sha, header };
    let destination = root.path().join("native");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("opentui.h"), "older header").unwrap();
    fs::write(destination.join("libopentui.a"), "older library").unwrap();
    install_with_pin(&path, &destination, pin).unwrap();
    assert!(checked_install(&destination, pin).unwrap());
}

fn staged(root: &Path) -> tempfile::TempDir {
    let temp = tempfile::Builder::new().prefix("transaction-").tempdir_in(root).unwrap();
    fs::create_dir(temp.path().join("native")).unwrap();
    fs::write(temp.path().join("native/new"), "new install").unwrap();
    temp
}

#[test]
fn promotion_failure_restores_old_install_and_drops_uncommitted_stage() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    let temp = staged(root.path());
    let path = temp.path().to_path_buf();
    let calls = Cell::new(0);
    assert!(
        commit(temp, &destination, |from, to| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                return Err(ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        })
        .is_err()
    );
    preserved(&destination);
    assert_eq!(calls.get(), 3);
    assert!(!path.exists());
}

#[test]
fn failed_rollback_keeps_previous_install_outside_automatic_temp_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    let temp = staged(root.path());
    let path = temp.path().to_path_buf();
    let calls = Cell::new(0);
    let error = commit(temp, &destination, |from, to| {
        calls.set(calls.get() + 1);
        if calls.get() >= 2 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        fs::rename(from, to)
    })
    .unwrap_err();
    assert!(format!("{error:#}").contains("Previous installation retained"));
    preserved(&path.join("previous"));
    assert!(path.join("native/new").is_file());
}

#[test]
fn busy_windows_style_destination_fails_before_moving_old_install() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    assert!(
        commit(staged(root.path()), &destination, |_, _| Err(ErrorKind::PermissionDenied.into()))
            .is_err()
    );
    preserved(&destination);
}

#[test]
fn install_lock_refuses_competing_writer_without_touching_previous_directory() {
    let root = tempfile::tempdir().unwrap();
    let destination = old_install(root.path());
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.path().join(".ode-opentui-setup.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let path = root.path().join("release.zip");
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    let start = Instant::now();
    assert!(
        install_with_pin(&path, &destination, Pin {
            platform: "darwin-arm64",
            sha256: &sha,
            header
        })
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    preserved(&destination);
}

#[cfg(unix)]
#[test]
fn linked_installed_artifact_and_destination_are_not_accepted() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("release.zip");
    fixture_archive(&path);
    let (sha, header) = fixture_pin(&path);
    let pin = Pin { platform: "darwin-arm64", sha256: &sha, header };
    let destination = root.path().join("native");
    install_with_pin(&path, &destination, pin).unwrap();
    let outside = root.path().join("real-library");
    fs::rename(destination.join("libopentui.a"), &outside).unwrap();
    symlink(&outside, destination.join("libopentui.a")).unwrap();
    assert!(!checked_install(&destination, pin).unwrap_or(false));
    let link = root.path().join("linked-native");
    symlink(&destination, &link).unwrap();
    assert!(!checked_install(&link, pin).unwrap());
    assert!(install_with_pin(&path, &link, pin).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "test archive");
}

fn response(bytes: Vec<u8>, pause: Duration) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/release.zip", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request);
        let _ = stream.write_all(&bytes);
        thread::sleep(pause);
    });
    (url, server)
}

#[test]
fn download_rejects_status_length_and_streamed_overflow_without_installing() {
    let root = tempfile::tempdir().unwrap();
    let client = http_client(Duration::from_secs(2), false).unwrap();
    for bytes in [
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello world".to_vec(),
        b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhello world".to_vec(),
    ] {
        let (url, server) = response(bytes, Duration::ZERO);
        let file = root.path().join("download");
        assert!(download(&client, &url, &file, 10).is_err());
        server.join().unwrap();
        let _ = fs::remove_file(file);
    }
}

#[test]
fn reqwest_total_timeout_bounds_a_stalled_body_after_successful_headers() {
    let root = tempfile::tempdir().unwrap();
    let (url, server) = response(
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\na".to_vec(),
        Duration::from_millis(500),
    );
    let client = http_client(Duration::from_millis(80), false).unwrap();
    let start = Instant::now();
    assert!(download(&client, &url, &root.path().join("download"), 100).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    server.join().unwrap();
}
