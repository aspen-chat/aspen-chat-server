//! What of a text being written has its spelling checked, and what is remembered of the answers:
//! the decisions between a text field and whichever spell checker the computer has (`app`'s
//! `spelling`, on Enchant, Hunspell, or macOS's own).
//!
//! A word is checked only where it is prose ([`prose`]: not code, a link, a tag, or an emoji), and
//! only where a language being checked is written in its script ([`Languages::write`]), as
//! Chromium asks before it marks a word (`SpellCheck::IsWordInSupportedScript` in
//! `components/spellcheck/renderer/spellcheck.cc`): an English dictionary knows nothing of
//! 日本語, русский, or עברית, so it says nothing of them.

use aspen_client_markup::prose::prose;
use icu_experimental::displaynames::multi::LocaleDisplayNamesFormatter;
use icu_locale::{LocaleCanonicalizer, LocaleExpander};
use icu_locale_core::{LanguageIdentifier, Locale, subtags};
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup, Script};
use icu_properties::{CodePointMapData, PropertyParser};
use icu_segmenter::{WordSegmenter, WordSegmenterBorrowed};
use serde::Serialize;
use serde_json::{Value, json};
use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::ops::Range;
use std::sync::LazyLock;

/// The most characters a checked word has. A longer run of letters is no dictionary's word, and
/// Hunspell refuses words near twice as long outright.
const MOST_WORD_CHARACTERS: usize = 64;

/// The most words of one text that are checked, from its start: a long document's every word
/// several times over, and half of what [`Verdicts`] remembers, so a text never pushes out the
/// verdicts it is itself drawn by.
const MOST_WORDS: usize = 16_384;

/// The most dictionaries loaded at once. Each is megabytes, and every one of them accepting words
/// makes a misspelling likelier to pass.
pub const MOST_DICTIONARIES: usize = 8;

static WORDS: LazyLock<WordSegmenterBorrowed<'static>> =
    LazyLock::new(|| WordSegmenter::new_dictionary(Default::default()));

/// The words of `text` whose spelling is checked, as byte ranges in order: its prose's words by
/// Unicode's rules (UAX #29, with ICU4X's dictionaries for the scripts written without spaces)
/// but for those touching `named`, the stretches standing for something picked (a tag, a custom
/// emoji, a command's name).
///
/// A word is letters and the marks that join them. One holding anything else (a digit, a dot, an
/// underscore) is a number, a file's name, or an identifier, and a single letter is an initial, so
/// none of those is checked; nor is a word written straight after `@` or `#`, a tag typed by hand.
pub fn words(text: &str, named: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for stretch in prose(text) {
        let source = &text[stretch.clone()];
        let mut start = 0;
        // Told from what lies between words by their characters: ICU4X's own kind of segment is
        // none for a Devanagari word before a space.
        for end in WORDS.segment_str(source) {
            let word = start..end;
            start = end;
            if !is_checked(source, word.clone()) {
                continue;
            }
            let word = stretch.start + word.start..stretch.start + word.end;
            if named
                .iter()
                .any(|named| named.start < word.end && word.start < named.end)
            {
                continue;
            }
            found.push(word);
            if found.len() == MOST_WORDS {
                return found;
            }
        }
    }
    found
}

/// Whether the word at `range` of `text` is one to check, by its characters and what it follows.
fn is_checked(text: &str, range: Range<usize>) -> bool {
    let categories = CodePointMapData::<GeneralCategory>::new();
    let mut letters = 0;
    for (count, c) in text[range.clone()].chars().enumerate() {
        let category = categories.get(c);
        if GeneralCategoryGroup::Letter.contains(category) {
            letters += 1;
        } else if !GeneralCategoryGroup::Mark.contains(category) && !joins_letters(c) {
            return false;
        }
        if count == MOST_WORD_CHARACTERS {
            return false;
        }
    }
    if letters < 2 || text[..range.start].ends_with(['@', '#']) {
        return false;
    }
    // A character reference (`&nbsp;`) is a character, not a word.
    !(text[..range.start].ends_with('&') && text[range.end..].starts_with(';'))
}

