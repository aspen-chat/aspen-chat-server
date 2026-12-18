//! The computer's own spell checker, for the app's text fields: on Linux Enchant, or Hunspell with
//! the dictionaries the system has, loaded at run time ([`linux`]); on macOS `NSSpellChecker`
//! (`macos`). Nothing is linked and nothing ships: where the computer has none there is none.
//!
//! A checker is slow now and then (a dictionary of megabytes read, guesses for an unlikely word)
//! and its libraries are not all safe to call from several threads, so one thread owns it
//! ([`Speller`]) and answers over a channel: the window's thread asks and never waits. What is
//! asked, and what is remembered of the answers, is `aspen_client_core::spelling`'s.
//!
//! Elsewhere this crate is empty: a web page cannot ask the browser's spell checker about text it
//! draws itself, and the other platforms' are not used yet.

#![cfg(any(target_os = "linux", target_os = "macos"))]

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

use aspen_client_core::spelling::{Chosen, Passage};
use futures::channel::mpsc::UnboundedSender;
use futures::channel::oneshot;
use std::path::PathBuf;
use std::sync::mpsc;

#[cfg(target_os = "linux")]
pub use linux::{Opened, Setup, open};
#[cfg(target_os = "macos")]
pub use macos::{Opened, Setup, open};

/// The most guesses offered for a word, as Chromium's menu offers (`kMaxSuggestions`).
pub const MOST_GUESSES: usize = 5;

/// A spell checker, called from the one thread that opened it.
pub trait Engine {
    /// Whether the checker tells a word's language by the text around it, so that a word is worth
    /// asking again as its line changes (`Verdicts::new`).
    fn reads_the_line(&self) -> bool;

    /// Whether each of the passage's words is misspelled. A word the checker knows nothing of, its
    /// script no language's being checked, or which it failed on, is not.
    fn wrong(&mut self, passage: &Passage) -> Vec<bool>;

    /// What the passage's first word may have been meant to be, best first.
    fn guesses(&mut self, passage: &Passage) -> Vec<String>;

    /// Holds `word` spelled right from now on, in this run and the next.
    fn learn(&mut self, word: &str);
}

/// A checker in use: which it is, and what it checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub checker: Checker,
    /// Where its library was loaded from, where it is a library.
    pub library: Option<PathBuf>,
    /// The dictionaries it checks with, by name (`en_US`), in the reader's order; none where the
    /// checker has none for the reader's languages, when it checks nothing.
    pub dictionaries: Vec<String>,
    /// The folder the dictionaries are read from, where the reader chose one.
    pub folder: Option<PathBuf>,
}

/// The checkers the app knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checker {
    Enchant { version: String },
    Hunspell,
    MacOs,
}

/// Why what the reader chose is not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing is there any more.
    Gone,
    /// The file is no library this computer loads, for the reason the system gives.
    Unloadable(String),
    /// The file is a library, but neither Enchant nor Hunspell.
    NotChecker,
    /// The folder holds no Hunspell dictionary (a `.dic` beside its `.aff`) that could be read.
    NoDictionaries,
    /// The folder is a whole collection of dictionaries with none for the reader's languages.
    NoneOfLanguages,
    /// Dictionaries in a folder are read by Hunspell, which this computer lacks.
    NoHunspell,
}

/// What the spell checker's thread says.
#[derive(Debug)]
pub enum Answer {
    /// A checker was looked for, as asked.
    Opened {
        /// The checker now in use; `None` where the computer has none.
        found: Option<Found>,
        /// Why what was asked for is not what is in use.
        refused: Option<Refusal>,
        /// Whether it reads the line a word is in ([`Engine::reads_the_line`]).
        reads_the_line: bool,
        /// Counts the checkers put in use, so an answer of one since replaced is told apart.
        epoch: u64,
    },
    /// What the checker of `epoch` said of a passage's words.
    Checked {
        passage: Passage,
        wrong: Vec<bool>,
        epoch: u64,
    },
}

