//! Reproduce vendored SDK changes from checksum-pinned published crate archives.
//! This tool never downloads, compiles, or executes crate contents.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::vendor::{archive_files, read_bounded, relative, tree};
use crate::vendor_stack::{Patch, apply_patches, validate_patches};

const MAX_ARCHIVE: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub schema: u32,
    pub crates: Vec<Crate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crate {
    pub name: String,
    pub version: String,
    pub sha256: String,
    pub patches: Vec<Patch>,
    pub patched_files: BTreeSet<PathBuf>,
    pub excluded_files: BTreeMap<PathBuf, String>,
    pub features: BTreeSet<String>,
}

pub fn entry() -> Result<()> {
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
    verify_matrix(&vendor, &archives)
}

pub fn verify_matrix(vendor: &Path, archives: &Path) -> Result<()> {
    let inventory: Inventory =
        serde_json::from_slice(&read_bounded(&vendor.join("patches.json"))?)?;
    ensure!(inventory.schema == 2, "Unsupported patch inventory schema");
    ensure!(!inventory.crates.is_empty(), "Empty patch inventory");
    let mut names = BTreeSet::new();
    for krate in &inventory.crates {
        ensure!(names.insert(krate.name.as_str()), "Duplicate crate inventory");
        verify(krate, vendor, archives)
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

pub fn verify(krate: &Crate, vendor: &Path, archives: &Path) -> Result<()> {
    for value in [&krate.name, &krate.version] {
        ensure!(
            !value.is_empty() &&
                value.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)),
            "Invalid crate identity"
        );
    }
    validate_patches(&krate.patches)?;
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
    let mut original = original(krate, archives)?;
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
    apply_patches(temp.path(), vendor, &krate.patches)?;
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
        ensure!(declared == krate.features, "Ode feature inventory differs from crate manifests");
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

/// Read checksum-verified pristine source, omitting reviewed packaging exclusions.
pub fn original(krate: &Crate, archives: &Path) -> Result<crate::vendor::Files> {
    let prefix = format!("{}-{}", krate.name, krate.version);
    let archive = archives.join(format!("{prefix}.crate"));
    ensure!(std::fs::metadata(&archive)?.len() <= MAX_ARCHIVE, "Compressed archive exceeds bound");
    let bytes = std::fs::read(archive)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == krate.sha256,
        "Crate archive checksum mismatch"
    );
    let mut original = archive_files(&bytes, &prefix)?;
    for path in krate.excluded_files.keys() {
        original.remove(path);
    }
    Ok(original)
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
        std::fs::create_dir(root.join("patches")).unwrap();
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
            root.join("patches/example.patch"),
            b"--- a/code.rs\n+++ b/code.rs\n@@ -1 +1 @@\n-original\n+modified\n",
        )
        .unwrap();
        let krate = Crate {
            name: "example".into(),
            version: "1.0.0".into(),
            sha256: format!("{:x}", Sha256::digest(&original)),
            patches: vec![crate::vendor_stack::fixture_patch("patches/example.patch")],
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
        std::fs::write(root.path().join("patches/example.patch"), b"not a patch").unwrap();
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
