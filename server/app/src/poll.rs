//! Timed polls. A poll is opened with a message of kind `poll` in its channel and stays open
//! until `closes_at`, when a job saved with it (`close_at_deadline`) marks it closed and posts a message of kind
//! `poll_closed` announcing the outcome. Votes may be added and withdrawn while it is open, and
//! every change publishes the poll's current results, so readers follow the tally live.
//!
//! Results are computed inside the same transaction that changes the votes, with the poll row
//! locked, so the `Update` events for one poll leave in the order their tallies were taken.
//!
//! A poll's creator may allow write-ins: each voter may add one answer of their own, which
//! counts as their vote for it and is offered to everyone else, noting who wrote it except on
//! an anonymous poll. A written-in answer is an option like the creator's, numbered after them;
//! one that matches an answer already on the poll (ignoring case and spacing) is a vote for that
//! answer instead. The writer, the poll's creator, or anyone with Manage messages may remove a
//! write-in, which takes its votes with it and leaves its index empty, so no other answer's
//! index changes.

use crate::context::GlobalServerContext;
use crate::cursor::{List, Paged};
use crate::message::Message;
use crate::message::MessageKind;
use crate::permissions::{
    ChannelAccess, Permissions, channel_access, channel_access_moderating, channel_access_reading,
    missing,
};
use crate::plugin::intercept;
use crate::plugin::manifest::InterceptHook;
use crate::react::validate_emoji;
use crate::t;
use crate::{
    ChannelId, EventScope, HeldMessageId, MaybeLoaded, MessageId, PollId, UserId, publish_event,
};
use aspen_schema::{message, poll, poll_option, poll_vote};
use aspen_wire::message_enum;
use aspen_wire::message_enum::request::PollCreateRequest;
use aspen_wire::message_enum::server_event::{MessageEvent, PollEvent, ServerEvent};
use aspen_wire::poll::{
    OwnWriteIn, PollOption as PollOptionRecord, PollOptionResult, PollVote as PollVoteRecord,
    PollWriteIn,
};
use chrono::{DateTime, Utc};
use diesel::{
    BoolExpressionMethods, ExpressionMethods, Insertable, NullableExpressionMethods,
    OptionalExtension, QueryDsl, Queryable, Selectable, SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::collections::HashMap;

pub const MIN_OPTIONS: usize = aspen_wire::limits::LIMITS.poll_min_options as usize;
pub const MAX_OPTIONS: usize = aspen_wire::limits::LIMITS.poll_max_options as usize;
pub const MAX_QUESTION_CHARS: usize = aspen_wire::limits::LIMITS.poll_question_chars as usize;
pub const MAX_OPTION_CHARS: usize = aspen_wire::limits::LIMITS.poll_option_chars as usize;
pub const MIN_DURATION_SECONDS: u32 = aspen_wire::limits::LIMITS.poll_min_duration_seconds;
pub const MAX_DURATION_SECONDS: u32 = aspen_wire::limits::LIMITS.poll_max_duration_seconds;
/// The most answers voters may add to one poll, removed ones included, since each keeps its
/// index.
pub const MAX_WRITE_INS: usize = aspen_wire::limits::LIMITS.poll_write_ins as usize;

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = poll)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Poll {
    pub id: PollId,
    pub channel: ChannelId,
    pub created_by: UserId,
    pub question: String,
    pub multiple_choice: bool,
    pub anonymous: bool,
    pub allow_write_ins: bool,
    pub created_at: DateTime<Utc>,
    pub closes_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = poll_option)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct PollOption {
    poll: PollId,
    index: i32,
    label: String,
    emoji: Option<String>,
    write_in: bool,
    written_by: Option<UserId>,
    removed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = poll_vote)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct PollVote {
    poll: PollId,
    option_index: i32,
    user: UserId,
    timestamp: DateTime<Utc>,
}

/// Checks a creation request and returns the trimmed question and options.
fn validate(request: &PollCreateRequest) -> crate::Result<(String, Vec<PollOptionRecord>)> {
    let question = request.question.trim();
    if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
        return Err(crate::Error::Validation(t!(
            "pollQuestionLength",
            max = MAX_QUESTION_CHARS
        )));
    }
    if request.options.len() < MIN_OPTIONS || request.options.len() > MAX_OPTIONS {
        return Err(crate::Error::Validation(t!(
            "pollOptionCount",
            min = MIN_OPTIONS,
            max = MAX_OPTIONS
        )));
    }
    let mut options = Vec::with_capacity(request.options.len());
    for option in &request.options {
        let label = option.label.trim();
        if label.is_empty() || label.chars().count() > MAX_OPTION_CHARS {
            return Err(crate::Error::Validation(t!(
                "pollOptionLength",
                max = MAX_OPTION_CHARS
            )));
        }
        if let Some(emoji) = &option.emoji {
            validate_emoji(emoji)?;
        }
        options.push(PollOptionRecord {
            label: label.to_string(),
            emoji: option.emoji.clone(),
        });
    }
    if request.duration_seconds < MIN_DURATION_SECONDS
        || request.duration_seconds > MAX_DURATION_SECONDS
    {
        return Err(crate::Error::Validation(t!(
            "pollDurationRange",
            min = MIN_DURATION_SECONDS,
            max = MAX_DURATION_SECONDS
        )));
    }
    Ok((question.to_string(), options))
}

