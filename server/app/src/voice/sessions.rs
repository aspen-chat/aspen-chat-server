//! What becomes of a call as its voice server reports on it, the commands a moderator sends that
//! server, and the ending of calls that sat alone too long.

use super::ring::{end_ring, record_call, start_call};
use super::servers::{offer_silence, reporting};
use super::{
    OptionalNotFound, SessionHomes, VOICE_SESSION_COLUMNS, VoiceParticipant, VoiceServer,
    VoiceSession, participant_record,
};
use crate::context::GlobalServerContext;
use crate::events::Publishing;
use crate::permissions::{Permissions, channel_access, community_access, missing};
use crate::t;
use crate::{
    CategoryId, ChannelId, CommunityId, EventScope, UserId, VoiceServerId, VoiceSessionId,
    publish_event,
};
use aspen_schema::user as user_table;
use aspen_schema::{channel, voice_participant, voice_server, voice_session};
use aspen_wire::message_enum;
use aspen_wire::message_enum::server_event::{
    ServerEvent, VoiceParticipantEvent, VoiceSessionEvent,
};
use aspen_wire::voice::VoiceSessionEndReason;
use chrono::{DateTime, Utc};
use diesel::{BoolExpressionMethods, ExpressionMethods, QueryDsl, SelectableHelper};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use tracing::{info, warn};
use voice_protocol::control::{
    ParticipantSnapshot, REPORT_PARTITIONS, StatementTime, VoiceCommand, VoiceReport,
    command_subject,
};
use voice_protocol::signal::KickReason;

// ---------------------------------------------------------------------------------------------
// Moderation

/// Server-mutes or unmutes someone in a channel's call: the mute is the community's
/// (`super::mutes`), so it stands in every call of the community until lifted. The voice server
/// holding the call applies it and reports the new state, which becomes the participant's
/// `update` event; the record returned is the state as recorded before the command lands. Takes
/// being able to view the channel, and Manage calls in the community over someone ranking below
/// the caller, who may not be the owner.
pub async fn mute_participant(
    state: &GlobalServerContext,
    caller: UserId,
    channel: ChannelId,
    user: UserId,
    muted: bool,
) -> crate::Result<message_enum::VoiceParticipant> {
    let (community, participant) = {
        let mut conn = state.connection_pool.get().await?;
        let access = channel_access(state, conn.as_mut(), caller, channel).await?;
        // A DM's call has no moderators.
        let Some(community) = access.community.as_ref().map(|c| c.community) else {
            return Err(missing(Permissions::MANAGE_CALLS));
        };
        // Whether the caller may mute them is answered before whether they are in the call.
        super::mutes::require_moderates(conn.as_mut(), caller, community, user).await?;
        let session = session_on_channel(conn.as_mut(), channel)
            .await?
            .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
        let participant: VoiceParticipant = voice_participant::table
            .select(VoiceParticipant::as_select())
            .filter(
                voice_participant::session
                    .eq(session.id)
                    .and(voice_participant::user.eq(user)),
            )
            .first(conn.as_mut())
            .await?;
        (community, participant)
    };
    let (_, changed) = super::mutes::set_muted(state, caller, community, user, muted).await?;
    // A change is announced, and the announcement rechecks their calls; one that changed
    // nothing still brings their calls in line with the mute as it stands.
    if !changed {
        recheck(state, Recheck::User(user));
    }
    Ok(participant_record(&participant, channel))
}

/// Removes someone from a channel's call. The voice server disconnects them, telling them
/// why, and reports their leaving, which deletes their participant row. Takes Manage calls and
/// ranking above them, who may not be the owner.
pub async fn kick_participant(
    state: &GlobalServerContext,
    caller: UserId,
    channel: ChannelId,
    user: UserId,
) -> crate::Result<()> {
    command_participant(state, caller, channel, user, |session| VoiceCommand::Kick {
        session: session.0,
        user: user.0,
        reason: None,
    })
    .await?;
    Ok(())
}

/// Removes `user` from every call they are in, as when they are banned from the deployment
/// (`app::user_ban`) or their account ends. Each voice server disconnects them and reports
/// their leaving; a join not yet reported is caught as its report is applied (`recheck_seat`).
pub async fn kick_everywhere(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<()> {
    let calls: Vec<(VoiceSessionId, VoiceServerId)> = voice_participant::table
        .inner_join(voice_session::table)
        .select((voice_session::id, voice_session::voice_server))
        .filter(voice_participant::user.eq(user))
        .load(conn)
        .await?;
    for (session, server) in calls {
        let payload = serde_json::to_vec(&VoiceCommand::Kick {
            session: session.0,
            user: user.0,
            reason: Some(KickReason::AccessLost),
        })?;
        state
            .bus()
            .publish(command_subject(server.0), payload.into())
            .await
            .map_err(crate::Error::VoiceCommand)?;
    }
    Ok(())
}

/// Sends the voice server holding `channel`'s call a command about one of its participants.
/// No call, or no such participant in it, is not found.
async fn command_participant(
    state: &GlobalServerContext,
    caller: UserId,
    channel: ChannelId,
    user: UserId,
    command: impl FnOnce(VoiceSessionId) -> VoiceCommand,
) -> crate::Result<message_enum::VoiceParticipant> {
    let mut conn = state.connection_pool.get().await?;
    let access = channel_access(state, conn.as_mut(), caller, channel).await?;
    // A DM's call has no moderators.
    let Some(community) = access
        .community
        .as_ref()
        .filter(|community| community.has(Permissions::MANAGE_CALLS))
    else {
        return Err(missing(Permissions::MANAGE_CALLS));
    };
    // As with removing or banning, a moderator acts only on members ranking below them, and
    // never on the owner; a participant who is no member (a deployment moderator) ranks as
    // nobody.
    if user != caller {
        match community_access(conn.as_mut(), user, community.community).await? {
            Some(theirs) if theirs.owner => {
                return Err(crate::Error::Forbidden(t!("permissionRank")));
            }
            Some(theirs) if theirs.member => community.require_above(theirs.role_rank())?,
            _ => {}
        }
    }
    let session = session_on_channel(conn.as_mut(), channel)
        .await?
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    let participant: VoiceParticipant = voice_participant::table
        .select(VoiceParticipant::as_select())
        .filter(
            voice_participant::session
                .eq(session.id)
                .and(voice_participant::user.eq(user)),
        )
        .first(conn.as_mut())
        .await?;
    let payload = serde_json::to_vec(&command(session.id))?;
    state
        .bus
        .publish(command_subject(session.voice_server.0), payload.into())
        .await
        .map_err(crate::Error::VoiceCommand)?;
    Ok(participant_record(&participant, channel))
}

// ---------------------------------------------------------------------------------------------
// Who may stay

/// Whose calls a recheck covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Recheck {
    /// The user's participants that joined on tokens of sign-ins that ended, as `signInsEnded`
    /// names them: `ended` alone, or without it every one but `kept`. They leave their calls;
    /// nothing else about the user's calls changes.
    SignIns {
        user: UserId,
        ended: Option<String>,
        kept: Option<String>,
    },
    /// Everyone in a call in one of the community's channels.
    Community(CommunityId),
    /// Everyone in the channel's call.
    Channel(ChannelId),
    /// Everyone in a call in one of the category's channels.
    Category(CategoryId),
    /// Every call the user is in.
    User(UserId),
    /// Every call on the deployment.
    Everyone,
}

/// How many rechecks one server runs at once; the rest wait their turn.
pub const RECHECKS_AT_ONCE: usize = 16;

/// Brings the calls `which` names in line with what their participants may now do, after a
/// change to it has committed: whoever may no longer view the channel or join voice there (or
/// is banned from the deployment, or gone) is removed, and everyone else's grants are sent to
/// their voice server, which stops whatever they may no longer send. Runs on its own task, so
/// the change that called for it does not wait, at most [`RECHECKS_AT_ONCE`] at a time on each
/// server; a failure is logged, and the next change or join brings the call in line. Every
/// call on the deployment is rechecked by a job instead ([`recheck_all_step`]).
pub fn recheck(state: &GlobalServerContext, which: Recheck) {
    let state = state.clone();
    tokio::spawn(async move {
        let Ok(_turn) = state.rechecks.clone().acquire_owned().await else {
            return;
        };
        let rechecked = async {
            let mut conn = state.connection_pool.get().await?;
            recheck_in(&state, conn.as_mut(), which.clone()).await
        };
        if let Err(e) = rechecked.await {
            warn!(?which, error = %e, "could not recheck who may stay in calls");
        }
    });
}

