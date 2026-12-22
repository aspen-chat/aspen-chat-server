//! What the event stream tells of as it happens and never keeps: no sequence, no replay, and
//! nothing in the database.

use crate::user::UserStatusRecord;
use crate::{ChannelId, UserId};
use serde::{Deserialize, Serialize};

/// How often a client says again that its user is still typing in a channel, while they type.
pub const TYPING_REFRESH_SECONDS: u64 = 3;

/// How long a client shows someone as typing after the last word that they are: a client that
/// stops refreshing (its connection lost, its app closed) is let go of by everyone this long
/// after.
pub const TYPING_EXPIRY_SECONDS: u64 = 8;

/// One thing the event stream tells of as it happens, in an `ephemeral` frame.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    strum::EnumDiscriminants,
)]
#[serde(tag = "type", rename_all = "camelCase")]
// Each event's kind, named as its `type` tag, so a reader tells an event of a kind a newer
// deployment added from one it cannot read.
#[strum_discriminants(
    name(EphemeralEventKind),
    derive(Hash, strum::VariantArray, strum::IntoStaticStr, strum::EnumString),
    strum(serialize_all = "camelCase")
)]
pub enum EphemeralEvent {
    /// Someone is typing in a channel (`typing: true`), said again every 3 seconds while they
    /// go on and shown for 8 seconds after the last time, or has stopped (`typing: false`):
    /// sent their message, emptied the box, or lost their connection.
    // The seconds are `TYPING_REFRESH_SECONDS` and `TYPING_EXPIRY_SECONDS`.
    #[serde(rename_all = "camelCase")]
    Typing {
        /// The channel they are typing in.
        channel_id: ChannelId,
        /// Who is typing.
        user_id: UserId,
        /// Whether they are typing now.
        typing: bool,
    },
    /// The presence of users the connection watches (`watchPresence`), each as the reader may
    /// learn it, for those whose presence changed or whom a `watchPresence` after the
    /// connection's first added. Changes are gathered for up to a second and told together,
    /// and only what differs from what the connection was last told of each.
    // The second is `PRESENCE_WINDOW_MILLIS`.
    #[serde(rename_all = "camelCase")]
    Presence {
        /// Each user told of, with their presence as the reader may learn it.
        statuses: Vec<UserStatusRecord>,
    },
    /// The server took up the connection's latest `watchPresence`: every change to its users
    /// from now on is told. Sent for each list taken up, the latest sent, at most one a
    /// second. A client reads the users of its first list whole once this
    /// arrives, so a change before it is in the read and one after it is told; a list the
    /// server was too busy to hear is never answered, and the client sends it again.
    PresenceWatching,
    /// The level of a channel's mana while it is below full, told to those
    /// viewing the channel (`viewing`) at most twice a second as it is spent, and once when they
    /// start viewing one below full. Between frames it recharges at `recharge` a second from
    /// `level` at `at`, up to `max`, so a client animates it itself. `level` is in thousandths
    /// of mana, and below zero while the channel is in debt.
    // See `app::mana`.
    #[serde(rename_all = "camelCase")]
    Mana {
        /// The channel.
        channel_id: ChannelId,
        /// Its mana at `at`, in thousandths of mana; below zero while the channel is in debt.
        level: i64,
        /// The most it holds, in whole mana.
        max: u32,
        /// How much it recharges a second, in whole mana.
        recharge: u32,
        /// When it stood at `level`, by the server's clock.
        at: chrono::DateTime<chrono::Utc>,
        /// Whether anything waits for the channel's mana, so its priority queue is in force: as
        /// the frame was told, and told again as the queue empties.
        #[serde(default)]
        queued: bool,
    },
    /// How many people who may view a channel the connection views (`viewing`) are online, not
    /// away, as `GET /channels/{channel}/presence` counts them: the reader always among them.
    /// Told at once for a channel the connection begins to view, then whenever presence,
    /// membership, roles, or overrides change the count, at most once every ten seconds, the
    /// latest count told as each ten seconds end.
    #[serde(rename_all = "camelCase")]
    ChannelOnline {
        /// The channel.
        channel_id: ChannelId,
        /// How many who may view it are online, the reader among them.
        online: u32,
    },
    /// The deployment's installed plugins changed: one was installed, upgraded, turned on or
    /// off, reordered, or removed. Told once per change to every
    /// connection of each API server as it takes the change up. The client reads `GET /plugins`
    /// again and drops what it shows of plugins no longer listed.
    // See `app::plugin::registry`.
    PluginCatalogueChanged,
}

/// How long a server gathers changes to presence before telling its connections of them
/// together.
pub const PRESENCE_WINDOW_MILLIS: u64 = 1_000;

/// The most users one connection may watch the presence of (`watchPresence`); a longer list is
/// cut to this many, the first kept.
pub const MAX_WATCHED_PRESENCE: usize = crate::limits::LIMITS.watched_presence as usize;

#[cfg(test)]
mod tests {
    use super::*;
    use strum::VariantArray as _;

    #[test]
    fn every_kind_is_named_as_its_tag() {
        let kinds: std::collections::BTreeSet<String> = EphemeralEventKind::VARIANTS
            .iter()
            .map(|&kind| <&str>::from(kind).to_owned())
            .collect();
        assert_eq!(
            kinds,
            crate::event_stream::tests::tags(schemars::schema_for!(EphemeralEvent), "type")
        );
    }
}
