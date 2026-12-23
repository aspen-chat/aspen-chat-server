//! The emoji the picker and the message box's colon completion offer, made from the data the
//! TypeScript client's picker ships (`emoji-picker-react`'s `dist/data/emojis-<tag>.json`, laid
//! out by `pnpm install` in `client/`), in the languages its `emojiData.ts` loads.
//!
//! Every language's file lists the same emoji in the same order and differs only in their names
//! and the categories' headings, so the emoji themselves (glyph, category, skin tones) are one
//! table, and each language is its headings and names, compressed, since all of them together
//! are several megabytes of text and a reader needs one.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The picker's categories in the order it draws them (`categoriesOrdered` in its
/// `categoryConfig.ts`, less the recently used and the community's own): each by its key in the
/// data and its variant of the `Category` this writes.
const CATEGORIES: [(&str, &str); 8] = [
    ("smileys_people", "SmileysPeople"),
    ("animals_nature", "AnimalsNature"),
    ("food_drink", "FoodDrink"),
    ("travel_places", "TravelPlaces"),
    ("activities", "Activities"),
    ("objects", "Objects"),
    ("symbols", "Symbols"),
    ("flags", "Flags"),
];

/// The key of the heading of the emoji the reader picks most (`Categories.SUGGESTED`).
const FREQUENT: &str = "suggested";

/// The skin tones a variation is found by, lightest first (`SkinTones` in the picker).
const TONES: [&str; 5] = ["1f3fb", "1f3fc", "1f3fd", "1f3fe", "1f3ff"];

/// What separates one emoji's names, and what ends an emoji (or a heading).
const NAME_SEPARATOR: char = '\u{1f}';
const RECORD_SEPARATOR: char = '\n';

/// The languages `emojiData.ts` loads, each `(tag, file stem)`, read from its `LOADERS`, one
/// entry to a line as `  tag: () => import("emoji-picker-react/dist/data/emojis-<stem>.json"),`.
/// Any other line inside it fails the build, so a change of its form is seen here.
fn languages(source: &str, path: &Path) -> Vec<(String, String)> {
    let start = source
        .find("const LOADERS = {")
        .unwrap_or_else(|| panic!("{} has no `const LOADERS = {{`", path.display()));
    let body = &source[start..];
    let mut found = Vec::new();
    for line in body.lines().skip(1) {
        let line = line.trim();
        if line.starts_with('}') {
            return found;
        }
        let (tag, rest) = line
            .split_once(": () => import(\"emoji-picker-react/dist/data/emojis-")
            .unwrap_or_else(|| panic!("{}: LOADERS holds `{line}`", path.display()));
        let stem = rest
            .strip_suffix(".json\"),")
            .unwrap_or_else(|| panic!("{}: LOADERS holds `{line}`", path.display()));
        found.push((tag.trim_matches('"').to_owned(), stem.to_owned()));
    }
    panic!("{}: LOADERS does not end", path.display());
}

fn glyph(unified: &str) -> String {
    unified
        .split('-')
        .map(|hex| {
            u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or_else(|| panic!("emoji data: {unified} is no code point sequence"))
        })
        .collect()
}

struct Emoji {
    unified: String,
    /// Its category's variant.
    category: &'static str,
    variations: Vec<String>,
}

/// The emoji a language's file lists, in order, with its headings and names written as the
/// blob this module compresses.
fn read(path: &Path) -> (Vec<Emoji>, String) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| {
        panic!(
            "reading {}: {error}. Run `pnpm install` in client/ first.",
            path.display()
        )
    });
    let data: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut blob = String::new();
    for key in std::iter::once(FREQUENT).chain(CATEGORIES.map(|(key, _)| key)) {
        let heading = data["categories"][key]["name"]
            .as_str()
            .unwrap_or_else(|| panic!("{}: no heading for {key}", path.display()));
        assert!(!heading.contains([NAME_SEPARATOR, RECORD_SEPARATOR]));
        blob.push_str(heading);
        blob.push(RECORD_SEPARATOR);
    }
    let emojis = data["emojis"]
        .as_object()
        .unwrap_or_else(|| panic!("{}: no emojis", path.display()));
    let mut listed: Vec<&str> = emojis
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "custom")
        .collect();
    listed.sort_unstable();
    let mut known = CATEGORIES.map(|(key, _)| key);
    known.sort_unstable();
    assert_eq!(
        listed,
        known,
        "{}: its categories are not the ones this build knows",
        path.display()
    );
    let mut table = Vec::new();
    for (key, category) in CATEGORIES {
        for emoji in emojis[key].as_array().expect("a category is a list") {
            let unified = emoji["u"].as_str().expect("an emoji's `u`").to_owned();
            let names: Vec<&str> = emoji["n"]
                .as_array()
                .expect("an emoji's `n`")
                .iter()
                .map(|name| name.as_str().expect("a name is text"))
                .collect();
            for name in &names {
                assert!(
                    !name.contains([NAME_SEPARATOR, RECORD_SEPARATOR]),
                    "{}: {unified}'s name {name:?}",
                    path.display()
                );
            }
            blob.push_str(&names.join(&NAME_SEPARATOR.to_string()));
            blob.push(RECORD_SEPARATOR);
            let variations = emoji["v"]
                .as_array()
                .map(|all| {
                    all.iter()
                        .map(|v| v.as_str().expect("a variation is text").to_owned())
                        .collect()
                })
                .unwrap_or_default();
            table.push(Emoji {
                unified,
                category,
                variations,
            });
        }
    }
    (table, blob)
}

