//! The sandbox a plugin's calls run in, and the host calls it may make (`spec/plugin.wit`).
//!
//! Each call runs in a fresh instance in a store of its own, so nothing survives from one call
//! to the next but what the plugin keeps through the host. A call first waits for a place among
//! the calls running (`[plugins] concurrency` and `concurrency_per_plugin`, of which a share is
//! kept for intercepting calls, `registry::Places`). A store has a
//! memory ceiling (`[plugins] memory_mib`, for all its memories together), bounded instances,
//! tables, and table elements (`CallLimits`), and a deadline: the engine's epoch ticks every
//! millisecond, and at each tick a call past its deadline traps, while one within it yields to
//! the runtime, so a plugin that spins neither overruns nor holds a worker thread. The WASI interfaces a
//! component's standard library imports are provided with nothing behind them: no files,
//! sockets, environment, or arguments.
//!
//! Every host call checks the plugin's granted permissions, and every read is made as whoever
//! the call serves (`Phase`): the caller of a route, and otherwise the plugin's principal, and
//! only where the plugin runs.

use super::registry::LoadedPlugin;
use super::{PluginPermission, PluginText, annotation, principal, storage};
use crate::channel::ChannelType;
use crate::context::GlobalServerContext;
use crate::events::{ChannelHome, channel_home};
use crate::message::Message as MessageRow;
use crate::permissions::channel_access;
use crate::user::UserPg;
use crate::{AttachmentId, ChannelId, CommunityId, MessageId, UserId};
use aspen_schema::{attachment, channel, message, message_attachment, user};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Engine, Store, UpdateDeadline};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

pub(super) use aspen_plugin_runtime::wit;
pub(super) use aspen_plugin_runtime::{CallLimits, Plugin, PluginPre, aspen, engine, start_ticker};

/// The most a plugin may send or receive in one call to another host.
const MAX_FETCH_BYTES: usize = 4 << 20;
/// The most a plugin event's payload may be, in bytes of JSON.
const MAX_EVENT_PAYLOAD: usize = 16 << 10;
/// The longest a counter's key may be.
const MAX_COUNTER_KEY: usize = 200;
/// The longest a counter's window may be, in seconds.
const MAX_COUNTER_WINDOW: u32 = 7 * 24 * 60 * 60;
/// What every plugin is linked against: the empty WASI interfaces, and the host.
pub(super) fn linker(engine: &Engine) -> wasmtime::Result<Linker<CallState>> {
    let mut linker = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    Plugin::add_to_linker::<CallState, HasSelf<CallState>>(&mut linker, |state| state)?;
    Ok(linker)
}

/// Compiles a component and checks that it imports nothing the host does not offer and exports
/// what a plugin must.
pub(super) fn prepare(
    engine: &Engine,
    linker: &Linker<CallState>,
    bytes: &[u8],
) -> wasmtime::Result<PluginPre<CallState>> {
    let component = Component::new(engine, bytes)?;
    PluginPre::new(linker.instantiate_pre(&component)?)
}

/// Whom a call serves.
#[derive(Debug, Clone, Copy)]
pub(super) enum Phase {
    /// Deciding a message about to be saved: no network, and actions wait until it answers.
    Intercept,
    /// Handling something that happened.
    Observe,
    /// Answering a request: reads are made as the caller.
    Route { caller: UserId },
}

/// Whether a host call may name a message that has been deleted.
#[derive(Debug, Clone, Copy)]
enum Deleted {
    Refused,
    Accepted,
}

/// An action taken while intercepting, run once the hook has answered.
#[derive(Debug, Clone)]
pub(super) enum Deferred {
    Send {
        channel: ChannelId,
        content: String,
    },
    SendCard {
        channel: ChannelId,
        content: String,
        card: super::card::Card,
    },
    UpdateCard {
        message: MessageId,
        card: Option<super::card::Card>,
    },
    Delete(MessageId),
    React {
        message: MessageId,
        emoji: String,
    },
    Remove {
        community: CommunityId,
        user: UserId,
    },
    Ban {
        community: CommunityId,
        user: UserId,
        reason: Option<String>,
        seconds: Option<u64>,
    },
}

/// What one call's store holds: the empty WASI context, its limits, what host calls need, and
/// its places among the calls running (`Plugins::admit`).
pub(super) struct CallState {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: CallLimits,
    pub(super) call: Call,
    _permit: super::registry::CallPermit,
}

/// What a call's host calls need: whose call it is, whom it serves, and what it was shown.
pub(super) struct Call {
    server: GlobalServerContext,
    plugin: Arc<LoadedPlugin>,
    phase: Phase,
    /// The attachments of the records the call was shown, which it may read.
    shown: HashSet<AttachmentId>,
    /// What it asked to do while intercepting.
    pub(super) deferred: Vec<Deferred>,
}

impl WasiView for CallState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// The most characters of a plugin's message the log keeps.
const MAX_LOG_CHARS: usize = 2000;

/// A plugin's message as one line of the log: its first `MAX_LOG_CHARS` characters, with line
/// breaks and every other control character escaped (`\n`, `\u{1b}`), so a plugin cannot write
/// lines that read as the server's own or send escape sequences to a terminal.
fn log_line(message: &str) -> String {
    let mut line = String::with_capacity(message.len().min(MAX_LOG_CHARS));
    for c in message.chars().take(MAX_LOG_CHARS) {
        if c.is_control() {
            line.extend(c.escape_default());
        } else {
            line.push(c);
        }
    }
    line
}

/// Why a call did not answer.
#[derive(Debug)]
pub(super) struct CallFailed(pub String);

impl std::fmt::Display for CallFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A plugin instantiated for one call.
pub(super) struct Instance {
    pub(super) store: Store<CallState>,
    pub(super) bindings: Plugin,
    pub(super) deadline: Instant,
}

impl Instance {
    /// A fresh instance of `plugin` for one call, serving as `phase` says, with `budget` to
    /// answer in.
    pub(super) async fn new(
        state: &GlobalServerContext,
        plugin: Arc<LoadedPlugin>,
        phase: Phase,
        shown: HashSet<AttachmentId>,
        budget: Duration,
    ) -> Result<Self, CallFailed> {
        let memory = usize::try_from(state.config.plugins.memory_mib << 20).unwrap_or(usize::MAX);
        let deadline = Instant::now() + budget;
        // Waiting for a place counts against the call's time, so a crowd of calls fails as
        // each one's manifest says rather than queueing without end.
        let permit = state
            .plugins
            .admit(&plugin.id, matches!(phase, Phase::Intercept), deadline)
            .await
            .ok_or_else(|| CallFailed("too many plugin calls were running to start".into()))?;
        let wasi = wasmtime_wasi::WasiCtxBuilder::new()
            .allow_tcp(false)
            .allow_udp(false)
            .allow_ip_name_lookup(false)
            .build();
        let pre = plugin.pre.clone();
        let mut store = Store::new(
            &state.plugins.engine,
            CallState {
                wasi,
                table: ResourceTable::new(),
                limits: CallLimits {
                    memory_left: memory,
                },
                call: Call {
                    server: state.clone(),
                    plugin,
                    phase,
                    shown,
                    deferred: Vec::new(),
                },
                _permit: permit,
            },
        );
        store.limiter(|call| &mut call.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            if Instant::now() >= deadline {
                Err(wasmtime::Error::msg("ran out of time"))
            } else {
                Ok(UpdateDeadline::Yield(1))
            }
        });
        let bindings = within(deadline, pre.instantiate_async(&mut store)).await?;
        Ok(Instance {
            store,
            bindings,
            deadline,
        })
    }
}

