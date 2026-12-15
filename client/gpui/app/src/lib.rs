//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

mod activity;
mod age_gate;
mod attachments;
mod avatar;
mod blocking;
mod composer;
mod conversation;
mod custom_emoji;
mod date_field;
mod edit_profile;
pub mod embed;
pub mod emoji_picker;
mod failure;
mod files;
pub mod fonts;
mod foot;
mod gallery;
mod home;
pub mod icons;
mod language;
mod layout;
mod link_cards;
mod manage;
mod markdown;
mod media;
mod message_actions;
mod people_picker;
pub mod plugin_channel;
mod presence;
mod profile_card;
mod reactions;
mod replies;
mod root;
mod saved;
mod schedule_form;
mod server_form;
mod settings;
mod sign_in;
mod signed_out;
pub mod theme;
mod threads;
mod unread;
mod welcome;

pub use root::Root;
