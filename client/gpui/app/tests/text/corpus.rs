//! `spec/text/corpus.json`, the text Aspen promises to draw right.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Deserialize)]
struct File {
    features: BTreeMap<String, String>,
    cases: Vec<Case>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Case {
    pub id: String,
    pub text: String,
    pub features: Vec<Feature>,
}

/// The checks a case takes beyond those every case takes, as the corpus's `features` names them.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Feature {
    HanByLanguage,
    Caret,
    Wrap,
}

impl Feature {
    const ALL: [Self; 3] = [Self::HanByLanguage, Self::Caret, Self::Wrap];
}

pub fn cases() -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/text/corpus.json");
    let file: File = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // The file's own list of features is the one `Feature` must match, so neither names one the
    // other lacks.
    let mut named: Vec<Feature> = file
        .features
        .keys()
        .map(|name| {
            serde_json::from_value(serde_json::Value::String(name.clone()))
                .unwrap_or_else(|_| panic!("the corpus names {name:?}, which these checks lack"))
        })
        .collect();
    named.sort();
    assert_eq!(
        named,
        Feature::ALL,
        "the corpus lacks a feature these checks have"
    );
    file.cases
}