/// `recheck` on `conn`, waiting for it, for an operator command, which has no server context.
pub async fn recheck_in(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    which: Recheck,
) -> crate::Result<()> {
    // Read from the row rather than a server's copy, which an operator command does not have.
    let file_transfers = crate::deployment_settings::load(conn).await?.file_transfers;
    let seats = voice_participant::table
        .inner_join(voice_session::table)
        .select((
            voice_session::id,
            voice_session::voice_server,
            voice_session::channel,
            voice_participant::user,
        ))
        .into_boxed();
    let seats = match which {
        Recheck::Community(community) => seats.filter(
            voice_session::channel.eq_any(
                channel::table
                    .select(channel::id)
                    .filter(channel::community.eq(Some(community))),
            ),
        ),
        Recheck::Channel(channel) => seats.filter(voice_session::channel.eq(channel)),
        Recheck::Category(category) => seats.filter(
            voice_session::channel.eq_any(
                channel::table
                    .select(channel::id)
                    .filter(channel::parent_category.eq(Some(category))),
            ),
        ),
        Recheck::User(user) | Recheck::SignIns { user, .. } => {
            seats.filter(voice_participant::user.eq(user))
        }
        Recheck::Everyone => seats,
    };
    let seats: Vec<(VoiceSessionId, VoiceServerId, ChannelId, UserId)> = seats.load(conn).await?;
    recheck_seats(state, conn, file_transfers, &which, seats).await
}

/// How many seats one step of rechecking every call takes.
const RECHECK_BATCH: i64 = 200;

/// How far rechecking every call has come: the last seat rechecked, by session and user.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rechecked {
    after: Option<(VoiceSessionId, UserId)>,
}

/// One step of rechecking every call on the deployment (`jobs::JobKind::RecheckAllCalls`), for a
/// change that touches them all, as turning file transfers on or off does: the next
/// [`RECHECK_BATCH`] seats in order of session and user.
pub async fn recheck_all_step(
    state: &GlobalServerContext,
    job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    let done: Rechecked = job.progress()?.unwrap_or_default();
    let mut conn = state.connection_pool.get().await?;
    let file_transfers = crate::deployment_settings::load(conn.as_mut())
        .await?
        .file_transfers;
    let mut seats = voice_participant::table
        .inner_join(voice_session::table)
        .select((
            voice_session::id,
            voice_session::voice_server,
            voice_session::channel,
            voice_participant::user,
        ))
        .order((voice_participant::session, voice_participant::user))
        .limit(RECHECK_BATCH)
        .into_boxed();
    if let Some((session, user)) = done.after {
        seats = seats.filter(
            voice_participant::session
                .gt(session)
                .or(voice_participant::session
                    .eq(session)
                    .and(voice_participant::user.gt(user))),
        );
    }
    let seats: Vec<(VoiceSessionId, VoiceServerId, ChannelId, UserId)> =
        seats.load(conn.as_mut()).await?;
    let last = seats.last().map(|(session, _, _, user)| (*session, *user));
    let full = seats.len() as i64 >= RECHECK_BATCH;
    recheck_seats(
        state,
        conn.as_mut(),
        file_transfers,
        &Recheck::Everyone,
        seats,
    )
    .await?;
    Ok(match last {
        Some(after) if full => {
            crate::jobs::Outcome::Progress(serde_json::to_value(Rechecked { after: Some(after) })?)
        }
        _ => crate::jobs::Outcome::Done,
    })
}

/// Rechecks each of `seats`, as `which` asks.
async fn recheck_seats(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    file_transfers: bool,
    which: &Recheck,
    seats: Vec<(VoiceSessionId, VoiceServerId, ChannelId, UserId)>,
) -> crate::Result<()> {
    if let Recheck::SignIns { ended, kept, .. } = which {
        // The voice server knows which sign-in each participant joined on; it decides.
        for (session, server, _, user) in seats {
            let command = VoiceCommand::EndSignIns {
                session: session.0,
                user: user.0,
                ended: ended.clone(),
                kept: kept.clone(),
            };
            send_command(state, server, &command).await?;
        }
        return Ok(());
    }
    for (session, server, channel, user) in seats {
        let seat = Seat {
            session,
            server,
            channel,
            user,
        };
        recheck_seat(state, conn, file_transfers, seat).await?;
    }
    Ok(())
}

/// One participant, in the call of `channel` on `server`.
#[derive(Clone, Copy)]
struct Seat {
    session: VoiceSessionId,
    server: VoiceServerId,
    channel: ChannelId,
    user: UserId,
}

/// Tells the seat's voice server what its participant may do in the call, or to remove them
/// when they may no longer be there. A voice server leaves grants that did not change as they
/// are.
///
/// Everything is read in one snapshot (a read-only `REPEATABLE READ` transaction, whose snapshot
/// is taken by its first statement), and the grant and the mute carry that statement's time: two
/// rechecks of one participant run on any API servers and reach the voice server in either order,
/// and it drops one read before one it has applied (`StatementTime`).
async fn recheck_seat(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    file_transfers: bool,
    seat: Seat,
) -> crate::Result<()> {
    let Seat {
        session,
        server,
        channel,
        user,
    } = seat;
    let commands = conn
        .build_transaction()
        .repeatable_read()
        .read_only()
        .run(|conn| {
            async move {
                let read_at: DateTime<Utc> =
                    diesel::select(diesel::dsl::sql::<diesel::sql_types::Timestamptz>(
                        "statement_timestamp()",
                    ))
                    .get_result(conn)
                    .await?;
                let read_at = Some(StatementTime(read_at.timestamp_micros()));
                // Gone, banned, or a bot whose owner is banned.
                let present: bool = diesel::select(diesel::dsl::exists(
                    user_table::table.filter(
                        user_table::id
                            .eq(user)
                            .and(user_table::deleted_at.is_null())
                            .and(diesel::dsl::not(crate::user_ban::shut_out())),
                    ),
                ))
                .get_result(conn)
                .await?;
                let access = if present {
                    match channel_access(state, conn, user, channel).await {
                        Ok(access) if access.has(Permissions::JOIN_VOICE) => Some(access),
                        Ok(_) | Err(crate::Error::Diesel(diesel::result::Error::NotFound)) => None,
                        Err(e) => return Err(e),
                    }
                } else {
                    None
                };
                let Some(access) = access else {
                    return Ok(vec![VoiceCommand::Kick {
                        session: session.0,
                        user: user.0,
                        reason: Some(KickReason::AccessLost),
                    }]);
                };
                // A moderator's mute as it stands in the community (`super::mutes`); a DM's call
                // has none. The voice server changes nothing when it already stands as said.
                let muted = match access.community.as_ref() {
                    Some(community) => {
                        super::mutes::is_muted(conn, community.community, user).await?
                    }
                    None => false,
                };
                Ok::<_, crate::Error>(vec![
                    VoiceCommand::Grant {
                        session: session.0,
                        user: user.0,
                        grants: super::servers::grants_of(file_transfers, &access),
                        read_at,
                    },
                    VoiceCommand::Mute {
                        session: session.0,
                        user: user.0,
                        muted,
                        read_at,
                    },
                ])
            }
            .scope_boxed()
        })
        .await?;
    for command in &commands {
        send_command(state, server, command).await?;
    }
    Ok(())
}

