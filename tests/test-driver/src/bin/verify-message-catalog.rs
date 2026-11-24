//! Compare the audited event inventory with published dependency source and Cargo resolution.
//! Source is inspected as data, never compiled or executed by this verifier.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use ode_test_driver::vendor::read_bounded;
use regex::Regex;
use serde::Deserialize;

const FAMILIES: [&str; 6] = [
    "GlobalAccountData",
    "RoomAccountData",
    "EphemeralRoom",
    "MessageLike",
    "State",
    "ToDevice",
];

#[derive(Deserialize)]
struct Catalog {
    schema_version: u32,
    ruma_events_version: String,
    ruma_events_features: BTreeSet<String>,
    counts: BTreeMap<String, usize>,
    event_types: Vec<Entry>,
    room_message_types: Vec<MessageType>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Entry {
    family: String,
    event_type: String,
    aliases: Vec<String>,
    requires_features: Vec<String>,
    typed_in_workspace: bool,
    timeline_disposition: String,
}

#[derive(Deserialize)]
struct MessageType {
    msgtype: String,
    variant: String,
    requires_features: Vec<String>,
    typed_in_workspace: bool,
}

fn main() -> std::process::ExitCode {
    match entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: message catalog verification: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}

fn entry() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    ensure!(
        args.next().as_deref() == Some(std::ffi::OsStr::new("--metadata")),
        "Expected --metadata FILE"
    );
    let metadata = PathBuf::from(args.next().context("Missing metadata file")?);
    ensure!(args.next().is_none(), "Unexpected argument");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("Missing workspace")?;
    let catalog: Catalog = serde_json::from_slice(&read_bounded(
        &root.join("docs/architecture/matrix-event-catalog.json"),
    )?)?;
    let metadata: serde_json::Value = serde_json::from_slice(&read_bounded(&metadata)?)?;
    let packages = metadata["packages"].as_array().context("Missing packages")?;
    let candidates: Vec<_> = packages.iter().filter(|p| p["name"] == "ruma-events").collect();
    ensure!(
        candidates.len() == 1,
        "Expected exactly one ruma-events package; review dependency change"
    );
    let package = candidates[0];
    ensure!(package["version"] == catalog.ruma_events_version, "Ruma version drift");
    let node = metadata["resolve"]["nodes"]
        .as_array()
        .context("Missing resolve nodes")?
        .iter()
        .find(|n| n["id"] == package["id"])
        .context("Missing resolved Ruma node")?;
    let features: BTreeSet<String> = serde_json::from_value(node["features"].clone())?;
    ensure!(features == catalog.ruma_events_features, "Ruma feature drift");
    let manifest = Path::new(package["manifest_path"].as_str().context("Missing manifest path")?);
    let source = manifest.parent().context("Missing package directory")?.join("src");
    let enums = String::from_utf8(read_bounded(&source.join("enums.rs"))?)?;
    let content = String::from_utf8(read_bounded(&source.join("room/message.rs"))?)?;
    verify(&catalog, &features, &enums, &content)?;
    println!(
        "PASS: {} classified event entries and {} room-message branches match pinned Ruma names, aliases, gates and resolution",
        catalog.event_types.len(),
        catalog.room_message_types.len()
    );
    Ok(())
}

fn block<'a>(source: &'a str, marker: &str) -> Result<&'a str> {
    let start =
        source.find(marker).context("Missing source enum; review source layout")? + marker.len();
    let end = source[start..].find("\n    }").context("Missing enum boundary")? + start;
    Ok(&source[start..end])
}

