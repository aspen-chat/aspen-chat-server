//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

mod age_gate;
mod avatar;
mod conversation;
mod failure;
pub mod fonts;
mod foot;
mod home;
pub mod icons;
mod markdown;
mod message_actions;
mod reactions;
mod replies;
mod root;
mod saved;
mod server_form;
mod sign_in;
mod signed_out;
pub mod theme;
mod unread;
mod welcome;

pub use root::Root;