/// Opens a poll in `channel` together with the message that shows it. Returns the poll and
/// that message, both as the wire records the events carried.
pub async fn create_poll(
    state: &GlobalServerContext,
    creator: UserId,
    channel: ChannelId,
    request: PollCreateRequest,
    waited: Option<HeldMessageId>,
) -> crate::Result<CreatedPoll> {
    let (question, options) = validate(&request)?;
    let mut conn = state.connection_pool.get().await?;
    // A poll is posted as a message, so it takes what posting one does: a channel that holds
    // messages (not a plugin's), and sending there.
    let (_, access) = crate::message::may_post(state, conn.as_mut(), creator, channel).await?;
    access.require(Permissions::CREATE_POLLS)?;
    // It spends its channel's mana as a message does (`app::mana`), and waits its turn in a
    // busy channel; one that waited has been paid for, and counts its duration from now.
    if waited.is_none() {
        let cost = crate::mana::glyphs(&shown_text(&question, &options));
        if crate::mana::decide_for(state, conn.as_mut(), creator, channel, cost).await?
            == crate::mana::Decision::Wait
        {
            drop(conn);
            let held = crate::mana::queue::wait(
                state,
                crate::mana::queue::Waiting {
                    author: creator,
                    channel,
                    kind: crate::message::held::HeldKind::Poll,
                    content: question.clone(),
                    attachments: Vec::new(),
                    echo_to_parent: false,
                    reply: None,
                    target: None,
                    payload: Some(serde_json::to_value(&request)?),
                    cost,
                },
            )
            .await?;
            return Ok(CreatedPoll::Waiting(Box::new(held)));
        }
    }
    // Plugins decide its question and answers as they decide a message, once the creator is
    // known to be allowed to post it, with the connection back in the pool while they run.
    let running =
        intercept::wanted(state, conn.as_mut(), InterceptHook::MessageCreate, channel).await?;
    if !running.is_empty() {
        drop(conn);
        intercept::decide_unchanged(
            state,
            InterceptHook::MessageCreate,
            running,
            intercept::Draft {
                author: creator,
                access: &access,
                content: shown_text(&question, &options),
                attachments: &[],
                retouched: None,
                editing: None,
                unmade_thread_of: None,
            },
        )
        .await?;
        conn = state.connection_pool.get().await?;
    }
    conn.transaction(|conn| {
        async move {
            // The poll and its message are made here, once nothing is left to wait for but
            // the writes: a message's id is its place among the channel's and in every
            // reader's position, so one made before the mana, the plugins, and the wait for
            // this connection would be posted behind messages already read. Its duration,
            // its closing job, and its thread's last reply count from the same moment.
            let now = Utc::now();
            let row = Poll {
                id: PollId::new(),
                channel,
                created_by: creator,
                question,
                multiple_choice: request.multiple_choice,
                anonymous: request.anonymous,
                allow_write_ins: request.allow_write_ins,
                created_at: now,
                closes_at: now + chrono::Duration::seconds(i64::from(request.duration_seconds)),
                closed_at: None,
            };
            let message_row = poll_message(&row, MessageKind::Poll, now);
            if let Some(waited) = waited {
                crate::message::held::take_waited(conn.as_mut(), waited).await?;
                crate::message::held::announce_edited(
                    state,
                    conn.as_mut(),
                    creator,
                    waited,
                    channel,
                    message_row.id,
                )
                .await?;
            }
            crate::message::hold_channel(conn.as_mut(), channel).await?;
            diesel::insert_into(poll::table)
                .values(&row)
                .execute(conn.as_mut())
                .await?;
            let option_rows: Vec<PollOption> = options
                .iter()
                .enumerate()
                .map(|(index, option)| PollOption {
                    poll: row.id,
                    index: index as i32,
                    label: option.label.clone(),
                    emoji: option.emoji.clone(),
                    write_in: false,
                    written_by: None,
                    removed_at: None,
                })
                .collect();
            diesel::insert_into(poll_option::table)
                .values(&option_rows)
                .execute(conn.as_mut())
                .await?;
            diesel::insert_into(message::table)
                .values(&message_row)
                .execute(conn.as_mut())
                .await?;
            let results = empty_results(&row, options.len());
            let choices = Choices {
                options,
                write_ins: Vec::new(),
            };
            let poll_record = to_record(&row, message_row.id, choices, results);
            let message_record = message_record(&message_row);
            // The poll goes out first so a client holds it by the time its message arrives.
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Channel(*message_row.channel.id()),
                &ServerEvent::Poll(PollEvent::Create(poll_record.clone())),
            )
            .await?;
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Channel(*message_row.channel.id()),
                &ServerEvent::Message(MessageEvent::Create(message_record.clone())),
            )
            .await?;
            crate::read_state::advance(state, conn.as_mut(), creator, channel, message_row.id)
                .await?;
            if crate::thread::record_if_reply(state, conn.as_mut(), channel, now).await? {
                crate::thread_follow::took_part(state, conn.as_mut(), &[creator], channel).await?;
            }
            // Closed at its deadline by a job saved with it, which an earlier close leaves
            // nothing to do.
            crate::jobs::enqueue(
                conn.as_mut(),
                crate::jobs::NewJob::new(
                    crate::jobs::JobKind::ClosePoll,
                    crate::jobs::JobClass::Interactive,
                    &ToClose { poll: row.id },
                )?
                .keyed(row.id.0.to_string())
                .not_before(row.closes_at),
            )
            .await?;
            Ok(CreatedPoll::Posted(Box::new((poll_record, message_record))))
        }
        .scope_boxed()
    })
    .await
}

/// What became of a poll asked for: posted, with its message, or waiting for its channel's mana.
pub enum CreatedPoll {
    Posted(Box<(message_enum::Poll, message_enum::Message)>),
    Waiting(Box<crate::message::held::HeldMessage>),
}

/// A poll's text as plugins decide it: its question, then each answer on a line of its own.
fn shown_text(question: &str, options: &[PollOptionRecord]) -> String {
    let mut text = question.to_string();
    for option in options {
        text.push('\n');
        text.push_str(&option.label);
    }
    text
}

/// The message row of kind `kind` that refers to `poll`, authored by the poll's creator.
fn poll_message(poll: &Poll, kind: MessageKind, timestamp: DateTime<Utc>) -> Message {
    Message {
        id: MessageId::new(),
        channel: MaybeLoaded::from_id(poll.channel),
        content: String::new(),
        search_text: None,
        author: MaybeLoaded::from_id(poll.created_by),
        timestamp,
        deleted_at: None,
        edited_at: None,
        kind,
        poll: Some(poll.id),
        thread: None,
        echo_of: None,
        mentions: crate::mention::Mentions::default(),
        call_seconds: None,
        command_bot: None,
        linked_messages: Default::default(),
        warning: None,
        altered_by: Vec::new(),
        card: None,
        echo: None,
        reply_to: None,
        tags_replied: false,
        growth: None,
    }
}

fn message_record(row: &Message) -> message_enum::Message {
    crate::message::record(row, Vec::new(), Vec::new())
}

fn empty_results(poll: &Poll, option_count: usize) -> Vec<PollOptionResult> {
    (0..option_count)
        .map(|_| PollOptionResult {
            count: 0,
            voters: (!poll.anonymous).then(Vec::new),
        })
        .collect()
}

/// A poll's answers: the creator's, then the written-in ones, `None` where one was removed.
#[derive(Debug, Default)]
struct Choices {
    options: Vec<PollOptionRecord>,
    write_ins: Vec<Option<PollWriteIn>>,
}

impl Choices {
    /// How many indices the answers take, removed write-ins included.
    fn len(&self) -> usize {
        self.options.len() + self.write_ins.len()
    }
}

