//! The spelling of what is written, checked by the computer's own spell checker
//! (`aspen_client_spelling`): Enchant or Hunspell on Linux, `NSSpellChecker` on macOS. Every text
//! field is checked but passwords and those whose text is no prose (`InputState::spell_check`), as
//! a browser checks the TypeScript client's.
//!
//! The checker runs on a thread of its own, and a field asks while it is drawn, so it is answered
//! with what is known ([`Shared::misspelled`]): what is not known is asked after, and the fields
//! are drawn again once the answer changes what they mark. Which words are asked after, and what
//! is remembered of the answers, is `core::spelling`'s. What was picked in a message and a bot
//! command's name are no words of a language, which the field written in tells
//! ([`check_written`]).
//!
//! The languages checked are the one the app shows and the system's, followed as the reader
//! chooses another ([`follow_language`]). On Linux, where the system may have no checker, Settings
//! says which is used and takes one the reader chooses ([`card`]).

#[cfg(target_os = "linux")]
mod card;

pub use aspen_client_spelling::Setup;
#[cfg(target_os = "linux")]
pub use card::Entry;

use aspen_client_core::i18n;
use aspen_client_core::net::Storage;
use aspen_client_core::spelling::{self, Passage, Reading, Verdicts};
use aspen_client_spelling::{Answer, Speller};
use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver};
use futures::future::{Either, select};
use gpui_kit::component::input::{SpellChecker, TextareaState, set_default_spell_checker};
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// How long a misspelled word's menu waits for what the word may have been meant to be, after
/// which it opens with no guess.
const GUESSING: Duration = Duration::from_secs(1);

/// What the app holds of the spell checker.
struct Spelling {
    shared: Rc<Shared>,
    /// The languages the checker was last opened for; none before the app shows its first.
    languages: Vec<String>,
    #[cfg(target_os = "linux")]
    card: card::State,
}

impl Global for Spelling {}

/// What every field asks of the checker's thread, and what it has answered.
struct Shared {
    speller: Speller,
    verdicts: RefCell<Verdicts>,
    /// The checker the verdicts are of (`Answer::Opened`).
    epoch: Cell<u64>,
    /// Whether the checker in use has a dictionary to check with.
    checks: Cell<bool>,
    /// Changes with every answer that marks a word otherwise.
    revision: Cell<u64>,
}

impl Shared {
    /// The words of `text` known to be misspelled, those of `named` aside; what is not known yet
    /// is asked after.
    fn misspelled(&self, text: &str, named: &[Range<usize>]) -> Vec<Range<usize>> {
        if !self.checks.get() {
            return Vec::new();
        }
        let words = spelling::words(text, named);
        let Reading { wrong, ask } = self.verdicts.borrow_mut().read(text, &words);
        for passage in ask {
            self.speller.check(passage);
        }
        wrong
    }

    fn guesses(&self, text: &str, word: Range<usize>, cx: &App) -> Task<Vec<SharedString>> {
        let guesses = self.speller.guesses(Passage::of_word(text, word));
        let late = cx.background_executor().timer(GUESSING);
        cx.foreground_executor().spawn(async move {
            match select(guesses, late).await {
                // The thread answers everything it is asked, so it has ended, as it has logged.
                Either::Left((Err(_), _)) => Vec::new(),
                Either::Left((Ok(guesses), _)) => guesses.into_iter().map(Into::into).collect(),
                Either::Right(_) => {
                    log::info!("the spell checker took too long to guess at a word");
                    Vec::new()
                }
            }
        })
    }

    fn learn(&self, word: &str, cx: &mut App) {
        self.verdicts.borrow_mut().learned(word);
        self.speller.learn(word.to_owned());
        self.marks_changed(cx);
    }

    fn marks_changed(&self, cx: &mut App) {
        self.revision.set(self.revision.get() + 1);
        cx.refresh_windows();
    }
}

/// Checks every field's spelling with the checker `setup` finds, once [`follow_language`] says
/// what languages to check. `in_flatpak` is whether the app runs in a Flatpak, where the checker
/// is the runtime's and not the system's; `storage` keeps the checker the reader chose. Called as
/// the app starts, before its first window opens.
pub fn install(setup: Setup, in_flatpak: bool, storage: Rc<dyn Storage>, cx: &mut App) {
    let (said, answers) = mpsc::unbounded();
    let speller = match Speller::start(setup, said) {
        Ok(speller) => speller,
        Err(error) => {
            log::error!("the spell checker's thread could not be started: {error}");
            return;
        }
    };
    let shared = Rc::new(Shared {
        speller,
        verdicts: RefCell::new(Verdicts::new(false)),
        epoch: Cell::new(0),
        checks: Cell::new(false),
        revision: Cell::new(0),
    });
    set_default_spell_checker(EveryField(shared.clone()), cx);
    #[cfg(not(target_os = "linux"))]
    let _ = (in_flatpak, storage);
    cx.set_global(Spelling {
        shared,
        languages: Vec::new(),
        #[cfg(target_os = "linux")]
        card: card::State::new(in_flatpak, storage),
    });
    cx.spawn(async move |cx| listen(answers, cx).await).detach();
}