/// `work`, cut off at `deadline` however long it waits on the host.
pub(super) async fn within<T>(
    deadline: Instant,
    work: impl Future<Output = wasmtime::Result<T>>,
) -> Result<T, CallFailed> {
    match tokio::time::timeout_at(deadline.into(), work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(CallFailed(format!("{e:#}"))),
        Err(_) => Err(CallFailed("ran out of time".into())),
    }
}

// Converting what the host knows into what the interface says.

/// A person as a plugin is shown them, with their roles in `community`.
pub(super) async fn person(
    conn: &mut AsyncPgConnection,
    id: UserId,
    community: Option<CommunityId>,
) -> crate::Result<wit::Person> {
    let row: UserPg = user::table
        .select(UserPg::as_select())
        .filter(user::id.eq(id))
        .first(conn)
        .await?;
    let roles = match community {
        Some(community) => crate::role::roles_of_members(conn, &[(community, id)])
            .await?
            .remove(&(community, id))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(wit::Person {
        id: id.0.to_string(),
        username: row.name,
        display_name: row.display_name,
        bot: row.bot,
        home_domain: row.home_domain.map(|d| d.to_string()),
        roles: roles.into_iter().map(|r| r.0.to_string()).collect(),
    })
}

/// Where `channel` is, as a plugin is told.
pub(super) async fn place(
    conn: &mut AsyncPgConnection,
    channel_id: ChannelId,
) -> crate::Result<wit::Place> {
    let (community, parent): (Option<CommunityId>, Option<ChannelId>) = channel::table
        .select((channel::community, channel::parent_channel))
        .filter(channel::id.eq(channel_id))
        .first(conn)
        .await?;
    let community = match (community, parent) {
        (None, Some(parent)) => {
            channel::table
                .select(channel::community)
                .filter(channel::id.eq(parent))
                .first::<Option<CommunityId>>(conn)
                .await?
        }
        (community, _) => community,
    };
    Ok(wit::Place {
        channel: channel_id.0.to_string(),
        community: community.map(|c| c.0.to_string()),
        thread_of: parent.map(|p| p.0.to_string()),
        direct: community.is_none(),
    })
}

/// The place of `thread`, a thread of `parent` that is not stored yet: it is made with the reply
/// the plugins are deciding (`intercept::Draft::unmade_thread_of`).
pub(super) async fn unmade_thread_place(
    conn: &mut AsyncPgConnection,
    thread: ChannelId,
    parent: ChannelId,
) -> crate::Result<wit::Place> {
    let parent = place(conn, parent).await?;
    Ok(wit::Place {
        channel: thread.0.to_string(),
        thread_of: Some(parent.channel),
        ..parent
    })
}

/// The records of `ids`, in the order given.
pub(super) async fn attachments(
    conn: &mut AsyncPgConnection,
    ids: &[AttachmentId],
) -> crate::Result<Vec<wit::Attachment>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    type Row = (
        AttachmentId,
        String,
        String,
        Option<i32>,
        Option<i32>,
        Option<String>,
        bool,
    );
    let rows: Vec<Row> = attachment::table
        .select((
            attachment::id,
            attachment::file_name,
            attachment::mime_type,
            attachment::width,
            attachment::height,
            attachment::description,
            attachment::spoiler,
        ))
        .filter(attachment::id.eq_any(ids))
        .load(conn)
        .await?;
    Ok(ids
        .iter()
        .filter_map(|id| rows.iter().find(|r| r.0 == *id))
        .map(
            |(id, file_name, mime_type, width, height, description, spoiler)| wit::Attachment {
                id: id.0.to_string(),
                file_name: file_name.clone(),
                content_type: mime_type.clone(),
                width: width.and_then(|w| u32::try_from(w).ok()),
                height: height.and_then(|h| u32::try_from(h).ok()),
                description: description.clone(),
                spoiler: *spoiler,
            },
        )
        .collect())
}

/// A saved message as a plugin is shown it, with its attachments' ids.
pub(super) async fn message_record(
    conn: &mut AsyncPgConnection,
    row: &MessageRow,
) -> crate::Result<(wit::Message, Vec<AttachmentId>)> {
    let ids = crate::message::attachments_of(conn, row.id).await?;
    let place = place(conn, *row.channel.id()).await?;
    let community = place
        .community
        .as_deref()
        .and_then(|c| Uuid::parse_str(c).ok())
        .map(CommunityId);
    let author = person(conn, *row.author.id(), community).await?;
    let kind = serde_json::to_value(row.kind)?
        .as_str()
        .unwrap_or_default()
        .to_string();
    Ok((
        wit::Message {
            id: row.id.0.to_string(),
            author,
            place,
            content: row.content.clone(),
            attachments: attachments(conn, &ids).await?,
            kind,
            timestamp: row.timestamp.to_rfc3339(),
            edited_at: row.edited_at.map(|t| t.to_rfc3339()),
            altered_by: row.altered_by.iter().flatten().cloned().collect(),
        },
        ids,
    ))
}

/// The id a plugin names, or why it is not one.
fn parse_id(id: &str) -> Result<Uuid, wit::Error> {
    Uuid::parse_str(id).map_err(|_| wit::Error::Invalid(format!("{id:?} is not an id")))
}

/// What a plugin is told of an app failure: refusals and absences as they are, anything else
/// as unavailable, which is logged.
pub(super) fn from_app(plugin: &str, error: crate::Error) -> wit::Error {
    match error {
        crate::Error::Diesel(diesel::result::Error::NotFound) => wit::Error::NotFound,
        crate::Error::Forbidden(reason) => wit::Error::Denied(reason.into_owned()),
        crate::Error::Unauthorized | crate::Error::Blocked => {
            wit::Error::Denied("not allowed".into())
        }
        crate::Error::Banned { .. } | crate::Error::DeploymentBanned { .. } => {
            wit::Error::Denied("banned".into())
        }
        crate::Error::Validation(reason) | crate::Error::Conflict(reason) => {
            wit::Error::Invalid(reason.into_owned())
        }
        crate::Error::PluginRefused(reason) => wit::Error::Denied(reason.into_owned()),
        other => {
            tracing::warn!(plugin, "a host call failed: {other}");
            wit::Error::Unavailable("the server could not do this just now".into())
        }
    }
}

