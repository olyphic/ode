//! Verified installation of the native release matching the pinned OpenTUI Rust bindings.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

pub const VERSION: &str = "0.9.2";
pub const HEADER_FNV1A64: u64 = 0x99DD2D0018A6CAA3;
pub const MARKER: &str = ".ode-opentui.json";
pub const SHA256: [(&str, &str); 8] = [
    ("darwin-arm64", "2f8cc1ddd48f17f1878523574881c160a51e779f95bc29fbc81ec05ba8ceb72d"),
    ("darwin-x64", "7dd0a02cc4f5ae06052dd89766431f5dffba33cd23b9076b54b8bcd29a770254"),
    ("linux-arm64-musl", "b09374b593029276c3cf902bdbfcf99522b96f6bbd6993e21dfd7887ef9ab10b"),
    ("linux-arm64", "01d5cb1bd095584de23a29b2759761f34f06948b644959145e017076f96cbc1b"),
    ("linux-x64-musl", "007a9dac96ecba2587623634e39bda4c0402ed803c781ee2c5c18b26e78dcf9b"),
    ("linux-x64", "d4b39a430722f94d9f31e92b23d498c514d27c4e18a2d48d97bbbdd319fd8dd7"),
    ("windows-arm64", "9bcadc331b1fc6dda07ad46f8cd94dd98a517dcba0ea39b93046c41bd09c5ba9"),
    ("windows-x64", "7ba03ec89a61831ae3464f64c1544e59c25b389fd1741e5197ac2258a1f192c0"),
];
pub const TARGETS: [(&str, &str); 10] = [
    ("aarch64-apple-darwin", "darwin-arm64"),
    ("x86_64-apple-darwin", "darwin-x64"),
    ("aarch64-unknown-linux-gnu", "linux-arm64"),
    ("x86_64-unknown-linux-gnu", "linux-x64"),
    ("aarch64-unknown-linux-musl", "linux-arm64-musl"),
    ("x86_64-unknown-linux-musl", "linux-x64-musl"),
    ("aarch64-pc-windows-msvc", "windows-arm64"),
    ("aarch64-pc-windows-gnullvm", "windows-arm64"),
    ("x86_64-pc-windows-msvc", "windows-x64"),
    ("x86_64-pc-windows-gnu", "windows-x64"),
];
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;
const MAX_FILE: u64 = 256 * 1024 * 1024;
const MAX_EXPANDED: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_MARKER: u64 = 2 * 1024 * 1024;
const MAX_HEADER: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Pin<'a> {
    platform: &'a str,
    sha256: &'a str,
    header: u64,
}
impl<'a> Pin<'a> {
    fn release(platform: &'a str) -> Result<Self> {
        let digest = SHA256
            .iter()
            .find(|(name, _)| *name == platform)
            .map(|(_, hash)| *hash)
            .context("Unsupported release platform")?;
        Ok(Self { platform, sha256: digest, header: HEADER_FNV1A64 })
    }
}

pub fn target(value: &str) -> Result<&'static str> {
    if let Some((_, platform)) = TARGETS.iter().find(|(alias, _)| *alias == value) {
        return Ok(platform);
    }
    SHA256
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(name, _)| *name)
        .context("Unsupported target; select a supported OpenTUI release platform or Rust target")
}

fn host(system: &str, machine: &str, musl: bool) -> Result<String> {
    let arch = match machine.to_ascii_lowercase().as_str() {
        "arm64" | "aarch64" => "arm64",
        "x86_64" | "amd64" => "x64",
        _ => bail!("Unsupported host architecture; use --target"),
    };
    let system = match system {
        "macos" | "Darwin" => "darwin",
        "linux" | "Linux" => "linux",
        "windows" | "Windows" => "windows",
        _ => bail!("Unsupported host system; use --target"),
    };
    Ok(format!(
        "{system}-{arch}{}",
        if system == "linux" && musl {
            "-musl"
        } else {
            ""
        }
    ))
}

pub fn detect_target() -> Result<String> {
    let musl = cfg!(target_env = "musl") ||
        (cfg!(target_os = "linux") &&
            fs::read_dir("/lib").is_ok_and(|entries| {
                entries.filter_map(Result::ok).any(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    name.starts_with("ld-musl-") && name.contains(".so")
                })
            }));
    host(std::env::consts::OS, std::env::consts::ARCH, musl)
}

