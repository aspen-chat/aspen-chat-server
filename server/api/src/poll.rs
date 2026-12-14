//! Polls are opened with `POST /channels/{channel}/polls`, which also posts the message of kind
//! `poll` that shows them. Votes are a set keyed by (poll, option, user), so casting one is an
//! idempotent `PUT` on `/polls/{poll}/votes/{option}/@me` and withdrawing one a `DELETE` on the
//! same URL; only the calling user's own votes can be addressed. The poll's tally travels in
//! its record and is republished with every change, naming each answer's first few voters
//! (`app::poll::SHOWN_VOTERS`); everyone who voted for an answer is
//! `GET /polls/{poll}/votes/{option}`, earliest first, a page at a time.

use crate::auth::SessionUser;
use crate::error::{ApiResult, Problem};
use crate::extract::{Created, Json, NoContent, Path, Query};
use crate::include::{IncludeSet, Included, Page, Sideloaded};
use crate::message_enum::request::PollCreateRequest;
use crate::message_enum::{Poll, User};
use crate::{API_PREFIX, TAG_POLLS};
use aspen_app as app;
use aspen_app::context::GlobalServerContext;
use aspen_app::{ChannelId, PollId, UserId};
pub use aspen_wire::poll::{OwnWriteIn, PollOption, PollVote};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub type VoterPage = Page<User>;

/// What adding a written-in answer did: the answer the caller's vote went to, a new one or the
/// poll's matching answer, and the poll with its updated tally.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteInResult {
    /// The index of the answer the caller's vote went to.
    pub option: u32,
    /// The poll, with its updated tally.
    pub poll: Poll,
}

/// A voter's own answer to add to a poll.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteInRequest {
    /// The answer's text, trimmed, from 1 to 100 characters.
    // `app::poll::MAX_OPTION_CHARS`.
    pub label: String,
}

/// Relationships a poll read can sideload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum PollInclude {
    /// The calling user's own votes on the poll, as `included.pollVotes`.
    Votes,
}

/// Body of a poll read; a named alias for the same reason as `api::community::CommunityRead`.
pub type PollRead = Sideloaded<Poll>;

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PollReadQuery {
    /// Related records to return alongside the poll, comma separated.
    #[serde(default)]
    #[param(value_type = Option<Vec<PollInclude>>, style = Form, explode = false)]
    pub include: IncludeSet<PollInclude>,
}

/// Opens a poll. The message showing it is delivered on the event stream.
#[utoipa::path(
    post,
    path = "/channels/{channel}/polls",
    tag = TAG_POLLS,
    params(("channel" = ChannelId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, body = Poll, headers(("Location" = String, description = "URL of the new poll"))),
        (status = ACCEPTED, description = "Waiting: the channel is busy, and the poll waits its turn for the channel's mana; its duration counts from when it is posted", body = crate::message::HeldMessage),
        (status = BAD_REQUEST, description = "`badRequest` or `validation` (question, options, or duration out of bounds, or a plugin's channel, which holds no messages)", body = Problem),
        (status = TOO_MANY_REQUESTS, description = "`channelBusy`: the channel cannot take more waiting for its mana now; try again after `Retry-After`", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: a permission this needs is missing; `blocked`: a block stands between the two people of this one-to-one DM", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = UNPROCESSABLE_ENTITY, description = "`pluginRefused`: a plugin refused the question or answers, or would have changed them", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
        (status = SERVICE_UNAVAILABLE, description = "`pluginUnavailable`: a plugin that must decide what is posted here could not", body = Problem),
    )
)]
pub async fn create_poll(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
    Json(request): Json<PollCreateRequest>,
) -> ApiResult<Response> {
    Ok(
        match app::poll::create_poll(&state, user.id, channel, request, None).await? {
            app::poll::CreatedPoll::Posted(posted) => {
                let (poll, _) = *posted;
                let location = format!("{API_PREFIX}/polls/{}", poll.id.0);
                Created::new(location, poll).into_response()
            }
            app::poll::CreatedPoll::Waiting(held) => (
                StatusCode::ACCEPTED,
                Json(crate::message::HeldMessage::from(*held)),
            )
                .into_response(),
        },
    )
}