/// Has the spelling checked in the languages the app shows and the system's, called whenever the
/// app shows a language.
pub fn follow_language(cx: &mut App) {
    if !cx.has_global::<Spelling>() {
        return;
    }
    let languages: Vec<String> = std::iter::once(i18n::shown().locale.clone())
        .chain(crate::language::platform())
        .collect();
    let spelling = cx.global_mut::<Spelling>();
    if spelling.languages == languages {
        return;
    }
    spelling.languages = languages;
    #[cfg(target_os = "linux")]
    spelling.reopen(false);
    #[cfg(not(target_os = "linux"))]
    spelling
        .shared
        .speller
        .open(spelling::Chosen::System, spelling.languages.clone(), true);
}

async fn listen(mut answers: UnboundedReceiver<Answer>, cx: &mut AsyncApp) {
    while let Some(first) = answers.next().await {
        cx.update(|cx| {
            let mut changed = take(first, cx);
            // Whatever else has been answered since, so the windows are drawn again once for it.
            while let Ok(answer) = answers.try_recv() {
                changed |= take(answer, cx);
            }
            if changed {
                cx.global::<Spelling>().shared.clone().marks_changed(cx);
            }
        });
    }
}

/// Takes in what the checker's thread said; whether it changes what fields mark.
fn take(answer: Answer, cx: &mut App) -> bool {
    let shared = cx.global::<Spelling>().shared.clone();
    match answer {
        Answer::Opened {
            found,
            refused,
            reads_the_line,
            epoch,
        } => {
            let replaced = epoch != shared.epoch.get();
            if replaced {
                shared.epoch.set(epoch);
                shared.checks.set(
                    found
                        .as_ref()
                        .is_some_and(|found| !found.dictionaries.is_empty()),
                );
                *shared.verdicts.borrow_mut() = Verdicts::new(reads_the_line);
                log::info!("spelling is checked by {found:?}");
            }
            #[cfg(target_os = "linux")]
            card::opened(found, refused, cx);
            // Only a choice is refused, and there is none to make elsewhere.
            #[cfg(not(target_os = "linux"))]
            let _ = refused;
            replaced
        }
        Answer::Checked {
            passage,
            wrong,
            epoch,
        } => epoch == shared.epoch.get() && shared.verdicts.borrow_mut().answered(&passage, &wrong),
    }
}

/// The checker of every field without one of its own.
struct EveryField(Rc<Shared>);

impl SpellChecker for EveryField {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        self.0.misspelled(text, &[])
    }

    fn revision(&self, _: &App) -> u64 {
        self.0.revision.get()
    }

    fn guesses(&self, text: &str, word: Range<usize>, cx: &App) -> Task<Vec<SharedString>> {
        self.0.guesses(text, word, cx)
    }

    fn learn(&self, word: &str, cx: &mut App) {
        self.0.learn(word, cx);
    }
}

/// Checks `input`, the text of a message being written, leaving alone what `names` says are names
/// (`Field::names`), which is asked as the input is drawn and its menu opened. Nothing where no
/// checker is installed.
pub fn check_written(
    input: &Entity<TextareaState>,
    names: impl Fn(&App) -> Vec<Range<usize>> + 'static,
    cx: &mut App,
) {
    let Some(spelling) = cx.try_global::<Spelling>() else {
        return;
    };
    let shared = spelling.shared.clone();
    input.update(cx, |input, cx| {
        input.set_spell_checker(Some(Rc::new(Written { shared, names })), cx);
    });
}

/// The checker of a message being written.
struct Written<N> {
    shared: Rc<Shared>,
    names: N,
}

impl<N: Fn(&App) -> Vec<Range<usize>>> SpellChecker for Written<N> {
    fn misspelled_words(&self, text: &str, cx: &App) -> Vec<Range<usize>> {
        self.shared.misspelled(text, &(self.names)(cx))
    }

    /// A name changes what is marked of the same text, as one is picked or a pick is undone.
    fn revision(&self, cx: &App) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.shared.revision.get(), (self.names)(cx)).hash(&mut hasher);
        hasher.finish()
    }

    fn guesses(&self, text: &str, word: Range<usize>, cx: &App) -> Task<Vec<SharedString>> {
        self.shared.guesses(text, word, cx)
    }

    fn learn(&self, word: &str, cx: &mut App) {
        self.shared.learn(word, cx);
    }
}
