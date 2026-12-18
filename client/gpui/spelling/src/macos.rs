//! macOS's spell checker, `NSSpellChecker`, which is always there. It tells the language of each
//! sentence itself where the person's settings leave it to (Keyboard's "Automatic by Language"),
//! as WebKit asks it to (`TextCheckerMac.mm`), and Learn writes to the person's own dictionary,
//! which every app reads.
//!
//! AppKit's classes that are not confined to the main thread may be used from any one thread, and
//! this one is called from the spell checker's alone.

use crate::{Checker, Engine, Found, MOST_GUESSES, Refusal};
use aspen_client_core::spelling::{Chosen, Languages, Passage};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{NSRange, NSString, NSTextCheckingType};
use std::ops::Range;

/// What this checker is opened with: nothing, since the system keeps it.
#[derive(Clone, Debug, Default)]
pub struct Setup;

/// A checker in use.
pub struct Opened {
    pub engine: Box<dyn Engine>,
    pub found: Found,
}

/// The system's checker, whatever was `chosen`: there is no other, and its languages are the ones
/// the person chose in the system's settings.
pub fn open(_: &Setup, _: &Chosen, _: &[String]) -> Result<Option<Opened>, Refusal> {
    let checker = MacOs::open();
    let found = Found {
        checker: Checker::MacOs,
        library: None,
        dictionaries: checker.languages.clone(),
        folder: None,
    };
    Ok(Some(Opened {
        engine: Box::new(checker),
        found,
    }))
}

struct MacOs {
    checker: Retained<NSSpellChecker>,
    /// Tells this app's text apart, as the checker asks of each document.
    tag: isize,
    /// The languages the checker has, as macOS names them (`en_GB`), and what they are written in.
    languages: Vec<String>,
    written_in: Languages,
}

impl MacOs {
    fn open() -> MacOs {
        autoreleasepool(|_| {
            let checker = NSSpellChecker::sharedSpellChecker();
            let languages: Vec<String> = checker
                .availableLanguages()
                .iter()
                .map(|language| language.to_string())
                .collect();
            MacOs {
                tag: NSSpellChecker::uniqueSpellDocumentTag(),
                written_in: Languages::of(languages.iter().map(String::as_str)),
                languages,
                checker,
            }
        })
    }
}

impl Drop for MacOs {
    fn drop(&mut self) {
        self.checker.closeSpellDocumentWithTag(self.tag);
    }
}

impl Engine for MacOs {
    fn reads_the_line(&self) -> bool {
        true
    }

    fn wrong(&mut self, passage: &Passage) -> Vec<bool> {
        autoreleasepool(|_| {
            let text = NSString::from_str(&passage.text);
            let mut types = NSTextCheckingType::Spelling;
            if self.checker.automaticallyIdentifiesLanguages() {
                types |= NSTextCheckingType::Orthography;
            }
            // SAFETY: there are no options to be of another type, and neither the orthography nor
            // the count of words is asked for.
            let results = unsafe {
                self.checker
                    .checkString_range_types_options_inSpellDocumentWithTag_orthography_wordCount(
                        &text,
                        NSRange::new(0, text.length()),
                        types.0,
                        None,
                        self.tag,
                        None,
                        std::ptr::null_mut(),
                    )
            };
            let misspelled: Vec<Range<usize>> = results
                .iter()
                .filter(|result| result.resultType() == NSTextCheckingType::Spelling)
                .map(|result| {
                    let range = result.range();
                    range.location..range.location + range.length
                })
                .collect();
            let units = Units::of(&passage.text);
            passage
                .words
                .iter()
                .zip(passage.written())
                .map(|(range, word)| {
                    let range = units.range(range);
                    self.written_in.write(word)
                        && misspelled
                            .iter()
                            .any(|wrong| wrong.start < range.end && range.start < wrong.end)
                })
                .collect()
        })
    }

    fn guesses(&mut self, passage: &Passage) -> Vec<String> {
        let Some(word) = passage.words.first() else {
            return Vec::new();
        };
        autoreleasepool(|_| {
            let range = Units::of(&passage.text).range(word);
            self.checker
                .guessesForWordRange_inString_language_inSpellDocumentWithTag(
                    NSRange::new(range.start, range.len()),
                    &NSString::from_str(&passage.text),
                    None,
                    self.tag,
                )
                .into_iter()
                .flat_map(|guesses| guesses.to_vec())
                .take(MOST_GUESSES)
                .map(|guess| guess.to_string())
                .collect()
        })
    }

    fn learn(&mut self, word: &str) {
        autoreleasepool(|_| self.checker.learnWord(&NSString::from_str(word)));
    }
}

/// A text's places in UTF-16 code units, which `NSString` counts in, by their bytes.
struct Units<'a>(&'a str);

impl<'a> Units<'a> {
    fn of(text: &'a str) -> Units<'a> {
        Units(text)
    }

    fn range(&self, bytes: &Range<usize>) -> Range<usize> {
        let start = self.0[..bytes.start].encode_utf16().count();
        start..start + self.0[bytes.clone()].encode_utf16().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_core::spelling::words;

    fn passage(text: &str) -> Passage {
        Passage {
            text: text.to_owned(),
            words: words(text, &[]),
        }
    }

    fn misspelled(text: &str) -> Vec<String> {
        let opened = open(&Setup, &Chosen::System, &[]).unwrap().unwrap();
        let mut engine = opened.engine;
        let passage = passage(text);
        let wrong = engine.wrong(&passage);
        passage
            .written()
            .zip(wrong)
            .filter(|(_, wrong)| *wrong)
            .map(|(word, _)| word.to_owned())
            .collect()
    }

    /// A misspelled English word after characters of two UTF-16 units each is found, and other
    /// languages' words are left alone. Learn is never called: it writes to the person's own
    /// dictionary.
    #[test]
    fn the_systems_checker_finds_a_misspelled_word_among_other_languages() {
        assert_eq!(
            misspelled("😀😀 The quick brown fox definately jumps over 日本語 today"),
            ["definately"]
        );
        assert_eq!(misspelled("日本語を書いています"), [""; 0]);
        assert_eq!(
            misspelled("The quick brown fox jumps over the lazy dog"),
            [""; 0]
        );
    }

    #[test]
    fn the_systems_checker_guesses_a_misspelled_word() {
        let opened = open(&Setup, &Chosen::System, &[]).unwrap().unwrap();
        assert_eq!(opened.found.checker, Checker::MacOs);
        assert!(
            opened
                .found
                .dictionaries
                .iter()
                .any(|name| name.starts_with("en"))
        );
        let mut engine = opened.engine;
        assert!(engine.reads_the_line());
        let text = "They definately came";
        let at = text.find("definately").unwrap();
        let guesses = engine.guesses(&Passage {
            text: text.to_owned(),
            words: vec![at..at + "definately".len()],
        });
        assert!(
            guesses.iter().any(|guess| guess == "definitely"),
            "{guesses:?}"
        );
        assert!(guesses.len() <= MOST_GUESSES);
    }
}
