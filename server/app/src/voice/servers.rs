//! The registry of voice servers, the join offers that choose among them, the failure reports
//! that suspend one, and the reaping of calls on servers that stopped reporting.

use super::probe::Probed;
use super::sessions::{end_session, session_on_channel};
use super::{
    OptionalNotFound, VOICE_SESSION_COLUMNS, VoiceServer, VoiceServerChangeset, VoiceSession,
};
use crate::channel::ChannelType;
use crate::context::GlobalServerContext;
use crate::events::Publishing;
use crate::permissions::{ChannelAccess, Permissions, channel_access};
use crate::t;
use crate::user::UserPg;
use crate::{ChannelId, UserId, VoiceServerId};
use aspen_ephemeral::{Expiry, Pipeline};
use aspen_schema::{channel, voice_server, voice_server_failure, voice_session};
use aspen_wire::message_enum;
use aspen_wire::voice::VoiceSessionEndReason;
use chrono::{DateTime, Duration, Utc};
use diesel::{
    BoolExpressionMethods, ExpressionMethods, Insertable, QueryDsl, Queryable, Selectable,
    SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use tracing::warn;
use uuid::Uuid;
use voice_protocol::token::{Grants, JoinClaims, sign};

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = voice_server_failure)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct VoiceServerFailure {
    voice_server: VoiceServerId,
    user: UserId,
    reported_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------------------------
// Registry

pub async fn list_servers(state: &GlobalServerContext) -> crate::Result<Vec<VoiceServer>> {
    list_servers_in(state.connection_pool.get().await?.as_mut()).await
}

/// Whether `server` is a registered voice server's id.
pub(super) async fn is_registered(
    state: &GlobalServerContext,
    server: VoiceServerId,
) -> crate::Result<bool> {
    let mut conn = state.connection_pool.get().await?;
    Ok(diesel::select(diesel::dsl::exists(
        voice_server::table.filter(voice_server::id.eq(server)),
    ))
    .get_result(conn.as_mut())
    .await?)
}

/// Every registered server, by name.
pub async fn list_servers_in(conn: &mut AsyncPgConnection) -> crate::Result<Vec<VoiceServer>> {
    Ok(voice_server::table
        .select(VoiceServer::as_select())
        .order(voice_server::name)
        .load(conn)
        .await?)
}

/// Refuses a voice server address that is not `http` or `https`, or not `https` where
/// `public_url` is or where the voice server is not on this machine: a page loaded over `https`
/// may not open an unencrypted WebSocket, and the join token and media keys would cross the
/// network readable.
pub fn check_url(config: &crate::aspen_config::AspenConfig, url: &str) -> crate::Result<()> {
    check_url_at(config.public_url.starts_with("https:"), url)
}

fn check_url_at(deployment_https: bool, url: &str) -> crate::Result<()> {
    let parsed = url::Url::parse(url)
        .ok()
        .filter(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.has_host());
    let Some(parsed) = parsed else {
        return Err(crate::Error::Validation(t!("voiceServerUrlInvalid")));
    };
    if parsed.scheme() == "https" {
        return Ok(());
    }
    if deployment_https {
        return Err(crate::Error::Validation(t!("voiceServerUrlInsecure")));
    }
    if !parsed
        .host()
        .is_some_and(|host| crate::aspen_config::is_loopback_host(&host))
    {
        return Err(crate::Error::Validation(t!("voiceServerUrlPlainElsewhere")));
    }
    Ok(())
}

pub async fn create_server(
    state: &GlobalServerContext,
    name: String,
    url: String,
    capacity: i32,
) -> crate::Result<VoiceServer> {
    create_server_in(
        &state.config,
        state.connection_pool.get().await?.as_mut(),
        VoiceServerId::new(),
        name,
        url,
        capacity,
    )
    .await
}

/// Registers a server as `id`, enabled, at an address [`check_url`] allows. A name or an id
/// already taken is a unique violation.
pub async fn create_server_in(
    config: &crate::aspen_config::AspenConfig,
    conn: &mut AsyncPgConnection,
    id: VoiceServerId,
    name: String,
    url: String,
    capacity: i32,
) -> crate::Result<VoiceServer> {
    check_url(config, &url)?;
    let row = VoiceServer {
        id,
        name,
        url,
        capacity,
        enabled: true,
        created_at: Utc::now(),
        last_report_at: None,
        reported_participants: 0,
        suspended_until: None,
        lost_at_report: None,
    };
    diesel::insert_into(voice_server::table)
        .values(&row)
        .execute(conn)
        .await?;
    Ok(row)
}

pub async fn update_server(
    state: &GlobalServerContext,
    id: VoiceServerId,
    changes: VoiceServerChangeset,
) -> crate::Result<VoiceServer> {
    update_server_in(
        &state.config,
        state.connection_pool.get().await?.as_mut(),
        id,
        changes,
    )
    .await
}

/// Changes a server, or with no change given answers it as it stands. Enabling or disabling
/// it is an operator's decision, which lifts any suspension for failures, and enabling it also
/// forgets the failures that led to one. A new address must be one [`check_url`] allows.
pub async fn update_server_in(
    config: &crate::aspen_config::AspenConfig,
    conn: &mut AsyncPgConnection,
    id: VoiceServerId,
    changes: VoiceServerChangeset,
) -> crate::Result<VoiceServer> {
    if let Some(url) = &changes.url {
        check_url(config, url)?;
    }
    let VoiceServerChangeset {
        name,
        url,
        capacity,
        enabled,
    } = &changes;
    // A change of nothing is a statement diesel will not build; it leaves the server as it is.
    let unchanged = name.is_none() && url.is_none() && capacity.is_none() && enabled.is_none();
    let enabled = *enabled;
    conn.transaction(|conn| {
        async move {
            if unchanged {
                return Ok(voice_server::table
                    .select(VoiceServer::as_select())
                    .filter(voice_server::id.eq(id))
                    .first(conn)
                    .await?);
            }
            let mut updated: VoiceServer = diesel::update(voice_server::table)
                .filter(voice_server::id.eq(id))
                .set(changes)
                .returning(VoiceServer::as_select())
                .get_result(conn)
                .await?;
            if let Some(enabled) = enabled {
                updated = diesel::update(voice_server::table)
                    .filter(voice_server::id.eq(id))
                    .set(voice_server::suspended_until.eq(None::<DateTime<Utc>>))
                    .returning(VoiceServer::as_select())
                    .get_result(conn)
                    .await?;
                if enabled {
                    diesel::delete(voice_server_failure::table)
                        .filter(voice_server_failure::voice_server.eq(id))
                        .execute(conn)
                        .await?;
                }
            }
            Ok(updated)
        }
        .scope_boxed()
    })
    .await
}

/// Removes a server. Its sessions go with it, so their participants are told to leave.
pub async fn delete_server(state: &GlobalServerContext, id: VoiceServerId) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    let removed = conn
        .transaction(|conn| {
            async move {
                let sessions: Vec<VoiceSession> = voice_session::table
                    .select(VoiceSession::as_select())
                    .filter(voice_session::voice_server.eq(id))
                    .load(conn.as_mut())
                    .await?;
                for session in sessions {
                    end_session(
                        state,
                        conn.as_mut(),
                        &session,
                        VoiceSessionEndReason::ServerRemoved,
                    )
                    .await?;
                }
                let deleted = diesel::delete(voice_server::table)
                    .filter(voice_server::id.eq(id))
                    .execute(conn.as_mut())
                    .await?;
                if deleted == 0 {
                    return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
                }
                Ok(())
            }
            .scope_boxed()
        })
        .await;
    if removed.is_ok() {
        super::reports::forget_server(state, id).await;
    }
    removed
}

