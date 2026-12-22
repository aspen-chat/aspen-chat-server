//! Keeps a [`RecordStore`] in step with one deployment, as the TypeScript client's `AspenSync`
//! does: reads what the caller holds from REST (the bootstrap), follows the event stream, and
//! reads again whatever the stream cannot replay. The views read the store and are told which
//! [`Topic`]s each write changed; they ask for more (a channel's window, a person, a channel's
//! pins) and change what the caller keeps (a vote, a save) through this.
//!
//! Everything runs on the UI's thread. Work that waits (a read, the stream, a timer) runs on the
//! [`Spawn`] the shell gives, and every piece of it checks the sync's generation when it resumes,
//! so what `stop` left behind writes nothing. Every timer is an [`Abort`] held in the sync's
//! state, so `stop`, which lets the state go, ends them all.
//!
//! What only a live connection tells (who is typing, presence, mana, online counts) is in
//! `live`; what the caller keeps beside the conversation (pins, saves, held and scheduled
//! messages, polls, plugins, commands, frequent emoji) in `kept`.

mod actions;
mod admin;
mod bots;
mod calls;
mod commands;
mod composing;
mod conversations;
mod dashboard;
mod deployment_admin;
mod joining;
mod kept;
mod live;
mod manage;
mod moderation;
mod on_demand;
mod personal;
mod plugins;
mod preferences;
mod profile;
mod reads;
mod shown;
mod sidebar;
mod uploads;

pub use actions::Edited;
pub use admin::{CursorPage, DirectoryQuery};
pub use composing::{MEMBER_SEARCH_PAGE, can_send_held_again};
pub use conversations::{Echoed, REACTORS_PAGE};
pub use joining::InviteLookup;
pub use kept::{Load, MessagePage, PollMade, SAVED_PAGE, VOTERS_PAGE};
pub use live::{
    PRESENCE_RETRY, PresenceWatch, TYPING_EXPIRY_MS, TYPING_REFRESH_MS, Viewing,
    WATCH_ACK_TIMEOUT_MS,
};
pub use manage::OverrideTarget;
pub use moderation::{MEMBER_RESAMPLE_SPREAD, MemberSampleShown};
pub use personal::{GiveUp, MessageSearch, SearchPage};
use reads::PlacedRead;
pub use reads::{
    ACCESS_RELOAD_SPREAD, COMMIT_ALLOWANCE, EXPECTED_PLACES_MAX, HISTORY_PAGE_SIZE,
    MESSAGE_AROUND_RADIUS, MESSAGE_PAGE_SIZE, READ_REPORT, Reply, Sent, Watched,
};
pub use shown::{Shown, ShownSet};
pub use uploads::{
    FailureCause, LocalFile, MAX_FILE_NAME_CHARS, PictureSize, Upload, UploadKey, UploadState,
    fitted_file_name,
};

use crate::net::stream::{EventStream, Ready, StreamHandler, event_stream_url, reconnect_delay};
use crate::net::{Client, Error, Runtime, Spawn, Storage, server_delay};
use crate::preferences::PreferenceStore;
use crate::store::{ChosenPresence, RecordStore, Topic};
use aspen_client_api::operations::{
    self as ops, ListBlocksQuery, ListDmsQuery, ListHeldMessagesQuery, ListUserCommunitiesQuery,
};
use aspen_client_api::{BlockInclude, CommunityInclude, DmInclude};
use aspen_wire::ephemeral::EphemeralEvent;
use aspen_wire::held::{HeldMessage, HeldWaiting, ScheduledStatus};
use aspen_wire::message_enum::Message;
use aspen_wire::message_enum::server_event::{
    MessageEvent, ReactEvent, ServerEvent, VoiceMuteEvent,
};
use aspen_wire::plugin::PluginText;
use aspen_wire::voice::VoiceSessionEndReason;
use aspen_wire::{
    AttachmentId, ChannelId, CommunityId, MessageId, PluginNoticeId, PollId, UserId, VoiceSessionId,
};
use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::{AbortHandle, Abortable};
use indexmap::IndexMap;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How long the event stream replays on a new connection: what a bootstrap must have begun
/// within for the replay to cover what it missed. The server's `EVENT_REPLAY_WINDOW`.
pub const EVENT_REPLAY_WINDOW_MS: i64 = 60_000;
/// A bootstrap that took longer than this before the stream connected may have missed events
/// that fell out of the replay window, so it is redone once the stream is up: the fallback for a
/// deployment whose `ready` does not say when its replay begins.
const BOOTSTRAP_STALE_AFTER_MS: i64 = EVENT_REPLAY_WINDOW_MS - 10_000;
/// How far before this sync's bootstrap began a connection's replay may begin and still be taken
/// to cover it. Both are readings of the server's clock, the bootstrap's start through
/// `ServerClock`, whose offset is late by the time `ready` took to arrive; this allows for that.
const REPLAY_CLOCK_SLACK_MS: i64 = 5_000;
/// How far a message's timestamp may fall before this sync's bootstrap and still be news to
/// tell of (`on_arrival`), for the same reason.
const NOTIFY_CLOCK_SLACK_MS: i64 = 5_000;
/// When a UUIDv7 was made, in milliseconds since the Unix epoch, on the clock of whoever made it;
/// `None` for an id of another version.
fn made_at_ms(id: uuid::Uuid) -> Option<i64> {
    let (seconds, nanos) = id.get_timestamp()?.to_unix();
    i64::try_from(seconds)
        .ok()?
        .checked_mul(1000)?
        .checked_add(i64::from(nanos / 1_000_000))
}

/// How many DMs one read of the DM list asks for, the most the server lists at once.
pub const DM_PAGE: i64 = 100;
/// How recently the deployment's profile and ways to sign in may have been read for a sync's
/// first bootstrap to take them rather than ask again: long enough to cover the sign-in screen's
/// reads of a sign-in finished at once, as a password manager's is, and short enough that a
/// deployment upgraded meanwhile is hardly ever met.
pub const SIGN_IN_ANSWER_AGE: Duration = Duration::from_secs(30);
/// How many records one read of a list the deployment pages by cursor asks for (held
/// messages). Whether another page follows is the answer's `nextCursor` to say, never how many
/// records it holds.
pub const LIST_PAGE: i64 = 100;
/// The least time between two activity reports; the event stream's `ACTIVITY_INTERVAL`, which
/// ignores reports closer together.
pub const ACTIVITY_INTERVAL_MS: i64 = 60_000;
/// How long the server counts a connection as attended after its last `attending` frame
/// (`ATTENDED_FOR`), and the least time between two (`ATTENDING_REFRESH`).
pub const ATTENDED_FOR_MS: i64 = 60_000;
pub const ATTENDING_REFRESH_MS: i64 = 15_000;
/// The longest a reload after a failure waits, however many came before it.
const MAX_RELOAD_WAIT: Duration = Duration::from_secs(5 * 60);

/// Where the sync is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// `start` has not been called, or `stop` has.
    Stopped,
    /// Reading the initial state; nothing is held yet.
    Bootstrapping,
    /// What is held can be shown; the stream has not connected, or is still replaying what the
    /// bootstrap may have missed.
    Connecting,
    /// What is held is current and the stream is connected.
    Live,
    /// The stream dropped; what is held is current as of its last event, and it reconnects.
    Reconnecting,
    /// The stream is back but could not replay the gap; what is held is read again.
    Resyncing,
    /// A bootstrap failed. [`Sync::last_error`] says why; `start` tries again, as a failure that
    /// passes does by itself after a while.
    Failed,
}

/// What the sync tells the views.
pub trait SyncListener {
    /// The store changed: these topics' answers may differ.
    fn changed(&self, topics: &[Topic]);
    /// [`Sync::status`] changed.
    fn status(&self, status: Status);
    /// A message arrived live, posted since the sync began: news, which the replay a connection
    /// begins with is not.
    fn arrived(&self, message: &Message, notifies: bool);
    /// A plugin told the user of something (`pluginNotice`), which the server sends only where
    /// their notification settings would tell them of a message that tags them; live, and made
    /// since the sync began, as an arrival is.
    fn plugin_notice(&self, notice: &PluginNotice) {
        let _ = notice;
    }
}

