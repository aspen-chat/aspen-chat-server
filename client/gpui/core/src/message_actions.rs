//! What a reader may do with a message: the decisions behind its actions, kept apart from how
//! they are drawn. The TypeScript client makes the same ones in `MessageItem.tsx` and
//! `messageKinds.ts`.

use aspen_wire::UserId;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::permissions::Permissions;

/// What a message's kind lets a reader do with it, whoever they are and whatever they may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindActions {
    /// Whether a thread may be started on it.
    pub threadable: bool,
    /// Whether it may be reported.
    pub reportable: bool,
}

impl KindActions {
    /// A record of something that happened (a poll closing, a call, a join, a community's
    /// growth) and a thread's echo start no thread; a call's record and the notices of who joined
    /// are no one's to report.
    pub fn of(kind: MessageKind) -> KindActions {
        let (threadable, reportable) = match kind {
            MessageKind::Standard
            | MessageKind::Poll
            | MessageKind::Command
            | MessageKind::Warning => (true, true),
            MessageKind::PollClosed | MessageKind::ThreadEcho => (false, true),
            MessageKind::Call
            | MessageKind::MissedCall
            | MessageKind::MemberJoined
            | MessageKind::CommunityGrew => (false, false),
            // A kind this build cannot read allows nothing, as in the TypeScript client.
            MessageKind::Unrecognized => (false, false),
        };
        KindActions {
            threadable,
            reportable,
        }
    }
}

/// Where a message is read, and by whom: what its actions are decided against.
#[derive(Debug, Clone, Copy)]
pub struct Reader {
    /// The reader, when signed in.
    pub me: Option<UserId>,
    /// What the reader may do in the message's channel.
    pub permissions: Permissions,
    /// Whether the message is a thread's reply, read in the thread.
    pub in_thread: bool,
    /// Whether the view it is read in offers threads at all.
    pub threads_offered: bool,
}

/// What the reader may do with one message. Each is offered only where it is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageActions {
    pub own: bool,
    pub react: bool,
    /// Opening a thread that exists, or starting one.
    pub thread: bool,
    pub edit: bool,
    pub delete: bool,
    pub report: bool,
    /// Whether Mark unread is offered: the reader's own messages never make a channel unread
    /// to them.
    pub mark_unread: bool,
    pub pin: bool,
    /// Whether its author may still show this thread reply in the parent channel.
    pub echo: bool,
}

