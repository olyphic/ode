//! Reproduce the sparse Rust binding snapshot from pinned committed upstream data.
//! No source content, hooks, filters, or downloaded programs are executed.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::vendor::{git_command, git_output, read_bounded, relative, tar_files, tree};
use crate::vendor_stack::{Patch, apply_patches, validate_patches};

const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
const PATCHABLE: [&str; 12] = [
    "packages/rust/crates/opentui/src/widget/mod.rs",
    "packages/rust/crates/opentui/src/widget/text.rs",
    "packages/rust/crates/opentui/src/widget/view.rs",
    "packages/rust/crates/opentui/src/native/session.rs",
    "packages/rust/crates/opentui/src/app/palette.rs",
    "packages/rust/crates/opentui/src/term/mod.rs",
    "packages/rust/crates/opentui/src/host.rs",
    "packages/rust/crates/opentui/src/app/mod.rs",
    "packages/rust/crates/opentui/src/widget/input.rs",
    "packages/rust/crates/opentui/src/widget/select.rs",
    "packages/rust/crates/opentui/src/widget/scroll.rs",
    "packages/rust/crates/opentui/tests/widgets.rs",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub schema: u32,
    pub repository: String,
    pub revision: String,
    pub paths: Vec<PathBuf>,
    pub patches: Vec<Patch>,
    pub patched_files: BTreeSet<PathBuf>,
    #[serde(default)]
    pub omitted_files: BTreeMap<PathBuf, String>,
}

pub fn entry() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let mut source = None;
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--source") => {
                ensure!(source.is_none(), "Duplicate source directory");
                source = Some(PathBuf::from(arguments.next().context("Missing source directory")?));
            },
            Some("--help" | "-h") => {
                println!(
                    "verify-opentui-patch --source DIR\nDIR is a Git checkout containing the pinned commit; HEAD and uncommitted changes are ignored."
                );
                return Ok(());
            },
            _ => anyhow::bail!("Expected --source DIR"),
        }
    }
    let source = source.context("Expected --source DIR")?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("Missing workspace")?;
    let vendor = workspace.join("vendor");
    verify_opentui(&vendor, &source)?;
    println!("PASS: pinned OpenTUI Rust patch reproduces the complete sparse vendored tree");
    Ok(())
}

pub fn verify_opentui(vendor: &Path, source: &Path) -> Result<()> {
    let pin = serde_json::from_slice(&read_bounded(&vendor.join("opentui-pin.json"))?)?;
    verify(&pin, vendor, source)
}

pub fn validate(pin: &Pin) -> Result<()> {
    ensure!(pin.schema == 2, "Unsupported OpenTUI pin schema");
    ensure!(
        pin.repository == "https://github.com/anomalyco/opentui",
        "Unexpected upstream repository"
    );
    ensure!(
        pin.revision.len() == 40 &&
            pin.revision
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "Expected exact lowercase Git revision"
    );
    ensure!(!pin.paths.is_empty(), "Empty source path inventory");
    let paths: BTreeSet<_> = pin.paths.iter().cloned().collect();
    ensure!(paths.len() == pin.paths.len(), "Duplicate source path");
    ensure!(
        paths.contains(&PathBuf::from("LICENSE")) &&
            paths.contains(&PathBuf::from("packages/rust")),
        "Source inventory must include license and Rust workspace"
    );
    for path in &pin.paths {
        relative(path)?;
        ensure!(
            path == Path::new("LICENSE") ||
                path == Path::new("packages/rust") ||
                (path.starts_with("packages/core/src") &&
                    path.extension().is_some_and(|extension| extension == "json")) ||
                path == Path::new("packages/core/src/tests/fixtures/video"),
            "Unexpected sparse source selection"
        );
        ensure!(
            !pin.paths.iter().any(|other| other != path && path.starts_with(other)),
            "Overlapping source paths"
        );
    }
    validate_patches(&pin.patches)?;
    for path in &pin.patched_files {
        relative(path)?;
        ensure!(
            PATCHABLE.iter().any(|allowed| path == Path::new(allowed)),
            "Patch exceeds reviewed Rust binding scope"
        );
    }
    for (path, reason) in &pin.omitted_files {
        relative(path)?;
        ensure!(!reason.trim().is_empty(), "Unexplained source omission");
        ensure!(!pin.patched_files.contains(path), "Patched source cannot be omitted");
        ensure!(
            path.starts_with("packages/rust") &&
                matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("py" | "ts" | "sh")
                ),
            "Only upstream orchestration scripts may be omitted"
        );
    }
    Ok(())
}

fn text_output(command: &mut std::process::Command) -> Result<String> {
    let output = git_output(command, 16 * 1024)?;
    let text = String::from_utf8(output).context("Git metadata is not UTF-8")?;
    let text = text.trim_end_matches(['\r', '\n']);
    ensure!(!text.is_empty() && !text.contains(['\r', '\n']), "Unexpected Git metadata");
    Ok(text.to_owned())
}

