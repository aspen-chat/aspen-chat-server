//! Where what follows a message's text goes: its edited mark, its saved mark, a grouped
//! message's time (`remarkAfterText.ts`).

use crate::syntax::{Extent, Kind, Node};

/// Places what follows the text ([`Kind::AfterText`]) at the end of its last line, reaching
/// into the last of the quotes and lists it ends with, so the marks sit after the last word
/// wherever the line has room, and wrap under it, as a word would, where it has not. Text that
/// ends with a block whose lines are not text (code, a table, a rule) has them beside that
/// block in a row ([`Kind::AfterTextRow`]).
pub fn place(parent: &mut Node) {
    let slot = || Node::new(Kind::AfterText, Extent::default(), Vec::new());
    let Some(last) = parent.children.last_mut() else {
        parent.children.push(slot());
        return;
    };
    match last.kind {
        // Blocks whose last line is text, which the marks can end.
        Kind::Paragraph | Kind::Heading { .. } => last.children.push(slot()),
        // Blocks whose last line is their last child's.
        Kind::Blockquote | Kind::List { .. } | Kind::ListItem { .. } => place(last),
        Kind::Root
        | Kind::ThematicBreak
        | Kind::Code { .. }
        | Kind::Html { .. }
        | Kind::Table { .. }
        | Kind::TableRow
        | Kind::TableCell
        | Kind::FootnoteDefinition { .. }
        | Kind::FootnoteReference { .. }
        | Kind::Text(_)
        | Kind::Emphasis
        | Kind::Strong
        | Kind::Delete
        | Kind::InlineCode { .. }
        | Kind::Break
        | Kind::Link { .. }
        | Kind::Named(_)
        | Kind::Spoiler
        | Kind::Mention { .. }
        | Kind::CustomEmoji { .. }
        | Kind::AfterText
        | Kind::AfterTextRow => {
            let block = std::mem::replace(last, slot());
            *last = Node::new(Kind::AfterTextRow, Extent::default(), vec![block, slot()]);
        }
    }
}
