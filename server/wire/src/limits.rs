//! Every limit on what a request may carry, held once: the server enforces each through the
//! constant its module names after it (`app::message::MAX_CONTENT_CHARS` is
//! `LIMITS.message_chars`), and `GET /deployment` serves them all as its `limits`, which clients
//! read per deployment rather than keep copies of. A limit added to what a request may carry is a
//! field here, read where it is enforced; `scripts/check_lockstep.py limits-enforced` fails on a
//! field nothing reads.
//!
//! Characters are Unicode scalar values. Limits on totals a record accumulates (roles in a
//! community, pins in a channel) and the clamps on how much one read returns are not here: a
//! request is never refused for them.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The limits on what this deployment's requests may carry. A request past one is refused with
/// `validation`, unless its description says it is cut short instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// The longest username, in characters.
    pub username_chars: u32,
    /// The longest display name a profile may give, in characters.
    pub display_name_chars: u32,
    /// The longest pronouns a profile may give, in characters.
    pub pronouns_chars: u32,
    /// The longest bio a profile may give, in characters.
    pub bio_chars: u32,
    /// The longest custom status, in characters.
    pub status_chars: u32,
    /// The shortest password that may be set, in bytes of UTF-8.
    pub password_min_bytes: u32,
    /// The longest password that may be set, in bytes of UTF-8.
    pub password_max_bytes: u32,
    /// The longest email address, in bytes.
    pub email_address_bytes: u32,
    /// The longest name a passkey may be given, in characters.
    pub passkey_name_chars: u32,
    /// The longest name a device may give itself when it asks to be linked, in characters.
    pub device_name_chars: u32,
    /// The most a user's preferences may take, serialised as JSON, in bytes.
    pub preferences_bytes: u32,

    /// The longest message, in characters.
    pub message_chars: u32,
    /// The most files one message may hold.
    pub message_attachments: u32,
    /// The longest description of a file, in characters.
    pub attachment_description_chars: u32,
    /// The longest name of a file, in characters.
    pub attachment_file_name_chars: u32,
    /// The longest media type a file may be declared as, in bytes.
    pub attachment_media_type_bytes: u32,
    /// The largest side a picture's stated size may give, in pixels.
    pub attachment_picture_side: u32,
    /// How soon a message may be scheduled to be sent, at the least, in seconds from now.
    pub scheduled_min_ahead_seconds: u32,
    /// How far ahead a message may be scheduled to be sent, at the most, in seconds from now.
    pub scheduled_max_ahead_seconds: u32,
    /// The longest text a message search may look for, in characters.
    pub search_text_chars: u32,

    /// The longest question of a poll, in characters.
    pub poll_question_chars: u32,
    /// The longest answer of a poll, its own or written in, in characters.
    pub poll_option_chars: u32,
    /// The fewest answers a poll may be made with.
    pub poll_min_options: u32,
    /// The most answers a poll may be made with.
    pub poll_max_options: u32,
    /// The shortest a poll may be open, in seconds.
    pub poll_min_duration_seconds: u32,
    /// The longest a poll may be open, in seconds.
    pub poll_max_duration_seconds: u32,
    /// The most answers voters may write in to one poll, those removed since included.
    pub poll_write_ins: u32,

    /// The longest name of a community, channel, or category, in characters, once trimmed.
    pub name_chars: u32,
    /// The longest name of a community's role, in characters.
    pub role_name_chars: u32,
    /// The shortest name of a custom emoji, in characters.
    pub custom_emoji_name_min_chars: u32,
    /// The longest name of a custom emoji, in characters.
    pub custom_emoji_name_max_chars: u32,
    /// The largest picture of a custom emoji, in bytes.
    pub custom_emoji_bytes: u32,
    /// The most pixels a custom emoji's picture may have.
    pub custom_emoji_pixels: u32,
    /// The largest icon, in bytes.
    pub icon_bytes: u32,
    /// The most pixels an icon may have.
    pub icon_pixels: u32,
    /// The longest code someone may choose for an invite, in characters.
    pub invite_code_chars: u32,
    /// The longest reason a ban may give, in characters.
    pub ban_reason_chars: u32,
    /// The shortest a ban that ends may last, in seconds.
    pub ban_min_seconds: u32,
    /// The most accounts one bulk ban may name.
    pub bulk_ban_accounts: u32,
    /// The most people a group DM may hold, its maker among them.
    pub dm_recipients: u32,
    /// The longest a mute that ends may last, in seconds.
    pub mute_max_seconds: u32,
    /// The longest a chosen presence (away, do not disturb, invisible) that ends may last, in
    /// seconds.
    pub presence_override_max_seconds: u32,
    /// The longest push endpoint a device may subscribe with, in bytes.
    pub push_endpoint_bytes: u32,

    /// The longest explanation a report may give, in characters.
    pub report_explanation_chars: u32,
    /// The longest warning a moderator may send in resolving a report, in characters.
    pub report_warning_chars: u32,
    /// The longest name of a report category, in characters.
    pub report_category_name_chars: u32,
    /// The longest description of a report category, in characters.
    pub report_category_description_chars: u32,

    /// The longest display name of the deployment, in characters, once trimmed.
    pub deployment_display_name_chars: u32,
    /// The longest Privacy Policy or Terms of Use, in characters.
    pub deployment_document_chars: u32,
    /// The longest name of a deployment role, in characters.
    pub deployment_role_name_chars: u32,
    /// The longest subject of a newsletter post, in characters.
    pub newsletter_subject_chars: u32,
    /// The longest body of a newsletter post, in characters.
    pub newsletter_body_chars: u32,
    /// The most accounts one registration invite may create.
    pub registration_invite_uses: u32,
    /// The longest a registration invite may last, in days.
    pub registration_invite_days: u32,
    /// The longest note a registration invite may carry, in characters.
    pub registration_invite_note_chars: u32,
    /// The longest note kept on another deployment, in characters.
    pub federation_note_chars: u32,
    /// The longest name of an identity provider, in characters.
    pub identity_provider_name_chars: u32,
    /// The longest issuer, client id, or client secret of an identity provider, in characters.
    pub identity_provider_setting_chars: u32,
    /// The longest search of the dashboard's directories, in characters.
    pub directory_search_chars: u32,
    /// The smallest an in-memory NATS stream may be set to, in MiB.
    pub nats_stream_min_mib: u32,

    /// The most commands one bot may declare.
    pub bot_commands: u32,
    /// The most parameters one command may take.
    pub bot_command_parameters: u32,
    /// The longest name of a command or of one of its parameters, in characters.
    pub bot_command_name_chars: u32,
    /// The longest description of a command or of one of its parameters, in characters.
    pub bot_command_description_chars: u32,
    /// The most languages a command's name and description may be translated into.
    pub bot_command_translations: u32,
    /// The longest pattern a parameter's value must match, in characters.
    pub bot_command_pattern_chars: u32,
    /// The longest value given for a command's parameter, in characters.
    pub bot_command_argument_chars: u32,

    /// The most messages one read of a channel may ask for (`limit`). A read `around` a message
    /// returns at most half as many on each side of it.
    pub messages_per_read: u32,
    /// The most users one read of statuses may ask about.
    pub statuses_per_read: u32,
    /// The most users one read of users may ask for (`GET /users?filter[id]=`). Absent from a
    /// deployment that predates it, which is read as allowing this build's own.
    #[serde(default = "users_per_read")]
    pub users_per_read: u32,
    /// The most read positions one request may move.
    pub read_positions_per_request: u32,
    /// The most users one event stream connection may watch the presence of; a longer list is
    /// cut to this many, the first kept.
    pub watched_presence: u32,
    /// The most channels one event stream connection may say it has open (`viewing`); a longer
    /// list is cut to this many, the first kept.
    pub viewing_channels: u32,
}