pub fn required_files(platform: &str) -> &'static [&'static str] {
    if platform.starts_with("windows-") {
        &[
            "opentui.h",
            "opentui-static.lib",
            "opentui.dll",
            "opentui.lib",
        ]
    } else {
        &["opentui.h", "libopentui.a"]
    }
}

fn digest(mut input: impl Read, mut output: Option<&mut dyn Write>, limit: u64) -> Result<String> {
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total = total.checked_add(count as u64).context("Input size overflow")?;
        ensure!(total <= limit, "Input exceeds size limit");
        hash.update(&buffer[..count]);
        if let Some(output) = output.as_deref_mut() {
            output.write_all(&buffer[..count])?;
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn file_digest(path: &Path, limit: u64) -> Result<String> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(metadata.is_file() && !metadata.file_type().is_symlink(), "Expected an ordinary file");
    ensure!(metadata.len() <= limit, "File exceeds size limit");
    digest(File::open(path)?, None, limit)
}

fn header_hash(path: &Path) -> Result<u64> {
    ensure!(fs::symlink_metadata(path)?.is_file(), "Missing native header");
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_HEADER + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_HEADER, "Native header exceeds size limit");
    Ok(bytes.into_iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    }))
}

/// An ASCII release path is portable across Windows, macOS and Linux filesystems.
fn safe_path(name: &str) -> Result<PathBuf> {
    ensure!(!name.is_empty() && name.len() <= 1024 && name.is_ascii(), "Unsafe archive entry name");
    ensure!(
        !name.starts_with('/') &&
            !name.contains(['\\', ':']) &&
            !name.bytes().any(|byte| byte.is_ascii_control()),
        "Unsafe archive entry path"
    );
    let name = name.strip_suffix('/').unwrap_or(name);
    let mut path = PathBuf::new();
    for part in name.split('/') {
        ensure!(
            !part.is_empty() && part != "." && part != ".." && !part.ends_with(['.', ' ']),
            "Unsafe archive path component"
        );
        let stem = part.split('.').next().unwrap().to_ascii_uppercase();
        ensure!(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") &&
                !(stem.len() == 4 &&
                    (stem.starts_with("COM") || stem.starts_with("LPT")) &&
                    matches!(stem.as_bytes()[3], b'1'..=b'9')),
            "Reserved archive path component"
        );
        path.push(part);
    }
    ensure!(path != Path::new(MARKER), "Archive may not supply the install marker");
    Ok(path)
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    directory: bool,
    executable: bool,
    size: u64,
}

fn plan<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Result<Vec<Entry>> {
    ensure!(archive.len() <= MAX_ENTRIES, "Archive contains too many entries");
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    let mut paths: BTreeMap<String, (bool, String)> = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let item = archive.by_index(index)?;
        let path = safe_path(item.name())?;
        let name = path.to_str().context("Non-UTF8 archive path")?.replace('\\', "/");
        let key = name.to_ascii_lowercase();
        ensure!(seen.insert(key.clone()), "Duplicate archive path");
        let directory = item.is_dir();
        let mode = item.unix_mode().unwrap_or(0);
        let kind = mode & 0o170000;
        ensure!(
            !item.is_symlink() && matches!(kind, 0 | 0o040000 | 0o100000),
            "Links and special archive files are forbidden"
        );
        ensure!(
            (kind != 0o040000 || directory) && (kind != 0o100000 || !directory),
            "Conflicting archive entry type"
        );
        ensure!(
            item.size() <= MAX_FILE && (!directory || item.size() == 0),
            "Archive entry exceeds size limit"
        );
        ensure!(
            item.size() <= 1024 * 1024 || item.size() / item.compressed_size().max(1) <= 256,
            "Archive compression ratio exceeds limit"
        );
        total = total.checked_add(item.size()).context("Archive size overflow")?;
        ensure!(total <= MAX_EXPANDED, "Expanded archive exceeds size limit");
        let mut prefix = String::new();
        let components: Vec<_> = name.split('/').collect();
        for (at, component) in components.iter().enumerate() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            let is_directory = at + 1 < components.len() || directory;
            let key = prefix.to_ascii_lowercase();
            if let Some((old_directory, old_name)) = paths.get(&key) {
                ensure!(
                    *old_directory && is_directory && old_name == &prefix,
                    "Conflicting archive paths"
                );
            } else {
                paths.insert(key, (is_directory, prefix.clone()));
            }
        }
        entries.push(Entry {
            path,
            directory,
            executable: mode & 0o111 != 0,
            size: item.size(),
        });
    }
    Ok(entries)
}