fn to_record(
    row: &Poll,
    message_id: MessageId,
    choices: Choices,
    results: Vec<PollOptionResult>,
) -> message_enum::Poll {
    message_enum::Poll {
        id: row.id,
        channel_id: row.channel,
        message_id,
        created_by: row.created_by,
        created_at: row.created_at,
        closes_at: row.closes_at,
        closed_at: row.closed_at,
        results,
        question: row.question.clone(),
        options: choices.options,
        multiple_choice: row.multiple_choice,
        allow_write_ins: row.allow_write_ins,
        write_ins: choices.write_ins,
        anonymous: row.anonymous,
    }
}

/// The answers of each poll in `polls`, in index order. Who wrote an answer in is left out of
/// an anonymous poll's.
async fn load_options(
    conn: &mut AsyncPgConnection,
    polls: &[Poll],
) -> crate::Result<HashMap<PollId, Choices>> {
    let ids: Vec<PollId> = polls.iter().map(|poll| poll.id).collect();
    let anonymous: HashMap<PollId, bool> = polls.iter().map(|p| (p.id, p.anonymous)).collect();
    let rows: Vec<PollOption> = poll_option::table
        .select(PollOption::as_select())
        .filter(poll_option::poll.eq_any(&ids))
        .order((poll_option::poll, poll_option::index))
        .load(conn)
        .await?;
    let mut choices: HashMap<PollId, Choices> = HashMap::new();
    for row in rows {
        let entry = choices.entry(row.poll).or_default();
        if !row.write_in {
            entry.options.push(PollOptionRecord {
                label: row.label,
                emoji: row.emoji,
            });
        } else if row.removed_at.is_some() {
            entry.write_ins.push(None);
        } else {
            let hidden = anonymous.get(&row.poll).copied().unwrap_or(true);
            entry.write_ins.push(Some(PollWriteIn {
                label: row.label,
                written_by: if hidden { None } else { row.written_by },
            }));
        }
    }
    Ok(choices)
}

/// How many of an option's voters its tally names: the first to vote for it. The rest are
/// read a page at a time ([`read_voters`]).
pub const SHOWN_VOTERS: i64 = 5;

#[derive(diesel::QueryableByName)]
struct OptionTally {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    poll: PollId,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    option_index: i32,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
    #[diesel(sql_type = diesel::sql_types::Array<diesel::sql_types::Uuid>)]
    first: Vec<UserId>,
}

/// The tally of every poll in `polls`: one entry per option, with its first [`SHOWN_VOTERS`]
/// voters named for polls that are not anonymous. Counted from the votes as they stand on
/// `conn`, in SQL: the count over the votes' key, and the first voters through
/// `poll_vote_by_option`, however many have voted.
async fn load_results(
    conn: &mut AsyncPgConnection,
    polls: &[(&Poll, usize)],
) -> crate::Result<HashMap<PollId, Vec<PollOptionResult>>> {
    let ids: Vec<uuid::Uuid> = polls.iter().map(|(poll, _)| poll.id.0).collect();
    let tallies: Vec<OptionTally> = diesel::sql_query(
        r#"
        SELECT o.poll, o.option_index, o.count, COALESCE(f.first, '{}') AS first
        FROM (
            SELECT poll, option_index, count(*) AS count FROM poll_vote
            WHERE poll = ANY($1)
            GROUP BY poll, option_index
        ) o
        CROSS JOIN LATERAL (
            SELECT array_agg(v."user" ORDER BY v."timestamp", v."user") AS first
            FROM (
                SELECT "user", "timestamp" FROM poll_vote
                WHERE poll = o.poll AND option_index = o.option_index
                ORDER BY "timestamp", "user"
                LIMIT $2
            ) v
        ) f
        "#,
    )
    .bind::<diesel::sql_types::Array<diesel::sql_types::Uuid>, _>(&ids)
    .bind::<diesel::sql_types::BigInt, _>(SHOWN_VOTERS)
    .load(conn)
    .await?;
    let mut results: HashMap<PollId, Vec<PollOptionResult>> = polls
        .iter()
        .map(|(poll, option_count)| (poll.id, empty_results(poll, *option_count)))
        .collect();
    for tally in tallies {
        let Some(result) = results.get_mut(&tally.poll).and_then(|results| {
            usize::try_from(tally.option_index)
                .ok()
                .and_then(|i| results.get_mut(i))
        }) else {
            continue;
        };
        result.count = u32::try_from(tally.count).unwrap_or(u32::MAX);
        if let Some(voters) = &mut result.voters {
            *voters = tally.first;
        }
    }
    Ok(results)
}

/// The wire records of the polls in `ids`, in no particular order; ids with no poll are
/// skipped.
async fn load_polls(
    conn: &mut AsyncPgConnection,
    ids: &[PollId],
) -> crate::Result<Vec<message_enum::Poll>> {
    let rows: Vec<Poll> = poll::table
        .select(Poll::as_select())
        .filter(poll::id.eq_any(ids))
        .load(conn)
        .await?;
    load_records(conn, rows).await
}

async fn load_records(
    conn: &mut AsyncPgConnection,
    rows: Vec<Poll>,
) -> crate::Result<Vec<message_enum::Poll>> {
    let ids: Vec<PollId> = rows.iter().map(|row| row.id).collect();
    let mut options = load_options(conn, &rows).await?;
    let counts: Vec<(&Poll, usize)> = rows
        .iter()
        .map(|row| (row, options.get(&row.id).map_or(0, Choices::len)))
        .collect();
    let mut results = load_results(conn, &counts).await?;
    let shown_by: HashMap<PollId, MessageId> = message::table
        .select((message::poll.assume_not_null(), message::id))
        .filter(
            message::poll
                .eq_any(&ids)
                .and(message::kind.eq(MessageKind::Poll)),
        )
        .load::<(PollId, MessageId)>(conn)
        .await?
        .into_iter()
        .collect();
    Ok(rows
        .iter()
        .filter_map(|row| {
            let message_id = shown_by.get(&row.id)?;
            Some(to_record(
                row,
                *message_id,
                options.remove(&row.id).unwrap_or_default(),
                results.remove(&row.id).unwrap_or_default(),
            ))
        })
        .collect())
}

pub async fn read_poll(
    state: &GlobalServerContext,
    caller: UserId,
    id: PollId,
) -> crate::Result<message_enum::Poll> {
    let mut conn = state.connection_pool.get().await?;
    let channel: ChannelId = poll::table
        .select(poll::channel)
        .filter(poll::id.eq(id))
        .first(conn.as_mut())
        .await?;
    channel_access_reading(
        state,
        conn.as_mut(),
        caller,
        channel,
        Some(id.0.to_string()),
    )
    .await?;
    load_polls(conn.as_mut(), &[id])
        .await?
        .into_iter()
        .next()
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))
}

