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
    User {
        #[message_gen(id)]
        id: UserId,
        // Chosen at registration. Its owner never changes it; the server may, when a moderator
        // resets it (`app::report`) or a foreign user's home renames them, announced by the
        // user's `update`.
        #[message_gen(permanent = "server_mutable")]
        name: String,
        #[message_gen(secret)]
        password: String,
        // The registration invite, needed when the deployment setting
        // `registration_invite_required` is on; see `app::registration_invite`.
        #[message_gen(secret)]
        invite_code: Option<String>,
        // An email address for the account, needed when the deployment setting `email_required`
        // is on, and whether to receive the deployment's newsletter there; see `app::email`.
        #[message_gen(secret)]
        email: Option<String>,
        #[message_gen(secret)]
        newsletter: Option<bool>,
        icon: Option<IconId>,
        #[message_gen(server_authoritative)]
        online_status: UserOnlineStatus,
        // The profile. Each is absent until the user sets it and cleared with `null`; the
        // bounds are `app::user`'s `DISPLAY_NAME_MAX_CHARS` and friends.
        display_name: Option<String>,
        pronouns: Option<String>,
        bio: Option<String>,
        status: Option<CustomStatus>,
        // A bot signs in only with a token and is labelled as one wherever it is named; see
        // `app::bot`.
        #[message_gen(server_authoritative)]
        bot: bool,
        // The deployment's own account, which sends notices from the deployment itself and is
        // labelled as the system wherever it is named; see `app::system_account`.
        #[message_gen(server_authoritative)]
        system: bool,
        // Who made the bot and manages it: `None` for a person, and for a bot whose maker
        // deleted their account. Handing the bot on changes it.
        #[message_gen(server_authoritative = "mutable")]
        bot_owner: Option<UserId>,
        // Whether anyone allowed to add bots to a community may add this one; a private bot
        // is added only by its owner.
        #[message_gen(server_authoritative = "mutable")]
        bot_public: bool,
        // For a user of another deployment, that deployment's domain, which clients show beside
        // their name; `None` for this deployment's own users. See `app::federation::abroad`.
        #[message_gen(server_authoritative)]
        home_domain: Option<String>,
        // Their id at home, which with `home_domain` names the same person on every deployment,
        // as clients need to hold a block across deployments; `None` for this deployment's own.
        #[message_gen(server_authoritative)]
        home_id: Option<uuid::Uuid>,
        // The hue of the highest deployment role they hold that has one, which clients draw
        // their name in everywhere, over any community role's; `None` without one. See
        // `app::deployment_role`.
        #[message_gen(server_authoritative = "mutable")]
        name_hue: Option<i16>,
        // For a plugin's own account, its principal, the plugin's id: a bot no person owns,
        // which acts only for the plugin (`app::plugin::principal`).
        #[message_gen(server_authoritative)]
        plugin: Option<String>,
        // The email address the user shows on their profile: one they verified and chose to
        // show; `None` otherwise. See `app::email`.
        #[message_gen(server_authoritative = "mutable")]
        public_email: Option<String>,
    },
    // The user's account preferences were written, by one of their devices; the others fetch
    // them. The values themselves stay out of the stream, which everyone receives.
    #[message_gen(custom_event)]
    UserPreferencesChanged {
        user: UserId,
        updated_at: chrono::DateTime<Utc>,
    },
    // The user's email address or what they receive there changed, on one of their devices or
    // by verifying it; the others read it again (`GET /users/@me/email`). The address itself
    // stays out of the stream; `unverified` says whether the account now holds one it has not
    // verified, which closes its streams where the deployment requires verified addresses. See
    // `app::email`.
    #[message_gen(custom_event)]
    EmailAccountChanged { user: UserId, unverified: bool },
    // Something the user's security settings show changed (`GET /users/{user}/security`): their
    // authenticator app, recovery codes, passkeys and when each was last used, linked identities
    // and when each was last used, or password. Their devices showing those settings read them
    // again; what changed stays out of the stream. See `app::two_factor::announce`.
    #[message_gen(custom_event)]
    SecurityChanged { user: UserId },
    // How far the user has read a channel moved forward, on one of their devices or by their
    // posting there; the others follow. `last_read` is a position among the channel's message
    // ids (see `app::read_state`); only `ChannelMarkedUnread` ever moves it back.
    #[message_gen(custom_event)]
    ChannelRead {
        channel: ChannelId,
        last_read: MessageId,
    },
    // The user marked a channel or thread unread from a message on, on one of their devices:
    // its position moved back to just before that message. It carries the channel's read state
    // as it now is (`ReadState`), so their devices take it whole rather than read it again, and
    // stop marking the channel read as they show it until it is opened again or they post there.
    #[message_gen(custom_event)]
    ChannelMarkedUnread {
        channel: ChannelId,
        last_read: MessageId,
        last_message: Option<MessageId>,
        mentions: u32,
    },
    // An attachment's preview was made: the smaller copy of a picture or video that apps show
    // inline in place of the original (`app::attachment::preview`). Published in the channel of
    // each message holding the attachment, naming the message, or to its uploader alone while
    // it is in none, without one; apps that hold the attachment set its `preview`.
    #[message_gen(custom_event)]
    AttachmentPreviewed {
        attachment: AttachmentId,
        message: Option<MessageId>,
        preview: AttachmentPreview,
    },
    // The author of `message` gave one of its files a new description or spoiler mark by
    // editing it (`app::message::update_message`); published in the message's channel, and
    // apps that hold the attachment set both. The message's own `update` comes with it.
    #[message_gen(custom_event)]
    AttachmentChanged {
        attachment: AttachmentId,
        message: MessageId,
        description: Option<String>,
        spoiler: bool,
    },
    // A message its author sent while a preview of one of its attachments was being made, or
    // while its channel was too busy (`app::mana`), and which was held for it, was posted as
    // `message` (`app::message::held`); the author's apps show the message in place of the one
    // they showed waiting. For an edit that waited, `message` is the message it changed; for an
    // echo, the echo.
    #[message_gen(custom_event)]
    HeldMessagePosted {
        held: HeldMessageId,
        channel: ChannelId,
        message: MessageId,
    },
    // A held message could not be posted after all, and was dropped: `detail` says why, in the
    // language it was sent in. The author's apps offer to send it again.
    #[message_gen(custom_event)]
    HeldMessageFailed {
        held: HeldMessageId,
        channel: ChannelId,
        detail: String,
    },
    // Its author cancelled a held message before it was posted
    // (`DELETE /users/@me/held-messages/{held}`); their apps stop showing it.
    #[message_gen(custom_event)]
    HeldMessageCancelled {
        held: HeldMessageId,
        channel: ChannelId,
    },
    // What a held message waits for changed, or a message or command was held for its files,
    // which are still uploading (`app::message::held`): the author's apps keep `held` in place
    // of what they held of it. Told of what was sent before its uploads finished: as it is
    // held, as the last of its files is confirmed, and if it then waits for its channel's mana.
    #[message_gen(custom_event)]
    HeldMessageChanged { held: crate::held::HeldMessage },
    // A message its author scheduled for later was scheduled, given another time, began waiting
    // for its channel's mana, or failed (`app::message::scheduled`): the author's apps keep
    // `scheduled` in place of what they held of it. It leaves by `heldMessagePosted`,
    // `heldMessageCancelled`, or `heldMessageFailed`.
    #[message_gen(custom_event)]
    ScheduledMessageChanged {
        scheduled: crate::held::ScheduledMessage,
    },
    // A bulk ban the user asked for began, came through another batch, or ended
    // (`app::bulk_ban`): their apps keep `bulkBan` in place of what they held of it. Each ban it
    // makes is announced as a ban of one person is.
    #[message_gen(custom_event)]
    BulkBanChanged { bulk_ban: crate::bulk_ban::BulkBan },
    // Something announced about the community may not have happened: a request published
    // events about it inside a transaction that was then rolled back. Whoever holds the
    // community's state reads it again. See `app::events::settle`.
    #[message_gen(custom_event)]
    CommunityResync { community: CommunityId },
    // Something announced to the user alone (their DMs, their memberships, their settings) may
    // not have happened: a request published events about it inside a transaction that was then
    // rolled back. Their clients read everything they hold again, and the event feed registers
    // their connections afresh. See `app::events::settle`.
    #[message_gen(custom_event)]
    UserResync { user: UserId },
    // Some of the user's sign-ins ended: signed out, or every other one when they changed their
    // password or second factor, or all of them. Sign-ins are named by `app::login::sign_in_id`.
    // `ended` names the one that ended; without it, every sign-in but `kept` did. Event streams
    // of an ended sign-in receive this and close as unauthorized; no other stream receives it.
    // `at` is when the sign-ins ended: a sign-in begun at or after it is not one of them, and its
    // streams neither receive it nor close.
    #[message_gen(custom_event)]
    SignInsEnded {
        ended: Option<String>,
        kept: Option<String>,
        at: chrono::DateTime<Utc>,
    },
    // What the user may do across the deployment changed: a deployment role of theirs was
    // given, taken, changed, or deleted. See `app::deployment`.
    #[message_gen(custom_event)]
    DeploymentAccessChanged {
        permissions: Vec<DeploymentPermission>,
    },
    // The user was banned from the deployment: each of their event streams closes after this,
    // and they cannot sign in again until `until` passes, or until the ban is lifted. See
    // `app::user_ban`. `at` is when the ban was made: streams of a sign-in begun at or after it,
    // once the ban was lifted or ran out, neither receive it nor close.
    #[message_gen(custom_event)]
    AccountBanned {
        reason: Option<String>,
        until: Option<chrono::DateTime<Utc>>,
        at: chrono::DateTime<Utc>,
    },
    // What awaits review changed: a report was made, or the case `case` was resolved,
    // dismissed, or restored. Sent to each holder of Review reports, with how many cases are
    // open now. See `app::report`.
    #[message_gen(custom_event)]
    ReportsChanged { case: ReportCaseId, open: i64 },
    // The user collapsed or expanded categories in their channel list, on one of their
    // devices; the others follow. One category, or each of a community's that changed when they
    // collapsed or expanded them all. See `app::category_collapse`.
    #[message_gen(custom_event)]
    CategoryCollapseChanged {
        categories: Vec<CategoryId>,
        collapsed: bool,
    },
    // A bot published a new list of the commands it answers; clients that complete commands
    // read it again. See `app::bot_command`.
    #[message_gen(custom_event)]
    BotCommandsChanged { bot: UserId },
    // Someone invoked one of the bot's commands, which is published to the bot alone. The
    // arguments are checked against their parameters' types; `invocation` is the message
    // that shows the command in `channel`. See `app::bot_command`.
    #[message_gen(custom_event)]
    BotCommandInvoked {
        invocation: MessageId,
        channel: ChannelId,
        community: Option<CommunityId>,
        invoker: UserId,
        bot: UserId,
        command: String,
        arguments: Vec<crate::bot_command::Argument>,
    },
    // The user blocked or unblocked someone, on one of their devices; the others follow. The
    // blocked user is never told. See `app::block`.
    #[message_gen(custom_event)]
    UserBlockChanged { user: UserId, blocked: bool },
    // Another deployment the user signs in to says they are now in a DM there, started by, or
    // joined to them by, `by_name`: their devices sign in there if they are not, and read it.
    // `channel` is that deployment's id. See `app::federation::notices`.
    #[message_gen(custom_event)]
    ForeignDmJoined {
        domain: String,
        channel: ChannelId,
        by_name: String,
        by_display_name: Option<String>,
    },
    // The user muted a channel, kept it unmuted while its category is muted, or removed their
    // setting for it, on one of their devices; the others follow. `muted` is `true` for a mute,
    // which with no `until` lasts until it is lifted, `false` for a channel kept unmuted, and
    // `null` when the channel has no setting of its own and follows its category. See
    // `app::channel_mute`.
    #[message_gen(custom_event)]
    ChannelMuteChanged {
        channel: ChannelId,
        muted: Option<bool>,
        until: Option<chrono::DateTime<Utc>>,
    },
    // The user muted or unmuted a category, on one of their devices; the others follow. A mute
    // with no `until` lasts until it is lifted. See `app::category_mute`.
    #[message_gen(custom_event)]
    CategoryMuteChanged {
        category: CategoryId,
        muted: bool,
        until: Option<chrono::DateTime<Utc>>,
    },
    // The user chose what to show of their presence, or stopped, on one of their devices; the
    // others follow. `presenceOverride` is `null` when they stopped; one with no `until` lasts
    // until they change it. See `app::presence_override`.
    #[message_gen(custom_event)]
    PresenceOverrideChanged {
        presence_override: Option<PresenceOverride>,
        until: Option<chrono::DateTime<Utc>>,
    },
    // The user changed what they want to be told of a community, a category, or a channel, on
    // one of their devices; the others follow. One of `community`, `category`, and `channel` is
    // set; `level` is `null` when the setting was removed. See `app::notification_setting`.
    #[message_gen(custom_event)]
    NotificationSettingChanged {
        community: Option<CommunityId>,
        category: Option<CategoryId>,
        channel: Option<ChannelId>,
        level: Option<crate::notification_setting::NotificationLevel>,
    },
    // The user saved a message for themself or stopped saving it, on one of their devices, or
    // the message was deleted; the others follow. `saved` is the save's id while it is saved,
    // `null` once it is not. See `app::saved_message`.
    #[message_gen(custom_event)]
    SavedMessageChanged {
        message: MessageId,
        saved: Option<SavedMessageId>,
    },
    // The user began or stopped following a thread, by hand on one of their devices, or by
    // taking part in it; the others follow. A followed thread tells them of every reply. See
    // `app::thread_follow`.
    #[message_gen(custom_event)]
    ThreadFollowChanged { thread: ChannelId, following: bool },
    // Which of a poll's answers are the user's changed, on one of their devices, or by a
    // written-in answer being removed; the others follow. `options` are the indexes they have
    // voted for, `write_ins` those of the answers they wrote in that still stand, each as the
    // poll's rows hold them when it is published. See `app::poll`.
    #[message_gen(custom_event)]
    PollVotesChanged {
        poll: PollId,
        options: Vec<u32>,
        write_ins: Vec<u32>,
    },
    // The user began using another deployment, signing in there from one of their devices
    // (`used` is `true`), or stopped using it from one (`false`); the others sign in there or
    // out. See `app::federation::abroad`.
    #[message_gen(custom_event)]
    ForeignDeploymentsChanged { domain: String, used: bool },
    Message {
        #[message_gen(id)]
        id: MessageId,
        #[message_gen(parent)]
        channel_id: ChannelId,
        // At most 10000 characters (`app::message::MAX_CONTENT_CHARS`), counted as Unicode
        // scalar values.
        content: String,
        #[message_gen(server_authoritative)]
        author: UserId,
        #[message_gen(server_authoritative)]
        timestamp: chrono::DateTime<Utc>,
        // Set whenever the content changes; `None` until the first edit.
        #[message_gen(server_authoritative = "mutable")]
        edited_at: Option<chrono::DateTime<Utc>>,
        // Given when it is posted, and none when a create request leaves it out; an edit changes
        // no file, though its author or a holder of Manage messages may take one off
        // (`DELETE /messages/{message}/attachments/{attachment}`), announced by the message's
        // `update`.
        #[message_gen(permanent = "server_mutable", default = "create")]
        attachments: Vec<AttachmentId>,
        // Empty at creation; a background fetch fills it in afterwards and a content edit
        // clears it, each announced by an `Update` event carrying the new set.
        #[message_gen(server_authoritative = "mutable")]
        link_previews: Vec<LinkPreview>,
        // `Standard` for anything a client posts; the poll kinds are created by `POST
        // /channels/{channel}/polls` and by the poll closer, with `poll` naming their poll.
        #[message_gen(server_authoritative)]
        kind: MessageKind,
        // Whether the message may tell anyone of itself (`MessageKind::notifies`), by its kind
        // alone, so it never changes: a reader's own settings then decide whether it tells
        // them. A record from a deployment of a version without it leaves it out, and its
        // reader judges by the kinds it knows.
        #[message_gen(server_authoritative, default)]
        notifies: bool,
        #[message_gen(server_authoritative)]
        poll: Option<PollId>,
        // The thread this message started, once someone replies to it in a thread; announced
        // by an `Update` event when the thread is made.
        #[message_gen(server_authoritative = "mutable")]
        thread: Option<ChannelId>,
        // For a `ThreadEcho`, the thread reply it shows in the parent channel; the echo has no
        // content of its own.
        #[message_gen(server_authoritative)]
        echo_of: Option<MessageId>,
        // For a thread reply, its live `ThreadEcho` in the parent channel: set when the reply is
        // posted with `echoToParent` or echoed later (`PUT /messages/{message}/echo`), and cleared
        // when the echo is deleted, each later change announced by an `Update` event.
        #[message_gen(server_authoritative = "mutable")]
        echo: Option<MessageId>,
        // Who it tags, as far as its author was allowed to (see `app::mention`); an edit that
        // changes the text tags afresh, announced by an `Update` event carrying the new set.
        #[message_gen(server_authoritative = "mutable")]
        mentions: crate::mention::Mentions,
        // For a `Call`, how long the DM's call lasted, in seconds; `None` for every other kind,
        // a `MissedCall` included.
        #[message_gen(server_authoritative)]
        call_seconds: Option<i32>,
        // For a `Command`, the bot it was sent to; `None` for every other kind, and once the
        // bot is gone.
        #[message_gen(server_authoritative)]
        command_bot: Option<UserId>,
        // The messages of this deployment its text links to, in order, at most
        // `app::message_link::MAX_LINKS`, which clients show beneath it; what each reader finds
        // at each is read with `include=linked`. An edit that changes the text links afresh,
        // announced by an `Update` event carrying the new set.
        #[message_gen(server_authoritative = "mutable")]
        linked_messages: Vec<MessageId>,
        // For a `Warning`, what it warns about: the person warned, and the message or the
        // profile as the reports found it. See `app::report`.
        #[message_gen(server_authoritative)]
        warning: Option<crate::report::Warning>,
        // For a `CommunityGrew`, what changed as the community became large. See
        // `app::large_community`.
        #[message_gen(server_authoritative, default)]
        growth: Option<crate::message::CommunityGrowth>,
        // The plugins that rewrote its text as it was posted or last edited, in the order they
        // ran (`app::plugin::intercept`), so every client can say it was changed and by what;
        // an edit announces the new set with its `Update` event.
        #[message_gen(server_authoritative = "mutable")]
        altered_by: Vec<String>,
        // For a message of a plugin's account, the card it shows beneath its text: fields and
        // buttons, drawn from the plugin's catalogue. Only the plugin changes it, announced
        // by the message's `Update` event. See `app::plugin::card`.
        #[message_gen(server_authoritative = "mutable")]
        card: Option<crate::plugin::card::Card>,
        // The message this one replies to, which clients show above it: one that was live and in
        // the same channel when this was posted, threads being channels of their own. It stays
        // named once that message is deleted; what each reader finds there is read with
        // `include=linked`, as for `linkedMessages`. See `app::message::reply`.
        #[message_gen(permanent)]
        reply_to: Option<MessageId>,
        // With `replyTo`, whether this tags the author of the message it replies to, as `<@id>`
        // in its text would, with the same permission; true when absent. An edit that tags
        // afresh keeps it.
        #[message_gen(secret)]
        tag_replied: Option<bool>,
        // On a reply posted to a thread, also show it in the thread's parent channel, as a
        // `ThreadEcho` message there.
        #[message_gen(secret)]
        echo_to_parent: Option<bool>,
        // The sending client shows a message waiting until it is posted, so the server may hold
        // it while one of its attachments' previews is being made, answering `202 Accepted`
        // with the held message (`app::message::held`); without it the message is posted at
        // once.
        #[message_gen(secret)]
        may_hold: Option<bool>,
        // The sending client shows a message not yet sent while its files upload, so
        // `attachments` may name uploads of the caller's not yet confirmed: the server then
        // holds the message, answering `202 Accepted` with it, and posts it once each has been
        // confirmed (`app::message::held`). Without it an attachment not yet confirmed is
        // refused.
        #[message_gen(secret)]
        await_uploads: Option<bool>,
    },
    Poll {
        #[message_gen(id)]
        id: PollId,
        #[message_gen(parent)]
        channel_id: ChannelId,
        // The message of kind `poll` this poll is shown in, created together with it.
        #[message_gen(server_authoritative)]
        message_id: MessageId,
        #[message_gen(server_authoritative)]
        created_by: UserId,
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        #[message_gen(server_authoritative)]
        closes_at: chrono::DateTime<Utc>,
        // Set by the closer once `closes_at` has passed; votes are refused from then on.
        #[message_gen(server_authoritative = "mutable")]
        closed_at: Option<chrono::DateTime<Utc>>,
        // One entry per option, the creator's then the written-in ones, in index order, updated
        // with every vote.
        #[message_gen(server_authoritative = "mutable")]
        results: Vec<PollOptionResult>,
        #[message_gen(permanent)]
        question: String,
        #[message_gen(permanent)]
        options: Vec<PollOption>,
        #[message_gen(permanent)]
        multiple_choice: bool,
        // Whether voters may add answers of their own, one each.
        #[message_gen(permanent)]
        allow_write_ins: bool,
        // The answers voters added, in the order they were added, after `options` in the index
        // space votes use: the first is option `options.len()`. A removed one stays as `null`,
        // keeping its index, so an answer's index never changes.
        #[message_gen(server_authoritative = "mutable")]
        write_ins: Vec<Option<PollWriteIn>>,
        // An anonymous poll reports counts only; who voted is never sent to any client.
        #[message_gen(permanent)]
        anonymous: bool,
        // How long the poll stays open, given by the creator. Only the resulting `closes_at`
        // is stored and sent, so this is accepted on create and appears nowhere else.
        #[message_gen(secret)]
        duration_seconds: u32,
    },
    Pin {
        #[message_gen(id = "client_authoritative")]
        message_id: MessageId,
        #[message_gen(server_authoritative)]
        timestamp: chrono::DateTime<Utc>,
        sort_index: i32,
    },
    React {
        #[message_gen(id = "client_authoritative")]
        message_id: MessageId,
        #[message_gen(id = "client_authoritative")]
        emoji: String,
        #[message_gen(id)]
        user_id: UserId,
    },
    Channel {
        #[message_gen(id)]
        id: ChannelId,
        parent_category: Option<CategoryId>,
        #[message_gen(permanent)]
        community: Option<CommunityId>,
        // A community channel's is trimmed, from 1 to 100 characters
        // (`app::community::MAX_NAME_CHARS`); a thread's or DM's is empty.
        name: String,
        #[message_gen(permanent)]
        ty: ChannelType,
        sort_index: i32,
        // A thread's parent channel and the message in it the thread started.
        #[message_gen(server_authoritative)]
        parent_channel: Option<ChannelId>,
        #[message_gen(server_authoritative)]
        starter_message: Option<MessageId>,
        // A thread's replies and the time of the latest, for the summary under its starter.
        #[message_gen(server_authoritative = "mutable")]
        reply_count: i32,
        #[message_gen(server_authoritative = "mutable")]
        last_reply_at: Option<chrono::DateTime<Utc>>,
        // The people in a DM or group DM; empty for every other channel.
        #[message_gen(server_authoritative = "mutable")]
        recipients: Vec<UserId>,
        // The overrides a community channel starts with, one per role, written with it so it is
        // never open to more people than these allow. Each is checked as setting it afterwards
        // would be; they are then the channel's overrides like any other.
        #[message_gen(secret)]
        overrides: Option<Vec<crate::role::RoleOverride>>,
        // For a channel of `ty` `plugin`, the kind a plugin adds (`org.example.forums:board`),
        // which a plugin running in the community must declare; its contents are the plugin's,
        // which clients show by its view. See `app::plugin::channel_type`.
        #[message_gen(permanent)]
        plugin_type: Option<String>,
        // A community channel's own mana settings (`app::mana`): how much it recharges a second
        // and how much it holds, each at most the deployment's (`manaMaxRecharge`, `manaMax`),
        // which `null` follows. A thread's are its parent's; a DM's are the deployment's.
        #[message_gen(default)]
        mana_recharge: Option<u32>,
        #[message_gen(default)]
        mana_max: Option<u32>,
    },
    Category {
        #[message_gen(id)]
        id: CategoryId,
        #[message_gen(parent)]
        community: CommunityId,
        // Trimmed, from 1 to 100 characters (`app::community::MAX_NAME_CHARS`).
        name: String,
        sort_index: i32,
    },
    Community {
        #[message_gen(id)]
        id: CommunityId,
        // Trimmed, from 1 to 100 characters (`app::community::MAX_NAME_CHARS`).
        name: String,
        icon: Option<IconId>,
        // Who owns it: every permission, and alone may delete it or hand it on. `None` for a
        // community from before owners were recorded, until the terminal names one.
        #[message_gen(server_authoritative = "mutable")]
        owner: Option<UserId>,
        // The text channel new members are shown first and their join messages are posted in
        // (`app::default_channel`). Only a holder of Manage community changes it, to a text
        // channel of the community they may view; a new community starts with its first text
        // channel, and when it is deleted the server picks another and announces it. `None`
        // while the community has no text channel; a create request may not name one.
        #[message_gen(default)]
        default_channel: Option<ChannelId>,
        // Whether to post no message when someone joins.
        #[message_gen(default)]
        suppress_join_messages: bool,
        // Whether it is small (`app::large_community`): its channels tell members of every
        // message, not only tags, unless they choose otherwise. It stops being small once, when
        // it gains the deployment's threshold of members, announced by its `update`; with the
        // threshold at 0 no community is small. Absent, from a deployment that predates it,
        // whose channels tell of tags.
        #[message_gen(server_authoritative = "mutable", default)]
        small: bool,
    },
    /// A community's own emoji: a named picture used in its messages as `<:id>` and as a
    /// reaction. Changed only by holders of Manage custom emoji; a rename is announced as its
    /// `update`, and deleting it takes its reactions with it.
    CustomEmoji {
        #[message_gen(id)]
        id: CustomEmojiId,
        #[message_gen(parent)]
        community: CommunityId,
        // What the UI calls it, unique within the community ignoring case: 2 to 32 characters
        // of any script, without whitespace or colons.
        name: String,
        // The picture, an icon uploaded first (PNG, JPEG, WebP, or GIF, at most 256 KiB and
        // 128 by 128).
        #[message_gen(permanent)]
        icon: IconId,
        #[message_gen(server_authoritative)]
        created_by: Option<UserId>,
    },
    // A role in a community (`app::permissions`). Roles rank by `position`; the everyone role,
    // every member's, is at 0.
    Role {
        #[message_gen(id)]
        id: RoleId,
        #[message_gen(parent)]
        community: CommunityId,
        name: String,
        #[message_gen(server_authoritative = "mutable")]
        position: i32,
        permissions: Vec<Permission>,
        #[message_gen(server_authoritative)]
        everyone: bool,
        // The bot the role was made for when it was added: it is that bot's alone, cannot be
        // given to anyone else or deleted, and goes when the bot leaves.
        #[message_gen(server_authoritative)]
        bot: Option<UserId>,
        // The hue, 0 to 359, that holders' names are drawn in within the community when this is
        // the highest role they hold that has one; clients choose the saturation and lightness so
        // that every hue reads. Everyone's role has none.
        hue: Option<i16>,
        // Whether holders are shown under this role, apart from other members, in the member
        // list, and come first in the member sample. Everyone's role is never shown apart.
        #[message_gen(default)]
        hoist: bool,
    },
    // One role's channel permissions allowed or denied in one channel, over what the role
    // grants across the community.
    ChannelOverride {
        #[message_gen(id = "client_authoritative")]
        channel: ChannelId,
        #[message_gen(id = "client_authoritative")]
        role: RoleId,
        allow: Vec<Permission>,
        deny: Vec<Permission>,
    },
    // The same, for every channel of a category.
    CategoryOverride {
        #[message_gen(id = "client_authoritative")]
        category: CategoryId,
        #[message_gen(id = "client_authoritative")]
        role: RoleId,
        allow: Vec<Permission>,
        deny: Vec<Permission>,
    },
    UserCommunity {
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        #[message_gen(id)]
        user: UserId,
        #[message_gen(secret)]
        invite_code: String,
        /// Where the community sits in the member's own list, lower first; a new membership goes
        /// at the end. It is the member's alone: `null` in every record and event anyone else
        /// receives. It is never cleared: a request that sends `null` is refused.
        #[message_gen(updatable)]
        sort_index: Option<i32>,
        // The roles the member holds besides everyone's.
        #[message_gen(server_authoritative = "mutable")]
        roles: Vec<RoleId>,
        /// The member's name in this community, shown there in place of their display name;
        /// `null` for none. Setting their own takes Change nickname and clearing it takes
        /// nothing; clearing anyone else's
        /// (`DELETE /communities/{community}/members/{user}/nickname`) takes Manage nicknames.
        #[message_gen(updatable)]
        nickname: Option<String>,
    },
    // A channel's call while anyone is in it. Created and ended by the voice server's reports,
    // never by a client request; clients join through `POST /channels/{channel}/voice/join`.
    #[message_gen(no_commands)]
    VoiceSession {
        #[message_gen(id)]
        id: VoiceSessionId,
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        #[message_gen(server_authoritative)]
        voice_server: VoiceServerId,
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
    },
    // Someone in a call. `muted`, `deafened`, and `held` follow the voice server's reports.
    #[message_gen(no_commands)]
    VoiceParticipant {
        #[message_gen(id = "client_authoritative")]
        session: VoiceSessionId,
        #[message_gen(id)]
        user: UserId,
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        #[message_gen(server_authoritative)]
        joined_at: chrono::DateTime<Utc>,
        #[message_gen(server_authoritative = "mutable")]
        muted: bool,
        #[message_gen(server_authoritative = "mutable")]
        deafened: bool,
        // Whether they are sharing a screen, window, or game into the call.
        #[message_gen(server_authoritative = "mutable")]
        sharing_screen: bool,
        // Whether their call is on hold: a phone call has their device, and nothing of theirs
        // reaches the call, nor anything of the call them. `muted` and `deafened` are their own
        // choices and stand beside it.
        #[message_gen(server_authoritative = "mutable", default)]
        held: bool,
    },
    // Someone a DM's call is ringing: everyone in the DM who was not in the call when it
    // started, until they join it or decline it, or `until` passes, which every client
    // observes by its own clock, with no event. Its `delete` says they joined or declined; the
    // session's own `delete` ends every ring of it.
    #[message_gen(no_commands)]
    VoiceRing {
        #[message_gen(id = "client_authoritative")]
        session: VoiceSessionId,
        #[message_gen(id)]
        user: UserId,
        #[message_gen(server_authoritative)]
        channel: ChannelId,
        // Who started the call.
        #[message_gen(server_authoritative)]
        caller: UserId,
        #[message_gen(server_authoritative)]
        until: chrono::DateTime<Utc>,
    },
    // Why a call ended, sent just before the session's `delete` event. A client that was in
    // the call uses `reason` to tell its user, in particular that an idle call was ended to
    // free the voice server.
    #[message_gen(custom_event)]
    VoiceSessionEnded {
        id: VoiceSessionId,
        channel: ChannelId,
        reason: VoiceSessionEndReason,
    },
    // Someone in a call started or stopped speaking. Not stored; the client keeps the last
    // time each participant spoke from these.
    #[message_gen(custom_event)]
    VoiceSpeaking {
        channel: ChannelId,
        user: UserId,
        speaking: bool,
    },
    /// A ban from a community (`app::ban`): the person is removed and refused every way back in
    /// until `until`, or until the ban is lifted. Made and lifted through `PUT` and `DELETE
    /// /communities/{community}/bans/{user}`; its events reach holders of Ban members.
    #[message_gen(no_commands)]
    CommunityBan {
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        #[message_gen(id)]
        user: UserId,
        // What the banned person is told, if anything.
        #[message_gen(permanent)]
        reason: Option<String>,
        // When the ban ends by itself; `null` for one that lasts until it is lifted.
        #[message_gen(permanent)]
        until: Option<chrono::DateTime<Utc>>,
        #[message_gen(server_authoritative)]
        banned_by: Option<UserId>,
        #[message_gen(server_authoritative)]
        banned_at: chrono::DateTime<Utc>,
    },
    /// A moderator's mute of someone in a community's calls (`app::voice::mutes`): while it
    /// stands their microphone is paused in every call of the community, joins and rejoins
    /// included, whatever they ask, until a moderator lifts it. Made and lifted through `PUT` and
    /// `DELETE /communities/{community}/voice-mutes/{user}` (or the participant's `muted`); its
    /// events reach holders of Manage calls and the muted person.
    #[message_gen(no_commands)]
    VoiceMute {
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        #[message_gen(id)]
        user: UserId,
        #[message_gen(server_authoritative)]
        muted_by: Option<UserId>,
        #[message_gen(server_authoritative)]
        muted_at: chrono::DateTime<Utc>,
    },
    // What a plugin says about a message: one of each kind per plugin and message, published
    // in the message's channel, so whoever may read the message sees it and nobody else does.
    // Clients draw it from the plugin's catalogue (`GET /plugins`). See
    // `app::plugin::annotation`.
    #[message_gen(no_commands)]
    MessageAnnotation {
        #[message_gen(id)]
        id: AnnotationId,
        #[message_gen(server_authoritative)]
        message: MessageId,
        #[message_gen(server_authoritative)]
        plugin: String,
        #[message_gen(server_authoritative)]
        kind: String,
        #[message_gen(server_authoritative = "mutable")]
        severity: Severity,
        #[message_gen(server_authoritative = "mutable")]
        label: PluginText,
        #[message_gen(server_authoritative = "mutable")]
        detail: Option<PluginText>,
        #[message_gen(server_authoritative = "mutable")]
        link: Option<String>,
    },
    // What a plugin says about a person, which reaches whoever shares a community with them, as
    // their profile does. See `app::plugin::annotation`.
    #[message_gen(no_commands)]
    UserAnnotation {
        #[message_gen(id)]
        id: AnnotationId,
        #[message_gen(server_authoritative)]
        user: UserId,
        #[message_gen(server_authoritative)]
        plugin: String,
        #[message_gen(server_authoritative)]
        kind: String,
        #[message_gen(server_authoritative = "mutable")]
        severity: Severity,
        #[message_gen(server_authoritative = "mutable")]
        label: PluginText,
        #[message_gen(server_authoritative = "mutable")]
        detail: Option<PluginText>,
        #[message_gen(server_authoritative = "mutable")]
        link: Option<String>,
    },
    // A community's use of a plugin: whether it turned it on, and its settings there without
    // their secrets, which only holders of Manage plugins receive. See
    // `app::plugin::community`.
    #[message_gen(no_commands)]
    CommunityPlugin {
        #[message_gen(id = "client_authoritative")]
        community: CommunityId,
        #[message_gen(id = "client_authoritative")]
        plugin: String,
        #[message_gen(server_authoritative = "mutable")]
        enabled: bool,
        #[message_gen(server_authoritative = "mutable")]
        settings: serde_json::Value,
        // The secret settings that are set, whose values are never read back.
        #[message_gen(server_authoritative = "mutable")]
        secrets_set: Vec<String>,
    },
    // A plugin told the person of something in `channel`, about `message` if given; only they
    // receive it, and their apps show it as a notification. `text` is the plugin's, drawn from
    // its catalogue. See `app::plugin::notice`.
    #[message_gen(custom_event)]
    PluginNotice {
        id: crate::PluginNoticeId,
        plugin: String,
        channel: ChannelId,
        community: Option<CommunityId>,
        // For a notice in a thread, the channel the thread is in.
        parent_channel: Option<ChannelId>,
        text: PluginText,
        message: Option<MessageId>,
    },
    // A plugin's own event: `kind` and `payload` are the plugin's, published to whoever may
    // view `channel`, to `community`'s members, or with neither to one user. See
    // `spec/plugins.md`.
    #[message_gen(custom_event)]
    PluginEvent {
        plugin: String,
        kind: String,
        channel: Option<ChannelId>,
        community: Option<CommunityId>,
        payload: serde_json::Value,
    },
    // An invite to a community. It is made by `POST /communities/{community}/invites`, whose
    // body may choose its code and so is written by hand (`api::invite::InviteCreateRequest`).
    #[message_gen(no_create)]
    Invite {
        #[message_gen(id = "client_authoritative")]
        code: String,
        #[message_gen(parent)]
        community: CommunityId,
        #[message_gen(server_authoritative)]
        created_by: UserId,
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
        #[message_gen(id)]
        id: ReportCategoryId,
        /// Which built-in category this is; `null` for one the deployment added.
        #[message_gen(server_authoritative)]
        builtin: Option<BuiltinCategory>,
        /// 1 to `app::report::CATEGORY_NAME_MAX_CHARS` characters, in any language. Only a
        /// category of the deployment's own is renamed.
        name: String,
        /// What it covers, shown beneath its name; at most
        /// `app::report::CATEGORY_DESCRIPTION_MAX_CHARS` characters, and `null` for none. Only a
        /// category of the deployment's own is described.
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
    // (`api::attachment::attachment_to_api`).
    #[message_gen(no_events, no_create)]
    Attachment {
        #[message_gen(id)]
        id: AttachmentId,
        #[message_gen(server_authoritative)]
        file_name: String,
        #[message_gen(server_authoritative)]
        mime_type: String,
        #[message_gen(server_authoritative)]
        download_url: String,
        /// A picture's size in pixels as its uploader measured it, both or neither, so a reader
        /// can make room for it before it loads.
        #[message_gen(server_authoritative)]
        width: Option<u32>,
        #[message_gen(server_authoritative)]
        height: Option<u32>,
        /// What a picture or video shows, in its uploader's words, for readers who cannot see
        /// it, at most `app::attachment::DESCRIPTION_MAX_CHARS` characters; absent from a record
        /// when it has none, and `null` or blank in a change clears it. Apps give it as the
        /// attachment's text alternative.
        #[message_gen(record(serde(default, skip_serializing_if = "Option::is_none")))]
        description: Option<String>,
        /// A smaller copy of a picture, SVG, or video, made by the server for showing it inline,
        /// where one was made and is worth having (`app::attachment::preview`); absent otherwise,
        /// and until it is made, which `attachmentPreviewed` announces. The original, at
        /// `downloadUrl`, is what is saved, and what is shown at full size when it is `inline`;
        /// an SVG's preview is drawn at the SVG's own size, fitted within the preview box, and is
        /// what is shown of it at full size too.
        #[message_gen(server_authoritative)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview: Option<AttachmentPreview>,
        /// Whether `downloadUrl` serves the file for showing in place, as its own type: true for
        /// the kinds browsers show without running anything (`app::attachment::INLINE_TYPES`),
        /// false for the rest, an SVG among them, which it serves to be saved. Apps show a file
        /// that is not inline in place only through its `preview`, and offer it to save until it
        /// has one. Absent from a deployment that predates it, and true.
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
        #[message_gen(id)]
        id: IdentityProviderId,
        name: String,
        /// The issuer URL; `{issuer}/.well-known/openid-configuration` must name it. Fixed once
        /// the provider is added: changing it is adding another provider.
        #[message_gen(permanent)]
        issuer: String,
        /// Fixed once the provider is added, as `issuer` is.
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
        #[message_gen(id)]
        id: DeploymentRoleId,
        /// Its rank: higher outranks lower, from 1.
        #[message_gen(server_authoritative)]
        position: i32,
        name: String,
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
        #[message_gen(id)]
        id: VoiceServerId,
        name: String,
        /// The base URL clients open for signalling and measure latency against.
        url: String,
        /// The most participants the server carries at once.
        capacity: i32,
        /// Whether an operator lets it take calls. Changing it lifts any suspension.
        #[message_gen(updatable)]
        enabled: bool,
        /// Until when it takes no new calls because enough distinct people failed to reach it;
        /// absent when it is not suspended. It takes calls again on its own after that.
        #[message_gen(server_authoritative)]
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        suspended_until: Option<chrono::DateTime<Utc>>,
        /// Participants the server carried at its last report.
        #[message_gen(server_authoritative)]
        participants: i32,
        /// When the server last reported its load; absent until it has reported once.
        #[message_gen(server_authoritative)]
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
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
        #[message_gen(id)]
        #[schema(value_type = String)]
        domain: crate::federation::Domain,
        #[message_gen(server_authoritative)]
        origin: crate::federation::Origin,
        /// The administrator who added it; `null` when it was added from the terminal, recorded on
        /// first contact, or its adder's account is gone.
        #[message_gen(server_authoritative)]
        added_by: Option<UserId>,
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        /// What an administrator noted of it; `null` when nothing is.
        #[message_gen(updatable)]
        note: Option<String>,
        /// The key pinned when it was first contacted, in unpadded base64url; `null` until then.
        #[message_gen(server_authoritative)]
        public_key: Option<String>,
        #[message_gen(server_authoritative)]
        public_key_fingerprint: Option<String>,
        #[message_gen(server_authoritative)]
        first_contact_at: Option<chrono::DateTime<Utc>>,
        #[message_gen(server_authoritative)]
        last_contact_at: Option<chrono::DateTime<Utc>>,
        /// A key it presented other than the pinned one, refused until an administrator accepts
        /// it.
        #[message_gen(server_authoritative)]
        offered_key: Option<String>,
        #[message_gen(server_authoritative)]
        offered_key_fingerprint: Option<String>,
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
        /// The software it said it runs, for people to read.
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
        #[message_gen(id)]
        id: NewsletterPostId,
        /// Up to 200 characters.
        subject: String,
        /// Markdown, up to 100000 characters.
        body: String,
        /// The body as the mail shows it.
        #[message_gen(server_authoritative)]
        html: String,
        #[message_gen(server_authoritative)]
        author: Option<UserId>,
        #[message_gen(server_authoritative)]
        created_at: chrono::DateTime<Utc>,
        #[message_gen(server_authoritative)]
        updated_at: chrono::DateTime<Utc>,
        /// When it was sent; `null` while it is a draft.
        #[message_gen(server_authoritative)]
        sent_at: Option<chrono::DateTime<Utc>>,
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

#[cfg(test)]
mod tests {
    use crate::{AttachmentId, IconId, MessageId, UserId};
    use serde_json::json;

    use super::request::{CommunityUpdateRequest, MessageCreateRequest};
    use super::server_event::{CommunityEvent, MessageEvent, ReactEvent, ServerEvent};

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