/// This deployment's limits.
pub const LIMITS: Limits = Limits {
    username_chars: USERNAME_CHARS,
    // Shown wherever the username would be, so it fits wherever that does.
    display_name_chars: USERNAME_CHARS,
    pronouns_chars: 40,
    bio_chars: 1000,
    status_chars: 200,
    password_min_bytes: 8,
    password_max_bytes: 1024,
    // RFC 5321's path limit, less its brackets.
    email_address_bytes: 254,
    passkey_name_chars: 64,
    device_name_chars: 64,
    preferences_bytes: 16 * 1024,

    message_chars: 10_000,
    message_attachments: 50,
    attachment_description_chars: 1500,
    attachment_file_name_chars: 255,
    // A media type is ASCII, and RFC 6838 allows 127 characters for each half.
    attachment_media_type_bytes: 255,
    attachment_picture_side: 100_000,
    scheduled_min_ahead_seconds: 60,
    scheduled_max_ahead_seconds: 730 * DAY_SECONDS,
    search_text_chars: 200,

    poll_question_chars: 300,
    poll_option_chars: 100,
    poll_min_options: 2,
    poll_max_options: 10,
    poll_min_duration_seconds: 10,
    poll_max_duration_seconds: 28 * DAY_SECONDS,
    poll_write_ins: 25,

    name_chars: 100,
    role_name_chars: 64,
    custom_emoji_name_min_chars: 2,
    custom_emoji_name_max_chars: 32,
    custom_emoji_bytes: 256 * 1024,
    // Four times on a side what clients scale one to.
    custom_emoji_pixels: 512 * 512,
    icon_bytes: 8 * 1024 * 1024,
    icon_pixels: 4096 * 4096,
    invite_code_chars: 16,
    ban_reason_chars: 512,
    ban_min_seconds: 60,
    bulk_ban_accounts: 1000,
    dm_recipients: 10,
    mute_max_seconds: 366 * DAY_SECONDS,
    presence_override_max_seconds: 30 * DAY_SECONDS,
    push_endpoint_bytes: 2048,

    report_explanation_chars: 1000,
    report_warning_chars: 2000,
    report_category_name_chars: 64,
    report_category_description_chars: 200,

    deployment_display_name_chars: 64,
    deployment_document_chars: 65_536,
    deployment_role_name_chars: 64,
    newsletter_subject_chars: 200,
    newsletter_body_chars: 100_000,
    registration_invite_uses: 1000,
    registration_invite_days: 365,
    registration_invite_note_chars: 200,
    federation_note_chars: 200,
    identity_provider_name_chars: 64,
    // As the `identity_provider` table's checks hold them.
    identity_provider_setting_chars: 1024,
    directory_search_chars: 100,
    nats_stream_min_mib: 16,

    bot_commands: 100,
    bot_command_parameters: 25,
    bot_command_name_chars: 32,
    bot_command_description_chars: 100,
    bot_command_translations: 50,
    bot_command_pattern_chars: 256,
    bot_command_argument_chars: 2000,

    messages_per_read: 200,
    statuses_per_read: 100,
    users_per_read: 100,
    read_positions_per_request: 100,
    watched_presence: 500,
    viewing_channels: 8,
};

fn users_per_read() -> u32 {
    LIMITS.users_per_read
}

const DAY_SECONDS: u32 = 24 * 60 * 60;

/// Long enough for any reasonable handle, short enough to show in member lists whole.
const USERNAME_CHARS: u32 = 32;

#[cfg(test)]
mod tests {
    use super::*;

    /// A deployment's limits from before `usersPerRead` are read whole, with this build's.
    #[test]
    fn limits_without_users_per_read_read_as_this_builds() {
        let mut sent = serde_json::to_value(LIMITS).unwrap();
        sent.as_object_mut()
            .unwrap()
            .remove("usersPerRead")
            .unwrap();
        let read: Limits = serde_json::from_value(sent).unwrap();
        assert_eq!(read, LIMITS);
    }
}