async fn send_command(
    state: &impl Publishing,
    server: VoiceServerId,
    command: &VoiceCommand,
) -> crate::Result<()> {
    let payload = serde_json::to_vec(command)?;
    state
        .bus()
        .publish(command_subject(server.0), payload.into())
        .await
        .map_err(crate::Error::VoiceCommand)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Reports from voice servers

/// Applies one report from a voice server, `published` being when the report stream took it.
/// The reports about one channel arrive here one at a time in the order they were sent
/// (`super::reports`), and applying one twice changes nothing more, since a report whose
/// acknowledgement was lost is delivered again.
pub(super) async fn apply_report(
    state: &GlobalServerContext,
    report: VoiceReport,
    from: VoiceServerId,
    published: DateTime<Utc>,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    if !reported_by(&state.voice_session_homes, conn.as_mut(), &report, from).await? {
        warn!(
            server = %from.0,
            report = <&'static str>::from(&report),
            "a voice report about what is not that server's was dropped"
        );
        return Ok(());
    }
    if let VoiceReport::Speaking {
        session,
        channel,
        user,
        speaking,
    } = report
    {
        return apply_speaking(
            state,
            conn.as_mut(),
            Seat {
                session: VoiceSessionId::from(session),
                user: UserId::from(user),
                server: from,
                channel: ChannelId::from(channel),
            },
            speaking,
        )
        .await;
    }
    // A load report writes one row, so it needs no transaction either.
    if let VoiceReport::Load {
        server,
        participants,
    } = report
    {
        // When the server sent it, not when it was applied: a report that waited in the
        // stream says nothing about whether the server is up now.
        let updated = diesel::update(voice_server::table)
            .filter(voice_server::id.eq(VoiceServerId::from(server)))
            .set((
                voice_server::last_report_at.eq(published),
                voice_server::reported_participants
                    .eq(i32::try_from(participants).unwrap_or(i32::MAX)),
            ))
            .execute(conn.as_mut())
            .await?;
        if updated == 0 {
            // No registered server has the id it reports as, which is a voice server
            // configured with the wrong `id`: shown on the dashboard beside the server that
            // is silent because of it.
            drop(conn);
            warn!(
                server = %server,
                "a voice server whose id is not registered is reporting; register it, or set its `id` to a registered server's"
            );
            crate::fleet::note_unregistered_voice_server(state, from, published).await;
        }
        return Ok(());
    }
    let after = conn
        .transaction(|conn| {
            async move {
                let mut after = AfterCommit::default();
                match report {
                    // Applied above, without a transaction.
                    VoiceReport::Load { .. } => {}
                    VoiceReport::SessionStarted {
                        server,
                        session,
                        channel,
                    } => {
                        record_session(
                            state,
                            conn.as_mut(),
                            server,
                            session,
                            channel,
                            &mut after.carried,
                        )
                        .await?;
                    }
                    VoiceReport::ParticipantJoined {
                        session,
                        user,
                        sign_in,
                        ..
                    } => {
                        let session_id = VoiceSessionId::from(session);
                        let Some(mut existing) = find_session(conn.as_mut(), session_id).await?
                        else {
                            warn!(
                                session = session.to_string(),
                                "participant reported for an unknown session"
                            );
                            return Ok(after);
                        };
                        let joined = ParticipantSnapshot {
                            user,
                            muted: false,
                            deafened: false,
                            held: false,
                            sharing_screen: false,
                            sign_in,
                        };
                        record_participant(state, conn.as_mut(), &mut existing, &joined).await?;
                        // Whether or not this delivery recorded them: a report delivered again
                        // has them brought in line again, which changes nothing.
                        after.joiners.push(Joiner::new(&existing, joined));
                    }
                    VoiceReport::ParticipantLeft { session, user, .. } => {
                        let session_id = VoiceSessionId::from(session);
                        let Some(existing) = find_session(conn.as_mut(), session_id).await? else {
                            return Ok(after);
                        };
                        remove_participant(state, conn.as_mut(), &existing, UserId::from(user))
                            .await?;
                        let remaining = note_company(conn.as_mut(), &existing).await?;
                        if remaining == 0 {
                            end_session(
                                state,
                                conn.as_mut(),
                                &existing,
                                VoiceSessionEndReason::Empty,
                            )
                            .await?;
                        }
                    }
                    // Applied above, in a transaction of its own.
                    VoiceReport::Speaking { .. } => {}
                    VoiceReport::ParticipantState {
                        session,
                        user,
                        muted,
                        deafened,
                        held,
                        sharing_screen,
                        ..
                    } => {
                        record_state(
                            state,
                            conn.as_mut(),
                            VoiceSessionId::from(session),
                            &ParticipantSnapshot {
                                user,
                                muted,
                                deafened,
                                held,
                                sharing_screen,
                                sign_in: None,
                            },
                        )
                        .await?;
                    }
                    VoiceReport::SessionEnded { session, .. } => {
                        if let Some(existing) =
                            find_session(conn.as_mut(), VoiceSessionId::from(session)).await?
                        {
                            end_session(
                                state,
                                conn.as_mut(),
                                &existing,
                                VoiceSessionEndReason::Empty,
                            )
                            .await?;
                        }
                    }
                    VoiceReport::FileOffered {
                        channel,
                        record,
                        sender,
                        name,
                        size,
                        allow_direct,
                        valid_for_seconds,
                    } => {
                        crate::file_transfer::record_offer(
                            conn.as_mut(),
                            crate::file_transfer::NewOffer {
                                channel,
                                record,
                                sender,
                                name,
                                size,
                                allow_direct,
                                valid_for_seconds,
                            },
                        )
                        .await?;
                    }
                    VoiceReport::TransferStarted {
                        record,
                        receiver,
                        mode,
                        ..
                    } => {
                        crate::file_transfer::record_start(conn.as_mut(), record, receiver, mode)
                            .await?;
                    }
                    VoiceReport::TransferEnded {
                        record,
                        receiver,
                        ended_by,
                        reason,
                        ..
                    } => {
                        crate::file_transfer::record_end(
                            conn.as_mut(),
                            record,
                            receiver,
                            ended_by,
                            reason,
                        )
                        .await?;
                    }
                    VoiceReport::SessionSnapshot {
                        server,
                        session,
                        channel,
                        participants,
                    } => {
                        if let Some((channel, joiners)) = apply_snapshot(
                            state,
                            conn.as_mut(),
                            server,
                            session,
                            channel,
                            participants,
                            &mut after.carried,
                        )
                        .await?
                        {
                            after.joiners.extend(joiners);
                            after.snapshot_of = Some(channel);
                        }
                    }
                    VoiceReport::SessionsHeld {
                        server,
                        partition,
                        sessions,
                    } => {
                        end_sessions_not_held(state, conn.as_mut(), server, partition, &sessions)
                            .await?;
                    }
                }
                Ok::<_, crate::Error>(after)
            }
            .scope_boxed()
        })
        .await?;
    if let Some(channel) = after.carried {
        super::servers::forget_carried(state, channel).await;
    }
    let file_transfers = state.settings().file_transfers;
    for joiner in after.joiners {
        let Joiner {
            session,
            server,
            channel,
            user,
            sign_in,
        } = joiner;
        super::servers::note_joined(state, server, user).await;
        if let Err(e) = recheck_seat(
            state,
            conn.as_mut(),
            file_transfers,
            Seat {
                session,
                server,
                channel,
                user,
            },
        )
        .await
        {
            // The join is recorded; the next change to what they may do brings them in line.
            warn!(session = %session.0, error = %e, "could not recheck a joiner");
        }
        if let Some(sign_in) = sign_in
            && let Err(e) =
                end_if_signed_out(state, conn.as_mut(), session, server, user, sign_in).await
        {
            warn!(session = %session.0, error = %e, "could not check a joiner's sign-in");
        }
    }
    if let Some(channel) = after.snapshot_of {
        // Commands go to a voice server over core NATS and are never acknowledged, so one lost
        // (a kick for access lost, a grant, a mute) would stand uncorrected for as long as the
        // call: each snapshot has everyone in the call rechecked instead, which sends each of
        // them their grants and mute as they stand, or a kick, once a minute, and a voice server
        // changes nothing for a command that says what already stands.
        recheck(state, Recheck::Channel(channel));
    }
    Ok(())
}

/// How long a speaking change that found no one recorded is kept for the join it may have come
/// before (`take_early_speaking`), and after which the reaper deletes it
/// (`clear_early_speaking`). A `participantJoined` is applied within moments of a speaking change
/// that came before it unless its lane is held up; one held up longer than this records them
/// silent until their next change.
const EARLY_SPEAKING_KEPT: std::time::Duration = std::time::Duration::from_secs(60);

/// Records that someone started or stopped speaking in a call, on their participant
/// (`voice_participant.speaking`), and tells the channel: an `update` of the participant, then
/// `voiceSpeaking`. A change that finds no one recorded in a call on `seat.server` in
/// `seat.channel` is kept in `voice_speaking_early` for their join to take
/// (`take_early_speaking`): a speaking change travels its own lane, so it may be applied
/// before the `sessionStarted` or `participantJoined` it followed in the other.
async fn apply_speaking(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    seat: Seat,
    speaking: bool,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            // Most changes find the participant at once. One that does not looks again under
            // the seat's lock, which a join holds while it takes an early change and records
            // the participant, so the change either finds the join committed or is kept for it.
            let mut was = set_speaking(conn, seat, speaking).await?;
            if was.is_none() {
                lock_seat(conn, seat.session, seat.user).await?;
                was = set_speaking(conn, seat, speaking).await?;
            }
            match was {
                Some(was) if was == speaking => Ok(()),
                Some(_) => announce_speaking(state, conn, seat, speaking).await,
                None => keep_early_speaking(conn, seat, speaking).await,
            }
        }
        .scope_boxed()
    })
    .await
}

