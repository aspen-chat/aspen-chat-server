//! What a message's spoilers hide, for the places it is shown outside its body: a reply's line,
//! a notification, a search result (`maskSpoilers.ts`), and the link previews a spoiler's links
//! must hide with them (`spoileredLinks.ts`).

use crate::syntax::{Kind, Node};
use crate::{message_tree, spoiler_tree, spoilers::may_hold_spoiler};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};

/// How many bodies' answers [`mask_spoilers`] and [`spoilered_links`] each keep (`CACHE_SIZE`
/// in `maskSpoilers.ts` and `spoileredLinks.ts`), so a line drawn again (a reply's line, in a row
/// of a list) is not parsed again.
pub const CACHE_SIZE: usize = 256;

/// The answers for the last [`CACHE_SIZE`] bodies parsed, by body; the oldest kept is the first
/// let go.
struct Kept<V> {
    answers: HashMap<String, V>,
    order: VecDeque<String>,
}

impl<V: Clone> Kept<V> {
    fn new() -> Self {
        Kept {
            answers: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The answer kept for `content` that `fits`, or `answer`'s, kept in its place.
    fn get_or(
        &mut self,
        content: &str,
        fits: impl FnOnce(&V) -> bool,
        answer: impl FnOnce() -> V,
    ) -> V {
        if let Some(kept) = self.answers.get(content).filter(|kept| fits(kept)) {
            return kept.clone();
        }
        let answered = answer();
        if !self.answers.contains_key(content) {
            if self.order.len() >= CACHE_SIZE
                && let Some(oldest) = self.order.pop_front()
            {
                self.answers.remove(&oldest);
            }
            self.order.push_back(content.to_owned());
        }
        self.answers.insert(content.to_owned(), answered.clone());
        answered
    }
}

thread_local! {
    /// [`mask_spoilers`]'s answers, each with the word it wrote spoilers as.
    static MASKED: RefCell<Kept<(String, String)>> = RefCell::new(Kept::new());
    static SPOILERED_LINKS: RefCell<Kept<BTreeSet<String>>> = RefCell::new(Kept::new());
}

/// A message body with each spoiler its body would hide written as `word`, for showing a line
/// of it where nothing can be revealed. The rest stays as it was written, Markdown included,
/// but for the text a spoiler was cut from, which reads as the reader is shown it (an escaped
/// `\*` as `*`), and for the markup around text whose place in the body the tree does not
/// record, which is left out. A body that can hold no spoiler ([`may_hold_spoiler`]) is
/// answered without parsing it, and the answers for the last [`CACHE_SIZE`] parsed are kept.
pub fn mask_spoilers(content: &str, word: &str) -> String {
    if !may_hold_spoiler(content) {
        return content.to_owned();
    }
    MASKED.with_borrow_mut(|kept| {
        kept.get_or(
            content,
            |(kept_word, _)| kept_word == word,
            || (word.to_owned(), masked(content, word)),
        )
        .1
    })
}

fn masked(content: &str, word: &str) -> String {
    match spoiler_tree(content) {
        Some(tree) if holds_spoiler(&tree) => written(&tree, content, word),
        _ => content.to_owned(),
    }
}

fn holds_spoiler(node: &Node) -> bool {
    matches!(node.kind, Kind::Spoiler) || node.children.iter().any(holds_spoiler)
}

/// `node` as it was written in `source`, with each spoiler as `word`. A node holding no spoiler
/// is its source, and one holding some is its children with the source between them, wherever
/// both ends of a stretch between are known.
fn written(node: &Node, source: &str, word: &str) -> String {
    if matches!(node.kind, Kind::Spoiler) {
        return word.to_owned();
    }
    let holds = holds_spoiler(node);
    let (start, end) = (node.extent.start, node.extent.end);
    if !holds && let (Some(start), Some(end)) = (start, end) {
        return between(source, start, end).to_owned();
    }
    if node.children.is_empty() && !holds {
        return node
            .as_text()
            .map_or_else(String::new, |text| text.value.clone());
    }
    let mut out = String::new();
    let mut at = start;
    for child in &node.children {
        if let (Some(at), Some(child_start)) = (at, child.extent.start) {
            out.push_str(between(source, at, child_start));
        }
        out.push_str(&written(child, source, word));
        at = child.extent.end;
    }
    if let (Some(at), Some(end)) = (at, end) {
        out.push_str(between(source, at, end));
    }
    out
}

/// `source` from `start` to `end`, or nothing where `end` comes first, as `String.slice` answers: a
/// tree whose nodes said so of a message would otherwise end the web app, which cannot unwind, each
/// time the message is shown.
fn between(source: &str, start: usize, end: usize) -> &str {
    let between = source.get(start..end);
    debug_assert!(between.is_some(), "{start} to {end} of {source:?}");
    between.unwrap_or_default()
}

/// The addresses linked from inside a spoiler in a message body, read as the body is drawn,
/// each as [`normalized_url`] writes it, so a link preview of one can be hidden as its link is.
/// A body that can hold no spoiler is not parsed; nor is one drawn as it was written, whose
/// markers hide nothing. The answers for the last [`CACHE_SIZE`] parsed are kept.
pub fn spoilered_links(content: &str) -> BTreeSet<String> {
    if !may_hold_spoiler(content) {
        return BTreeSet::new();
    }
    SPOILERED_LINKS.with_borrow_mut(|kept| {
        kept.get_or(
            content,
            |_| true,
            || {
                let mut found = BTreeSet::new();
                if let Some(tree) = message_tree(content) {
                    collect(&tree, false, &mut found);
                }
                found
            },
        )
    })
}

fn collect(node: &Node, spoiled: bool, found: &mut BTreeSet<String>) {
    let spoiled = spoiled || matches!(node.kind, Kind::Spoiler);
    if spoiled
        && let Kind::Link { url, .. } = &node.kind
        && let Some(url) = normalized_url(url)
    {
        found.insert(url);
    }
    for child in &node.children {
        collect(child, spoiled, found);
    }
}

/// `url` as a WHATWG URL serializes it (`normalizedUrl`), which is how the server's `url` crate
/// writes a link preview's `url` (`https://example.org` as `https://example.org/`); `None` when
/// it is no URL.
pub fn normalized_url(url: &str) -> Option<String> {
    url::Url::parse(url).ok().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::{CACHE_SIZE, Kept};
    use std::cell::Cell;

    #[test]
    fn the_last_bodies_parsed_are_kept_and_the_oldest_let_go() {
        let mut kept = Kept::new();
        let parses = Cell::new(0);
        let ask = |kept: &mut Kept<(String, usize)>, n: usize, word: &str| {
            kept.get_or(
                &format!("body {n}"),
                |(kept_word, _)| kept_word == word,
                || {
                    parses.set(parses.get() + 1);
                    (word.to_owned(), n)
                },
            )
        };
        for n in 0..=CACHE_SIZE {
            ask(&mut kept, n, "a");
        }
        assert_eq!(parses.get(), CACHE_SIZE + 1);
        assert_eq!(kept.answers.len(), CACHE_SIZE);
        ask(&mut kept, CACHE_SIZE, "a");
        ask(&mut kept, 1, "a");
        assert_eq!(
            parses.get(),
            CACHE_SIZE + 1,
            "those kept are not parsed again"
        );
        ask(&mut kept, 0, "a");
        assert_eq!(parses.get(), CACHE_SIZE + 2, "the oldest was let go");
        assert_eq!(ask(&mut kept, 2, "b"), ("b".to_owned(), 2));
        assert_eq!(
            parses.get(),
            CACHE_SIZE + 3,
            "another word is another answer"
        );
        assert_eq!(kept.answers.len(), CACHE_SIZE);
        assert_eq!(kept.order.len(), CACHE_SIZE);
    }
}