impl MessageActions {
    /// `author_is_system`: whether the message's author is the deployment's system account,
    /// whose notices are no one's to report.
    pub fn of(message: &Message, reader: Reader, author_is_system: bool) -> MessageActions {
        let Reader {
            me,
            permissions,
            in_thread,
            threads_offered,
        } = reader;
        let kind = KindActions::of(message.kind);
        let own = me == Some(message.author);
        MessageActions {
            own,
            react: permissions.contains(Permissions::ADD_REACTIONS),
            // Opening a thread that exists is reading it; starting one takes Start threads.
            thread: threads_offered
                && !in_thread
                && kind.threadable
                && (message.thread.is_some() || permissions.contains(Permissions::START_THREADS)),
            // A poll's card is changed by voting, not by rewriting, and rewriting puts new
            // words in a message, which takes what posting there takes; deleting does not.
            edit: own
                && message.kind == MessageKind::Standard
                && permissions.contains(if in_thread {
                    Permissions::SEND_IN_THREADS
                } else {
                    Permissions::SEND_MESSAGES
                }),
            delete: own || permissions.contains(Permissions::MANAGE_MESSAGES),
            report: me.is_some() && !own && !author_is_system && kind.reportable,
            mark_unread: !own,
            pin: permissions.contains(Permissions::PIN_MESSAGES),
            echo: in_thread
                && own
                && message.echo.is_none()
                && matches!(message.kind, MessageKind::Standard | MessageKind::Command)
                && permissions.contains(Permissions::SEND_MESSAGES),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "11111111-1111-7111-8111-000000000001";
    const OTHER: &str = "11111111-1111-7111-8111-000000000002";

    fn message(author: &str, kind: &str) -> Message {
        crate::testing::record(
            "message",
            json!({
                "id": "aaaaaaaa-aaaa-7aaa-8aaa-000000000010",
                "channelId": "aaaaaaaa-aaaa-7aaa-8aaa-000000000001",
                "author": author,
                "kind": kind,
                "timestamp": "2027-01-15T08:00:00Z",
            }),
        )
    }

    fn reader(permissions: Permissions, in_thread: bool) -> Reader {
        Reader {
            me: Some(serde_json::from_value(json!(ME)).unwrap()),
            permissions,
            in_thread,
            threads_offered: true,
        }
    }

    #[test]
    fn an_author_edits_and_deletes_their_own_text_and_reports_none_of_it() {
        let posting = Permissions::SEND_MESSAGES;
        let actions = MessageActions::of(&message(ME, "standard"), reader(posting, false), false);
        assert!(actions.edit && actions.delete);
        assert!(!actions.report && !actions.mark_unread);
    }

    #[test]
    fn rewriting_takes_what_posting_takes_where_it_is_read() {
        let mine = message(ME, "standard");
        let channel_only = Permissions::SEND_MESSAGES;
        assert!(!MessageActions::of(&mine, reader(channel_only, true), false).edit);
        assert!(MessageActions::of(&mine, reader(Permissions::SEND_IN_THREADS, true), false).edit);
        assert!(!MessageActions::of(&mine, reader(Permissions::empty(), false), false).edit);
        // Deleting one's own takes nothing.
        assert!(MessageActions::of(&mine, reader(Permissions::empty(), false), false).delete);
    }

    #[test]
    fn a_poll_is_not_rewritten() {
        let poll = message(ME, "poll");
        assert!(!MessageActions::of(&poll, reader(Permissions::SEND_MESSAGES, false), false).edit);
    }

    #[test]
    fn someone_elses_message_is_deleted_only_by_a_moderator() {
        let theirs = message(OTHER, "standard");
        let plain = MessageActions::of(&theirs, reader(Permissions::SEND_MESSAGES, false), false);
        assert!(!plain.delete && !plain.edit && plain.report && plain.mark_unread);
        let moderating = reader(Permissions::MANAGE_MESSAGES, false);
        assert!(MessageActions::of(&theirs, moderating, false).delete);
    }

    #[test]
    fn notices_and_the_system_accounts_messages_are_no_ones_to_report() {
        let reading = reader(Permissions::empty(), false);
        assert!(!MessageActions::of(&message(OTHER, "memberJoined"), reading, false).report);
        assert!(!MessageActions::of(&message(OTHER, "standard"), reading, true).report);
        let signed_out = Reader {
            me: None,
            ..reading
        };
        assert!(!MessageActions::of(&message(OTHER, "standard"), signed_out, false).report);
    }

    #[test]
    fn a_thread_is_started_with_start_threads_and_never_inside_one() {
        let theirs = message(OTHER, "standard");
        assert!(!MessageActions::of(&theirs, reader(Permissions::empty(), false), false).thread);
        let starting = Permissions::START_THREADS;
        assert!(MessageActions::of(&theirs, reader(starting, false), false).thread);
        assert!(!MessageActions::of(&theirs, reader(starting, true), false).thread);
        let echo = message(OTHER, "threadEcho");
        assert!(!MessageActions::of(&echo, reader(starting, false), false).thread);
        let unoffered = Reader {
            threads_offered: false,
            ..reader(starting, false)
        };
        assert!(!MessageActions::of(&theirs, unoffered, false).thread);
    }

    #[test]
    fn a_thread_reply_is_echoed_by_its_author_where_they_may_post_in_the_channel() {
        let mine = message(ME, "standard");
        let both = Permissions::SEND_MESSAGES | Permissions::SEND_IN_THREADS;
        assert!(MessageActions::of(&mine, reader(both, true), false).echo);
        assert!(!MessageActions::of(&mine, reader(both, false), false).echo);
        let in_thread_only = reader(Permissions::SEND_IN_THREADS, true);
        assert!(!MessageActions::of(&mine, in_thread_only, false).echo);
        assert!(!MessageActions::of(&message(OTHER, "standard"), reader(both, true), false).echo);
    }
}
