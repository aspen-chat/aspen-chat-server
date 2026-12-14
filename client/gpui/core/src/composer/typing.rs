//! Who else is typing, said as a sentence (`typingSentence`, `TypingIndicator`): names for up
//! to three people, joined as the shown language lists things, and "several people" for more,
//! in pieces, so the line can shorten each name when it runs out of room and keep every word
//! around them whole, wherever the language puts them. `spec/typing_sentence_vectors.json`
//! holds the pieces to the TypeScript client's.

use crate::i18n::{self, ListPart, Part, Value, tr};

/// The most people named; more are "several people".
pub const MAX_NAMED: usize = 3;

/// One piece of the typing line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentencePart {
    /// A person's name, by their place among those typing.
    Name(usize),
    Words(String),
}

/// `template`'s `names` slot filled with `list`, the names as a locale lists them.
pub fn fill(template: Vec<Part>, list: &[ListPart]) -> Vec<SentencePart> {
    let mut sentence = Vec::new();
    for part in template {
        match part {
            Part::Slot(name) if name == "names" => {
                sentence.extend(list.iter().map(|piece| match piece {
                    ListPart::Item(at) => SentencePart::Name(*at),
                    ListPart::Words(words) => SentencePart::Words(words.clone()),
                }));
            }
            Part::Slot(other) => sentence.push(SentencePart::Words(other)),
            Part::Text(text) if text.is_empty() => {}
            Part::Text(text) => sentence.push(SentencePart::Words(text)),
        }
    }
    sentence
}

/// What the typing line says of `count` people typing, in the shown language; nothing for
/// none.
pub fn sentence(count: usize) -> Vec<SentencePart> {
    let key = match count {
        0 => return Vec::new(),
        1 => tr::typing::ONE,
        2..=MAX_NAMED => tr::typing::SOME,
        _ => return vec![SentencePart::Words(tr::typing::several())],
    };
    fill(
        i18n::parts(key, &[("names", Value::Slot)]),
        &i18n::list_parts(count),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        vectors: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        locale: String,
        template: String,
        count: usize,
        parts: Vec<Piece>,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum Piece {
        Name { name: usize },
        Text { text: String },
    }

    /// The template split at `{names}`, as the vectors write it.
    fn template_parts(template: &str) -> Vec<Part> {
        let mut parts = Vec::new();
        for (at, text) in template.split("{names}").enumerate() {
            if at > 0 {
                parts.push(Part::Slot("names".into()));
            }
            parts.push(Part::Text(text.to_owned()));
        }
        parts
    }

    #[test]
    fn sentences_pass_the_vectors_the_typescript_client_passes() {
        let vectors: Vectors = serde_json::from_str(include_str!(
            "../../../../../spec/typing_sentence_vectors.json"
        ))
        .unwrap();
        assert!(!vectors.vectors.is_empty());
        for case in vectors.vectors {
            let ours: Vec<Piece> = fill(
                template_parts(&case.template),
                &i18n::list_parts_in(&case.locale, case.count),
            )
            .into_iter()
            .map(|part| match part {
                SentencePart::Name(name) => Piece::Name { name },
                SentencePart::Words(text) => Piece::Text { text },
            })
            .collect();
            assert_eq!(ours, case.parts, "{}", case.name);
        }
    }

    #[test]
    fn names_up_to_three_and_counts_no_one_past_them() {
        assert!(sentence(0).is_empty());
        assert_eq!(
            sentence(1),
            [
                SentencePart::Name(0),
                SentencePart::Words(" is typing…".into())
            ]
        );
        assert_eq!(sentence(3).len(), 6);
        assert_eq!(sentence(4), [SentencePart::Words(tr::typing::several())]);
    }
}
