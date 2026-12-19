//! How the GPUI client reads a message's text: the TypeScript client's Markdown pipeline
//! (`client/packages/app/src/features/messages/`), ported onto markdown-rs, whose syntax tree is
//! remark's.
//!
//! A body is parsed as `remark-parse` and `remark-gfm` parse it, and the TypeScript client's
//! plugins then run over the tree, in its order and by its algorithms, each a module here:
//! [`markers`] (`remarkMarkerText`), `parsed_addresses` (the part of `remark-gfm` that finds
//! addresses in text already parsed), [`limits`] (`remarkLimits`, and `opensTooDeeply` before
//! parsing), [`literal_links`] (`remarkLiteralLinks`), [`spoilers`] (`remarkSpoilers`),
//! [`mentions`] (`remarkMentions`), [`custom_emoji`] (`remarkCustomEmoji`), [`bare_links`]
//! (`remarkBareLinks`), and [`after_text`] (`remarkAfterText`). [`draw`] makes of the tree what
//! the app draws, as `Markdown.tsx` and the components it hands each node to do; [`links`] says
//! where each link leads; [`mask_spoilers`] and [`spoilered_links`] answer what spoilers hide
//! for the places a message is shown outside its body; [`pictures`] finds the links that point
//! at pictures. [`documents`] reads a deployment's documents, which are not messages. What the
//! message box reads of the text being written is here too: the `@` word at its caret
//! ([`mentions::query_at`]), the emoticons it turns into emoji ([`emoticons`]), and which of it is
//! words whose spelling is checked ([`prose`]).
//!
//! The two implementations share no code, so `spec/markup/` holds them together: texts and the
//! trees both read them as, and links and where both say they lead. `spec/spoiler_vectors.json`
//! holds this, the TypeScript client, and the server's notification text to the same spoilers.

pub mod after_text;
pub mod bare_links;
pub mod custom_emoji;
pub mod documents;
pub mod draw;
pub mod emoticons;
pub mod js;
pub mod limits;
pub mod linkify;
pub mod links;
pub mod literal_links;
pub mod markers;
mod mask;
pub mod mentions;
mod parsed_addresses;
pub mod pictures;
pub mod prose;
pub mod reply_preview;
pub mod spoilers;
pub mod syntax;

pub use draw::Document;
pub use links::{KnownHosts, LinkTarget, link_target};
pub use mask::{mask_spoilers, normalized_url, spoilered_links};
pub use spoilers::may_hold_spoiler;

use syntax::{Extent, Kind, Node};

/// A message body's syntax tree with its spoilers found, read as the body is drawn
/// (`spoilerTree`, through `SPOILER_REMARK_PLUGINS`), or `None` for a body drawn as it was
/// written ([`limits::opens_too_deeply`]), whose markers hide nothing.
pub fn spoiler_tree(content: &str) -> Option<Node> {
    if limits::opens_too_deeply(content) {
        return None;
    }
    let (mut tree, parts) = syntax::parsed_with_parts(content);
    markers::split_literals(&mut tree, content, false);
    parsed_addresses::link(&mut tree, content);
    literal_links::write_out(&mut tree, content, &parts);
    spoilers::wrap(&mut tree);
    Some(tree)
}

/// A message body's syntax tree as `MESSAGE_REMARK_PLUGINS` leave it: [`spoiler_tree`], with
/// tags, custom emoji, and bare links found. `None` for a body drawn as it was written.
pub fn message_tree(content: &str) -> Option<Node> {
    let mut tree = spoiler_tree(content)?;
    mentions::find(&mut tree);
    custom_emoji::find(&mut tree);
    bare_links::link(&mut tree);
    Some(tree)
}

/// The syntax tree a message body is drawn from (`MARKDOWN_REMARK_PLUGINS`): [`message_tree`],
/// with the place of what follows the text. A body that opens too deeply to parse is one
/// paragraph of its text and that place, as `Markdown` draws it.
pub fn markdown_tree(content: &str) -> Node {
    let Some(mut tree) = message_tree(content) else {
        let leaf = |kind| Node::new(kind, Extent::default(), Vec::new());
        let paragraph = Node::new(
            Kind::Paragraph,
            Extent::default(),
            vec![Node::text(content), leaf(Kind::AfterText)],
        );
        return Node::new(Kind::Root, Extent::default(), vec![paragraph]);
    };
    after_text::place(&mut tree);
    tree
}

/// A message body as the app draws it: [`markdown_tree`], made a [`Document`].
pub fn parse(content: &str) -> Document {
    draw::Document::of(markdown_tree(content))
}