/// Whether `c` stands between the letters of one word: apostrophes, the Hebrew geresh and
/// gershayim, the Catalan middle dot, a soft hyphen, and the joiners that shape letters.
fn joins_letters(c: char) -> bool {
    matches!(
        c,
        '\'' | '\u{2019}' | '\u{5F3}' | '\u{5F4}' | '\u{B7}' | '\u{AD}' | '\u{200C}' | '\u{200D}'
    )
}

/// A language as a dictionary or the reader's settings name it, filled out and spelled one way:
/// `en_US`, `sr@latin`, and `ca_ES-valencia` alike.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Language {
    language: subtags::Language,
    script: Option<subtags::Script>,
    /// As named; `None` where none was.
    region: Option<subtags::Region>,
    /// The region the language is likeliest of (`en`'s is `US`).
    likely_region: Option<subtags::Region>,
}

impl Language {
    fn of(name: &str) -> Option<Language> {
        let id = identifier(name)?;
        let region = id.region;
        let mut full = id;
        LocaleExpander::new_extended().maximize(&mut full);
        let mut likely = LanguageIdentifier {
            region: None,
            ..full.clone()
        };
        LocaleExpander::new_extended().maximize(&mut likely);
        Some(Language {
            language: full.language,
            script: full.script,
            region,
            likely_region: likely.region,
        })
    }

    /// Whether a dictionary of `other` is one of this language too, its region aside.
    fn same(&self, other: &Language) -> bool {
        self.language == other.language && self.script == other.script
    }
}

/// The language a dictionary or a setting names, in the spelling BCP 47 settles on; `None` for a
/// name that is no language's (`C`, `POSIX`).
fn identifier(name: &str) -> Option<LanguageIdentifier> {
    let (name, modifier) = name.split_once('@').unwrap_or((name, ""));
    let name = name.split('.').next().unwrap_or(name).replace('_', "-");
    // A dictionary's own name may go on past its language's (`de-DE-frami-old-spelling`).
    let mut id = name.parse::<LanguageIdentifier>().ok().or_else(|| {
        let subtags: Vec<&str> = name.split('-').collect();
        (1..subtags.len())
            .rev()
            .find_map(|kept| subtags[..kept].join("-").parse().ok())
    })?;
    if id.language.is_unknown() || name.eq_ignore_ascii_case("posix") {
        return None;
    }
    id.script = match modifier {
        "latin" => Some(subtags::script!("Latn")),
        "cyrillic" => Some(subtags::script!("Cyrl")),
        _ => id.script,
    };
    let mut locale = Locale::from(id);
    LocaleCanonicalizer::new_common().canonicalize(&mut locale);
    let mut id = locale.id;
    // Norwegian, which `no` names too.
    if id.language == subtags::language!("nb") {
        id.language = subtags::language!("no");
    }
    Some(id)
}

/// The language a dictionary is of, or a setting names, in the shown language's words ("American
/// English"), leaving out what a dictionary's name goes on to say; `name` itself where it is none's.
pub fn language_name(name: &str) -> String {
    let locale: Locale = (crate::i18n::shown().locale.parse())
        .unwrap_or_else(|_| "en".parse().expect("en is a locale"));
    identifier(name)
        .and_then(|mut id| {
            id.variants.clear();
            let names = LocaleDisplayNamesFormatter::try_new((&locale).into(), Default::default());
            Some(names.ok()?.of(&id.into()).into_owned())
        })
        .unwrap_or_else(|| name.to_owned())
}