/// Removes a server that holds no calls, for the terminal, which cannot end calls since that
/// records them as each server does. One that holds calls is a conflict: disabling it lets them
/// end without new ones starting there, and the dashboard removes it at once, ending them.
pub async fn delete_idle_server(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    id: VoiceServerId,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            let calls: i64 = voice_session::table
                .filter(voice_session::voice_server.eq(id))
                .count()
                .get_result(conn)
                .await?;
            if calls > 0 {
                return Err(crate::Error::Conflict(t!(
                    "voiceServerHoldsCalls",
                    calls = calls
                )));
            }
            let deleted = diesel::delete(voice_server::table)
                .filter(voice_server::id.eq(id))
                .execute(conn)
                .await?;
            if deleted == 0 {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await?;
    super::reports::forget_server(state, id).await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Joining

/// What a client needs to join a channel's call.
pub struct JoinOffer {
    /// The call already in progress, if any; then `candidates` is its server alone.
    pub session: Option<message_enum::VoiceSession>,
    /// The servers to try, in no particular order; the client sorts them by its own latency.
    pub candidates: Vec<VoiceServer>,
    pub token: String,
    pub expires_at: DateTime<Utc>,
    /// What the token lets them send, which the voice server enforces.
    pub speak: bool,
    pub share_screen: bool,
    pub transfer_files: bool,
    pub camera: bool,
    /// Whether a moderator's mute of them stands in the channel's community
    /// (`super::mutes`), which the token carries so they join muted.
    pub server_muted: bool,
    /// `offer_silence_seconds`: how long a client that could not reach a server still found
    /// answering waits before asking again.
    pub offer_silence_seconds: u64,
}

/// Whether a server is offered to a joiner: enabled, not suspended, with room, and heard from
/// within the silence limit. A server that has never reported is one that has not started, so
/// it is not offered; a voice server reports its load the moment it starts.
fn accepts_sessions(server: &VoiceServer, now: DateTime<Utc>, offer_silence: Duration) -> bool {
    server.enabled
        && !suspended(server, now)
        && server.reported_participants < server.capacity
        && reporting(server, now, offer_silence)
}

/// Whether a server is suspended for failures at `now`.
fn suspended(server: &VoiceServer, now: DateTime<Utc>) -> bool {
    server.suspended_until.is_some_and(|until| until > now)
}

/// Whether a server has reported within `offer_silence`, and since it was last found lost
/// (`probe`): one that has not is probably down.
pub(super) fn reporting(server: &VoiceServer, now: DateTime<Utc>, offer_silence: Duration) -> bool {
    reported_since(
        server.last_report_at,
        server.lost_at_report,
        now,
        offer_silence,
    )
}

/// [`reporting`], of a server's `last_report_at` and `lost_at_report`, which are both the
/// report stream's times.
pub(crate) fn reported_since(
    last_report_at: Option<DateTime<Utc>>,
    lost_at_report: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    offer_silence: Duration,
) -> bool {
    last_report_at
        .is_some_and(|at| now - at <= offer_silence && lost_at_report.is_none_or(|lost| at > lost))
}

/// How long a server may go without reporting before it counts as down (`offer_silence_seconds`).
pub(crate) fn offer_silence(state: &GlobalServerContext) -> Duration {
    Duration::seconds(i64::try_from(state.config.voice.offer_silence_seconds).unwrap_or(60))
}

/// At most `limit` of `servers`, chosen at random. The choice is where a preference for
/// servers near the user would go once the deployment has one.
fn pick_candidates(mut servers: Vec<VoiceServer>, limit: usize) -> Vec<VoiceServer> {
    servers.shuffle(&mut rand::rng());
    servers.truncate(limit);
    servers
}

/// What a client needs to join `channel_id`'s call. `unreachable` is a server the caller says
/// it could not reach: the channel's call's, or one it was offered lately. It is probed
/// (`probe`), and when it does not answer it is found lost, so this offer, like every later
/// one, ends its call and names other servers.
pub async fn join_offer(
    state: &GlobalServerContext,
    caller: &crate::two_factor::Caller,
    channel_id: ChannelId,
    unreachable: Option<VoiceServerId>,
) -> crate::Result<JoinOffer> {
    let user = caller.user;
    let mut conn = state.connection_pool.get().await?;
    let ty: ChannelType = channel::table
        .select(channel::ty)
        .filter(
            channel::id
                .eq(channel_id)
                .and(channel::deleted_at.is_null()),
        )
        .first(conn.as_mut())
        .await?;
    // A DM's or group DM's call is its recipients', and, since no one holds a community
    // permission there, no one moderates it.
    if !matches!(
        ty,
        ChannelType::Voice | ChannelType::Dm | ChannelType::GroupDm
    ) {
        return Err(crate::Error::Validation(t!("voiceChannelOnly")));
    }
    let access = channel_access(state, conn.as_mut(), user, channel_id).await?;
    access.require(Permissions::JOIN_VOICE)?;
    let voice = &state.config.voice;
    let now = Utc::now();
    let mut existing = session_on_channel(conn.as_mut(), channel_id).await?;
    if let Some(server) = unreachable {
        let calls_there = existing
            .as_ref()
            .is_some_and(|session| session.voice_server == server);
        if calls_there || was_offered(state, user, server).await {
            // The probe takes up to a couple of seconds, which no connection waits through,
            // and the channel's call may have changed by its end.
            drop(conn);
            check_unreachable(state, server).await?;
            conn = state.connection_pool.get().await?;
            existing = session_on_channel(conn.as_mut(), channel_id).await?;
        }
    }
    let silence = offer_silence(state);
    // A call on a server that has gone silent is not one the joiner can reach. It is ended as
    // lost here, by the first to try joining, rather than left on record (showing its people
    // in it, and taking the commands no one hears) until the reaper's `session_silence_seconds`
    // or a new server's report ends it: its people are sent to rejoin, this joiner is offered
    // fresh servers, and the session the new server starts carries the call on
    // (`note_carried`).
    let reachable = match existing {
        Some(session) => {
            let server: VoiceServer = voice_server::table
                .select(VoiceServer::as_select())
                .filter(voice_server::id.eq(session.voice_server))
                .first(conn.as_mut())
                .await?;
            if reporting(&server, now, silence) {
                Some((session, server))
            } else {
                warn!(
                    session = session.id.0.to_string(),
                    server = server.id.0.to_string(),
                    "ending a call whose voice server stopped reporting, as someone joins its channel"
                );
                conn.transaction(|conn| {
                    let session = &session;
                    async move {
                        end_session(
                            state,
                            conn.as_mut(),
                            session,
                            VoiceSessionEndReason::ServerLost,
                        )
                        .await
                    }
                    .scope_boxed()
                })
                .await?;
                note_carried(state, &session).await;
                None
            }
        }
        None => None,
    };
    let (session, candidates) = match reachable {
        Some((session, server)) => (
            Some(message_enum::VoiceSession::from(&session)),
            vec![server],
        ),
        None => {
            let servers: Vec<VoiceServer> = voice_server::table
                .select(VoiceServer::as_select())
                .filter(voice_server::enabled.eq(true))
                .load(conn.as_mut())
                .await?;
            let open: Vec<VoiceServer> = servers
                .into_iter()
                .filter(|server| accepts_sessions(server, now, silence))
                .collect();
            (None, pick_candidates(open, voice.candidate_limit))
        }
    };
    if candidates.is_empty() {
        return Err(crate::Error::Validation(t!("voiceNoServers")));
    }
    let expires_at =
        now + Duration::seconds(i64::try_from(voice.join_token_ttl_seconds).unwrap_or(60));
    note_offered(state, user, channel_id, &candidates).await;
    let Grants {
        speak,
        share_screen,
        camera,
        transfer_files,
    } = grants_of(state.settings().file_transfers, &access);
    let server_muted = match access.community.as_ref() {
        Some(community) => super::mutes::is_muted(conn.as_mut(), community.community, user).await?,
        None => false,
    };
    // Joining its call shows the community's members the joiner is about.
    if let Some(community) = access.community.as_ref().filter(|c| c.member) {
        crate::presence_upkeep::seen_in(conn.as_mut(), user, community.community).await;
    }
    let claims = JoinClaims {
        user: user.0,
        channel: channel_id.0,
        servers: candidates.iter().map(|server| server.id.0).collect(),
        expires_at: expires_at.timestamp(),
        nonce: Uuid::now_v7(),
        speak,
        share_screen,
        transfer_files,
        camera,
        sign_in: caller.sign_in_held(),
        server_muted,
    };
    Ok(JoinOffer {
        session,
        candidates,
        token: sign(&claims, state.join_token_key.key())
            .map_err(|_| crate::Error::JoinTokenUnsigned)?,
        expires_at,
        speak,
        share_screen,
        transfer_files,
        camera,
        server_muted,
        offer_silence_seconds: voice.offer_silence_seconds,
    })
}

/// Probes `server`, which a client says it could not reach, unless it already counts as
/// silent. One that does not answer is found lost: its `last_report_at` is kept as
/// `lost_at_report`, so it counts as silent (`reporting`), is offered to no one, and has its
/// calls ended, by the next offer for each channel or the reaper, until it reports again. One
/// that answers, or a probe this server could not send, changes nothing.
async fn check_unreachable(
    state: &GlobalServerContext,
    server: VoiceServerId,
) -> crate::Result<()> {
    let row: Option<VoiceServer> = {
        let mut conn = state.connection_pool.get().await?;
        voice_server::table
            .select(VoiceServer::as_select())
            .filter(voice_server::id.eq(server))
            .first(conn.as_mut())
            .await
            .optional_not_found()?
    };
    let Some(row) = row else {
        return Ok(());
    };
    if !reporting(&row, Utc::now(), offer_silence(state)) {
        return Ok(());
    }
    match super::probe::probe(&state.bus, &state.voice_probes, server).await {
        Probed::Answered | Probed::Unknown => Ok(()),
        Probed::Unanswered => {
            warn!(
                server = server.0.to_string(),
                "a voice server a client could not reach did not answer its probes; it is offered no more, and its calls end, until it reports again"
            );
            let mut conn = state.connection_pool.get().await?;
            diesel::update(voice_server::table)
                .filter(voice_server::id.eq(server))
                .set(voice_server::lost_at_report.eq(voice_server::last_report_at))
                .execute(conn.as_mut())
                .await?;
            Ok(())
        }
    }
}

/// What someone with `access` to a channel may do in its call besides listen and watch, where
/// the deployment setting `file_transfers` is `file_transfers`.
pub(super) fn grants_of(file_transfers: bool, access: &ChannelAccess) -> Grants {
    Grants {
        speak: access.has(Permissions::SPEAK),
        share_screen: access.has(Permissions::SHARE_SCREEN),
        camera: access.has(Permissions::USE_CAMERA),
        transfer_files: file_transfers && access.has(Permissions::TRANSFER_FILES),
    }
}

// ---------------------------------------------------------------------------------------------
// Failure reports

/// How long after its join token expires a failure report from someone offered a server still
/// counts against it: the client reports each candidate as it gives up on it, within the
/// token's lifetime, and the margin covers the report's own trip.
const OFFER_REPORT_GRACE_SECONDS: u64 = 60;

/// The Valkey key saying `user` was recently offered `server`.
fn offered_key(server: VoiceServerId, user: UserId) -> String {
    format!("voice_offered:{}:{}", server.0, user.0)
}

/// How long after its join token expires a voice server's report of a call it was offered for
/// is still believed (`offered_for`): a report comes within seconds of the join, and the margin
/// covers one held up by an outage of the report link and repaired by a snapshot.
const JOIN_REPORT_GRACE_SECONDS: u64 = 10 * 60;

/// The Valkey key saying `user` was recently offered `server` for a call in `channel`, or with
/// no user that anyone was.
fn offered_for_key(server: VoiceServerId, channel: ChannelId, user: Option<UserId>) -> String {
    match user {
        Some(user) => format!("voice_offered_for:{}:{}:{}", server.0, channel.0, user.0),
        None => format!("voice_offered_for:{}:{}", server.0, channel.0),
    }
}

/// Notes that `user` was offered `servers` for a call in `channel`: their failure reports about
/// those servers count, and a server's report of a call in that channel, or of them joining it,
/// is believed (`offered_for`). A Valkey outage is logged and the offer goes ahead; failure
/// reports from it then count for nothing, which leaves servers enabled rather than letting
/// anyone disable them, and the join reports are believed as `offered_for` says.
async fn note_offered(
    state: &GlobalServerContext,
    user: UserId,
    channel: ChannelId,
    servers: &[VoiceServer],
) {
    let token_ttl = state.config.voice.join_token_ttl_seconds;
    let seconds = |grace: u64| i64::try_from(token_ttl.saturating_add(grace)).unwrap_or(i64::MAX);
    let (failures, joins) = (
        seconds(OFFER_REPORT_GRACE_SECONDS),
        seconds(JOIN_REPORT_GRACE_SECONDS),
    );
    let mut pipeline = Pipeline::new();
    for server in servers {
        for (key, ttl) in [
            (offered_key(server.id, user), failures),
            (offered_for_key(server.id, channel, Some(user)), joins),
            (offered_for_key(server.id, channel, None), joins),
        ] {
            pipeline.set(key, 1, Some(Expiry::Seconds(ttl)), None);
        }
    }
    if let Err(e) = state.ephemeral.run(pipeline).await {
        warn!(error = %e, "could not note the voice servers offered to a joiner");
    }
}

/// Whether `server` was offered for a call in `channel` (to `user`, or with no user to anyone)
/// recently enough that its report of that call, or of `user` joining it, is believed: a voice
/// server reports only calls and joins the API server sent people to it for, so one taken over
/// cannot make up a call in a channel, or someone in one, to ring a DM or show a call that is
/// not there. A Valkey outage is logged and believes the report, so calls go on through it.
pub(super) async fn offered_for(
    state: &GlobalServerContext,
    server: VoiceServerId,
    channel: ChannelId,
    user: Option<UserId>,
) -> bool {
    match state
        .ephemeral
        .exists(&offered_for_key(server, channel, user))
        .await
    {
        Ok(found) => found,
        Err(e) => {
            warn!(error = %e, "could not read whether a voice server was offered for a call");
            true
        }
    }
}

/// Whether `user` was offered `server` recently enough for their report about it to count. A
/// Valkey outage counts as not offered.
async fn was_offered(state: &GlobalServerContext, user: UserId, server: VoiceServerId) -> bool {
    match state.ephemeral.exists(&offered_key(server, user)).await {
        Ok(found) => found,
        Err(e) => {
            warn!(error = %e, "could not read whether a voice server was offered to a reporter");
            false
        }
    }
}

/// What a call ended as lost with its voice server ([`join_offer`]) passes to the session that
/// carries it on: its start, its starter, and whether it has had company, so the carried call
/// keeps its record (the history message a DM's call leaves spans the whole of it) and rings no
/// one again. A session `record_session` finds still recorded takes these from its row; one the
/// offer already ended takes them from here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CarriedCall {
    pub created_at: DateTime<Utc>,
    pub started_by: Option<UserId>,
    pub had_company: bool,
}

/// The Valkey key holding what the call lost in `channel` passes on ([`CarriedCall`]).
fn carried_key(channel: ChannelId) -> String {
    format!("voice_carried:{}", channel.0)
}

/// Notes what `lost`, just ended as lost with its server, passes to the session that carries it
/// on, for as long as a report of that session is believed (`JOIN_REPORT_GRACE_SECONDS` past
/// the token's lifetime). A Valkey outage is logged, and the carried call starts afresh.
async fn note_carried(state: &GlobalServerContext, lost: &VoiceSession) {
    let carried = CarriedCall {
        created_at: lost.created_at,
        started_by: lost.started_by,
        had_company: lost.had_company,
    };
    let ttl = i64::try_from(
        state
            .config
            .voice
            .join_token_ttl_seconds
            .saturating_add(JOIN_REPORT_GRACE_SECONDS),
    )
    .unwrap_or(i64::MAX);
    let payload = match serde_json::to_string(&carried) {
        Ok(payload) => payload,
        Err(e) => {
            warn!(error = %e, "could not write what a lost call passes on");
            return;
        }
    };
    let noted = state
        .ephemeral
        .set(
            &carried_key(lost.channel),
            payload,
            Some(Expiry::Seconds(ttl)),
            None,
        )
        .await;
    if let Err(e) = noted {
        warn!(error = %e, "could not note what a lost call passes to the one that carries it on");
    }
}

/// What the call lost in `channel` passes on, if one was ended by an offer lately. It is read
/// and left: the session that takes it is recorded in a transaction that may yet roll back
/// and be tried again, and finds it again then; [`forget_carried`] removes it once that
/// transaction commits. A Valkey outage is logged and answers nothing.
pub(super) async fn carried(
    state: &GlobalServerContext,
    channel: ChannelId,
) -> Option<CarriedCall> {
    let read: aspen_ephemeral::Result<Option<String>> =
        state.ephemeral.get(&carried_key(channel)).await;
    match read {
        Ok(Some(carried)) => match serde_json::from_str(&carried) {
            Ok(carried) => Some(carried),
            Err(e) => {
                warn!(error = %e, "could not read what a lost call passes on");
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            warn!(error = %e, "could not read what a lost call passes on");
            None
        }
    }
}

/// Forgets what the call lost in `channel` passed on, once the session carrying it on is
/// recorded for good, so the next session in the channel does not take it too. A Valkey outage
/// is logged, and it is forgotten when it expires.
pub(super) async fn forget_carried(state: &GlobalServerContext, channel: ChannelId) {
    if let Err(e) = state.ephemeral.del(carried_key(channel)).await {
        warn!(error = %e, "could not forget what a lost call passed on");
    }
}

/// The Valkey key saying `user` joined a call on `server` recently.
fn joined_key(server: VoiceServerId, user: UserId) -> String {
    format!("voice_joined:{}:{}", server.0, user.0)
}

/// Notes that `user` joined a call on `server`, as its report of the join is applied, so that for
/// `failure_window_seconds` their failure reports about it count for nothing: they reached it.
/// A Valkey outage is logged and leaves it unnoted.
pub(super) async fn note_joined(state: &GlobalServerContext, server: VoiceServerId, user: UserId) {
    let ttl = i64::try_from(state.config.voice.failure_window_seconds).unwrap_or(i64::MAX);
    let noted = state
        .ephemeral
        .set(
            &joined_key(server, user),
            1,
            Some(Expiry::Seconds(ttl)),
            None,
        )
        .await;
    if let Err(e) = noted {
        warn!(error = %e, "could not note that someone joined a call on a voice server");
    }
}

/// Whether `user` joined a call on `server` within the failure window. A Valkey outage counts
/// as joined, so that reports then count for nothing rather than for anyone.
async fn joined_there(state: &GlobalServerContext, user: UserId, server: VoiceServerId) -> bool {
    match state.ephemeral.exists(&joined_key(server, user)).await {
        Ok(found) => found,
        Err(e) => {
            warn!(error = %e, "could not read whether a reporter joined a call on a voice server");
            true
        }
    }
}

pub struct FailureOutcome {
    /// Distinct users whose reports about this server count within the window, this one
    /// included when it counted.
    pub failures: u32,
    /// Whether the server is now out of join offers: disabled by an operator, or suspended for
    /// failures.
    pub disabled: bool,
    /// Whether this report counted against the server.
    pub counted: bool,
}

/// Whether `failures` distinct users within the window is enough to suspend a server.
fn should_suspend(failures: u32, threshold: u32) -> bool {
    threshold > 0 && failures >= threshold
}

/// Records that `reporter` could not start a session on the server. A report counts only from
/// one of this deployment's own people (not a bot, whose owner may have many, nor a foreign
/// user, whom another deployment vouches for) who was offered the server in a join offer within
/// the token's lifetime and `OFFER_REPORT_GRACE_SECONDS` and has not joined a call on it within
/// the failure window, so no one can take out a server they were never sent to or reached; any
/// other report is answered with the server's standing and changes nothing. A report counts
/// once per user within the window, at their latest attempt. Once the configured number of
/// distinct users have reported, the server is suspended for `failure_window_seconds`, after
/// which it takes calls again with its failures forgotten (they are all older than the window
/// by then), unless that would leave no other server taking calls: throwaway accounts can then
/// suspend every server but one, never the last.
pub async fn report_failure(
    state: &GlobalServerContext,
    reporter: &UserPg,
    server: VoiceServerId,
) -> crate::Result<FailureOutcome> {
    let voice = &state.config.voice;
    let user = reporter.id;
    let now = Utc::now();
    let counted = !reporter.bot
        && !reporter.system
        && reporter.home_domain.is_none()
        && was_offered(state, user, server).await
        && !joined_there(state, user, server).await;
    let window = Duration::seconds(i64::try_from(voice.failure_window_seconds).unwrap_or(3600));
    let window_start = now - window;
    let silence = offer_silence(state);
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Every server, locked, so two suspensions at once cannot leave none taking calls.
            let servers: Vec<VoiceServer> = voice_server::table
                .select(VoiceServer::as_select())
                .order(voice_server::id)
                .for_update()
                .load(conn.as_mut())
                .await?;
            let target = servers
                .iter()
                .find(|candidate| candidate.id == server)
                .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
            if counted {
                diesel::insert_into(voice_server_failure::table)
                    .values(&VoiceServerFailure {
                        voice_server: server,
                        user,
                        reported_at: now,
                    })
                    .on_conflict((
                        voice_server_failure::voice_server,
                        voice_server_failure::user,
                    ))
                    .do_update()
                    .set(voice_server_failure::reported_at.eq(now))
                    .execute(conn.as_mut())
                    .await?;
            }
            // Failures older than the window count for nothing any more, so they go, and what
            // is left is counted through `voice_server_failure_recent`.
            diesel::delete(
                voice_server_failure::table.filter(
                    voice_server_failure::voice_server
                        .eq(server)
                        .and(voice_server_failure::reported_at.le(window_start)),
                ),
            )
            .execute(conn.as_mut())
            .await?;
            let failures: i64 = voice_server_failure::table
                .filter(
                    voice_server_failure::voice_server
                        .eq(server)
                        .and(voice_server_failure::reported_at.gt(window_start)),
                )
                .count()
                .get_result(conn.as_mut())
                .await?;
            let failures = u32::try_from(failures).unwrap_or(u32::MAX);
            let mut disabled = !target.enabled || suspended(target, now);
            if counted && !disabled && should_suspend(failures, voice.failure_threshold) {
                let others = servers
                    .iter()
                    .filter(|other| other.id != server && accepts_sessions(other, now, silence))
                    .count();
                if others == 0 {
                    warn!(
                        server = server.0.to_string(),
                        failures,
                        "voice server left taking calls despite failures from distinct users: no other server takes calls"
                    );
                } else {
                    diesel::update(voice_server::table)
                        .filter(voice_server::id.eq(server))
                        .set(voice_server::suspended_until.eq(now + window))
                        .execute(conn.as_mut())
                        .await?;
                    warn!(
                        server = server.0.to_string(),
                        failures, "voice server suspended after failures from distinct users"
                    );
                    disabled = true;
                }
            }
            Ok(FailureOutcome {
                failures,
                disabled,
                counted,
            })
        }
        .scope_boxed()
    })
    .await
}

