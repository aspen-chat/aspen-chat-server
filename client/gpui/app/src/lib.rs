//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

mod age_gate;
mod conversation;
pub mod embed;
mod failure;
pub mod fonts;
mod home;
pub mod icons;
mod markdown;
mod message_actions;
pub mod plugin_channel;
mod reactions;
mod replies;
mod root;
mod saved;
mod server_form;
mod sign_in;
mod signed_out;
pub mod theme;
mod welcome;

pub use root::Root;
