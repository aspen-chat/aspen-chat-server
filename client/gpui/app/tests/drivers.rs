//! What the drivers (`examples/`) must agree on, checked before any of them runs.

use std::path::{Path, PathBuf};

/// The drivers' own sources, every `.rs` file under `examples/`.
fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// Every message box is labelled "Message" and told apart by its placeholder, so a driver that
/// looks a box up by its placeholder as a label finds nothing, and only fails once it runs. The
/// placeholders are written in `support::drive::BoxOf` alone, which `message_box` and the
/// helpers beside it match against each box's placeholder.
#[test]
fn drivers_find_message_boxes_by_placeholder() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut found = Vec::new();
    sources(&examples, &mut found);
    assert!(found.len() > 20, "the drivers were not found");
    let home = examples.join("support").join("drive.rs");
    let placeholders = [
        "message_placeholder(",
        "dms::placeholder(",
        "threads::placeholder(",
    ];
    let mut wrong = Vec::new();
    for path in found.iter().filter(|path| **path != home) {
        let text = std::fs::read_to_string(path).unwrap();
        for (line, written) in text.lines().enumerate() {
            if placeholders.iter().any(|name| written.contains(name)) {
                wrong.push(format!(
                    "{}:{}: name the box with support::drive::message_box (BoxOf), not its placeholder",
                    path.strip_prefix(&examples).unwrap().display(),
                    line + 1
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