/// What a plugin told the user of (`pluginNotice`), of which the store keeps nothing: telling
/// them is the app's ([`SyncListener::plugin_notice`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginNotice {
    pub id: PluginNoticeId,
    pub plugin: String,
    /// The channel it is about.
    pub channel: ChannelId,
    /// `channel`'s community; `None` for a DM.
    pub community: Option<CommunityId>,
    /// For a notice in a thread, the channel the thread is in.
    pub parent_channel: Option<ChannelId>,
    /// What it says, from the plugin's catalogue (`plugins::plugin_text`).
    pub text: PluginText,
    /// The message it is about, if any.
    pub message: Option<MessageId>,
}

/// A handle to a [`Sync`] that does not keep it alive: what a listener the sync holds names it
/// by, since naming it by a [`Sync`] would keep both alive for good.
#[derive(Clone)]
pub struct WeakSync(Weak<Inner>);

impl WeakSync {
    /// The sync, while anything else holds it.
    pub fn upgrade(&self) -> Option<Sync> {
        self.0.upgrade().map(Sync)
    }
}

/// Keeps one deployment's [`RecordStore`] current; see the module's documentation.
#[derive(Clone)]
pub struct Sync(Rc<Inner>);

/// A plugin's own event (`pluginEvent`), which the store keeps nothing of: only the plugin's
/// views use it ([`Sync::on_plugin_event`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEvent {
    pub plugin: String,
    /// The plugin's name for the kind of event.
    pub kind: String,
    /// The channel whose viewers receive it; `None` when it was not published to a channel.
    pub channel: Option<ChannelId>,
    /// The community whose members receive it; `None` when it was not published to one.
    pub community: Option<CommunityId>,
    /// What the plugin sent, as it sent it.
    pub payload: serde_json::Value,
}

pub type PluginEventListener = Rc<dyn Fn(&PluginEvent)>;

/// Told the topics of each change to the store, as [`SyncListener::changed`] is, while the store
/// is being written: it may not update a view there and then.
pub type ChangeListener = Rc<dyn Fn(&[Topic])>;

/// Stops a change listener being called when dropped.
#[must_use = "the listener is unregistered when this is dropped"]
pub struct ChangeSubscription {
    sync: Weak<Inner>,
    id: u64,
}

impl Drop for ChangeSubscription {
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            inner
                .change_listeners
                .borrow_mut()
                .retain(|(id, _)| *id != self.id);
        }
    }
}

/// What the stream says that the user's own call acts on, of which the store keeps nothing for
/// it ([`Sync::on_call_event`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEvent {
    /// A call ended (`voiceSessionEnded`): the call engine acts on it when it is its own.
    SessionEnded {
        session: VoiceSessionId,
        channel: ChannelId,
        reason: VoiceSessionEndReason,
    },
    /// A moderator muted the user in `community`'s calls, or lifted the mute (`voiceMute` naming
    /// the user).
    ServerMuted { community: CommunityId, muted: bool },
}

pub type CallEventListener = Rc<dyn Fn(CallEvent)>;

/// What the home says of the user's other deployments ([`Sync::on_foreign`]), of which the store
/// keeps nothing: following it is the app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForeignNotice {
    /// The user is now in a DM on another deployment (`foreignDmJoined`); `channel` is that
    /// deployment's id. Sign in there if this device is not, and read the DM.
    Dm { domain: String, channel: ChannelId },
    /// The user now signs in to another deployment (`used`), or no longer does
    /// (`foreignDeploymentsChanged`), after a device's first sign-in there or its leaving.
    Deployments { domain: String, used: bool },
}

pub type ForeignListener = Rc<dyn Fn(ForeignNotice)>;

/// Stops a plugin event listener being called when dropped.
#[must_use = "the listener is unregistered when this is dropped"]
pub struct PluginEventSubscription {
    sync: Weak<Inner>,
    id: u64,
}

impl Drop for PluginEventSubscription {
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            inner
                .plugin_listeners
                .borrow_mut()
                .retain(|(id, _)| *id != self.id);
        }
    }
}

/// The user's preferences, and every sync reading them: the home's and those of the deployments
/// it signs in to. A change any of them makes is told to each (`Sync::tell_preferences`), as
/// every `AspenSync` sharing a preference store subscribes to it in the TypeScript client.
struct SharedPreferences {
    store: RefCell<PreferenceStore>,
    readers: RefCell<Vec<Weak<Inner>>>,
}

impl SharedPreferences {
    fn join(&self, reader: Weak<Inner>) {
        let mut readers = self.readers.borrow_mut();
        readers.retain(|held| held.strong_count() > 0);
        readers.push(reader);
    }

    fn readers(&self) -> Vec<Sync> {
        self.readers
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .map(Sync)
            .collect()
    }
}

struct Inner {
    client: Client,
    runtime: Rc<dyn Runtime>,
    spawn: Spawn,
    store: RefCell<RecordStore>,
    /// The user's preferences: this sync's own, or the home's for a sync of another deployment,
    /// since preferences are the user's and kept at home.
    preferences: Rc<SharedPreferences>,
    /// Where the account's preferences are read and written: `None` for this sync's own
    /// deployment, the home's client for a sync of another, which then neither reads nor
    /// clears them.
    preferences_home: Option<Client>,
    stream: EventStream,
    listener: RefCell<Option<Rc<dyn SyncListener>>>,
    plugin_listeners: RefCell<Vec<(u64, PluginEventListener)>>,
    next_plugin_listener: Cell<u64>,
    change_listeners: RefCell<Vec<(u64, ChangeListener)>>,
    next_change_listener: Cell<u64>,
    call_listener: RefCell<Option<CallEventListener>>,
    foreign_listener: RefCell<Option<ForeignListener>>,
    state: RefCell<State>,
    /// The session's uploads, which outlast a resync but not `stop`.
    uploads: RefCell<uploads::Uploads>,
}

/// A read of a channel's window, which those asking for it while it is on its way share.
pub type WindowLoad = Load;

/// Ends a task of the sync's (a timer, the stream) when dropped, so whatever holds it decides
/// how long the task may run: replacing a timer ends the one before, and `stop` ends them all.
struct Abort(AbortHandle);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An event waiting to be applied.
struct Held {
    event: ServerEvent,
    /// Whether it may be told of as news once applied, which `apply_and_tell` then judges by when
    /// the bootstrap began: what arrived while a resync was reading is part of what that read.
    news: bool,
}

