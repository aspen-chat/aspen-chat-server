//! Code drawn in the code palette's colours (`CodeBlock.tsx`): a code block in a message, and a
//! code file's first lines. The code shows plain at once; its tokens are found off the main
//! thread by `core::code_highlight`, kept for the last [`KEPT`] blocks, and every window is drawn
//! again once they are found, the block then in colour. Code `code_highlight::highlighted` turns
//! away (no language named, one without a grammar, or past the length cap) stays plain.

use crate::theme::ActiveTokens as _;
use aspen_client_core::code_highlight::{self, CodeToken};
use gpui_kit::*;
use indexmap::IndexMap;
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

/// How many blocks' tokens are kept, the least recently drawn let go first.
const KEPT: usize = 256;

/// A block by its language, lower-cased, and its code.
type Key = (String, SharedString);

type Tokens = Rc<[(Range<usize>, CodeToken)]>;

#[derive(Default)]
struct Found {
    kept: IndexMap<Key, Tokens>,
    /// Blocks whose tokens are being found.
    asked: HashSet<Key>,
}

thread_local! {
    static FOUND: RefCell<Found> = RefCell::default();
}

/// `code` as text in `language`'s colours where they have been found, plain until then, asking
/// for them the first time it is drawn.
pub fn code_text(code: SharedString, language: Option<&str>, cx: &App) -> StyledText {
    let text = StyledText::new(code.clone());
    let Some(language) =
        language.filter(|language| code_highlight::highlighted(&code, Some(language)))
    else {
        return text;
    };
    let key = (language.trim().to_lowercase(), code);
    let Some(tokens) = tokens(key, cx) else {
        return text;
    };
    let palette = cx.tokens();
    text.with_highlights(tokens.iter().map(|(range, token)| {
        let color = match token {
            CodeToken::Keyword => palette.code_keyword,
            CodeToken::String => palette.code_string,
            CodeToken::Comment => palette.code_comment,
            CodeToken::Number => palette.code_number,
            CodeToken::Type => palette.code_type,
            CodeToken::Attr => palette.code_attr,
        };
        let style = HighlightStyle {
            color: Some(color.into()),
            font_style: (*token == CodeToken::Comment).then_some(FontStyle::Italic),
            ..HighlightStyle::default()
        };
        (range.clone(), style)
    }))
}

/// The tokens of the block `key`, kept as the most recently drawn; `None` while they are being
/// found, which this starts.
fn tokens(key: Key, cx: &App) -> Option<Tokens> {
    let kept = FOUND.with_borrow_mut(|found| {
        let at = found.kept.get_index_of(&key)?;
        let last = found.kept.len() - 1;
        found.kept.move_index(at, last);
        found.kept.get_index(last).map(|(_, tokens)| tokens.clone())
    });
    if kept.is_some() {
        return kept;
    }
    if !FOUND.with_borrow_mut(|found| found.asked.insert(key.clone())) {
        return None;
    }
    let (language, code) = key.clone();
    let finding = cx
        .background_executor()
        .spawn(async move { code_highlight::highlight(&code, Some(&language)) });
    cx.spawn(async move |cx| {
        let tokens = finding.await;
        FOUND.with_borrow_mut(|found| {
            found.asked.remove(&key);
            // Turned away only where the grammar went missing: kept with no tokens, plain, so
            // it is not asked for again.
            found.kept.insert(key, tokens.unwrap_or_default().into());
            while found.kept.len() > KEPT {
                found.kept.shift_remove_index(0);
            }
        });
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
    None
}
