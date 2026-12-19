//! Public API of `markdown-rs`.
//!
//! This module exposes primarily [`to_html()`][].
//! It also exposes [`to_html_with_options()`][] and [`to_mdast()`][].
//!
//! * [`to_html()`][]
//!   — safe way to transform (untrusted?) markdown into HTML
//! * [`to_html_with_options()`][]
//!   — like `to_html` but lets you configure how markdown is turned into
//!   HTML, such as allowing dangerous HTML or turning on/off different
//!   constructs (GFM, MDX, and the like)
//! * [`to_mdast()`][]
//!   — turn markdown into a syntax tree
//!
//! ## Features
//!
//! * **`default`**
//!   — nothing is enabled by default
//! * **`log`**
//!   — enable logging (includes `dep:log`);
//!   you can show logs with `RUST_LOG=debug`
//! * **`serde`**
//!   — enable serde to serialize ASTs and configuration (includes `dep:serde`)

#![no_std]
#![deny(clippy::pedantic)]
#![allow(clippy::doc_link_with_quotes)]
#![allow(clippy::missing_panics_doc)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::result_large_err)]
#![doc(
    html_logo_url = "https://raw.githubusercontent.com/wooorm/markdown-rs/8924580/media/logo-monochromatic.svg?sanitize=true"
)]

extern crate alloc;
mod configuration;
mod construct;
mod container_ends;
mod event;
mod parser;
mod resolve;
mod state;
mod subtokenize;
mod to_html;
mod to_mdast;
mod tokenizer;
mod util;
// Aspen fork: see `to_mdast_with_parts`.
mod written_parts;

pub mod mdast; // To do: externalize?
pub mod message; // To do: externalize.
pub mod unist; // To do: externalize.

#[doc(hidden)]
pub use util::character_reference::{decode_named, decode_numeric};

#[doc(hidden)]
pub use util::identifier::{id_cont, id_start};

#[doc(hidden)]
pub use util::sanitize_uri::sanitize;

#[doc(hidden)]
pub use util::location::Location;

pub use util::line_ending::LineEnding;

pub use util::mdx::{
    EsmParse as MdxEsmParse, ExpressionKind as MdxExpressionKind,
    ExpressionParse as MdxExpressionParse, Signal as MdxSignal,
};

pub use configuration::{CompileOptions, Constructs, Options, ParseOptions};

// Aspen fork: see `to_mdast_with_parts`.
pub use written_parts::{WrittenPart, WrittenPartKind};

use alloc::string::String;

/// Turn markdown into HTML.
///
/// Compiles markdown to HTML according to `CommonMark`.
/// Use [`to_html_with_options()`][] to configure how markdown is turned into
/// HTML.
///
/// ## Examples
///
/// ```
/// use markdown::to_html;
///
/// assert_eq!(to_html("# Hi Mercury!"), "<h1>Hi Mercury!</h1>");
/// ```
pub fn to_html(value: &str) -> String {
    to_html_with_options(value, &Options::default()).unwrap()
}

/// Turn markdown into HTML, with configuration.
///
/// ## Errors
///
/// `to_html_with_options()` never errors with normal markdown because markdown
/// does not have syntax errors, so feel free to `unwrap()`.
/// However, MDX does have syntax errors.
/// When MDX is turned on, there are several errors that can occur with how
/// expressions, ESM, and JSX are written.
///
/// ## Examples
///
/// ```
/// use markdown::{to_html_with_options, CompileOptions, Options};
/// # fn main() -> Result<(), markdown::message::Message> {
///
/// // Use GFM:
/// let result = to_html_with_options("~Venus~Mars!", &Options::gfm())?;
///
/// assert_eq!(result, "<p><del>Venus</del>Mars!</p>");
///
/// // Live dangerously / trust the author:
/// let result = to_html_with_options("<div>\n\n# Hi Jupiter!\n\n</div>", &Options {
///     compile: CompileOptions {
///       allow_dangerous_html: true,
///       allow_dangerous_protocol: true,
///       ..CompileOptions::default()
///     },
///     ..Options::default()
/// })?;
///
/// assert_eq!(result, "<div>\n<h1>Hi Jupiter!</h1>\n</div>");
/// # Ok(())
/// # }
/// ```
pub fn to_html_with_options(value: &str, options: &Options) -> Result<String, message::Message> {
    let (events, parse_state) = parser::parse(value, &options.parse, usize::MAX)?;
    Ok(to_html::compile(
        &events,
        parse_state.bytes,
        &options.compile,
    ))
}

/// Turn markdown into a syntax tree.
///
/// ## Errors
///
/// `to_mdast()` never errors with normal markdown because markdown does not
/// have syntax errors, so feel free to `unwrap()`.
/// However, MDX does have syntax errors.
/// When MDX is turned on, there are several errors that can occur with how
/// JSX, expressions, or ESM are written.
///
/// ## Examples
///
/// ```
/// use markdown::{to_mdast, ParseOptions};
/// # fn main() -> Result<(), markdown::message::Message> {
///
/// let tree = to_mdast("# Hi *Earth*!", &ParseOptions::default())?;
///
/// println!("{:?}", tree);
/// // => Root { children: [Heading { children: [Text { value: "Hi ", position: Some(1:3-1:6 (2-5)) }, Emphasis { children: [Text { value: "Earth", position: Some(1:7-1:12 (6-11)) }], position: Some(1:6-1:13 (5-12)) }, Text { value: "!", position: Some(1:13-1:14 (12-13)) }], position: Some(1:1-1:14 (0-13)), depth: 1 }], position: Some(1:1-1:14 (0-13)) }
/// # Ok(())
/// # }
/// ```
pub fn to_mdast(value: &str, options: &ParseOptions) -> Result<mdast::Node, message::Message> {
    let (mut events, parse_state) = parser::parse(value, options, usize::MAX)?;
    container_ends::end_before_empty_lines(&mut events);
    let node = to_mdast::compile(&events, parse_state.bytes)?;
    Ok(node)
}

/// Aspen fork: turn markdown into a syntax tree, as [`to_mdast()`][] does, and say where the
/// parts of its links, images, and definitions, and its code spans, were written, which the tree
/// does not: by where they start, one that holds another before it.
///
/// Once `max_containers` block quotes, list items, and footnote definitions are open in one
/// another, no more are opened: what would open one is read as text. Each line is read against
/// every container open before it, so a text that nests hundreds takes the time of hundreds. A
/// caller that does not use a tree nesting deeper than some limit asks for one container more than
/// it, and learns from the tree as soon that it is too deep.
///
/// ## Errors
///
/// As [`to_mdast()`][].
pub fn to_mdast_with_parts(
    value: &str,
    options: &ParseOptions,
    max_containers: usize,
) -> Result<(mdast::Node, alloc::vec::Vec<WrittenPart>), message::Message> {
    let (mut events, parse_state) = parser::parse(value, options, max_containers)?;
    container_ends::end_before_empty_lines(&mut events);
    let node = to_mdast::compile(&events, parse_state.bytes)?;
    Ok((node, written_parts::written_parts(&events)))
}