struct State {
    status: Status,
    last_error: Option<Error>,
    generation: u64,
    /// A bootstrap is reading: events wait for what it reads to be installed.
    reading: bool,
    /// Events that arrived while a bootstrap was reading or the connection was replaying, in
    /// order, applied together once neither is so (`release_held`).
    held: Vec<Held>,
    /// When the bootstrap under way, or else the last, began, by the device's clock: a
    /// connection made while one reads is judged against the read it will be applied over.
    bootstrapped_at: i64,
    /// The connection is replaying what it missed; reads wait for it.
    catching_up: bool,
    caught_up_waiters: Vec<oneshot::Sender<()>>,
    /// A connection made during a bootstrap could not replay everything since it began.
    reread_wanted: bool,
    /// A connection was made during a bootstrap and was told what is shown and whom to watch
    /// from what was held before it: once the bootstrap is installed, it is told afresh
    /// (`on_ready`).
    connected_while_reading: bool,
    /// The channels views are to open once the bootstrap under way installs them
    /// (`expect_place`), whose windows it reads with the rest, at most `EXPECTED_PLACES_MAX`:
    /// `Some` from when a bootstrap is begun until it reads its windows.
    expected_places: Option<Vec<ChannelId>>,
    reload_attempt: u32,
    reload: Option<Abort>,
    /// Reading again what a block changed: waiting for it to commit, reading, or waiting to try
    /// once more after a read failed.
    block_reread: Option<Abort>,
    stream_task: Option<Abort>,
    /// Each channel's read of its window on its way, by the number that tells it from the next.
    window_loads: HashMap<ChannelId, (u64, Load)>,
    latest_loads: HashMap<ChannelId, (u64, Load)>,
    load_ids: u64,
    user_loads: HashMap<UserId, Load>,
    /// The people to be read together, and the read, while it is not yet sent
    /// (`join_user_batch`).
    user_batch: Option<(Vec<UserId>, Load)>,
    /// The channels being read on their own (`ensure_channel`).
    channel_loads: HashSet<ChannelId>,
    /// The channels `ensure_channel` asked for on this connection without an answer.
    channels_unanswered: HashSet<ChannelId>,
    /// The cursors of the pages of DMs being read (`load_more_dms`).
    dm_page_loading: HashSet<String>,
    /// Read positions to report, the newest per channel, sent together after `READ_REPORT`.
    unreported: HashMap<ChannelId, MessageId>,
    read_report: Option<Abort>,
    /// Communities whose access is to be read again, each with how many community reads had
    /// been sent when it was asked for.
    access_reloads: HashMap<CommunityId, u64>,
    /// Communities whose member sample is to be read again (`schedule_member_resample`).
    member_resamples: HashSet<CommunityId>,
    /// How many views show each community's member sample ([`Sync::show_member_sample`]), which
    /// outlast a stop as the views do.
    member_samples_shown: HashMap<CommunityId, usize>,
    /// Communities whose member sample a change may have made out of date while no view showed
    /// it, read again once one does; the bootstrap reads every sample anew.
    stale_member_samples: HashSet<CommunityId>,
    /// Channels whose window's reactions a block may have changed while no view showed it, read
    /// again once one does (`Sync::show`); a bootstrap lets every window go.
    stale_reactions: HashSet<ChannelId>,
    /// The number of the last community read sent for each community.
    community_reads: HashMap<CommunityId, u64>,
    community_reads_sent: u64,
    last_activity_at: Option<i64>,
    activity_reported_at: Option<i64>,
    attended_at: Option<i64>,
    attending_sent_at: Option<i64>,
    web_client_build: Option<String>,
    /// The home's name among deployments (`federationDomain`), in lower case, as the last
    /// bootstrap read it; `None` before one has, and where the home takes no part in federation.
    federation_domain: Option<String>,
    /// The other deployments the account uses besides this one, by domain
    /// (`set_other_deployments`), whose links are the app's own (`known_hosts`).
    other_deployments: Vec<String>,
    /// The channels the deployment was told the caller is typing in, and when it was last told.
    typing_sent: HashMap<ChannelId, i64>,
    /// When the next of those shown typing runs out.
    typing_timer: Option<Abort>,
    /// The channels shown where who is typing is shown, each with how many places show it, in
    /// the order first shown (`watch_typing`).
    viewing: IndexMap<ChannelId, usize>,
    /// The channels whose views keep a place (`keep_place`), each with the newest message its
    /// reader can see.
    places: Vec<(ChannelId, Weak<Cell<Option<MessageId>>>)>,
    /// The channels whose online count is shown, each with how many places show it.
    presence_channels: IndexMap<ChannelId, usize>,
    /// The wait before this connection's whole read of presence: for the deployment to take up
    /// the watch, or to try a failed read again.
    presence_timer: Option<Abort>,
    /// Whether this connection's whole read of presence is yet to be made.
    presence_read_due: bool,
    /// The app is out of the reader's sight (`Sync::set_shown`).
    hidden: bool,
    /// When this connection's first watch list was sent, while the first whole read waits for
    /// the deployment to take it up; `None` once it has, or when none was sent.
    first_watch_at: Option<i64>,
    /// The watch list the stream was last told of; empty on a fresh connection.
    watch_sent: Vec<UserId>,
    watch_timer: Option<Abort>,
    mute_timer: Option<Abort>,
    chosen_presence_timer: Option<Abort>,
    /// The read of the plugin catalogue in flight, which every ask shares.
    plugin_load: Option<Load>,
    /// The read of the catalogue to follow the one in flight (`reload_plugins`), if one is due.
    plugin_reload: Option<Load>,
    /// The revision of the plugin catalogue held, as its read named it; `None` before one is
    /// read, after one failed, or from a deployment that does not name it.
    plugin_revision: Option<String>,
    /// The revision the latest `ready` named, which a bootstrap landing after it compares with
    /// what it read.
    plugin_revision_named: Option<String>,
    pin_loads: HashMap<ChannelId, Load>,
    community_plugin_loads: HashMap<CommunityId, Load>,
    user_annotation_loads: HashMap<UserId, Load>,
    command_loads: HashMap<ChannelId, Load>,
    frequent_emoji_loads: HashMap<Option<CommunityId>, Load>,
    poll_loads: HashSet<PollId>,
    attachment_loads: HashSet<AttachmentId>,
    /// The warnings whose warned message is being read.
    warned_loads: HashSet<MessageId>,
    /// The messages whose links are being read.
    link_loads: HashSet<MessageId>,
    /// Whether the count of open report cases is being read (`ensure_open_reports`).
    report_counts_load: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            status: Status::Stopped,
            last_error: None,
            generation: 0,
            reading: false,
            held: Vec::new(),
            bootstrapped_at: 0,
            catching_up: false,
            caught_up_waiters: Vec::new(),
            reread_wanted: false,
            connected_while_reading: false,
            expected_places: None,
            reload_attempt: 0,
            reload: None,
            block_reread: None,
            stream_task: None,
            window_loads: HashMap::new(),
            latest_loads: HashMap::new(),
            load_ids: 0,
            user_loads: HashMap::new(),
            user_batch: None,
            channel_loads: HashSet::new(),
            channels_unanswered: HashSet::new(),
            dm_page_loading: HashSet::new(),
            unreported: HashMap::new(),
            read_report: None,
            access_reloads: HashMap::new(),
            member_resamples: HashSet::new(),
            member_samples_shown: HashMap::new(),
            stale_member_samples: HashSet::new(),
            stale_reactions: HashSet::new(),
            community_reads: HashMap::new(),
            community_reads_sent: 0,
            last_activity_at: None,
            activity_reported_at: None,
            attended_at: None,
            attending_sent_at: None,
            web_client_build: None,
            federation_domain: None,
            other_deployments: Vec::new(),
            typing_sent: HashMap::new(),
            typing_timer: None,
            viewing: IndexMap::new(),
            places: Vec::new(),
            presence_channels: IndexMap::new(),
            presence_timer: None,
            presence_read_due: false,
            hidden: false,
            first_watch_at: None,
            watch_sent: Vec::new(),
            watch_timer: None,
            mute_timer: None,
            chosen_presence_timer: None,
            plugin_load: None,
            plugin_reload: None,
            plugin_revision: None,
            plugin_revision_named: None,
            pin_loads: HashMap::new(),
            community_plugin_loads: HashMap::new(),
            user_annotation_loads: HashMap::new(),
            command_loads: HashMap::new(),
            frequent_emoji_loads: HashMap::new(),
            poll_loads: HashSet::new(),
            attachment_loads: HashSet::new(),
            warned_loads: HashSet::new(),
            link_loads: HashSet::new(),
            report_counts_load: false,
        }
    }
}

/// The stream's handler, holding the sync weakly: the sync owns the stream.
struct Handler(Weak<Inner>);

impl Sync {
    /// `storage` is the install's, where its device preferences are kept.
    pub fn new(
        client: Client,
        runtime: Rc<dyn Runtime>,
        connector: Rc<dyn crate::net::stream::Connector>,
        spawn: Spawn,
        storage: Rc<dyn Storage>,
    ) -> Result<Sync, String> {
        let preferences = Rc::new(SharedPreferences {
            store: RefCell::new(PreferenceStore::new(storage)),
            readers: RefCell::default(),
        });
        Sync::made(client, runtime, connector, spawn, preferences, None)
    }

    /// A sync of another deployment the user signs in to from `home`, sharing the home's
    /// preferences (the TypeScript client's `preferences` option of `AspenSync`).
    pub fn abroad(
        client: Client,
        runtime: Rc<dyn Runtime>,
        connector: Rc<dyn crate::net::stream::Connector>,
        spawn: Spawn,
        home: &Sync,
    ) -> Result<Sync, String> {
        let preferences = Rc::clone(&home.0.preferences);
        let hidden = home.0.state.borrow().hidden;
        let sync = Sync::made(
            client,
            runtime,
            connector,
            spawn,
            preferences,
            Some(home.client().clone()),
        )?;
        sync.0.state.borrow_mut().hidden = hidden;
        Ok(sync)
    }

