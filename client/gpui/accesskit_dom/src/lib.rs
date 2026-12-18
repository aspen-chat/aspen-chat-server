//! AccessKit's adapter for a page. An app drawn on a canvas builds an accessibility tree as it
//! does on any other platform, and browsers read assistive technology only what is in the
//! document; so each node of that tree is kept as an element over the canvas, unseen and out of the
//! pointer's way, with the node's role, words, and states as ARIA says them and where the node is
//! drawn ([`Mirror`], in a browser alone). What an element says is decided by [`describe`], which
//! touches no page.

mod describe;
#[cfg(target_family = "wasm")]
mod mirror;

pub use describe::{
    Conduit, Described, Shape, Tag, conduit, describe, element_id, flows, runs_on, shape,
};
#[cfg(target_family = "wasm")]
pub use mirror::{Host, Mirror, Receiver};