/// Which of the dictionaries there are, by name, to check a reader of `reader`'s languages with,
/// in the reader's order: for each, the dictionary of its region; or, where none of the language
/// is taken yet, one of no region, the one of the region it is likeliest of, or the first by name.
/// At most [`MOST_DICTIONARIES`].
pub fn dictionaries(reader: &[String], there: &[String]) -> Vec<String> {
    let mut there: Vec<(&String, Language)> = there
        .iter()
        .filter_map(|name| Some((name, Language::of(name)?)))
        .collect();
    // A plain name before its variants (`de_DE` before `de_DE_frami`).
    there.sort_by(|(a, _), (b, _)| (a.len(), a).cmp(&(b.len(), b)));
    let reader: Vec<Language> = reader.iter().filter_map(|tag| Language::of(tag)).collect();
    let mut taken: Vec<(&String, &Language)> = Vec::new();
    let mut take = |name, language| {
        if taken.len() < MOST_DICTIONARIES && !taken.iter().any(|(taken, _)| *taken == name) {
            taken.push((name, language));
        }
    };
    // Every region the reader names first, so `en` from the app does not choose before `en-GB`
    // from the system.
    for wanted in &reader {
        let exact = there.iter().find(|(_, there)| {
            there.same(wanted) && wanted.region.is_some() && there.region == wanted.region
        });
        if let Some((name, language)) = exact {
            take(name, language);
        }
    }
    for wanted in &reader {
        let mut same = there.iter().filter(|(_, there)| there.same(wanted));
        if taken.iter().any(|(_, taken)| taken.same(wanted)) {
            continue;
        }
        let best = same
            .clone()
            .find(|(_, there)| there.region.is_none())
            .or_else(|| {
                same.clone()
                    .find(|(_, there)| there.region == wanted.likely_region)
            })
            .or_else(|| same.next());
        if let Some((name, language)) = best
            && taken.len() < MOST_DICTIONARIES
        {
            taken.push((name, language));
        }
    }
    taken.into_iter().map(|(name, _)| name.clone()).collect()
}

/// The scripts each of some languages is written in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Languages(Vec<Vec<Script>>);

impl Languages {
    /// Of the languages `names` name, as dictionaries are named.
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Languages {
        let mut languages: Vec<Vec<Script>> = Vec::new();
        for name in names {
            let scripts = scripts_of(name);
            if !scripts.is_empty() && !languages.contains(&scripts) {
                languages.push(scripts);
            }
        }
        Languages(languages)
    }

    /// Whether one of the languages is written in every script `word` is.
    pub fn write(&self, word: &str) -> bool {
        self.0.iter().any(|scripts| writes(scripts, word))
    }
}

/// Whether the language `name` names is written in every script `word` is.
pub fn writes_in(name: &str, word: &str) -> bool {
    writes(&scripts_of(name), word)
}

fn writes(scripts: &[Script], word: &str) -> bool {
    let of = CodePointMapData::<Script>::new();
    word.chars().all(|c| {
        let script = of.get(c);
        matches!(script, Script::Common | Script::Inherited) || scripts.contains(&script)
    })
}

/// The scripts the language `name` names is written in; none for a name that is no language's.
fn scripts_of(name: &str) -> Vec<Script> {
    let Some(script) = Language::of(name).and_then(|language| language.script) else {
        return Vec::new();
    };
    // The codes ISO 15924 gives to several scripts written together.
    let codes: &[&str] = match script.as_str() {
        "Jpan" | "Hrkt" => &["Hani", "Hira", "Kana"],
        "Kore" => &["Hang", "Hani"],
        "Hans" | "Hant" | "Hanb" => &["Hani", "Bopo"],
        code => &[code],
    };
    codes
        .iter()
        .filter_map(|code| PropertyParser::<Script>::new().get_strict(code))
        .collect()
}

/// Words to ask a spell checker of, and the text they stand in, whose language a checker may tell
/// by the whole of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    pub text: String,
    pub words: Vec<Range<usize>>,
}

impl Passage {
    /// The one word at `word` of `text`, in its line.
    pub fn of_word(text: &str, word: Range<usize>) -> Passage {
        let start = text[..word.start].rfind('\n').map_or(0, |at| at + 1);
        let end = text[word.end..]
            .find('\n')
            .map_or(text.len(), |at| word.end + at);
        Passage {
            text: text[start..end].to_owned(),
            words: std::iter::once(word.start - start..word.end - start).collect(),
        }
    }