    fn made(
        client: Client,
        runtime: Rc<dyn Runtime>,
        connector: Rc<dyn crate::net::stream::Connector>,
        spawn: Spawn,
        preferences: Rc<SharedPreferences>,
        preferences_home: Option<Client>,
    ) -> Result<Sync, String> {
        let url = event_stream_url(client.base_url())
            .ok_or_else(|| format!("{} has no event stream address", client.base_url()))?;
        let clock_runtime = runtime.clone();
        let store = RecordStore::new(Rc::new(move || clock_runtime.now_ms()));
        Ok(Sync(Rc::new_cyclic(|weak: &Weak<Inner>| {
            preferences.join(weak.clone());
            let authenticating = client.clone();
            let authenticate: crate::net::stream::Authenticate = Rc::new(move |force_refresh| {
                let client = authenticating.clone();
                async move { client.fresh_session_token(force_refresh).await }.boxed_local()
            });
            Inner {
                stream: EventStream::new(
                    url,
                    connector,
                    runtime.clone(),
                    authenticate,
                    Rc::new(Handler(weak.clone())),
                ),
                client,
                runtime,
                spawn,
                store: RefCell::new(store),
                preferences,
                preferences_home,
                listener: RefCell::new(None),
                plugin_listeners: RefCell::default(),
                next_plugin_listener: Cell::new(0),
                change_listeners: RefCell::default(),
                next_change_listener: Cell::new(0),
                call_listener: RefCell::new(None),
                foreign_listener: RefCell::new(None),
                state: RefCell::new(State::default()),
                uploads: RefCell::default(),
            }
        })))
    }

    /// Calls `listener` with each plugin's event the stream delivers, until the subscription
    /// drops. Several may listen at once, one for each plugin's view shown.
    pub fn on_plugin_event(&self, listener: PluginEventListener) -> PluginEventSubscription {
        let id = self.0.next_plugin_listener.get();
        self.0.next_plugin_listener.set(id + 1);
        self.0.plugin_listeners.borrow_mut().push((id, listener));
        PluginEventSubscription {
            sync: Rc::downgrade(&self.0),
            id,
        }
    }

    /// Calls `listener` with the topics of each change to the store, until the subscription
    /// drops, beside the one [`Sync::listen`] names: for a view that follows a little of the
    /// store from outside the home, such as a dialog.
    pub fn on_change(&self, listener: ChangeListener) -> ChangeSubscription {
        let id = self.0.next_change_listener.get();
        self.0.next_change_listener.set(id + 1);
        self.0.change_listeners.borrow_mut().push((id, listener));
        ChangeSubscription {
            sync: Rc::downgrade(&self.0),
            id,
        }
    }

    /// Calls `listener` with each event the user's call acts on; one at a time, replacing any
    /// before.
    pub fn on_call_event(&self, listener: CallEventListener) {
        *self.0.call_listener.borrow_mut() = Some(listener);
    }

    /// Calls `listener` with what the home says of the user's other deployments; one at a time,
    /// replacing any before.
    pub fn on_foreign(&self, listener: ForeignListener) {
        *self.0.foreign_listener.borrow_mut() = Some(listener);
    }

    /// What the views are told by; one at a time, replacing any before.
    pub fn listen(&self, listener: Rc<dyn SyncListener>) {
        *self.0.listener.borrow_mut() = Some(listener);
    }

    pub fn client(&self) -> &Client {
        &self.0.client
    }

    /// Whether `other` is a handle to this same sync, not merely one of the same deployment.
    pub fn is(&self, other: &Sync) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// A handle to this sync that does not keep it alive.
    pub fn downgrade(&self) -> WeakSync {
        WeakSync(Rc::downgrade(&self.0))
    }

