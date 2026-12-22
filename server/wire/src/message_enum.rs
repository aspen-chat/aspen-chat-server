use crate::attachment::AttachmentPreview;
use crate::channel::ChannelType;
use crate::deployment::DeploymentPermission;
use crate::link_preview::LinkPreview;
use crate::message::MessageKind;
use crate::permissions::Permission;
use crate::plugin::PluginText;
use crate::plugin::annotation::Severity;
use crate::poll::{PollOption, PollOptionResult, PollWriteIn};
use crate::report::BuiltinCategory;
use crate::user::{CustomStatus, PresenceOverride, UserOnlineStatus};
use crate::voice::VoiceSessionEndReason;
use crate::{
    AnnotationId, AttachmentId, CategoryId, ChannelId, CommunityId, CustomEmojiId,
    DeploymentRoleId, HeldMessageId, IconId, IdentityProviderId, MessageId, NewsletterPostId,
    PollId, ReportCaseId, ReportCategoryId, RoleId, SavedMessageId, UserId, VoiceServerId,
    VoiceSessionId,
};
use chrono::Utc;
use message_gen::message_enum_source;

// WARNING: message_enum_source is a special macro. The below enum will not appear in the final program, but this is responsible
// for generating all record types, REST request bodies, and server events. This comment is not a doc comment. This is intentional.
#[message_enum_source]
enum MessageEnumSource {
    /// An account: a person, a bot, a plugin's own account, the deployment's system account, or
    /// someone of another deployment who has signed in here.
    User {
        /// The account's id on this deployment.
        #[message_gen(id)]
        id: UserId,
        /// The username, chosen at registration. Its owner never changes it; the server may,
        /// when a moderator resets it or a foreign user's home renames them, announced by the
        /// user's `update`.
        // A moderator's reset is `app::report`'s.
        #[message_gen(permanent = "server_mutable")]
        name: String,
        /// The account's password, which must meet the deployment's password requirements.
        #[message_gen(secret)]
        password: String,
        /// The registration invite, needed when the deployment requires one to register.
        // The deployment setting `registration_invite_required`; see `app::registration_invite`.
        #[message_gen(secret)]
        invite_code: Option<String>,
        /// An email address for the account, needed when the deployment requires one.
        // The deployment setting `email_required`; see `app::email`.
        #[message_gen(secret)]
        email: Option<String>,
        /// Whether to receive the deployment's newsletter at `email`; off when absent.
        #[message_gen(secret)]
        newsletter: Option<bool>,
        /// The profile picture, an icon uploaded first; `null` for none.
        icon: Option<IconId>,
        /// Whether they are online, as others are shown it.
        #[message_gen(server_authoritative)]
        online_status: UserOnlineStatus,
        /// The name shown in place of the username; `null` until the user sets one, and `null`
        /// in a change clears it.
        // The bounds of these four are `app::user`'s `DISPLAY_NAME_MAX_CHARS` and friends.
        display_name: Option<String>,
        /// The pronouns shown on their profile; `null` for none, and `null` in a change clears
        /// them.
        pronouns: Option<String>,
        /// What they say of themself on their profile; `null` for nothing, and `null` in a
        /// change clears it.
        bio: Option<String>,
        /// What they say they are up to; `null` for nothing, and `null` in a change clears it.
        status: Option<CustomStatus>,
        /// Whether this is a bot, which signs in only with a token and is labelled as one
        /// wherever it is named.
        // See `app::bot`.
        #[message_gen(server_authoritative)]
        bot: bool,
        /// Whether this is the deployment's own account, which sends notices from the deployment
        /// itself and is labelled as the system wherever it is named.
        // See `app::system_account`.
        #[message_gen(server_authoritative)]
        system: bool,
        /// Who made the bot and manages it: `null` for a person, and for a bot whose maker
        /// deleted their account. Handing the bot on changes it.
        #[message_gen(server_authoritative = "mutable")]
        bot_owner: Option<UserId>,
        /// Whether anyone allowed to add bots to a community may add this one; a private bot
        /// is added only by its owner.
        #[message_gen(server_authoritative = "mutable")]
        bot_public: bool,
        /// For a user of another deployment, that deployment's domain, which clients show beside
        /// their name; `null` for this deployment's own users.
        // See `app::federation::abroad`.
        #[message_gen(server_authoritative)]
        home_domain: Option<String>,
        /// Their id at home, which with `homeDomain` names the same person on every deployment,
        /// as clients need to hold a block across deployments; `null` for this deployment's own.
        #[message_gen(server_authoritative)]
        home_id: Option<uuid::Uuid>,
        /// The hue, 0 to 359, of the highest deployment role they hold that has one, which
        /// clients draw their name in everywhere, over any community role's; `null` without one.
        // See `app::deployment_role`.
        #[message_gen(server_authoritative = "mutable")]
        name_hue: Option<i16>,
        /// For a plugin's own account, the plugin's id: a bot no person owns, which acts only for
        /// the plugin; `null` for every other account.
        // The plugin's principal (`app::plugin::principal`).
        #[message_gen(server_authoritative)]
        plugin: Option<String>,
        /// The email address the user shows on their profile: one they verified and chose to
        /// show; `null` otherwise.
        // See `app::email`.
        #[message_gen(server_authoritative = "mutable")]
        public_email: Option<String>,
    },
    /// The user's account preferences were written, by one of their devices; the others fetch
    /// them. The values themselves stay out of the stream, which everyone receives.
    #[message_gen(custom_event)]
    UserPreferencesChanged {
        /// The user whose preferences were written.
        user: UserId,
        /// When they were written, which a device compares with the preferences it holds.
        updated_at: chrono::DateTime<Utc>,
    },
    /// The user's email address or what they receive there changed, on one of their devices or
    /// by verifying it; the others read it again (`GET /users/@me/email`). The address itself
    /// stays out of the stream.
    // See `app::email`.
    #[message_gen(custom_event)]
    EmailAccountChanged {
        /// The user whose address changed.
        user: UserId,
        /// Whether the account now holds an address it has not verified, which closes its
        /// streams where the deployment requires verified addresses.
        unverified: bool,
    },
    /// Something the user's security settings show changed (`GET /users/{user}/security`): their
    /// authenticator app, recovery codes, passkeys and when each was last used, linked identities
    /// and when each was last used, or password. Their devices showing those settings read them
    /// again; what changed stays out of the stream.
    // See `app::two_factor::announce`.
    #[message_gen(custom_event)]
    SecurityChanged {
        /// The user whose settings changed.
        user: UserId,
    },
    /// How far the user has read a channel moved forward, on one of their devices or by their
    /// posting there; the others follow. Only `channelMarkedUnread` ever moves it back.
    #[message_gen(custom_event)]
    ChannelRead {
        /// The channel or thread read.
        channel: ChannelId,
        /// How far it is read: a position among the channel's message ids, every message at or
        /// before it read.
        // See `app::read_state`.
        last_read: MessageId,
        /// How many messages after `lastRead` tag the user, as `ReadState.mentions`, counted in
        /// the transaction that moved it, so their devices take it rather than read the state
        /// again. Absent from a deployment that predates it.
        #[serde(default)]
        mentions: Option<u32>,
    },
    /// The user marked a channel or thread unread from a message on, on one of their devices:
    /// its position moved back to just before that message. It carries the channel's read state
    /// as it now is (`ReadState`), so their devices take it whole rather than read it again, and
    /// stop marking the channel read as they show it until it is opened again or they post there.
    #[message_gen(custom_event)]
    ChannelMarkedUnread {
        /// The channel or thread marked unread.
        channel: ChannelId,
        /// How far it is now read, as `ReadState.lastRead`.
        last_read: MessageId,
        /// The channel's newest message by neither the user nor anyone they blocked, as
        /// `ReadState.lastMessage`; `null` when there is none.
        last_message: Option<MessageId>,
        /// How many unread messages tag the user, as `ReadState.mentions`.
        mentions: u32,
    },
    /// An attachment's preview was made: the smaller copy of a picture or video that apps show
    /// inline in place of the original. Published in the channel of each message holding the
    /// attachment, naming the message, or to its uploader alone while it is in none, without
    /// one; apps that hold the attachment set its `preview`.
    // Made by `app::attachment::preview`.
    #[message_gen(custom_event)]
    AttachmentPreviewed {
        /// The attachment previewed.
        attachment: AttachmentId,
        /// The message holding it in the channel this was published in; `null` when it was
        /// published to its uploader alone, while it is in no message.
        message: Option<MessageId>,
        /// The preview made, as the attachment's `preview` now holds it.
        preview: AttachmentPreview,
    },
    /// The author of `message` gave one of its files a new description or spoiler mark by
    /// editing it; published in the message's channel, and apps that hold the attachment set
    /// both. The message's own `update` comes with it.
    // The edit is `app::message::update_message`'s.
    #[message_gen(custom_event)]
    AttachmentChanged {
        /// The attachment changed.
        attachment: AttachmentId,
        /// The message it is in.
        message: MessageId,
        /// Its description as it now is; `null` for none.
        description: Option<String>,
        /// Whether it is now marked a spoiler.
        spoiler: bool,
    },
    /// A message its author sent while a preview of one of its attachments was being made, or
    /// while its channel was too busy, and which was held for it, was posted as `message`; the
    /// author's apps show the message in place of the one they showed waiting.
    // Busy is `app::mana`; holding is `app::message::held`.
    #[message_gen(custom_event)]
    HeldMessagePosted {
        /// The held message, as `HeldMessage.id` named it.
        held: HeldMessageId,
        /// The channel it was posted in.
        channel: ChannelId,
        /// The message posted. For an edit that waited, the message it changed; for an echo,
        /// the echo.
        message: MessageId,
    },
    /// A held message could not be posted after all, and was dropped. The author's apps offer to
    /// send it again.
    #[message_gen(custom_event)]
    HeldMessageFailed {
        /// The held message dropped.
        held: HeldMessageId,
        /// The channel it was to be posted in.
        channel: ChannelId,
        /// Why it could not be posted, in the language it was sent in.
        detail: String,
    },
    /// Its author cancelled a held message before it was posted
    /// (`DELETE /users/@me/held-messages/{held}`); their apps stop showing it.
    #[message_gen(custom_event)]
    HeldMessageCancelled {
        /// The held message cancelled.
        held: HeldMessageId,
        /// The channel it was to be posted in.
        channel: ChannelId,
    },
    /// What a held message waits for changed, or a message or command was held for its files,
    /// which are still uploading. Told of what was sent before its uploads finished: as it is
    /// held, as the last of its files is confirmed, and if it then waits for its channel's mana.
    // See `app::message::held`.
    #[message_gen(custom_event)]
    HeldMessageChanged {
        /// The held message as it now is, which the author's apps keep in place of what they
        /// held of it.
        held: crate::held::HeldMessage,
    },
    /// A message its author scheduled for later was scheduled, given another time, began waiting
    /// for its channel's mana, or failed. It leaves by `heldMessagePosted`,
    /// `heldMessageCancelled`, or `heldMessageFailed`.
    // See `app::message::scheduled`.
    #[message_gen(custom_event)]
    ScheduledMessageChanged {
        /// The scheduled message as it now is, which the author's apps keep in place of what
        /// they held of it.
        scheduled: crate::held::ScheduledMessage,
    },
    /// A bulk ban the user asked for began, came through another batch, or ended. Each ban it
    /// makes is announced as a ban of one person is.
    // See `app::bulk_ban`.
    #[message_gen(custom_event)]
    BulkBanChanged {
        /// The bulk ban as it now is, which the user's apps keep in place of what they held of
        /// it.
        bulk_ban: crate::bulk_ban::BulkBan,
    },
    /// Something announced about the community may not have happened: a request published
    /// events about it inside a transaction that was then rolled back. Whoever holds the
    /// community's state reads it again.
    // See `app::events::settle`.
    #[message_gen(custom_event)]
    CommunityResync {
        /// The community to read again.
        community: CommunityId,
    },
    /// Something announced to the user alone (their DMs, their memberships, their settings) may
    /// not have happened: a request published events about it inside a transaction that was then
    /// rolled back. Their clients read everything they hold again.
    // The event feed registers their connections afresh too; see `app::events::settle`.
    #[message_gen(custom_event)]
    UserResync {
        /// The user whose clients read again.
        user: UserId,
    },
    /// Some of the user's sign-ins ended: signed out, or every other one when they changed their
    /// password or second factor, or all of them. Event streams of an ended sign-in receive this
    /// and close as unauthorized; no other stream receives it.
    // Sign-ins are named by `app::login::sign_in_id`.
    #[message_gen(custom_event)]
    SignInsEnded {
        /// The sign-in that ended; `null` when every sign-in but `kept` did.
        ended: Option<String>,
        /// With no `ended`, the one sign-in that did not end; `null` when all of them did.
        kept: Option<String>,
        /// When the sign-ins ended: a sign-in begun at or after it is not one of them, and its
        /// streams neither receive this nor close.
        at: chrono::DateTime<Utc>,
    },
    /// What the user may do across the deployment changed: a deployment role of theirs was
    /// given, taken, changed, or deleted.
    // See `app::deployment`.
    #[message_gen(custom_event)]
    DeploymentAccessChanged {
        /// Every deployment permission the user now holds.
        permissions: Vec<DeploymentPermission>,
    },
    /// The user was banned from the deployment: each of their event streams closes after this,
    /// and they cannot sign in again until `until` passes, or until the ban is lifted.
    // See `app::user_ban`.
    #[message_gen(custom_event)]
    AccountBanned {
        /// What they are told of why; `null` when nothing is said.
        reason: Option<String>,
        /// When the ban ends by itself; `null` for one that lasts until it is lifted.
        until: Option<chrono::DateTime<Utc>>,
        /// When the ban was made: streams of a sign-in begun at or after it, once the ban was
        /// lifted or ran out, neither receive this nor close.
        at: chrono::DateTime<Utc>,
    },
    /// What awaits review changed: a report was made, or a case was resolved, dismissed, or
    /// restored. Sent to each holder of Review reports.
    // See `app::report`.
    #[message_gen(custom_event)]
    ReportsChanged {
        /// The case that changed.
        case: ReportCaseId,
        /// How many cases are open now.
        open: i64,
    },
    /// The user collapsed or expanded categories in their channel list, on one of their
    /// devices; the others follow.
    // See `app::category_collapse`.
    #[message_gen(custom_event)]
    CategoryCollapseChanged {
        /// One category, or each of a community's that changed when they collapsed or expanded
        /// them all.
        categories: Vec<CategoryId>,
        /// Whether they are now collapsed.
        collapsed: bool,
    },
    /// A bot published a new list of the commands it answers; clients that complete commands
    /// read it again.
    // See `app::bot_command`.
    #[message_gen(custom_event)]
    BotCommandsChanged {
        /// The bot whose list changed.
        bot: UserId,
    },
    /// Someone invoked one of the bot's commands, which is published to the bot alone.
    // See `app::bot_command`.
    #[message_gen(custom_event)]
    BotCommandInvoked {
        /// The message that shows the command in `channel`.
        invocation: MessageId,
        /// The channel the command was invoked in.
        channel: ChannelId,
        /// The community `channel` is in; `null` for a DM.
        community: Option<CommunityId>,
        /// Who invoked it.
        invoker: UserId,
        /// The bot invoked, the one receiving this.
        bot: UserId,
        /// The command's name, as the bot's list gives it.
        command: String,
        /// The arguments given, each checked against its parameter's type.
        arguments: Vec<crate::bot_command::Argument>,
    },
    /// The user blocked or unblocked someone, on one of their devices; the others follow. The
    /// blocked user is never told.
    // See `app::block`.
    #[message_gen(custom_event)]
    UserBlockChanged {
        /// The user blocked or unblocked.
        user: UserId,
        /// Whether they are now blocked.
        blocked: bool,
    },
    /// Another deployment the user signs in to says they are now in a DM there: their devices
    /// sign in there if they are not, and read it.
    // See `app::federation::notices`.
    #[message_gen(custom_event)]
    ForeignDmJoined {
        /// The other deployment's domain.
        domain: String,
        /// The DM's id on that deployment.
        channel: ChannelId,
        /// The username there of whoever started the DM or joined the user to it.
        by_name: String,
        /// Their display name there; `null` when they have none.
        by_display_name: Option<String>,
    },
    /// The user muted a channel, kept it unmuted while its category is muted, or removed their
    /// setting for it, on one of their devices; the others follow.
    // See `app::channel_mute`.
    #[message_gen(custom_event)]
    ChannelMuteChanged {
        /// The channel whose setting changed.
        channel: ChannelId,
        /// `true` for a mute, `false` for a channel kept unmuted, and `null` when the channel has
        /// no setting of its own and follows its category.
        muted: Option<bool>,
        /// When a mute ends by itself; `null` for one that lasts until it is lifted, and with no
        /// mute.
        until: Option<chrono::DateTime<Utc>>,
    },
    /// The user muted or unmuted a category, on one of their devices; the others follow.
    // See `app::category_mute`.
    #[message_gen(custom_event)]
    CategoryMuteChanged {
        /// The category whose setting changed.
        category: CategoryId,
        /// Whether it is now muted.
        muted: bool,
        /// When the mute ends by itself; `null` for one that lasts until it is lifted, and with
        /// no mute.
        until: Option<chrono::DateTime<Utc>>,
    },
    /// The user chose what to show of their presence, or stopped, on one of their devices; the
    /// others follow.
    // See `app::presence_override`.
    #[message_gen(custom_event)]
    PresenceOverrideChanged {
        /// What they now show; `null` when they stopped.
        presence_override: Option<PresenceOverride>,
        /// When it ends by itself; `null` for one that lasts until they change it, and with
        /// none.
        until: Option<chrono::DateTime<Utc>>,
    },
    /// The user changed what they want to be told of a community, a category, or a channel, on
    /// one of their devices; the others follow. One of `community`, `category`, and `channel` is
    /// set.
    // See `app::notification_setting`.
    #[message_gen(custom_event)]
    NotificationSettingChanged {
        /// The community whose setting changed; `null` when it is a category's or a channel's.
        community: Option<CommunityId>,
        /// The category whose setting changed; `null` when it is a community's or a channel's.
        category: Option<CategoryId>,
        /// The channel whose setting changed; `null` when it is a community's or a category's.
        channel: Option<ChannelId>,
        /// The level now set; `null` when the setting was removed.
        level: Option<crate::notification_setting::NotificationLevel>,
    },
    /// The user saved a message for themself or stopped saving it, on one of their devices, or
    /// the message was deleted; the others follow.
    // See `app::saved_message`.
    #[message_gen(custom_event)]
    SavedMessageChanged {
        /// The message saved or no longer saved.
        message: MessageId,
        /// The save's id while it is saved, `null` once it is not.
        saved: Option<SavedMessageId>,
    },
    /// The user began or stopped following a thread, by hand on one of their devices, or by
    /// taking part in it; the others follow. A followed thread tells them of every reply.
    // See `app::thread_follow`.
    #[message_gen(custom_event)]
    ThreadFollowChanged {
        /// The thread.
        thread: ChannelId,
        /// Whether they now follow it.
        following: bool,
    },
    /// Which of a poll's answers are the user's changed, on one of their devices, or by a
    /// written-in answer being removed; the others follow. Each list is as the poll's rows hold
    /// it when this is published.
    // See `app::poll`.
    #[message_gen(custom_event)]
    PollVotesChanged {
        /// The poll.
        poll: PollId,
        /// The indexes of the answers they have voted for.
        options: Vec<u32>,
        /// The indexes of the answers they wrote in that still stand.
        write_ins: Vec<u32>,
    },
    /// The user began using another deployment, signing in there from one of their devices, or
    /// stopped using it from one; the others sign in there or out.
    // See `app::federation::abroad`.
    #[message_gen(custom_event)]
    ForeignDeploymentsChanged {
        /// The other deployment's domain.
        domain: String,
        /// `true` when they began using it, `false` when they stopped.
        used: bool,
    },
    /// A message in a channel, thread, or DM.
    #[message_gen(create_included = "MessageIncluded")]
    Message {
        /// The message's id, a UUIDv7, so ids order messages by when they were posted.
        #[message_gen(id)]
        id: MessageId,
        /// The channel, thread, or DM it is in.
        #[message_gen(parent)]
        channel_id: ChannelId,
        /// Its text, in Markdown, counted as Unicode scalar values.
        // At most `app::message::MAX_CONTENT_CHARS`.
        content: String,
        /// Who posted it.
        #[message_gen(server_authoritative)]
        author: UserId,
        /// When it was posted.
        #[message_gen(server_authoritative)]
        timestamp: chrono::DateTime<Utc>,
        /// When its text last changed; `null` until the first edit.
        #[message_gen(server_authoritative = "mutable")]
        edited_at: Option<chrono::DateTime<Utc>>,
        /// Its files, uploads of the poster's, in the order shown; none when a create request
        /// leaves it out. An edit changes no file, though its author or a holder of Manage
        /// messages may take one off (`DELETE /messages/{message}/attachments/{attachment}`),
        /// announced by the message's `update`.
        #[message_gen(permanent = "server_mutable", default = "create")]
        attachments: Vec<AttachmentId>,
        /// Previews of the links in its text. Empty at creation; a background fetch fills it in
        /// afterwards and a content edit clears it, each announced by an `update` event carrying
        /// the new set.
        #[message_gen(server_authoritative = "mutable")]
        link_previews: Vec<LinkPreview>,
        /// What kind of message it is: `standard` for anything a client posts; the poll kinds
        /// are created by `POST /channels/{channel}/polls` and when a poll closes, with `poll`
        /// naming their poll.
        #[message_gen(server_authoritative)]
        kind: MessageKind,
        /// Whether the message may tell anyone of itself, by its kind alone, so it never
        /// changes: a reader's own settings then decide whether it tells them. A record from a
        /// deployment of a version without it leaves it out, and its reader judges by the kinds
        /// it knows.
        // `MessageKind::notifies`.
        #[message_gen(server_authoritative, default)]
        notifies: bool,
        /// For a poll kind, the poll it shows; `null` for every other kind.
        #[message_gen(server_authoritative)]
        poll: Option<PollId>,
        /// The thread this message started, once someone replies to it in a thread; announced
        /// by an `update` event when the thread is made. `null` until then.
        #[message_gen(server_authoritative = "mutable")]
        thread: Option<ChannelId>,
        /// For a `threadEcho`, the thread reply it shows in the parent channel; the echo has no
        /// content of its own. `null` for every other kind.
        #[message_gen(server_authoritative)]
        echo_of: Option<MessageId>,
        /// For a thread reply, its live `threadEcho` in the parent channel: set when the reply is
        /// posted with `echoToParent` or echoed later (`PUT /messages/{message}/echo`), and cleared
        /// when the echo is deleted, each later change announced by an `update` event. `null`
        /// while there is none.
        #[message_gen(server_authoritative = "mutable")]
        echo: Option<MessageId>,
        /// Who it tags, as far as its author was allowed to; an edit that changes the text tags
        /// afresh, announced by an `update` event carrying the new set.
        // See `app::mention`.
        #[message_gen(server_authoritative = "mutable")]
        mentions: crate::mention::Mentions,
        /// For a `call`, how long the DM's call lasted, in seconds; `null` for every other kind,
        /// a `missedCall` included.
        #[message_gen(server_authoritative)]
        call_seconds: Option<i32>,
        /// For a `command`, the bot it was sent to; `null` for every other kind, and once the
        /// bot is gone.
        #[message_gen(server_authoritative)]
        command_bot: Option<UserId>,
        /// The messages of this deployment its text links to, in order, which clients show
        /// beneath it; what each reader finds at each is read with `include=linked`. An edit
        /// that changes the text links afresh, announced by an `update` event carrying the new
        /// set.
        // At most `app::message_link::MAX_LINKS`.
        #[message_gen(server_authoritative = "mutable")]
        linked_messages: Vec<MessageId>,
        /// For a `warning`, what it warns about: the person warned, and the message or the
        /// profile as the reports found it; `null` for every other kind.
        // See `app::report`.
        #[message_gen(server_authoritative)]
        warning: Option<crate::report::Warning>,
        /// For a `communityGrew`, what changed as the community became large; `null` for every
        /// other kind.
        // See `app::large_community`.
        #[message_gen(server_authoritative, default)]
        growth: Option<crate::message::CommunityGrowth>,
        /// The ids of the plugins that rewrote its text as it was posted or last edited, in the
        /// order they ran, so every client can say it was changed and by what; an edit
        /// announces the new set with its `update` event.
        // See `app::plugin::intercept`.
        #[message_gen(server_authoritative = "mutable")]
        altered_by: Vec<String>,
        /// For a message of a plugin's account, the card it shows beneath its text: fields and
        /// buttons, drawn from the plugin's catalogue; `null` for none. Only the plugin changes
        /// it, announced by the message's `update` event.
        // See `app::plugin::card`.
        #[message_gen(server_authoritative = "mutable")]
        card: Option<crate::plugin::card::Card>,
        /// The message this one replies to, which clients show above it: one that was live and
        /// in the same channel when this was posted, threads being channels of their own; `null`
        /// for none. It stays named once that message is deleted; what each reader finds there
        /// is read with `include=linked`, as for `linkedMessages`.
        // See `app::message::reply`.
        #[message_gen(permanent)]
        reply_to: Option<MessageId>,
        /// With `replyTo`, whether this tags the author of the message it replies to, as `<@id>`
        /// in its text would, with the same permission; true when absent. An edit that tags
        /// afresh keeps it.
        #[message_gen(secret)]
        tag_replied: Option<bool>,
        /// On a reply posted to a thread, also show it in the thread's parent channel, as a
        /// `threadEcho` message there; off when absent.
        #[message_gen(secret)]
        echo_to_parent: Option<bool>,
        /// The sending client shows a message waiting until it is posted, so the server may hold
        /// it while one of its attachments' previews is being made, answering `202 Accepted`
        /// with the held message; without it the message is posted at once.
        // See `app::message::held`.
        #[message_gen(secret)]
        may_hold: Option<bool>,
        /// The sending client shows a message not yet sent while its files upload, so
        /// `attachments` may name uploads of the caller's not yet confirmed: the server then
        /// holds the message, answering `202 Accepted` with it, and posts it once each has been
        /// confirmed. Without it an attachment not yet confirmed is refused.
        // See `app::message::held`.
        #[message_gen(secret)]
        await_uploads: Option<bool>,
    },
    /// A poll, shown in a message of its own.
    Poll {
        /// The poll's id.
        #[message_gen(id)]
        id: PollId,
        /// The channel it is in.
        #[message_gen(parent)]
        channel_id: ChannelId,
        /// The message of kind `poll` this poll is shown in, created together with it.
        #[message_gen(server_authoritative)]
        message_id: MessageId,
        /// Who made it.
        #[message_gen(server_authoritative)]
        created_by: UserId,
        /// When it was made.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// When it closes, `durationSeconds` after it was made.
        #[message_gen(server_authoritative)]
        closes_at: chrono::DateTime<Utc>,
        /// When it closed, set once `closesAt` has passed; votes are refused from then on. `null`
        /// while it is open.
        #[message_gen(server_authoritative = "mutable")]
        closed_at: Option<chrono::DateTime<Utc>>,
        /// One entry per answer, the creator's then the written-in ones, in index order, updated
        /// with every vote.
        #[message_gen(server_authoritative = "mutable")]
        results: Vec<PollOptionResult>,
        /// The question asked.
        #[message_gen(permanent)]
        question: String,
        /// The answers the creator offered, in index order from 0.
        #[message_gen(permanent)]
        options: Vec<PollOption>,
        /// Whether a voter may choose more than one answer.
        #[message_gen(permanent)]
        multiple_choice: bool,
        /// Whether voters may add answers of their own, one each.
        #[message_gen(permanent)]
        allow_write_ins: bool,
        /// The answers voters added, in the order they were added, after `options` in the index
        /// space votes use: the first is option `options.length`. A removed one stays as `null`,
        /// keeping its index, so an answer's index never changes.
        #[message_gen(server_authoritative = "mutable")]
        write_ins: Vec<Option<PollWriteIn>>,
        /// Whether it reports counts only; who voted is then never sent to any client.
        #[message_gen(permanent)]
        anonymous: bool,
        /// How long the poll stays open, in seconds, given by the creator. Only the resulting
        /// `closesAt` is stored and sent.
        #[message_gen(secret)]
        duration_seconds: u32,
    },
    /// A pinned message.
    Pin {
        /// The message pinned.
        #[message_gen(id = "client_authoritative")]
        message_id: MessageId,
        /// When it was pinned.
        #[message_gen(server_authoritative)]
        timestamp: chrono::DateTime<Utc>,
        /// Where it sits among the channel's pins, lower first; each new pin goes after every one
        /// already there.
        sort_index: i32,
    },
    /// One person's reaction to a message with one emoji.
    React {
        /// The message reacted to.
        #[message_gen(id = "client_authoritative")]
        message_id: MessageId,
        /// The emoji: a Unicode emoji, or a custom emoji as `<:id>`.
        #[message_gen(id = "client_authoritative")]
        emoji: String,
        /// Who reacted.
        #[message_gen(id)]
        user_id: UserId,
    },
    /// A channel: a community's text or voice channel, a thread, or a DM.
    Channel {
        /// The channel's id.
        #[message_gen(id)]
        id: ChannelId,
        /// The category it is listed under; `null` for none.
        parent_category: Option<CategoryId>,
        /// The community it is in; `null` for a DM.
        #[message_gen(permanent)]
        community: Option<CommunityId>,
        /// A community channel's name, trimmed, from 1 character; a thread's or DM's is empty.
        // At most `app::community::MAX_NAME_CHARS`.
        name: String,
        /// What kind of channel it is.
        #[message_gen(permanent)]
        ty: ChannelType,
        /// Where it sits in its category or community, lower first. Channels of equal
        /// `sortIndex` are listed by name, compared by code point, then by id.
        // `app::channel::listed_order`.
        sort_index: i32,
        /// A thread's parent channel; `null` for every other channel.
        #[message_gen(server_authoritative)]
        parent_channel: Option<ChannelId>,
        /// The message in its parent channel a thread started; `null` for every other channel.
        #[message_gen(server_authoritative)]
        starter_message: Option<MessageId>,
        /// How many replies a thread has, for the summary under its starter; 0 for every other
        /// channel.
        #[message_gen(server_authoritative = "mutable")]
        reply_count: i32,
        /// When a thread's latest reply was posted; `null` before its first, and for every other
        /// channel.
        #[message_gen(server_authoritative = "mutable")]
        last_reply_at: Option<chrono::DateTime<Utc>>,
        /// The people in a DM or group DM, in the order they joined, those who joined together
        /// (a group's founders) by id; empty for every other channel.
        #[message_gen(server_authoritative = "mutable")]
        recipients: Vec<UserId>,
        /// The overrides a community channel starts with, one per role, written with it so it is
        /// never open to more people than these allow. Each is checked as setting it afterwards
        /// would be; they are then the channel's overrides like any other.
        #[message_gen(secret)]
        overrides: Option<Vec<crate::role::RoleOverride>>,
        /// For a channel of `ty` `plugin`, the kind a plugin adds (`org.example.forums:board`),
        /// which a plugin running in the community must declare; its contents are the plugin's,
        /// which clients show by its view. `null` for every other channel.
        // See `app::plugin::channel_type`.
        #[message_gen(permanent)]
        plugin_type: Option<String>,
        /// How much mana a community channel recharges a second, at most the deployment's
        /// `manaMaxRecharge`, which `null` follows. A thread's is its parent's; a DM's is the
        /// deployment's.
        // See `app::mana`.
        #[message_gen(default)]
        mana_recharge: Option<u32>,
        /// How much mana a community channel holds, at most the deployment's `manaMax`, which
        /// `null` follows. A thread's is its parent's; a DM's is the deployment's.
        #[message_gen(default)]
        mana_max: Option<u32>,
    },
    /// A category of a community's channels.
    Category {
        /// The category's id.
        #[message_gen(id)]
        id: CategoryId,
        /// The community it is in.
        #[message_gen(parent)]
        community: CommunityId,
        /// Its name, trimmed, from 1 character.
        // At most `app::community::MAX_NAME_CHARS`.
        name: String,
        /// Where it sits in the community, lower first. Categories of equal `sortIndex` are
        /// listed by name, compared by code point, then by id.
        // `app::category::listed_order`.
        sort_index: i32,
    },
    /// A community.
    Community {
        /// The community's id.
        #[message_gen(id)]
        id: CommunityId,
        /// Its name, trimmed, from 1 character.
        // At most `app::community::MAX_NAME_CHARS`.
        name: String,
        /// Its picture, an icon uploaded first; `null` for none.
        icon: Option<IconId>,
        /// Who owns it: every permission, and alone may delete it or hand it on. `null` for a
        /// community from before owners were recorded, until the terminal names one.
        #[message_gen(server_authoritative = "mutable")]
        owner: Option<UserId>,
        /// The text channel new members are shown first and their join messages are posted in.
        /// Only a holder of Manage community changes it, to a text channel of the community they
        /// may view; a new community starts with its first text channel, and when it is deleted
        /// the server picks another and announces it. `null` while the community has no text
        /// channel; a create request may not name one.
        // See `app::default_channel`.
        #[message_gen(default)]
        default_channel: Option<ChannelId>,
        /// Whether to post no message when someone joins.
        #[message_gen(default)]
        suppress_join_messages: bool,
        /// Whether it is small: its channels tell members of every message, not only tags,
        /// unless they choose otherwise. It stops being small once, when it gains the
        /// deployment's threshold of members, announced by its `update`; with the threshold at 0
        /// no community is small. Absent, from a deployment that predates it, whose channels
        /// tell of tags.
        // See `app::large_community`.
        #[message_gen(server_authoritative = "mutable", default)]
        small: bool,
    },
    /// A community's own emoji: a named picture used in its messages as `<:id>` and as a
    /// reaction. Changed only by holders of Manage custom emoji; a rename is announced as its
    /// `update`, and deleting it takes its reactions with it.
    CustomEmoji {
        /// The emoji's id, which `<:id>` names.
        #[message_gen(id)]
        id: CustomEmojiId,
        /// The community it belongs to.
        #[message_gen(parent)]
        community: CommunityId,
        /// What the UI calls it, unique within the community ignoring case: from 2 characters of
        /// any script, without whitespace or colons.
        // At most `app::custom_emoji::NAME_MAX_CHARS`.
        name: String,
        /// The picture, an icon uploaded first (PNG, JPEG, WebP, or GIF, at most 256 KiB and
        /// 128 by 128).
        #[message_gen(permanent)]
        icon: IconId,
        /// Who added it; `null` once their account is gone.
        #[message_gen(server_authoritative)]
        created_by: Option<UserId>,
    },
    /// A role in a community. Roles rank by `position`; the everyone role, every member's, is
    /// at 0.
    // See `app::permissions`.
    Role {
        /// The role's id.
        #[message_gen(id)]
        id: RoleId,
        /// The community it belongs to.
        #[message_gen(parent)]
        community: CommunityId,
        /// Its name, trimmed, from 1 character.
        // At most `app::role::MAX_ROLE_NAME_CHARS`.
        name: String,
        /// Its rank: higher outranks lower, the everyone role at 0.
        #[message_gen(server_authoritative = "mutable")]
        position: i32,
        /// The permissions it grants across the community.
        permissions: Vec<Permission>,
        /// Whether this is the everyone role, which every member holds.
        #[message_gen(server_authoritative)]
        everyone: bool,
        /// The bot the role was made for when it was added: it is that bot's alone, cannot be
        /// given to anyone else or deleted, and goes when the bot leaves. `null` for every other
        /// role.
        #[message_gen(server_authoritative)]
        bot: Option<UserId>,
        /// The hue, 0 to 359, that holders' names are drawn in within the community when this is
        /// the highest role they hold that has one; clients choose the saturation and lightness so
        /// that every hue reads. `null` for none; everyone's role has none.
        hue: Option<i16>,
        /// Whether holders are shown under this role, apart from other members, in the member
        /// list, and come first in the member sample. Everyone's role is never shown apart.
        #[message_gen(default)]
        hoist: bool,
    },
    /// One role's channel permissions allowed or denied in one channel, over what the role
    /// grants across the community.
    ChannelOverride {
        /// The channel.
        #[message_gen(id = "client_authoritative")]
        channel: ChannelId,
        /// The role.
        #[message_gen(id = "client_authoritative")]
        role: RoleId,
        /// The permissions it allows in the channel, whatever the role grants.
        allow: Vec<Permission>,
        /// The permissions it denies in the channel, whatever the role grants.
        deny: Vec<Permission>,
    },
    /// One role's channel permissions allowed or denied in every channel of a category, over
    /// what the role grants across the community.
    CategoryOverride {
        /// The category.
        #[message_gen(id = "client_authoritative")]
        category: CategoryId,
        /// The role.
        #[message_gen(id = "client_authoritative")]
        role: RoleId,
        /// The permissions it allows in the category's channels, whatever the role grants.
        allow: Vec<Permission>,
        /// The permissions it denies in the category's channels, whatever the role grants.
        deny: Vec<Permission>,
    },
    /// A member of a community.
    UserCommunity {
        /// The community.
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        /// The member.
        #[message_gen(id)]
        user: UserId,
        /// The invite joined with.
        #[message_gen(secret)]
        invite_code: String,
        /// Where the community sits in the member's own list, lower first; a new membership goes
        /// at the end. It is the member's alone: `null` in every record and event anyone else
        /// receives. It is never cleared: a request that sends `null` is refused.
        #[message_gen(updatable)]
        sort_index: Option<i32>,
        /// The roles the member holds besides everyone's.
        #[message_gen(server_authoritative = "mutable")]
        roles: Vec<RoleId>,
        /// The member's name in this community, shown there in place of their display name;
        /// `null` for none. Setting their own takes Change nickname and clearing it takes
        /// nothing; clearing anyone else's
        /// (`DELETE /communities/{community}/members/{user}/nickname`) takes Manage nicknames.
        #[message_gen(updatable)]
        nickname: Option<String>,
    },
    /// A channel's call while anyone is in it. Created and ended by the voice server's reports,
    /// never by a client request; clients join through `POST /channels/{channel}/voice/join`.
    #[message_gen(no_commands)]
    VoiceSession {
        /// The call's id.
        #[message_gen(id)]
        id: VoiceSessionId,
        /// The channel or DM the call is in.
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        /// The voice server carrying it, where it stays until it ends.
        #[message_gen(server_authoritative)]
        voice_server: VoiceServerId,
        /// When it began.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
    },
    /// Someone in a call. `muted`, `deafened`, `held`, and `speaking` follow the voice server's
    /// reports.
    #[message_gen(no_commands)]
    VoiceParticipant {
        /// The call.
        #[message_gen(id = "client_authoritative")]
        session: VoiceSessionId,
        /// Who is in it.
        #[message_gen(id)]
        user: UserId,
        /// The channel or DM the call is in.
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        /// When they joined.
        #[message_gen(server_authoritative)]
        joined_at: chrono::DateTime<Utc>,
        /// Whether their microphone is paused, by their choice or a moderator's mute.
        #[message_gen(server_authoritative = "mutable")]
        muted: bool,
        /// Whether they hear nothing of the call, by their choice.
        #[message_gen(server_authoritative = "mutable")]
        deafened: bool,
        /// Whether they are sharing a screen, window, or game into the call.
        #[message_gen(server_authoritative = "mutable")]
        sharing_screen: bool,
        /// Whether their call is on hold: a phone call has their device, and nothing of theirs
        /// reaches the call, nor anything of the call them. `muted` and `deafened` are their own
        /// choices and stand beside it.
        #[message_gen(server_authoritative = "mutable", default)]
        held: bool,
        /// Whether they are speaking now, as their voice server hears them. Its changes come
        /// as `update` events, each followed by a `voiceSpeaking` event saying the same. Absent
        /// from a deployment that predates it, which tells of speaking by `voiceSpeaking` alone.
        #[message_gen(server_authoritative = "mutable", default)]
        speaking: bool,
    },
    /// Someone a DM's call is ringing: everyone in the DM who was not in the call when it
    /// started, until they join it or decline it, or `until` passes, which every client
    /// observes by its own clock, with no event. Its `delete` says they joined or declined; the
    /// session's own `delete` ends every ring of it.
    #[message_gen(no_commands)]
    VoiceRing {
        /// The call ringing.
        #[message_gen(id = "client_authoritative")]
        session: VoiceSessionId,
        /// Who it rings.
        #[message_gen(id)]
        user: UserId,
        /// The DM the call is in.
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        /// Who started the call.
        #[message_gen(server_authoritative)]
        caller: UserId,
        /// When it stops ringing by itself.
        #[message_gen(server_authoritative)]
        until: chrono::DateTime<Utc>,
    },
    /// Why a call ended, sent just before the session's `delete` event. A client that was in
    /// the call uses `reason` to tell its user, in particular that an idle call was ended to
    /// free the voice server.
    #[message_gen(custom_event)]
    VoiceSessionEnded {
        /// The call that ended.
        id: VoiceSessionId,
        /// The channel or DM it was in.
        channel: ChannelId,
        /// Why it ended.
        reason: VoiceSessionEndReason,
    },
    /// Someone in a call started or stopped speaking: their `voiceParticipant` record's
    /// `speaking`, whose `update` comes just before it. The client keeps the last time each
    /// participant began speaking from these.
    #[message_gen(custom_event)]
    VoiceSpeaking {
        /// The channel or DM the call is in.
        channel: ChannelId,
        /// Who started or stopped speaking.
        user: UserId,
        /// Whether they are speaking now.
        speaking: bool,
    },
    /// A ban from a community: the person is removed and refused every way back in until
    /// `until`, or until the ban is lifted. Made and lifted through `PUT` and `DELETE
    /// /communities/{community}/bans/{user}`; its events reach holders of Ban members.
    // See `app::ban`.
    #[message_gen(no_commands)]
    CommunityBan {
        /// The community banned from.
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        /// Who is banned.
        #[message_gen(id)]
        user: UserId,
        /// What the banned person is told, if anything; `null` for nothing.
        #[message_gen(permanent)]
        reason: Option<String>,
        /// When the ban ends by itself; `null` for one that lasts until it is lifted.
        #[message_gen(permanent)]
        until: Option<chrono::DateTime<Utc>>,
        /// Who made the ban; `null` once their account is gone.
        #[message_gen(server_authoritative)]
        banned_by: Option<UserId>,
        /// When the ban was made.
        #[message_gen(server_authoritative)]
        banned_at: chrono::DateTime<Utc>,
    },
    /// A moderator's mute of someone in a community's calls: while it stands their microphone
    /// is paused in every call of the community, joins and rejoins included, whatever they ask,
    /// until a moderator lifts it. Made and lifted through `PUT` and
    /// `DELETE /communities/{community}/voice-mutes/{user}` (or the participant's `muted`); its
    /// events reach holders of Manage calls and the muted person.
    // See `app::voice::mutes`.
    #[message_gen(no_commands)]
    VoiceMute {
        /// The community whose calls they are muted in.
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        /// Who is muted.
        #[message_gen(id)]
        user: UserId,
        /// Who muted them; `null` once their account is gone.
        #[message_gen(server_authoritative)]
        muted_by: Option<UserId>,
        /// When they were muted.
        #[message_gen(server_authoritative)]
        muted_at: chrono::DateTime<Utc>,
    },
    /// What a plugin says about a message: one of each kind per plugin and message, published
    /// in the message's channel, so whoever may read the message sees it and nobody else does.
    /// Clients draw it from the plugin's catalogue (`GET /plugins`).
    // See `app::plugin::annotation`.
    #[message_gen(no_commands)]
    MessageAnnotation {
        /// The annotation's id.
        #[message_gen(id)]
        id: AnnotationId,
        /// The message it is about.
        #[message_gen(server_authoritative)]
        message: MessageId,
        /// The plugin that made it.
        #[message_gen(server_authoritative)]
        plugin: String,
        /// Which of the plugin's kinds of annotation it is.
        #[message_gen(server_authoritative)]
        kind: String,
        /// How much it matters, which decides how it is drawn.
        #[message_gen(server_authoritative = "mutable")]
        severity: Severity,
        /// Its short text, drawn from the plugin's catalogue.
        #[message_gen(server_authoritative = "mutable")]
        label: PluginText,
        /// Its longer text, drawn from the plugin's catalogue; `null` for none.
        #[message_gen(server_authoritative = "mutable")]
        detail: Option<PluginText>,
        /// A link it offers; `null` for none.
        #[message_gen(server_authoritative = "mutable")]
        link: Option<String>,
    },
    /// What a plugin says about a person, which reaches whoever shares a community with them, as
    /// their profile does.
    // See `app::plugin::annotation`.
    #[message_gen(no_commands)]
    UserAnnotation {
        /// The annotation's id.
        #[message_gen(id)]
        id: AnnotationId,
        /// The person it is about.
        #[message_gen(server_authoritative)]
        user: UserId,
        /// The plugin that made it.
        #[message_gen(server_authoritative)]
        plugin: String,
        /// Which of the plugin's kinds of annotation it is.
        #[message_gen(server_authoritative)]
        kind: String,
        /// How much it matters, which decides how it is drawn.
        #[message_gen(server_authoritative = "mutable")]
        severity: Severity,
        /// Its short text, drawn from the plugin's catalogue.
        #[message_gen(server_authoritative = "mutable")]
        label: PluginText,
        /// Its longer text, drawn from the plugin's catalogue; `null` for none.
        #[message_gen(server_authoritative = "mutable")]
        detail: Option<PluginText>,
        /// A link it offers; `null` for none.
        #[message_gen(server_authoritative = "mutable")]
        link: Option<String>,
    },
    /// A community's use of a plugin: whether it turned it on, and its settings there without
    /// their secrets, which only holders of Manage plugins receive.
    // See `app::plugin::community`.
    #[message_gen(no_commands)]
    CommunityPlugin {
        /// The community.
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        /// The plugin's id.
        #[message_gen(id = "client_authoritative")]
        plugin: String,
        /// Whether the community turned it on.
        #[message_gen(server_authoritative = "mutable")]
        enabled: bool,
        /// Its settings in the community, as its manifest declares them, secrets left out.
        #[message_gen(server_authoritative = "mutable")]
        settings: serde_json::Value,
        /// The names of the secret settings that are set, whose values are never read back.
        #[message_gen(server_authoritative = "mutable")]
        secrets_set: Vec<String>,
    },
    /// A plugin told the person of something in `channel`, about `message` if given; only they
    /// receive it, and their apps show it as a notification.
    // See `app::plugin::notice`.
    #[message_gen(custom_event)]
    PluginNotice {
        /// The notice's id.
        id: crate::PluginNoticeId,
        /// The plugin that sent it.
        plugin: String,
        /// The channel it is about.
        channel: ChannelId,
        /// The community `channel` is in; `null` for a DM.
        community: Option<CommunityId>,
        /// For a notice in a thread, the channel the thread is in; `null` otherwise.
        parent_channel: Option<ChannelId>,
        /// What it says, drawn from the plugin's catalogue.
        text: PluginText,
        /// The message it is about; `null` for none.
        message: Option<MessageId>,
    },
    /// A plugin's own event, published to whoever may view `channel`, to `community`'s members,
    /// or with neither to one user. See `spec/plugins.md`.
    #[message_gen(custom_event)]
    PluginEvent {
        /// The plugin that published it.
        plugin: String,
        /// The plugin's name for the kind of event.
        kind: String,
        /// The channel whose viewers receive it; `null` when it is not published to a channel.
        channel: Option<ChannelId>,
        /// The community whose members receive it; `null` when it is not published to a
        /// community.
        community: Option<CommunityId>,
        /// What the plugin sent, as it sent it.
        payload: serde_json::Value,
    },
    /// An invite to a community.
    // Made by `POST /communities/{community}/invites`, whose body may choose its code and so is
    // written by hand (`api::invite::InviteCreateRequest`).
    #[message_gen(no_create)]
    Invite {
        /// The invite's code, which joining gives.
        #[message_gen(id = "client_authoritative")]
        code: String,
        /// The community it invites to.
        #[message_gen(parent)]
        community: CommunityId,
        /// Who made it.
        #[message_gen(server_authoritative)]
        created_by: UserId,
        /// When it was made.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// When the invite stops working; `null` for one that never expires.
        expires_at: Option<chrono::DateTime<Utc>>,
    },
    /// A report category as offered: a built-in one by its name in the reader's language, or
    /// the deployment's own by the name it was given.
    // Kept by holders of Manage report categories in the dashboard (`app::report`), whose
    // changes reach reviewers as `reportsChanged`.
    #[message_gen(no_events)]
    ReportCategory {
        /// The category's id.
        #[message_gen(id)]
        id: ReportCategoryId,
        /// Which built-in category this is; `null` for one the deployment added.
        #[message_gen(server_authoritative)]
        builtin: Option<BuiltinCategory>,
        /// Its name, from 1 character, in any language. Only a category of the deployment's own
        /// is renamed.
        // At most `app::report::CATEGORY_NAME_MAX_CHARS`.
        name: String,
        /// What it covers, shown beneath its name; `null` for none. Only a category of the
        /// deployment's own is described.
        // At most `app::report::CATEGORY_DESCRIPTION_MAX_CHARS`.
        description: Option<String>,
        /// Whether it is no longer offered; reports made with it keep it. Other is always
        /// offered.
        #[message_gen(updatable)]
        hidden: bool,
    },
    /// Wire-level representation of an attachment. Clients fetch the bytes themselves from the
    /// anonymous-read endpoint behind `downloadUrl`.
    // Made by an upload (`POST /attachments`, whose body is
    // `api::attachment::AttachmentUploadInitRequest`), and changed by its uploader with this
    // update request until it is sent (`PATCH /attachments/{attachment}`), and after, as an edit
    // of its message (`PATCH /messages/{message}/attachments/{attachment}`), which its readers
    // hear of as `attachmentChanged`. Its record is built where the media store is at hand
    // (`app::attachment::Attachment::record`), for REST reads and for its message's `create`
    // event alike.
    #[message_gen(no_events, no_create)]
    Attachment {
        /// The attachment's id.
        #[message_gen(id)]
        id: AttachmentId,
        /// The file's name, as its uploader gave it.
        #[message_gen(server_authoritative)]
        file_name: String,
        /// The file's media type, as its uploader gave it.
        #[message_gen(server_authoritative)]
        mime_type: String,
        /// Where the file is read from, without a session.
        #[message_gen(server_authoritative)]
        download_url: String,
        /// A picture's width in pixels as its uploader measured it, given with `height` or not
        /// at all, so a reader can make room for it before it loads; `null` when not given.
        #[message_gen(server_authoritative)]
        width: Option<u32>,
        /// A picture's height in pixels, as `width` is.
        #[message_gen(server_authoritative)]
        height: Option<u32>,
        /// What a picture or video shows, in its uploader's words, for readers who cannot see
        /// it; `null` when it has none, and `null` or blank in a change clears it. Apps give it
        /// as the attachment's text alternative.
        // At most `app::attachment::DESCRIPTION_MAX_CHARS`.
        description: Option<String>,
        /// A smaller copy of a picture, SVG, or video, made by the server for showing it inline,
        /// where one was made and is worth having; `null` otherwise, and until it is made, which
        /// `attachmentPreviewed` announces. The original, at `downloadUrl`, is what is saved, and
        /// what is shown at full size when it is `inline`; an SVG's preview is drawn at the SVG's
        /// own size, fitted within the preview box, and is what is shown of it at full size too.
        // See `app::attachment::preview`.
        #[message_gen(server_authoritative)]
        preview: Option<AttachmentPreview>,
        /// Whether `downloadUrl` serves the file for showing in place, as its own type: true for
        /// the kinds browsers show without running anything, false for the rest, an SVG among
        /// them, which it serves to be saved. Apps show a file that is not inline in place only
        /// through its `preview`, and offer it to save until it has one. Absent from a deployment
        /// that predates it, and true.
        // The kinds are `app::attachment::INLINE_TYPES`.
        #[message_gen(server_authoritative)]
        #[serde(default = "crate::attachment::shown_inline_by_default")]
        #[schema(required = false)]
        inline: bool,
        /// Whether apps hide it, pictures and text alike, until each reader reveals it, as its
        /// uploader chose. Absent from a deployment that predates it, and false.
        #[message_gen(default)]
        spoiler: bool,
    },
    /// A provider as its administrators see it. The client secret is never shown.
    // Added and changed by holders of Manage identity providers, from the dashboard or with
    // `aspen-chat-server identity-providers` (`app::identity_provider`).
    #[message_gen(no_events)]
    IdentityProvider {
        /// The provider's id.
        #[message_gen(id)]
        id: IdentityProviderId,
        /// The name its sign-in button shows.
        // At most `app::identity_provider::MAX_NAME_CHARS`.
        name: String,
        /// The issuer URL; `{issuer}/.well-known/openid-configuration` must name it. Fixed once
        /// the provider is added: changing it is adding another provider.
        #[message_gen(permanent)]
        issuer: String,
        /// The client id the provider gave this deployment. Fixed once the provider is added, as
        /// `issuer` is.
        #[message_gen(permanent)]
        client_id: String,
        /// The secret the provider gave this deployment; a change gives a new one. It is never
        /// shown.
        #[message_gen(secret = "updatable")]
        client_secret: String,
        /// Whether it offers sign-in; on when a provider is added without saying.
        #[message_gen(
            default = "create",
            with = "crate::identity_provider::enabled_by_default"
        )]
        enabled: bool,
        /// A first sign-in makes an account without a registration invite where one is required.
        #[message_gen(default = "create")]
        skip_invite: bool,
        /// Every sign-in there counts as two factors, whatever it reports.
        #[message_gen(default = "create")]
        enforces_two_factor: bool,
        /// An address it reports as verified becomes a new account's verified address. Off unless
        /// given: a provider that marks any address verified would have mail sent to addresses
        /// its users merely typed.
        #[message_gen(default = "create")]
        trust_email: bool,
        /// When it was added.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// Accounts linked to it, counted up to 1001; show more than 1000 as "1000+".
        #[message_gen(server_authoritative)]
        linked_accounts: i64,
    },
    /// A deployment role.
    // Kept in the dashboard by holders of Manage deployment roles (`app::deployment_role`); its
    // holders hear `deploymentAccessChanged`, and a `user` update for `nameHue`, when it
    // changes. `position` changes through `PUT /admin/role-order`.
    #[message_gen(no_events)]
    DeploymentRole {
        /// The role's id.
        #[message_gen(id)]
        id: DeploymentRoleId,
        /// Its rank: higher outranks lower, from 1.
        #[message_gen(server_authoritative)]
        position: i32,
        /// Its name, trimmed, from 1 character.
        // At most `app::deployment_role::MAX_ROLE_NAME_CHARS`.
        name: String,
        /// The permissions it grants across the deployment.
        permissions: Vec<DeploymentPermission>,
        /// The hue, 0 to 359, that holders' names are drawn in everywhere, over any community
        /// role's, when this is the highest role they hold that has one; `null` for none.
        hue: Option<i16>,
    },
    /// A voice server as operators see it.
    // Registered from the dashboard by holders of Manage voice servers, or with
    // `aspen-chat-server voice-servers` (`app::voice`).
    #[message_gen(no_events)]
    VoiceServer {
        /// The voice server's id, which its `voice_server.toml` names too.
        #[message_gen(id)]
        id: VoiceServerId,
        /// What operators call it.
        name: String,
        /// The base URL clients open for signalling and measure latency against.
        url: String,
        /// The most participants the server carries at once.
        capacity: i32,
        /// Whether an operator lets it take calls. Changing it lifts any suspension.
        #[message_gen(updatable)]
        enabled: bool,
        /// Until when it takes no new calls because enough distinct people failed to reach it;
        /// `null` when it is not suspended. It takes calls again on its own after that.
        #[message_gen(server_authoritative)]
        suspended_until: Option<chrono::DateTime<Utc>>,
        /// Participants the server carried at its last report.
        #[message_gen(server_authoritative)]
        participants: i32,
        /// When the server last reported its load; `null` until it has reported once.
        #[message_gen(server_authoritative)]
        last_report_at: Option<chrono::DateTime<Utc>>,
        /// What the voice server needs to sign in to NATS as itself: its user's entry for NATS's
        /// `authorization { users = [...] }`, with `PASSWORD` to replace by one its operator
        /// chooses and gives it under `[nats_user]`. Its id goes in its `voice_server.toml` too.
        #[message_gen(server_authoritative)]
        nats_user: String,
    },
    /// Another deployment this one knows.
    // Added from the dashboard or the terminal (`POST /admin/federation/deployments`, whose body
    // names the domain), or recorded on first contact (`app::federation::directory`).
    #[message_gen(no_events, no_create)]
    FederatedDeployment {
        /// Its domain, which names it.
        #[message_gen(id)]
        #[schema(value_type = String)]
        domain: crate::federation::Domain,
        /// How this deployment came to know it.
        #[message_gen(server_authoritative)]
        origin: crate::federation::Origin,
        /// The administrator who added it; `null` when it was added from the terminal, recorded on
        /// first contact, or its adder's account is gone.
        #[message_gen(server_authoritative)]
        added_by: Option<UserId>,
        /// When this deployment came to know it.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// What an administrator noted of it; `null` when nothing is.
        // At most `app::federation::MAX_NOTE_CHARS`.
        #[message_gen(updatable)]
        note: Option<String>,
        /// The key pinned when it was first contacted, in unpadded base64url; `null` until then.
        #[message_gen(server_authoritative)]
        public_key: Option<String>,
        /// The pinned key's fingerprint, for people to compare; `null` until it is pinned.
        #[message_gen(server_authoritative)]
        public_key_fingerprint: Option<String>,
        /// When it was first contacted; `null` until then.
        #[message_gen(server_authoritative)]
        first_contact_at: Option<chrono::DateTime<Utc>>,
        /// When it was last contacted; `null` until it is first.
        #[message_gen(server_authoritative)]
        last_contact_at: Option<chrono::DateTime<Utc>>,
        /// A key it presented other than the pinned one, refused until an administrator accepts
        /// it; `null` for none.
        #[message_gen(server_authoritative)]
        offered_key: Option<String>,
        /// The offered key's fingerprint, for people to compare; `null` with no offered key.
        #[message_gen(server_authoritative)]
        offered_key_fingerprint: Option<String>,
        /// When it presented the offered key; `null` with no offered key.
        #[message_gen(server_authoritative)]
        offered_key_at: Option<chrono::DateTime<Utc>>,
        /// Every list it is on, those not in force included.
        #[message_gen(server_authoritative)]
        lists: Vec<crate::federation::FederationList>,
        /// Whether the gates admit it, as its own lists decide and the block lists of every
        /// deployment whose host is its host or a parent of it, on any port.
        #[message_gen(server_authoritative)]
        admission: crate::federation::Admission,
        /// The protocol it said it speaks when last contacted; `null` before any contact.
        #[message_gen(server_authoritative)]
        protocol: Option<crate::federation::Protocol>,
        /// The software it said it runs, for people to read; `null` before any contact.
        #[message_gen(server_authoritative)]
        software: Option<crate::federation::Software>,
        /// Whether it and this deployment speak a protocol version in common. One contacted before
        /// it said which it speaks speaks the first version.
        #[message_gen(server_authoritative)]
        compatible: bool,
    },
    /// A newsletter post, as the dashboard shows it.
    // Written and sent by holders of Send newsletters (`app::email::newsletter`).
    #[message_gen(no_events)]
    NewsletterPost {
        /// The post's id.
        #[message_gen(id)]
        id: NewsletterPostId,
        /// The mail's subject.
        // At most `app::email::newsletter::SUBJECT_MAX_CHARS`.
        subject: String,
        /// The mail's text, in Markdown.
        // At most `app::email::newsletter::BODY_MAX_CHARS`.
        body: String,
        /// The body as the mail shows it.
        #[message_gen(server_authoritative)]
        html: String,
        /// Who wrote it; `null` once their account is gone.
        #[message_gen(server_authoritative)]
        author: Option<UserId>,
        /// When it was written.
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// When it was last changed.
        #[message_gen(server_authoritative)]
        updated_at: chrono::DateTime<Utc>,
        /// When it was sent; `null` while it is a draft.
        #[message_gen(server_authoritative)]
        sent_at: Option<chrono::DateTime<Utc>>,
        /// Who sent it; `null` while it is a draft, and once their account is gone.
        #[message_gen(server_authoritative)]
        sent_by: Option<UserId>,
        /// When every subscriber's mail had been queued; `null` until then.
        #[message_gen(server_authoritative)]
        queued_at: Option<chrono::DateTime<Utc>>,
        /// How many subscribers its mail has been queued for.
        #[message_gen(server_authoritative)]
        recipients: i64,
    },
}

