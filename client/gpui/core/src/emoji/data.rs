//! Every unicode emoji the picker offers, with its names in each language it is named in
//! (`emojiData.ts`, `emojiNames.ts`): the TypeScript client's picker's own data, which the build
//! script reads (`build/emoji.rs`), so the names the box completes and the picker searches are
//! the ones the TypeScript client's are. A language's names are unpacked the first time they are
//! asked for, and kept.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

include!(concat!(env!("OUT_DIR"), "/emoji.rs"));

/// One emoji as the picker lists it.
#[derive(Debug)]
pub struct EmojiRecord {
    pub glyph: &'static str,
    pub category: Category,
    /// For one that takes skin tones, its glyph in each, lightest first.
    pub tones: Option<[&'static str; 5]>,
}

/// The skin tone the picker draws emoji in (`SkinTones`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkinTone {
    #[default]
    Neutral,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl SkinTone {
    pub const ALL: [SkinTone; 6] = [
        SkinTone::Neutral,
        SkinTone::Light,
        SkinTone::MediumLight,
        SkinTone::Medium,
        SkinTone::MediumDark,
        SkinTone::Dark,
    ];

    /// Its place among an emoji's tones, `None` for none.
    fn index(self) -> Option<usize> {
        match self {
            SkinTone::Neutral => None,
            SkinTone::Light => Some(0),
            SkinTone::MediumLight => Some(1),
            SkinTone::Medium => Some(2),
            SkinTone::MediumDark => Some(3),
            SkinTone::Dark => Some(4),
        }
    }
}

impl EmojiRecord {
    /// The glyph in `tone`, where it takes one.
    pub fn in_tone(&self, tone: SkinTone) -> &'static str {
        match (self.tones, tone.index()) {
            (Some(tones), Some(at)) => tones[at],
            (Some(_) | None, None) | (None, Some(_)) => self.glyph,
        }
    }
}

/// Every emoji, in the picker's order.
pub fn all() -> &'static [EmojiRecord] {
    EMOJI
}

static BY_GLYPH: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    let mut by_glyph = HashMap::new();
    for (at, emoji) in EMOJI.iter().enumerate() {
        by_glyph.insert(emoji.glyph, at);
        for tone in emoji.tones.iter().flatten() {
            by_glyph.insert(*tone, at);
        }
    }
    by_glyph
});

/// The place in [`all`] of the emoji `glyph` is, in any of its skin tones, as a reaction or a
/// message names it; `None` for a glyph the picker does not offer.
pub fn find(glyph: &str) -> Option<usize> {
    BY_GLYPH.get(glyph).copied()
}

/// What `glyph` is called in `language`, its fullest name, for assistive technology.
pub fn name_of(glyph: &str, language: EmojiLanguage) -> Option<&'static str> {
    names(language).emoji[find(glyph)?]
        .last()
        .map(String::as_str)
}

/// A language the picker names emoji in, by its place in the list `emojiData.ts` loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmojiLanguage(usize);

impl EmojiLanguage {
    /// Its tag as `emojiData.ts` spells it (`en-gb`, `zh-hant`).
    pub fn tag(self) -> &'static str {
        LANGUAGES[self.0].0
    }

    fn of(tag: &str) -> Option<EmojiLanguage> {
        LANGUAGES
            .iter()
            .position(|(known, _)| *known == tag)
            .map(EmojiLanguage)
    }

    pub fn english() -> EmojiLanguage {
        EmojiLanguage::of("en").expect("the picker names emoji in English")
    }
}

/// The language emoji are named in for what the reader asked of the app (`emojiLanguageFor`): a
/// catalogue they chose, or, for `automatic`, the first of the platform's languages (most
/// preferred first) the picker has, each matched from its whole tag down to its language alone
/// (`zh-Hant-TW` finds `zh-hant`, `en-US` finds `en`); English when none is. A pseudo-locale's
/// names are English, since it is made from English.
pub fn language_for(choice: &str, platform: &[String]) -> EmojiLanguage {
    let chosen = [choice.to_owned()];
    let wanted = if choice == crate::i18n::AUTOMATIC {
        platform
    } else {
        &chosen[..]
    };
    for tag in wanted {
        let lowered = tag.to_lowercase();
        // Platforms that write `zh_Hant_TW` mean what a browser writes as `zh-Hant-TW`.
        let parts: Vec<&str> = lowered.split(['-', '_']).collect();
        for take in (1..=parts.len()).rev() {
            if let Some(language) = EmojiLanguage::of(&parts[..take].join("-")) {
                return language;
            }
        }
    }
    EmojiLanguage::english()
}

/// One language's names of the picker's categories and emoji.
#[derive(Debug)]
pub struct Names {
    /// The heading of the emoji the reader picks most ([`super::frequent`]).
    pub frequent: String,
    /// Each category's heading, in the order of [`Category::ALL`].
    pub headings: Vec<String>,
    /// Each emoji's names, by its place in [`all`]; the last is the fullest.
    pub emoji: Vec<Vec<String>>,
}

impl Names {
    pub fn heading(&self, category: Category) -> &str {
        // `Category` is declared in the order of `ALL`, which the headings are in.
        &self.headings[category as usize]
    }
}

static NAMES: LazyLock<Vec<OnceLock<Names>>> =
    LazyLock::new(|| LANGUAGES.iter().map(|_| OnceLock::new()).collect());

