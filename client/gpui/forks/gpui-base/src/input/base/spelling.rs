//! Spell checking: the words a [`SpellChecker`] does not know are underlined
//! as they are typed, and the context menu opened on one offers what the
//! checker suggests for it.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{Action, App, Context, Global, SharedString, Task, Window, actions};
use serde::Deserialize;

use super::{InputBaseState, kind::InputModeKind};

/// What tells an input's words spelled right from wrong: the platform's spell
/// checker, a dictionary the app ships, or anything else that can.
///
/// Aspen fork: [`set_default_spell_checker`] gives one to every input, as a
/// browser checks every text field; [`InputBaseState::spell_checker`] gives an
/// input one of its own, and [`InputBaseState::spell_check`] leaves an input's
/// words alone. A password, revealed or not, a code editor, and an input that
/// cannot be edited are never checked.
pub trait SpellChecker {
    /// The UTF-8 byte ranges of the words in `text` that are misspelled, in
    /// order.
    ///
    /// Aspen fork: called while drawing, so it answers at once with what is
    /// known. A checker that learns more later changes its [`Self::revision`]
    /// and has the windows drawn again.
    fn misspelled_words(&self, text: &str, cx: &App) -> Vec<Range<usize>>;

    /// Aspen fork: changes whenever the same text may be answered otherwise,
    /// which is when an input asks again.
    fn revision(&self, _: &App) -> u64 {
        0
    }

    /// What the word at `word` of `text` may have been meant to be, best first.
    ///
    /// Aspen fork: the context menu opens once this is answered, so a checker
    /// that may be slow bounds how long it takes.
    fn guesses(&self, text: &str, word: Range<usize>, cx: &App) -> Task<Vec<SharedString>>;

    /// Accept `word` as spelled right from now on.
    fn learn(&self, word: &str, cx: &mut App);
}

/// Aspen fork: what checks an input without a checker of its own.
struct DefaultSpellChecker(Rc<dyn SpellChecker>);

impl Global for DefaultSpellChecker {}

/// Aspen fork: check the spelling of every input with `checker`, those already
/// made too, but for one with a checker of its own
/// ([`InputBaseState::spell_checker`]) or none ([`InputBaseState::spell_check`]).
pub fn set_default_spell_checker(checker: impl SpellChecker + 'static, cx: &mut App) {
    cx.set_global(DefaultSpellChecker(Rc::new(checker)));
}

/// Replace the misspelled word the context menu was opened on.
#[derive(Action, Clone, PartialEq, Eq, Deserialize)]
#[action(namespace = input, no_json)]
pub struct CorrectSpelling {
    /// The word to put in its place.
    pub replacement: SharedString,
}

actions!(
    input,
    [
        /// Accept the misspelled word the context menu was opened on.
        LearnSpelling
    ]
);

/// A misspelled word: where it is, what it is, and the checker's guesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misspelling {
    /// Its UTF-8 byte range in the input's text.
    pub range: Range<usize>,
    pub word: SharedString,
    pub guesses: Vec<SharedString>,
}

/// How an input is checked, and what was last found.
#[derive(Default)]
pub(crate) struct Spelling {
    /// The input's own checker, ahead of the default.
    checker: Option<Rc<dyn SpellChecker>>,
    off: bool,
    /// Whether the input was ever masked. Revealing a password makes it no
    /// prose (Chromium's `HasBeenPasswordField`).
    secret: bool,
    /// The misspelled ranges, and the revisions of the text and of the checker
    /// they were found at.
    found: RefCell<Option<((u64, u64), Rc<[Range<usize>]>)>>,
    /// The text's revision and the caret as typing last left them.
    typed: Option<(u64, usize)>,
    /// Whether the misspelled words are underlined: a line of text only while
    /// it is focused, as browsers do, an area always.
    shown: bool,
    /// The misspelled word the context menu was last opened on, and the text's
    /// revision then.
    menu: Option<(u64, Misspelling)>,
    /// The menu waiting for the checker's guesses.
    opening: Option<Task<()>>,
    /// Whether the context menu was last opened from the keyboard.
    from_keyboard: bool,
}