/// The most voters one page of [`read_voters`] returns.
pub const MAX_VOTERS_PAGE: u32 = 100;

#[derive(diesel::QueryableByName)]
struct VoterRow {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    user: UserId,
    #[diesel(sql_type = diesel::sql_types::Timestamptz)]
    timestamp: DateTime<Utc>,
}

/// Where a vote stands among an answer's, the columns they are ordered by: when it was cast,
/// in microseconds since the epoch as PostgreSQL keeps it, and who cast it. The voter list's
/// cursor.
#[derive(serde::Serialize, serde::Deserialize)]
struct VotePosition(i64, UserId);

/// Who voted for `option` of poll `id` and still has an account, earliest first: at most
/// `limit` of them (up to [`MAX_VOTERS_PAGE`]), after the place `cursor` holds when given,
/// which is the `next_cursor` of the page before. Not found for a poll `caller` may not see;
/// refused for an anonymous one, whose voters no one learns.
pub async fn read_voters(
    state: &GlobalServerContext,
    caller: UserId,
    id: PollId,
    option: u32,
    cursor: Option<&str>,
    limit: u32,
) -> crate::Result<Paged<UserId>> {
    let after = cursor.map(vote_position).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    let (channel, anonymous): (ChannelId, bool) = poll::table
        .select((poll::channel, poll::anonymous))
        .filter(poll::id.eq(id))
        .first(conn.as_mut())
        .await?;
    channel_access_reading(
        state,
        conn.as_mut(),
        caller,
        channel,
        Some(id.0.to_string()),
    )
    .await?;
    if anonymous {
        return Err(crate::Error::Validation(t!("pollVotersAnonymous")));
    }
    let option =
        i32::try_from(option).map_err(|_| crate::Error::Validation(t!("pollOptionOutOfRange")))?;
    voters_page(conn.as_mut(), id, option, after, limit).await
}

/// The place a voter list's cursor holds.
fn vote_position(cursor: &str) -> crate::Result<(DateTime<Utc>, UserId)> {
    let VotePosition(micros, user) = crate::cursor::decode(List::Voters, cursor)?;
    let cast = DateTime::from_timestamp_micros(micros)
        .ok_or_else(|| crate::Error::Validation(t!("cursorInvalid")))?;
    Ok((cast, user))
}

/// One page of an answer's voters and the cursor of the next, by `(timestamp, user)`, the
/// order `poll_vote_by_option` keeps an answer's votes in, after `after`. The place is compared
/// as a row value against the cursor's own, so the page starts where the index says whether or
/// not that vote still stands. Votes of deleted accounts, which stay in the tally, are passed
/// over before the limit.
async fn voters_page(
    conn: &mut AsyncPgConnection,
    poll: PollId,
    option: i32,
    after: Option<(DateTime<Utc>, UserId)>,
    limit: u32,
) -> crate::Result<Paged<UserId>> {
    use diesel::sql_types::{BigInt, Integer, Timestamptz, Uuid};
    let limit = limit.clamp(1, MAX_VOTERS_PAGE);
    // The comparison is in the statement only when there is a cursor: behind
    // `$4 IS NULL OR …` a plan made for any parameters could not start the index scan at it.
    let after_clause = if after.is_some() {
        r#"AND (v."timestamp", v."user") > ($4, $5)"#
    } else {
        ""
    };
    let query = diesel::sql_query(format!(
        r#"
        SELECT v."user", v."timestamp" FROM poll_vote v
        JOIN "user" u ON u.id = v."user" AND u.deleted_at IS NULL
        WHERE v.poll = $1 AND v.option_index = $2
          {after_clause}
        ORDER BY v."timestamp", v."user"
        LIMIT $3
        "#
    ))
    .into_boxed::<diesel::pg::Pg>()
    .bind::<Uuid, _>(poll.0)
    .bind::<Integer, _>(option)
    // One past the page, which says whether another follows.
    .bind::<BigInt, _>(i64::from(limit) + 1);
    let query = match after {
        Some((cast, user)) => query.bind::<Timestamptz, _>(cast).bind::<Uuid, _>(user.0),
        None => query,
    };
    let rows: Vec<VoterRow> = query.load(conn).await?;
    let page = crate::cursor::cut(List::Voters, rows, limit as usize, |last| {
        VotePosition(last.timestamp.timestamp_micros(), last.user)
    });
    Ok(Paged {
        items: page.items.into_iter().map(|row| row.user).collect(),
        next_cursor: page.next_cursor,
    })
}

/// Batched read for sideloading; see [`load_polls`].
pub async fn read_polls(
    state: &GlobalServerContext,
    ids: &[PollId],
) -> crate::Result<Vec<message_enum::Poll>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    load_polls(conn.as_mut(), ids).await
}

/// `user`'s own votes on the polls in `ids`.
pub async fn read_votes(
    state: &GlobalServerContext,
    user: UserId,
    ids: &[PollId],
) -> crate::Result<Vec<PollVoteRecord>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let rows: Vec<PollVote> = poll_vote::table
        .select(PollVote::as_select())
        .filter(poll_vote::poll.eq_any(ids).and(poll_vote::user.eq(user)))
        .load(conn.as_mut())
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(PollVoteRecord {
                poll: row.poll,
                option: u32::try_from(row.option_index).ok()?,
            })
        })
        .collect())
}

/// Locks `id`'s row for the rest of the transaction and returns it, or `NotFound`. The lock
/// serialises every vote change and the closer on the same poll, which is what keeps the
/// tallies in successive `Update` events consistent with each other.
async fn lock_poll(conn: &mut AsyncPgConnection, id: PollId) -> crate::Result<Poll> {
    poll::table
        .select(Poll::as_select())
        .filter(poll::id.eq(id))
        .for_update()
        .first(conn)
        .await
        .map_err(crate::Error::from)
}

fn ensure_open(poll: &Poll, now: DateTime<Utc>) -> crate::Result<()> {
    if poll.closed_at.is_some() || poll.closes_at <= now {
        return Err(crate::Error::PollClosed);
    }
    Ok(())
}

/// Whether an update to a poll changes its written-in answers, which then go out with the tally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteIns {
    Unchanged,
    Changed,
}