/// `language`'s names, unpacked the first time they are asked for.
pub fn names(language: EmojiLanguage) -> &'static Names {
    NAMES[language.0].get_or_init(|| {
        let packed = LANGUAGES[language.0].1;
        let bytes = miniz_oxide::inflate::decompress_to_vec(packed)
            .expect("the build script deflated what it wrote");
        let text = String::from_utf8(bytes).expect("the names are UTF-8");
        let mut lines = text.lines();
        let frequent = lines
            .next()
            .expect("the build script writes the most used emoji's heading")
            .to_owned();
        let headings = lines
            .by_ref()
            .take(Category::ALL.len())
            .map(str::to_owned)
            .collect();
        let emoji = lines
            .map(|line| line.split('\u{1f}').map(str::to_owned).collect())
            .collect();
        Names {
            frequent,
            headings,
            emoji,
        }
    })
}

/// The emoji, by their place in [`all`], whose names begin with `query` or hold it, at most
/// `limit` (`searchEmojiNames`): those of which a name begins with it first, in the picker's
/// order, then those of which one holds it. `query` is matched as written in lower case.
pub fn search_names(names: &[Vec<String>], query: &str, limit: usize) -> Vec<usize> {
    let query = query.to_lowercase();
    let mut starts = Vec::new();
    let mut holds = Vec::new();
    for (at, emoji) in names.iter().enumerate() {
        let full = emoji.last().map(String::as_str).unwrap_or_default();
        if full.starts_with(&query) || emoji.iter().any(|name| name.starts_with(&query)) {
            starts.push(at);
        } else if emoji.iter().any(|name| name.contains(&query)) {
            holds.push(at);
        }
        if starts.len() >= limit {
            break;
        }
    }
    starts.extend(holds);
    starts.truncate(limit);
    starts
}

/// Whether an emoji named `names` is among what the picker's search for `search` finds: one of
/// its names holds the search, trimmed and in lower case (`useFilter`'s `hasMatch`).
pub fn picker_finds(names: &[String], search: &str) -> bool {
    let search = search.trim().to_lowercase();
    names
        .iter()
        .any(|name| name.to_lowercase().contains(&search))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vectors() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../../spec/emoji_completion_vectors.json"
        ))
        .expect("the vectors read")
    }

    #[test]
    fn names_are_searched_as_the_vectors_say() {
        let file = vectors();
        let search = &file["search"];
        let emoji = search["emoji"].as_array().expect("emoji");
        let names: Vec<Vec<String>> = emoji
            .iter()
            .map(|e| serde_json::from_value(e["names"].clone()).expect("names"))
            .collect();
        for case in search["cases"].as_array().expect("cases") {
            let limit = case["limit"].as_u64().expect("a limit") as usize;
            let found: Vec<&serde_json::Value> =
                search_names(&names, case["query"].as_str().expect("a query"), limit)
                    .into_iter()
                    .map(|at| &emoji[at]["glyph"])
                    .collect();
            let wanted: Vec<&serde_json::Value> =
                case["glyphs"].as_array().expect("glyphs").iter().collect();
            assert_eq!(found, wanted, "{}", case["name"]);
        }
    }

    #[test]
    fn languages_are_chosen_as_the_vectors_say() {
        for case in vectors()["language"].as_array().expect("language") {
            let platform: Vec<String> =
                serde_json::from_value(case["platform"].clone()).expect("platform");
            let choice = case["choice"].as_str().expect("a choice");
            assert_eq!(
                language_for(choice, &platform).tag(),
                case["language"].as_str().expect("a language"),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn every_language_names_every_emoji_and_category() {
        assert!(LANGUAGES.len() > 1);
        for (at, (tag, _)) in LANGUAGES.iter().enumerate() {
            let names = names(EmojiLanguage(at));
            assert_eq!(names.headings.len(), Category::ALL.len(), "{tag}");
            assert_eq!(names.emoji.len(), EMOJI.len(), "{tag}");
            assert!(names.emoji.iter().all(|emoji| !emoji.is_empty()), "{tag}");
        }
    }

    #[test]
    fn each_category_is_declared_at_its_place_in_all() {
        for (at, category) in Category::ALL.into_iter().enumerate() {
            assert_eq!(category as usize, at, "{category:?}");
        }
    }

    #[test]
    fn english_names_the_grinning_face() {
        let names = names(EmojiLanguage::english());
        let found = search_names(&names.emoji, "grinning", 3);
        assert_eq!(EMOJI[found[0]].glyph, "😀");
        assert_eq!(names.heading(Category::SmileysPeople), "people & body");
    }

    #[test]
    fn an_emoji_is_found_and_named_in_any_of_its_tones() {
        let english = EmojiLanguage::english();
        assert_eq!(name_of("👋", english), name_of("👋🏽", english));
        assert!(name_of("👋", english).is_some_and(|name| name.contains("wav")));
        assert_eq!(find("not an emoji"), None);
    }

    #[test]
    fn a_skin_tone_is_the_emoji_s_variation_holding_it() {
        let wave = EMOJI.iter().find(|e| e.glyph == "👋").unwrap();
        assert_eq!(wave.in_tone(SkinTone::Neutral), "👋");
        assert_eq!(wave.in_tone(SkinTone::Medium), "👋🏽");
        let grin = EMOJI.iter().find(|e| e.glyph == "😀").unwrap();
        assert_eq!(grin.in_tone(SkinTone::Dark), "😀");
    }

    #[test]
    fn the_picker_finds_a_search_held_in_any_name() {
        let names = vec!["grinning face".to_owned(), "smile".to_owned()];
        assert!(picker_finds(&names, " GRIN "));
        assert!(picker_finds(&names, "mil"));
        assert!(!picker_finds(&names, "frown"));
    }
}