/// Whether `error` says that something is not there, or is not for whoever asked, rather than
/// that the server failed to find out.
pub(super) fn withheld(error: &crate::Error) -> bool {
    matches!(
        error,
        crate::Error::Diesel(diesel::result::Error::NotFound)
            | crate::Error::Unauthorized
            | crate::Error::Forbidden(_)
            | crate::Error::Blocked
            | crate::Error::Banned { .. }
    )
}

impl Call {
    fn require(&self, permission: PluginPermission) -> Result<(), wit::Error> {
        if self.plugin.holds(permission) {
            Ok(())
        } else {
            Err(wit::Error::Denied(format!(
                "the plugin does not hold the permission {permission}"
            )))
        }
    }

    fn fail(&self, error: crate::Error) -> wit::Error {
        from_app(&self.plugin.id, error)
    }

    /// What a plugin is told when something is looked up or checked for whoever reads: not
    /// found when it is not there or not theirs ([`withheld`]), so neither is told from the
    /// other, and unavailable when the server could not find out.
    fn hidden(&self, error: crate::Error) -> wit::Error {
        if withheld(&error) {
            wit::Error::NotFound
        } else {
            self.fail(error)
        }
    }

    async fn conn(
        &self,
    ) -> Result<diesel_async::pooled_connection::deadpool::Object<AsyncPgConnection>, wit::Error>
    {
        self.server
            .connection_pool
            .get()
            .await
            .map_err(|e| self.fail(e.into()))
    }

    /// Who reads are made as: the caller of a route, and otherwise the plugin's principal.
    fn reader(&self) -> Result<UserId, wit::Error> {
        match self.phase {
            Phase::Route { caller } => Ok(caller),
            Phase::Intercept | Phase::Observe => self
                .plugin
                .principal
                .ok_or_else(|| wit::Error::Denied("the plugin has no principal to read as".into())),
        }
    }

    /// Where `channel` is, when the plugin runs there; not found otherwise, as if it were not.
    async fn running_at(
        &self,
        conn: &mut AsyncPgConnection,
        channel_id: ChannelId,
    ) -> Result<ChannelHome, wit::Error> {
        let home = channel_home(&self.server, conn, channel_id)
            .await
            .map_err(|e| self.fail(e))?;
        match self
            .server
            .plugins
            .runs_at(conn, &self.plugin.id, home)
            .await
            .map_err(|e| self.fail(e))?
        {
            Some(_) => Ok(home),
            None => Err(wit::Error::NotFound),
        }
    }

    /// While answering a route, that the caller may view `channel`; not found otherwise, as if
    /// it were not. Outside a route there is no caller to ask about.
    async fn caller_views(
        &self,
        conn: &mut AsyncPgConnection,
        channel_id: ChannelId,
    ) -> Result<(), wit::Error> {
        if let Phase::Route { caller } = self.phase {
            channel_access(&self.server, conn, caller, channel_id)
                .await
                .map_err(|e| self.hidden(e))?;
        }
        Ok(())
    }

    /// While answering a route, that the caller may read the message `id`; not found otherwise,
    /// as if it were not. Outside a route there is no caller to ask about.
    async fn caller_reads(&self, id: MessageId) -> Result<(), wit::Error> {
        if let Phase::Route { .. } = self.phase {
            self.readable_message(id).await?;
        }
        Ok(())
    }

    /// While answering a route, that the caller belongs to `community`; not found otherwise, as
    /// if it were not. Outside a route there is no caller to ask about.
    async fn caller_belongs(
        &self,
        conn: &mut AsyncPgConnection,
        community: CommunityId,
    ) -> Result<(), wit::Error> {
        if let Phase::Route { caller } = self.phase {
            crate::permissions::require_member(conn, caller, community)
                .await
                .map_err(|e| self.hidden(e))?;
        }
        Ok(())
    }

    /// Whether the plugin reaches `user`, a person of this deployment's who is there: everyone,
    /// for a plugin that runs everywhere or in DMs; otherwise a member of a community where it
    /// is turned on.
    async fn reaches(
        &self,
        conn: &mut AsyncPgConnection,
        user: UserId,
    ) -> Result<bool, wit::Error> {
        use aspen_schema::{community_plugin, community_user};
        let live: bool = diesel::select(diesel::dsl::exists(
            user::table.filter(user::id.eq(user).and(user::deleted_at.is_null())),
        ))
        .get_result(conn)
        .await
        .map_err(|e| self.fail(e.into()))?;
        if !live {
            return Ok(false);
        }
        if self.plugin.mode == super::Mode::Everywhere || self.plugin.holds(PluginPermission::Dms) {
            return Ok(true);
        }
        diesel::select(diesel::dsl::exists(
            community_user::table
                .inner_join(
                    community_plugin::table
                        .on(community_plugin::community.eq(community_user::community)),
                )
                .filter(community_user::user.eq(user))
                .filter(community_plugin::plugin.eq(&self.plugin.id))
                .filter(community_plugin::enabled),
        ))
        .get_result(conn)
        .await
        .map_err(|e| self.fail(e.into()))
    }

    /// That the plugin may set or clear its annotations on the message `id`: the plugin runs
    /// in its channel, and in a route the caller may view that channel; not found otherwise, as
    /// if it were not. `deleted` says whether a message deleted since may be named: an
    /// annotation set before the deletion stays on it, shown nowhere, and its plugin may still
    /// take it off.
    async fn notes_message(
        &self,
        conn: &mut AsyncPgConnection,
        id: MessageId,
        deleted: Deleted,
    ) -> Result<(), wit::Error> {
        let mut query = message::table
            .select(message::channel)
            .filter(message::id.eq(id))
            .into_boxed();
        match deleted {
            Deleted::Refused => query = query.filter(message::deleted_at.is_null()),
            Deleted::Accepted => {}
        }
        let channel_id: ChannelId = query.first(conn).await.map_err(|e| self.hidden(e.into()))?;
        self.running_at(conn, channel_id).await?;
        self.caller_views(conn, channel_id).await
    }

