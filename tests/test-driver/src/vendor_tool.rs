//! Source-only vendor upgrade preparation. Downloaded source is never executed.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::process::{self, Limits};
use crate::vendor::{Files, git_command, read_bounded, relative, tree};
use crate::vendor_stack::{Patch, apply_patches, validate_patches};

fn workspace() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap()
}
fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&read_bounded(path)?)?)
}
fn save_json(path: &Path, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    std::fs::write(path, bytes)?;
    Ok(())
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().with_context(|| format!("Missing {key}"))
}
fn token(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() &&
            value.len() < 128 &&
            value.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "Invalid version or revision"
    );
    Ok(())
}
fn patches(value: &Value) -> Result<Vec<Patch>> {
    let patches: Vec<Patch> = serde_json::from_value(value["patches"].clone())?;
    validate_patches(&patches)?;
    Ok(patches)
}
fn excluded(value: &Value, key: &str) -> Result<BTreeMap<PathBuf, String>> {
    let result: BTreeMap<PathBuf, String> =
        serde_json::from_value(value.get(key).cloned().unwrap_or_else(|| json!({})))?;
    for path in result.keys() {
        relative(path)?;
    }
    Ok(result)
}
fn write_tree(root: &Path, files: &Files) -> Result<()> {
    std::fs::create_dir_all(root)?;
    for (path, bytes) in files {
        relative(path)?;
        let destination = root.join(path);
        std::fs::create_dir_all(destination.parent().context("No parent")?)?;
        std::fs::write(destination, bytes)?;
    }
    Ok(())
}
fn run(command: &mut Command, seconds: u64) -> Result<()> {
    ensure!(
        cfg!(any(target_os = "linux", target_os = "macos")),
        "Automatic source acquisition currently requires Linux or macOS process ownership; supply --archives and --source for offline Windows operation"
    );
    let result = process::run(command, &Limits {
        timeout: Duration::from_secs(seconds),
        output_bytes: 1024 * 1024,
        ..Default::default()
    })?;
    ensure!(
        result.successful(),
        "Subprocess failed or exceeded its deadline; current vendor sources were not changed"
    );
    Ok(())
}
fn download(url: &str, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination.parent().context("No cache parent")?)?;
    if destination.is_file() {
        return Ok(());
    }
    let temp = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    run(
        Command::new("curl")
            .args([
                "--disable",
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "5",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "--max-filesize",
                "16777216",
                "--output",
            ])
            .arg(temp.path())
            .arg(url),
        130,
    )?;
    temp.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(())
}
fn acquire_matrix(inventory: &Value, cache: &Path) -> Result<()> {
    for krate in inventory["crates"].as_array().context("Missing crates")? {
        let name = string(krate, "name")?;
        let version = string(krate, "version")?;
        token(name)?;
        token(version)?;
        let filename = format!("{name}-{version}.crate");
        download(
            &format!("https://static.crates.io/crates/{name}/{filename}"),
            &cache.join(filename),
        )?;
    }
    Ok(())
}
fn acquire_opentui(revision: &str, cache: &Path) -> Result<PathBuf> {
    ensure!(
        revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Expected full 40-character commit"
    );
    let source = cache.join(format!("opentui-{revision}"));
    if !source.exists() {
        std::fs::create_dir_all(cache)?;
        let stage = tempfile::tempdir_in(cache)?;
        let config = tempfile::NamedTempFile::new()?;
        let template = tempfile::tempdir_in(cache)?;
        let mut initialize = git_command(stage.path(), config.path());
        initialize
            .args(["init", "--quiet", "--bare"])
            .arg(format!("--template={}", template.path().display()))
            .arg(stage.path());
        run(&mut initialize, 30)?;
        let mut fetch = git_command(stage.path(), config.path());
        fetch.args([
            "-c",
            "credential.helper=",
            "-c",
            "core.hooksPath=",
            "fetch",
            "--quiet",
            "--depth=1",
            "https://github.com/anomalyco/opentui",
            revision,
        ]);
        run(&mut fetch, 180)?;
        let mut pin = git_command(stage.path(), config.path());
        pin.args(["update-ref", "HEAD", revision]);
        run(&mut pin, 30)?;
        std::fs::rename(stage.path(), &source)?;
    }
    Ok(source)
}
fn matrix_original(krate: &Value, archives: &Path, check_hash: bool) -> Result<(Files, String)> {
    let name = string(krate, "name")?;
    let version = string(krate, "version")?;
    token(name)?;
    token(version)?;
    let prefix = format!("{name}-{version}");
    let path = archives.join(format!("{prefix}.crate"));
    ensure!(
        std::fs::symlink_metadata(&path)?.file_type().is_file() &&
            std::fs::metadata(&path)?.len() <= 16 * 1024 * 1024,
        "Invalid crate archive"
    );
    let bytes = std::fs::read(path)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if check_hash {
        ensure!(krate["sha256"] == digest, "Crate archive checksum mismatch");
    }
    let mut reviewed = krate.clone();
    reviewed["sha256"] = json!(digest);
    let typed: crate::vendor_sdk::Crate = serde_json::from_value(reviewed)?;
    let files = crate::vendor_sdk::original(&typed, archives)?;
    Ok((files, digest))
}
fn opentui_original(pin: &Value, source: &Path) -> Result<Files> {
    let pin: crate::vendor_opentui::Pin = serde_json::from_value(pin.clone())?;
    crate::vendor_opentui::original(&pin, source)
}

fn entries<'a>(target: &str, manifest: &'a Value) -> Result<Vec<&'a Value>> {
    if target == "matrix" {
        Ok(manifest["crates"].as_array().context("Missing crates")?.iter().collect())
    } else {
        Ok(vec![manifest])
    }
}
fn name<'a>(target: &str, item: &'a Value) -> Result<&'a str> {
    if target == "opentui" {
        Ok("opentui")
    } else {
        string(item, "name")
    }
}
fn manifest_name(target: &str) -> &'static str {
    if target == "matrix" {
        "patches.json"
    } else {
        "opentui-pin.json"
    }
}
fn changed(a: &Files, b: &Files) -> BTreeSet<PathBuf> {
    a.keys()
        .chain(b.keys())
        .filter(|p| a.get(*p) != b.get(*p))
        .cloned()
        .collect()
}