    pub fn written(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(|word| &self.text[word.clone()])
    }
}

/// What is known of a text's words ([`Verdicts::read`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// The words known to be misspelled, as byte ranges.
    pub wrong: Vec<Range<usize>>,
    /// What the checker has yet to be asked.
    pub ask: Vec<Passage>,
}

/// How a word stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// The checker was asked and has not answered; the word is not marked meanwhile.
    Asked,
    Right,
    Wrong,
}

/// What a spell checker has said of the words asked of it, so each is asked once and a text is
/// drawn without waiting on the checker. Bounded: what was not read lately is forgotten, and asked
/// again when it is next drawn.
#[derive(Debug)]
pub struct Verdicts {
    /// Whether the checker tells a word's language by the text around it (macOS's does), so a
    /// word is asked again as its line changes. One it once accepted stays right: a word is right
    /// when any language accepts it.
    by_passage: bool,
    words: Recent<String, Standing>,
    /// The lines asked, by their hash, where `by_passage`.
    lines: Recent<u64, ()>,
}

impl Verdicts {
    pub fn new(by_passage: bool) -> Verdicts {
        Verdicts {
            by_passage,
            words: Recent::new(2 * MOST_WORDS),
            lines: Recent::new(MOST_WORDS),
        }
    }

    /// What is known of `words` of `text` ([`words`]), and what to ask. What is given to ask is
    /// noted as asked, so it is asked once however often the text is drawn before the answer.
    pub fn read(&mut self, text: &str, words: &[Range<usize>]) -> Reading {
        let mut reading = Reading::default();
        let mut words = words.iter().peekable();
        let mut line_start = 0;
        for line in text.split_inclusive('\n') {
            let line_range = line_start..line_start + line.len();
            line_start = line_range.end;
            let mut of_line = Vec::new();
            let mut unknown = Vec::new();
            while let Some(word) = words.next_if(|word| word.start < line_range.end) {
                let written = &text[word.clone()];
                let in_line = word.start - line_range.start..word.end - line_range.start;
                of_line.push(in_line.clone());
                match self.words.get(written) {
                    Some(Standing::Wrong) => reading.wrong.push(word.clone()),
                    Some(Standing::Right | Standing::Asked) => {}
                    None => {
                        self.words.put(written.to_owned(), Standing::Asked);
                        unknown.push(in_line);
                    }
                }
            }
            let ask = if !self.by_passage {
                unknown
            } else if of_line.is_empty() {
                Vec::new()
            } else {
                let mut hasher = DefaultHasher::new();
                line.hash(&mut hasher);
                let line = hasher.finish();
                if unknown.is_empty() && self.lines.get(&line).is_some() {
                    Vec::new()
                } else {
                    self.lines.put(line, ());
                    of_line
                }
            };
            if !ask.is_empty() {
                reading.ask.push(Passage {
                    text: line.to_owned(),
                    words: ask,
                });
            }
        }
        reading
    }

    /// Takes the checker's answer to `passage`, whether each of its words is spelled wrong;
    /// whether that changes how a text already drawn is marked.
    pub fn answered(&mut self, passage: &Passage, wrong: &[bool]) -> bool {
        let mut changed = false;
        for (word, wrong) in passage.written().zip(wrong) {
            let (standing, marks) = match (self.words.get(word), wrong) {
                (Some(Standing::Right), _) => (Standing::Right, false),
                (Some(Standing::Wrong), false) => (Standing::Right, true),
                (Some(Standing::Wrong), true) => (Standing::Wrong, false),
                (Some(Standing::Asked) | None, false) => (Standing::Right, false),
                (Some(Standing::Asked) | None, true) => (Standing::Wrong, true),
            };
            self.words.put(word.to_owned(), standing);
            changed |= marks;
        }
        changed
    }

    /// Holds `word` right from now on, the reader having said so.
    pub fn learned(&mut self, word: &str) {
        self.words.put(word.to_owned(), Standing::Right);
    }
}

