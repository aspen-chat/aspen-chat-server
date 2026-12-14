//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

mod conversation;
mod failure;
pub mod fonts;
mod home;
pub mod icons;
mod markdown;
mod reactions;
mod root;
mod saved;
mod sign_in;
pub mod theme;

pub use root::Root;
