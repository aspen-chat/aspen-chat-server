//! The places the platform's back gesture returns to, one after another, where no browser keeps
//! them. A place is of the account that was in front there, which is brought back with it.

use super::Step;

/// How many places are kept, the newest; no reader goes back through as many.
const KEPT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The account's key among those held.
    pub(crate) account: String,
    pub(crate) path: String,
}

/// Every place come from, oldest first, and last the one shown.
#[derive(Default)]
pub(crate) struct History {
    entries: Vec<Entry>,
}

impl History {
    /// `path` is shown for `account`, as `step` has it.
    pub(crate) fn follow(&mut self, step: Step, account: &str, path: &str) {
        let shown = Entry {
            account: account.to_owned(),
            path: path.to_owned(),
        };
        match step {
            Step::Stay if self.entries.last() == Some(&shown) => return,
            // What the app settles on for one account replaces no place of another's, whose
            // address may be the same.
            Step::Stay | Step::Replace => {
                self.entries.pop_if(|last| last.account == account);
            }
            Step::Add => {}
        }
        if self.entries.len() == KEPT {
            self.entries.remove(0);
        }
        self.entries.push(shown);
    }

    /// Whether there is somewhere to go back to.
    pub(crate) fn leads_back(&self) -> bool {
        self.entries.len() > 1
    }

    /// Goes back to the place before the one shown, which is then the one shown; `None` with none.
    pub(crate) fn back(&mut self) -> Option<Entry> {
        if self.leads_back() {
            self.entries.pop();
            self.entries.last().cloned()
        } else {
            None
        }
    }

    /// Forgets the places of every account but those `signed_in`: whoever signs in next in the
    /// place of one that is not may hold none of them.
    pub(crate) fn keep(&mut self, signed_in: impl Fn(&str) -> bool) {
        self.entries.retain(|entry| signed_in(&entry.account));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn following(steps: &[(Step, &str, &str)]) -> History {
        let mut history = History::default();
        for (step, account, path) in steps {
            history.follow(*step, account, path);
        }
        history
    }

    fn places_back(history: &mut History) -> Vec<(String, String)> {
        std::iter::from_fn(|| history.back())
            .map(|entry| (entry.account, entry.path))
            .collect()
    }

    fn place(account: &str, path: &str) -> (String, String) {
        (account.to_owned(), path.to_owned())
    }

    #[test]
    fn it_goes_back_through_the_readers_moves_and_ends_at_the_first() {
        let mut history = following(&[
            (Step::Replace, "a", "/"),
            (Step::Replace, "a", "/community"),
            (Step::Add, "a", "/channel"),
            (Step::Stay, "a", "/channel"),
            (Step::Add, "a", "/saved"),
        ]);
        assert_eq!(
            places_back(&mut history),
            [place("a", "/channel"), place("a", "/community")]
        );
        assert!(!history.leads_back());
        assert_eq!(history.back(), None, "the first place stays");
        history.follow(Step::Add, "a", "/channel");
        assert_eq!(places_back(&mut history), [place("a", "/community")]);
    }

    #[test]
    fn what_one_account_settles_on_replaces_no_place_of_anothers() {
        let mut history = following(&[
            (Step::Replace, "a", "/channel"),
            (Step::Replace, "b", "/community"),
        ]);
        assert_eq!(places_back(&mut history), [place("a", "/channel")]);

        let mut history = following(&[
            (Step::Replace, "a", "/channel"),
            (Step::Stay, "b", "/channel"),
        ]);
        assert_eq!(places_back(&mut history), [place("a", "/channel")]);
    }

    #[test]
    fn an_account_signed_out_leaves_no_place_to_go_back_to() {
        let mut history = following(&[
            (Step::Replace, "a", "/community"),
            (Step::Add, "a", "/channel"),
            (Step::Add, "b", "/saved"),
        ]);
        history.keep(|account| account == "b");
        assert!(!history.leads_back());
        history.keep(|_| false);
        // Its address is where it was as it signed out.
        history.follow(Step::Stay, "a", "/community");
        assert!(!history.leads_back());
        history.follow(Step::Add, "a", "/channel");
        assert_eq!(places_back(&mut history), [place("a", "/community")]);
    }

    #[test]
    fn the_oldest_places_are_let_go() {
        let mut history = History::default();
        for at in 0..KEPT + 5 {
            history.follow(Step::Add, "a", &format!("/{at}"));
        }
        let back = places_back(&mut history);
        assert_eq!(back.len(), KEPT - 1);
        assert_eq!(back.last(), Some(&place("a", "/5")));
    }
}