/// What a message's `create` event carries beside the message: its files and its author, so its
/// readers show it without a read of their own. Each key is the one a REST read's `included`
/// gives the same records under.
// `aspen_wire::Created` carries it; `api::include::Included`'s test holds the keys alike.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageIncluded {
    /// The message's files, in its order (`attachments`): every one it names.
    pub attachments: Vec<Attachment>,
    /// Its author, unless their account is deleted. Their `onlineStatus` is always `offline`
    /// here: whose presence a reader may learn is the reader's to ask (`GET /users/statuses`).
    /// Absent from a deployment that predates it, whose readers read the author themselves.
    #[serde(default)]
    pub users: Vec<User>,
    /// The author's membership of the community the message's channel is in, with `sortIndex`
    /// `null`; none for a DM, or an author no longer a member. Absent from a deployment that
    /// predates it.
    #[serde(default)]
    pub user_communities: Vec<UserCommunity>,
}

#[cfg(test)]
mod tests {
    use crate::{AttachmentId, IconId, MessageId, UserId};
    use serde_json::json;

    use super::request::{CommunityUpdateRequest, MessageCreateRequest};
    use super::server_event::{CommunityEvent, MessageEvent, ReactEvent, ServerEvent};

    /// A deployment that sends a message's files but not its author is read as carrying none.
    #[test]
    fn an_included_without_the_author_reads_as_none() {
        let read: super::MessageIncluded =
            serde_json::from_value(json!({"attachments": []})).unwrap();
        assert!(read.users.is_empty());
        assert!(read.user_communities.is_empty());
    }