/// A map of the last entries read or written: at least `half` of them and at most twice that.
/// Entries move from the older half as they are read, and the older half goes when the newer is
/// full.
#[derive(Debug)]
struct Recent<K, V> {
    half: usize,
    newer: HashMap<K, V>,
    older: HashMap<K, V>,
}

impl<K: Hash + Eq, V: Copy> Recent<K, V> {
    fn new(half: usize) -> Self {
        Recent {
            half,
            newer: HashMap::new(),
            older: HashMap::new(),
        }
    }

    fn get<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        if let Some(held) = self.newer.get(key) {
            return Some(*held);
        }
        let (key, held) = self.older.remove_entry(key)?;
        self.put(key, held);
        Some(held)
    }

    fn put(&mut self, key: K, value: V) {
        if self.newer.len() >= self.half && !self.newer.contains_key(&key) {
            self.older = std::mem::take(&mut self.newer);
        }
        self.older.remove(&key);
        self.newer.insert(key, value);
    }
}

/// The spell checker a reader chose on this device, where the system's own may be absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "url")]
pub enum Chosen {
    /// The system's, as it is found.
    #[default]
    System,
    /// A library the reader picked in a file dialog, as a `file:` URL, which writes any path a
    /// computer allows where a string would not.
    Library(String),
    /// A folder of dictionaries the reader picked, as a `file:` URL.
    Dictionaries(String),
}

