//! Inspect release archives without extracting or executing their contents.
use std::ffi::OsString;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub fn entry(arguments: Vec<OsString>, workspace: &Path) -> Result<bool> {
    let mut args = arguments.into_iter();
    let mut target = None;
    let mut profile = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--target") => target = Some(args.next().context("Missing target")?),
            Some("--profile") => profile = Some(args.next().context("Missing profile")?),
            _ => anyhow::bail!("Unknown package verification option"),
        }
    }
    verify(
        workspace,
        target.as_ref().and_then(|s| s.to_str()).context("Missing target")?,
        profile.as_ref().and_then(|s| s.to_str()).context("Missing profile")?,
    )?;
    println!("PASS: release archive contains the exact built executable");
    Ok(true)
}

pub fn verify(workspace: &Path, target: &str, profile: &str) -> Result<()> {
    ensure!(
        !target.is_empty() &&
            target.len() < 100 &&
            target.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid build target"
    );
    ensure!(matches!(profile, "release" | "release-lto"), "Invalid release profile");
    let name = if target.contains("windows") {
        "ode.exe"
    } else {
        "ode"
    };
    let binary = workspace.join("target").join(target).join(profile).join(name);
    let suffix = format!("-{target}.tar.gz");
    let archives: Vec<PathBuf> = std::fs::read_dir(workspace.join("target/tar"))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("ode") && name.ends_with(&suffix)
        })
        .map(|entry| entry.path())
        .collect();
    ensure!(archives.len() == 1, "Expected one release archive");
    let file = std::fs::File::open(&archives[0])?;
    ensure!(
        file.metadata()?.len() <= 512 * 1024 * 1024,
        "Compressed release archive exceeds bound"
    );
    let gzip = flate2::read::GzDecoder::new(BufReader::new(file));
    let mut archive = tar::Archive::new(gzip.take(1024 * 1024 * 1024 + 1));
    let mut matches = 0;
    for (index, entry) in archive.entries()?.enumerate() {
        ensure!(index < 4096, "Too many release archive entries");
        let mut entry = entry?;
        let path = entry.path_bytes();
        if !entry.header().entry_type().is_file() ||
            path.rsplit(|b| *b == b'/').next() != Some(name.as_bytes())
        {
            continue;
        }
        matches += 1;
        ensure!(matches == 1, "Release archive duplicates the executable");
        let mut expected = BufReader::new(std::fs::File::open(&binary)?);
        ensure!(
            entry.size() == expected.get_ref().metadata()?.len(),
            "Archived executable length differs"
        );
        let mut buffer = [0u8; 8192];
        let mut reference = [0u8; 8192];
        let mut compared = 0u64;
        loop {
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            expected.read_exact(&mut reference[..count])?;
            ensure!(buffer[..count] == reference[..count], "Archived executable bytes differ");
            compared += count as u64;
        }
        ensure!(compared == entry.size(), "Archived executable is truncated");
    }
    ensure!(matches == 1, "Release archive omitted the executable");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(data: &[u8], copies: usize) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("target/x86_64-unknown-linux-gnu/release"))
            .unwrap();
        std::fs::create_dir(root.path().join("target/tar")).unwrap();
        std::fs::write(
            root.path().join("target/x86_64-unknown-linux-gnu/release/ode"),
            b"built executable",
        )
        .unwrap();
        let file = std::fs::File::create(
            root.path().join("target/tar/ode-test-x86_64-unknown-linux-gnu.tar.gz"),
        )
        .unwrap();
        let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        for index in 0..copies {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, format!("bundle-{index}/ode"), data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        root
    }
    #[test]
    fn package_must_contain_one_byte_identical_executable() {
        let valid = fixture(b"built executable", 1);
        verify(valid.path(), "x86_64-unknown-linux-gnu", "release").unwrap();
        for (data, copies) in [
            (b"wrong executable".as_slice(), 1),
            (b"built executable".as_slice(), 2),
            (b"built executable".as_slice(), 0),
        ] {
            let root = fixture(data, copies);
            assert!(verify(root.path(), "x86_64-unknown-linux-gnu", "release").is_err());
        }
        assert!(verify(valid.path(), "../outside", "release").is_err());
        assert!(verify(valid.path(), "x86_64-unknown-linux-gnu", "../release").is_err());
    }
    #[test]
    fn duplicate_archives_and_corrupt_compression_are_rejected() {
        let root = fixture(b"built executable", 1);
        let path = root.path().join("target/tar/ode-test-x86_64-unknown-linux-gnu.tar.gz");
        let extra = root.path().join("target/tar/ode-another-x86_64-unknown-linux-gnu.tar.gz");
        std::fs::copy(&path, &extra).unwrap();
        assert!(verify(root.path(), "x86_64-unknown-linux-gnu", "release").is_err());
        std::fs::remove_file(extra).unwrap();
        std::fs::write(path, b"corrupt gzip").unwrap();
        assert!(verify(root.path(), "x86_64-unknown-linux-gnu", "release").is_err());
    }
}