/// Ends every session on a server whose last report is older than `session_silence_seconds`,
/// or that was found lost (`check_unreachable`) and has not reported since. A server that never
/// reported is given that long from the session's start instead. A call someone tries to join
/// sooner is ended by their offer ([`join_offer`]); this catches the rest.
pub(super) async fn reap_silent_servers(
    state: &GlobalServerContext,
    limit: i64,
) -> crate::Result<usize> {
    let mut conn = state.connection_pool.get().await?;
    let stale = silent_sessions(
        conn.as_mut(),
        state.config.voice.session_silence_seconds,
        limit,
    )
    .await?;
    let found = stale.len();
    // Each call ends in a transaction of its own, so one that fails leaves the others ended.
    for session in stale {
        warn!(
            session = session.id.0.to_string(),
            server = session.voice_server.0.to_string(),
            "ending a call whose voice server stopped reporting"
        );
        conn.transaction(|conn| {
            let session = &session;
            async move {
                end_session(
                    state,
                    conn.as_mut(),
                    session,
                    VoiceSessionEndReason::ServerLost,
                )
                .await
            }
            .scope_boxed()
        })
        .await?;
    }
    Ok(found)
}

/// At most `limit` calls on servers silent for `silence_seconds`, or found lost and not heard
/// from since ([`reap_silent_servers`]).
async fn silent_sessions(
    conn: &mut AsyncPgConnection,
    silence_seconds: u64,
    limit: i64,
) -> crate::Result<Vec<VoiceSession>> {
    // One branch per way of being silent, each bounded by the server rows it reads (a few) and
    // `voice_session_voice_server`. The cutoff is the database's clock, the one clock whichever
    // API server runs the reaper.
    Ok(diesel::sql_query(format!(
        "SELECT {VOICE_SESSION_COLUMNS} FROM voice_session s \
           JOIN voice_server v ON v.id = s.voice_server \
           WHERE v.last_report_at < now() - make_interval(secs => $1) \
         UNION \
         SELECT {VOICE_SESSION_COLUMNS} FROM voice_session s \
           JOIN voice_server v ON v.id = s.voice_server \
           WHERE v.last_report_at IS NULL AND s.created_at < now() - make_interval(secs => $1) \
         UNION \
         SELECT {VOICE_SESSION_COLUMNS} FROM voice_session s \
           JOIN voice_server v ON v.id = s.voice_server \
           WHERE v.last_report_at <= v.lost_at_report \
         LIMIT $2"
    ))
    .bind::<diesel::sql_types::Double, _>(silence_seconds as f64)
    .bind::<diesel::sql_types::BigInt, _>(limit)
    .load(conn)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice server is at an https address, or an http one on this machine for an http
    /// deployment.
    #[test]
    fn voice_server_addresses_are_checked() {
        assert!(check_url_at(true, "https://voice-1.example.org").is_ok());
        assert!(check_url_at(true, "http://voice-1.example.org").is_err());
        assert!(check_url_at(true, "http://127.0.0.1:9000").is_err());
        assert!(check_url_at(false, "http://127.0.0.1:9000").is_ok());
        assert!(check_url_at(false, "http://localhost:9000").is_ok());
        assert!(check_url_at(false, "https://192.168.2.220:9443").is_ok());
        assert!(check_url_at(false, "http://192.168.2.220:9001").is_err());
        assert!(check_url_at(false, "http://voice-1.example.org").is_err());
        assert!(check_url_at(false, "wss://voice-1.example.org").is_err());
        assert!(check_url_at(false, "voice-1.example.org").is_err());
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_change_of_nothing_answers_the_server_as_it_stands() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let config: crate::aspen_config::AspenConfig = config::Config::builder()
            .add_source(config::File::from_str(
                "public_url = \"https://chat.example.org\"\ndatabase_url = \"postgres://x\"\n\
                 nats_url = \"nats://x\"\nnats_auth_token = \"t\"\nvalkey_url = \"redis://x\"",
                config::FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let id = VoiceServerId::new();
        conn.batch_execute(&format!(
            "INSERT INTO voice_server (id, name, url, capacity, created_at) \
             VALUES ('{}', 'unchanged', 'https://voice.example.org', 7, now())",
            id.0
        ))
        .await
        .unwrap();
        let nothing = || VoiceServerChangeset {
            name: None,
            url: None,
            capacity: None,
            enabled: None,
        };
        let server = update_server_in(&config, &mut conn, id, nothing())
            .await
            .unwrap();
        assert_eq!((server.name.as_str(), server.capacity), ("unchanged", 7));
        let unknown = update_server_in(&config, &mut conn, VoiceServerId::new(), nothing()).await;
        assert!(matches!(
            unknown,
            Err(crate::Error::Diesel(diesel::result::Error::NotFound))
        ));
        let renamed = VoiceServerChangeset {
            name: Some("renamed".to_string()),
            ..nothing()
        };
        let server = update_server_in(&config, &mut conn, id, renamed)
            .await
            .unwrap();
        assert_eq!(server.name, "renamed");
    }

    fn server(
        enabled: bool,
        load: i32,
        capacity: i32,
        reported: Option<DateTime<Utc>>,
    ) -> VoiceServer {
        VoiceServer {
            id: VoiceServerId::new(),
            name: "s".to_string(),
            url: "https://voice.example.org".to_string(),
            capacity,
            enabled,
            created_at: Utc::now(),
            last_report_at: reported,
            reported_participants: load,
            suspended_until: None,
            lost_at_report: None,
        }
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing. Each way of being silent is found, on either
    /// side of the cutoff, and a server heard from since it was found lost is not.
    #[tokio::test]
    async fn the_calls_of_silent_and_lost_servers_are_found() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let community = Uuid::now_v7();
        let mut setup = format!("INSERT INTO community (id, name) VALUES ('{community}', 'c');");
        // (last report, found lost at, the call's start, whether it is found)
        let cases = [
            ("now() - interval '901 seconds'", "NULL", "now()", true),
            ("now() - interval '899 seconds'", "NULL", "now()", false),
            ("NULL", "NULL", "now() - interval '901 seconds'", true),
            ("NULL", "NULL", "now() - interval '899 seconds'", false),
            ("now()", "now()", "now()", true),
            ("now()", "now() - interval '1 second'", "now()", false),
        ];
        let mut expected = Vec::new();
        let mut made = Vec::new();
        for (index, (reported, lost, started, found)) in cases.into_iter().enumerate() {
            let (channel, server, session) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
            setup.push_str(&format!(
                "INSERT INTO channel (id, community, name, ty, sort_index)
                     VALUES ('{channel}', '{community}', 'v', 'voice', {index});
                 INSERT INTO voice_server
                     (id, name, url, capacity, created_at, last_report_at, lost_at_report)
                     VALUES ('{server}', '{server}', 'https://voice.example.org', 5, now(),
                             {reported}, {lost});
                 INSERT INTO voice_session (id, channel, voice_server, created_at, had_company)
                     VALUES ('{session}', '{channel}', '{server}', {started}, true);"
            ));
            made.push(session);
            if found {
                expected.push(session);
            }
        }
        conn.batch_execute(&setup).await.unwrap();
        let mut found: Vec<Uuid> = silent_sessions(&mut conn, 900, 10_000)
            .await
            .unwrap()
            .into_iter()
            .map(|session| session.id.0)
            .filter(|id| made.contains(id))
            .collect();
        found.sort();
        expected.sort();
        assert_eq!(found, expected);
    }

    /// Found lost at its last report, a server counts as silent however recent that report,
    /// and reporting again from the next one.
    #[test]
    fn a_server_found_lost_is_silent_until_it_reports_again() {
        let now = Utc::now();
        let silence = Duration::seconds(60);
        let reported = now - Duration::seconds(5);
        let mut lost = server(true, 0, 10, Some(reported));
        assert!(reporting(&lost, now, silence));
        lost.lost_at_report = Some(reported);
        assert!(!reporting(&lost, now, silence));
        assert!(!accepts_sessions(&lost, now, silence));
        lost.last_report_at = Some(reported + Duration::milliseconds(1));
        assert!(reporting(&lost, now, silence));
        // A later report still too old is silent all the same.
        lost.last_report_at = Some(now - Duration::seconds(61));
        lost.lost_at_report = Some(now - Duration::seconds(90));
        assert!(!reporting(&lost, now, silence));
    }

    #[test]
    fn only_enabled_servers_with_room_that_still_report_take_sessions() {
        let now = Utc::now();
        let timeout = Duration::seconds(60);
        assert!(accepts_sessions(
            &server(true, 3, 10, Some(now)),
            now,
            timeout
        ));
        // never reported: not started yet
        assert!(!accepts_sessions(&server(true, 0, 10, None), now, timeout));
        assert!(!accepts_sessions(
            &server(false, 0, 10, Some(now)),
            now,
            timeout
        ));
        assert!(!accepts_sessions(
            &server(true, 10, 10, Some(now)),
            now,
            timeout
        ));
        assert!(!accepts_sessions(
            &server(true, 0, 10, Some(now - Duration::seconds(61))),
            now,
            timeout
        ));
        // suspended for failures until a minute from now, and then taking calls again
        let mut held = server(true, 0, 10, Some(now));
        held.suspended_until = Some(now + Duration::seconds(60));
        assert!(!accepts_sessions(&held, now, timeout));
        assert!(accepts_sessions(
            &held,
            now + Duration::seconds(60),
            timeout
        ));
    }

    #[test]
    fn candidates_are_capped_and_the_threshold_counts_distinct_users() {
        let servers: Vec<VoiceServer> = (0..25).map(|_| server(true, 0, 10, None)).collect();
        let picked = pick_candidates(servers.clone(), 10);
        assert_eq!(picked.len(), 10);
        assert!(picked.iter().all(|p| servers.iter().any(|s| s.id == p.id)));
        assert_eq!(pick_candidates(servers[..3].to_vec(), 10).len(), 3);
        assert!(!should_suspend(4, 5));
        assert!(should_suspend(5, 5));
        assert!(!should_suspend(100, 0));
    }
}