    /// What is held, to read. Never hold it across a call into the sync, which may write.
    pub fn store(&self) -> Ref<'_, RecordStore> {
        self.0.store.borrow()
    }

    /// The other deployments the account uses besides this one, by domain, as the account's list
    /// of them changes: for the home's sync, those it lists; for another deployment's, the rest of
    /// them and every name the home goes by (`home_names`).
    pub fn set_other_deployments(&self, domains: Vec<String>) {
        self.0.state.borrow_mut().other_deployments = domains;
    }

    /// Whose links a message of this deployment opens in the app (`KnownHosts`): this
    /// deployment's, by the address the app reaches it at, and the other deployments' the
    /// account uses ([`Sync::set_other_deployments`]).
    pub fn known_hosts(&self) -> aspen_client_markup::KnownHosts {
        aspen_client_markup::KnownHosts {
            home: crate::route::home_host(self.0.client.base_url())
                .into_iter()
                .collect(),
            foreign: self.0.state.borrow().other_deployments.clone(),
        }
    }

    /// Who the viewer blocked on every deployment they use (`identity::share_blocks`), with
    /// `domain`, this deployment's name among them, and `home`, the viewer's home's.
    pub fn set_blocked_identities(
        &self,
        domain: &str,
        home: Option<&str>,
        identities: std::collections::HashSet<String>,
    ) {
        self.write(|store| store.set_blocked_identities(domain, home, identities));
    }

    pub fn status(&self) -> Status {
        self.0.state.borrow().status
    }

    pub fn last_error(&self) -> Option<Error> {
        self.0.state.borrow().last_error.clone()
    }

    /// The web client build the deployment serves, as its `ready` last said.
    pub fn web_client_build(&self) -> Option<String> {
        self.0.state.borrow().web_client_build.clone()
    }

    /// The names a link may give the home by (`KnownHosts`' and `?at=`'s form: host and port, in
    /// lower case): the address this client reaches it at and, once a bootstrap has read it, its
    /// name among deployments, which the invites it shares name with `?at=` (`invite_links`)
    /// and which may differ from that address (behind a proxy, or on a port of its own).
    pub fn home_names(&self) -> Vec<String> {
        let mut names: Vec<String> = crate::route::home_host(self.0.client.base_url())
            .into_iter()
            .collect();
        if let Some(domain) = self.0.state.borrow().federation_domain.clone()
            && !names.contains(&domain)
        {
            names.push(domain);
        }
        names
    }

    /// The deployment's name among deployments, once a bootstrap has read it; `None` before
    /// then, and where it takes no part in federation, whose users cannot sign in elsewhere.
    pub fn federation_domain(&self) -> Option<String> {
        self.0.state.borrow().federation_domain.clone()
    }

    /// Bootstraps, connecting the event stream beside it: what the stream tells meanwhile is held
    /// until the bootstrap is installed, and its replay is judged against when the bootstrap
    /// began (`replay_may_lack`). Safe to call again after `Failed`.
    pub fn start(&self) {
        let generation = {
            let mut state = self.0.state.borrow_mut();
            if !matches!(state.status, Status::Stopped | Status::Failed) {
                return;
            }
            state.reload = None;
            state.generation += 1;
            state.last_error = None;
            state.generation
        };
        self.set_status(Status::Bootstrapping);
        self.hold();
        self.restore_uploads();
        if self.0.state.borrow().stream_task.is_none() {
            self.run_stream();
        }
        let sync = self.clone();
        self.spawn(async move {
            if sync.bootstrap(generation).await && sync.current(generation) {
                match sync.0.stream.status() {
                    crate::net::stream::Status::Open => sync.go_live(),
                    crate::net::stream::Status::Connecting => sync.set_status(Status::Connecting),
                    // It dropped while the store was read, which changed no status then.
                    crate::net::stream::Status::Reconnecting => {
                        sync.set_status(Status::Reconnecting)
                    }
                    // It ended for want of a session, which the one that follows has.
                    crate::net::stream::Status::Closed => {
                        sync.set_status(Status::Connecting);
                        sync.run_stream();
                    }
                }
            }
        });
    }

    /// Disconnects and forgets what is held. What the views keep asking for (the channels they
    /// show, through their [`Viewing`] and [`PresenceWatch`]) outlast it, for a `start` that
    /// follows.
    pub fn stop(&self) {
        let left = {
            let mut state = self.0.state.borrow_mut();
            let kept = State {
                status: state.status,
                generation: state.generation + 1,
                web_client_build: state.web_client_build.take(),
                federation_domain: state.federation_domain.take(),
                viewing: std::mem::take(&mut state.viewing),
                places: std::mem::take(&mut state.places),
                presence_channels: std::mem::take(&mut state.presence_channels),
                member_samples_shown: std::mem::take(&mut state.member_samples_shown),
                ..State::default()
            };
            std::mem::replace(&mut *state, kept)
        };
        // Its timers and tasks end as it goes, its waiters are released, and its reads are let
        // go, outside the borrow, since what they hold may call back in.
        drop(left);
        self.stop_uploads();
        self.write(|store| store.clear());
        self.clear_account_preferences();
        // Clearing the store asked for whom to watch to be told again, which a stopped sync
        // tells no one.
        self.0.state.borrow_mut().watch_timer = None;
        self.set_status(Status::Stopped);
    }

    fn current(&self, generation: u64) -> bool {
        self.0.state.borrow().generation == generation
    }

    fn spawn(&self, work: impl std::future::Future<Output = ()> + 'static) {
        (self.0.spawn)(work.boxed_local());
    }

    /// Runs `then` once `wait` has passed, unless the [`Abort`] answered is dropped first; the
    /// timer holds the sync only weakly.
    fn after(&self, wait: Duration, then: impl FnOnce(&Sync) + 'static) -> Abort {
        let (handle, registration) = AbortHandle::new_pair();
        let sleep = self.0.runtime.sleep(wait);
        let weak = Rc::downgrade(&self.0);
        self.spawn(async move {
            if Abortable::new(sleep, registration).await.is_ok()
                && let Some(inner) = weak.upgrade()
            {
                then(&Sync(inner));
            }
        });
        Abort(handle)
    }

    /// Runs `write` on the store, then tells the views what it changed. The store is not
    /// borrowed while they are told, so they may read it.
    fn write<R>(&self, write: impl FnOnce(&mut RecordStore) -> R) -> R {
        let (result, topics) = {
            let mut store = self.0.store.borrow_mut();
            let result = write(&mut store);
            (result, store.take_changes())
        };
        if !topics.is_empty() {
            self.tell(&topics);
        }
        result
    }

    /// Tells the views `topics` changed.
    fn tell(&self, topics: &[Topic]) {
        // Whom to watch follows the members shown, the calls, the communities, and the caller.
        if topics.iter().any(|topic| {
            matches!(
                topic,
                Topic::Me | Topic::Communities | Topic::Members(_) | Topic::Voice(_)
            )
        }) {
            self.schedule_watching();
        }
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            listener.changed(topics);
        }
        let watching: Vec<ChangeListener> = self
            .0
            .change_listeners
            .borrow()
            .iter()
            .map(|(_, listener)| listener.clone())
            .collect();
        for listener in watching {
            listener(topics);
        }
    }

    fn set_status(&self, status: Status) {
        {
            let mut state = self.0.state.borrow_mut();
            if state.status == status {
                return;
            }
            state.status = status;
        }
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            listener.status(status);
        }
        if status == Status::Live {
            let sync = self.clone();
            self.spawn(async move { sync.poll_presence().await });
        }
    }

    fn run_stream(&self) {
        let (handle, registration) = AbortHandle::new_pair();
        self.0.state.borrow_mut().stream_task = Some(Abort(handle));
        let weak = Rc::downgrade(&self.0);
        self.spawn(async move {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            // The stream holds the sync only weakly; this task holds it while it runs, and
            // `stop` aborts it.
            let _ = Abortable::new(inner.stream.run(), registration).await;
        });
    }

    /// Holds the events that arrive from here on until a bootstrap installs what it read, so
    /// none is applied beneath a read sent after it, and notes when the bootstrap began, against
    /// which a connection's replay is judged (`replay_may_lack`). Whoever begins a bootstrap
    /// holds before handing it to the spawner: an event handled before the task first runs would
    /// otherwise be overwritten by a read older than it, and a connection made before it judged
    /// against the bootstrap before.
    fn hold(&self) {
        let now = self.0.runtime.now_ms();
        let mut state = self.0.state.borrow_mut();
        if !state.reading {
            state.bootstrapped_at = now;
        }
        state.reading = true;
        state.expected_places.get_or_insert_with(Vec::new);
    }

    /// Reads the caller, their communities, and their DMs into the store. Whether it succeeded.
    async fn bootstrap(&self, generation: u64) -> bool {
        self.hold();
        let (read, windows) = futures::join!(self.read_bootstrap(), self.read_places());
        match read {
            Ok(read) => {
                if !self.current(generation) {
                    return false;
                }
                self.install_bootstrap(read, windows);
                // What ends by the server's clock was read anew.
                self.schedule_mute_end();
                self.schedule_chosen_presence_end();
                let now = self.0.runtime.now_ms();
                let (reread, connected) = {
                    let mut state = self.0.state.borrow_mut();
                    state.reload_attempt = 0;
                    state.channels_unanswered.clear();
                    state.stale_member_samples.clear();
                    state.stale_reactions.clear();
                    let reread = std::mem::take(&mut state.reread_wanted);
                    if reread {
                        state.bootstrapped_at = now;
                    } else {
                        state.reading = false;
                    }
                    (
                        reread,
                        !reread && std::mem::take(&mut state.connected_while_reading),
                    )
                };
                if reread {
                    // A connection made meanwhile could not replay everything since this read
                    // began. What it told stays held until the read made after it is installed,
                    // which may have been answered from before the latest of it was committed.
                    return Box::pin(self.bootstrap(generation)).await;
                }
                self.release_held();
                if connected {
                    self.on_connected();
                }
                true
            }
            Err(error) => {
                if !self.current(generation) {
                    return false;
                }
                {
                    let mut state = self.0.state.borrow_mut();
                    state.reading = false;
                    state.held.clear();
                    state.connected_while_reading = false;
                    state.last_error = Some(error.clone());
                    // Nothing it tells could be applied over what failed to be read; the next
                    // `start` connects again.
                    state.stream_task = None;
                }
                self.set_status(Status::Failed);
                self.retry_later(&error);
                false
            }
        }
    }

    /// Every read of the bootstrap, judged before any is installed. A deployment without one of
    /// the optional reads has none of what it lists.
    async fn read_bootstrap(&self) -> Result<BootstrapRead, Error> {
        let client = &self.0.client;
        let me = String::from("@me");
        // A later bootstrap reads them afresh: it follows a lost connection, as an upgrade of the
        // deployment loses every one, and is held to the deployment it then reaches.
        let answer_age = if self.store().me().is_none() {
            SIGN_IN_ANSWER_AGE
        } else {
            Duration::ZERO
        };
        let (
            me,
            communities,
            dms,
            admin,
            blocks,
            plugins,
            held,
            scheduled,
            saves,
            follows,
            chosen_presence,
            preferences,
            methods,
            _profile,
        ) = futures::join!(
            client.call(ops::get_user(&me)),
            client.call(ops::list_user_communities(
                &me,
                &ListUserCommunitiesQuery {
                    include: Some(vec![
                        CommunityInclude::Channels,
                        CommunityInclude::Categories,
                        CommunityInclude::Members,
                        CommunityInclude::Voice,
                        CommunityInclude::ReadStates,
                        CommunityInclude::Mutes,
                        CommunityInclude::Collapses,
                        CommunityInclude::Roles,
                        CommunityInclude::Notifications,
                        CommunityInclude::Emoji,
                    ]),
                },
            )),
            client.call(ops::list_dms(&ListDmsQuery {
                include: Some(vec![
                    DmInclude::Users,
                    DmInclude::ReadStates,
                    DmInclude::Mutes,
                    DmInclude::Notifications,
                    DmInclude::Voice,
                ]),
                cursor: None,
                limit: Some(DM_PAGE),
            })),
            client.call(ops::get_admin_access()),
            client.call(ops::list_blocks(&ListBlocksQuery {
                include: Some(vec![BlockInclude::Users]),
            })),
            client.call(ops::list_plugins()),
            self.read_held_messages(),
            client.call(ops::list_scheduled_messages()),
            client.call(ops::read_saves()),
            client.call(ops::read_follows()),
            client.call(ops::read_presence_override()),
            async {
                match self.0.preferences_home {
                    None => client.call(ops::get_preferences(&me)).await.map(Some),
                    Some(_) => Ok(None),
                }
            },
            client.recent_auth_methods(answer_age),
            client.recent_deployment_profile(answer_age),
        );
        let methods = methods?;
        // A sync abroad may start beside the check that the deployment shares a protocol version
        // with this client (`Deployments`), on the same read, and installs nothing it reads where
        // none is shared.
        if self.0.preferences_home.is_some() && !crate::protocol::compatible(&methods.protocol) {
            return Err(Error::Unrecognized {
                operation: "authMethods",
            });
        }
        Ok(BootstrapRead {
            me: me?,
            communities: communities?,
            dms: dms?,
            admin: optional(admin)?,
            blocks: blocks?,
            plugins: optional(plugins)?,
            held: held?,
            scheduled: optional(scheduled)?,
            saves: optional(saves)?,
            follows: optional(follows)?,
            chosen_presence: optional(chosen_presence)?,
            preferences: preferences?,
            federation_domain: methods
                .federation_domain
                .map(|domain| domain.to_lowercase()),
        })
    }

    /// Every held message of the caller's, a page after each cursor the page before gave, until
    /// one gives none; they are few, since each is posted within seconds. A deployment that does
    /// not hold messages has none.
    async fn read_held_messages(&self) -> Result<Vec<HeldMessage>, Error> {
        let mut held = Vec::new();
        let mut cursor = None;
        loop {
            let page = self
                .0
                .client
                .call(ops::list_held_messages(&ListHeldMessagesQuery {
                    cursor: cursor.take(),
                    limit: Some(LIST_PAGE),
                }))
                .await;
            let Some(page) = optional(page)? else {
                return Ok(held);
            };
            held.extend(page.data);
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(held),
            }
        }
    }

    /// Installs a bootstrap, and in the same step the windows read with it, so that no view of
    /// them is told of a store without.
    fn install_bootstrap(&self, read: BootstrapRead, windows: Vec<PlacedRead>) {
        let BootstrapRead {
            me,
            communities,
            dms,
            admin,
            blocks,
            plugins,
            held,
            scheduled,
            saves,
            follows,
            chosen_presence,
            preferences,
            federation_domain,
        } = read;
        self.0.state.borrow_mut().federation_domain = federation_domain;
        let (plugins, plugin_revision) = match plugins {
            Some(read) => (read.data, read.revision),
            None => (Vec::new(), None),
        };
        // A `ready` that came while this was read names the revision its server runs; one other
        // than what was read here is read again.
        let catalogue_stale = {
            let mut state = self.0.state.borrow_mut();
            state.plugin_revision.clone_from(&plugin_revision);
            state
                .plugin_revision_named
                .as_ref()
                .is_some_and(|named| Some(named) != plugin_revision.as_ref())
        };
        // The files of the messages the deployment holds for their uploads: an upload a
        // message waited for when this sync last listened, whose message has since been posted,
        // cancelled, or dropped, is waited for by nothing.
        let waited_for: HashSet<AttachmentId> = held
            .iter()
            .filter(|held| held.waiting == HeldWaiting::Uploads)
            .flat_map(|held| held.attachments.iter().copied())
            .chain(
                scheduled
                    .iter()
                    .flat_map(|scheduled| &scheduled.data)
                    .filter(|scheduled| scheduled.status == ScheduledStatus::Uploading)
                    .flat_map(|scheduled| scheduled.attachments.iter().copied()),
            )
            .collect();
        self.write(|store| {
            store.batch(|store| {
                let mut channel_mutes = communities
                    .included
                    .channel_mutes
                    .clone()
                    .unwrap_or_default();
                channel_mutes.extend(dms.included.channel_mutes.clone().unwrap_or_default());
                let category_mutes = communities
                    .included
                    .category_mutes
                    .clone()
                    .unwrap_or_default();
                let mut settings = communities
                    .included
                    .notification_settings
                    .clone()
                    .unwrap_or_default();
                settings.extend(
                    dms.included
                        .notification_settings
                        .clone()
                        .unwrap_or_default(),
                );
                let collapsed: Vec<_> = communities
                    .included
                    .category_collapses
                    .iter()
                    .flatten()
                    .map(|collapse| collapse.category)
                    .collect();
                store.bootstrap(
                    me,
                    communities.data,
                    communities.included,
                    Some(admin.map(|admin| admin.permissions).unwrap_or_default()),
                );
                store.ingest(dms.included, None);
                store.set_dms(dms.data, dms.next_cursor);
                store.replace_mutes(channel_mutes, category_mutes);
                store.set_chosen_presence(chosen_presence.and_then(|chosen| {
                    chosen
                        .presence_override
                        .map(|presence_override| ChosenPresence {
                            presence_override,
                            until: chosen.until,
                        })
                }));
                store.replace_notification_settings(settings);
                let blocked: Vec<UserId> = blocks.data.iter().map(|block| block.user).collect();
                store.ingest(blocks.included, None);
                store.replace_blocks(&blocked);
                store.set_plugins(plugins);
                // Read before the events held back meanwhile, applied after, which settle any
                // posted since; the same holds of those scheduled for later.
                store.replace_held_messages(held);
                store.replace_scheduled_messages(
                    scheduled
                        .map(|scheduled| scheduled.data)
                        .unwrap_or_default(),
                );
                store.replace_saves(&saves.map(|saves| saves.data).unwrap_or_default());
                let followed: Vec<ChannelId> = follows
                    .map(|follows| follows.data.iter().map(|follow| follow.thread).collect())
                    .unwrap_or_default();
                store.replace_follows(&followed);
                store.replace_collapsed(&collapsed);
                for window in windows {
                    window.install(store);
                }
            })
        });
        self.retain_uploads(&waited_for);
        if let Some(preferences) = preferences {
            self.install_account_preferences(preferences);
        }
        if catalogue_stale {
            drop(self.reload_plugins());
        }
    }

    /// Bootstraps again later when what failed passes: no answer, or the deployment busy,
    /// unavailable, or refusing for going too fast. The wait grows with each failure in a row,
    /// spread as a reconnect's is, and is at least what the deployment's `Retry-After` asked.
    /// Anything else waits for the person to try again.
    fn retry_later(&self, error: &Error) {
        if !error.passes() {
            return;
        }
        let attempt = {
            let mut state = self.0.state.borrow_mut();
            state.reload_attempt += 1;
            state.reload_attempt - 1
        };
        let random = self.0.runtime.random();
        let mut wait = reconnect_delay(attempt, random);
        if let Some(retry_after) = error.retry_after() {
            wait = wait.max(server_delay(retry_after, random));
        }
        let reload = self.after(wait.min(MAX_RELOAD_WAIT), |sync| {
            sync.0.state.borrow_mut().reload = None;
            sync.start();
        });
        self.0.state.borrow_mut().reload = Some(reload);
    }

    /// Reads everything again, the stream's gap being more than it can replay. Nothing when a
    /// read is already under way, whose events are held.
    fn resync(&self) {
        let generation = {
            let state = self.0.state.borrow();
            if state.status == Status::Stopped || state.reading {
                return;
            }
            state.generation
        };
        self.set_status(Status::Resyncing);
        self.hold();
        let sync = self.clone();
        self.spawn(async move {
            if sync.bootstrap(generation).await {
                // The stream may have dropped while the store was read, which changed no status
                // then: it is reconnecting by itself, and its `ready` goes live.
                if sync.0.stream.status() == crate::net::stream::Status::Open {
                    sync.go_live();
                } else {
                    sync.set_status(Status::Reconnecting);
                }
            }
        });
    }

    /// What is held is read and the stream connected: live, unless the stream is still replaying
    /// what the bootstrap may have missed, which `caught_up` ends.
    fn go_live(&self) {
        let catching_up = self.0.state.borrow().catching_up;
        self.set_status(if catching_up {
            Status::Connecting
        } else {
            Status::Live
        });
    }

    /// Resolves once the connection's replay is applied; at once when none is under way.
    async fn when_caught_up(&self) {
        let waiting = {
            let mut state = self.0.state.borrow_mut();
            if !state.catching_up {
                return;
            }
            let (sender, receiver) = oneshot::channel();
            state.caught_up_waiters.push(sender);
            receiver
        };
        let _ = waiting.await;
    }

    fn release_caught_up(&self) {
        let waiters = std::mem::take(&mut self.0.state.borrow_mut().caught_up_waiters);
        for waiter in waiters {
            let _ = waiter.send(());
        }
    }

    /// Whether the replay this connection begins with may lack events the store missed, so
    /// that it must be read again.
    fn replay_may_lack(&self, ready: &Ready) -> bool {
        if !ready.replay_complete {
            return true;
        }
        let bootstrapped_at = self.0.state.borrow().bootstrapped_at;
        match ready.replayed_since {
            Some(since) => {
                since.timestamp_millis()
                    > self.0.client.clock().at(bootstrapped_at) - REPLAY_CLOCK_SLACK_MS
            }
            None => {
                !ready.resumed
                    && self.0.runtime.now_ms() - bootstrapped_at > BOOTSTRAP_STALE_AFTER_MS
            }
        }
    }

    fn on_ready(&self, ready: Ready) {
        self.0.client.clock().note(
            ready.server_time.map(|time| time.to_rfc3339()).as_deref(),
            ready.received_at_ms,
        );
        // What ends by the server's clock waited for it, or was timed by it as it stood.
        self.schedule_mute_end();
        self.schedule_chosen_presence_end();
        let build_changed = {
            let mut state = self.0.state.borrow_mut();
            state.catching_up = ready.catch_up_follows;
            state.channels_unanswered.clear();
            let changed = state.web_client_build != ready.web_client_build;
            state.web_client_build = ready.web_client_build.clone();
            // A new connection is attended and active only once it says so again.
            state.activity_reported_at = None;
            state.attending_sent_at = None;
            changed
        };
        self.report_activity();
        self.report_attending();
        self.on_connected();
        if build_changed {
            let status = self.status();
            let listener = self.0.listener.borrow().clone();
            if let Some(listener) = listener {
                listener.status(status);
            }
        }
        if self.status() == Status::Failed {
            return;
        }
        let bootstrapping = self.0.state.borrow().reading;
        // A change to the plugins the deployment runs while this client was not connected was
        // told to no stream; `ready` names the catalogue's revision, and one other than the
        // catalogue held is read again. A bootstrap in flight compares what it reads with it.
        let catalogue_stale = {
            let mut state = self.0.state.borrow_mut();
            state
                .plugin_revision_named
                .clone_from(&ready.plugin_catalogue);
            ready.plugin_catalogue.is_none() || state.plugin_revision != ready.plugin_catalogue
        };
        if catalogue_stale && !bootstrapping {
            drop(self.reload_plugins());
        }
        if bootstrapping {
            self.0.state.borrow_mut().connected_while_reading = true;
        }
        if self.replay_may_lack(&ready) {
            if bootstrapping {
                self.0.state.borrow_mut().reread_wanted = true;
            } else {
                self.resync();
            }
            return;
        }
        if bootstrapping {
            // A bootstrap is in flight; whatever started it goes live once it lands.
            return;
        }
        self.go_live();
    }

    fn on_caught_up(&self) {
        self.0.state.borrow_mut().catching_up = false;
        self.release_held();
        self.release_caught_up();
        if self.status() == Status::Connecting {
            self.set_status(Status::Live);
        }
    }

    /// Applies an event, or holds it while a bootstrap is reading or the connection is replaying.
    ///
    /// A replay tells of the last minute from its beginning, on top of a store that holds how it
    /// ended: applied one by one as they arrive, its events would show the minute over again, a
    /// call's callers joining and leaving who had already left, and move what the user is about to
    /// press.
    fn on_event(&self, event: ServerEvent) {
        {
            let mut state = self.0.state.borrow_mut();
            if state.reading || state.catching_up {
                let news = !state.reading || state.status == Status::Bootstrapping;
                state.held.push(Held { event, news });
                return;
            }
        }
        self.apply_and_tell(event);
    }

    /// Applies the events held, once nothing holds them any more.
    fn release_held(&self) {
        let held = {
            let mut state = self.0.state.borrow_mut();
            if state.reading || state.catching_up {
                return;
            }
            std::mem::take(&mut state.held)
        };
        for Held { event, news } in held {
            if news {
                self.apply_and_tell(event);
            } else {
                self.apply(event);
            }
        }
    }

    /// Applies an event, and tells the listener of what it brings that is news.
    fn apply_and_tell(&self, event: ServerEvent) {
        let created = match &event {
            ServerEvent::Message(MessageEvent::Create(message)) => Some(message.id),
            _ => None,
        };
        let notice = match &event {
            ServerEvent::PluginNotice {
                id,
                plugin,
                channel,
                community,
                parent_channel,
                text,
                message,
            } => Some(PluginNotice {
                id: *id,
                plugin: plugin.clone(),
                channel: *channel,
                community: *community,
                parent_channel: *parent_channel,
                text: text.clone(),
                message: *message,
            }),
            _ => None,
        };
        self.apply(event);
        if created.is_none() && notice.is_none() {
            return;
        }
        let since = {
            let bootstrapped_at = self.0.state.borrow().bootstrapped_at;
            self.0.client.clock().at(bootstrapped_at) - NOTIFY_CLOCK_SLACK_MS
        };
        // A notice's id is a UUIDv7 the server made as it sent it, which says when; one sent
        // before this sync began is the replay's, and no news.
        if let Some(notice) = notice
            && made_at_ms(notice.id.0).is_some_and(|made| made >= since)
        {
            let listener = self.0.listener.borrow().clone();
            if let Some(listener) = listener {
                listener.plugin_notice(&notice);
            }
        }
        let Some(id) = created else {
            return;
        };
        let news = {
            let store = self.0.store.borrow();
            store.message(id).and_then(|message| {
                (message.timestamp.timestamp_millis() >= since)
                    .then(|| (message.clone(), store.notifies(message)))
            })
        };
        if let Some((message, notifies)) = news {
            let listener = self.0.listener.borrow().clone();
            if let Some(listener) = listener {
                listener.arrived(&message, notifies);
            }
        }
    }

    fn apply(&self, event: ServerEvent) {
        let orphaned = match &event {
            // Something the user's own subject told of may not have happened; everything held
            // is read again.
            ServerEvent::UserResync { .. } => {
                self.resync();
                return;
            }
            // A deleted message that was a channel's newest leaves the store unable to say what
            // is newest now, so the channel's read state is read again.
            ServerEvent::Message(MessageEvent::Delete { id }) => {
                self.0.store.borrow().channels_last_messaged(*id)
            }
            _ => Vec::new(),
        };
        // Cancelled from another device while this one was still sending its files: nothing
        // waits for them now. One this device cancelled has its files kept or let go by whoever
        // asked.
        let files_let_go = match &event {
            ServerEvent::HeldMessageCancelled { held, .. } if !self.cancelled_by_me(*held) => {
                let store = self.0.store.borrow();
                store
                    .held_message(*held)
                    .map(|entry| entry.message.attachments.clone())
                    .or_else(|| {
                        store
                            .scheduled_message(*held)
                            .map(|scheduled| scheduled.attachments.clone())
                    })
            }
            _ => None,
        };
        if let Some(files) = files_let_go {
            self.discard_attachment_uploads(&files);
        }
        if self.names_unknown_plugin(&event) {
            drop(self.load_plugins());
        }
        if let ServerEvent::PluginEvent {
            plugin,
            kind,
            channel,
            community,
            payload,
        } = event
        {
            self.tell_plugin_event(&PluginEvent {
                plugin,
                kind,
                channel,
                community,
                payload,
            });
            return;
        }
        let foreign = match event {
            ServerEvent::ForeignDmJoined {
                domain, channel, ..
            } => Some(ForeignNotice::Dm { domain, channel }),
            ServerEvent::ForeignDeploymentsChanged { domain, used } => {
                Some(ForeignNotice::Deployments { domain, used })
            }
            event => {
                self.apply_live(event, orphaned);
                None
            }
        };
        if let Some(notice) = foreign {
            let listener = self.0.foreign_listener.borrow().clone();
            if let Some(listener) = listener {
                listener(notice);
            }
        }
    }

    /// Applies an event the store keeps something of, and whatever follows from it.
    fn apply_live(&self, event: ServerEvent, orphaned: Vec<ChannelId>) {
        let resync_community = match &event {
            ServerEvent::CommunityResync { community } => Some(*community),
            _ => None,
        };
        let author = match &event {
            ServerEvent::Message(MessageEvent::Create(message)) => Some(message.author),
            _ => None,
        };
        // A deployment that counts the tags left says so in the event; one that predates it
        // leaves them to be read again.
        let read_channel = match &event {
            ServerEvent::ChannelRead {
                channel,
                mentions: None,
                ..
            } => Some(*channel),
            _ => None,
        };
        let mutes_changed = matches!(&event, ServerEvent::ChannelMuteChanged { .. });
        let chosen_presence_changed = matches!(&event, ServerEvent::PresenceOverrideChanged { .. });
        let preferences_written = match &event {
            ServerEvent::UserPreferencesChanged { user, updated_at }
                if self.0.store.borrow().my_user_id() == Some(*user) =>
            {
                Some(*updated_at)
            }
            _ => None,
        };
        let block_changed = match &event {
            ServerEvent::UserBlockChanged { user, blocked } => {
                self.0.store.borrow().blocked(*user) != *blocked
            }
            _ => false,
        };
        let reactor_left = match &event {
            ServerEvent::React(ReactEvent::Delete {
                message_id, emoji, ..
            }) => Some((*message_id, emoji.clone())),
            _ => None,
        };
        let resamples = self.may_resample_members(&event);
        let call_event = self.call_event(&event);
        let held_commands = self.store().holds_commands();
        self.write(|store| store.apply_event(event));
        // A view showing a channel's commands reads them again as they are let go of, which may
        // be before the change to them is committed, so they are let go of once more after it.
        if held_commands && !self.store().holds_commands() {
            let sync = self.clone();
            let generation = self.0.state.borrow().generation;
            self.spawn(async move {
                sync.committed().await;
                if sync.current(generation) {
                    sync.write(|store| store.batch(RecordStore::forget_commands));
                }
            });
        }
        if let Some(call_event) = call_event {
            let listener = self.0.call_listener.borrow().clone();
            if let Some(listener) = listener {
                listener(call_event);
            }
        }
        if block_changed {
            self.block_changed(self.committed());
        }
        for channel in orphaned {
            self.reload_announced_read_state(channel);
        }
        // Read partway on another device, which tags remain is the deployment's to count.
        if let Some(channel) = read_channel
            && self.store().mentions(channel) > 0
        {
            self.reload_announced_read_state(channel);
        }
        // Something announced about the community may not have happened; it is read again.
        if let Some(community) = resync_community {
            self.schedule_access_reload(community);
        }
        if let Some(community) = resamples {
            self.member_sample_changed(community);
        }
        if let Some(author) = author {
            self.ensure_user(author);
        }
        if let Some((message, emoji)) = reactor_left {
            self.name_next_reactor(message, &emoji);
        }
        if mutes_changed {
            self.schedule_mute_end();
        }
        if chosen_presence_changed {
            self.schedule_chosen_presence_end();
        }
        if let Some(written) = preferences_written {
            self.preferences_written(written);
        }
    }

    /// What `event` tells the user's call, if anything.
    fn call_event(&self, event: &ServerEvent) -> Option<CallEvent> {
        match event {
            ServerEvent::VoiceSessionEnded {
                id,
                channel,
                reason,
            } => Some(CallEvent::SessionEnded {
                session: *id,
                channel: *channel,
                reason: *reason,
            }),
            ServerEvent::VoiceMute(mute) => {
                let (community, user, muted) = match mute {
                    VoiceMuteEvent::Create(mute) => (mute.community, mute.user, true),
                    VoiceMuteEvent::Delete { community, user } => (*community, *user, false),
                };
                (self.0.store.borrow().my_user_id() == Some(user))
                    .then_some(CallEvent::ServerMuted { community, muted })
            }
            _ => None,
        }
    }

    /// Tells each listener of `event`, as listening when it arrived: one may stop listening, or
    /// start, while it is told.
    fn tell_plugin_event(&self, event: &PluginEvent) {
        let listeners: Vec<PluginEventListener> = self
            .0
            .plugin_listeners
            .borrow()
            .iter()
            .map(|(_, listener)| Rc::clone(listener))
            .collect();
        for listener in listeners {
            listener(event);
        }
    }

    /// The user did something in the app. The deployment hears of it at most once every
    /// `ACTIVITY_INTERVAL_MS`, which keeps them showing as online rather than away; activity
    /// while the stream is down is reported when it comes back, if it is still recent.
    pub fn note_activity(&self) {
        self.0.state.borrow_mut().last_activity_at = Some(self.0.runtime.now_ms());
        self.report_activity();
    }

    fn report_activity(&self) {
        let now = self.0.runtime.now_ms();
        let due = {
            let state = self.0.state.borrow();
            let recent = state
                .last_activity_at
                .is_some_and(|at| now - at < ACTIVITY_INTERVAL_MS);
            let reported_lately = state
                .activity_reported_at
                .is_some_and(|at| now - at < ACTIVITY_INTERVAL_MS);
            recent && !reported_lately
        };
        if due && self.0.stream.send_activity() {
            self.0.state.borrow_mut().activity_reported_at = Some(now);
        }
    }

    /// The user is in front of the app: shown, focused, and used just now.
    pub fn note_attending(&self) {
        self.0.state.borrow_mut().attended_at = Some(self.0.runtime.now_ms());
        self.report_attending();
    }

    /// The app went to the background or lost focus.
    pub fn note_not_attending(&self) {
        let was = {
            let mut state = self.0.state.borrow_mut();
            state.attended_at = None;
            state.attending_sent_at.take().is_some()
        };
        if was {
            self.0.stream.send_attending(false);
        }
    }

    fn report_attending(&self) {
        let now = self.0.runtime.now_ms();
        let due = {
            let state = self.0.state.borrow();
            let attending = state
                .attended_at
                .is_some_and(|at| now - at < ATTENDED_FOR_MS);
            let sent_lately = state
                .attending_sent_at
                .is_some_and(|at| now - at < ATTENDING_REFRESH_MS);
            attending && !sent_lately
        };
        if due && self.0.stream.send_attending(true) {
            self.0.state.borrow_mut().attending_sent_at = Some(now);
        }
    }
}

