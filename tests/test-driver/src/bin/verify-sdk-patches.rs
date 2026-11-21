//! Reproduce vendored SDK changes from checksum-pinned published crate archives.
//! This tool never downloads, compiles, or executes crate contents.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const MAX_ARCHIVE: u64 = 16 * 1024 * 1024;
const MAX_TREE: u64 = 128 * 1024 * 1024;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_FILES: usize = 4096;
type Files = BTreeMap<PathBuf, Vec<u8>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema: u32,
    crates: Vec<Crate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Crate {
    name: String,
    version: String,
    sha256: String,
    patch: PathBuf,
    patched_files: BTreeSet<PathBuf>,
    excluded_files: BTreeMap<PathBuf, String>,
    features: BTreeSet<String>,
}

fn main() -> std::process::ExitCode {
    match entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: SDK patch verification: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}

fn entry() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut archives = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--archives") => {
                ensure!(archives.is_none(), "Duplicate archive directory");
                archives = Some(PathBuf::from(args.next().context("Missing archive directory")?));
            },
            Some("--help" | "-h") => {
                println!(
                    "verify-sdk-patches --archives DIR\nDIR contains the pinned .crate archives listed in vendor/patches.json."
                );
                return Ok(());
            },
            _ => anyhow::bail!("Expected --archives DIR"),
        }
    }
    let archives = archives.context("Expected --archives DIR")?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("Missing workspace")?;
    let vendor = workspace.join("vendor");
    let inventory: Inventory =
        serde_json::from_slice(&read_bounded(&vendor.join("patches.json"))?)?;
    ensure!(inventory.schema == 1, "Unsupported patch inventory schema");
    ensure!(!inventory.crates.is_empty(), "Empty patch inventory");
    let mut names = BTreeSet::new();
    for krate in &inventory.crates {
        ensure!(names.insert(krate.name.as_str()), "Duplicate crate inventory");
        verify(krate, &vendor, &archives)
            .with_context(|| format!("{} {}", krate.name, krate.version))?;
        println!(
            "PASS: {} {} patch reproduces the complete vendored tree",
            krate.name, krate.version
        );
    }
    ensure!(
        names == BTreeSet::from(["matrix-sdk", "matrix-sdk-sqlite"]),
        "Inventory must cover both vendored SDK crates"
    );
    Ok(())
}

fn relative(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty() &&
            path.components().all(|part| matches!(part, Component::Normal(_))) &&
            !path.as_os_str().to_string_lossy().contains('\\'),
        "Unsafe relative path"
    );
    Ok(())
}

fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    ensure!(std::fs::symlink_metadata(path)?.file_type().is_file(), "Expected regular file");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_FILE, "File exceeds bound");
    Ok(bytes)
}

fn archive_files(bytes: &[u8], prefix: &str) -> Result<Files> {
    let gzip = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(gzip.take(MAX_TREE + 1));
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for (index, entry) in archive.entries()?.enumerate() {
        ensure!(index < MAX_FILES, "Too many archive entries");
        let mut entry = entry?;
        let full = entry.path()?.into_owned();
        relative(&full)?;
        let path = full.strip_prefix(prefix).context("Unexpected crate archive root")?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        ensure!(entry.header().entry_type().is_file(), "Unsupported crate archive entry");
        relative(path)?;
        ensure!(entry.size() <= MAX_FILE, "Archive member exceeds bound");
        total = total.checked_add(entry.size()).context("Archive size overflow")?;
        ensure!(total <= MAX_TREE, "Expanded archive exceeds bound");
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        ensure!(files.insert(path.to_path_buf(), data).is_none(), "Duplicate archive member");
    }
    ensure!(!files.is_empty(), "Empty crate archive");
    Ok(files)
}

fn tree(root: &Path, exclusions: &BTreeMap<PathBuf, String>) -> Result<Files> {
    fn visit(root: &Path, path: &Path, files: &mut Files, total: &mut u64) -> Result<()> {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                visit(root, &entry.path(), files, total)?;
            } else {
                ensure!(kind.is_file(), "Unsupported vendored tree entry");
                let path = entry.path();
                let data = read_bounded(&path)?;
                *total += data.len() as u64;
                ensure!(
                    files.len() < MAX_FILES && *total <= MAX_TREE,
                    "Vendored tree exceeds bound"
                );
                files.insert(path.strip_prefix(root)?.to_path_buf(), data);
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files, &mut 0)?;
    for path in exclusions.keys() {
        files.remove(path);
    }
    Ok(files)
}

