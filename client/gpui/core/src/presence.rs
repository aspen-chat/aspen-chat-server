//! Choosing what to show of one's presence (`PresenceMenu.tsx`): the statuses offered in place
//! of what the caller's connections say, and how long each may last.

use crate::i18n::tr;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus};
use std::time::Duration;

/// The statuses the caller may choose in place of what their connections say, in the menu's
/// order; Online, which ends any of them, comes before them.
pub const CHOICES: [PresenceOverride; 3] = [
    PresenceOverride::Away,
    PresenceOverride::DoNotDisturb,
    PresenceOverride::Invisible,
];

/// How long a chosen status may last, in the menu's order; `None` lasts until it is changed.
/// The server takes up to thirty days.
pub const DURATIONS: [Option<Duration>; 7] = [
    None,
    Some(Duration::from_secs(15 * 60)),
    Some(Duration::from_secs(60 * 60)),
    Some(Duration::from_secs(3 * 60 * 60)),
    Some(Duration::from_secs(8 * 60 * 60)),
    Some(Duration::from_secs(24 * 60 * 60)),
    Some(Duration::from_secs(3 * 24 * 60 * 60)),
];

/// A length of [`DURATIONS`] as the menu names it.
pub fn duration_name(duration: Option<Duration>) -> String {
    match duration.map(|duration| duration.as_secs()) {
        None => tr::presence::durations::forever(),
        Some(900) => tr::presence::durations::fifteen_minutes(),
        Some(3600) => tr::presence::durations::hour(),
        Some(10_800) => tr::presence::durations::three_hours(),
        Some(28_800) => tr::presence::durations::eight_hours(),
        Some(86_400) => tr::presence::durations::day(),
        Some(259_200) => tr::presence::durations::three_days(),
        Some(seconds) => format!("{seconds}s"),
    }
}

/// A status's name.
pub fn status_name(status: UserOnlineStatus) -> String {
    match status {
        UserOnlineStatus::Online => tr::status::online(),
        UserOnlineStatus::Away => tr::status::away(),
        UserOnlineStatus::DoNotDisturb => tr::status::do_not_disturb(),
        UserOnlineStatus::Offline => tr::status::offline(),
        UserOnlineStatus::Invisible => tr::status::invisible(),
        // A status a newer deployment added is drawn and named as offline (`presence.md`).
        UserOnlineStatus::Unrecognized => tr::status::offline(),
    }
}

/// What choosing a status does, as the menu says beneath its name, where it says anything.
pub fn status_description(status: UserOnlineStatus) -> Option<String> {
    match status {
        // Online is what the caller is without choosing anything; its name says enough.
        UserOnlineStatus::Online => None,
        UserOnlineStatus::Away => Some(tr::presence::descriptions::away()),
        UserOnlineStatus::DoNotDisturb => Some(tr::presence::descriptions::do_not_disturb()),
        UserOnlineStatus::Invisible => Some(tr::presence::descriptions::invisible()),
        // Not offered: offline is what the caller is to others when no connection of theirs
        // is open, and a status this build does not know is never one to choose.
        UserOnlineStatus::Offline | UserOnlineStatus::Unrecognized => None,
    }
}

/// Whether someone shows as about: neither offline nor, as the caller sees themself, invisible.
pub fn shows_connected(status: UserOnlineStatus) -> bool {
    match status {
        UserOnlineStatus::Online | UserOnlineStatus::Away | UserOnlineStatus::DoNotDisturb => true,
        UserOnlineStatus::Offline | UserOnlineStatus::Invisible => false,
        UserOnlineStatus::Unrecognized => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_length_offered_is_named_and_within_what_the_server_takes() {
        let thirty_days = Duration::from_secs(30 * 24 * 60 * 60);
        for duration in DURATIONS {
            // Every length offered reads from the catalogue, never as bare seconds.
            if let Some(length) = duration {
                assert_ne!(duration_name(duration), format!("{}s", length.as_secs()));
            }
            assert!(duration.is_none_or(|duration| duration <= thirty_days));
        }
        assert_eq!(duration_name(None), tr::presence::durations::forever());
    }

    #[test]
    fn online_alone_says_nothing_beneath_its_name() {
        assert_eq!(status_description(UserOnlineStatus::Online), None);
        for status in CHOICES.map(UserOnlineStatus::from) {
            assert!(status_description(status).is_some(), "{status:?}");
        }
    }

    #[test]
    fn invisible_shows_as_offline_does() {
        assert!(shows_connected(UserOnlineStatus::DoNotDisturb));
        assert!(!shows_connected(UserOnlineStatus::Invisible));
        assert!(!shows_connected(UserOnlineStatus::Offline));
    }

    #[test]
    fn a_status_a_newer_deployment_added_is_named_as_offline_and_never_offered() {
        let unknown: UserOnlineStatus =
            serde_json::from_value(serde_json::json!("lurking")).unwrap();
        assert_eq!(status_name(unknown), tr::status::offline());
        assert!(!shows_connected(unknown));
        assert_eq!(status_description(unknown), None);
    }
}
