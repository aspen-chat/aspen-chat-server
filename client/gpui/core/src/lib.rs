//! The GPUI client's core: everything it knows of Aspen that is not drawing. It depends on no UI
//! toolkit, so its tests run alone, as the TypeScript client's `packages/protocol` is free of
//! React. Where the two clients must agree, a vector file in `spec/` holds both to the same cases.

pub mod accounts;
pub mod activity;
pub mod admin;
pub mod age_gate;
pub mod bots;
pub mod channel_list;
pub mod chart;
pub mod community_settings;
pub mod composer;
pub mod crop;
pub mod deployment_admin;
pub mod deployments;
pub mod device_link;
pub mod dms;
pub mod emoji;
pub mod groups;
pub mod i18n;
pub mod identity;
pub mod initials;
pub mod invite_links;
pub mod layout;
pub mod layout_order;
pub mod mana;
pub mod media;
pub mod message_actions;
pub mod name_colors;
pub mod net;
pub mod new_messages;
pub mod notices;
pub mod notify_rules;
pub mod paging;
pub mod place;
pub mod plugin_view;
pub mod plugins;
pub mod polls;
pub mod preferences;
pub mod presence;
pub mod profile;
pub mod protocol;
pub mod qr;
pub mod quick_reactions;
pub mod rail;
pub mod reorder;
pub mod report;
pub mod route;
pub mod safe_url;
pub mod search;
pub mod settings_search;
pub mod signed_out;
pub mod store;
pub mod sync;
#[cfg(test)]
mod testing;
pub mod threads;
pub mod voice_list;