struct BootstrapRead {
    me: aspen_wire::message_enum::User,
    communities: aspen_client_api::SideloadedListCommunity,
    dms: aspen_client_api::SideloadedPageChannel,
    admin: Option<aspen_client_api::AdminAccess>,
    blocks: aspen_client_api::SideloadedListUserBlock,
    plugins: Option<aspen_client_api::PluginInfoList>,
    held: Vec<HeldMessage>,
    scheduled: Option<aspen_client_api::ListedScheduledMessage>,
    saves: Option<aspen_client_api::ListedSavedMessage>,
    follows: Option<aspen_client_api::ListedThreadFollow>,
    chosen_presence: Option<aspen_client_api::PresenceOverrideState>,
    /// `None` for a sync of another deployment, whose preferences are the home's.
    preferences: Option<aspen_client_api::UserPreferences>,
    federation_domain: Option<String>,
}

/// Whether a request failed for what it named not being there: a `404`, a Problem's or bare.
fn not_found(error: &Error) -> bool {
    matches!(error, Error::Status(404))
        || error.problem().is_some_and(|problem| problem.status == 404)
}

/// A read a deployment may not have: its 404 is none of what it lists.
fn optional<T>(read: Result<T, Error>) -> Result<Option<T>, Error> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if not_found(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

impl StreamHandler for Handler {
    fn event(&self, event: ServerEvent) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).on_event(event);
        }
    }

    fn access_widened(&self, community: CommunityId) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).schedule_access_reload(community);
        }
    }

    fn ephemeral(&self, event: EphemeralEvent) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).on_ephemeral(event);
        }
    }

    fn ready(&self, ready: Ready) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).on_ready(ready);
        }
    }

    fn caught_up(&self) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).on_caught_up();
        }
    }

    fn connection_lost(&self, reason: &str) {
        log::info!("event stream lost: {reason}");
        if let Some(inner) = self.0.upgrade() {
            let sync = Sync(inner);
            // Nobody will say when those shown typing stop, and the deployment let go of what
            // this connection said; a channel's mana is told again once it is viewed anew.
            sync.forget_typing();
            sync.write(|store| store.forget_mana());
            // A replay under way ended with the connection. What it told is applied, since the
            // next connection resumes after it.
            sync.0.state.borrow_mut().catching_up = false;
            sync.release_held();
            sync.release_caught_up();
            if matches!(sync.status(), Status::Live | Status::Connecting) {
                sync.set_status(Status::Reconnecting);
            }
        }
    }

    fn resync_required(&self) {
        if let Some(inner) = self.0.upgrade() {
            Sync(inner).resync();
        }
    }

    fn invalid(&self, frame: &str, cause: &str) {
        log::warn!("dropped an event frame this build should read ({cause}): {frame}");
    }

    fn enrollment_required(&self) {
        if let Some(inner) = self.0.upgrade() {
            inner.client.notice_enrollment_required();
        }
    }

    fn verification_required(&self) {
        if let Some(inner) = self.0.upgrade() {
            inner.client.notice_verification_required();
        }
    }
}

#[cfg(test)]
mod tests;
