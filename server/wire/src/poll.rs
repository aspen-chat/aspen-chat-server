//! Polls' options, tallies, and write-ins.

use crate::{PollId, UserId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The tally for one option of a poll.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollOptionResult {
    /// How many voted for the option.
    pub count: u32,
    /// The first to vote for the option, oldest vote first, at most five; everyone is
    /// `GET /polls/{poll}/votes/{option}`. `null` on an anonymous poll.
    // The five is `app::poll::SHOWN_VOTERS`.
    pub voters: Option<Vec<UserId>>,
}

/// One choice on a poll: its text and, optionally, an emoji shown beside it.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollOption {
    /// The choice's text, trimmed, from 1 character.
    // At most `app::poll::MAX_OPTION_CHARS`.
    pub label: String,
    /// A single emoji; `null` for none, which a request may also leave out.
    #[serde(default)]
    pub emoji: Option<String>,
}

/// An answer a voter added to a poll.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollWriteIn {
    /// The answer's text, trimmed, from 1 character.
    // At most `app::poll::MAX_OPTION_CHARS`.
    pub label: String,
    /// Who wrote it in; `null` on an anonymous poll, where it would say how they voted, and
    /// once their account is gone.
    pub written_by: Option<UserId>,
}

/// One of the calling user's own write-ins: the poll and the answer's index. Sent only to the
/// writer, since an anonymous poll's record does not say who wrote what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OwnWriteIn {
    /// The poll written in on.
    pub poll: PollId,
    /// The answer's index among the poll's answers, after its `options`.
    pub option: u32,
}

/// One of the calling user's own votes: the poll and the index of the answer voted for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollVote {
    /// The poll voted on.
    pub poll: PollId,
    /// The index of the answer voted for: the poll's `options` from 0, then its `writeIns`.
    pub option: u32,
}
