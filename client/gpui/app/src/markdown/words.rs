//! A message's text as it is said rather than drawn, for the one string a screen reader reads of
//! a message (`crate::heard`): its marks left out, a link by its text, a tag by the name it shows,
//! a custom emoji by its own, and a spoiler the reader has not revealed as a spoiler alone.

use super::{SpoilerKey, chip, tag_shown};
use crate::heard::{Teller, joined, on_one_line};
use aspen_client_core::i18n::tr;
use aspen_client_markup::draw::{Block, Piece, RichText, Run};
use aspen_client_markup::{Document, LinkTarget, link_target};
use aspen_wire::{CustomEmojiId, MessageId};

/// What `document`, the text of `message`, says. `links` is whether its addresses are links
/// (`Drawing::links`).
pub(crate) fn words(
    document: &Document,
    message: MessageId,
    links: bool,
    teller: &Teller,
) -> String {
    let mut speaker = Speaker {
        teller,
        message,
        links,
        texts: 0,
    };
    speaker.blocks(&document.blocks)
}

struct Speaker<'a, 'b> {
    teller: &'a Teller<'b>,
    message: MessageId,
    links: bool,
    /// How many lines of text are said so far, which names the next one's spoilers as the drawer
    /// names them ([`SpoilerKey::text`]).
    texts: usize,
}

impl Speaker<'_, '_> {
    fn blocks(&mut self, blocks: &[Block]) -> String {
        joined(blocks.iter().map(|block| self.block(block)))
    }

    fn block(&mut self, block: &Block) -> String {
        match block {
            Block::Paragraph(text) | Block::Heading { text, .. } => self.text(text),
            Block::Quote(blocks) => tr::heard::quote(self.blocks(blocks)),
            Block::List(list) => joined(list.items.iter().enumerate().map(|(at, item)| {
                let text = self.blocks(&item.blocks);
                match (item.checked, list.start) {
                    (Some(true), _) => tr::heard::ticked(text),
                    (Some(false), _) => tr::heard::unticked(text),
                    (None, Some(start)) => format!("{}. {text}", start as usize + at),
                    (None, None) => text,
                }
            })),
            Block::Code { text, .. } => on_one_line(text),
            Block::Table(table) => joined(
                table
                    .rows
                    .iter()
                    .map(|row| joined(row.iter().map(|cell| self.text(cell)))),
            ),
            Block::Rule | Block::AfterText => String::new(),
            Block::AfterRow(block) => self.block(block),
            Block::Footnotes(notes) => joined(
                notes
                    .iter()
                    .enumerate()
                    .map(|(at, note)| format!("{}. {}", at + 1, self.blocks(&note.blocks))),
            ),
        }
    }

    fn text(&mut self, text: &RichText) -> String {
        let index = self.texts;
        self.texts += 1;
        let teller = self.teller;
        let concealed = |spoiler: usize| {
            !teller.revealed.contains(&SpoilerKey {
                message: self.message,
                text: index,
                spoiler,
            })
        };
        let links = if self.links { &text.links[..] } else { &[] };
        let mut said = String::new();
        for (at, run) in text.runs.iter().enumerate() {
            let hidden = text
                .spoilers
                .iter()
                .enumerate()
                .find(|(spoiler, range)| range.contains(&at) && concealed(*spoiler));
            if let Some((_, range)) = hidden {
                if range.start == at {
                    said.push_str(&tr::heard::spoiler());
                }
                continue;
            }
            let link = links.iter().find(|link| link.runs.contains(&at));
            match link.map(|link| (link, link_target(&link.href, teller.hosts))) {
                Some((link, LinkTarget::SelfLink(target))) => {
                    if link.runs.start == at {
                        let sync = Some(teller.sync);
                        said.push_str(&chip(&target, teller.store, teller.hosts, sync).spoken);
                    }
                }
                Some(_) | None => said.push_str(&self.run(run)),
            }
        }
        on_one_line(&said)
    }

    fn run(&self, run: &Run) -> String {
        let teller = self.teller;
        match &run.piece {
            Piece::Text(text) | Piece::Code(text) => text.clone(),
            Piece::Break => " ".to_owned(),
            Piece::Mention { kind, id, text } => tag_shown(
                *kind,
                id,
                text,
                teller.store,
                teller.community,
                Some(teller.sync),
            ),
            Piece::CustomEmoji { id, .. } => match uuid::Uuid::parse_str(id) {
                Ok(id) => teller.custom_emoji(CustomEmojiId::from(id)),
                Err(_) => tr::emoji::unknown(),
            },
            Piece::FootnoteReference { number } => format!(" {number} "),
            Piece::AfterText => String::new(),
        }
    }
}