impl Chosen {
    /// A choice as kept; `None` for one this build does not know.
    pub fn parse(raw: &Value) -> Option<Chosen> {
        if *raw == json!({"kind": "system"}) {
            return Some(Chosen::System);
        }
        let url = raw.get("url")?.as_str()?.to_owned();
        match raw.get("kind")?.as_str()? {
            "library" => Some(Chosen::Library(url)),
            "dictionaries" => Some(Chosen::Dictionaries(url)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked<'a>(text: &'a str, named: &[Range<usize>]) -> Vec<&'a str> {
        words(text, named)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn words_are_unicodes_and_not_only_asciis() {
        for (text, expected) in [
            ("Hello, wurld!", vec!["Hello", "wurld"]),
            ("don't l\u{2019}amour", vec!["don't", "l\u{2019}amour"]),
            ("naïve cafe\u{301}", vec!["naïve", "cafe\u{301}"]),
            ("привет мир", vec!["привет", "мир"]),
            ("שלום עולם", vec!["שלום", "עולם"]),
            ("नमस्ते दुनिया", vec!["नमस्ते", "दुनिया"]),
            // Thai is written without spaces; its words are its dictionary's.
            ("สวัสดีครับ", vec!["สวัสดี", "ครับ"]),
            ("col·legi", vec!["col·legi"]),
        ] {
            assert_eq!(checked(text, &[]), expected, "{text:?}");
        }
    }

    #[test]
    fn numbers_identifiers_and_initials_are_not_checked() {
        assert_eq!(
            checked("42 3rd mp3 main.rs snake_case J. Smith x 1,000", &[]),
            ["Smith"]
        );
        assert_eq!(checked(&"a".repeat(MOST_WORD_CHARACTERS + 1), &[]), [""; 0]);
        assert_eq!(checked(&"a".repeat(MOST_WORD_CHARACTERS), &[]).len(), 1);
    }

    #[test]
    fn what_is_not_prose_is_not_checked() {
        assert_eq!(
            checked(
                "Teh `cmd wrod` at exmaple.org/teh, :blobcta: @kaet #genral fish&nbsp;chips",
                &[]
            ),
            ["Teh", "at", "fish", "chips"]
        );
    }

    #[test]
    fn what_was_picked_is_not_checked() {
        let text = "ask @Kaet Smiht now";
        assert_eq!(
            checked(text, std::slice::from_ref(&(4..15))),
            ["ask", "now"]
        );
        // A word beside what was picked is still a word.
        assert_eq!(
            checked("wrod @Kaet", std::slice::from_ref(&(5..10))),
            ["wrod"]
        );
    }

    #[test]
    fn a_word_is_checked_only_by_a_language_written_in_its_script() {
        let english = Languages::of(["en_US"]);
        assert!(english.write("wurld"));
        assert!(english.write("don\u{2019}t"));
        for word in ["日本語", "русский", "עברית", "ไทย", "wоrld"] {
            // The last holds a Cyrillic о.
            assert!(!english.write(word), "{word}");
        }
        let both = Languages::of(["en_US", "ru_RU"]);
        assert!(both.write("русский") && both.write("world"));
        assert!(!both.write("wоrld"), "no one language writes both scripts");
        assert!(Languages::of(["sr_RS"]).write("реч"));
        assert!(Languages::of(["sr-Latn_RS"]).write("reč"));
        assert!(!Languages::of(["sr@latin"]).write("реч"));
        assert!(Languages::of(["ko_KR"]).write("한국어"));
        assert!(Languages::of(["ja"]).write("日本語です"));
        assert!(!Languages::of(["C", "POSIX"]).write("word"));
    }

    #[test]
    fn dictionaries_are_the_readers_languages() {
        let there = names(&[
            "de_DE_frami",
            "de_DE",
            "en_AU",
            "en_GB",
            "en_US",
            "es_ES",
            "es_MX",
            "nb_NO",
            "sr-Latn_RS",
            "sr_RS",
            "sv",
        ]);
        for (reader, expected) in [
            // The app's language and the system's: the system's region is the reader's.
            (names(&["en", "en-GB"]), vec!["en_GB"]),
            (names(&["en"]), vec!["en_US"]),
            (names(&["en-NZ"]), vec!["en_US"]),
            (names(&["es-MX", "en-US", "en"]), vec!["es_MX", "en_US"]),
            (names(&["en-US", "en-GB"]), vec!["en_US", "en_GB"]),
            (names(&["de-AT"]), vec!["de_DE"]),
            (names(&["no"]), vec!["nb_NO"]),
            (names(&["sr"]), vec!["sr_RS"]),
            (names(&["sr-Latn"]), vec!["sr-Latn_RS"]),
            (names(&["sv-FI"]), vec!["sv"]),
            (names(&["ja-JP", "C"]), vec![]),
        ] {
            assert_eq!(dictionaries(&reader, &there), expected, "{reader:?}");
        }
    }

    #[test]
    fn a_dictionarys_language_is_named_in_words() {
        crate::i18n::show(crate::i18n::resolve("en", &[]));
        for (name, said) in [
            ("en_US", "American English"),
            ("de_DE_frami", "German (Germany)"),
            ("sv", "Swedish"),
            ("C", "C"),
        ] {
            assert_eq!(language_name(name), said);
        }
        crate::i18n::show(crate::i18n::resolve("es", &[]));
        assert_eq!(language_name("sv"), "sueco");
        crate::i18n::show(crate::i18n::resolve("en", &[]));
    }

    #[test]
    fn no_more_dictionaries_are_chosen_than_may_be_loaded() {
        let regions = [
            "US", "GB", "AU", "CA", "NZ", "ZA", "IE", "IN", "JM", "TT", "ZW",
        ];
        let there: Vec<String> = regions.iter().map(|r| format!("en_{r}")).collect();
        let reader: Vec<String> = regions.iter().map(|r| format!("en-{r}")).collect();
        assert_eq!(dictionaries(&reader, &there).len(), MOST_DICTIONARIES);
    }

    #[test]
    fn a_word_is_asked_after_in_its_line() {
        for (text, word, line) in [
            ("one\ntwo wrod\nthree", 8..12, "two wrod"),
            ("wrod", 0..4, "wrod"),
            ("a\nwrod", 2..6, "wrod"),
            ("wrod\n", 0..4, "wrod"),
        ] {
            let passage = Passage::of_word(text, word);
            assert_eq!(passage.text, line);
            assert_eq!(passage.written().collect::<Vec<_>>(), ["wrod"]);
        }
    }

    /// Reads `text`, answering each ask as `wrong` says, and answers what is marked after.
    fn marked<'a>(
        verdicts: &mut Verdicts,
        text: &'a str,
        wrong: impl Fn(&str) -> bool,
    ) -> Vec<&'a str> {
        let all = words(text, &[]);
        for passage in verdicts.read(text, &all).ask {
            let answers: Vec<bool> = passage.written().map(&wrong).collect();
            verdicts.answered(&passage, &answers);
        }
        let reading = verdicts.read(text, &all);
        assert_eq!(reading.ask, [], "asked again");
        reading.wrong.into_iter().map(|word| &text[word]).collect()
    }