/// Reads a poll with its current tally. `include` sideloads the caller's own votes.
#[utoipa::path(
    get,
    path = "/polls/{poll}",
    tag = TAG_POLLS,
    params(("poll" = PollId, Path), PollReadQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = PollRead),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_poll(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(poll): Path<PollId>,
    Query(query): Query<PollReadQuery>,
) -> ApiResult<Json<PollRead>> {
    let record = app::poll::read_poll(&state, user.id, poll).await?;
    let (poll_votes, own_write_ins) = if query.include.contains(PollInclude::Votes) {
        let ids = [poll];
        let (votes, write_ins) = tokio::try_join!(
            app::poll::read_votes(&state, user.id, &ids),
            app::poll::read_own_write_ins(&state, user.id, &ids),
        )?;
        (Some(votes), Some(write_ins))
    } else {
        (None, None)
    };
    Ok(Json(PollRead::new(
        record,
        Included {
            poll_votes,
            own_write_ins,
            ..Included::default()
        },
    )))
}

/// Closes a poll before its deadline, as the deadline would: the final tally is published and
/// the poll-closed message posted. The poll's creator may, and so may a holder of Manage
/// messages in its channel. A poll already closed is answered as it stands.
#[utoipa::path(
    post,
    path = "/polls/{poll}/close",
    tag = TAG_POLLS,
    params(("poll" = PollId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = Poll),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: neither the creator nor a holder of Manage messages", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn close_poll(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(poll): Path<PollId>,
) -> ApiResult<Json<Poll>> {
    Ok(Json(app::poll::close_poll(&state, user.id, poll).await?))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct VotersQuery {
    /// Continue after the page whose `nextCursor` this is.
    pub cursor: Option<String>,
    /// How many to return, at most 100; 50 when absent.
    pub limit: Option<u32>,
}

/// How many voters a page holds when no `limit` is given.
const DEFAULT_VOTERS_PAGE: u32 = 50;

/// Everyone who voted for an answer and still has an account, earliest first, a page at a
/// time. `nextCursor` is the `cursor` of the page after this one, and `null` on the last; a
/// page may hold fewer than `limit` and not be the last.
#[utoipa::path(
    get,
    path = "/polls/{poll}/votes/{option}",
    tag = TAG_POLLS,
    params(
        ("poll" = PollId, Path),
        ("option" = u32, Path, description = "Index into the poll's answers"),
        VotersQuery,
    ),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoterPage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for an anonymous poll, no such answer, or a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_voters(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path((poll, option)): Path<(PollId, u32)>,
    Query(query): Query<VotersQuery>,
) -> ApiResult<Json<VoterPage>> {
    let page = app::poll::read_voters(
        &state,
        user.id,
        poll,
        option,
        query.cursor.as_deref(),
        query.limit.unwrap_or(DEFAULT_VOTERS_PAGE),
    )
    .await?;
    // Read in one batch, then put back in the list's order.
    let mut users: std::collections::HashMap<UserId, User> =
        app::user::read_users(&state, user.id, &page.items)
            .await?
            .into_iter()
            .map(|u| {
                let record = User::from(u);
                (record.id, record)
            })
            .collect();
    Ok(Json(VoterPage::new(
        page.items
            .iter()
            .filter_map(|id| users.remove(id))
            .collect(),
        page.next_cursor,
    )))
}

/// Casts a vote. On a single-choice poll this replaces any earlier vote by the caller.
#[utoipa::path(
    put,
    path = "/polls/{poll}/votes/{option}/@me",
    tag = TAG_POLLS,
    params(
        ("poll" = PollId, Path),
        ("option" = u32, Path, description = "Index into the poll's `options`"),
    ),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Vote cast; the poll with its updated tally", body = Poll),
        (status = OK, description = "Vote already cast", body = Poll),
        (status = BAD_REQUEST, description = "`badRequest` or `validation` (no such option)", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`blocked`: a block stands between the two people of this one-to-one DM", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = CONFLICT, description = "`pollClosed`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn add_vote(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path((poll, option)): Path<(PollId, u32)>,
) -> ApiResult<(StatusCode, Json<Poll>)> {
    let (created, record) = app::poll::add_vote(&state, user.id, poll, option).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(record)))
}