/// Publishes the poll's current tally, and its written-in answers when they changed, and returns
/// its record.
async fn publish_results(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    row: Poll,
    write_ins: WriteIns,
) -> crate::Result<message_enum::Poll> {
    let record = load_records(conn, vec![row])
        .await?
        .into_iter()
        .next()
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    publish_event(
        state,
        conn,
        EventScope::Message(record.message_id),
        &ServerEvent::Poll(PollEvent::Update {
            id: record.id,
            closed_at: record.closed_at.map(Some),
            results: Some(record.results.clone()),
            write_ins: (write_ins == WriteIns::Changed).then(|| record.write_ins.clone()),
        }),
    )
    .await?;
    Ok(record)
}

/// Tells `user`'s own devices which of the poll's answers are theirs now, in the transaction
/// that changed them: the options they have voted for and the written-in answers of theirs
/// that stand, as the rows hold them. Everyone else learns only the tally, from the poll's
/// `update`.
async fn publish_own(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    poll_id: PollId,
    user: UserId,
) -> crate::Result<()> {
    let options: Vec<i32> = poll_vote::table
        .select(poll_vote::option_index)
        .filter(poll_vote::poll.eq(poll_id).and(poll_vote::user.eq(user)))
        .order(poll_vote::option_index)
        .load(conn)
        .await?;
    let write_ins: Vec<i32> = poll_option::table
        .select(poll_option::index)
        .filter(
            poll_option::poll
                .eq(poll_id)
                .and(poll_option::write_in)
                .and(poll_option::written_by.eq(user))
                .and(poll_option::removed_at.is_null()),
        )
        .order(poll_option::index)
        .load(conn)
        .await?;
    let indexes = |rows: Vec<i32>| {
        rows.into_iter()
            .filter_map(|i| u32::try_from(i).ok())
            .collect()
    };
    publish_event(
        state,
        conn,
        EventScope::User(user),
        &ServerEvent::PollVotesChanged {
            poll: poll_id,
            options: indexes(options),
            write_ins: indexes(write_ins),
        },
    )
    .await
}

/// Records `user`'s vote for `option`. On a single-choice poll any other vote of theirs is
/// withdrawn first. Returns whether the vote is new, and the poll with its updated tally.
pub async fn add_vote(
    state: &GlobalServerContext,
    user: UserId,
    id: PollId,
    option: u32,
) -> crate::Result<(bool, message_enum::Poll)> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let now = Utc::now();
            let row = lock_poll(conn.as_mut(), id).await?;
            channel_access(state, conn.as_mut(), user, row.channel)
                .await?
                .ensure_unblocked()?;
            ensure_open(&row, now)?;
            let Ok(option_index) = i32::try_from(option) else {
                return Err(crate::Error::Validation(t!("pollOptionOutOfRange")));
            };
            // A removed write-in keeps its index but takes no votes.
            let standing: i64 = poll_option::table
                .filter(
                    poll_option::poll
                        .eq(id)
                        .and(poll_option::index.eq(option_index))
                        .and(poll_option::removed_at.is_null()),
                )
                .count()
                .get_result(conn.as_mut())
                .await?;
            if standing == 0 {
                return Err(crate::Error::Validation(t!("pollOptionOutOfRange")));
            }
            let inserted = cast_vote(conn.as_mut(), &row, user, option_index, now).await?;
            let record = publish_results(state, conn.as_mut(), row, WriteIns::Unchanged).await?;
            publish_own(state, conn.as_mut(), id, user).await?;
            Ok((inserted, record))
        }
        .scope_boxed()
    })
    .await
}

/// Records `user`'s vote for `option_index`, first withdrawing their others on a
/// single-choice poll. Says whether the vote is new.
async fn cast_vote(
    conn: &mut AsyncPgConnection,
    row: &Poll,
    user: UserId,
    option_index: i32,
    now: DateTime<Utc>,
) -> crate::Result<bool> {
    if !row.multiple_choice {
        diesel::delete(poll_vote::table)
            .filter(
                poll_vote::poll
                    .eq(row.id)
                    .and(poll_vote::user.eq(user))
                    .and(poll_vote::option_index.ne(option_index)),
            )
            .execute(conn)
            .await?;
    }
    let inserted = diesel::insert_into(poll_vote::table)
        .values(&PollVote {
            poll: row.id,
            option_index,
            user,
            timestamp: now,
        })
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(inserted > 0)
}