    /// That the plugin may set or clear its annotations on the person `id`: the plugin reaches
    /// them ([`Self::reaches`]), and in a route, which speaks for its caller, the caller is the
    /// person or shares with them a community where the plugin runs, which is where the note is
    /// shown. Not found otherwise, as if they were not.
    async fn notes_user(&self, conn: &mut AsyncPgConnection, id: UserId) -> Result<(), wit::Error> {
        if !self.reaches(conn, id).await? {
            return Err(wit::Error::NotFound);
        }
        if let Phase::Route { caller } = self.phase
            && caller != id
        {
            use aspen_schema::community_user;
            let Some(shown) = annotation::shown_in(conn, &self.plugin.id, id)
                .await
                .map_err(|e| self.fail(e))?
            else {
                return Err(wit::Error::NotFound);
            };
            let shared: Vec<CommunityId> = community_user::table
                .select(community_user::community)
                .filter(community_user::user.eq(caller))
                .filter(community_user::community.eq_any(shown))
                .limit(1)
                .load(conn)
                .await
                .map_err(|e| self.fail(e.into()))?;
            if shared.is_empty() {
                return Err(wit::Error::NotFound);
            }
        }
        Ok(())
    }

    /// Whether the plugin runs in `community`.
    async fn running_in(
        &self,
        conn: &mut AsyncPgConnection,
        community: CommunityId,
    ) -> Result<(), wit::Error> {
        let running = self
            .server
            .plugins
            .running_in_community(conn, community)
            .await
            .map_err(|e| self.fail(e))?;
        if running.iter().any(|r| r.plugin.id == self.plugin.id) {
            Ok(())
        } else {
            Err(wit::Error::NotFound)
        }
    }

    /// The scope a plugin names, checked: a community, channel, or person that is there (not
    /// deleted, nor made up), where the plugin runs, and while answering a route, where the
    /// caller may look. What a plugin keeps counts against the quota of whom it is kept for, so
    /// a plugin cannot multiply its quota by naming places and people that do not exist.
    async fn scope(&self, scope: wit::Scope) -> Result<storage::Scope, wit::Error> {
        let mut conn = self.conn().await?;
        let scope = match scope {
            wit::Scope::Deployment => storage::Scope::Deployment,
            wit::Scope::Community(id) => {
                let community = CommunityId(parse_id(&id)?);
                let live: bool = diesel::select(diesel::dsl::exists(
                    aspen_schema::community::table.filter(
                        aspen_schema::community::id
                            .eq(community)
                            .and(aspen_schema::community::deleted_at.is_null()),
                    ),
                ))
                .get_result(conn.as_mut())
                .await
                .map_err(|e| self.fail(e.into()))?;
                if !live {
                    return Err(wit::Error::NotFound);
                }
                self.running_in(conn.as_mut(), community).await?;
                if let Phase::Route { caller } = self.phase {
                    crate::permissions::require_member(conn.as_mut(), caller, community)
                        .await
                        .map_err(|e| self.hidden(e))?;
                }
                storage::Scope::Community(community)
            }
            wit::Scope::Channel(id) => {
                let channel_id = ChannelId(parse_id(&id)?);
                let live: bool = diesel::select(diesel::dsl::exists(
                    channel::table.filter(
                        channel::id
                            .eq(channel_id)
                            .and(channel::deleted_at.is_null()),
                    ),
                ))
                .get_result(conn.as_mut())
                .await
                .map_err(|e| self.fail(e.into()))?;
                if !live {
                    return Err(wit::Error::NotFound);
                }
                self.running_at(conn.as_mut(), channel_id).await?;
                if let Phase::Route { caller } = self.phase {
                    channel_access(&self.server, conn.as_mut(), caller, channel_id)
                        .await
                        .map_err(|e| self.hidden(e))?;
                }
                storage::Scope::Channel(channel_id)
            }
            wit::Scope::User(id) => {
                let user = UserId(parse_id(&id)?);
                if let Phase::Route { caller } = self.phase
                    && caller != user
                {
                    return Err(wit::Error::NotFound);
                }
                if !self.reaches(conn.as_mut(), user).await? {
                    return Err(wit::Error::NotFound);
                }
                storage::Scope::User(user)
            }
        };
        Ok(scope)
    }

    /// The message `id`, when it is where the plugin runs and whoever reads may read it.
    async fn readable_message(&self, id: MessageId) -> Result<MessageRow, wit::Error> {
        let reader = self.reader()?;
        let mut conn = self.conn().await?;
        let row: MessageRow = message::table
            .select(MessageRow::as_select())
            .filter(message::id.eq(id).and(message::deleted_at.is_null()))
            .first(conn.as_mut())
            .await
            .map_err(|e| self.hidden(e.into()))?;
        self.running_at(conn.as_mut(), *row.channel.id()).await?;
        channel_access(&self.server, conn.as_mut(), reader, *row.channel.id())
            .await
            .map_err(|e| self.hidden(e))?;
        Ok(row)
    }

    /// Runs `action` as the principal now, or after the hook answers while intercepting.
    async fn act(&mut self, action: Deferred) -> Result<Option<MessageId>, wit::Error> {
        self.require(PluginPermission::Act)?;
        if self.plugin.principal.is_none() {
            return Err(wit::Error::Denied("the plugin has no principal".into()));
        }
        if let Phase::Intercept = self.phase {
            self.deferred.push(action);
            return Ok(None);
        }
        principal::act(&self.server, &self.plugin, action)
            .await
            .map_err(|e| self.fail(e))
    }
}

impl aspen::plugin::types::Host for CallState {}

impl Call {
    async fn settings(&mut self) -> String {
        serde_json::to_string(&self.plugin.settings).unwrap_or_else(|_| "{}".into())
    }

    async fn log(&mut self, level: wit::Level, message: String) {
        let message = log_line(&message);
        let plugin = self.plugin.id.as_str();
        match level {
            wit::Level::Debug => tracing::debug!(plugin, "{message}"),
            wit::Level::Info => tracing::info!(plugin, "{message}"),
            wit::Level::Warn => tracing::warn!(plugin, "{message}"),
            wit::Level::Error => tracing::error!(plugin, "{message}"),
        }
    }