/// Bound metadata before the ZIP reader allocates it. Pinned releases are ordinary,
/// single-disk ZIPs, not ZIP64/self-extracting archives. The library coalesces duplicate
/// raw filenames, so also compare its parsed count with this original directory count.
fn directory_count(path: &Path) -> Result<usize> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    ensure!(length <= MAX_ARCHIVE, "Archive exceeds size limit");
    let tail_length = length.min(22 + u64::from(u16::MAX)) as usize;
    file.seek(SeekFrom::End(-(tail_length as i64)))?;
    let mut tail = vec![0; tail_length];
    file.read_exact(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|offset| {
            tail[*offset..].starts_with(b"PK\x05\x06") &&
                *offset +
                    22 +
                    usize::from(u16::from_le_bytes([tail[*offset + 20], tail[*offset + 21]])) ==
                    tail.len()
        })
        .context("Missing ZIP directory footer")?;
    let u16_at = |at| u16::from_le_bytes(tail[end + at..end + at + 2].try_into().unwrap());
    let u32_at = |at| u32::from_le_bytes(tail[end + at..end + at + 4].try_into().unwrap());
    let count = usize::from(u16_at(10));
    ensure!(
        u16_at(4) == 0 && u16_at(6) == 0 && u16_at(8) == u16_at(10),
        "Multi-disk ZIP is forbidden"
    );
    ensure!(
        count <= MAX_ENTRIES && count != usize::from(u16::MAX),
        "Archive contains too many entries or uses ZIP64"
    );
    let start = u64::from(u32_at(16));
    let size = u64::from(u32_at(12));
    let end_offset = length - tail_length as u64 + end as u64;
    ensure!(start.checked_add(size) == Some(end_offset), "Invalid ZIP directory bounds");
    file.seek(SeekFrom::Start(start))?;
    let mut position = start;
    for _ in 0..count {
        ensure!(position + 46 <= end_offset, "Truncated ZIP directory");
        let mut header = [0; 46];
        file.read_exact(&mut header)?;
        ensure!(header.starts_with(b"PK\x01\x02"), "Invalid ZIP directory entry");
        let name = u64::from(u16::from_le_bytes([header[28], header[29]]));
        let extra = u64::from(u16::from_le_bytes([header[30], header[31]]));
        let comment = u64::from(u16::from_le_bytes([header[32], header[33]]));
        ensure!(name > 0 && name <= 1024 && header[34..36] == [0, 0], "Invalid ZIP entry metadata");
        position += 46 + name + extra + comment;
        ensure!(position <= end_offset, "ZIP directory entry exceeds bounds");
        file.seek(SeekFrom::Start(position))?;
    }
    ensure!(position == end_offset, "Unaccounted ZIP directory entries");
    Ok(count)
}

fn extract(archive_path: &Path, destination: &Path) -> Result<BTreeMap<String, String>> {
    let count = directory_count(archive_path)?;
    let mut archive = ZipArchive::new(File::open(archive_path)?)?;
    ensure!(archive.len() == count, "Duplicate ZIP directory entries");
    let entries = plan(&mut archive)?;
    let mut hashes = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let path = destination.join(&entry.path);
        if entry.directory {
            fs::create_dir_all(path)?;
            continue;
        }
        fs::create_dir_all(path.parent().context("Missing archive parent")?)?;
        let mut source = archive.by_index(index)?;
        let mut output = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let hash = digest(&mut source, Some(&mut output), entry.size)?;
        ensure!(output.metadata()?.len() == entry.size, "Archive entry size mismatch");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                &path,
                fs::Permissions::from_mode(if entry.executable { 0o755 } else { 0o644 }),
            )?;
        }
        #[cfg(not(unix))]
        let _ = entry.executable;
        output.sync_all()?;
        hashes
            .insert(entry.path.to_str().context("Non-UTF8 archive path")?.replace('\\', "/"), hash);
    }
    Ok(hashes)
}