pub fn verify(pin: &Pin, vendor: &Path, source: &Path) -> Result<()> {
    let original = original(pin, source)?;
    let isolated = tempfile::tempdir()?;
    let vendored = tree(&vendor.join("opentui"), &BTreeMap::new())?;
    let changed: BTreeSet<_> = original
        .keys()
        .chain(vendored.keys())
        .filter(|path| original.get(*path) != vendored.get(*path))
        .cloned()
        .collect();
    ensure!(changed == pin.patched_files, "Changed file set differs from reviewed patch inventory");
    let prepared = isolated.path().join("prepared");
    std::fs::create_dir(&prepared)?;
    for (path, data) in original {
        let destination = prepared.join(path);
        std::fs::create_dir_all(destination.parent().context("Missing source parent")?)?;
        std::fs::write(destination, data)?;
    }
    apply_patches(&prepared, vendor, &pin.patches)?;
    ensure!(
        tree(&prepared, &BTreeMap::new())? == vendored,
        "Patched reference differs from vendored tree"
    );
    Ok(())
}

/// Read the pinned committed snapshot, ignoring checkout HEAD and worktree changes.
pub fn original(pin: &Pin, source: &Path) -> Result<crate::vendor::Files> {
    validate(pin)?;
    let source = source.canonicalize().context("Missing reference checkout")?;
    ensure!(source.is_dir(), "Expected reference checkout directory");
    let config = tempfile::NamedTempFile::new()?;

    let mut objects = git_command(&source, config.path());
    objects.args([
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ]);
    let objects = text_output(&mut objects)?;
    ensure!(
        Path::new(&objects).is_absolute() && Path::new(&objects).is_dir(),
        "Missing Git object directory"
    );

    // Archive through a sterile bare repository with only an alternate object store.
    // The source checkout's config, replacement refs, info/attributes, dirty index,
    // and worktree cannot alter selected committed bytes or run archive extensions.
    let isolated = tempfile::tempdir()?;
    let repository = isolated.path().join("reference.git");
    let template = isolated.path().join("empty-template");
    std::fs::create_dir(&template)?;
    let mut initialize = git_command(isolated.path(), config.path());
    initialize
        .args(["init", "--quiet", "--bare"])
        .arg(format!("--template={}", template.display()))
        .arg(&repository);
    let _ = git_output(&mut initialize, 16 * 1024)?;
    std::fs::create_dir_all(repository.join("objects/info"))?;
    std::fs::write(repository.join("objects/info/alternates"), format!("{objects}\n"))?;
    let mut archive = git_command(&repository, config.path());
    // A tree object emits only file/directory entries, without a global PAX
    // commit-comment record. The strict tar reader rejects other entry kinds.
    let treeish = format!("{}^{{tree}}", pin.revision);
    archive.args(["archive", "--format=tar", &treeish, "--"]).args(&pin.paths);
    let bytes = git_output(&mut archive, MAX_ARCHIVE)?;
    let mut original = tar_files(&bytes)?;
    ensure!(
        pin.paths
            .iter()
            .all(|prefix| original.keys().any(|path| path.starts_with(prefix))),
        "Selected source path has no committed files"
    );
    ensure!(
        original
            .keys()
            .all(|path| pin.paths.iter().any(|prefix| path.starts_with(prefix))),
        "Archive includes unselected source"
    );
    for path in pin.omitted_files.keys() {
        ensure!(original.remove(path).is_some(), "Omitted source is not in pinned inventory");
    }
    Ok(original)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Pin) {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let config = tempfile::NamedTempFile::new().unwrap();
        let template = root.path().join("empty-template");
        std::fs::create_dir(&template).unwrap();
        let run = |args: &[&str]| {
            let mut command = git_command(&source, config.path());
            command.args(args);
            git_output(&mut command, 16 * 1024).unwrap()
        };
        run(&[
            "init",
            "--quiet",
            &format!("--template={}", template.display()),
        ]);
        std::fs::write(source.join("LICENSE"), b"upstream license\n").unwrap();
        let file = Path::new(PATCHABLE[2]);
        std::fs::create_dir_all(source.join(file).parent().unwrap()).unwrap();
        std::fs::write(source.join(file), b"original\n").unwrap();
        std::fs::write(source.join("packages/rust/run.sh"), b"upstream script not executed\n")
            .unwrap();
        run(&["add", "."]);
        run(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ]);
        let revision = String::from_utf8(run(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        let vendor = root.path().join("vendor");
        std::fs::create_dir_all(vendor.join("patches")).unwrap();
        std::fs::create_dir_all(vendor.join("opentui").join(file).parent().unwrap()).unwrap();
        std::fs::write(vendor.join("opentui/LICENSE"), b"upstream license\n").unwrap();
        std::fs::write(vendor.join("opentui").join(file), b"modified\n").unwrap();
        std::fs::write(
            vendor.join("patches/opentui.patch"),
            format!(
                "--- a/{}\n+++ b/{}\n@@ -1 +1 @@\n-original\n+modified\n",
                file.display(),
                file.display()
            ),
        )
        .unwrap();
        let pin = Pin {
            schema: 2,
            repository: "https://github.com/anomalyco/opentui".into(),
            revision,
            paths: vec!["LICENSE".into(), "packages/rust".into()],
            patches: vec![crate::vendor_stack::fixture_patch("patches/opentui.patch")],
            patched_files: BTreeSet::from([file.to_owned()]),
            omitted_files: BTreeMap::from([(
                "packages/rust/run.sh".into(),
                "Upstream-only orchestration".into(),
            )]),
        };
        (root, pin)
    }

    #[test]
    fn committed_source_reproduces_vendor_ignoring_dirty_worktree_and_local_attributes() {
        let (root, pin) = fixture();
        let source = root.path().join("source");
        verify(&pin, &root.path().join("vendor"), &source).unwrap();
        std::fs::write(source.join(PATCHABLE[2]), b"dirty content must be ignored").unwrap();
        std::fs::create_dir_all(source.join(".git/info")).unwrap();
        std::fs::write(source.join(".git/info/attributes"), b"* export-ignore\n").unwrap();
        verify(&pin, &root.path().join("vendor"), &source).unwrap();
    }

    #[test]
    fn pinned_snapshot_is_independent_of_checkout_head() {
        let (root, pin) = fixture();
        let source = root.path().join("source");
        std::fs::write(source.join(PATCHABLE[2]), b"new upstream revision\n").unwrap();
        let config = tempfile::NamedTempFile::new().unwrap();
        let mut stage = git_command(&source, config.path());
        stage.args(["add", "."]);
        git_output(&mut stage, 16 * 1024).unwrap();
        let mut commit = git_command(&source, config.path());
        commit.args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "--quiet",
            "-m",
            "new upstream",
        ]);
        git_output(&mut commit, 16 * 1024).unwrap();
        verify(&pin, &root.path().join("vendor"), &source).unwrap();
    }

    #[test]
    fn wrong_revision_and_vendor_drift_fail_closed() {
        let (root, mut pin) = fixture();
        let source = root.path().join("source");
        let revision = pin.revision.clone();
        pin.revision = "0".repeat(40);
        assert!(verify(&pin, &root.path().join("vendor"), &source).is_err());
        pin.revision = revision;
        std::fs::write(root.path().join("vendor/opentui").join(PATCHABLE[2]), b"tampered").unwrap();
        assert!(verify(&pin, &root.path().join("vendor"), &source).is_err());
    }

    #[test]
    fn extra_files_stale_patch_and_reintroduced_omissions_fail_closed() {
        let (root, pin) = fixture();
        let source = root.path().join("source");
        let vendor = root.path().join("vendor");
        std::fs::write(vendor.join("opentui/extra"), b"extra").unwrap();
        assert!(verify(&pin, &vendor, &source).is_err());
        std::fs::remove_file(vendor.join("opentui/extra")).unwrap();
        std::fs::write(vendor.join("opentui/packages/rust/run.sh"), b"unexpected script").unwrap();
        assert!(verify(&pin, &vendor, &source).is_err());
        std::fs::remove_file(vendor.join("opentui/packages/rust/run.sh")).unwrap();
        std::fs::write(vendor.join("patches/opentui.patch"), b"stale patch").unwrap();
        assert!(verify(&pin, &vendor, &source).is_err());
    }

    #[test]
    fn sparse_selection_and_exclusion_inventory_are_validated() {
        let (_, mut pin) = fixture();
        pin.paths.push("packages/native".into());
        assert!(validate(&pin).is_err());
        pin.paths.pop();
        pin.omitted_files.insert(PATCHABLE[0].into(), "Hide source".into());
        assert!(validate(&pin).is_err());
        pin.omitted_files.remove(Path::new(PATCHABLE[0]));
        pin.omitted_files.insert("packages/rust/run.sh".into(), String::new());
        assert!(validate(&pin).is_err());
        pin.omitted_files.clear();
        pin.paths.push("packages/rust".into());
        assert!(validate(&pin).is_err());
    }

    #[test]
    fn reviewed_keyboard_session_and_color_paths_do_not_allow_unrelated_binding_changes() {
        let (_, mut pin) = fixture();
        pin.patched_files.extend(PATCHABLE[3..].iter().map(PathBuf::from));
        validate(&pin).unwrap();
        pin.patched_files
            .insert("packages/rust/crates/opentui/src/input.rs".into());
        assert!(validate(&pin).is_err());
    }
}
