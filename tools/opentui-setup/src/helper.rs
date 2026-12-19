//! Explicit helper artifact preparation. Cargo is invoked here, never in build.rs.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::{MAX_FILE, audio, detect_target, file_digest};

const MARKER: &str = ".ode-audio-helper.json";
const MAX_MARKER: u64 = 2 * 1024 * 1024;
const MACOS_MINIMUM: &str = "14.2";

fn executable(platform: &str) -> &'static str {
    if platform.starts_with("windows-") {
        "ode-audio.exe"
    } else {
        "ode-audio"
    }
}

fn walk(root: &Path, directory: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(!kind.is_symlink(), "Linked helper artifact/source");
        if kind.is_dir() {
            walk(root, &entry.path(), files)?;
        } else {
            ensure!(kind.is_file(), "Non-regular helper artifact/source");
            let path = entry.path();
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("Non-UTF8 helper path")?
                .replace('\\', "/");
            if name != MARKER {
                files.insert(name, file_digest(&path, MAX_FILE)?);
            }
        }
    }
    Ok(())
}

fn source_files(workspace: &Path) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for directory in [
        "tools/ode-audio/src",
        "tools/ode-audio/native",
        "tools/ode-audio/tests",
    ] {
        walk(workspace, &workspace.join(directory), &mut result)?;
    }
    for name in [
        "LICENSE",
        "tools/ode-audio/Cargo.toml",
        "tools/ode-audio/Cargo.lock",
        "tools/ode-audio/README.md",
        "tools/ode-audio/build.rs",
        "tools/ode-audio/build_verify.rs",
        "tools/audio-native/ffmpeg.json",
        "tools/audio-native/README.md",
        "tools/audio-native/rebuild-native.py",
        "tools/opentui-setup/src/audio.rs",
        "tools/opentui-setup/src/helper.rs",
    ] {
        result.insert(name.to_owned(), file_digest(&workspace.join(name), MAX_FILE)?);
    }
    Ok(result)
}

fn read_marker(path: &Path) -> Result<Value> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "Marker must be an ordinary file"
    );
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_MARKER + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_MARKER, "Helper marker exceeds limit");
    Ok(serde_json::from_slice(&bytes)?)
}

fn verified(
    directory: &Path,
    target: &str,
    sources: &BTreeMap<String, String>,
    native: &Value,
    native_hash: &str,
    platform: &str,
) -> Result<bool> {
    if !directory.exists() {
        return Ok(false);
    }
    let metadata = fs::symlink_metadata(directory)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Helper prefix must be an ordinary directory"
    );
    if !directory.join(MARKER).exists() {
        return Ok(false);
    }
    let value = read_marker(&directory.join(MARKER))?;
    let helper = format!("bin/{}", executable(platform));
    let minimum = if platform.starts_with("darwin-") {
        json!(MACOS_MINIMUM)
    } else {
        Value::Null
    };
    if value["schema"] != 1 ||
        value["kind"] != "ode-audio-helper" ||
        value["target"] != target ||
        value["protocol"] != 1 ||
        value["minimum_macos"] != minimum ||
        value["helper"] != helper ||
        value["source_files"] != json!(sources) ||
        value["native_provenance"] != *native ||
        value["native_manifest_sha256"] != native_hash
    {
        return Ok(false);
    }
    let mut actual = BTreeMap::new();
    walk(directory, directory, &mut actual)?;
    for required in [
        helper.as_str(),
        "relink-source.tar.gz",
        "LICENSE-ODE",
        "LICENSE-FFMPEG",
    ] {
        ensure!(actual.contains_key(required), "Missing required helper artifact {required}");
    }
    if platform.starts_with("windows-") {
        ensure!(actual.contains_key("LICENSE-MINGW-W64"), "Missing Windows toolchain notice");
    }
    Ok(value["files"] == json!(actual) && value["helper_sha256"] == actual[&helper])
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(!kind.is_symlink(), "Linked source/native artifact");
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        } else {
            ensure!(kind.is_file(), "Non-regular source/native artifact");
            fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("Start {command:?}"))?;
    ensure!(status.success(), "Helper preparation command failed ({status}): {command:?}");
    Ok(())
}

fn source_archive(bundle: &Path, destination: &Path) -> Result<()> {
    // BSD tar otherwise adds AppleDouble metadata entries not present in the
    // verified file inventory, making an unpacked native prefix unverifiable.
    run(Command::new("tar")
        .env("COPYFILE_DISABLE", "1")
        .arg("-czf")
        .arg(destination)
        .arg("-C")
        .arg(bundle)
        .arg("."))
}