fn apply_patch(root: &Path, patch: &Path, check: bool) -> Result<()> {
    // `git apply` is a builtin and never executes archive code. Empty environment/config and
    // a fresh non-repository directory avoid user Git settings and repository discovery.
    let config = root.join(".ode-empty-gitconfig");
    std::fs::write(&config, b"")?;
    let mut command = Command::new("git");
    command.env_clear();
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CEILING_DIRECTORIES", root)
        .current_dir(root)
        .args(["-c", "core.autocrlf=false", "apply", "--whitespace=nowarn"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if check {
        command.arg("--check");
    }
    command.arg(patch);
    let mut child = command.spawn().context("Could not launch git apply")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let result = loop {
        if let Some(status) = child.try_wait()? {
            break status.success();
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("git apply exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    std::fs::remove_file(config)?;
    ensure!(result, "Patch does not apply exactly to published source");
    Ok(())
}

fn verify(krate: &Crate, vendor: &Path, archives: &Path) -> Result<()> {
    for value in [&krate.name, &krate.version] {
        ensure!(
            !value.is_empty() &&
                value.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)),
            "Invalid crate identity"
        );
    }
    relative(&krate.patch)?;
    ensure!(
        krate.patch.components().count() == 1 &&
            krate.patch.extension().is_some_and(|ext| ext == "patch"),
        "Invalid patch path"
    );
    for path in krate.patched_files.iter().chain(krate.excluded_files.keys()) {
        relative(path)?;
    }
    ensure!(
        krate.excluded_files.values().all(|reason| !reason.trim().is_empty()),
        "Unexplained excluded file"
    );
    ensure!(
        krate
            .excluded_files
            .keys()
            .all(|path| matches!(path.to_str(), Some("LICENSE" | "Cargo.lock" | "ODE_PATCH.md"))),
        "Only reviewed packaging files may be excluded"
    );
    ensure!(
        krate
            .patched_files
            .iter()
            .all(|path| !krate.excluded_files.contains_key(path)),
        "Patched files cannot be excluded"
    );
    let prefix = format!("{}-{}", krate.name, krate.version);
    let archive = archives.join(format!("{prefix}.crate"));
    ensure!(std::fs::metadata(&archive)?.len() <= MAX_ARCHIVE, "Compressed archive exceeds bound");
    let bytes = std::fs::read(archive)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == krate.sha256,
        "Crate archive checksum mismatch"
    );
    let mut original = archive_files(&bytes, &prefix)?;
    let vendored = tree(&vendor.join(&krate.name), &krate.excluded_files)?;
    for path in krate.excluded_files.keys() {
        original.remove(path);
    }
    let changed: BTreeSet<_> = original
        .keys()
        .chain(vendored.keys())
        .filter(|path| original.get(*path) != vendored.get(*path))
        .cloned()
        .collect();
    ensure!(changed == krate.patched_files, "Changed file set differs from reviewed inventory");
    let temp = tempfile::tempdir()?;
    for (path, contents) in &original {
        let destination = temp.path().join(path);
        std::fs::create_dir_all(destination.parent().context("Missing file parent")?)?;
        std::fs::write(destination, contents)?;
    }
    let patch = vendor.join(&krate.patch).canonicalize()?;
    let _ = read_bounded(&patch)?;
    apply_patch(temp.path(), &patch, true)?;
    apply_patch(temp.path(), &patch, false)?;
    ensure!(
        tree(temp.path(), &BTreeMap::new())? == vendored,
        "Patched source differs from vendored tree"
    );
    for manifest in ["Cargo.toml", "Cargo.toml.orig"] {
        let contents = std::str::from_utf8(
            vendored.get(Path::new(manifest)).context("Missing crate manifest")?,
        )?;
        let declared: BTreeSet<_> = contents
            .lines()
            .filter_map(|line| {
                let (key, _) = line.split_once('=')?;
                let key = key.trim();
                key.starts_with("ode-").then(|| key.to_owned())
            })
            .collect();
        ensure!(
            !krate.features.is_empty() && declared == krate.features,
            "Ode feature inventory differs from crate manifests"
        );
        for feature in &krate.features {
            ensure!(
                feature.starts_with("ode-") &&
                    contents.lines().any(|line| line == format!("{feature} = []")),
                "Expected ode feature missing from crate manifests"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        for (path, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, path, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Crate) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("example")).unwrap();
        let manifest = b"[features]\node-test = []\n";
        let original = archive(&[
            ("example-1.0.0/Cargo.toml", manifest),
            ("example-1.0.0/Cargo.toml.orig", manifest),
            ("example-1.0.0/code.rs", b"original\n"),
        ]);
        std::fs::write(root.join("example-1.0.0.crate"), &original).unwrap();
        for name in ["Cargo.toml", "Cargo.toml.orig"] {
            std::fs::write(root.join("example").join(name), manifest).unwrap();
        }
        std::fs::write(root.join("example/code.rs"), b"modified\n").unwrap();
        std::fs::write(
            root.join("example.patch"),
            b"--- a/code.rs\n+++ b/code.rs\n@@ -1 +1 @@\n-original\n+modified\n",
        )
        .unwrap();
        let krate = Crate {
            name: "example".into(),
            version: "1.0.0".into(),
            sha256: format!("{:x}", Sha256::digest(&original)),
            patch: "example.patch".into(),
            patched_files: BTreeSet::from([PathBuf::from("code.rs")]),
            excluded_files: BTreeMap::new(),
            features: BTreeSet::from(["ode-test".into()]),
        };
        (temp, krate)
    }

    #[test]
    fn published_source_reproduces_exact_tree_and_detects_stale_patch() {
        let (root, krate) = fixture();
        verify(&krate, root.path(), root.path()).unwrap();
        std::fs::write(root.path().join("example/code.rs"), b"unrecorded revision\n").unwrap();
        assert!(verify(&krate, root.path(), root.path()).is_err());
    }

    #[test]
    fn tampered_archive_and_uninventoried_changes_fail_closed() {
        let (root, mut krate) = fixture();
        krate.sha256 = "0".repeat(64);
        assert!(verify(&krate, root.path(), root.path()).is_err());
        let (root, krate) = fixture();
        std::fs::write(root.path().join("example/untracked.rs"), b"extra").unwrap();
        assert!(verify(&krate, root.path(), root.path()).is_err());
    }

    #[test]
    fn malformed_patch_and_missing_feature_fail_closed() {
        let (root, krate) = fixture();
        std::fs::write(root.path().join("example.patch"), b"not a patch").unwrap();
        assert!(verify(&krate, root.path(), root.path()).is_err());
        let (root, mut krate) = fixture();
        krate.features.insert("ode-missing".into());
        assert!(verify(&krate, root.path(), root.path()).is_err());
    }

    #[test]
    fn archive_paths_links_duplicates_and_wrong_roots_are_rejected() {
        for path in [
            "../outside",
            "/absolute",
            "root/../outside",
            "root\\outside",
            "",
        ] {
            assert!(relative(Path::new(path)).is_err());
        }
        let duplicate = archive(&[("crate-1/file", b"one"), ("crate-1/file", b"two")]);
        assert!(archive_files(&duplicate, "crate-1").is_err());
        assert!(archive_files(&archive(&[("other/file", b"bad")]), "crate-1").is_err());
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        link.set_link_name("../../outside").unwrap();
        link.set_cksum();
        tar.append_data(&mut link, "crate-1/link", std::io::empty()).unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        assert!(archive_files(&bytes, "crate-1").is_err());
    }

    #[test]
    fn exclusions_require_explanation_and_cannot_hide_patched_files() {
        let (root, mut krate) = fixture();
        krate.excluded_files.insert("code.rs".into(), "Local notes".into());
        assert!(verify(&krate, root.path(), root.path()).is_err());
        krate.excluded_files.clear();
        krate.excluded_files.insert("notes.md".into(), String::new());
        assert!(verify(&krate, root.path(), root.path()).is_err());
        krate.excluded_files.clear();
        krate
            .excluded_files
            .insert("src/hidden.rs".into(), "A source change".into());
        assert!(verify(&krate, root.path(), root.path()).is_err());
    }
}