fn checked_install(destination: &Path, pin: Pin<'_>) -> Result<bool> {
    if !fs::symlink_metadata(destination)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
    {
        return Ok(false);
    }
    let marker = destination.join(MARKER);
    let marker_metadata = fs::symlink_metadata(&marker)?;
    ensure!(
        marker_metadata.is_file() && marker_metadata.len() <= MAX_MARKER,
        "Invalid install marker file"
    );
    let mut bytes = Vec::new();
    File::open(marker)?.take(MAX_MARKER + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_MARKER, "Install marker exceeds size limit");
    let metadata: serde_json::Value = serde_json::from_slice(&bytes)?;
    ensure!(
        metadata["version"] == VERSION &&
            metadata["target"] == pin.platform &&
            metadata["archive_sha256"] == pin.sha256,
        "Install marker does not match pinned release"
    );
    ensure!(
        header_hash(&destination.join("opentui.h"))? == pin.header,
        "Native header does not match pinned Rust bindings"
    );
    let files = metadata["files"].as_object().context("Invalid install file manifest")?;
    ensure!(
        files.len() <= MAX_ENTRIES &&
            required_files(pin.platform).iter().all(|name| files.contains_key(*name)),
        "Missing required native artifacts"
    );
    let mut total = 0u64;
    for (name, expected) in files {
        let path = safe_path(name)?;
        let path = destination.join(path);
        total = total
            .checked_add(fs::symlink_metadata(&path)?.len())
            .context("Installed size overflow")?;
        ensure!(total <= MAX_EXPANDED, "Installed manifest exceeds size limit");
        // Reject symlinked parent directories as well as symlinked final files.
        let mut parent = path.parent();
        while let Some(value) = parent.filter(|value| *value != destination) {
            ensure!(!fs::symlink_metadata(value)?.file_type().is_symlink(), "Linked install path");
            parent = value.parent();
        }
        ensure!(
            expected.as_str().is_some_and(|expected| expected.len() == 64) &&
                file_digest(&path, MAX_FILE)? == expected.as_str().unwrap_or_default(),
            "Installed artifact was changed"
        );
    }
    Ok(true)
}

pub fn installed(destination: &Path, platform: &str) -> bool {
    Pin::release(platform)
        .and_then(|pin| checked_install(destination, pin))
        .unwrap_or(false)
}

/// An override must never turn an unrelated directory into disposable install state.
fn check_destination(destination: &Path) -> Result<()> {
    let metadata = match fs::symlink_metadata(destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Destination must be an ordinary directory"
    );
    let canonical = fs::canonicalize(destination)?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("Missing workspace")?
        .canonicalize()?;
    let current = std::env::current_dir()?.canonicalize()?;
    ensure!(
        canonical.parent().is_some() &&
            !workspace.starts_with(&canonical) &&
            !current.starts_with(&canonical),
        "Refusing to replace the filesystem root, workspace, current directory or their ancestors"
    );
    ensure!(
        !canonical.join("Cargo.toml").exists() && !canonical.join(".git").exists(),
        "Refusing to replace a project directory"
    );
    if fs::read_dir(&canonical)?.next().is_none() {
        return Ok(());
    }
    let ordinary = |name| {
        fs::symlink_metadata(canonical.join(name))
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
    };
    let recognized = ordinary(MARKER) ||
        (ordinary("opentui.h") &&
            ["libopentui.a", "opentui-static.lib"].into_iter().any(ordinary));
    ensure!(
        recognized,
        "Refusing to replace a nonempty directory that is not a recognizable native OpenTUI installation"
    );
    Ok(())
}

/// Keep the previous directory outside any automatic cleanup if restoration itself fails.
fn promote(
    staging: &Path,
    destination: &Path,
    backup: &Path,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    check_destination(destination)?;
    let existed = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            ensure!(
                !metadata.file_type().is_symlink() && metadata.is_dir(),
                "Destination must be an ordinary directory"
            );
            true
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if existed {
        rename(destination, backup).context("Could not move existing installation; close programs using its native libraries and retry")?;
    }
    if let Err(error) = rename(staging, destination) {
        if existed {
            rename(backup, destination).context(
                "Install failed and previous directory could not be restored; backup was preserved",
            )?;
        }
        return Err(error)
            .context("Could not activate new native installation; previous installation restored");
    }
    Ok(())
}

