//! Consume prepared helper bytes; native/Cargo builds belong to the explicit setup CLI.
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

const HINT: &str = "run cargo run -p ode-opentui-setup --locked -- --audio-helper to prepare the target audio helper";
const MARKER: &str = ".ode-audio-helper.json";
const MAX_FILE: u64 = 64 * 1024 * 1024;
const SOURCE_DIRECTORIES: [&str; 3] = [
    "tools/ode-audio/src",
    "tools/ode-audio/native",
    "tools/ode-audio/tests",
];
const SOURCE_FILES: [&str; 13] = [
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
    "tools/ode-audio/src/main.rs",
    "tools/ode-audio/native/decoder.c",
];

fn ordinary(path: &Path) -> Result<(), Box<dyn Error>> {
    let info = fs::symlink_metadata(path)?;
    if info.file_type().is_symlink() || !info.is_file() || info.len() > MAX_FILE {
        return Err("Audio artifact must be a bounded ordinary file".into());
    }
    Ok(())
}

fn hash(path: &Path) -> Result<String, Box<dyn Error>> {
    ordinary(path)?;
    println!("cargo:rerun-if-changed={}", path.display());
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}

fn inventory(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, String>,
) -> Result<(), Box<dyn Error>> {
    if files.len() > 4096 {
        return Err("Audio artifact file count exceeds limit".into());
    }
    let info = fs::symlink_metadata(directory)?;
    if !info.is_dir() || info.file_type().is_symlink() {
        return Err("Linked audio artifact directory".into());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            inventory(root, &path, files)?;
        } else {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("Non-UTF8 artifact path")?
                .replace('\\', "/");
            if name != MARKER {
                files.insert(name, hash(&path)?);
            }
        }
    }
    Ok(())
}

fn verify_sources(root: &Path, supplied: &Value) -> Result<(), Box<dyn Error>> {
    let mut expected = BTreeMap::new();
    for name in SOURCE_DIRECTORIES {
        println!("cargo:rerun-if-changed={}", root.join(name).display());
        inventory(root, &root.join(name), &mut expected)?;
    }
    for name in SOURCE_FILES {
        expected.insert(name.to_owned(), hash(&root.join(name))?);
    }
    if *supplied != serde_json::to_value(expected)? {
        return Err(format!("Incomplete or stale audio helper source inventory; {HINT}").into());
    }
    Ok(())
}

pub fn prepare() -> Result<(), Box<dyn Error>> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("Missing source directory")?,
    );
    let target = std::env::var("TARGET")?;
    println!("cargo:rerun-if-env-changed=ODE_AUDIO_HELPER_DIR");
    let directory = match std::env::var_os("ODE_AUDIO_HELPER_DIR") {
        Some(path) if !path.is_empty() => std::path::PathBuf::from(path),
        Some(_) => return Err("ODE_AUDIO_HELPER_DIR must not be empty".into()),
        None => root.join(".opentui/audio-helper").join(&target),
    };
    let marker = directory.join(MARKER);
    println!("cargo:rerun-if-changed={}", directory.display());
    if !marker.is_file() {
        return Err(format!("Missing audio helper for {target}; {HINT}").into());
    }
    ordinary(&marker)?;
    let bytes = fs::read(&marker)?;
    if bytes.len() > 1024 * 1024 {
        return Err("Oversized audio helper manifest".into());
    }
    let manifest: Value = serde_json::from_slice(&bytes)?;
    let windows = target.contains("windows");
    let binary = if windows {
        "bin/ode-audio.exe"
    } else {
        "bin/ode-audio"
    };
    let provenance = &manifest["native_provenance"];
    if manifest["schema"] != 1 ||
        manifest["kind"] != "ode-audio-helper" ||
        manifest["protocol"] != 1 ||
        manifest["target"] != target ||
        manifest["helper"] != binary ||
        provenance["target"] != target ||
        provenance["revision"] != if windows { 7 } else { 2 } ||
        provenance["source"]["version"] != "9.0.2" ||
        provenance["source"]["sha256"] !=
            "8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e"
    {
        return Err(format!("Audio helper contract mismatch; {HINT}").into());
    }
    if target.contains("apple-darwin") && manifest["minimum_macos"] != "14.2" {
        return Err("Audio helper must declare the CPAL macOS 14.2 minimum".into());
    }
    verify_sources(&root, &manifest["source_files"])?;
    let mut actual = BTreeMap::new();
    inventory(&directory, &directory, &mut actual)?;
    if manifest["files"] != serde_json::to_value(&actual)? ||
        actual.get(binary).map(String::as_str) != manifest["helper_sha256"].as_str() ||
        !actual.contains_key("relink-source.tar.gz") ||
        !actual.contains_key("LICENSE-FFMPEG") ||
        !actual.contains_key("LICENSE-ODE")
    {
        return Err(format!("Changed or incomplete audio helper artifacts; {HINT}").into());
    }
    if windows && !actual.contains_key("LICENSE-MINGW-W64") {
        return Err("Missing Windows decoder toolchain notice".into());
    }
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Missing OUT_DIR")?);
    for (source, destination, variable) in [
        (binary, "ode-audio.bin", "ODE_AUDIO_BINARY"),
        ("relink-source.tar.gz", "ode-audio-source.tar.gz", "ODE_AUDIO_SOURCE"),
    ] {
        let bytes = fs::read(directory.join(source))?;
        if format!("{:x}", Sha256::digest(&bytes)) != actual[source] {
            return Err("Audio helper changed during preparation".into());
        }
        let path = output.join(destination);
        fs::write(&path, bytes)?;
        println!("cargo:rustc-env={variable}={}", path.display());
    }
    println!("cargo:rustc-env=ODE_AUDIO_SHA256={}", actual[binary]);
    println!("cargo:rustc-env=ODE_AUDIO_SOURCE_SHA256={}", actual["relink-source.tar.gz"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumer_rejects_omitted_and_new_helper_sources() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for name in SOURCE_DIRECTORIES {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in SOURCE_FILES {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture source").unwrap();
        }
        fs::write(root.join("tools/ode-audio/src/ring.rs"), b"fixture ring").unwrap();
        let mut supplied = BTreeMap::new();
        for name in SOURCE_DIRECTORIES {
            inventory(root, &root.join(name), &mut supplied).unwrap();
        }
        for name in SOURCE_FILES {
            supplied.insert(name.to_owned(), hash(&root.join(name)).unwrap());
        }
        let complete = serde_json::to_value(&supplied).unwrap();
        assert!(verify_sources(root, &complete).is_ok());
        supplied.remove("tools/ode-audio/src/ring.rs");
        assert!(verify_sources(root, &serde_json::to_value(&supplied).unwrap()).is_err());
        fs::write(root.join("tools/ode-audio/src/added.rs"), b"new helper code").unwrap();
        assert!(verify_sources(root, &complete).is_err());
    }
}