/// Writes `emoji.rs` and each language's blob into `out`; returns the files read.
pub fn generate(manifest: &Path, out: &Path) -> Vec<PathBuf> {
    let loaders = manifest.join("../../packages/app/src/features/emoji/emojiData.ts");
    let data = manifest.join("../../packages/app/node_modules/emoji-picker-react/dist/data");
    let source = std::fs::read_to_string(&loaders)
        .unwrap_or_else(|error| panic!("reading {}: {error}", loaders.display()));
    let languages = languages(&source, &loaders);
    let mut read_from = vec![loaders];
    let mut table: Option<Vec<Emoji>> = None;
    let mut rust = String::new();
    writeln!(
        rust,
        "/// Each language the picker names emoji in, by the tag `emojiData.ts` gives it, and its\n\
         /// headings and names, deflated: a line for the most used emoji's heading, a line per\n\
         /// category, then a line per emoji of [`EMOJI`],\n\
         /// its names separated by U+001F.\n\
         pub(super) static LANGUAGES: &[(&str, &[u8])] = &["
    )
    .unwrap();
    for (tag, stem) in &languages {
        let path = data.join(format!("emojis-{stem}.json"));
        let (emoji, blob) = read(&path);
        match &table {
            None => table = Some(emoji),
            Some(first) => assert!(
                first.len() == emoji.len()
                    && first.iter().zip(&emoji).all(|(a, b)| a.unified == b.unified
                        && a.category == b.category
                        && a.variations == b.variations),
                "{} lists other emoji than the first language's",
                path.display()
            ),
        }
        let compressed = miniz_oxide::deflate::compress_to_vec(blob.as_bytes(), 9);
        let file = out.join(format!("emoji-{stem}.deflate"));
        std::fs::write(&file, compressed).expect("writing a language's emoji names");
        writeln!(
            rust,
            "    ({tag:?}, include_bytes!({:?})),",
            file.display().to_string()
        )
        .unwrap();
        read_from.push(path);
    }
    writeln!(rust, "];\n").unwrap();
    let table = table.expect("emojiData.ts loads a language");
    let variants: Vec<&str> = CATEGORIES.iter().map(|(_, variant)| *variant).collect();
    writeln!(
        rust,
        "/// A category the picker sorts emoji into, declared in its order.\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\n\
         pub enum Category {{ {} }}\n\n\
         impl Category {{\n    \
             /// Every category, in the picker's order.\n    \
             pub const ALL: [Category; {}] = [{}];\n\
         }}\n",
        variants.join(", "),
        variants.len(),
        variants
            .iter()
            .map(|variant| format!("Category::{variant}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    writeln!(
        rust,
        "/// Every emoji the picker offers, in its order: its glyph, its category, and, for one that\n\
         /// takes skin tones, the glyph of each, lightest first.\n\
         pub(super) static EMOJI: &[EmojiRecord] = &["
    )
    .unwrap();
    for emoji in &table {
        let tones = if emoji.variations.is_empty() {
            "None".to_owned()
        } else {
            // The picker's variation for a tone is the first that holds its code, and the
            // emoji as it is where none does (`emojiVariationUnified`).
            let each: Vec<String> = TONES
                .iter()
                .map(|tone| {
                    let unified = emoji
                        .variations
                        .iter()
                        .find(|variation| variation.contains(tone))
                        .unwrap_or(&emoji.unified);
                    format!("{:?}", glyph(unified))
                })
                .collect();
            format!("Some([{}])", each.join(", "))
        };
        writeln!(
            rust,
            "    EmojiRecord {{ glyph: {:?}, category: Category::{}, tones: {tones} }},",
            glyph(&emoji.unified),
            emoji.category
        )
        .unwrap();
    }
    writeln!(rust, "];").unwrap();
    std::fs::write(out.join("emoji.rs"), rust).expect("writing the emoji table");
    read_from
}
