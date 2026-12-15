//! What `message_gen` makes, held as files: the OpenAPI schema of every record and request it
//! generates (`snapshots/openapi/<name>.json`) and the JSON Schema of `ServerEvent`
//! (`snapshots/server_event.json`). A change to the macro, or to an entity, shows here as a diff
//! to review; `ASPEN_UPDATE_SNAPSHOTS=1 cargo test -p aspen_wire --test schema_snapshots` writes
//! the files afresh once the change is meant.
//!
//! They are the schemas the server writes, so a client build (`unknown_values`), whose open enums
//! also read `Unrecognized`, does not check them.

#![cfg(not(feature = "unknown_values"))]

use aspen_wire::message_enum::{schemas, server_event::ServerEvent};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn snapshots() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots")
}

fn updating() -> bool {
    std::env::var_os("ASPEN_UPDATE_SNAPSHOTS").is_some()
}

fn pretty(value: &impl serde::Serialize) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("a schema serializes");
    text.push('\n');
    text
}

/// Compares each expected file with what is on disk, and refuses files on disk nothing expects,
/// so a type the macro no longer makes leaves no snapshot behind.
fn check(dir: &Path, expected: BTreeMap<String, String>) {
    if updating() {
        if dir.exists() {
            std::fs::remove_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(dir).unwrap();
        for (file, text) in &expected {
            std::fs::write(dir.join(file), text).unwrap();
        }
        return;
    }
    let mut problems = Vec::new();
    for (file, text) in &expected {
        match std::fs::read_to_string(dir.join(file)) {
            Ok(held) if held == *text => {}
            Ok(_) => problems.push(format!("{file} differs from what is generated")),
            Err(_) => problems.push(format!("{file} has no snapshot")),
        }
    }
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !expected.contains_key(&name) {
            problems.push(format!("{name} is a snapshot of nothing generated"));
        }
    }
    assert!(
        problems.is_empty(),
        "{}\nrun with ASPEN_UPDATE_SNAPSHOTS=1 once the change is meant, and review the diff",
        problems.join("\n")
    );
}

#[test]
fn generated_openapi_schemas_match_their_snapshots() {
    let mut expected = BTreeMap::new();
    for (name, schema) in schemas() {
        let file = format!("{name}.json");
        assert!(
            expected.insert(file, pretty(&schema)).is_none(),
            "{name} is generated twice"
        );
    }
    check(&snapshots().join("openapi"), expected);
}

#[test]
fn server_event_schema_matches_its_snapshot() {
    let schema = schemars::schema_for!(ServerEvent);
    check(
        &snapshots().join("events"),
        BTreeMap::from([("ServerEvent.json".to_string(), pretty(&schema))]),
    );
}
