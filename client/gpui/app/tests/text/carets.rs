//! `spec/text/caret_vectors.json`: where Chromium's caret stops as the arrow keys move it through
//! each case with the `caret` feature (`client/gpui/scripts/caret_vectors.mjs` writes it).

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Deserialize)]
struct File {
    cases: Vec<Walk>,
}

/// One case's stops, as UTF-8 byte offsets: `right` from the line's left end to its right end,
/// pressing the right arrow, and `left` back again.
#[derive(Deserialize)]
pub struct Walk {
    pub id: String,
    pub right: Vec<usize>,
    pub left: Vec<usize>,
}

pub fn walks() -> BTreeMap<String, Walk> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/text/caret_vectors.json");
    let file: File = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    file.cases
        .into_iter()
        .map(|walk| (walk.id.clone(), walk))
        .collect()
}