/// An answer's text as compared for sameness: case and runs of whitespace do not count.
fn comparable(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// What adding a written-in answer came to.
#[derive(Debug)]
pub enum WriteInOutcome {
    /// A new answer, at this index, with the writer's vote.
    Added(u32),
    /// The poll already had this answer, at this index, and the writer's vote went to it.
    Existing(u32),
}

/// Adds `label` to the poll as `user`'s own answer and votes for it for them, or, when the poll
/// already has the same answer, votes for that one. Refused when the poll does not allow
/// write-ins, is closed, already holds as many as it may, or `user` already has a standing
/// write-in on it.
pub async fn write_in(
    state: &GlobalServerContext,
    user: UserId,
    id: PollId,
    label: &str,
) -> crate::Result<(WriteInOutcome, message_enum::Poll)> {
    let label = label.trim().to_string();
    if label.is_empty() || label.chars().count() > MAX_OPTION_CHARS {
        return Err(crate::Error::Validation(t!(
            "pollOptionLength",
            max = MAX_OPTION_CHARS
        )));
    }
    let mut conn = state.connection_pool.get().await?;
    // Plugins decide the answer as they decide a message, once the writer is known to be allowed
    // to add it, with the connection back in the pool while they run.
    let row: Poll = poll::table
        .select(Poll::as_select())
        .filter(poll::id.eq(id))
        .first(conn.as_mut())
        .await?;
    let access = may_write_in(state, conn.as_mut(), user, &row, Utc::now()).await?;
    let running = intercept::wanted(
        state,
        conn.as_mut(),
        InterceptHook::MessageCreate,
        row.channel,
    )
    .await?;
    if !running.is_empty() {
        drop(conn);
        intercept::decide_unchanged(
            state,
            InterceptHook::MessageCreate,
            running,
            intercept::Draft {
                author: user,
                access: &access,
                content: label.clone(),
                attachments: &[],
                retouched: None,
                editing: None,
                unmade_thread_of: None,
            },
        )
        .await?;
        conn = state.connection_pool.get().await?;
    }
    conn.transaction(|conn| {
        async move {
            let now = Utc::now();
            let row = lock_poll(conn.as_mut(), id).await?;
            may_write_in(state, conn.as_mut(), user, &row, now).await?;
            let options: Vec<PollOption> = poll_option::table
                .select(PollOption::as_select())
                .filter(poll_option::poll.eq(id))
                .order(poll_option::index)
                .load(conn.as_mut())
                .await?;
            let wanted = comparable(&label);
            let same = options
                .iter()
                .find(|o| o.removed_at.is_none() && comparable(&o.label) == wanted);
            if let Some(existing) = same {
                cast_vote(conn.as_mut(), &row, user, existing.index, now).await?;
                let record =
                    publish_results(state, conn.as_mut(), row, WriteIns::Unchanged).await?;
                publish_own(state, conn.as_mut(), id, user).await?;
                return Ok((WriteInOutcome::Existing(existing.index as u32), record));
            }
            let written = options.iter().filter(|o| o.write_in);
            if written
                .clone()
                .any(|o| o.removed_at.is_none() && o.written_by == Some(user))
            {
                return Err(crate::Error::Conflict(t!("pollWriteInOnePerPerson")));
            }
            if written.count() >= MAX_WRITE_INS {
                return Err(crate::Error::Validation(t!(
                    "pollWriteInsFull",
                    max = MAX_WRITE_INS
                )));
            }
            let index = options.last().map_or(0, |o| o.index + 1);
            diesel::insert_into(poll_option::table)
                .values(&PollOption {
                    poll: id,
                    index,
                    label: label.clone(),
                    emoji: None,
                    write_in: true,
                    written_by: Some(user),
                    removed_at: None,
                })
                .execute(conn.as_mut())
                .await?;
            cast_vote(conn.as_mut(), &row, user, index, now).await?;
            let record = publish_results(state, conn.as_mut(), row, WriteIns::Changed).await?;
            publish_own(state, conn.as_mut(), id, user).await?;
            Ok((WriteInOutcome::Added(index as u32), record))
        }
        .scope_boxed()
    })
    .await
}

/// Checks that `user` may write an answer in on `row` at `now`: that they may view its channel
/// and post there, as an answer is shown to everyone who reads the poll, that no block stands
/// in the way, and that the poll is open and takes write-ins.
async fn may_write_in(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
    row: &Poll,
    now: DateTime<Utc>,
) -> crate::Result<ChannelAccess> {
    let access = channel_access(state, conn, user, row.channel).await?;
    access.ensure_unblocked()?;
    access.require(access.send_permission())?;
    ensure_open(row, now)?;
    if !row.allow_write_ins {
        return Err(crate::Error::Validation(t!("pollWriteInsOff")));
    }
    Ok(access)
}

/// Removes the written-in answer at `option` and every vote for it, keeping its index. Only
/// written-in answers can be removed, and only while the poll is open.
pub async fn remove_write_in(
    state: &GlobalServerContext,
    user: UserId,
    id: PollId,
    option: u32,
) -> crate::Result<()> {
    let Ok(option_index) = i32::try_from(option) else {
        return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
    };
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let now = Utc::now();
            let row = lock_poll(conn.as_mut(), id).await?;
            let access = channel_access_moderating(state, conn.as_mut(), user, row.channel).await?;
            ensure_open(&row, now)?;
            let writer: Option<Option<UserId>> = poll_option::table
                .select(poll_option::written_by)
                .filter(
                    poll_option::poll
                        .eq(id)
                        .and(poll_option::index.eq(option_index)),
                )
                .first(conn.as_mut())
                .await
                .map(Some)
                .or_else(|e| match e {
                    diesel::result::Error::NotFound => Ok(None),
                    e => Err(e),
                })?;
            // Its writer and the poll's creator may take a write-in down, and so may anyone
            // who may manage messages here.
            if writer.flatten() != Some(user) && row.created_by != user {
                if !access.community_has(Permissions::MANAGE_MESSAGES) {
                    return Err(missing(Permissions::MANAGE_MESSAGES));
                }
                if access.moderating(Permissions::MANAGE_MESSAGES) {
                    crate::message::note_moderation(
                        conn.as_mut(),
                        user,
                        &access,
                        crate::moderation_log::ModerationAction::RemoveWriteIn,
                        Some(format!("{}/{option}", id.0)),
                        writer.flatten(),
                    )
                    .await?;
                }
            }
            let removed = diesel::update(poll_option::table)
                .filter(
                    poll_option::poll
                        .eq(id)
                        .and(poll_option::index.eq(option_index))
                        .and(poll_option::write_in)
                        .and(poll_option::removed_at.is_null()),
                )
                .set(poll_option::removed_at.eq(now))
                .execute(conn.as_mut())
                .await?;
            if removed == 0 {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            diesel::delete(poll_vote::table)
                .filter(
                    poll_vote::poll
                        .eq(id)
                        .and(poll_vote::option_index.eq(option_index)),
                )
                .execute(conn.as_mut())
                .await?;
            publish_results(state, conn.as_mut(), row, WriteIns::Changed).await?;
            // The remover's and the writer's own answers changed; every other voter for it
            // learns from the tally, whose `writeIns` leaves `null` at its index.
            publish_own(state, conn.as_mut(), id, user).await?;
            if let Some(writer) = writer.flatten()
                && writer != user
            {
                publish_own(state, conn.as_mut(), id, writer).await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// `user`'s own standing write-ins on the polls in `ids`.
pub async fn read_own_write_ins(
    state: &GlobalServerContext,
    user: UserId,
    ids: &[PollId],
) -> crate::Result<Vec<OwnWriteIn>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let rows: Vec<(PollId, i32)> = poll_option::table
        .select((poll_option::poll, poll_option::index))
        .filter(
            poll_option::poll
                .eq_any(ids)
                .and(poll_option::write_in)
                .and(poll_option::written_by.eq(user))
                .and(poll_option::removed_at.is_null()),
        )
        .load(conn.as_mut())
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(poll, index)| {
            Some(OwnWriteIn {
                poll,
                option: u32::try_from(index).ok()?,
            })
        })
        .collect())
}

/// Withdraws `user`'s vote for `option`, if they had one, on the terms voting takes: a poll in a
/// channel they may not view is not found, and one in a blocked DM refused.
pub async fn remove_vote(
    state: &GlobalServerContext,
    user: UserId,
    id: PollId,
    option: u32,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let row = lock_poll(conn.as_mut(), id).await?;
            channel_access(state, conn.as_mut(), user, row.channel)
                .await?
                .ensure_unblocked()?;
            ensure_open(&row, Utc::now())?;
            let Ok(option_index) = i32::try_from(option) else {
                return Ok(());
            };
            let deleted = diesel::delete(poll_vote::table)
                .filter(
                    poll_vote::poll
                        .eq(id)
                        .and(poll_vote::user.eq(user))
                        .and(poll_vote::option_index.eq(option_index)),
                )
                .execute(conn.as_mut())
                .await?;
            if deleted > 0 {
                publish_results(state, conn.as_mut(), row, WriteIns::Unchanged).await?;
                publish_own(state, conn.as_mut(), id, user).await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// Removes a poll whose message is being deleted, on the caller's transaction. Its votes go
/// with it, and a closer that has not run yet will not announce it.
pub async fn delete_poll(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    id: PollId,
    channel: ChannelId,
) -> crate::Result<()> {
    let deleted = diesel::delete(poll::table)
        .filter(poll::id.eq(id))
        .execute(conn)
        .await?;
    if deleted > 0 {
        publish_event(
            state,
            conn,
            EventScope::Channel(channel),
            &ServerEvent::Poll(PollEvent::Delete { id }),
        )
        .await?;
    }
    Ok(())
}

/// What closing one poll at its deadline is given (`jobs::JobKind::ClosePoll`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToClose {
    pub poll: PollId,
}

/// Closes the poll a `ClosePoll` job names, at its deadline, under its row's lock: marks it
/// closed, publishes its final tally, and posts the `poll_closed` message. A poll already
/// closed, early by its creator or a moderator, or deleted, is left as it is.
pub async fn close_at_deadline(
    state: &GlobalServerContext,
    job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    let ToClose { poll: id } = job.payload()?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let Some(row) = poll::table
                .select(Poll::as_select())
                .filter(poll::id.eq(id))
                .for_update()
                .first::<Poll>(conn.as_mut())
                .await
                .optional()?
            else {
                return Ok(crate::jobs::Outcome::Done);
            };
            let now = Utc::now();
            if row.closed_at.is_some() {
                return Ok(crate::jobs::Outcome::Done);
            }
            if row.closes_at > now {
                return Ok(crate::jobs::Outcome::Later(
                    (row.closes_at - now).to_std().unwrap_or_default(),
                ));
            }
            close_one(state, conn.as_mut(), row, now).await?;
            Ok(crate::jobs::Outcome::Done)
        }
        .scope_boxed()
    })
    .await
}

