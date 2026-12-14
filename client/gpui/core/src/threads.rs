//! What a thread's summary under its starter says, and how its parent channel is named where a
//! reply may be shown there too (`useEchoTarget`, `ThreadSummary` in `MessageItem.tsx`).

use crate::i18n::{self, LocalTime, tr};
use crate::notify_rules::is_dm;
use crate::store::RecordStore;
use aspen_wire::ChannelId;
use aspen_wire::message_enum::Channel;

/// How the parent channel a thread reply may also be shown in is named: `#name`, or this
/// conversation for a DM or a channel not held.
pub fn echo_target(store: &RecordStore, parent: ChannelId) -> String {
    match store.channel(parent) {
        Some(parent) if !is_dm(parent) => format!("#{}", parent.name),
        Some(_) | None => tr::threads::this_conversation(),
    }
}

/// What the summary under a thread's starter says: how many replies it has, or View thread for
/// none (or a thread not held yet), and when the last came while there are any. `local` reads a
/// moment, in milliseconds since the epoch, on the reader's clock.
pub fn summary(
    thread: Option<&Channel>,
    local: impl Fn(i64) -> LocalTime,
) -> (String, Option<String>) {
    let count = thread.map_or(0, |thread| thread.reply_count);
    if count == 0 {
        return (tr::threads::view_thread(), None);
    }
    let last = thread
        .and_then(|thread| thread.last_reply_at)
        .map(|at| tr::threads::last_reply(i18n::time_of_day(local(at.timestamp_millis()))));
    (tr::threads::replies(count), last)
}