impl Spelling {
    /// Notes whether the input is masked and whether its misspelled words are
    /// underlined, for the frame being made.
    pub(super) fn prepare(&mut self, masked: bool, shown: bool) {
        self.secret |= masked;
        self.shown = shown;
    }

    /// Notes that typing left the text at `revision` and the caret at `cursor`.
    pub(super) fn typed(&mut self, revision: u64, cursor: usize) {
        self.typed = Some((revision, cursor));
    }

    /// Notes that the caret was moved, which ends the word being typed.
    pub(super) fn moved(&mut self) {
        self.typed = None;
    }
}

impl<M: InputModeKind> InputBaseState<M> {
    /// Check the input's spelling with `checker`.
    pub fn spell_checker(mut self, checker: impl SpellChecker + 'static) -> Self {
        self.spelling.checker = Some(Rc::new(checker));
        self
    }

    /// Aspen fork: whether the input's spelling is checked, where something
    /// can; on unless turned off here, as HTML's `spellcheck` attribute is.
    pub fn spell_check(mut self, on: bool) -> Self {
        self.spelling.off = !on;
        self
    }

    /// Check the input's spelling with `checker`, or with `None` the default's.
    pub fn set_spell_checker(
        &mut self,
        checker: Option<Rc<dyn SpellChecker>>,
        cx: &mut Context<Self>,
    ) {
        self.spelling.checker = checker;
        self.spelling.found.take();
        cx.notify();
    }

    /// What checks the input now, if anything does.
    fn spelling_checker(&self, cx: &App) -> Option<Rc<dyn SpellChecker>> {
        let spelling = &self.spelling;
        if spelling.off
            || spelling.secret
            || self.masked
            || !self.is_editable()
            || self.is_code_editor()
        {
            return None;
        }
        spelling.checker.clone().or_else(|| {
            cx.try_global::<DefaultSpellChecker>()
                .map(|default| default.0.clone())
        })
    }

    /// The UTF-8 byte ranges of the misspelled words, checked again only
    /// when the text or what the checker knows has changed.
    pub(crate) fn misspelled_words(&self, cx: &App) -> Rc<[Range<usize>]> {
        let Some(checker) = self.spelling_checker(cx) else {
            return Rc::new([]);
        };
        let revisions = (self.document_revision, checker.revision(cx));
        if let Some((of, ranges)) = self.spelling.found.borrow().as_ref()
            && *of == revisions
        {
            return ranges.clone();
        }
        let ranges: Rc<[Range<usize>]> = checker
            .misspelled_words(&self.text.to_string(), cx)
            .into();
        *self.spelling.found.borrow_mut() = Some((revisions, ranges.clone()));
        ranges
    }

    /// The misspelled words to underline: all but the one being written.
    ///
    /// Aspen fork: that is, as in Chromium (`CurrentWordIfTypingInPartialWord`
    /// in `hot_mode_spell_check_requester.cc`), the one the caret is in or at
    /// the end of since it was last typed at, and what an input method is
    /// composing. A word the caret was moved to is underlined like any other.
    pub(crate) fn misspellings_shown(&self, cx: &App) -> Vec<Range<usize>> {
        if !self.spelling.shown {
            return Vec::new();
        }
        let caret = self.cursor();
        let typing = self.active_selection().is_empty()
            && self.spelling.typed == Some((self.document_revision, caret));
        let composing = self.ime_marked_range.map(|marked| marked.start..marked.end);
        self.misspelled_words(cx)
            .iter()
            .filter(|word| {
                let typed = typing && word.start <= caret && caret <= word.end;
                let composed = composing
                    .as_ref()
                    .is_some_and(|marked| marked.start < word.end && word.start < marked.end);
                !typed && !composed
            })
            .cloned()
            .collect()
    }

    /// The misspelled word at the UTF-8 offset `offset`, if one is there.
    pub(crate) fn misspelled_at(&self, offset: usize, cx: &App) -> Option<Range<usize>> {
        self.misspelled_words(cx)
            .iter()
            .find(|range| range.start <= offset && offset <= range.end)
            .cloned()
    }

