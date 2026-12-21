//! Finding settings by what they are called (`features/settings-search/match.ts`): every word of
//! a query must be found, folded, in an entry's label, hint, place, or tags. The surfaces' indexes
//! and what each entry leads to are the app's; this is the matching both clients do alike, held
//! together by `spec/settings_search_vectors.json`.

use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};

/// What an entry is searched by, in the language shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Described {
    /// What it is called, in the words its control shows.
    pub label: String,
    /// The words under it.
    pub hint: Option<String>,
    /// Where it lives, outermost first: a tab, a section, a dialog.
    pub place: Vec<String>,
    /// Other words people may look for it by, a catalogue string of its own.
    pub tags: Option<String>,
}

/// `text` as the search compares it: lower-cased by the rules of `locale` (first, since Turkish
/// lower-cases "İ" whole, which its taken-apart form would not be), compatibility-decomposed, and
/// with its marks taken off, so "é" is found by "e" and "ｆｕｌｌ" by "full". A locale that does
/// not parse is lower-cased by the root's rules.
pub fn fold(text: &str, locale: &str) -> String {
    let language = locale
        .parse::<LanguageIdentifier>()
        .unwrap_or(LanguageIdentifier::UNKNOWN);
    let lowered = CaseMapper::new().lowercase_to_string(text, &language);
    let categories = CodePointMapData::<GeneralCategory>::new();
    DecomposingNormalizerBorrowed::new_nfkd()
        .normalize_iter(lowered.chars())
        .filter(|c| !GeneralCategoryGroup::Mark.contains(categories.get(*c)))
        .collect()
}

/// The words of `query`, folded, split on white space, which must each be found.
pub fn query_words(query: &str, locale: &str) -> Vec<String> {
    fold(query, locale)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Where in `entries` those every word of `query` is found in lie: those found in the label alone
/// first, then the rest, each in the index's order. A query of no words finds nothing.
pub fn search(entries: &[Described], query: &str, locale: &str) -> Vec<usize> {
    let words = query_words(query, locale);
    if words.is_empty() {
        return Vec::new();
    }
    let mut in_label = Vec::new();
    let mut elsewhere = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        let label = fold(&entry.label, locale);
        let all = std::iter::once(entry.label.as_str())
            .chain(entry.hint.as_deref())
            .chain(entry.place.iter().map(String::as_str))
            .chain(entry.tags.as_deref())
            .map(|text| fold(text, locale))
            .collect::<Vec<_>>()
            .join("\n");
        if !words.iter().all(|word| all.contains(word.as_str())) {
            continue;
        }
        if words.iter().all(|word| label.contains(word.as_str())) {
            in_label.push(at);
        } else {
            elsewhere.push(at);
        }
    }
    in_label.extend(elsewhere);
    in_label
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        fold: Vec<Fold>,
        words: Vec<Words>,
        search: Search,
    }

    #[derive(Deserialize)]
    struct Fold {
        text: String,
        locale: String,
        folded: String,
    }

    #[derive(Deserialize)]
    struct Words {
        query: String,
        locale: String,
        words: Vec<String>,
    }

    #[derive(Deserialize)]
    struct Search {
        entries: Vec<Entry>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Entry {
        id: String,
        label: String,
        hint: Option<String>,
        place: Vec<String>,
        tags: Option<String>,
    }

    #[derive(Deserialize)]
    struct Case {
        query: String,
        found: Vec<String>,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!(
            "../../../../spec/settings_search_vectors.json"
        ))
        .expect("the settings search's vectors")
    }

    #[test]
    fn folds_as_the_vectors_do() {
        let vectors = vectors();
        assert!(!vectors.fold.is_empty());
        for case in vectors.fold {
            assert_eq!(fold(&case.text, &case.locale), case.folded, "{}", case.text);
        }
    }

    #[test]
    fn splits_queries_as_the_vectors_do() {
        let vectors = vectors();
        assert!(!vectors.words.is_empty());
        for case in vectors.words {
            assert_eq!(
                query_words(&case.query, &case.locale),
                case.words,
                "{:?}",
                case.query
            );
        }
    }

    /// What the catalogue puts before a string that begins with a Latin word, in a language read
    /// from the right, keeps none of its words from being found.
    #[test]
    fn finds_a_label_that_begins_with_a_mark() {
        use crate::i18n::{self, tr};
        i18n::show(i18n::resolve(i18n::MIRRORED, &[]));
        let label = tr::settings::hints::zoom_keys("Ctrl");
        i18n::show(i18n::resolve("en", &[]));
        assert!(!label.starts_with("Ctrl"));
        let entry = Described {
            label,
            ..Described::default()
        };
        for query in ["ctrl", "Ctrl +"] {
            assert_eq!(search(std::slice::from_ref(&entry), query, "ar-XB"), [0]);
        }
    }

    #[test]
    fn finds_as_the_vectors_do() {
        let Search { entries, cases } = vectors().search;
        assert!(!cases.is_empty());
        let described: Vec<Described> = entries
            .iter()
            .map(|entry| Described {
                label: entry.label.clone(),
                hint: entry.hint.clone(),
                place: entry.place.clone(),
                tags: entry.tags.clone(),
            })
            .collect();
        for case in cases {
            let found: Vec<&str> = search(&described, &case.query, "en")
                .into_iter()
                .map(|at| entries[at].id.as_str())
                .collect();
            assert_eq!(found, case.found, "{:?}", case.query);
        }
    }
}
