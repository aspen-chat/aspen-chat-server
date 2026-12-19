//! No text makes reading a message panic. The web app cannot unwind, so a panic there takes the
//! page, and the message it came from is there again when the page is loaded again.
//!
//! What panics is most often what one construct leaves half done when another, or the end of the
//! message, cuts it off, so every text of a few pieces that begin, continue, and end constructs is
//! read. Debug assertions are on in tests, so a tree that contradicts its text is caught too.

use aspen_client_markup::{
    custom_emoji, documents, emoticons, mask_spoilers, mentions, parse, pictures, prose,
    reply_preview, spoilered_links,
};

/// What the texts are made of.
const PIECES: [&str; 28] = [
    "\n",
    "\r\n",
    " ",
    "\t",
    "    ",
    "- ",
    "1. ",
    "> ",
    "[^a]: ",
    "[ ] ",
    "a",
    "é",
    "a|b\n-|-\n",
    "|",
    "-",
    "<",
    "<a>",
    "<!--",
    "`",
    "```",
    "||a||",
    "||",
    "**",
    "[a]: b",
    "[a](",
    "\\",
    "&#124;",
    "https://a.b",
];

/// How many pieces a text has at most.
const MOST: u32 = 3;

/// Everything the app reads of a message, and of one being written.
fn read(content: &str) {
    parse(content);
    documents::document(content);
    mask_spoilers(content, "spoiler");
    spoilered_links(content);
    pictures::only_image_links(content, |_| true);
    reply_preview::reply_preview(content, "spoiler", str::to_owned);
    mentions::query_at(content, content.len());
    custom_emoji::query_at(content, content.len());
    for range in prose::prose(content) {
        assert!(content.get(range).is_some());
    }
    for found in emoticons::emoticons_in(content) {
        emoticons::in_code(content, found.start, found.end);
    }
}

#[test]
fn every_text_of_a_few_pieces_is_read() {
    for pieces in 1..=MOST {
        for nth in 0..PIECES.len().pow(pieces) {
            let content: String = (0..pieces)
                .map(|place| PIECES[nth / PIECES.len().pow(place) % PIECES.len()])
                .collect();
            let read = std::panic::catch_unwind(|| read(&content));
            assert!(read.is_ok(), "reading {content:?} panicked");
        }
    }
}