    /// The misspelled word the context menu was last opened on, if it was
    /// opened on one.
    pub fn context_menu_misspelling(&self) -> Option<&Misspelling> {
        let (revision, misspelling) = self.spelling.menu.as_ref()?;
        (*revision == self.document_revision).then_some(misspelling)
    }

    /// Aspen fork: whether the context menu was last opened from the keyboard,
    /// when it opens on its first item.
    pub fn context_menu_from_keyboard(&self) -> bool {
        self.spelling.from_keyboard
    }

    /// Aspen fork: open the context menu at the caret, as the Menu key and
    /// Shift+F10 do; whether the input has one to open.
    pub fn open_context_menu_from_keyboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.enable_context_menu || self.disabled {
            return false;
        }
        let caret = self.cursor();
        let Some(bounds) = self.range_to_bounds(&(caret..caret)) else {
            return false;
        };
        // The start of a selection is inside it, so it stays selected.
        let offset = self.selected_range().start;
        self.handle_right_click_menu(bounds.bottom_left(), offset, None, window, cx);
        self.spelling.from_keyboard = true;
        true
    }

    /// Show the context menu at `position`, once the checker has guessed at
    /// the misspelled word it is opened on (`offset`), if it is on one.
    ///
    /// Aspen fork: a menu whose input was written in or lost the focus while
    /// it waited is not shown.
    pub(super) fn show_context_menu(
        &mut self,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        show: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.spelling.from_keyboard = false;
        self.spelling.menu = None;
        self.spelling.opening = None;
        let Some((checker, range)) = self
            .spelling_checker(cx)
            .zip(self.misspelled_at(offset, cx))
        else {
            show(self, window, cx);
            return;
        };
        let guesses = checker.guesses(&self.text.to_string(), range.clone(), cx);
        let word: SharedString = self.text.slice(range.clone()).to_string().into();
        let revision = self.document_revision;
        let focused = window.focused(cx);
        self.spelling.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let guesses = guesses.await;
            this.update_in(cx, |this, window, cx| {
                if this.document_revision != revision || window.focused(cx) != focused {
                    return;
                }
                let misspelling = Misspelling {
                    range,
                    word,
                    guesses,
                };
                this.spelling.menu = Some((revision, misspelling));
                show(this, window, cx);
            })
            .ok();
        }));
    }

    /// The misspelled word an action acts on: the one the context menu was
    /// opened on, else the one at the cursor.
    fn misspelling_acted_on(&self, cx: &App) -> Option<Range<usize>> {
        match self.context_menu_misspelling() {
            Some(misspelling) => Some(misspelling.range.clone()),
            None => self.misspelled_at(self.cursor(), cx),
        }
    }

    pub(super) fn correct_spelling(
        &mut self,
        action: &CorrectSpelling,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_editable() {
            return;
        }
        let Some(range) = self.misspelling_acted_on(cx) else {
            return;
        };
        self.set_selection(range.start, range.end);
        self.replace(action.replacement.clone(), window, cx);
    }

    pub(super) fn learn_spelling(
        &mut self,
        _: &LearnSpelling,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((checker, range)) = self
            .spelling_checker(cx)
            .zip(self.misspelling_acted_on(cx))
        else {
            return;
        };
        let word = self.text.slice(range).to_string();
        self.spelling.found.take();
        checker.learn(&word, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, ops::Range, rc::Rc};

    use gpui::{App, AppContext as _, Entity, SharedString, Task, VisualTestContext};

    use super::{CorrectSpelling, LearnSpelling, SpellChecker, set_default_spell_checker};
    use crate::input::{InputState, TextareaState};

    /// Knows the words it was given and those it learned; guesses "world"
    /// for anything else.
    #[derive(Clone)]
    struct Words(Rc<RefCell<Vec<String>>>);

    impl Words {
        fn new() -> Self {
            Self(Rc::new(RefCell::new(vec![
                "hello".to_owned(),
                "world".to_owned(),
            ])))
        }
    }

    impl SpellChecker for Words {
        fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
            let known = self.0.borrow();
            let mut found = Vec::new();
            let mut start = 0;
            for word in text.split(' ') {
                if !word.is_empty() && !known.iter().any(|k| k == word) {
                    found.push(start..start + word.len());
                }
                start += word.len() + 1;
            }
            found
        }

        fn revision(&self, _: &App) -> u64 {
            self.0.borrow().len() as u64
        }

        fn guesses(&self, _: &str, _: Range<usize>, _: &App) -> Task<Vec<SharedString>> {
            Task::ready(vec!["world".into()])
        }

        fn learn(&self, word: &str, _: &mut App) {
            self.0.borrow_mut().push(word.to_owned());
        }
    }

    fn textarea<'a>(
        cx: &'a mut gpui::TestAppContext,
        build: impl FnOnce(TextareaState) -> TextareaState,
    ) -> (Entity<TextareaState>, &'a mut VisualTestContext) {
        cx.update(crate::init);
        cx.add_window_view(|window, cx| build(TextareaState::new(window, cx)))
    }

    fn shown(state: &Entity<TextareaState>, cx: &mut VisualTestContext) -> Vec<Range<usize>> {
        cx.run_until_parked();
        state.read_with(cx, |state, cx| state.misspellings_shown(cx))
    }

    #[gpui::test]
    fn misspelled_words_are_found_corrected_and_learned(cx: &mut gpui::TestAppContext) {
        let checker = Words::new();
        let known = checker.0.clone();
        let (state, cx) = textarea(cx, |state| {
            state
                .spell_checker(checker)
                .default_value("hello wurld zorp")
        });
        let misspelled = |cx: &mut VisualTestContext| {
            state.read_with(cx, |state, cx| state.misspelled_words(cx).to_vec())
        };
        assert_eq!(misspelled(cx), vec![6..11, 12..16]);
        assert_eq!(
            state.read_with(cx, |state, cx| state.misspelled_at(8, cx)),
            Some(6..11)
        );

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_selected_range(8..8, cx);
                let world = CorrectSpelling {
                    replacement: "world".into(),
                };
                state.correct_spelling(&world, window, cx);
            })
        });
        assert_eq!(
            state.read_with(cx, |state, _| state.value()),
            "hello world zorp"
        );
        assert_eq!(misspelled(cx), vec![12..16]);

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_selected_range(13..13, cx);
                state.learn_spelling(&LearnSpelling, window, cx);
            })
        });
        assert!(known.borrow().iter().any(|k| k == "zorp"));
        assert!(misspelled(cx).is_empty());
    }

    #[gpui::test]
    fn the_word_being_typed_is_underlined_once_it_is_left(cx: &mut gpui::TestAppContext) {
        let (state, cx) = textarea(cx, |state| {
            state.spell_checker(Words::new()).default_value("wurld ")
        });
        // A draft's words are none being typed, though the caret stands at one.
        assert_eq!(shown(&state, cx), vec![0..5]);
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.focus(window, cx);
                state.set_selected_range(5..5, cx);
            })
        });
        assert_eq!(shown(&state, cx), vec![0..5]);

        cx.update(|_, cx| state.update(cx, |state, cx| state.set_selected_range(6..6, cx)));
        cx.simulate_input("zor");
        assert_eq!(shown(&state, cx), vec![0..5], "zor is being typed");
        cx.simulate_input(" ");
        assert_eq!(shown(&state, cx), vec![0..5, 6..9]);

        // Typed into, and then left by the caret.
        cx.update(|_, cx| state.update(cx, |state, cx| state.set_selected_range(8..8, cx)));
        cx.simulate_input("g");
        assert_eq!(shown(&state, cx), vec![0..5]);
        cx.update(|_, cx| state.update(cx, |state, cx| state.set_selected_range(7..7, cx)));
        assert_eq!(shown(&state, cx), vec![0..5, 6..10]);
    }

    #[gpui::test]
    fn every_input_is_checked_unless_it_is_not_prose(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            set_default_spell_checker(Words::new(), cx);
        });
        let (password, cx) = cx.add_window_view(|window, cx| {
            InputState::new(window, cx)
                .masked(true)
                .default_value("wurld")
        });
        cx.run_until_parked();
        let misspelled = |state: &Entity<InputState>, cx: &mut VisualTestContext| {
            state.read_with(cx, |state, cx| state.misspelled_words(cx).len())
        };
        cx.update(|window, cx| {
            password.update(cx, |state, cx| state.set_masked(false, window, cx));
        });
        cx.run_until_parked();
        assert_eq!(misspelled(&password, cx), 0, "a password revealed");

        let (plain, off, readonly) = cx.update(|window, cx| {
            (
                cx.new(|cx| InputState::new(window, cx).default_value("wurld")),
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .spell_check(false)
                        .default_value("wurld")
                }),
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx).default_value("wurld");
                    state.set_readonly(true, cx);
                    state
                }),
            )
        });
        assert_eq!(misspelled(&plain, cx), 1);
        assert_eq!(misspelled(&off, cx), 0);
        assert_eq!(misspelled(&readonly, cx), 0);
    }

    #[gpui::test]
    fn a_line_of_text_is_underlined_only_while_it_is_focused(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (state, cx) = cx.add_window_view(|window, cx| {
            InputState::new(window, cx)
                .spell_checker(Words::new())
                .default_value("wurld")
        });
        let shown = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            state.read_with(cx, |state, cx| state.misspellings_shown(cx).len())
        };
        assert_eq!(shown(cx), 0);
        cx.update(|window, cx| state.update(cx, |state, cx| state.focus(window, cx)));
        assert_eq!(shown(cx), 1);
        cx.simulate_input("s");
        assert_eq!(shown(cx), 0, "it is being typed");
        cx.simulate_input(" ");
        assert_eq!(shown(cx), 1);
        cx.update(|window, cx| window.blur(cx));
        assert_eq!(shown(cx), 0);
    }

    #[gpui::test]
    fn the_menu_opens_once_the_word_is_guessed_at(cx: &mut gpui::TestAppContext) {
        /// Guesses when told to.
        struct Slow(RefCell<Option<futures::channel::oneshot::Receiver<()>>>);
        impl SpellChecker for Slow {
            fn misspelled_words(&self, _: &str, _: &App) -> Vec<Range<usize>> {
                vec![0..5]
            }
            fn guesses(&self, text: &str, word: Range<usize>, cx: &App) -> Task<Vec<SharedString>> {
                assert_eq!(&text[word], "wurld");
                let told = self.0.borrow_mut().take().unwrap();
                cx.background_executor().spawn(async move {
                    told.await.ok();
                    vec!["world".into()]
                })
            }
            fn learn(&self, _: &str, _: &mut App) {}
        }

        let opened = Rc::new(RefCell::new(0));
        let (tell, told) = futures::channel::oneshot::channel();
        let (state, cx) = textarea(cx, |mut state| {
            let opened = opened.clone();
            state.on_context_menu(Rc::new(move |_, _, _, _, _| *opened.borrow_mut() += 1));
            state
                .spell_checker(Slow(RefCell::new(Some(told))))
                .default_value("wurld hello")
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.focus(window, cx);
                state.set_selected_range(2..2, cx);
                assert!(state.open_context_menu_from_keyboard(window, cx));
            })
        });
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), 0, "the guesses are awaited");
        tell.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), 1);
        state.read_with(cx, |state, _| {
            assert!(state.context_menu_from_keyboard());
            let misspelling = state.context_menu_misspelling().unwrap();
            assert_eq!(misspelling.word, "wurld");
            assert_eq!(misspelling.guesses, vec![SharedString::from("world")]);
        });
        // Away from a misspelled word nothing is waited for.
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_selected_range(9..9, cx);
                state.open_context_menu_from_keyboard(window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), 2);
        assert!(state.read_with(cx, |state, _| state.context_menu_misspelling().is_none()));
    }
}