fn source_entries(family: &str, source: &str, features: &BTreeSet<String>) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut attributes = String::new();
    let wire = Regex::new(r#"^\s*"([^"]+)"\s*=>\s*"#)?;
    let gate = Regex::new(r#"cfg\(feature = "([^"]+)"\)"#)?;
    let alias = Regex::new(r#"alias = "([^"]+)""#)?;
    for line in source.lines() {
        if line.trim_start().starts_with("#[") {
            attributes.push_str(line);
            continue;
        }
        if let Some(name) = wire.captures(line) {
            ensure!(
                attributes.matches("#[cfg").count() == gate.captures_iter(&attributes).count(),
                "Unrecognized feature condition; review parser"
            );
            let requires_features: Vec<_> =
                gate.captures_iter(&attributes).map(|c| c[1].to_owned()).collect();
            entries.push(Entry {
                family: family.into(),
                event_type: name[1].into(),
                aliases: alias.captures_iter(&attributes).map(|c| c[1].to_owned()).collect(),
                typed_in_workspace: requires_features.iter().all(|f| features.contains(f)),
                requires_features,
                timeline_disposition: String::new(),
            });
            attributes.clear();
        } else {
            ensure!(!line.contains("=>"), "Unrecognized event declaration; review parser");
        }
    }
    ensure!(!entries.is_empty(), "Empty event source inventory");
    Ok(entries)
}

fn verify(
    catalog: &Catalog,
    features: &BTreeSet<String>,
    enums: &str,
    content: &str,
) -> Result<()> {
    ensure!(catalog.schema_version == 1, "Unsupported catalog schema");
    ensure!(catalog.counts.len() == FAMILIES.len(), "Unexpected family count");
    let allowed = BTreeSet::from([
        "message_content_or_relation",
        "undecrypted_or_redacted_placeholder",
        "aggregate_on_target",
        "apply_to_target",
        "sticker_text_and_image",
        "poll_text",
        "aggregate_on_poll",
        "skipped_by_timeline_dispatch",
        "state_text_summary",
        "generic_unknown_state_summary",
        "outside_message_rendering_scope",
    ]);
    let mut seen = BTreeSet::new();
    for entry in &catalog.event_types {
        ensure!(seen.insert((&entry.family, &entry.event_type)), "Duplicate catalog entry");
        ensure!(allowed.contains(entry.timeline_disposition.as_str()), "Unclassified disposition");
    }
    let mut total = 0;
    for family in FAMILIES {
        let actual = source_entries(family, block(enums, &format!("enum {family} {{"))?, features)?;
        let expected: Vec<_> = catalog
            .event_types
            .iter()
            .filter(|e| e.family == family)
            .cloned()
            .map(|mut e| {
                e.timeline_disposition.clear();
                e
            })
            .collect();
        ensure!(
            actual == expected,
            "Catalog drift in {family}; review names/aliases/gates/dispositions"
        );
        ensure!(catalog.counts.get(family) == Some(&actual.len()), "Family count drift");
        total += actual.len();
    }
    ensure!(total == catalog.event_types.len(), "Unrecognized catalog family");
    let message = content
        .split("pub enum MessageType {")
        .nth(1)
        .context("Missing MessageType")?
        .split("\n}")
        .next()
        .context("Missing MessageType boundary")?;
    let variant = Regex::new(r#"(?s)((?:\s*#\[[^\n]+\]\n)+)\s*(\w+)\("#)?;
    let rename = Regex::new(r#"rename = "([^"]+)""#)?;
    let gate = Regex::new(r#"cfg\(feature = "([^"]+)"\)"#)?;
    let mut actual = BTreeMap::new();
    for captures in variant.captures_iter(message) {
        let name = rename
            .captures(&captures[1])
            .map(|c| c[1].to_owned())
            .unwrap_or_else(|| "*".into());
        let gates: Vec<String> =
            gate.captures_iter(&captures[1]).map(|c| c[1].to_owned()).collect();
        let enabled = gates.iter().all(|f| features.contains(f));
        ensure!(
            actual.insert(name, (captures[2].to_owned(), gates, enabled)).is_none(),
            "Duplicate source msgtype"
        );
    }
    let expected: BTreeMap<_, _> = catalog
        .room_message_types
        .iter()
        .map(|m| {
            (
                m.msgtype.clone(),
                (m.variant.clone(), m.requires_features.clone(), m.typed_in_workspace),
            )
        })
        .collect();
    ensure!(expected.len() == catalog.room_message_types.len(), "Duplicate catalog msgtype");
    ensure!(actual == expected, "Room-message branch drift");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_aliases_gates_and_disabled_types_without_executing_source() {
        let source = "\n#[cfg(feature = \"unstable-test\")]\n#[ruma_enum(alias = \"m.alias\")]\n\"org.example.event\" => super::event,\n";
        let entries = source_entries("MessageLike", source, &BTreeSet::new()).unwrap();
        assert_eq!(entries[0].aliases, ["m.alias"]);
        assert_eq!(entries[0].requires_features, ["unstable-test"]);
        assert!(!entries[0].typed_in_workspace);
        assert!(
            source_entries("MessageLike", source, &BTreeSet::from(["unstable-test".into()]))
                .unwrap()[0]
                .typed_in_workspace
        );
    }

    #[test]
    fn unfamiliar_cfg_and_declaration_shapes_require_review() {
        assert!(
            source_entries(
                "State",
                "#[cfg(any(feature = \"x\"))]\n\"m.test\" => super::test,",
                &BTreeSet::new()
            )
            .is_err()
        );
        assert!(source_entries("State", "unexpected => declaration", &BTreeSet::new()).is_err());
        assert!(source_entries("State", "", &BTreeSet::new()).is_err());
    }

    #[test]
    fn inventory_drift_is_rejected_instead_of_accepting_a_catch_all() {
        let enums = FAMILIES
            .iter()
            .map(|family| {
                format!("enum {family} {{\n        \"m.example\"=> super::example,\n    }}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let message = "pub enum MessageType {\n    #[serde(rename = \"m.text\")]\n    Text(Text),\n    #[serde(untagged)]\n    _Custom(Custom),\n}";
        let mut catalog = Catalog {
            schema_version: 1,
            ruma_events_version: "test".into(),
            ruma_events_features: BTreeSet::new(),
            counts: FAMILIES.iter().map(|f| ((*f).into(), 1)).collect(),
            event_types: FAMILIES
                .iter()
                .map(|f| {
                    Entry {
                        family: (*f).into(),
                        event_type: "m.example".into(),
                        aliases: vec![],
                        requires_features: vec![],
                        typed_in_workspace: true,
                        timeline_disposition: "skipped_by_timeline_dispatch".into(),
                    }
                })
                .collect(),
            room_message_types: vec![
                MessageType {
                    msgtype: "m.text".into(),
                    variant: "Text".into(),
                    requires_features: vec![],
                    typed_in_workspace: true,
                },
                MessageType {
                    msgtype: "*".into(),
                    variant: "_Custom".into(),
                    requires_features: vec![],
                    typed_in_workspace: true,
                },
            ],
        };
        assert!(verify(&catalog, &BTreeSet::new(), &enums, message).is_ok());
        assert!(
            verify(&catalog, &BTreeSet::new(), &enums.replace("m.example", "m.new"), message)
                .is_err()
        );
        assert!(
            verify(&catalog, &BTreeSet::new(), &enums, &message.replace("m.text", "m.notice"))
                .is_err()
        );
        catalog.event_types[0].timeline_disposition.clear();
        assert!(verify(&catalog, &BTreeSet::new(), &enums, message).is_err());
    }
}
