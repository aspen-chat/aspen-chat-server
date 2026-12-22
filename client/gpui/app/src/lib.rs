//! The GPUI client's views. They read and change the client's state through
//! `aspen_client_core` and draw it; what they say is the shared catalogue's (`tr`).

#![cfg_attr(target_family = "wasm", warn(clippy::disallowed_types))]

pub mod about;
mod activity;
mod admin;
mod age_gate;
mod announce;
mod attachments;
mod attributions;
mod auto_table;
#[cfg(feature = "automation")]
pub mod automation;
mod avatar;
#[cfg(test)]
mod back;
pub mod background;
mod blocking;
mod bots;
mod bottom_sheet;
pub mod calls;
pub mod chart;
mod code_colours;
mod composer;
mod confirm;
pub mod contained;
mod conversation;
mod copy_id;
mod custom_emoji;
mod date_field;
#[cfg(any(calls, target_family = "wasm"))]
mod device_choice;
mod device_link;
mod dialogs;
mod documents;
mod edit_profile;
mod email;
pub mod embed;
pub mod emoji_picker;
mod failure;
mod files;
pub mod fonts;
mod foot;
pub mod forced_colors;
mod gallery;
#[cfg(all(calls, target_os = "linux"))]
pub mod h264;
pub mod handoff;
mod heard;
mod hold;
mod home;
pub mod icons;
mod joining;
pub mod language;
mod layout;
mod link_cards;
mod listed;
mod manage;
mod markdown;
mod media;
mod members;
pub mod menu_bar;
mod message_actions;
mod message_end;
pub mod message_text;
pub mod motion;
mod named_menu;
mod navigate;
mod new_account;
mod nickname_form;
pub mod no_devices;
mod notices;
mod notify;
mod overscroll;
mod page_address;
mod pages;
mod password_reset;
mod people_picker;
mod person_chip;
mod person_menu;
mod personal;
mod pins;
#[cfg(calls)]
mod players;
pub mod plugin_channel;
mod plugins;
mod polls;
mod presence;
mod profile_card;
mod provider_return;
mod qr;
mod rail;
mod reactions;
mod replies;
mod root;
mod route_error;
mod saved;
mod schedule_form;
pub mod scroll_diagnostics;
mod search;
mod security;
mod selectable;
mod server_form;
mod servers;
pub mod settings;
mod settings_search;
mod sideways;
mod sign_in;
mod signed_out;
mod soft_keyboard;
mod sounds;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod spelling;
mod spoiler;
mod spoken;
mod step_slider;
mod system_contrast;
pub mod system_text_size;
pub mod text_boxes;
pub mod theme;
mod threads;
mod tip;
pub mod title_bar;
mod unread;
mod unsaved;
mod waiting;
#[cfg(target_family = "wasm")]
mod web_devices;
#[cfg(target_family = "wasm")]
mod web_page;
mod welcome;
pub mod zoom;

pub use aspen_client_core::route::{APP_LINK_MAX_CHARS, app_link};
pub use media::Media;
pub use root::Root;