    #[test]
    fn a_word_is_asked_once_and_marked_once_answered() {
        let mut verdicts = Verdicts::new(false);
        let text = "teh cat\nteh dog";
        let all = words(text, &[]);
        let reading = verdicts.read(text, &all);
        assert!(reading.wrong.is_empty());
        let asked: Vec<Vec<&str>> = reading.ask.iter().map(|p| p.written().collect()).collect();
        assert_eq!(asked, [vec!["teh", "cat"], vec!["dog"]]);
        assert_eq!(verdicts.read(text, &all), Reading::default());
        assert!(verdicts.answered(&reading.ask[0], &[true, false]));
        assert!(!verdicts.answered(&reading.ask[1], &[false]));
        assert_eq!(verdicts.read(text, &all).wrong, [0..3, 8..11]);
        // Only what is new is asked as the text goes on.
        let text = "teh cat\nteh dog barsk";
        let ask = verdicts.read(text, &words(text, &[])).ask;
        assert_eq!(ask.len(), 1);
        assert_eq!(ask[0].written().collect::<Vec<_>>(), ["barsk"]);
        verdicts.learned("teh");
        assert!(verdicts.read(text, &words(text, &[])).wrong.is_empty());
    }

    #[test]
    fn a_checker_that_reads_the_line_is_asked_again_as_it_changes() {
        let mut verdicts = Verdicts::new(true);
        // Alone the word reads as a misspelled English one; in its sentence as German.
        assert_eq!(marked(&mut verdicts, "Hallo", |_| true), ["Hallo"]);
        assert_eq!(
            marked(&mut verdicts, "Hallo, wie geht es", |_| false),
            [""; 0]
        );
        // Once right, it stays right.
        assert_eq!(
            marked(&mut verdicts, "Hallo wrod", |word| word != "x"),
            ["wrod"]
        );
    }

    #[test]
    fn what_is_remembered_is_bounded_and_one_text_never_forgets_itself() {
        let mut verdicts = Verdicts::new(false);
        let long: String = (0..MOST_WORDS + 500)
            .map(|i| format!("{} ", letters(i)))
            .collect();
        let all = words(&long, &[]);
        assert_eq!(all.len(), MOST_WORDS);
        for round in 0..6 {
            let text = long.replace('q', &"z".repeat(round + 1));
            marked(&mut verdicts, &text, |_| true);
            let held = verdicts.words.newer.len() + verdicts.words.older.len();
            assert!(held <= 4 * MOST_WORDS, "{held} words held");
        }
    }

    /// The `i`th of as many distinct words as are asked for.
    fn letters(mut i: usize) -> String {
        let mut word = String::from("wq");
        loop {
            word.push(char::from(b'a' + (i % 25) as u8));
            i /= 25;
            if i == 0 {
                return word;
            }
        }
    }

    #[test]
    fn a_choice_is_kept_as_it_was_made() {
        for chosen in [
            Chosen::System,
            Chosen::Library("file:///opt/lib%FF.so".to_owned()),
            Chosen::Dictionaries("file:///home/a/d".to_owned()),
        ] {
            let kept = serde_json::to_value(&chosen).unwrap();
            assert_eq!(Chosen::parse(&kept), Some(chosen));
        }
        assert_eq!(Chosen::parse(&json!({"kind": "cloud", "url": "x"})), None);
        assert_eq!(Chosen::parse(&json!("library")), None);
    }
}