pub fn entry() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    execute(workspace(), &args)
}
pub fn execute(root: &Path, args: &[String]) -> Result<()> {
    let Some(command) = args.first().map(String::as_str) else {
        help();
        return Ok(());
    };
    if matches!(command, "help" | "--help" | "-h") {
        help();
        return Ok(());
    }
    let mut options = BTreeMap::new();
    let mut positional = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--fetch" {
            ensure!(options.insert(arg.clone(), String::new()).is_none(), "Duplicate option");
        } else if arg.starts_with("--") {
            ensure!(
                [
                    "--archives",
                    "--source",
                    "--output",
                    "--version",
                    "--revision",
                    "--candidate"
                ]
                .contains(&arg.as_str()),
                "Unknown option"
            );
            index += 1;
            let value = args.get(index).context("Missing option value")?;
            ensure!(
                !value.starts_with("--") && options.insert(arg.clone(), value.clone()).is_none(),
                "Invalid or duplicate option"
            );
        } else {
            positional.push(arg.as_str());
        }
        index += 1;
    }
    let vendor = root.join("vendor");
    let cache = root.join("target/vendor-cache");
    let target = positional.first().copied();
    ensure!(positional.len() <= 1, "Too many arguments");
    if let Some(target) = target {
        ensure!(["matrix", "opentui"].contains(&target), "Expected matrix or opentui");
    }
    let preparation_generation = if command == "prepare" {
        Some(generation(&vendor, target.context("Expected prepare target")?)?)
    } else {
        None
    };
    let matrix = read_json(&vendor.join("patches.json"))?;
    let opentui = read_json(&vendor.join("opentui-pin.json"))?;
    let archives = options
        .get("--archives")
        .map(PathBuf::from)
        .unwrap_or_else(|| cache.join("archives"));
    let source = options.get("--source").map(PathBuf::from);
    match command {
        "status" => {
            ensure!(options.is_empty() && target.is_none(), "status accepts no options");
            for item in entries("matrix", &matrix)? {
                println!(
                    "{} {}: {} ordered patches",
                    string(item, "name")?,
                    string(item, "version")?,
                    patches(item)?.len()
                );
                for patch in patches(item)? {
                    println!("  {}: {}", patch.id, patch.description);
                }
            }
            println!(
                "opentui {}: {} ordered patches",
                string(&opentui, "revision")?,
                patches(&opentui)?.len()
            );
            for patch in patches(&opentui)? {
                println!("  {}: {}", patch.id, patch.description);
            }
            let native = read_json(&vendor.join("opentui-native.json"))?;
            println!(
                "OpenTUI native {} (platform archives checksum-pinned)",
                string(&native, "version")?
            );
        },
        "verify" => {
            if options.contains_key("--fetch") {
                if target != Some("opentui") {
                    acquire_matrix(&matrix, &archives)?;
                }
                if target != Some("matrix") && source.is_none() {
                    acquire_opentui(string(&opentui, "revision")?, &cache)?;
                }
            }
            if target != Some("opentui") {
                crate::vendor_sdk::verify_matrix(&vendor, &archives)?;
            }
            if target != Some("matrix") {
                let source = source.unwrap_or_else(|| {
                    cache.join(format!(
                        "opentui-{}",
                        opentui["revision"].as_str().unwrap_or_default()
                    ))
                });
                crate::vendor_opentui::verify_opentui(&vendor, &source)?;
                verify_native(&vendor)?;
                let native = read_json(&vendor.join("opentui-native.json"))?;
                let version = string(&native, "version")?;
                let workspace_manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
                ensure!(
                    workspace_manifest.lines().any(|line| {
                        line.starts_with("opentui = {") &&
                            line.contains(&format!("version = \"={version}\""))
                    }),
                    "Root OpenTUI Cargo requirement differs from the binding/native pin; update it and Cargo.lock as part of the upgrade"
                );
            }
            println!("PASS: selected vendor sources reproduce exactly");
        },
        "prepare" => {
            let target = target.context("Expected prepare matrix or opentui")?;
            let mut manifest = if target == "matrix" { matrix } else { opentui };
            if target == "matrix" {
                if !options.contains_key("--archives") {
                    acquire_matrix(&manifest, &archives)?;
                }
                let version = options.get("--version").context("Expected --version")?;
                token(version)?;
                for item in manifest["crates"].as_array_mut().unwrap() {
                    item["version"] = json!(version);
                }
                if !options.contains_key("--archives") {
                    acquire_matrix(&manifest, &archives)?;
                }
            } else {
                if source.is_none() {
                    acquire_opentui(string(&manifest, "revision")?, &cache)?;
                }
                let revision = options.get("--revision").context("Expected --revision")?;
                ensure!(
                    revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Expected full commit"
                );
                manifest["revision"] = json!(revision);
            }
            let source = if target == "opentui" {
                Some(match source {
                    Some(p) => p,
                    None => acquire_opentui(string(&manifest, "revision")?, &cache)?,
                })
            } else {
                None
            };
            ensure!(
                preparation_generation.as_deref() == Some(generation(&vendor, target)?.as_str()),
                "Active vendor generation changed during acquisition; prepare again"
            );
            let output = match options.get("--output") {
                Some(p) => {
                    let p = PathBuf::from(p);
                    ensure!(!p.exists(), "Output must not exist");
                    check_output(root, &p, source.as_deref())?;
                    std::fs::create_dir_all(&p)?;
                    p
                },
                None => {
                    let parent = root.join("target/vendor-upgrades");
                    std::fs::create_dir_all(&parent)?;
                    tempfile::Builder::new().prefix(target).tempdir_in(parent)?.keep()
                },
            };
            prepare(
                &vendor,
                target,
                manifest,
                &archives,
                source.as_deref(),
                &output,
                preparation_generation.as_deref().unwrap(),
            )?;
            println!("Candidate: {}", output.display());
            println!(
                "Review source, port conflicting patches, then refresh and import this candidate. Current sources are unchanged."
            );
        },
        "replay" => {
            let target = target.context("Expected target")?;
            let candidate =
                PathBuf::from(options.get("--candidate").context("Expected --candidate DIR")?);
            replay(target, &candidate)?;
        },
        "refresh" | "import" => {
            let target = target.context("Expected target")?;
            let candidate =
                PathBuf::from(options.get("--candidate").context("Expected --candidate DIR")?);
            if command == "refresh" {
                refresh(target, &candidate)?;
                println!("Refreshed candidate patch inventory; review its diff before import");
            } else {
                import(&vendor, target, &candidate)?;
                println!(
                    "Imported validated candidate; update Cargo.lock/version requirements and run behavioral checks before committing"
                );
            }
        },
        _ => bail!("Unknown vendor command"),
    }
    Ok(())
}
fn help() {
    println!(
        "cargo vendor-tool status\ncargo vendor-tool verify [matrix|opentui] [--fetch] [--archives DIR] [--source DIR]\ncargo vendor-tool prepare matrix --version VERSION [--archives DIR] [--output NEW_DIR]\ncargo vendor-tool prepare opentui --revision COMMIT [--source DIR] [--output NEW_DIR]\ncargo vendor-tool replay matrix|opentui --candidate DIR\ncargo vendor-tool refresh matrix|opentui --candidate DIR\ncargo vendor-tool import matrix|opentui --candidate DIR"
    );
}
fn generation(vendor: &Path, target: &str) -> Result<String> {
    let manifest = read_json(&vendor.join(manifest_name(target)))?;
    let mut digest = Sha256::new();
    digest.update(read_bounded(&vendor.join(manifest_name(target)))?);
    if target == "opentui" {
        digest.update(read_bounded(&vendor.join("opentui-native.json"))?);
    }
    for item in entries(target, &manifest)? {
        for (path, data) in tree(&vendor.join(name(target, item)?), &BTreeMap::new())? {
            digest.update(path.to_string_lossy().as_bytes());
            digest.update([0]);
            digest.update((data.len() as u64).to_le_bytes());
            digest.update(data);
        }
        for patch in patches(item)? {
            digest.update(patch.path.to_string_lossy().as_bytes());
            digest.update(read_bounded(&vendor.join(patch.path))?);
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn check_output(root: &Path, output: &Path, reference: Option<&Path>) -> Result<()> {
    let absolute = if output.is_absolute() {
        output.to_path_buf()
    } else {
        std::env::current_dir()?.join(output)
    };
    ensure!(
        absolute
            .components()
            .all(|part| !matches!(part, std::path::Component::ParentDir)),
        "Output path must not contain parent traversal"
    );
    let mut ancestor = absolute.as_path();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        suffix.push(ancestor.file_name().context("Invalid output path")?.to_owned());
        ancestor = ancestor.parent().context("Invalid output parent")?;
    }
    let mut resolved = ancestor.canonicalize()?;
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    let vendor = root.join("vendor").canonicalize()?;
    ensure!(
        !resolved.starts_with(&vendor) && !vendor.starts_with(&resolved),
        "Candidate output must be outside active vendor sources"
    );
    if let Some(reference) = reference {
        let reference = reference.canonicalize()?;
        ensure!(
            !resolved.starts_with(&reference) && !reference.starts_with(&resolved),
            "Candidate output must not overlap reference source"
        );
    }
    Ok(())
}
fn prepare(
    vendor: &Path,
    target: &str,
    mut manifest: Value,
    archives: &Path,
    source: Option<&Path>,
    output: &Path,
    expected_base: &str,
) -> Result<()> {
    ensure!(
        generation(vendor, target)? == expected_base,
        "Active vendor generation changed before preparation; prepare again"
    );
    let base_generation = expected_base.to_owned();
    let candidate = output.join("vendor");
    std::fs::create_dir(&candidate)?;
    upstream_report(vendor, target, &manifest, archives, source, output)?;
    let mut conflicts = Vec::new();
    let items = if target == "matrix" {
        manifest["crates"].as_array_mut().context("Missing crates")?
    } else {
        // use separate wrapping below
        return prepare_opentui(
            vendor,
            manifest,
            source.context("Missing source")?,
            output,
            &base_generation,
        );
    };
    for item in items {
        let name = string(item, "name")?.to_owned();
        let (original, digest) = matrix_original(item, archives, false)?;
        item["sha256"] = json!(digest);
        let archive = format!("{}-{}.crate", name, string(item, "version")?);
        std::fs::create_dir_all(output.join("archives"))?;
        std::fs::copy(archives.join(&archive), output.join("archives").join(archive))?;
        prepare_item(vendor, &candidate, &name, item, &original, &mut conflicts)?;
    }
    save_json(&candidate.join(manifest_name(target)), &manifest)?;
    finish_prepare(vendor, target, output, &conflicts, &base_generation)
}
fn prepare_opentui(
    vendor: &Path,
    manifest: Value,
    source: &Path,
    output: &Path,
    base_generation: &str,
) -> Result<()> {
    let candidate = output.join("vendor");
    let original = opentui_original(&manifest, source)?;
    let mut conflicts = Vec::new();
    prepare_item(vendor, &candidate, "opentui", &manifest, &original, &mut conflicts)?;
    // Preserve a self-contained, exact source tree snapshot for refresh. Import additionally
    // verifies these bytes against the committed source objects, never against dirty files.
    save_json(&candidate.join(manifest_name("opentui")), &manifest)?;
    std::fs::copy(vendor.join("opentui-native.json"), candidate.join("opentui-native.json"))?;
    let metadata = json!({"source":source.canonicalize()?});
    save_json(&output.join("source.json"), &metadata)?;
    finish_prepare(vendor, "opentui", output, &conflicts, base_generation)
}
fn upstream_report(
    vendor: &Path,
    target: &str,
    next: &Value,
    archives: &Path,
    source: Option<&Path>,
    output: &Path,
) -> Result<()> {
    let previous = read_json(&vendor.join(manifest_name(target)))?;
    let mut before = Files::new();
    let mut after = Files::new();
    let mut report = String::from("# Upstream change review\n\n");
    let mut complete = true;
    let prior = entries(target, &previous)?;
    for (index, item) in entries(target, next)?.iter().enumerate() {
        let name = name(target, item)?;
        let old = prior.get(index).context("Upstream target inventory changed")?;
        let field = if target == "matrix" {
            "version"
        } else {
            "revision"
        };
        report.push_str(&format!("- {name}: {} → {}\n", string(old, field)?, string(item, field)?));
        let old_files = if target == "matrix" {
            matrix_original(old, archives, true).map(|v| v.0)
        } else {
            opentui_original(old, source.context("Missing reference")?).or_else(|original_error| {
                let old_cache = vendor
                    .parent()
                    .context("Missing workspace")?
                    .join("target/vendor-cache")
                    .join(format!("opentui-{}", string(old, "revision")?));
                if old_cache.exists() {
                    opentui_original(old, &old_cache)
                } else {
                    Err(original_error)
                }
            })
        };
        let new_files = if target == "matrix" {
            matrix_original(item, archives, false)?.0
        } else {
            opentui_original(item, source.context("Missing reference")?)?
        };
        match old_files {
            Ok(old_files) => {
                let changes = changed(&old_files, &new_files);
                report.push_str(&format!("  {} upstream files changed.\n", changes.len()));
                for path in &changes {
                    report.push_str(&format!("  - {}\n", path.display()));
                }
                for (path, bytes) in old_files {
                    before.insert(PathBuf::from(name).join(path), bytes);
                }
                for (path, bytes) in new_files {
                    after.insert(PathBuf::from(name).join(path), bytes);
                }
            },
            Err(_) => {
                complete = false;
                report.push_str("  Previous pristine source is unavailable in supplied archives/reference; review upstream release notes and compare against the previous pinned source explicitly.\n");
            },
        }
    }
    if complete {
        std::fs::write(output.join("UPSTREAM.diff"), diff(&before, &after)?)?;
        report.push_str(
            "\nUPSTREAM.diff compares pristine old and new selected sources, before Ode patches.\n",
        );
    }
    report.push_str("\nReview public API/dependency changes, every local patch and upstream replacement, Cargo requirements/lockfile, and the documented behavioral test matrix. For OpenTUI also review source selections, generated fixtures, native release hashes and header/ABI compatibility; serialize native builds.\n");
    std::fs::write(output.join("UPSTREAM.md"), report)?;
    Ok(())
}
fn prepare_item(
    vendor: &Path,
    candidate: &Path,
    name: &str,
    item: &Value,
    original: &Files,
    conflicts: &mut Vec<String>,
) -> Result<()> {
    token(name)?;
    let root = candidate.join(name);
    write_tree(&root, original)?;
    for patch in patches(item)? {
        let destination = candidate.join(&patch.path);
        std::fs::create_dir_all(destination.parent().unwrap())?;
        std::fs::write(destination, read_bounded(&vendor.join(&patch.path))?)?;
    }
    let stack = patches(item)?;
    for patch in &stack {
        if apply_patches(&root, candidate, std::slice::from_ref(patch)).is_err() {
            conflicts.push(format!("{name}: {} conflicts; this and later patches were not applied. Port candidate patch files, then rebuild candidate source by applying the complete stack before refresh.",patch.id));
            break;
        }
    }
    // Packaging-only files remain available, but do not enter patch generation.
    for path in excluded(item, "excluded_files")?.keys() {
        if let Ok(bytes) = read_bounded(&vendor.join(name).join(path)) {
            std::fs::write(root.join(path), bytes)?;
        }
    }
    Ok(())
}
fn finish_prepare(
    vendor: &Path,
    target: &str,
    output: &Path,
    conflicts: &[String],
    base_generation: &str,
) -> Result<()> {
    ensure!(
        generation(vendor, target)? == base_generation,
        "Active vendor generation changed during preparation; discard candidate and prepare again"
    );
    save_json(
        &output.join("candidate.json"),
        &json!({"schema":1,"target":target,"base_generation":base_generation,"refreshed":false,"conflicts":conflicts}),
    )?;
    std::fs::write(
        output.join("REVIEW.md"),
        format!(
            "# Vendor upgrade candidate\n\nTarget: {target}\n\n{}\n\nReview upstream changes and patch rationale. Edit candidate vendor sources and, if necessary, port the existing ordered patch files. Refresh requires every existing patch to apply; it never discards a conflicting patch. Source verification does not replace behavioral tests. OpenTUI native pin/header compatibility must be reviewed separately before import. Cargo requirements and Cargo.lock remain an explicit reviewed follow-up.\n",
            if conflicts.is_empty() {
                "All existing patches applied.".to_owned()
            } else {
                conflicts.join("\n\n")
            }
        ),
    )?;
    Ok(())
}
/// Rebuild candidate sources after porting the ordered patches. Keep the previous
/// candidate vendor snapshot so manually resolved source edits can be recovered.
fn replay(target: &str, candidate: &Path) -> Result<()> {
    let mut metadata = candidate_meta(target, candidate)?;
    let vendor = candidate.join("vendor");
    let manifest = read_json(&vendor.join(manifest_name(target)))?;
    let transaction = tempfile::Builder::new().prefix("replay-").tempdir_in(candidate)?;
    let staged = transaction.path().join("vendor");
    write_tree(&staged, &tree(&vendor, &BTreeMap::new())?)?;
    for item in entries(target, &manifest)? {
        let name = name(target, item)?;
        ensure!(
            matches!(name, "matrix-sdk" | "matrix-sdk-sqlite" | "opentui"),
            "Unknown maintained component"
        );
        let original = original_for(target, item, candidate)?;
        let destination = staged.join(name);
        let exclusions = excluded(item, "excluded_files")?;
        let mut packaging = Files::new();
        for path in exclusions.keys() {
            if let Some(bytes) = tree(&vendor.join(name), &BTreeMap::new())?.get(path) {
                packaging.insert(path.clone(), bytes.clone());
            }
        }
        std::fs::remove_dir_all(&destination)?;
        write_tree(&destination, &original)?;
        apply_patches(&destination, &staged, &patches(item)?)
            .context("Port the conflicting candidate patch and replay again; candidate source was not changed")?;
        write_tree(&destination, &packaging)?;
    }
    metadata["refreshed"] = json!(false);
    metadata["conflicts"] = json!([]);
    save_json(&candidate.join("candidate.json"), &metadata)?;
    let previous = transaction.path().join("previous-vendor");
    std::fs::rename(&vendor, &previous)?;
    if let Err(error) = std::fs::rename(&staged, &vendor) {
        let restored = std::fs::rename(&previous, &vendor);
        let recovery = transaction.keep();
        bail!(
            "Candidate replay activation failed: {error}; rollback: {restored:?}. Recovery snapshot retained at {}",
            recovery.display()
        );
    }
    let recovery = transaction.keep();
    println!(
        "Replayed complete candidate patch stack. Previous candidate sources: {}",
        recovery.join("previous-vendor").display()
    );
    Ok(())
}

fn original_for(target: &str, item: &Value, candidate: &Path) -> Result<Files> {
    if target == "matrix" {
        Ok(matrix_original(item, &candidate.join("archives"), true)?.0)
    } else {
        let meta = read_json(&candidate.join("source.json"))?;
        opentui_original(item, Path::new(string(&meta, "source")?))
    }
}
fn diff(original: &Files, desired: &Files) -> Result<Vec<u8>> {
    if original == desired {
        return Ok(Vec::new());
    }
    let temp = tempfile::tempdir()?;
    write_tree(&temp.path().join("a"), original)?;
    write_tree(&temp.path().join("b"), desired)?;
    let config = tempfile::NamedTempFile::new()?;
    let mut command = git_command(temp.path(), config.path());
    command.args([
        "diff",
        "--no-index",
        "--no-ext-diff",
        "--no-textconv",
        "--binary",
        "--src-prefix=",
        "--dst-prefix=",
        "--",
        "a",
        "b",
    ]);
    let output = tempfile::NamedTempFile::new()?;
    command
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(output.reopen()?);
    let mut child = command.spawn()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let result = (|| -> Result<()> {
        loop {
            ensure!(
                output.as_file().metadata()?.len() <= 8 * 1024 * 1024,
                "Source diff exceeds bound"
            );
            if let Some(status) = child.try_wait()? {
                ensure!(status.code() == Some(1), "Git source diff failed");
                break;
            }
            ensure!(std::time::Instant::now() < deadline, "Git source diff exceeded deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result?;
    read_bounded(output.path())
}
fn candidate_meta(target: &str, candidate: &Path) -> Result<Value> {
    let metadata = read_json(&candidate.join("candidate.json"))?;
    ensure!(
        metadata["schema"] == 1 && metadata["target"] == target,
        "Wrong candidate target/schema"
    );
    Ok(metadata)
}
fn refresh(target: &str, candidate: &Path) -> Result<()> {
    let mut metadata = candidate_meta(target, candidate)?;
    let vendor = candidate.join("vendor");
    let mut manifest = read_json(&vendor.join(manifest_name(target)))?;
    let mut wrapped = if target == "matrix" {
        manifest["crates"].as_array().context("Missing crates")?.clone()
    } else {
        vec![manifest.clone()]
    };
    // Compute all outputs before touching metadata or patches. A failed refresh leaves the
    // previous candidate generation intact; import always re-verifies it.
    let mut outputs = Vec::new();
    for item in &mut wrapped {
        let name = name(target, item)?.to_owned();
        let original = original_for(target, item, candidate)?;
        let exclusions = excluded(
            item,
            if target == "matrix" {
                "excluded_files"
            } else {
                "omitted_files"
            },
        )?;
        let desired = tree(&vendor.join(&name), &exclusions)?;
        let allowed: BTreeSet<PathBuf> = serde_json::from_value(item["patched_files"].clone())?;
        let changes = changed(&original, &desired);
        ensure!(
            changes.is_subset(&allowed),
            "New source paths require explicit review in candidate patched_files inventory before refresh"
        );
        let mut stack = patches(item)?;
        let adjustment = if stack.last().is_some_and(|p| p.id == "local-adjustments") {
            stack.pop()
        } else {
            None
        };
        let base = tempfile::tempdir()?;
        write_tree(base.path(), &original)?;
        apply_patches(base.path(),&vendor,&stack).context("Port conflicting candidate patch files before refreshing; existing behavior patches are never silently replaced")?;
        let patched = tree(base.path(), &BTreeMap::new())?;
        let bytes = diff(&patched, &desired)?;
        if !bytes.is_empty() {
            let path = PathBuf::from(format!("patches/{name}/99-local-adjustments.patch"));
            stack.push(adjustment.unwrap_or(Patch {
                id: "local-adjustments".into(),
                path: path.clone(),
                description:
                    "Reviewed local source adjustments after the existing behavior patches".into(),
                rationale: "TODO: explain why these additional changes are needed".into(),
                upstream: crate::vendor_stack::Upstream {
                    status: "local".into(),
                    reference: "Not submitted; review for upstream contribution".into(),
                },
                remove_when: "TODO: state when these changes can be removed".into(),
                tests: vec!["TODO: name the actual behavioral tests covering these changes".into()],
            }));
            outputs.push((vendor.join(path), bytes));
        }
        validate_patches(&stack)?;
        item["patches"] = serde_json::to_value(stack)?;
        item["patched_files"] = serde_json::to_value(changes)?;
    }
    if target == "matrix" {
        manifest["crates"] = json!(wrapped);
    } else {
        manifest = wrapped.remove(0);
    }
    let transaction = tempfile::Builder::new().prefix("refresh-").tempdir_in(candidate)?;
    let staged_vendor = transaction.path().join("vendor");
    write_tree(&staged_vendor, &tree(&vendor, &BTreeMap::new())?)?;
    for (path, bytes) in outputs {
        let staged_path = staged_vendor.join(path.strip_prefix(&vendor)?);
        std::fs::create_dir_all(staged_path.parent().unwrap())?;
        std::fs::write(staged_path, bytes)?;
    }
    save_json(&staged_vendor.join(manifest_name(target)), &manifest)?;
    if target == "matrix" {
        std::fs::create_dir(transaction.path().join("archives"))?;
        for item in entries(target, &manifest)? {
            let archive = format!("{}-{}.crate", string(item, "name")?, string(item, "version")?);
            std::fs::copy(
                candidate.join("archives").join(&archive),
                transaction.path().join("archives").join(archive),
            )?;
        }
    } else {
        std::fs::copy(candidate.join("source.json"), transaction.path().join("source.json"))?;
    }
    validate_candidate(target, transaction.path())?;
    metadata["refreshed"] = json!(true);
    save_json(&transaction.path().join("candidate.json"), &metadata)?;
    let backup = transaction.path().join("backup");
    std::fs::create_dir(&backup)?;
    if let Err(error) = activate(candidate, transaction.path(), &backup, &[
        "vendor".into(),
        "candidate.json".into(),
    ]) {
        let recovery = transaction.keep();
        bail!(
            "Candidate refresh activation failed: {error:#}; recovery retained at {}",
            recovery.display()
        );
    }
    Ok(())
}
fn validate_candidate(target: &str, candidate: &Path) -> Result<()> {
    let vendor = candidate.join("vendor");
    if target == "matrix" {
        crate::vendor_sdk::verify_matrix(&vendor, &candidate.join("archives"))
    } else {
        let source = read_json(&candidate.join("source.json"))?;
        crate::vendor_opentui::verify_opentui(&vendor, Path::new(string(&source, "source")?))?;
        verify_native(&vendor)
    }
}
fn import(vendor: &Path, target: &str, candidate: &Path) -> Result<()> {
    let lock_path = vendor
        .parent()
        .context("No vendor parent")?
        .join("target/vendor-workflow.lock");
    std::fs::create_dir_all(lock_path.parent().unwrap())?;
    let lock = std::fs::File::create(lock_path)?;
    lock.try_lock().context("Another vendor import is running")?;
    let metadata = candidate_meta(target, candidate)?;
    ensure!(metadata["refreshed"] == true, "Refresh and review candidate before import");
    ensure!(
        metadata["base_generation"] == generation(vendor, target)?,
        "Current vendor sources changed since preparation; prepare a new candidate rather than overwriting newer edits"
    );
    validate_candidate(target, candidate)?;
    let source = candidate.join("vendor");
    let manifest = read_json(&source.join(manifest_name(target)))?;
    for item in entries(target, &manifest)? {
        for patch in patches(item)? {
            ensure!(
                !patch.rationale.contains("TODO:") &&
                    !patch.remove_when.contains("TODO:") &&
                    !patch.tests.iter().any(|test| test.contains("TODO:")),
                "Complete new patch rationale, removal condition, and actual test metadata before import"
            );
        }
    }
    if target == "opentui" {
        verify_native(&source)?;
    }
    let transaction = tempfile::tempdir_in(vendor.parent().context("No vendor parent")?)?;
    let staged = transaction.path().join("staged");
    std::fs::create_dir(&staged)?;
    let backup = transaction.path().join("backup");
    std::fs::create_dir(&backup)?;
    let mut paths = vec![PathBuf::from(manifest_name(target))];
    if target == "opentui" {
        paths.push("opentui-native.json".into());
        std::fs::copy(source.join("opentui-native.json"), staged.join("opentui-native.json"))?;
    }
    for item in entries(target, &manifest)? {
        let name = name(target, item)?;
        token(name)?;
        paths.push(PathBuf::from(name));
        let patchdir = PathBuf::from(format!("patches/{name}"));
        paths.push(patchdir.clone());
        write_tree(&staged.join(name), &tree(&source.join(name), &BTreeMap::new())?)?;
        let mut files = Files::new();
        for patch in patches(item)? {
            ensure!(
                patch.path.starts_with(&patchdir),
                "Patch must stay in its target patch directory"
            );
            files.insert(
                patch.path.strip_prefix(&patchdir)?.to_path_buf(),
                read_bounded(&source.join(&patch.path))?,
            );
        }
        write_tree(&staged.join(patchdir), &files)?;
    }
    std::fs::copy(source.join(manifest_name(target)), staged.join(manifest_name(target)))?;
    if target == "matrix" {
        crate::vendor_sdk::verify_matrix(&staged, &candidate.join("archives"))?;
    } else {
        let reference = read_json(&candidate.join("source.json"))?;
        crate::vendor_opentui::verify_opentui(&staged, Path::new(string(&reference, "source")?))?;
        verify_native(&staged)?;
    }
    ensure!(
        metadata["base_generation"] == generation(vendor, target)?,
        "Active vendor generation changed while staging; import refused"
    );
    if let Err(error) = activate(vendor, &staged, &backup, &paths) {
        let retained = transaction.keep();
        return Err(error).with_context(|| {
            format!("Activation failed; recovery files retained at {}", retained.display())
        });
    }
    Ok(())
}
fn activate(vendor: &Path, staged: &Path, backup: &Path, paths: &[PathBuf]) -> Result<()> {
    let mut moved = Vec::new();
    let mut installed = Vec::new();
    let result = (|| -> Result<()> {
        for path in paths {
            relative(path)?;
            let destination = vendor.join(path);
            let old = backup.join(path);
            if let Some(parent) = old.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if destination.exists() {
                std::fs::rename(&destination, &old)?;
                moved.push(path.clone());
            }
            std::fs::create_dir_all(destination.parent().unwrap())?;
            std::fs::rename(staged.join(path), &destination)?;
            installed.push(path.clone());
        }
        Ok(())
    })();
    if result.is_err() {
        let mut failures = Vec::new();
        for path in installed.iter().rev() {
            let dest = vendor.join(path);
            let cleanup = if dest.is_dir() {
                std::fs::remove_dir_all(&dest)
            } else {
                std::fs::remove_file(&dest)
            };
            if cleanup.is_err() {
                failures.push(path.clone());
            }
        }
        for path in moved.iter().rev() {
            if std::fs::rename(backup.join(path), vendor.join(path)).is_err() {
                failures.push(path.clone());
            }
        }
        ensure!(
            failures.is_empty(),
            "Activation and rollback failed; recovery files must be retained at {}",
            backup.display()
        );
    }
    result
}
fn verify_native(vendor: &Path) -> Result<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Native {
        schema: u32,
        version: String,
        header_fnv1a64: String,
        archives: BTreeMap<String, String>,
    }
    let native: Native =
        serde_json::from_slice(&read_bounded(&vendor.join("opentui-native.json"))?)?;
    ensure!(native.schema == 1, "Unsupported OpenTUI native inventory schema");
    let components: Vec<_> = native.version.split('.').collect();
    ensure!(
        components.len() == 3 &&
            components
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "Expected native release major.minor.patch"
    );
    let hex = |value: &str, size| {
        value.len() == size &&
            value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    ensure!(hex(&native.header_fnv1a64, 16), "Invalid OpenTUI native header fingerprint");
    ensure!(
        native.archives.keys().map(String::as_str).collect::<BTreeSet<_>>() ==
            BTreeSet::from([
                "darwin-arm64",
                "darwin-x64",
                "linux-arm64",
                "linux-arm64-musl",
                "linux-x64",
                "linux-x64-musl",
                "windows-arm64",
                "windows-x64",
            ]),
        "Native inventory must cover all eight supported platforms"
    );
    ensure!(
        native.archives.values().all(|hash| hex(hash, 64)),
        "Invalid OpenTUI native archive SHA-256"
    );
    let manifest = std::fs::read_to_string(vendor.join("opentui/packages/rust/Cargo.toml"))?;
    ensure!(
        manifest
            .lines()
            .any(|line| line.trim() == format!("version = \"{}\"", native.version)),
        "OpenTUI binding/native versions disagree; review native pin with the binding upgrade"
    );
    let generated = std::fs::read_to_string(
        vendor.join("opentui/packages/rust/crates/opentui-sys/src/generated.rs"),
    )?;
    ensure!(
        generated.lines().any(|line| {
            line.trim() ==
                format!("pub const OPENTUI_HEADER_FNV1A64: u64 = 0x{};", native.header_fnv1a64)
        }),
        "OpenTUI generated header/native pin disagree"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run cargo vendor-tool verify --fetch first; disposable full-source round trip"]
    fn pinned_sources_prepare_replay_refresh_import_roundtrip() {
        let real = workspace();
        let archives = real.join("target/vendor-cache/archives");
        let pin = read_json(&real.join("vendor/opentui-pin.json")).unwrap();
        let source = real
            .join("target/vendor-cache")
            .join(format!("opentui-{}", string(&pin, "revision").unwrap()));
        assert!(archives.is_dir() && source.is_dir(), "Run cargo vendor-tool verify --fetch first");
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let before = tree(&real.join("vendor"), &BTreeMap::new()).unwrap();
        write_tree(&root.join("vendor"), &before).unwrap();
        std::fs::copy(real.join("Cargo.toml"), root.join("Cargo.toml")).unwrap();
        let matrix = read_json(&root.join("vendor/patches.json")).unwrap();
        for (target, selector, value, input_flag, input) in [
            (
                "matrix",
                "--version",
                string(&matrix["crates"][0], "version").unwrap(),
                "--archives",
                &archives,
            ),
            ("opentui", "--revision", string(&pin, "revision").unwrap(), "--source", &source),
        ] {
            let candidate = root.join(format!("{target}-candidate"));
            let args = [
                "prepare",
                target,
                selector,
                value,
                input_flag,
                input.to_str().unwrap(),
                "--output",
                candidate.to_str().unwrap(),
            ];
            execute(root, &args.map(str::to_owned)).unwrap();
            for command in ["replay", "refresh", "import"] {
                execute(
                    root,
                    &[command, target, "--candidate", candidate.to_str().unwrap()]
                        .map(str::to_owned),
                )
                .unwrap();
            }
        }
        execute(
            root,
            &[
                "verify",
                "--archives",
                archives.to_str().unwrap(),
                "--source",
                source.to_str().unwrap(),
            ]
            .map(str::to_owned),
        )
        .unwrap();
        let after = tree(&root.join("vendor"), &BTreeMap::new()).unwrap();
        // JSON serialization order may change, but metadata and every source/patch
        // byte must survive a no-op upgrade unchanged.
        assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>());
        for (path, bytes) in &before {
            if matches!(path.to_str(), Some("patches.json" | "opentui-pin.json")) {
                assert_eq!(
                    serde_json::from_slice::<Value>(bytes).unwrap(),
                    serde_json::from_slice::<Value>(&after[path]).unwrap()
                );
            } else {
                assert_eq!(bytes, &after[path], "{} changed", path.display());
            }
        }
    }
    #[test]
    fn generated_diff_replays_additions_deletions_and_binary_files() {
        let before = Files::from([
            (PathBuf::from("old"), b"gone\n".to_vec()),
            (PathBuf::from("code"), b"before\n".to_vec()),
            (PathBuf::from("binary"), vec![0, 1, 2]),
        ]);
        let after = Files::from([
            (PathBuf::from("new"), b"new\n".to_vec()),
            (PathBuf::from("code"), b"after\n".to_vec()),
            (PathBuf::from("binary"), vec![0, 2, 3]),
        ]);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("source");
        write_tree(&root, &before).unwrap();
        let patch = temp.path().join("change.patch");
        std::fs::write(&patch, diff(&before, &after).unwrap()).unwrap();
        crate::vendor::apply_patch(&root, &patch, false).unwrap();
        assert_eq!(tree(&root, &BTreeMap::new()).unwrap(), after);
    }
    #[test]
    fn partial_activation_rolls_back_and_preserves_previous_files() {
        let temp = tempfile::tempdir().unwrap();
        let vendor = temp.path().join("vendor");
        let staged = temp.path().join("staged");
        let backup = temp.path().join("backup");
        for root in [&vendor, &staged, &backup] {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(vendor.join("one"), b"old-one").unwrap();
        std::fs::write(vendor.join("two"), b"old-two").unwrap();
        std::fs::write(staged.join("one"), b"new-one").unwrap();
        assert!(activate(&vendor, &staged, &backup, &["one".into(), "two".into()]).is_err());
        assert_eq!(std::fs::read(vendor.join("one")).unwrap(), b"old-one");
        assert_eq!(std::fs::read(vendor.join("two")).unwrap(), b"old-two");
    }
    #[test]
    fn candidate_schema_and_target_are_checked_before_mutation() {
        let temp = tempfile::tempdir().unwrap();
        save_json(&temp.path().join("candidate.json"), &json!({"schema":1,"target":"matrix"}))
            .unwrap();
        assert!(candidate_meta("matrix", temp.path()).is_ok());
        assert!(candidate_meta("opentui", temp.path()).is_err());
        assert!(token("../../outside").is_err());
    }
    fn fixture() -> (tempfile::TempDir, Value, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let vendor = root.join("vendor");
        let archives = root.join("archives");
        std::fs::create_dir(&vendor).unwrap();
        std::fs::create_dir(&archives).unwrap();
        let mut crates = Vec::new();
        for name in ["matrix-sdk", "matrix-sdk-sqlite"] {
            let manifest = b"[features]\node-test = []\n";
            let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            let mut tar = tar::Builder::new(gzip);
            for (path, data) in [
                ("Cargo.toml", manifest.as_slice()),
                ("Cargo.toml.orig", manifest.as_slice()),
                ("code", b"before\n".as_slice()),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, format!("{name}-1.0.0/{path}"), data).unwrap();
            }
            let bytes = tar.into_inner().unwrap().finish().unwrap();
            std::fs::write(archives.join(format!("{name}-1.0.0.crate")), &bytes).unwrap();
            let source = vendor.join(name);
            std::fs::create_dir(&source).unwrap();
            for path in ["Cargo.toml", "Cargo.toml.orig"] {
                std::fs::write(source.join(path), manifest).unwrap();
            }
            std::fs::write(source.join("code"), b"after\n").unwrap();
            let patch =
                crate::vendor_stack::fixture_patch(&format!("patches/{name}/01-fixture.patch"));
            std::fs::create_dir_all(vendor.join(&patch.path).parent().unwrap()).unwrap();
            std::fs::write(
                vendor.join(&patch.path),
                b"--- a/code\n+++ b/code\n@@ -1 +1 @@\n-before\n+after\n",
            )
            .unwrap();
            crates.push(json!({"name":name,"version":"1.0.0","sha256":format!("{:x}",Sha256::digest(bytes)),"patches":[patch],"patched_files":["code"],"excluded_files":{},"features":["ode-test"]}));
        }
        let manifest = json!({"schema":2,"crates":crates});
        save_json(&vendor.join("patches.json"), &manifest).unwrap();
        (temp, manifest, archives)
    }
    #[test]
    fn complete_candidate_roundtrip_and_stale_import_refusal() {
        let (root, manifest, archives) = fixture();
        let vendor = root.path().join("vendor");
        let candidate = root.path().join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        let before = generation(&vendor, "matrix").unwrap();
        prepare(
            &vendor,
            "matrix",
            manifest,
            &archives,
            None,
            &candidate,
            &generation(&vendor, "matrix").unwrap(),
        )
        .unwrap();
        assert_eq!(generation(&vendor, "matrix").unwrap(), before);
        refresh("matrix", &candidate).unwrap();
        import(&vendor, "matrix", &candidate).unwrap();
        assert_eq!(generation(&vendor, "matrix").unwrap(), before);
        std::fs::write(vendor.join("matrix-sdk/code"), b"newer work\n").unwrap();
        assert!(import(&vendor, "matrix", &candidate).is_err());
        assert_eq!(std::fs::read(vendor.join("matrix-sdk/code")).unwrap(), b"newer work\n");
    }
    #[test]
    fn refresh_residual_requires_metadata_and_preserves_reviewed_metadata() {
        let (root, manifest, archives) = fixture();
        let vendor = root.path().join("vendor");
        let candidate = root.path().join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        prepare(
            &vendor,
            "matrix",
            manifest,
            &archives,
            None,
            &candidate,
            &generation(&vendor, "matrix").unwrap(),
        )
        .unwrap();
        std::fs::write(candidate.join("vendor/matrix-sdk/code"), b"new behavior\n").unwrap();
        refresh("matrix", &candidate).unwrap();
        assert!(import(&vendor, "matrix", &candidate).is_err());
        let path = candidate.join("vendor/patches.json");
        let mut manifest = read_json(&path).unwrap();
        let patch = manifest["crates"][0]["patches"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        patch["rationale"] = json!("Keep behavior explicit");
        patch["remove_when"] = json!("Equivalent upstream implementation");
        patch["tests"] = json!(["complete_candidate_roundtrip_and_stale_import_refusal"]);
        save_json(&path, &manifest).unwrap();
        refresh("matrix", &candidate).unwrap();
        assert_eq!(
            read_json(&path).unwrap()["crates"][0]["patches"][1]["rationale"],
            "Keep behavior explicit"
        );
        import(&vendor, "matrix", &candidate).unwrap();
        assert_eq!(std::fs::read(vendor.join("matrix-sdk/code")).unwrap(), b"new behavior\n");
    }
    #[test]
    fn failed_refresh_keeps_previous_patch_manifest_and_candidate_metadata() {
        let (root, manifest, archives) = fixture();
        let vendor = root.path().join("vendor");
        let candidate = root.path().join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        prepare(
            &vendor,
            "matrix",
            manifest,
            &archives,
            None,
            &candidate,
            &generation(&vendor, "matrix").unwrap(),
        )
        .unwrap();
        let manifest = candidate.join("vendor/patches.json");
        let metadata = candidate.join("candidate.json");
        let before_manifest = std::fs::read(&manifest).unwrap();
        let before_metadata = std::fs::read(&metadata).unwrap();
        // Removing a required feature declaration makes the staged generation
        // invalid even though a residual patch can express that source change.
        std::fs::write(candidate.join("vendor/matrix-sdk/Cargo.toml"), b"[features]\n").unwrap();
        let mut inventory = read_json(&manifest).unwrap();
        inventory["crates"][0]["patched_files"]
            .as_array_mut()
            .unwrap()
            .push(json!("Cargo.toml"));
        save_json(&manifest, &inventory).unwrap();
        let reviewed_manifest = std::fs::read(&manifest).unwrap();
        assert!(refresh("matrix", &candidate).is_err());
        assert_eq!(std::fs::read(&manifest).unwrap(), reviewed_manifest);
        assert_ne!(reviewed_manifest, before_manifest);
        assert_eq!(std::fs::read(&metadata).unwrap(), before_metadata);
        assert!(
            !candidate
                .join("vendor/patches/matrix-sdk/99-local-adjustments.patch")
                .exists()
        );
    }
    #[test]
    fn output_overlap_is_rejected_before_writing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("vendor")).unwrap();
        let output = root.path().join("vendor/upgrade");
        assert!(check_output(root.path(), &output, None).is_err());
        assert!(!output.exists());
        assert!(check_output(root.path(), &root.path().join("candidate"), None).is_ok());
    }
    #[test]
    fn file_lock_rejects_competing_writer() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("lock");
        let first = std::fs::File::create(&path).unwrap();
        first.try_lock().unwrap();
        let second = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        assert!(second.try_lock().is_err());
        drop(first);
        second.try_lock().unwrap();
    }
    #[test]
    fn replay_rebuilds_ported_patches_keeps_manual_edits_and_conflicts_leave_source_intact() {
        let (root, manifest, archives) = fixture();
        let vendor = root.path().join("vendor");
        let candidate = root.path().join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        prepare(
            &vendor,
            "matrix",
            manifest,
            &archives,
            None,
            &candidate,
            &generation(&vendor, "matrix").unwrap(),
        )
        .unwrap();
        let source = candidate.join("vendor/matrix-sdk/code");
        std::fs::write(&source, b"manual resolution\n").unwrap();
        replay("matrix", &candidate).unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"after\n");
        let backup = std::fs::read_dir(&candidate)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.file_name().unwrap().to_string_lossy().starts_with("replay-"))
            .unwrap();
        assert_eq!(
            std::fs::read(backup.join("previous-vendor/matrix-sdk/code")).unwrap(),
            b"manual resolution\n"
        );
        assert_eq!(candidate_meta("matrix", &candidate).unwrap()["refreshed"], false);
        std::fs::write(
            candidate.join("vendor/patches/matrix-sdk/01-fixture.patch"),
            b"invalid patch\n",
        )
        .unwrap();
        let before = tree(&candidate.join("vendor"), &BTreeMap::new()).unwrap();
        assert!(replay("matrix", &candidate).is_err());
        assert_eq!(tree(&candidate.join("vendor"), &BTreeMap::new()).unwrap(), before);
    }
    #[test]
    fn native_metadata_checks_all_platforms_hashes_schema_and_generated_header() {
        let root = tempfile::tempdir().unwrap();
        let native: Value =
            serde_json::from_str(include_str!("../../../vendor/opentui-native.json")).unwrap();
        let manifest = root.path().join("opentui/packages/rust");
        std::fs::create_dir_all(manifest.join("crates/opentui-sys/src")).unwrap();
        std::fs::write(
            manifest.join("Cargo.toml"),
            format!("[workspace.package]\nversion = {:?}\n", native["version"].as_str().unwrap()),
        )
        .unwrap();
        std::fs::write(
            manifest.join("crates/opentui-sys/src/generated.rs"),
            format!(
                "pub const OPENTUI_HEADER_FNV1A64: u64 = 0x{};\n",
                native["header_fnv1a64"].as_str().unwrap()
            ),
        )
        .unwrap();
        let path = root.path().join("opentui-native.json");
        save_json(&path, &native).unwrap();
        verify_native(root.path()).unwrap();
        for mutation in ["schema", "version", "hash", "platform", "header", "unknown"] {
            let mut bad = native.clone();
            match mutation {
                "schema" => bad["schema"] = json!(2),
                "version" => bad["version"] = json!("999.999.999"),
                "hash" => bad["archives"]["darwin-arm64"] = json!("invalid"),
                "platform" => {
                    bad["archives"].as_object_mut().unwrap().remove("windows-x64");
                },
                "header" => bad["header_fnv1a64"] = json!("0000000000000000"),
                "unknown" => bad["unreviewed"] = json!(true),
                _ => unreachable!(),
            }
            save_json(&path, &bad).unwrap();
            assert!(verify_native(root.path()).is_err(), "{mutation}");
        }
    }
}
