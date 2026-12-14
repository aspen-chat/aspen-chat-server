//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

mod age_gate;
mod attachments;
mod avatar;
mod blocking;
mod composer;
mod conversation;
mod custom_emoji;
mod failure;
mod files;
pub mod fonts;
mod foot;
mod gallery;
mod home;
pub mod icons;
mod link_cards;
mod markdown;
mod media;
mod message_actions;
mod people_picker;
mod reactions;
mod replies;
mod root;
mod saved;
mod server_form;
mod sign_in;
mod signed_out;
pub mod theme;
mod threads;
mod unread;
mod welcome;

pub use root::Root;