/// Sets the participant's `speaking`, answering what it was, or `None` when they are not
/// recorded in a call on `seat.server` in `seat.channel`.
async fn set_speaking(
    conn: &mut AsyncPgConnection,
    seat: Seat,
    speaking: bool,
) -> crate::Result<Option<bool>> {
    #[derive(diesel::QueryableByName)]
    struct Was {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        was: bool,
    }
    Ok(diesel::sql_query(
        r#"
        UPDATE voice_participant p SET speaking = $5
        FROM voice_session s
        WHERE p.session = $1 AND p."user" = $2
          AND s.id = p.session AND s.voice_server = $3 AND s.channel = $4
        RETURNING old.speaking AS was
        "#,
    )
    .bind::<diesel::sql_types::Uuid, _>(seat.session)
    .bind::<diesel::sql_types::Uuid, _>(seat.user)
    .bind::<diesel::sql_types::Uuid, _>(seat.server)
    .bind::<diesel::sql_types::Uuid, _>(seat.channel)
    .bind::<diesel::sql_types::Bool, _>(speaking)
    .get_result::<Was>(conn)
    .await
    .optional_not_found()?
    .map(|row| row.was))
}

/// Publishes a participant's change of `speaking`: their record's `update`, which holders of the
/// record apply, then `voiceSpeaking`, from which clients keep when each began speaking.
async fn announce_speaking(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    seat: Seat,
    speaking: bool,
) -> crate::Result<()> {
    let scope = EventScope::Channel(seat.channel);
    crate::events::publish_events(
        state,
        conn,
        vec![
            (
                scope.clone(),
                ServerEvent::VoiceParticipant(VoiceParticipantEvent::Update {
                    session: seat.session,
                    user: seat.user,
                    muted: None,
                    deafened: None,
                    sharing_screen: None,
                    held: None,
                    speaking: Some(speaking),
                }),
            ),
            (
                scope,
                ServerEvent::VoiceSpeaking {
                    channel: seat.channel,
                    user: seat.user,
                    speaking,
                },
            ),
        ],
    )
    .await
}