    async fn counter_add(
        &mut self,
        key: String,
        window_seconds: u32,
        amount: u32,
    ) -> Result<u64, wit::Error> {
        if key.is_empty() || key.len() > MAX_COUNTER_KEY {
            return Err(wit::Error::Invalid(format!(
                "a counter's key is 1 to {MAX_COUNTER_KEY} bytes"
            )));
        }
        if !(1..=MAX_COUNTER_WINDOW).contains(&window_seconds) {
            return Err(wit::Error::Invalid(format!(
                "a counter's window is 1 to {MAX_COUNTER_WINDOW} seconds"
            )));
        }
        storage::count(&self.server, &self.plugin.id, &key, window_seconds, amount)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn annotate_message(
        &mut self,
        message_id: String,
        annotation: wit::Annotation,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::MessagesAnnotate)?;
        let id = MessageId(parse_id(&message_id)?);
        let annotation = annotation::Annotation::try_from(annotation)?;
        let mut conn = self.conn().await?;
        self.notes_message(conn.as_mut(), id, Deleted::Refused)
            .await?;
        annotation::set_on_message(&self.server, conn.as_mut(), &self.plugin.id, id, annotation)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn clear_message_annotation(
        &mut self,
        message_id: String,
        kind: String,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::MessagesAnnotate)?;
        let id = MessageId(parse_id(&message_id)?);
        let mut conn = self.conn().await?;
        self.notes_message(conn.as_mut(), id, Deleted::Accepted)
            .await?;
        annotation::clear_on_message(&self.server, conn.as_mut(), &self.plugin.id, id, &kind)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn annotate_user(
        &mut self,
        user_id: String,
        annotation: wit::Annotation,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::UsersAnnotate)?;
        let id = UserId(parse_id(&user_id)?);
        let annotation = annotation::Annotation::try_from(annotation)?;
        let mut conn = self.conn().await?;
        self.notes_user(conn.as_mut(), id).await?;
        annotation::set_on_user(&self.server, conn.as_mut(), &self.plugin.id, id, annotation)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn clear_user_annotation(
        &mut self,
        user_id: String,
        kind: String,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::UsersAnnotate)?;
        let id = UserId(parse_id(&user_id)?);
        let mut conn = self.conn().await?;
        self.notes_user(conn.as_mut(), id).await?;
        annotation::clear_on_user(&self.server, conn.as_mut(), &self.plugin.id, id, &kind)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn read_attachment(&mut self, attachment_id: String) -> Result<Vec<u8>, wit::Error> {
        self.require(PluginPermission::AttachmentsRead)?;
        let id = AttachmentId(parse_id(&attachment_id)?);
        let mut conn = self.conn().await?;
        let allowed = match self.phase {
            Phase::Route { .. } => {
                // A route reads what the caller may: an attachment of a message they may read.
                let messages: Vec<MessageId> = message_attachment::table
                    .select(message_attachment::message_id)
                    .filter(message_attachment::attachment_id.eq(id))
                    .load(conn.as_mut())
                    .await
                    .map_err(|e| self.fail(e.into()))?;
                drop(conn);
                let mut found = false;
                for message_id in messages {
                    match self.readable_message(message_id).await {
                        Ok(_) => {
                            found = true;
                            break;
                        }
                        Err(wit::Error::NotFound | wit::Error::Denied(_)) => {}
                        Err(failure) => return Err(failure),
                    }
                }
                conn = self.conn().await?;
                found
            }
            Phase::Intercept | Phase::Observe => self.shown.contains(&id),
        };
        if !allowed {
            return Err(wit::Error::NotFound);
        }
        let key: String = attachment::table
            .select(attachment::storage_key)
            .filter(
                attachment::id
                    .eq(id)
                    .and(attachment::ready_at.is_not_null())
                    .and(attachment::evidence_at.is_null()),
            )
            .first(conn.as_mut())
            .await
            .map_err(|e| self.hidden(e.into()))?;
        drop(conn);
        // Read no more than the plugin may take: an object storage says is larger is refused
        // before any of it is read, and one that runs past the limit as it is read is dropped.
        let limit = self.plugin.manifest.attachment_limit.unwrap_or(0);
        let mut bytes = Vec::new();
        let read = self
            .server
            .media_store
            .copy_object_to(&key, limit, &mut bytes)
            .await
            .map_err(|e| self.fail(e))?;
        if read.is_none() {
            return Err(wit::Error::Limit(format!(
                "the attachment is larger than the plugin's attachmentLimit, {limit} bytes"
            )));
        }
        Ok(bytes)
    }

    async fn read_message(&mut self, message_id: String) -> Result<wit::Message, wit::Error> {
        self.require(PluginPermission::MessagesRead)?;
        let id = MessageId(parse_id(&message_id)?);
        let row = self.readable_message(id).await?;
        let mut conn = self.conn().await?;
        let (record, ids) = message_record(conn.as_mut(), &row)
            .await
            .map_err(|e| self.fail(e))?;
        self.shown.extend(ids);
        Ok(record)
    }

    async fn fetch(&mut self, request: wit::HttpRequest) -> Result<wit::HttpResponse, wit::Error> {
        self.require(PluginPermission::Network)?;
        if let Phase::Intercept = self.phase {
            return Err(wit::Error::Denied(
                "a plugin calls no other host while intercepting".into(),
            ));
        }
        let url = url::Url::parse(&request.url)
            .map_err(|_| wit::Error::Invalid(format!("{:?} is not a URL", request.url)))?;
        let host = url.host_str().unwrap_or_default();
        if url.scheme() != "https" || !self.plugin.manifest.hosts.iter().any(|h| h == host) {
            return Err(wit::Error::Denied(format!(
                "{host} is not among the plugin's hosts, or the URL is not https"
            )));
        }
        // An address is connected to without the client's resolver, which refuses the inside
        // of a network only for names.
        if crate::outbound::names_inside_address(&url) {
            return Err(wit::Error::Denied(format!(
                "{host} is an address inside a network, which plugins do not call"
            )));
        }
        if request.body.len() > MAX_FETCH_BYTES {
            return Err(wit::Error::Limit(format!(
                "a request body is at most {MAX_FETCH_BYTES} bytes"
            )));
        }
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|_| wit::Error::Invalid(format!("{:?} is not a method", request.method)))?;
        let mut outgoing = super::route::outbound_client()
            .request(method, url)
            .body(request.body);
        for (name, value) in request.headers {
            if !name.eq_ignore_ascii_case("host") {
                outgoing = outgoing.header(name, value);
            }
        }
        let response = outgoing
            .send()
            .await
            .map_err(|e| wit::Error::Unavailable(format!("{e}")))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|v| (name.as_str().to_string(), v.to_string()))
            })
            .collect();
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| wit::Error::Unavailable(format!("{e}")))?;
            if body.len() + chunk.len() > MAX_FETCH_BYTES {
                return Err(wit::Error::Limit(format!(
                    "a response is at most {MAX_FETCH_BYTES} bytes"
                )));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(wit::HttpResponse {
            status,
            headers,
            body,
        })
    }

    async fn storage_get(
        &mut self,
        scope: wit::Scope,
        key: String,
    ) -> Result<Option<Vec<u8>>, wit::Error> {
        self.require(PluginPermission::Storage)?;
        let scope = self.scope(scope).await?;
        let mut conn = self.conn().await?;
        storage::get(conn.as_mut(), &self.plugin.id, &scope, &key)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn storage_set(
        &mut self,
        scope: wit::Scope,
        key: String,
        value: Vec<u8>,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::Storage)?;
        let scope = self.scope(scope).await?;
        let (quota, full) = self.storage_quota().await?;
        let mut conn = self.conn().await?;
        let set = storage::set(conn.as_mut(), &self.plugin.id, quota, &scope, &key, &value).await;
        self.name_total(set, full)
    }

    /// The bytes one owner's share may hold: the manifest's quota, or none past what it holds
    /// while the plugin keeps as much as the deployment allows in all (`storage::total_full`),
    /// which lets a write shrink or delete but not grow; and whether that is why.
    async fn storage_quota(&self) -> Result<(u64, bool), wit::Error> {
        let full = storage::total_full(&self.server, &self.plugin.id)
            .await
            .map_err(|e| self.fail(e))?;
        let quota = self.plugin.manifest.storage_quota.unwrap_or(0);
        Ok((if full { 0 } else { quota }, full))
    }

    /// `result`, its refusal for want of room naming the deployment's limit when that is what
    /// refused it.
    fn name_total<T>(&self, result: Result<T, wit::Error>, full: bool) -> Result<T, wit::Error> {
        match result {
            Err(wit::Error::Limit(_)) if full => Err(wit::Error::Limit(format!(
                "the plugin keeps {} GiB in all, the most this deployment allows",
                self.server.config.plugins.storage_total_gib
            ))),
            other => other,
        }
    }

    async fn storage_delete(&mut self, scope: wit::Scope, key: String) -> Result<(), wit::Error> {
        self.require(PluginPermission::Storage)?;
        let scope = self.scope(scope).await?;
        let mut conn = self.conn().await?;
        storage::delete(conn.as_mut(), &self.plugin.id, &scope, &key)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn storage_swap(
        &mut self,
        scope: wit::Scope,
        key: String,
        expected: Option<Vec<u8>>,
        value: Option<Vec<u8>>,
    ) -> Result<bool, wit::Error> {
        self.require(PluginPermission::Storage)?;
        let scope = self.scope(scope).await?;
        let (quota, full) = self.storage_quota().await?;
        let mut conn = self.conn().await?;
        let swapped = storage::swap(
            conn.as_mut(),
            &self.plugin.id,
            quota,
            &scope,
            &key,
            expected.as_deref(),
            value.as_deref(),
        )
        .await;
        self.name_total(swapped, full)
    }

    async fn storage_list(
        &mut self,
        scope: wit::Scope,
        prefix: String,
        after: Option<String>,
        limit: u32,
    ) -> Result<Vec<(String, Vec<u8>)>, wit::Error> {
        self.require(PluginPermission::Storage)?;
        let scope = self.scope(scope).await?;
        let mut conn = self.conn().await?;
        storage::list(
            conn.as_mut(),
            &self.plugin.id,
            &scope,
            &prefix,
            after.as_deref(),
            limit.min(storage::MAX_LIST),
        )
        .await
        .map_err(|e| self.fail(e))
    }

    async fn publish(
        &mut self,
        audience: wit::Audience,
        kind: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::Events)?;
        if kind.is_empty()
            || kind.len() > 64
            || !kind
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(wit::Error::Invalid(
                "an event's kind is 1 to 64 letters, digits, dots, hyphens, and underscores".into(),
            ));
        }
        if payload.len() > MAX_EVENT_PAYLOAD {
            return Err(wit::Error::Limit(format!(
                "an event's payload is at most {MAX_EVENT_PAYLOAD} bytes"
            )));
        }
        let payload: serde_json::Value = serde_json::from_str(&payload)
            .map_err(|_| wit::Error::Invalid("an event's payload is JSON".into()))?;
        // Written out again it may be longer than given (`9e15` is `9000000000000000.0`), and
        // that is what is published, so that is what the limit holds to.
        if !serde_json::to_string(&payload).is_ok_and(|written| written.len() <= MAX_EVENT_PAYLOAD)
        {
            return Err(wit::Error::Limit(format!(
                "an event's payload is at most {MAX_EVENT_PAYLOAD} bytes"
            )));
        }
        let mut conn = self.conn().await?;
        let target = match audience {
            // While answering a route, only where the caller may look, as its reads are.
            wit::Audience::Channel(id) => {
                let channel_id = ChannelId(parse_id(&id)?);
                self.running_at(conn.as_mut(), channel_id).await?;
                self.caller_views(conn.as_mut(), channel_id).await?;
                super::Target::Channel(channel_id)
            }
            wit::Audience::Community(id) => {
                let community = CommunityId(parse_id(&id)?);
                self.running_in(conn.as_mut(), community).await?;
                self.caller_belongs(conn.as_mut(), community).await?;
                super::Target::Community(community)
            }
            wit::Audience::User(id) => {
                let user = UserId(parse_id(&id)?);
                if let Phase::Route { caller } = self.phase
                    && caller != user
                {
                    return Err(wit::Error::Denied(
                        "a route publishes to its caller alone among users".into(),
                    ));
                }
                // Elsewhere, only to someone the plugin reaches.
                if !self.reaches(conn.as_mut(), user).await? {
                    return Err(wit::Error::NotFound);
                }
                super::Target::User(user)
            }
        };
        super::publish(
            &self.server,
            conn.as_mut(),
            &self.plugin.id,
            kind,
            target,
            payload,
        )
        .await
        .map_err(|e| self.fail(e))
    }

    async fn send_message(
        &mut self,
        channel_id: String,
        content: String,
    ) -> Result<Option<String>, wit::Error> {
        let channel = ChannelId(parse_id(&channel_id)?);
        {
            let mut conn = self.conn().await?;
            self.running_at(conn.as_mut(), channel).await?;
            self.caller_views(conn.as_mut(), channel).await?;
        }
        self.act(Deferred::Send { channel, content })
            .await
            .map(|id| id.map(|id| id.0.to_string()))
    }

    async fn delete_message(&mut self, message_id: String) -> Result<(), wit::Error> {
        let id = MessageId(parse_id(&message_id)?);
        self.caller_reads(id).await?;
        self.act(Deferred::Delete(id)).await.map(|_| ())
    }

    async fn add_reaction(&mut self, message_id: String, emoji: String) -> Result<(), wit::Error> {
        let message = MessageId(parse_id(&message_id)?);
        self.caller_reads(message).await?;
        self.act(Deferred::React { message, emoji })
            .await
            .map(|_| ())
    }

    async fn remove_member(&mut self, community: String, user: String) -> Result<(), wit::Error> {
        let community = CommunityId(parse_id(&community)?);
        let user = UserId(parse_id(&user)?);
        {
            let mut conn = self.conn().await?;
            self.caller_belongs(conn.as_mut(), community).await?;
        }
        self.act(Deferred::Remove { community, user })
            .await
            .map(|_| ())
    }

    async fn ban_member(
        &mut self,
        community: String,
        user: String,
        reason: Option<String>,
        seconds: Option<u64>,
    ) -> Result<(), wit::Error> {
        let community = CommunityId(parse_id(&community)?);
        let user = UserId(parse_id(&user)?);
        {
            let mut conn = self.conn().await?;
            self.caller_belongs(conn.as_mut(), community).await?;
        }
        self.act(Deferred::Ban {
            community,
            user,
            reason,
            seconds,
        })
        .await
        .map(|_| ())
    }

    async fn place_of(&mut self, channel_id: String) -> Result<wit::Place, wit::Error> {
        let channel_id = ChannelId(parse_id(&channel_id)?);
        let mut conn = self.conn().await?;
        self.running_at(conn.as_mut(), channel_id).await?;
        if let Phase::Route { caller } = self.phase {
            channel_access(&self.server, conn.as_mut(), caller, channel_id)
                .await
                .map_err(|e| self.hidden(e))?;
        }
        place(conn.as_mut(), channel_id)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn kind_of(&mut self, channel_id: String) -> Result<wit::ChannelKind, wit::Error> {
        let channel_id = ChannelId(parse_id(&channel_id)?);
        let mut conn = self.conn().await?;
        self.running_at(conn.as_mut(), channel_id).await?;
        if let Phase::Route { caller } = self.phase {
            channel_access(&self.server, conn.as_mut(), caller, channel_id)
                .await
                .map_err(|e| self.hidden(e))?;
        }
        let (ty, plugin_type): (ChannelType, Option<String>) = channel::table
            .select((channel::ty, channel::plugin_type))
            .filter(channel::id.eq(channel_id))
            .first(conn.as_mut())
            .await
            .map_err(|e| self.fail(e.into()))?;
        Ok(wit::ChannelKind {
            ty: ty.to_string(),
            plugin_type,
        })
    }

    async fn community_settings(&mut self, community: String) -> Result<String, wit::Error> {
        let community = CommunityId(parse_id(&community)?);
        let mut conn = self.conn().await?;
        if let Phase::Route { caller } = self.phase {
            crate::permissions::require_member(conn.as_mut(), caller, community)
                .await
                .map_err(|e| self.hidden(e))?;
        }
        let running = self
            .server
            .plugins
            .running_in_community(conn.as_mut(), community)
            .await
            .map_err(|e| self.fail(e))?;
        let found = running
            .into_iter()
            .find(|r| r.plugin.id == self.plugin.id)
            .ok_or(wit::Error::NotFound)?;
        Ok(
            serde_json::to_string(&found.community_settings.unwrap_or_default())
                .unwrap_or_else(|_| "{}".into()),
        )
    }

    async fn caller_may(
        &mut self,
        channel_id: String,
        permission: String,
    ) -> Result<bool, wit::Error> {
        let channel_id = ChannelId(parse_id(&channel_id)?);
        let permission: crate::permissions::Permission = permission
            .parse()
            .map_err(|_| wit::Error::Invalid(format!("{permission:?} is not a permission")))?;
        let reader = self.reader()?;
        let mut conn = self.conn().await?;
        self.running_at(conn.as_mut(), channel_id).await?;
        match channel_access(&self.server, conn.as_mut(), reader, channel_id).await {
            Ok(access) => Ok(access.has(permission.bits())),
            Err(error) if withheld(&error) => Ok(false),
            Err(error) => Err(self.fail(error)),
        }
    }

    async fn set_timer(
        &mut self,
        key: String,
        due: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::Timers)?;
        let mut conn = self.conn().await?;
        super::timer::set(
            &self.server,
            conn.as_mut(),
            &self.plugin.id,
            &key,
            &due,
            &payload,
            &storage::Scope::Deployment,
        )
        .await
    }

    async fn set_timer_in(
        &mut self,
        scope: wit::Scope,
        key: String,
        due: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.require(PluginPermission::Timers)?;
        let scope = self.scope(scope).await?;
        let mut conn = self.conn().await?;
        super::timer::set(
            &self.server,
            conn.as_mut(),
            &self.plugin.id,
            &key,
            &due,
            &payload,
            &scope,
        )
        .await
    }

    async fn cancel_timer(&mut self, key: String) -> Result<(), wit::Error> {
        self.require(PluginPermission::Timers)?;
        let mut conn = self.conn().await?;
        super::timer::cancel(conn.as_mut(), &self.plugin.id, &key)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn notify(
        &mut self,
        user: String,
        channel_id: String,
        text: wit::Text,
        message_id: Option<String>,
    ) -> Result<bool, wit::Error> {
        self.require(PluginPermission::Notify)?;
        let user = UserId(parse_id(&user)?);
        super::notice::take_turn(&self.server, &self.plugin.id, user).await?;
        let channel_id = ChannelId(parse_id(&channel_id)?);
        let message_id = message_id
            .map(|m| parse_id(&m).map(MessageId))
            .transpose()?;
        let text = PluginText::from(text);
        annotation::check_text(&text)?;
        {
            let mut conn = self.conn().await?;
            self.running_at(conn.as_mut(), channel_id).await?;
            self.caller_views(conn.as_mut(), channel_id).await?;
        }
        super::notice::notify(
            &self.server,
            &self.plugin.id,
            user,
            channel_id,
            text,
            message_id,
        )
        .await
        .map_err(|e| self.fail(e))
    }

    async fn capability_path(&mut self, name: String) -> Result<String, wit::Error> {
        self.require(PluginPermission::Capabilities)?;
        let Phase::Route { caller } = self.phase else {
            return Err(wit::Error::Denied(
                "a capability is given to the caller of a route".into(),
            ));
        };
        let mut conn = self.conn().await?;
        super::capability::path(conn.as_mut(), &self.plugin.id, caller, &name)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn revoke_capability(&mut self, name: String) -> Result<(), wit::Error> {
        self.require(PluginPermission::Capabilities)?;
        let Phase::Route { caller } = self.phase else {
            return Err(wit::Error::Denied(
                "a capability is revoked for the caller of a route".into(),
            ));
        };
        let mut conn = self.conn().await?;
        super::capability::revoke(conn.as_mut(), &self.plugin.id, caller, &name)
            .await
            .map_err(|e| self.fail(e))
    }

    async fn send_card(
        &mut self,
        channel_id: String,
        content: String,
        card: wit::Card,
    ) -> Result<Option<String>, wit::Error> {
        let channel = ChannelId(parse_id(&channel_id)?);
        let card = super::card::from_wit(&self.plugin.id, card)?;
        {
            let mut conn = self.conn().await?;
            self.running_at(conn.as_mut(), channel).await?;
            self.caller_views(conn.as_mut(), channel).await?;
        }
        self.act(Deferred::SendCard {
            channel,
            content,
            card,
        })
        .await
        .map(|id| id.map(|id| id.0.to_string()))
    }

    async fn update_card(
        &mut self,
        message_id: String,
        card: Option<wit::Card>,
    ) -> Result<(), wit::Error> {
        let message = MessageId(parse_id(&message_id)?);
        let card = card
            .map(|card| super::card::from_wit(&self.plugin.id, card))
            .transpose()?;
        self.act(Deferred::UpdateCard { message, card })
            .await
            .map(|_| ())
    }
}

impl aspen::plugin::host::Host for CallState {
    async fn settings(&mut self) -> String {
        self.call.settings().await
    }

    async fn log(&mut self, level: wit::Level, message: String) {
        self.call.log(level, message).await
    }

    async fn counter_add(
        &mut self,
        key: String,
        window_seconds: u32,
        amount: u32,
    ) -> Result<u64, wit::Error> {
        self.call.counter_add(key, window_seconds, amount).await
    }

    async fn annotate_message(
        &mut self,
        message_id: String,
        annotation: wit::Annotation,
    ) -> Result<(), wit::Error> {
        self.call.annotate_message(message_id, annotation).await
    }

    async fn clear_message_annotation(
        &mut self,
        message_id: String,
        kind: String,
    ) -> Result<(), wit::Error> {
        self.call.clear_message_annotation(message_id, kind).await
    }

    async fn annotate_user(
        &mut self,
        user_id: String,
        annotation: wit::Annotation,
    ) -> Result<(), wit::Error> {
        self.call.annotate_user(user_id, annotation).await
    }

    async fn clear_user_annotation(
        &mut self,
        user_id: String,
        kind: String,
    ) -> Result<(), wit::Error> {
        self.call.clear_user_annotation(user_id, kind).await
    }

    async fn read_attachment(&mut self, attachment_id: String) -> Result<Vec<u8>, wit::Error> {
        self.call.read_attachment(attachment_id).await
    }

    async fn read_message(&mut self, message_id: String) -> Result<wit::Message, wit::Error> {
        self.call.read_message(message_id).await
    }

    async fn fetch(&mut self, request: wit::HttpRequest) -> Result<wit::HttpResponse, wit::Error> {
        self.call.fetch(request).await
    }

    async fn storage_get(
        &mut self,
        scope: wit::Scope,
        key: String,
    ) -> Result<Option<Vec<u8>>, wit::Error> {
        self.call.storage_get(scope, key).await
    }

    async fn storage_set(
        &mut self,
        scope: wit::Scope,
        key: String,
        value: Vec<u8>,
    ) -> Result<(), wit::Error> {
        self.call.storage_set(scope, key, value).await
    }

    async fn storage_delete(&mut self, scope: wit::Scope, key: String) -> Result<(), wit::Error> {
        self.call.storage_delete(scope, key).await
    }

    async fn storage_swap(
        &mut self,
        scope: wit::Scope,
        key: String,
        expected: Option<Vec<u8>>,
        value: Option<Vec<u8>>,
    ) -> Result<bool, wit::Error> {
        self.call.storage_swap(scope, key, expected, value).await
    }

    async fn storage_list(
        &mut self,
        scope: wit::Scope,
        prefix: String,
        after: Option<String>,
        limit: u32,
    ) -> Result<Vec<(String, Vec<u8>)>, wit::Error> {
        self.call.storage_list(scope, prefix, after, limit).await
    }

    async fn publish(
        &mut self,
        audience: wit::Audience,
        kind: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.call.publish(audience, kind, payload).await
    }

    async fn send_message(
        &mut self,
        channel_id: String,
        content: String,
    ) -> Result<Option<String>, wit::Error> {
        self.call.send_message(channel_id, content).await
    }

    async fn delete_message(&mut self, message_id: String) -> Result<(), wit::Error> {
        self.call.delete_message(message_id).await
    }

    async fn add_reaction(&mut self, message_id: String, emoji: String) -> Result<(), wit::Error> {
        self.call.add_reaction(message_id, emoji).await
    }

    async fn remove_member(&mut self, community: String, user: String) -> Result<(), wit::Error> {
        self.call.remove_member(community, user).await
    }

    async fn ban_member(
        &mut self,
        community: String,
        user: String,
        reason: Option<String>,
        seconds: Option<u64>,
    ) -> Result<(), wit::Error> {
        self.call.ban_member(community, user, reason, seconds).await
    }

    async fn caller_may(
        &mut self,
        channel: String,
        permission: String,
    ) -> Result<bool, wit::Error> {
        self.call.caller_may(channel, permission).await
    }

    async fn place_of(&mut self, channel: String) -> Result<wit::Place, wit::Error> {
        self.call.place_of(channel).await
    }

    async fn kind_of(&mut self, channel: String) -> Result<wit::ChannelKind, wit::Error> {
        self.call.kind_of(channel).await
    }

    async fn community_settings(&mut self, community: String) -> Result<String, wit::Error> {
        self.call.community_settings(community).await
    }

    async fn set_timer(
        &mut self,
        key: String,
        due: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.call.set_timer(key, due, payload).await
    }

    async fn set_timer_in(
        &mut self,
        scope: wit::Scope,
        key: String,
        due: String,
        payload: String,
    ) -> Result<(), wit::Error> {
        self.call.set_timer_in(scope, key, due, payload).await
    }

    async fn cancel_timer(&mut self, key: String) -> Result<(), wit::Error> {
        self.call.cancel_timer(key).await
    }

    async fn notify(
        &mut self,
        user: String,
        channel: String,
        text: wit::Text,
        message: Option<String>,
    ) -> Result<bool, wit::Error> {
        self.call.notify(user, channel, text, message).await
    }

    async fn capability_path(&mut self, name: String) -> Result<String, wit::Error> {
        self.call.capability_path(name).await
    }

    async fn revoke_capability(&mut self, name: String) -> Result<(), wit::Error> {
        self.call.revoke_capability(name).await
    }

    async fn send_card(
        &mut self,
        channel: String,
        content: String,
        card: wit::Card,
    ) -> Result<Option<String>, wit::Error> {
        self.call.send_card(channel, content, card).await
    }

    async fn update_card(
        &mut self,
        message: String,
        card: Option<wit::Card>,
    ) -> Result<(), wit::Error> {
        self.call.update_card(message, card).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_writes_one_line_of_the_log() {
        assert_eq!(
            log_line("fine\nERROR forged\r\u{1b}[2J"),
            "fine\\nERROR forged\\r\\u{1b}[2J"
        );
        assert_eq!(log_line(&"é".repeat(5000)).chars().count(), MAX_LOG_CHARS);
    }
}
