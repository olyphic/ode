//! Ordered, documented local changes to pinned upstream source.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::vendor::{apply_patch, read_bounded, relative};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    pub status: String,
    pub reference: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub id: String,
    pub path: PathBuf,
    pub description: String,
    pub rationale: String,
    pub upstream: Upstream,
    pub remove_when: String,
    pub tests: Vec<String>,
}

pub fn validate_patches(patches: &[Patch]) -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for patch in patches {
        ensure!(
            !patch.id.is_empty() &&
                patch
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "Invalid patch id"
        );
        ensure!(ids.insert(&patch.id), "Duplicate patch id");
        relative(&patch.path)?;
        ensure!(
            patch.path.starts_with("patches") &&
                patch.path.extension().is_some_and(|x| x == "patch"),
            "Invalid patch path"
        );
        ensure!(paths.insert(&patch.path), "Duplicate patch path");
        for text in [
            &patch.description,
            &patch.rationale,
            &patch.upstream.reference,
            &patch.remove_when,
        ] {
            ensure!(!text.trim().is_empty(), "Missing patch documentation");
        }
        ensure!(
            matches!(patch.upstream.status.as_str(), "local" | "submitted" | "merged" | "rejected"),
            "Invalid upstream status"
        );
        ensure!(
            !patch.tests.is_empty() && patch.tests.iter().all(|x| !x.trim().is_empty()),
            "Missing patch regression coverage"
        );
    }
    Ok(())
}

pub fn apply_patches(root: &Path, vendor: &Path, patches: &[Patch]) -> Result<()> {
    validate_patches(patches)?;
    for patch in patches {
        let path = vendor.join(&patch.path);
        let _ = read_bounded(&path)?;
        let path = path.canonicalize()?;
        ensure!(path.starts_with(vendor.canonicalize()?), "Patch escapes vendor directory");
        apply_patch(root, &path, true)
            .with_context(|| format!("Patch {} does not apply", patch.id))?;
        apply_patch(root, &path, false).with_context(|| format!("Applying patch {}", patch.id))?;
    }
    Ok(())
}

#[cfg(test)]
pub fn fixture_patch(path: &str) -> Patch {
    Patch {
        id: "fixture".into(),
        path: path.into(),
        description: "Fixture change".into(),
        rationale: "Test ordering and validation".into(),
        upstream: Upstream {
            status: "local".into(),
            reference: "Not submitted upstream.".into(),
        },
        remove_when: "Equivalent upstream behavior".into(),
        tests: vec!["fixture tests".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_rejects_duplicate_ids_paths_missing_reasons_and_unsafe_paths() {
        validate_patches(&[]).unwrap();
        let good = fixture_patch("patches/example/01.patch");
        validate_patches(std::slice::from_ref(&good)).unwrap();
        assert!(validate_patches(&[good.clone(), good.clone()]).is_err());
        for field in ["id", "path", "rationale", "status", "tests"] {
            let mut bad = good.clone();
            match field {
                "id" => bad.id = "Bad ID".into(),
                "path" => bad.path = "patches/../../outside.patch".into(),
                "rationale" => bad.rationale.clear(),
                "status" => bad.upstream.status = "unknown".into(),
                "tests" => bad.tests.clear(),
                _ => unreachable!(),
            }
            assert!(validate_patches(&[bad]).is_err());
        }
    }
    #[test]
    fn dependent_stack_obeys_order_and_conflicts_fail() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir_all(root.path().join("patches/example")).unwrap();
        std::fs::write(source.join("code"), "one\n").unwrap();
        let first = fixture_patch("patches/example/01.patch");
        let mut second = fixture_patch("patches/example/02.patch");
        second.id = "second".into();
        for (patch, before, after) in [(&first, "one", "two"), (&second, "two", "three")] {
            std::fs::write(
                root.path().join(&patch.path),
                format!("--- a/code\n+++ b/code\n@@ -1 +1 @@\n-{before}\n+{after}\n"),
            )
            .unwrap();
        }
        assert!(apply_patches(&source, root.path(), &[second.clone(), first.clone()]).is_err());
        assert_eq!(std::fs::read_to_string(source.join("code")).unwrap(), "one\n");
        apply_patches(&source, root.path(), &[first.clone(), second]).unwrap();
        assert_eq!(std::fs::read_to_string(source.join("code")).unwrap(), "three\n");
        assert!(apply_patches(&source, root.path(), &[first]).is_err());
    }

    #[test]
    fn relative_candidate_inside_checkout_applies_instead_of_silently_skipping() {
        let cwd = std::env::current_dir().unwrap();
        let root = tempfile::tempdir_in(&cwd).unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("code"), b"one\n").unwrap();
        let patch = root.path().join("change.patch");
        std::fs::write(
            &patch,
            b"diff --git a/code b/code\n--- a/code\n+++ b/code\n@@ -1 +1 @@\n-one\n+two\n",
        )
        .unwrap();
        crate::vendor::apply_patch(source.strip_prefix(&cwd).unwrap(), &patch, false).unwrap();
        assert_eq!(std::fs::read(source.join("code")).unwrap(), b"two\n");
    }
}