fn install_with_pin(archive: &Path, destination: &Path, pin: Pin<'_>) -> Result<()> {
    check_destination(destination)?;
    // Copy and hash the same bytes into a private snapshot before ZIP parsing, eliminating
    // a source-path replacement between checksum verification and extraction.
    let mut snapshot = tempfile::NamedTempFile::new()?;
    let metadata = fs::metadata(archive)?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_ARCHIVE,
        "Archive must be an ordinary file within the size limit"
    );
    ensure!(
        digest(File::open(archive)?, Some(snapshot.as_file_mut()), MAX_ARCHIVE)? == pin.sha256,
        "SHA256 mismatch; refusing to install"
    );
    snapshot.as_file_mut().sync_all()?;
    let parent = destination.parent().context("Install destination has no parent")?;
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".ode-opentui-setup.lock"))?;
    lock.try_lock().context("Another OpenTUI setup is running")?;
    let temporary = tempfile::Builder::new().prefix("opentui-").tempdir_in(parent)?;
    let staging = temporary.path().join("native");
    fs::create_dir(&staging)?;
    let files = extract(snapshot.path(), &staging)?;
    ensure!(
        required_files(pin.platform).iter().all(|name| files.contains_key(*name)),
        "Archive is missing required native artifacts"
    );
    ensure!(
        header_hash(&staging.join("opentui.h"))? == pin.header,
        "Native header does not match pinned Rust bindings"
    );
    let marker = serde_json::json!({"version":VERSION,"target":pin.platform,"archive_sha256":pin.sha256,"files":files});
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(staging.join(MARKER))?;
    serde_json::to_writer_pretty(&mut file, &marker)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file); // Windows cannot rename a directory while our output handle remains open.
    ensure!(checked_install(&staging, pin)?, "Staged installation failed read-back verification");
    commit(temporary, destination, |from, to| fs::rename(from, to))
}

fn commit(
    temporary: tempfile::TempDir,
    destination: &Path,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let staging = temporary.path().join("native");
    let backup = temporary.path().join("previous");
    let result = promote(&staging, destination, &backup, rename);
    if result.is_err() && backup.exists() {
        let preserved = temporary.keep();
        return result.with_context(|| {
            format!("Previous installation retained at {}", preserved.join("previous").display())
        });
    }
    result?;
    // A locked Windows DLL can prevent removal of the old directory. The new directory is
    // already verified and active; preserve the backup and report it instead of calling that failure.
    if let Err(error) = temporary.close() {
        eprintln!("OpenTUI installed; previous staging directory could not be removed: {error}");
    }
    Ok(())
}

pub fn install(archive: &Path, destination: &Path, platform: &str) -> Result<()> {
    install_with_pin(archive, destination, Pin::release(platform)?)
}

fn http_client(timeout: Duration, https_only: bool) -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(15).min(timeout))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(5))
        .https_only(https_only)
        .user_agent("ode-opentui-setup")
        .build()?)
}

fn download(client: &Client, url: &str, destination: &Path, maximum: u64) -> Result<()> {
    let mut response = client.get(url).send()?.error_for_status()?;
    ensure!(
        response.content_length().is_none_or(|length| length <= maximum),
        "Download exceeds size limit"
    );
    let mut output = OpenOptions::new().write(true).create_new(true).open(destination)?;
    digest(&mut response, Some(&mut output), maximum)?;
    output.sync_all()?;
    Ok(())
}

pub fn download_and_install(destination: &Path, platform: &str) -> Result<()> {
    Pin::release(platform)?;
    let name = format!("opentui-native-v{VERSION}-{platform}.zip");
    let directory = tempfile::Builder::new().prefix("ode-opentui-download-").tempdir()?;
    let archive = directory.path().join(&name);
    let url = format!("https://github.com/anomalyco/opentui/releases/download/v{VERSION}/{name}");
    println!("Downloading {name}...");
    download(&http_client(Duration::from_secs(120), true)?, &url, &archive, MAX_ARCHIVE)?;
    install(&archive, destination, platform)
}

#[cfg(test)]
mod tests;
