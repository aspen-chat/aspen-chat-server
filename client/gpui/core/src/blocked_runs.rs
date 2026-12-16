//! Messages by people the reader blocked, collapsed: each run of consecutive ones in a window is
//! one row saying how many, which the reader may open (`windowParts` in the TypeScript client's
//! `blocked.ts`; both pass `spec/blocked_run_vectors.json`). A closed run stands for its messages
//! under its newest one: that is the row the keyboard reaches, the view is held by, and reading it
//! marks read.

use std::ops::Range;

/// A stretch of a message window: one message shown as it is, or consecutive messages by people
/// the reader blocked, collapsed into one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<T> {
    Message {
        id: T,
        /// Where it is in the window.
        index: usize,
    },
    Blocked {
        ids: Vec<T>,
        /// Where the run starts in the window.
        index: usize,
    },
}

/// Splits `ids` into messages and runs of blocked ones, in order.
pub fn window_parts<T: Clone>(ids: &[T], is_blocked: impl Fn(&T) -> bool) -> Vec<Part<T>> {
    let mut parts = Vec::new();
    let mut run: Vec<T> = Vec::new();
    let mut run_start = 0;
    for (index, id) in ids.iter().enumerate() {
        if is_blocked(id) {
            if run.is_empty() {
                run_start = index;
            }
            run.push(id.clone());
        } else {
            if !run.is_empty() {
                parts.push(Part::Blocked {
                    ids: std::mem::take(&mut run),
                    index: run_start,
                });
            }
            parts.push(Part::Message {
                id: id.clone(),
                index,
            });
        }
    }
    if !run.is_empty() {
        parts.push(Part::Blocked {
            ids: run,
            index: run_start,
        });
    }
    parts
}

/// Where the runs of blocked messages lie in a window, by index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runs {
    /// Each run's indexes in the window, in order.
    runs: Vec<Range<usize>>,
}

impl Runs {
    /// The runs of `ids`, a window oldest first.
    pub fn of<T: Clone>(ids: &[T], is_blocked: impl Fn(&T) -> bool) -> Runs {
        Runs {
            runs: window_parts(ids, is_blocked)
                .into_iter()
                .filter_map(|part| match part {
                    Part::Blocked { ids, index } => Some(index..index + ids.len()),
                    Part::Message { .. } => None,
                })
                .collect(),
        }
    }

    /// The run the message at `at` is in, if it is in one.
    pub fn run_of(&self, at: usize) -> Option<Range<usize>> {
        let found = self.runs.partition_point(|run| run.end <= at);
        self.runs
            .get(found)
            .filter(|run| run.contains(&at))
            .cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// The runs, in order.
    pub fn iter(&self) -> impl Iterator<Item = &Range<usize>> {
        self.runs.iter()
    }

    /// The indexes of a window of `len` messages that are rows of their own, oldest first, where
    /// `open` says which runs (by their range) the reader opened: every message outside a run,
    /// every one of an open run, and a closed run's newest, which stands for it.
    pub fn rows(&self, len: usize, open: impl Fn(&Range<usize>) -> bool) -> Vec<usize> {
        (0..len)
            .filter(|at| match self.run_of(*at) {
                None => true,
                Some(run) => open(&run) || *at + 1 == run.end,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        ids: Vec<String>,
        blocked: Vec<String>,
        parts: Vec<VectorPart>,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    enum VectorPart {
        Message { id: String, index: usize },
        Blocked { ids: Vec<String>, index: usize },
    }

    #[test]
    fn splits_windows_as_the_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/blocked_run_vectors.json"))
                .unwrap();
        assert!(!vectors.cases.is_empty());
        for case in vectors.cases {
            let parts: Vec<VectorPart> = window_parts(&case.ids, |id| case.blocked.contains(id))
                .into_iter()
                .map(|part| match part {
                    Part::Message { id, index } => VectorPart::Message { id, index },
                    Part::Blocked { ids, index } => VectorPart::Blocked { ids, index },
                })
                .collect();
            assert_eq!(parts, case.parts, "{}", case.name);
        }
    }

    #[test]
    fn finds_the_run_a_message_is_in() {
        let runs = Runs::of(&["a", "b", "c", "d", "e", "f"], |id| {
            ["b", "c", "e", "f"].contains(id)
        });
        assert_eq!(runs.run_of(0), None);
        assert_eq!(runs.run_of(1), Some(1..3));
        assert_eq!(runs.run_of(2), Some(1..3));
        assert_eq!(runs.run_of(3), None);
        assert_eq!(runs.run_of(5), Some(4..6));
        assert_eq!(runs.run_of(6), None);
    }

    #[test]
    fn a_closed_run_is_one_row_under_its_newest_and_an_open_one_all_of_its() {
        let runs = Runs::of(&["a", "b", "c", "d", "e"], |id| {
            ["b", "c", "e"].contains(id)
        });
        assert_eq!(runs.rows(5, |_| false), vec![0, 2, 3, 4]);
        assert_eq!(runs.rows(5, |run| run.start == 1), vec![0, 1, 2, 3, 4]);
        assert!(Runs::of(&["a"], |_| false).is_empty());
        assert_eq!(Runs::of(&["a"], |_| false).rows(1, |_| false), vec![0]);
    }
}