fn bundle_source_path(name: &str) -> PathBuf {
    name.strip_prefix("tools/ode-audio/").map_or_else(
        || PathBuf::from("recipe").join(name),
        |name| PathBuf::from("helper").join(name),
    )
}

fn verify_bundle_inputs(
    bundle: &Path,
    sources: &BTreeMap<String, String>,
    native: &Value,
    native_hash: &str,
) -> Result<()> {
    for (name, expected) in sources {
        ensure!(
            file_digest(&bundle.join(bundle_source_path(name)), MAX_FILE)? == *expected,
            "Copied helper source differs from build snapshot: {name}"
        );
    }
    let prefix = bundle.join("native");
    let marker = ".ode-audio-ffmpeg.json";
    ensure!(
        file_digest(&prefix.join(marker), MAX_MARKER)? == native_hash,
        "Copied native provenance differs from build snapshot"
    );
    let mut copied = BTreeMap::new();
    walk(&prefix, &prefix, &mut copied)?;
    copied.remove(marker);
    ensure!(json!(copied) == native["files"], "Copied native inputs differ from build snapshot");
    Ok(())
}

/// Native-host build and atomic preparation of verified helper plus relink inputs.
/// Verification is offline and may inspect another target's already prepared files.
pub fn prepare(
    workspace: &Path,
    platform: &str,
    force: bool,
    verify_only: bool,
) -> Result<PathBuf> {
    let target = audio::triple(platform)?;
    let native_prefix = audio::prepare(workspace, platform, false, verify_only)?;
    let native_marker = native_prefix.join(".ode-audio-ffmpeg.json");
    let native_hash = file_digest(&native_marker, MAX_MARKER)?;
    let native = read_marker(&native_marker)?;
    let sources = source_files(workspace)?;
    let destination = workspace.join(".opentui/audio-helper").join(target);
    if !force && verified(&destination, target, &sources, &native, &native_hash, platform)? {
        println!("Verified audio helper at {}", destination.display());
        return Ok(destination);
    }
    ensure!(!verify_only, "Missing, stale or changed helper; run ode-opentui-setup --audio-helper");
    ensure!(
        detect_target()? == platform,
        "Helper preparation requires a native target host; prepare native decoder prefixes separately for cross targets"
    );
    let parent = destination.parent().context("Missing helper prefix parent")?;
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".build.lock"))?;
    lock.try_lock().context("Another helper preparation is running")?;
    if destination.exists() {
        let metadata = fs::symlink_metadata(&destination)?;
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Refusing linked/non-directory helper destination"
        );
        read_marker(&destination.join(MARKER))
            .context("Refusing unrecognized helper destination")?;
    }
    let temporary = tempfile::Builder::new().prefix("helper-build-").tempdir_in(parent)?;
    let staging = temporary.path().join("artifact");
    fs::create_dir_all(staging.join("bin"))?;
    let target_directory = workspace.join("target/audio-helper");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["build", "--release", "--locked", "--manifest-path"])
        .arg(workspace.join("tools/ode-audio/Cargo.toml"))
        .arg("--target")
        .arg(target)
        .arg("--target-dir")
        .arg(&target_directory)
        .env("ODE_AUDIO_FFMPEG_DIR", &native_prefix);
    if platform.starts_with("darwin-") {
        command.env("MACOSX_DEPLOYMENT_TARGET", MACOS_MINIMUM);
        // Strip only the shipped target binary. Stripping host proc-macro dylibs
        // corrupts LINKEDIT alignment with the current Apple linker/toolchain.
        command.env("CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP", "none");
    }
    run(&mut command)?;
    ensure!(
        source_files(workspace)? == sources &&
            file_digest(&native_marker, MAX_MARKER)? == native_hash,
        "Sources/native prefix changed while building; retry preparation from a stable checkpoint"
    );
    let helper_path = staging.join("bin").join(executable(platform));
    fs::copy(
        target_directory.join(target).join("release").join(executable(platform)),
        &helper_path,
    )?;
    if platform.starts_with("darwin-") {
        run(Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(&helper_path))?;
        run(Command::new("codesign").args(["--verify", "--strict"]).arg(&helper_path))?;
    }
    let bundle = temporary.path().join("relink-source");
    fs::create_dir_all(&bundle)?;
    for name in sources.keys() {
        let relative = bundle_source_path(name);
        let path = bundle.join(relative);
        fs::create_dir_all(path.parent().context("Missing bundle source parent")?)?;
        fs::copy(workspace.join(name), path)?;
    }
    copy_tree(&native_prefix, &bundle.join("native"))?;
    // Keep the rebuild utility at its documented entry point too.
    fs::copy(
        workspace.join("tools/audio-native/rebuild-native.py"),
        bundle.join("recipe/rebuild-native.py"),
    )?;
    fs::write(
        bundle.join("README.md"),
        "# Matching helper rebuild/relink inputs\n\nThe standalone helper source is in helper/ with Cargo.lock. native/ contains the exact FFmpeg source archive, static libraries, headers, configuration, notices and original provenance. recipe/ includes the exact native preparation sources and inventory.\n\nOn the original POSIX toolchain, run `python3 recipe/rebuild-native.py NEW_PREFIX` (Python 3.12+, make, tar, clang/Apple SDK or Zig). To modify FFmpeg, edit the utility to apply your patch after extraction; record the modified source and update the helper's build_verify.rs provenance deliberately when changing source pins. Set ODE_AUDIO_FFMPEG_DIR to the rebuilt prefix and run `cargo build --manifest-path helper/Cargo.toml --release --locked --target ORIGINAL_TARGET`. On macOS set both MACOSX_DEPLOYMENT_TARGET=14.2 and CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none (the latter preserves host proc-macro dylib integrity). For example: `ODE_AUDIO_FFMPEG_DIR=\"$PWD/native\" MACOSX_DEPLOYMENT_TARGET=14.2 CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none cargo build --manifest-path helper/Cargo.toml --release --locked --target aarch64-apple-darwin`. Windows decoder preparation runs on a POSIX host; copy the prefix and build the MSVC helper on Windows.\n\nThe verification markers are local hash inventories, not signatures against deliberate owner modifications. These inputs permit rebuilding/relinking; native acceptance and distribution signing remain separate checks.\n",
    )?;
    verify_bundle_inputs(&bundle, &sources, &native, &native_hash)?;
    source_archive(&bundle, &staging.join("relink-source.tar.gz"))?;
    verify_bundle_inputs(&bundle, &sources, &native, &native_hash)?;
    ensure!(
        source_files(workspace)? == sources &&
            file_digest(&native_marker, MAX_MARKER)? == native_hash &&
            audio::prepare(workspace, platform, false, true)? == native_prefix,
        "Sources/native inputs changed while packaging; retry from a stable checkpoint"
    );
    fs::copy(workspace.join("LICENSE"), staging.join("LICENSE-ODE"))?;
    fs::copy(native_prefix.join("LICENSE-FFMPEG"), staging.join("LICENSE-FFMPEG"))?;
    if platform.starts_with("windows-") {
        fs::copy(native_prefix.join("LICENSE-MINGW-W64"), staging.join("LICENSE-MINGW-W64"))?;
    }
    let mut files = BTreeMap::new();
    walk(&staging, &staging, &mut files)?;
    let helper = format!("bin/{}", executable(platform));
    let marker = json!({"schema":1,"kind":"ode-audio-helper","target":target,"protocol":1,"minimum_macos":if platform.starts_with("darwin-") {Some(MACOS_MINIMUM)} else {None},"helper":helper,"helper_sha256":files[&helper],"source_files":sources,"native_manifest_sha256":native_hash,"native_provenance":native,"files":files});
    let mut output = File::create(staging.join(MARKER))?;
    serde_json::to_writer_pretty(&mut output, &marker)?;
    output.write_all(b"\n")?;
    output.sync_all()?;
    drop(output);
    ensure!(
        verified(&staging, target, &sources, &native, &native_hash, platform)?,
        "Staged helper verification failed"
    );
    let backup = temporary.path().join("previous");
    if destination.exists() {
        fs::rename(&destination, &backup)?;
    }
    if let Err(error) = fs::rename(&staging, &destination) {
        if backup.exists() &&
            let Err(restore) = fs::rename(&backup, &destination)
        {
            let retained = temporary.keep();
            anyhow::bail!(
                "Helper activation failed ({error}); restoration failed ({restore}); backup retained at {}",
                retained.join("previous").display()
            );
        }
        return Err(error.into());
    }
    println!("Prepared audio helper at {}", destination.display());
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_bundle_inputs_must_match_the_build_snapshot() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(root.join("helper/src")).unwrap();
        fs::create_dir(root.join("native")).unwrap();
        let helper = root.join("helper/src/main.rs");
        fs::write(&helper, b"built helper source").unwrap();
        let sources = BTreeMap::from([(
            "tools/ode-audio/src/main.rs".to_owned(),
            file_digest(&helper, MAX_FILE).unwrap(),
        )]);
        let library = root.join("native/library.a");
        fs::write(&library, b"built native library").unwrap();
        let native = json!({"files":{"library.a":file_digest(&library, MAX_FILE).unwrap()}});
        let marker = root.join("native/.ode-audio-ffmpeg.json");
        fs::write(&marker, serde_json::to_vec(&native).unwrap()).unwrap();
        let native_hash = file_digest(&marker, MAX_MARKER).unwrap();
        verify_bundle_inputs(root, &sources, &native, &native_hash).unwrap();
        fs::write(&helper, b"concurrently replaced helper source").unwrap();
        assert!(verify_bundle_inputs(root, &sources, &native, &native_hash).is_err());
        fs::write(&helper, b"built helper source").unwrap();
        fs::write(&library, b"concurrently replaced native library").unwrap();
        assert!(verify_bundle_inputs(root, &sources, &native, &native_hash).is_err());
    }

    #[test]
    fn source_bundle_has_no_undeclared_appledouble_metadata() {
        let temporary = tempfile::tempdir().unwrap();
        let bundle = temporary.path().join("source");
        fs::create_dir(&bundle).unwrap();
        let input = bundle.join("input.a");
        fs::write(&input, b"native archive fixture").unwrap();
        #[cfg(target_os = "macos")]
        assert!(
            Command::new("xattr")
                .args(["-w", "com.ode.fixture", "metadata"])
                .arg(&input)
                .status()
                .unwrap()
                .success()
        );
        let archive = temporary.path().join("source.tar.gz");
        source_archive(&bundle, &archive).unwrap();
        let listing = Command::new("tar").arg("-tzf").arg(&archive).output().unwrap();
        assert!(listing.status.success());
        let names = String::from_utf8(listing.stdout).unwrap();
        assert!(names.lines().any(|name| name == "./input.a"));
        assert!(!names.lines().any(|name| name.contains("._")), "{names}");
        let extracted = temporary.path().join("extracted");
        fs::create_dir(&extracted).unwrap();
        assert!(
            Command::new("tar")
                .arg("-xzf")
                .arg(&archive)
                .arg("-C")
                .arg(&extracted)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(fs::read(extracted.join("input.a")).unwrap(), b"native archive fixture");
        assert_eq!(fs::read_dir(extracted).unwrap().count(), 1);
    }

    #[test]
    fn artifact_verification_rejects_stale_sources_native_provenance_and_tampering() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir(root.join("bin")).unwrap();
        for name in [
            "bin/ode-audio",
            "relink-source.tar.gz",
            "LICENSE-ODE",
            "LICENSE-FFMPEG",
        ] {
            fs::write(root.join(name), name).unwrap();
        }
        let sources = BTreeMap::from([("tools/ode-audio/src/main.rs".to_owned(), "a".repeat(64))]);
        let native = json!({"revision":2,"source":{"version":"9.0.2"}});
        let native_hash = "b".repeat(64);
        let mut files = BTreeMap::new();
        walk(root, root, &mut files).unwrap();
        let marker = json!({"schema":1,"kind":"ode-audio-helper","target":"aarch64-apple-darwin","protocol":1,"minimum_macos":"14.2","helper":"bin/ode-audio","helper_sha256":files["bin/ode-audio"],"source_files":sources,"native_manifest_sha256":native_hash,"native_provenance":native,"files":files});
        fs::write(root.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
        let check = |sources: &BTreeMap<String, String>, native: &Value| {
            verified(root, "aarch64-apple-darwin", sources, native, &native_hash, "darwin-arm64")
        };
        assert!(check(&sources, &native).unwrap());
        let mut stale = sources.clone();
        stale.insert("tools/ode-audio/src/main.rs".to_owned(), "c".repeat(64));
        assert!(!check(&stale, &native).unwrap());
        assert!(!check(&sources, &json!({"revision":3})).unwrap());
        fs::write(root.join("bin/ode-audio"), b"replaced binary").unwrap();
        assert!(!check(&sources, &native).unwrap());
        fs::write(root.join("bin/ode-audio"), b"bin/ode-audio").unwrap();
        fs::remove_file(root.join("relink-source.tar.gz")).unwrap();
        assert!(check(&sources, &native).is_err());
    }
}