/// Withdraws a vote. Succeeds whether or not the caller had voted for the option, in a channel
/// they may view, as voting does.
#[utoipa::path(
    delete,
    path = "/polls/{poll}/votes/{option}/@me",
    tag = TAG_POLLS,
    params(
        ("poll" = PollId, Path),
        ("option" = u32, Path, description = "Index into the poll's `options`"),
    ),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`blocked`: a block stands between the two people of this one-to-one DM", body = Problem),
        (status = NOT_FOUND, description = "No such poll, or one in a channel the caller may not view", body = Problem),
        (status = CONFLICT, description = "`pollClosed`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn remove_vote(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path((poll, option)): Path<(PollId, u32)>,
) -> ApiResult<NoContent> {
    app::poll::remove_vote(&state, user.id, poll, option).await?;
    Ok(NoContent)
}

/// Adds the caller's own answer to a poll that allows write-ins, and votes for it for them,
/// which takes posting in its channel. An answer the poll already has (ignoring case and spacing) is voted for instead of added, and
/// does not use up the caller's one write-in.
#[utoipa::path(
    post,
    path = "/polls/{poll}/write-ins",
    tag = TAG_POLLS,
    params(("poll" = PollId, Path)),
    request_body = WriteInRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Added, with the caller's vote", body = WriteInResult, headers(("Location" = String, description = "URL of the new answer"))),
        (status = OK, description = "The poll already had this answer; the caller's vote went to it", body = WriteInResult),
        (status = BAD_REQUEST, description = "`badRequest` or `validation` (write-ins not allowed, answer length, or the poll holds all it may)", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden` without Send messages (or Send in threads); `blocked`: a block stands between the two people of this one-to-one DM", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = CONFLICT, description = "`pollClosed`, or `conflict`: the caller already has a write-in on this poll", body = Problem),
        (status = UNPROCESSABLE_ENTITY, description = "`pluginRefused`: a plugin refused the answer, or would have changed it", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
        (status = SERVICE_UNAVAILABLE, description = "`pluginUnavailable`: a plugin that must decide what is posted here could not", body = Problem),
    )
)]
pub async fn add_write_in(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(poll): Path<PollId>,
    Json(request): Json<WriteInRequest>,
) -> ApiResult<Response> {
    let (outcome, record) = app::poll::write_in(&state, user.id, poll, &request.label).await?;
    Ok(match outcome {
        app::poll::WriteInOutcome::Added(option) => Created::new(
            format!("{API_PREFIX}/polls/{}/write-ins/{option}", poll.0),
            WriteInResult {
                option,
                poll: record,
            },
        )
        .into_response(),
        app::poll::WriteInOutcome::Existing(option) => (
            StatusCode::OK,
            Json(WriteInResult {
                option,
                poll: record,
            }),
        )
            .into_response(),
    })
}

/// Removes a written-in answer and every vote for it. Its index stays empty (`null` in
/// `writeIns`), so no other answer's index changes. Its writer and the poll's creator may, and
/// so may anyone with Manage messages.
#[utoipa::path(
    delete,
    path = "/polls/{poll}/write-ins/{option}",
    tag = TAG_POLLS,
    params(
        ("poll" = PollId, Path),
        ("option" = u32, Path, description = "The answer's index: `options.len()` plus its place in `writeIns`"),
    ),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT, description = "Removed"),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: a permission this needs is missing", body = Problem),
        (status = NOT_FOUND, description = "No such standing write-in", body = Problem),
        (status = CONFLICT, description = "`pollClosed`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn remove_write_in(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path((poll, option)): Path<(PollId, u32)>,
) -> ApiResult<NoContent> {
    app::poll::remove_write_in(&state, user.id, poll, option).await?;
    Ok(NoContent)
}