enum Ask {
    Open {
        chosen: Chosen,
        languages: Vec<String>,
        kept: bool,
    },
    Check(Passage),
    Guess(Passage, oneshot::Sender<Vec<String>>),
    Learn(String),
}

/// The thread that owns the spell checker, and what is asked of it. Dropped, it ends once it has
/// answered what it was asked.
#[derive(Clone)]
pub struct Speller(mpsc::Sender<Ask>);

impl Speller {
    /// Starts the thread, which uses no checker until one is opened. Answers go to `answers`.
    pub fn start(setup: Setup, answers: UnboundedSender<Answer>) -> std::io::Result<Speller> {
        let (asks, asked) = mpsc::channel();
        std::thread::Builder::new()
            .name("spelling".to_owned())
            .spawn(move || run(&setup, &asked, &answers))?;
        Ok(Speller(asks))
    }

    /// Uses what `chosen` names to check a reader of `languages`, in their order; answered with
    /// [`Answer::Opened`]. Where it may not be used the checker in use stays; `kept` says the
    /// choice is one of an earlier run, which falls back to the system's checker instead.
    pub fn open(&self, chosen: Chosen, languages: Vec<String>, kept: bool) {
        self.ask(Ask::Open {
            chosen,
            languages,
            kept,
        });
    }

    /// Asks after a passage's words; answered with [`Answer::Checked`], or not at all where there
    /// is no checker.
    pub fn check(&self, passage: Passage) {
        self.ask(Ask::Check(passage));
    }

    /// What the passage's one word may have been meant to be.
    pub fn guesses(&self, passage: Passage) -> oneshot::Receiver<Vec<String>> {
        let (reply, guesses) = oneshot::channel();
        self.ask(Ask::Guess(passage, reply));
        guesses
    }

    /// Holds `word` spelled right, in the reader's own dictionary.
    pub fn learn(&self, word: String) {
        self.ask(Ask::Learn(word));
    }

    fn ask(&self, ask: Ask) {
        if self.0.send(ask).is_err() {
            log::error!("the spell checker's thread has ended");
        }
    }
}

fn run(setup: &Setup, asked: &mpsc::Receiver<Ask>, answers: &UnboundedSender<Answer>) {
    let mut using: Option<Opened> = None;
    let mut epoch = 0;
    for ask in asked {
        match ask {
            Ask::Open {
                chosen,
                languages,
                kept,
            } => {
                let mut refused = None;
                let opened = match open(setup, &chosen, &languages) {
                    Ok(opened) => Some(opened),
                    Err(refusal) => {
                        log::info!("the spell checker chosen is not used: {refusal:?}");
                        refused = Some(refusal);
                        kept.then(|| open(setup, &Chosen::System, &languages).unwrap_or(None))
                    }
                };
                if let Some(opened) = opened {
                    using = opened;
                    epoch += 1;
                }
                let sent = answers.unbounded_send(Answer::Opened {
                    found: using.as_ref().map(|using| using.found.clone()),
                    refused,
                    reads_the_line: using
                        .as_ref()
                        .is_some_and(|using| using.engine.reads_the_line()),
                    epoch,
                });
                if sent.is_err() {
                    return;
                }
            }
            Ask::Check(passage) => {
                let Some(using) = &mut using else { continue };
                let wrong = using.engine.wrong(&passage);
                let sent = answers.unbounded_send(Answer::Checked {
                    passage,
                    wrong,
                    epoch,
                });
                if sent.is_err() {
                    return;
                }
            }
            Ask::Guess(passage, reply) => {
                let guesses = using
                    .as_mut()
                    .map(|using| using.engine.guesses(&passage))
                    .unwrap_or_default();
                // The reader may have closed what the guesses were for.
                let _ = reply.send(guesses);
            }
            Ask::Learn(word) => {
                if let Some(using) = &mut using {
                    using.engine.learn(&word);
                }
            }
        }
    }
}