/// Closes a poll inside the caller's transaction, which holds its row locked: marks it closed
/// at `now`, publishes its final tally, and posts the poll-closed message in its channel.
async fn close_one(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    mut row: Poll,
    now: DateTime<Utc>,
) -> crate::Result<()> {
    diesel::update(poll::table)
        .filter(poll::id.eq(row.id))
        .set(poll::closed_at.eq(now))
        .execute(conn)
        .await?;
    row.closed_at = Some(now);
    let announcement = poll_message(&row, MessageKind::PollClosed, now);
    diesel::insert_into(message::table)
        .values(&announcement)
        .execute(conn)
        .await?;
    publish_results(state, conn, row, WriteIns::Unchanged).await?;
    publish_event(
        state,
        conn,
        EventScope::Channel(*announcement.channel.id()),
        &ServerEvent::Message(MessageEvent::Create(message_record(&announcement))),
    )
    .await?;
    crate::thread::record_if_reply(
        state,
        conn,
        *announcement.channel.id(),
        announcement.timestamp,
    )
    .await?;
    Ok(())
}

/// Closes a poll before its deadline, as the deadline would: its creator may, and so may a
/// holder of Manage messages in its channel, whose use as a moderator is logged. A poll
/// already closed is left as it is.
pub async fn close_poll(
    state: &GlobalServerContext,
    caller: UserId,
    poll_id: PollId,
) -> crate::Result<message_enum::Poll> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let row: Poll = poll::table
                .select(Poll::as_select())
                .filter(poll::id.eq(poll_id))
                .for_update()
                .first(conn.as_mut())
                .await?;
            let access =
                channel_access_moderating(state, conn.as_mut(), caller, row.channel).await?;
            let closing = row.closed_at.is_none();
            if row.created_by != caller {
                if !access.community_has(Permissions::MANAGE_MESSAGES) {
                    return Err(missing(Permissions::MANAGE_MESSAGES));
                }
                if access.moderating(Permissions::MANAGE_MESSAGES) {
                    // A deployment moderator must outrank the creator either way, and the
                    // log is written only when this call is what closes the poll.
                    if closing {
                        crate::message::note_moderation(
                            conn.as_mut(),
                            caller,
                            &access,
                            crate::moderation_log::ModerationAction::ClosePoll,
                            Some(poll_id.0.to_string()),
                            Some(row.created_by),
                        )
                        .await?;
                    } else {
                        crate::deployment::require_outranks(conn.as_mut(), caller, row.created_by)
                            .await?;
                    }
                }
            }
            if closing {
                close_one(state, conn.as_mut(), row, Utc::now()).await?;
            }
            load_polls(conn.as_mut(), &[poll_id])
                .await?
                .into_iter()
                .next()
                .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(options: &[&str], duration_seconds: u32) -> PollCreateRequest {
        PollCreateRequest {
            question: " Lunch? ".to_string(),
            options: options
                .iter()
                .map(|s| PollOptionRecord {
                    label: s.to_string(),
                    emoji: None,
                })
                .collect(),
            multiple_choice: false,
            anonymous: false,
            allow_write_ins: false,
            duration_seconds,
        }
    }

    #[test]
    fn answers_compare_without_case_or_spacing() {
        assert_eq!(comparable("  Pad  Thai "), comparable("pad thai"));
        assert_eq!(comparable("PAD\tTHAI"), "pad thai");
        assert_ne!(comparable("Pad Thai"), comparable("Padthai"));
    }

    #[test]
    fn answers_count_removed_write_ins_among_their_indices() {
        let choices = Choices {
            options: vec![
                PollOptionRecord {
                    label: "Pizza".into(),
                    emoji: None,
                },
                PollOptionRecord {
                    label: "Sushi".into(),
                    emoji: None,
                },
            ],
            write_ins: vec![
                None,
                Some(PollWriteIn {
                    label: "Tacos".into(),
                    written_by: None,
                }),
            ],
        };
        // The tally has a place for the removed answer, so "Tacos" stays option 3.
        assert_eq!(choices.len(), 4);
    }

    #[test]
    fn validation_trims_and_bounds() {
        let (question, options) = validate(&request(&[" Pizza ", "Sushi"], 60)).unwrap();
        assert_eq!(question, "Lunch?");
        assert_eq!(
            options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
            ["Pizza", "Sushi"]
        );
        let mut with_emoji = request(&["Pizza", "Sushi"], 60);
        with_emoji.options[0].emoji = Some("🍕".to_string());
        assert_eq!(
            validate(&with_emoji).unwrap().1[0].emoji.as_deref(),
            Some("🍕")
        );
        with_emoji.options[0].emoji = Some("pizza".to_string());
        assert!(validate(&with_emoji).is_err());
        assert!(validate(&request(&["Pizza"], 60)).is_err());
        assert!(validate(&request(&["Pizza", "  "], 60)).is_err());
        assert!(validate(&request(&["Pizza", "Sushi"], 1)).is_err());
        assert!(validate(&request(&["Pizza", "Sushi"], MAX_DURATION_SECONDS + 1)).is_err());
        let too_many: Vec<&str> = std::iter::repeat_n("x", MAX_OPTIONS + 1).collect();
        assert!(validate(&request(&too_many, 60)).is_err());
    }

    #[test]
    fn open_only_before_the_deadline() {
        let now = Utc::now();
        let poll = Poll {
            id: PollId::new(),
            channel: ChannelId::new(),
            created_by: UserId::new(),
            question: "q".to_string(),
            multiple_choice: false,
            anonymous: true,
            allow_write_ins: false,
            created_at: now,
            closes_at: now + chrono::Duration::seconds(30),
            closed_at: None,
        };
        assert!(ensure_open(&poll, now).is_ok());
        assert!(matches!(
            ensure_open(&poll, poll.closes_at),
            Err(crate::Error::PollClosed)
        ));
        let closed = Poll {
            closed_at: Some(now),
            ..poll
        };
        assert!(matches!(
            ensure_open(&closed, now),
            Err(crate::Error::PollClosed)
        ));
        assert!(empty_results(&closed, 2).iter().all(|r| r.voters.is_none()));
    }
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use diesel_async::SimpleAsyncConnection;

    const POLL: &str = "707e0000-0000-4000-8000-000000000001";
    const CHANNEL: &str = "707e0000-0000-4000-8000-000000000002";

    fn voter(n: u8) -> UserId {
        UserId(
            format!("707e0000-0000-4000-8000-0000000001{n:02x}")
                .parse()
                .unwrap(),
        )
    }

    /// A connection to the database `DATABASE_URL` names, inside a transaction that is never
    /// committed, with a poll whose first answer `voters` people chose, the n-th a second
    /// after the one before, but for the third and fourth, who voted at the same instant;
    /// `None` without one, when the test checks nothing.
    async fn poll_with(voters: u8) -> Option<AsyncPgConnection> {
        let url = crate::database::test_database_url()?;
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let author = voter(0).0;
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{author}', '{author}', '', now(), now());
             INSERT INTO channel (id, name, ty, sort_index) VALUES ('{CHANNEL}', '', 'dm', 0);
             INSERT INTO poll (id, channel, created_by, question, multiple_choice, anonymous,
                               created_at, closes_at)
                 VALUES ('{POLL}', '{CHANNEL}', '{author}', 'q', false, false, now(),
                         now() + interval '1 day');
             INSERT INTO poll_option (poll, index, label) VALUES ('{POLL}', 0, 'a'), ('{POLL}', 1, 'b');"#,
        ))
        .await
        .unwrap();
        for n in 1..=voters {
            let user = voter(n).0;
            let second = if n == 4 { 3 } else { n };
            conn.batch_execute(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                     VALUES ('{user}', '{user}', '', now(), now());
                 INSERT INTO poll_vote (poll, option_index, "user", "timestamp")
                     VALUES ('{POLL}', 0, '{user}',
                             '2026-01-01T00:00:00.123456Z'::timestamptz + interval '{second} seconds');"#,
            ))
            .await
            .unwrap();
        }
        Some(conn)
    }

    /// Which voters one page holds, by their numbers, and the next page's cursor.
    async fn page(
        conn: &mut AsyncPgConnection,
        cursor: Option<&str>,
        limit: u32,
    ) -> (Vec<u8>, Option<String>) {
        let page = voters_page(
            conn,
            PollId(POLL.parse().unwrap()),
            0,
            cursor.map(|c| vote_position(c).unwrap()),
            limit,
        )
        .await
        .unwrap();
        let voters = page
            .items
            .into_iter()
            .map(|user| (1..=u8::MAX).find(|n| voter(*n) == user).unwrap())
            .collect();
        (voters, page.next_cursor)
    }

    /// The voter list's cursor is a place, not a vote: the pages go on after a voter who
    /// withdrew, through votes cast at one instant, past the votes of deleted accounts, and the
    /// last page says it is the last however many it holds.
    #[tokio::test]
    async fn the_voters_page_past_a_vote_that_is_gone() {
        let Some(mut conn) = poll_with(7).await else {
            return;
        };
        let (voters, cursor) = page(&mut conn, None, 3).await;
        assert_eq!(voters, [1, 2, 3]);
        // The third, whom the cursor was made from, withdraws; the fourth voted at the same
        // instant and is still next. The fifth's account is deleted.
        conn.batch_execute(&format!(
            r#"DELETE FROM poll_vote WHERE "user" = '{}';
               UPDATE "user" SET deleted_at = now() WHERE id = '{}';"#,
            voter(3).0,
            voter(5).0
        ))
        .await
        .unwrap();
        let (voters, cursor) = page(&mut conn, cursor.as_deref(), 2).await;
        assert_eq!(voters, [4, 6]);
        assert!(cursor.is_some());
        // The sixth changes their answer, which takes their vote from this one.
        conn.batch_execute(&format!(
            r#"UPDATE poll_vote SET option_index = 1 WHERE "user" = '{}'"#,
            voter(6).0
        ))
        .await
        .unwrap();
        let (voters, cursor) = page(&mut conn, cursor.as_deref(), 1).await;
        assert_eq!(voters, [7]);
        assert_eq!(cursor, None);
        // A page that ends on the last vote has none after it, though it is full.
        let (voters, cursor) = page(&mut conn, None, 4).await;
        assert_eq!(voters, [1, 2, 4, 7]);
        assert_eq!(cursor, None);
    }

    #[test]
    fn a_cursor_of_no_voter_list_is_refused() {
        let refused =
            |cursor: &str| matches!(vote_position(cursor), Err(crate::Error::Validation(_)));
        assert!(refused("garbage"));
        assert!(refused(&voter(1).0.to_string()));
        // A place of another shape, a time no clock tells, and a reactor list's cursor, whose
        // place has a voter's shape.
        assert!(refused(&crate::cursor::encode(
            List::Voters,
            &("ada", voter(1))
        )));
        assert!(refused(&crate::cursor::encode(
            List::Voters,
            &(i64::MAX, voter(1))
        )));
        assert!(refused(&crate::cursor::encode(
            List::Reactors,
            &(1_i64, voter(1))
        )));
        assert!(!refused(&crate::cursor::encode(
            List::Voters,
            &(1_i64, voter(1))
        )));
    }
}