    /// `ServerEventKind` names each kind as its `serverEvent` tag, which the event's schema
    /// says serde writes, so a kind read from a header or a tag parses as the event's own.
    #[test]
    fn every_kind_is_named_as_its_tag() {
        use super::server_event::ServerEventKind;
        use strum::VariantArray as _;
        let schema = serde_json::to_value(schemars::schema_for!(ServerEvent)).unwrap();
        let tags: std::collections::BTreeSet<&str> = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| {
                variant["properties"]["serverEvent"]["const"]
                    .as_str()
                    .unwrap()
            })
            .collect();
        let kinds: std::collections::BTreeSet<&str> = ServerEventKind::VARIANTS
            .iter()
            .map(|&kind| kind.into())
            .collect();
        assert_eq!(kinds, tags);
        for &kind in ServerEventKind::VARIANTS {
            assert_eq!(<&str>::from(kind).parse::<ServerEventKind>(), Ok(kind));
        }
    }

    /// Events are internally tagged twice: `serverEvent` names the entity, `type` names the
    /// operation, and the record's own fields sit beside them at the top level.
    #[test]
    fn create_event_is_flattened() {
        let message_id = MessageId::new();
        let user_id = UserId::new();
        let e = ServerEvent::React(ReactEvent::Create(crate::message_enum::React {
            message_id,
            emoji: "😁".to_string(),
            user_id,
        }));
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "serverEvent": "react",
                "type": "create",
                "messageId": message_id.0,
                "emoji": "😁",
                "userId": user_id.0,
            })
        );
    }

    /// An update event only carries the fields that changed; `null` means a nullable field was
    /// cleared, absence means it was left alone.
    #[test]
    fn update_event_omits_unchanged_fields() {
        let id = crate::CommunityId::new();
        let e = ServerEvent::Community(CommunityEvent::Update {
            id,
            name: None,
            icon: Some(None),
            owner: None,
            default_channel: None,
            suppress_join_messages: None,
            small: None,
        });
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "serverEvent": "community",
                "type": "update",
                "id": id.0,
                "icon": null,
            })
        );
    }

    /// `merge` writes what an update carries, a nullable field's `null` among it, and leaves the
    /// rest of the record as it was.
    #[test]
    fn merge_writes_only_what_an_update_carries() {
        let id = crate::CommunityId::new();
        let owner = UserId::new();
        let mut community = super::Community {
            id,
            name: "Before".into(),
            icon: Some(IconId::new()),
            owner: Some(owner),
            default_channel: None,
            suppress_join_messages: true,
            small: true,
        };
        let update: CommunityEvent = serde_json::from_value(json!({
            "type": "update",
            "id": id.0,
            "name": "After",
            "icon": null,
        }))
        .unwrap();
        community.merge(update);
        assert_eq!(community.name, "After");
        assert_eq!(community.icon, None);
        assert_eq!(community.owner, Some(owner));
        assert!(community.suppress_join_messages);
        assert!(community.small);

        community.merge(CommunityEvent::Delete { id });
        assert_eq!(community.name, "After");
    }

    /// A server-set field marked mutable rides along in update events, and only when it changed.
    #[test]
    fn mutable_server_field_appears_in_update_events_only_when_set() {
        let id = MessageId::new();
        let edited_at = chrono::DateTime::parse_from_rfc3339("2026-09-25T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let edited = ServerEvent::Message(MessageEvent::Update {
            id,
            content: Some("new".to_string()),
            attachments: None,
            edited_at: Some(Some(edited_at)),
            link_previews: None,
            thread: None,
            mentions: None,
            linked_messages: None,
            altered_by: None,
            card: None,
            echo: None,
        });
        assert_eq!(
            serde_json::to_value(edited).unwrap(),
            json!({
                "serverEvent": "message",
                "type": "update",
                "id": id.0,
                "content": "new",
                "editedAt": "2026-09-25T12:00:00Z",
            })
        );
        let attachments_only = ServerEvent::Message(MessageEvent::Update {
            id,
            content: None,
            attachments: Some(Vec::new()),
            edited_at: None,
            link_previews: None,
            thread: None,
            mentions: None,
            linked_messages: None,
            altered_by: None,
            card: None,
            echo: None,
        });
        assert_eq!(
            serde_json::to_value(attachments_only).unwrap(),
            json!({
                "serverEvent": "message",
                "type": "update",
                "id": id.0,
                "attachments": [],
            })
        );
    }

    #[test]
    fn update_request_distinguishes_absent_from_null() {
        let untouched: CommunityUpdateRequest = serde_json::from_str("{}").unwrap();
        assert!(untouched.name.is_none());
        assert!(untouched.icon.is_none());

        let cleared: CommunityUpdateRequest = serde_json::from_str(r#"{"icon": null}"#).unwrap();
        assert_eq!(cleared.icon, Some(None));

        let icon = IconId::new();
        let set: CommunityUpdateRequest =
            serde_json::from_value(json!({ "name": "x", "icon": icon.0 })).unwrap();
        assert_eq!(set.name.as_deref(), Some("x"));
        assert_eq!(set.icon, Some(Some(icon)));
    }

    /// The `required` list of a type's OpenAPI schema.
    fn required_of<T: utoipa::PartialSchema>() -> Vec<String> {
        let schema = serde_json::to_value(T::schema()).unwrap();
        serde_json::from_value(schema["required"].clone()).unwrap()
    }

    /// `attachments` is `default = "create"`: a message posted without it has none, one posted
    /// with it keeps them, and every message record still carries it.
    #[test]
    fn message_create_request_defaults_attachments_alone() {
        let bare: MessageCreateRequest =
            serde_json::from_value(json!({ "content": "hi" })).unwrap();
        assert!(bare.attachments.is_empty());

        let attachment = AttachmentId::new();
        let given: MessageCreateRequest =
            serde_json::from_value(json!({ "content": "", "attachments": [attachment.0] }))
                .unwrap();
        assert_eq!(given.attachments, vec![attachment]);

        let missing_content: Result<MessageCreateRequest, _> =
            serde_json::from_value(json!({ "attachments": [] }));
        assert!(missing_content.is_err());

        let request = required_of::<MessageCreateRequest>();
        assert!(request.contains(&"content".to_string()));
        assert!(!request.contains(&"attachments".to_string()));
        let record = required_of::<super::Message>();
        assert!(record.contains(&"attachments".to_string()));
    }
}