/// Keeps a speaking change that found no one recorded, the last of a seat's replacing any
/// before it, for their join to take.
async fn keep_early_speaking(
    conn: &mut AsyncPgConnection,
    seat: Seat,
    speaking: bool,
) -> crate::Result<()> {
    use aspen_schema::voice_speaking_early as early;
    diesel::insert_into(early::table)
        .values((
            early::session.eq(seat.session),
            early::user.eq(seat.user),
            early::voice_server.eq(seat.server),
            early::channel.eq(seat.channel),
            early::speaking.eq(speaking),
        ))
        .on_conflict((early::session, early::user))
        .do_update()
        .set((
            early::voice_server.eq(seat.server),
            early::channel.eq(seat.channel),
            early::speaking.eq(speaking),
            early::reported_at.eq(diesel::dsl::now),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

/// Takes the speaking change kept for `user` joining `session`, answering whether it says they
/// are speaking: only one from the call's own voice server and channel, and no older than
/// [`EARLY_SPEAKING_KEPT`], counts. Holds the seat's lock until the transaction ends, so a
/// speaking change applied meanwhile waits for the participant this records.
async fn take_early_speaking(
    conn: &mut AsyncPgConnection,
    session: &VoiceSession,
    user: UserId,
) -> crate::Result<bool> {
    #[derive(diesel::QueryableByName)]
    struct Taken {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        speaking: bool,
    }
    lock_seat(conn, session.id, user).await?;
    Ok(diesel::sql_query(
        r#"
        DELETE FROM voice_speaking_early
        WHERE session = $1 AND "user" = $2
        RETURNING speaking AND voice_server = $3 AND channel = $4
              AND reported_at >= now() - make_interval(secs => $5) AS speaking
        "#,
    )
    .bind::<diesel::sql_types::Uuid, _>(session.id)
    .bind::<diesel::sql_types::Uuid, _>(user)
    .bind::<diesel::sql_types::Uuid, _>(session.voice_server)
    .bind::<diesel::sql_types::Uuid, _>(session.channel)
    .bind::<diesel::sql_types::Double, _>(EARLY_SPEAKING_KEPT.as_secs_f64())
    .get_result::<Taken>(conn)
    .await
    .optional_not_found()?
    .is_some_and(|taken| taken.speaking))
}

/// Serialises, until the transaction ends, the recording of someone's participant in a call
/// with the keeping of a speaking change that found none.
async fn lock_seat(
    conn: &mut AsyncPgConnection,
    session: VoiceSessionId,
    user: UserId,
) -> crate::Result<()> {
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind::<diesel::sql_types::Text, _>(format!("voice-seat/{}/{}", session.0, user.0))
        .execute(conn)
        .await?;
    Ok(())
}

/// Deletes up to `limit` of the speaking changes kept longer than [`EARLY_SPEAKING_KEPT`],
/// whose joins never came or came without them, answering how many.
pub(super) async fn clear_early_speaking(
    conn: &mut AsyncPgConnection,
    limit: i64,
) -> crate::Result<usize> {
    Ok(diesel::sql_query(
        r#"
        DELETE FROM voice_speaking_early
        WHERE (session, "user") IN (
            SELECT session, "user" FROM voice_speaking_early
            WHERE reported_at < now() - make_interval(secs => $1)
            LIMIT $2
        )
        "#,
    )
    .bind::<diesel::sql_types::Double, _>(EARLY_SPEAKING_KEPT.as_secs_f64())
    .bind::<diesel::sql_types::BigInt, _>(limit)
    .execute(conn)
    .await?)
}

/// What a report's handling leaves for after its transaction commits.
#[derive(Default)]
struct AfterCommit {
    /// Those it recorded as joining (a `participantJoined`, or a snapshot naming someone not
    /// recorded), who are noted as having reached their server (`servers::note_joined`),
    /// brought in line with what they may do now (`recheck_seat`), since their token may
    /// predate a change to it, and taken out if the sign-in their token names has ended since
    /// (`end_if_signed_out`).
    joiners: Vec<Joiner>,
    /// The channel whose call a snapshot described, everyone in which is rechecked.
    snapshot_of: Option<ChannelId>,
    /// The channel whose lost call the session recorded carries on, with what Valkey held of
    /// it (`servers::carried`), which is forgotten only now: taken inside the transaction, a
    /// rollback would leave the report's next delivery nothing to carry on.
    carried: Option<ChannelId>,
}

/// Someone a report recorded as joining, as the work after its commit needs them.
struct Joiner {
    session: VoiceSessionId,
    server: VoiceServerId,
    channel: ChannelId,
    user: UserId,
    /// The sign-in their join token was issued to; none for a bot's, or from a voice server
    /// whose snapshots predate naming it.
    sign_in: Option<String>,
}

impl Joiner {
    fn new(session: &VoiceSession, joined: ParticipantSnapshot) -> Self {
        Joiner {
            session: session.id,
            server: session.voice_server,
            channel: session.channel,
            user: UserId::from(joined.user),
            sign_in: joined.sign_in,
        }
    }
}

/// Takes `user`'s participant in `session` out of the call if the sign-in its join token was
/// issued to has ended since: its `signInsEnded` may have reached the voice server before
/// the participant joined.
async fn end_if_signed_out(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    session: VoiceSessionId,
    server: VoiceServerId,
    user: UserId,
    sign_in: String,
) -> crate::Result<()> {
    if crate::login::sign_in_live(conn, user, &sign_in).await? {
        return Ok(());
    }
    let command = VoiceCommand::EndSignIns {
        session: session.0,
        user: user.0,
        ended: Some(sign_in),
        kept: None,
    };
    send_command(state, server, &command).await
}

/// Whether `report`, which came from voice server `from`, is about what that server holds: a
/// report naming a server must name `from`; one about a recorded session must be about one on
/// `from`, in the channel it names; and one about a file must be about a channel whose call, if
/// one is recorded, is on `from`, an offer needing one there. So a voice server, limited by its NATS user to its own subjects, cannot
/// report on another's calls or channels.
async fn reported_by(
    homes: &SessionHomes,
    conn: &mut AsyncPgConnection,
    report: &VoiceReport,
    from: VoiceServerId,
) -> crate::Result<bool> {
    let (session, channel) = match report {
        VoiceReport::Load { server, .. }
        | VoiceReport::SessionStarted { server, .. }
        | VoiceReport::SessionSnapshot { server, .. }
        | VoiceReport::SessionsHeld { server, .. } => {
            return Ok(VoiceServerId::from(*server) == from);
        }
        VoiceReport::ParticipantJoined {
            session, channel, ..
        }
        | VoiceReport::ParticipantLeft {
            session, channel, ..
        }
        | VoiceReport::ParticipantState {
            session, channel, ..
        }
        | VoiceReport::Speaking {
            session, channel, ..
        }
        | VoiceReport::SessionEnded { session, channel } => (Some(*session), *channel),
        VoiceReport::FileOffered { channel, .. }
        | VoiceReport::TransferStarted { channel, .. }
        | VoiceReport::TransferEnded { channel, .. } => (None, *channel),
    };
    let channel = ChannelId::from(channel);
    match session {
        // Speaking changes come many times a second in a lively call; where a session is never
        // changes, so its home is remembered a few seconds rather than read for each. One not
        // found is looked for again next time: its `sessionStarted` travels another lane, and
        // may be applied a moment after the speaking it came before, which is kept with the
        // server and channel it came from (`apply_speaking`) and counts only for a call there.
        Some(session) if matches!(report, VoiceReport::Speaking { .. }) => {
            let session = VoiceSessionId::from(session);
            let home = homes
                .get_or_find(session, || async {
                    Ok(find_session(conn, session)
                        .await?
                        .map(|recorded| (recorded.voice_server, recorded.channel)))
                })
                .await?;
            Ok(home.is_none_or(|home| home == (from, channel)))
        }
        // A session not recorded (ended, or never recorded) is ignored by the report's own
        // handling.
        Some(session) => Ok(
            match find_session(conn, VoiceSessionId::from(session)).await? {
                Some(recorded) => recorded.voice_server == from && recorded.channel == channel,
                None => true,
            },
        ),
        None => Ok(match session_on_channel(conn, channel).await? {
            Some(recorded) => recorded.voice_server == from,
            None => !matches!(report, VoiceReport::FileOffered { .. }),
        }),
    }
}

/// Whether a session a voice server reports replaces the one recorded for its channel, on
/// `recorded_server`: it does when that is the reporting server itself (whose room for it is
/// gone, lost to a restart, since a server holds one room per channel) or a server that has
/// stopped reporting (which the joiner could not reach, and which offers no longer name). A
/// recorded call on another server that still reports goes on, and the reported room is a
/// second call in the channel, made on a join token that named several servers, by two people
/// starting the call at once or by one using the token twice.
fn replaces(
    recorded_server: VoiceServerId,
    reporting_server: VoiceServerId,
    recorded_server_reporting: bool,
) -> bool {
    recorded_server == reporting_server || !recorded_server_reporting
}

/// Tells `server` to close the room of `session`, a second call in a channel whose call goes
/// on elsewhere. Its people are told the call is closing and rejoin where it is recorded.
async fn close_room(
    state: &GlobalServerContext,
    server: VoiceServerId,
    session: VoiceSessionId,
) -> crate::Result<()> {
    let payload = serde_json::to_vec(&VoiceCommand::Close { session: session.0 })?;
    state
        .bus
        .publish(command_subject(server.0), payload.into())
        .await
        .map_err(crate::Error::VoiceCommand)
}

/// Records the session a voice server started, or returns the one already recorded under its
/// id. `None` when the channel's call could not be recorded as this one: then the room is a
/// second call in the channel, and its server is told to close it. `carried` is set to the
/// channel when the session carries on a call Valkey held (`servers::carried`), for the caller
/// to forget once its transaction commits.
async fn record_session(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    server: uuid::Uuid,
    session: uuid::Uuid,
    channel: uuid::Uuid,
    carried: &mut Option<ChannelId>,
) -> crate::Result<Option<VoiceSession>> {
    let now = Utc::now();
    let mut row = VoiceSession {
        id: VoiceSessionId::from(session),
        channel: ChannelId::from(channel),
        voice_server: VoiceServerId::from(server),
        created_at: now,
        alone_since: Some(now),
        started_by: None,
        had_company: false,
    };
    // A voice server reports a session only once it holds the room, and it holds the room
    // because a client with a valid join token arrived. A session already recorded for the
    // channel on the same server, or on one that has stopped reporting, is a room that no
    // longer exists or cannot be reached: it is ended as lost, which sends its participants to
    // rejoin, and their offers now name this server. One recorded on another server that still
    // reports is the channel's call, and stays so: this room is closed, sending its people to
    // rejoin there, and every later report of it (a snapshot, a join) finds it unrecorded and
    // comes here or is ignored, so it never displaces the call it duplicates.
    let stale = session_on_channel(conn, row.channel).await?;
    if let Some(recorded) = stale.as_ref().filter(|stale| stale.id == row.id) {
        return Ok(Some(recorded.clone()));
    }
    // A call not yet recorded is believed only where the API server sent someone.
    if !super::servers::offered_for(
        state,
        VoiceServerId::from(server),
        ChannelId::from(channel),
        None,
    )
    .await
    {
        warn!(
            channel = channel.to_string(),
            server = server.to_string(),
            "a voice server reported a call in a channel no one was sent to it for; ignoring it"
        );
        return Ok(None);
    }
    match stale {
        Some(stale) => {
            let recorded_server: VoiceServer = voice_server::table
                .select(VoiceServer::as_select())
                .filter(voice_server::id.eq(stale.voice_server))
                .first(conn)
                .await?;
            let recorded_reporting = reporting(&recorded_server, now, offer_silence(state));
            if !replaces(stale.voice_server, row.voice_server, recorded_reporting) {
                warn!(
                    channel = channel.to_string(),
                    server = server.to_string(),
                    session = session.to_string(),
                    recorded = stale.id.0.to_string(),
                    "a voice server reported a second call in a channel whose call goes on on \
                     another server; closing it"
                );
                close_room(state, row.voice_server, row.id).await?;
                return Ok(None);
            }
            // The call goes on on this server: its people rejoin, so it keeps its start and its
            // starter, and rings no one again.
            row.created_at = stale.created_at;
            row.started_by = stale.started_by;
            row.had_company = stale.had_company;
            end_session(state, conn, &stale, VoiceSessionEndReason::ServerLost).await?;
        }
        // A call a join offer ended as lost a moment ago goes on here the same way.
        None => {
            if let Some(lost) = super::servers::carried(state, row.channel).await {
                row.created_at = lost.created_at;
                row.started_by = lost.started_by;
                row.had_company = lost.had_company;
                *carried = Some(row.channel);
            }
        }
    }
    match diesel::insert_into(voice_session::table)
        .values(&row)
        .execute(conn)
        .await
    {
        Ok(_) => {
            publish_event(
                state,
                conn,
                EventScope::Channel(row.channel),
                &ServerEvent::VoiceSession(VoiceSessionEvent::Create(
                    message_enum::VoiceSession::from(&row),
                )),
            )
            .await?;
            Ok(Some(row))
        }
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        )) => {
            warn!(
                channel = channel.to_string(),
                server = server.to_string(),
                "voice server reported a session for a channel already in a call"
            );
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Records someone joining `session` in the state `joined` gives, speaking if a speaking change
/// kept for them says so (`take_early_speaking`), unless they are recorded in it already,
/// answering whether this recorded them. The first to join starts the call, which in a DM rings
/// everyone else.
async fn record_participant(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    session: &mut VoiceSession,
    joined: &ParticipantSnapshot,
) -> crate::Result<bool> {
    if !super::servers::offered_for(
        state,
        session.voice_server,
        session.channel,
        Some(UserId::from(joined.user)),
    )
    .await
    {
        warn!(
            session = %session.id.0,
            user = %joined.user,
            "a voice server reported someone joining a call they were not sent to it for; \
             ignoring it"
        );
        return Ok(false);
    }
    let Some(row) = insert_participant(state, conn, session, joined).await? else {
        return Ok(false);
    };
    note_company(conn, session).await?;
    end_ring(state, conn, session, row.user).await?;
    if session.started_by.is_none() {
        start_call(state, conn, session, row.user).await?;
        session.started_by = Some(row.user);
    }
    Ok(true)
}

/// Inserts someone's participant in `session` and publishes it, unless they are recorded in it
/// already, answering the row inserted.
async fn insert_participant(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    session: &VoiceSession,
    joined: &ParticipantSnapshot,
) -> crate::Result<Option<VoiceParticipant>> {
    let user = UserId::from(joined.user);
    let row = VoiceParticipant {
        session: session.id,
        user,
        joined_at: Utc::now(),
        muted: joined.muted,
        deafened: joined.deafened,
        sharing_screen: joined.sharing_screen,
        held: joined.held,
        speaking: take_early_speaking(conn, session, user).await?,
    };
    let inserted = diesel::insert_into(voice_participant::table)
        .values(&row)
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    if inserted == 0 {
        return Ok(None);
    }
    publish_event(
        state,
        conn,
        EventScope::Channel(session.channel),
        &ServerEvent::VoiceParticipant(VoiceParticipantEvent::Create(participant_record(
            &row,
            session.channel,
        ))),
    )
    .await?;
    Ok(Some(row))
}

/// Records a participant's mute, deafen, hold, and sharing state as `now` gives it.
async fn record_state(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    session: VoiceSessionId,
    now: &ParticipantSnapshot,
) -> crate::Result<()> {
    let user = UserId::from(now.user);
    let changed = diesel::update(voice_participant::table)
        .filter(
            voice_participant::session
                .eq(session)
                .and(voice_participant::user.eq(user)),
        )
        .set((
            voice_participant::muted.eq(now.muted),
            voice_participant::deafened.eq(now.deafened),
            voice_participant::sharing_screen.eq(now.sharing_screen),
            voice_participant::held.eq(now.held),
        ))
        .execute(conn)
        .await?;
    if changed > 0 {
        publish_event(
            state,
            conn,
            EventScope::Session(session),
            &ServerEvent::VoiceParticipant(VoiceParticipantEvent::Update {
                session,
                user,
                muted: Some(now.muted),
                deafened: Some(now.deafened),
                sharing_screen: Some(now.sharing_screen),
                held: Some(now.held),
                speaking: None,
            }),
        )
        .await?;
    }
    Ok(())
}

/// Makes the record of one call match what its voice server says of it: the session recorded,
/// everyone in it recorded in the state they are in, and no one else. Nothing changes when the
/// record was already right; a change means a report was lost, and is logged. Answers the call's
/// channel and whoever it newly recorded, for the work after the commit, or `None` when the
/// session is not the channel's call.
async fn apply_snapshot(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    server: uuid::Uuid,
    session: uuid::Uuid,
    channel: uuid::Uuid,
    participants: Vec<ParticipantSnapshot>,
    carried: &mut Option<ChannelId>,
) -> crate::Result<Option<(ChannelId, Vec<Joiner>)>> {
    let known = find_session(conn, VoiceSessionId::from(session))
        .await?
        .is_some();
    let Some(mut existing) = record_session(state, conn, server, session, channel, carried).await?
    else {
        return Ok(None);
    };
    let recorded: Vec<VoiceParticipant> = voice_participant::table
        .select(VoiceParticipant::as_select())
        .filter(voice_participant::session.eq(existing.id))
        .load(conn)
        .await?;
    let mut repairs = usize::from(!known);
    // Matched by user both ways in maps, so a large call costs its size, not its square.
    let recorded_by_user: std::collections::HashMap<uuid::Uuid, &VoiceParticipant> =
        recorded.iter().map(|row| (row.user.0, row)).collect();
    let reported: std::collections::HashSet<uuid::Uuid> =
        participants.iter().map(|p| p.user).collect();
    let mut joiners = Vec::new();
    for participant in participants {
        match recorded_by_user.get(&participant.user) {
            None => {
                if record_participant(state, conn, &mut existing, &participant).await? {
                    joiners.push(Joiner::new(&existing, participant));
                }
                repairs += 1;
            }
            Some(row)
                if (row.muted, row.deafened, row.held, row.sharing_screen)
                    != (
                        participant.muted,
                        participant.deafened,
                        participant.held,
                        participant.sharing_screen,
                    ) =>
            {
                record_state(state, conn, existing.id, &participant).await?;
                repairs += 1;
            }
            Some(_) => {}
        }
    }
    let departed: Vec<UserId> = recorded
        .iter()
        .map(|row| row.user)
        .filter(|user| !reported.contains(&user.0))
        .collect();
    for user in &departed {
        remove_participant(state, conn, &existing, *user).await?;
    }
    if !departed.is_empty() {
        note_company(conn, &existing).await?;
        repairs += departed.len();
    }
    if repairs > 0 {
        warn!(
            session = session.to_string(),
            server = server.to_string(),
            repairs,
            "a voice server's snapshot repaired the record of a call, so reports about it were lost"
        );
    }
    Ok(Some((existing.channel, joiners)))
}

/// Ends every session recorded on `server`, in a channel of lane `partition`, that it no
/// longer holds.
async fn end_sessions_not_held(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    server: uuid::Uuid,
    partition: u8,
    held: &[uuid::Uuid],
) -> crate::Result<()> {
    let held: Vec<VoiceSessionId> = held.iter().copied().map(VoiceSessionId::from).collect();
    // `voice_protocol::control::partition`, computed by the database.
    let in_lane = diesel::dsl::sql::<diesel::sql_types::Bool>(&format!(
        "get_byte(uuid_send(channel), 15) % {REPORT_PARTITIONS} = "
    ))
    .bind::<diesel::sql_types::Integer, _>(i32::from(partition));
    let gone: Vec<VoiceSession> = voice_session::table
        .select(VoiceSession::as_select())
        .filter(voice_session::voice_server.eq(VoiceServerId::from(server)))
        .filter(voice_session::id.ne_all(held))
        .filter(in_lane)
        .load(conn)
        .await?;
    for session in gone {
        warn!(
            session = session.id.0.to_string(),
            server = server.to_string(),
            "a voice server no longer holds a call recorded on it, so reports about it were lost"
        );
        // Its people may still believe they are in it, so they are sent to rejoin.
        end_session(state, conn, &session, VoiceSessionEndReason::ServerLost).await?;
    }
    Ok(())
}

/// The call recorded on `channel`, if any.
pub(super) async fn session_on_channel(
    conn: &mut AsyncPgConnection,
    channel: ChannelId,
) -> crate::Result<Option<VoiceSession>> {
    voice_session::table
        .select(VoiceSession::as_select())
        .filter(voice_session::channel.eq(channel))
        .first(conn)
        .await
        .optional_not_found()
}

async fn find_session(
    conn: &mut AsyncPgConnection,
    id: VoiceSessionId,
) -> crate::Result<Option<VoiceSession>> {
    voice_session::table
        .select(VoiceSession::as_select())
        .filter(voice_session::id.eq(id))
        .first(conn)
        .await
        .optional_not_found()
}

async fn remove_participant(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    session: &VoiceSession,
    user: UserId,
) -> crate::Result<()> {
    let deleted = diesel::delete(voice_participant::table)
        .filter(
            voice_participant::session
                .eq(session.id)
                .and(voice_participant::user.eq(user)),
        )
        .execute(conn)
        .await?;
    if deleted > 0 {
        publish_event(
            state,
            conn,
            EventScope::Channel(session.channel),
            &ServerEvent::VoiceParticipant(VoiceParticipantEvent::Delete {
                session: session.id,
                user,
            }),
        )
        .await?;
    }
    Ok(())
}

#[derive(diesel::QueryableByName)]
struct Company {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    present: i64,
}

/// Re-evaluates whether the call has company after a join or leave and returns how many are
/// in it, in one statement: a call with two or more has had company and is not alone; one with
/// fewer is alone from its first lonely moment until someone else arrives.
async fn note_company(conn: &mut AsyncPgConnection, session: &VoiceSession) -> crate::Result<i64> {
    let Company { present } = diesel::sql_query(
        r#"
        UPDATE voice_session s
        SET had_company = s.had_company OR c.present >= 2,
            alone_since = CASE WHEN c.present >= 2 THEN NULL
                               ELSE COALESCE(s.alone_since, now()) END
        FROM (SELECT count(*) AS present FROM voice_participant WHERE session = $1) c
        WHERE s.id = $1
        RETURNING c.present
        "#,
    )
    .bind::<diesel::sql_types::Uuid, _>(session.id.0)
    .get_result(conn)
    .await?;
    Ok(present)
}

/// Ends a call: its participants' rows go, the reason is announced, then the session goes.
pub(super) async fn end_session(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    session: &VoiceSession,
    reason: VoiceSessionEndReason,
) -> crate::Result<()> {
    // One statement, and no event per participant: the session's `delete` says they are all
    // gone, and the client's store drops a session's participants with it.
    diesel::delete(voice_participant::table)
        .filter(voice_participant::session.eq(session.id))
        .execute(conn)
        .await?;
    // Two may end a call at once (every API server's reapers, a voice server's report): the
    // first to lock its row ends it, and the other finds it gone and leaves it be, so the call
    // is recorded once. The row is locked after the participants' rows, as a join locks them.
    let current = voice_session::table
        .select(voice_session::id)
        .filter(voice_session::id.eq(session.id))
        .for_update()
        .first::<VoiceSessionId>(conn)
        .await
        .optional_not_found()?;
    if current.is_none() {
        return Ok(());
    }
    // A call lost with its voice server goes on on another, so only one that is over is
    // recorded.
    if !matches!(reason, VoiceSessionEndReason::ServerLost) {
        record_call(state, conn, session).await?;
    }
    let deleted = diesel::delete(voice_session::table)
        .filter(voice_session::id.eq(session.id))
        .execute(conn)
        .await?;
    if deleted > 0 {
        publish_event(
            state,
            conn,
            EventScope::Channel(session.channel),
            &ServerEvent::VoiceSessionEnded {
                id: session.id,
                channel: session.channel,
                reason,
            },
        )
        .await?;
        publish_event(
            state,
            conn,
            EventScope::Channel(session.channel),
            &ServerEvent::VoiceSession(VoiceSessionEvent::Delete { id: session.id }),
        )
        .await?;
    }
    Ok(())
}

/// Ends every call that has gone `idle_session_seconds` without holding two people at once.
pub(super) async fn reap_idle_sessions(
    state: &GlobalServerContext,
    limit: i64,
) -> crate::Result<usize> {
    let mut conn = state.connection_pool.get().await?;
    let idle = idle_sessions(
        conn.as_mut(),
        state.config.voice.idle_session_seconds,
        limit,
    )
    .await?;
    let found = idle.len();
    // Each call ends in a transaction of its own, so one that fails leaves the others ended.
    for session in idle {
        info!(
            session = session.id.0.to_string(),
            "ending a call that has been alone for the idle limit"
        );
        conn.transaction(|conn| {
            let session = &session;
            async move {
                end_session(state, conn.as_mut(), session, VoiceSessionEndReason::Idle).await
            }
            .scope_boxed()
        })
        .await?;
    }
    Ok(found)
}

/// At most `limit` calls alone for `idle_seconds`, the longest alone first.
async fn idle_sessions(
    conn: &mut AsyncPgConnection,
    idle_seconds: u64,
    limit: i64,
) -> crate::Result<Vec<VoiceSession>> {
    // `voice_session_alone_since` bounds it. The cutoff is the database's clock, the one clock
    // whichever API server runs the reaper.
    Ok(diesel::sql_query(format!(
        "SELECT {VOICE_SESSION_COLUMNS} FROM voice_session s \
         WHERE s.alone_since < now() - make_interval(secs => $1) \
         ORDER BY s.alone_since LIMIT $2"
    ))
    .bind::<diesel::sql_types::Double, _>(idle_seconds as f64)
    .bind::<diesel::sql_types::BigInt, _>(limit)
    .load(conn)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing. Calls alone on either side of the limit, and
    /// one with company, longest alone first.
    #[tokio::test]
    async fn calls_alone_past_the_limit_are_found_longest_alone_first() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let (community, server) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        let mut setup = format!(
            "INSERT INTO community (id, name) VALUES ('{community}', 'c');
             INSERT INTO voice_server (id, name, url, capacity, created_at, last_report_at)
                 VALUES ('{server}', '{server}', 'https://voice.example.org', 5, now(), now());"
        );
        let alone = [
            "now() - interval '3601 seconds'",
            "now() - interval '3599 seconds'",
            "NULL",
            "now() - interval '2 days'",
        ];
        let mut made = Vec::new();
        for (index, since) in alone.into_iter().enumerate() {
            let (channel, session) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
            setup.push_str(&format!(
                "INSERT INTO channel (id, community, name, ty, sort_index)
                     VALUES ('{channel}', '{community}', 'v', 'voice', {index});
                 INSERT INTO voice_session
                     (id, channel, voice_server, created_at, alone_since, had_company)
                     VALUES ('{session}', '{channel}', '{server}', now(), {since}, false);"
            ));
            made.push(session);
        }
        conn.batch_execute(&setup).await.unwrap();
        let found: Vec<uuid::Uuid> = idle_sessions(&mut conn, 3600, 10_000)
            .await
            .unwrap()
            .into_iter()
            .map(|session| session.id.0)
            .filter(|id| made.contains(id))
            .collect();
        assert_eq!(found, vec![made[3], made[0]]);
    }

    #[test]
    fn a_reported_call_replaces_a_recorded_one_only_where_that_one_is_lost() {
        let (a, b) = (VoiceServerId::new(), VoiceServerId::new());
        // The same server's room, lost to a restart, whether or not it reports.
        assert!(replaces(a, a, true));
        assert!(replaces(a, a, false));
        // Another server that stopped reporting.
        assert!(replaces(a, b, false));
        // Another server that still reports: the reported room is the second call.
        assert!(!replaces(a, b, true));
    }

    /// Event publishing onto a bus held in the test.
    struct TestBus {
        bus: aspen_bus::Bus,
        homes: crate::events::ChannelHomes,
    }

    impl TestBus {
        /// A bus in memory, holding the event stream.
        async fn new() -> Self {
            let state = TestBus {
                bus: aspen_bus::Bus::Memory(aspen_bus::Memory::new(None)),
                homes: crate::events::channel_homes(),
            };
            state
                .bus
                .create_or_update_stream(crate::event_feed::stream_config(64 << 20))
                .await
                .unwrap();
            state
        }

        /// Every event the stream holds, in order.
        async fn published(&self) -> Vec<serde_json::Value> {
            use futures_util::StreamExt;
            let (mut read, held) = self
                .bus
                .ordered(
                    crate::ASPEN_NATS_STREAM_NAME,
                    aspen_bus::Start::BySequence(0),
                )
                .await
                .unwrap();
            let mut published = Vec::new();
            for _ in 0..held {
                let message = read.next().await.unwrap().unwrap();
                published.push(serde_json::from_slice(&message.payload).unwrap());
            }
            published
        }
    }

    impl Publishing for TestBus {
        fn bus(&self) -> &aspen_bus::Bus {
            &self.bus
        }

        fn channel_homes(&self) -> &crate::events::ChannelHomes {
            &self.homes
        }
    }

    /// Ending a call of many people deletes them all and publishes the session's end and
    /// `delete` alone, none for its participants. Runs against the database `DATABASE_URL`
    /// names, inside a transaction that is never committed; without one it checks nothing.
    #[tokio::test]
    async fn ending_a_call_announces_the_session_and_none_of_its_people() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        const PEOPLE: usize = 40;
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let (community, channel, server, session) = (
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        );
        let mut setup = format!(
            "INSERT INTO community (id, name) VALUES ('{community}', 'c');
             INSERT INTO channel (id, community, name, ty, sort_index)
                 VALUES ('{channel}', '{community}', 'v', 'voice', 0);
             INSERT INTO voice_server (id, name, url, capacity, created_at)
                 VALUES ('{server}', '{server}', 'https://voice.example.org', 500, now());
             INSERT INTO voice_session (id, channel, voice_server, created_at, had_company)
                 VALUES ('{session}', '{channel}', '{server}', now(), true);"
        );
        for _ in 0..PEOPLE {
            let user = uuid::Uuid::now_v7();
            setup.push_str(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                     VALUES ('{user}', '{user}', '', now(), now());
                 INSERT INTO voice_participant (session, "user", joined_at)
                     VALUES ('{session}', '{user}', now());"#
            ));
        }
        conn.batch_execute(&setup).await.unwrap();
        let state = TestBus::new().await;
        let recorded = find_session(&mut conn, VoiceSessionId::from(session))
            .await
            .unwrap()
            .unwrap();
        let present = |conn: &mut AsyncPgConnection| {
            voice_participant::table
                .filter(voice_participant::session.eq(VoiceSessionId::from(session)))
                .count()
                .get_result::<i64>(conn)
        };
        assert_eq!(present(&mut conn).await.unwrap(), PEOPLE as i64);
        end_session(
            &state,
            &mut conn,
            &recorded,
            VoiceSessionEndReason::ServerLost,
        )
        .await
        .unwrap();
        assert_eq!(present(&mut conn).await.unwrap(), 0);
        assert!(
            find_session(&mut conn, VoiceSessionId::from(session))
                .await
                .unwrap()
                .is_none()
        );
        let published: Vec<String> = state
            .published()
            .await
            .iter()
            .map(|event| {
                format!(
                    "{} {}",
                    event["serverEvent"].as_str().unwrap_or_default(),
                    event["type"].as_str().unwrap_or_default()
                )
            })
            .collect();
        assert_eq!(published, ["voiceSessionEnded ", "voiceSession delete"]);
    }

    /// What `published` held of each event: its kind (`serverEvent`, and `type` where the event
    /// is a record's), and its `user` and `speaking`.
    fn speaking_events(published: &[serde_json::Value]) -> Vec<(String, String, bool)> {
        published
            .iter()
            .map(|event| {
                let kind = event["serverEvent"].as_str().unwrap_or_default();
                let kind = match event["type"].as_str() {
                    Some(ty) => format!("{kind} {ty}"),
                    None => kind.to_owned(),
                };
                let user = event["user"].as_str().unwrap_or_default().to_owned();
                (kind, user, event["speaking"].as_bool().unwrap())
            })
            .collect()
    }

    /// A speaking change about a call whose `sessionStarted` and `participantJoined` are still
    /// on their way, in another lane, is kept, and the join takes it; the next change is recorded
    /// and announced. A speaking change kept from another server, or kept too long, does not
    /// count; and once the call is recorded, another server's word about it is refused, the
    /// miss before not having been remembered. Runs against the database `DATABASE_URL` names,
    /// inside a transaction that is never committed; without one it checks nothing.
    #[tokio::test]
    async fn speaking_before_the_join_is_recorded_with_it() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let (community, channel, server, session) = (
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        );
        let (early, foreign, stale) = (
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        );
        let mut setup = format!(
            "INSERT INTO community (id, name) VALUES ('{community}', 'c');
             INSERT INTO channel (id, community, name, ty, sort_index)
                 VALUES ('{channel}', '{community}', 'v', 'voice', 0);
             INSERT INTO voice_server (id, name, url, capacity, created_at)
                 VALUES ('{server}', '{server}', 'https://voice.example.org', 5, now());"
        );
        for user in [early, foreign, stale] {
            setup.push_str(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                     VALUES ('{user}', '{user}', '', now(), now());"#
            ));
        }
        conn.batch_execute(&setup).await.unwrap();
        let state = TestBus::new().await;
        let homes = SessionHomes::default();
        let from = VoiceServerId::from(server);
        let report = |user, speaking| VoiceReport::Speaking {
            session,
            channel,
            user,
            speaking,
        };
        let seat = |user| Seat {
            session: VoiceSessionId::from(session),
            user: UserId::from(user),
            server: from,
            channel: ChannelId::from(channel),
        };

        assert!(
            reported_by(&homes, &mut conn, &report(early, true), from)
                .await
                .unwrap()
        );
        apply_speaking(&state, &mut conn, seat(early), true)
            .await
            .unwrap();
        assert_eq!(state.published().await, Vec::<serde_json::Value>::new());

        conn.batch_execute(&format!(
            "INSERT INTO voice_session (id, channel, voice_server, created_at, had_company)
                 VALUES ('{session}', '{channel}', '{server}', now(), false);
             INSERT INTO voice_speaking_early (session, \"user\", voice_server, channel, speaking)
                 VALUES ('{session}', '{foreign}', '{}', '{channel}', true);
             INSERT INTO voice_speaking_early
                     (session, \"user\", voice_server, channel, speaking, reported_at)
                 VALUES ('{session}', '{stale}', '{server}', '{channel}', true,
                         now() - interval '61 seconds');",
            uuid::Uuid::now_v7()
        ))
        .await
        .unwrap();
        let recorded = find_session(&mut conn, VoiceSessionId::from(session))
            .await
            .unwrap()
            .unwrap();
        for user in [early, foreign, stale] {
            let joined = ParticipantSnapshot {
                user,
                muted: false,
                deafened: false,
                held: false,
                sharing_screen: false,
                sign_in: None,
            };
            let row = insert_participant(&state, &mut conn, &recorded, &joined)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.speaking, user == early);
        }
        let kept: i64 = aspen_schema::voice_speaking_early::table
            .filter(aspen_schema::voice_speaking_early::session.eq(VoiceSessionId::from(session)))
            .count()
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(kept, 0, "a join takes what was kept for it, counted or not");

        assert!(
            reported_by(&homes, &mut conn, &report(early, false), from)
                .await
                .unwrap()
        );
        apply_speaking(&state, &mut conn, seat(early), false)
            .await
            .unwrap();
        // Delivered again, it changes nothing more.
        apply_speaking(&state, &mut conn, seat(early), false)
            .await
            .unwrap();
        let (early, foreign, stale) = (early.to_string(), foreign.to_string(), stale.to_string());
        assert_eq!(
            speaking_events(&state.published().await),
            [
                ("voiceParticipant create".to_owned(), early.clone(), true),
                ("voiceParticipant create".to_owned(), foreign, false),
                ("voiceParticipant create".to_owned(), stale, false),
                ("voiceParticipant update".to_owned(), early.clone(), false),
                ("voiceSpeaking".to_owned(), early, false),
            ]
        );
        // Another server's word about the call is not believed, now that it is known.
        assert!(
            !reported_by(
                &homes,
                &mut conn,
                &report(uuid::Uuid::now_v7(), true),
                VoiceServerId::new()
            )
            .await
            .unwrap()
        );
    }

    /// The reaper deletes speaking changes kept past `EARLY_SPEAKING_KEPT`, and no others. Runs
    /// against the database `DATABASE_URL` names, inside a transaction that is never committed;
    /// without one it checks nothing.
    #[tokio::test]
    async fn speaking_changes_kept_too_long_are_cleared() {
        use aspen_schema::voice_speaking_early as early;
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let (session, server, channel) = (
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        );
        let (fresh, old) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        conn.batch_execute(&format!(
            r#"INSERT INTO voice_speaking_early
                   (session, "user", voice_server, channel, speaking, reported_at)
               VALUES ('{session}', '{fresh}', '{server}', '{channel}', true,
                       now() - interval '59 seconds'),
                      ('{session}', '{old}', '{server}', '{channel}', true,
                       now() - interval '61 seconds');"#
        ))
        .await
        .unwrap();
        assert!(clear_early_speaking(&mut conn, 1_000).await.unwrap() >= 1);
        let left: Vec<UserId> = early::table
            .select(early::user)
            .filter(early::session.eq(VoiceSessionId::from(session)))
            .load(&mut conn)
            .await
            .unwrap();
        assert_eq!(left, [UserId::from(fresh)]);
    }
}
