//! What a round picture shows for a user or community without an icon. The TypeScript client's
//! `initials.ts`; `spec/initials_vectors.json` holds the two to the same answers.

use unicode_segmentation::UnicodeSegmentation;

/// The first character of the name's first and last words, each a whole grapheme cluster, so an
/// emoji, a flag, or a letter with a combining accent is never cut in half; `?` for a name with
/// no word.
pub fn initials(name: &str) -> String {
    fn first_of(word: Option<&str>) -> &str {
        word.and_then(|word| word.graphemes(true).next())
            .unwrap_or_default()
    }
    let mut words = name.split_whitespace();
    let first = words.next();
    let last = words.next_back();
    let first = match first_of(first) {
        "" => "?",
        first => first,
    };
    format!("{first}{}", first_of(last)).to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        initials: String,
    }

    #[test]
    fn initials_are_as_the_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/initials_vectors.json")).unwrap();
        for case in vectors.cases {
            assert_eq!(initials(&case.name), case.initials, "{:?}", case.name);
        }
    }
}
