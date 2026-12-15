//! Background jobs as the dashboard and the terminal name them: what kind of work each is, and
//! how soon it must be done (`app::jobs`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// How soon a job must be done. Classes are taken in this order, each always keeping one place
/// to run in, so later classes are never starved by earlier ones.
#[crate::open]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
pub enum JobClass {
    /// Taking access away from what is already open, which someone is waiting on.
    Urgent,
    /// What someone is looking at a screen for: a code by mail, a preview of what they posted.
    Interactive,
    /// Cleaning up after a decision already made: a banned user's messages, a role's holders.
    Normal,
    /// Work for many at once: newsletters, digests, purges.
    Bulk,
    /// Upkeep no one waits on: sweeping what has expired.
    Maintenance,
}

crate::wire_name_traits!(JobClass);

impl JobClass {
    pub const ALL: &'static [Self] = <Self as strum::VariantArray>::VARIANTS;

    /// The number the `job` table stores, which orders the classes.
    pub fn rank(self) -> i16 {
        match self {
            Self::Urgent => 0,
            Self::Interactive => 1,
            Self::Normal => 2,
            Self::Bulk => 3,
            Self::Maintenance => 4,
            // As `of_rank` takes a rank it does not know: the least pressing.
            #[cfg(feature = "unknown_values")]
            Self::Unrecognized => 4,
        }
    }

    /// The class a stored rank names; an unknown one is taken as the least pressing.
    pub fn of_rank(rank: i16) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|class| class.rank() == rank)
            .unwrap_or(Self::Maintenance)
    }
}

/// A kind of job: what it does, which decides how it is run.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum JobKind {
    /// Deleting the messages a ban's deletion window covers.
    DeleteMessagesBy,
    /// Sweeping jobs given up long enough ago, and previews no server made in time.
    PruneFailedJobs,
    /// Sweeping sessions and sign-ins that have ended.
    SweepSignIns,
    /// Closing a poll at its deadline.
    ClosePoll,
    /// Ending the calls of voice servers that went silent, and calls left alone too long.
    ReapVoice,
    /// Taking a deleted role off its holders and the tags of it, then deleting it.
    PurgeRole,
    /// Taking a deleted custom emoji's reactions off, then deleting it and its picture.
    PurgeCustomEmoji,
    /// Deleting what plugins kept in a deleted community, channel, or account.
    ForgetPluginScope,
    /// Taking a removed plugin's notes away and its account out of its communities.
    RetirePlugin,
    /// Deleting everything a removed plugin kept.
    PurgePlugin,
    /// Signing out users from elsewhere whose homes the gates no longer admit.
    ShutOut,
    /// Rechecking every call on the deployment, for a change that touches them all.
    RecheckAllCalls,
    /// Asking other deployments whether their users here may stay, and reading their documents
    /// again.
    ConfirmStanding,
    /// Making the daily digests that are due.
    MakeDigests,
    /// Sweeping uploads never confirmed or never sent, and staging objects past their URLs.
    SweepUploads,
    /// Moving the files of deleted messages off the public read path.
    MoveEvidence,
    /// Sending one piece of mail.
    SendEmail,
    /// Queueing a newsletter post's mail to its subscribers.
    QueueNewsletter,
    /// Making a picture's preview.
    MakePicturePreview,
    /// Making a video's poster.
    MakeVideoPoster,
    /// Drawing an SVG's preview.
    MakeSvgPreview,
    /// Posting a message held for its previews once nothing holds it.
    ReleaseHeldMessage,
    /// Posting what waits for a busy channel's mana, as it recharges (`app::mana::queue`).
    DrainManaQueue,
    /// Dropping what someone has held where they can no longer post (`app::message::held`).
    DropHeldBy,
    /// Handing a plugin one of its timers once it falls due.
    FirePluginTimer,
    /// Sweeping ended community bans, old plugin notices, and old voice failure reports.
    SweepExpired,
    /// Recounting each community's members.
    RecountMembers,
    /// Writing the deployment's totals for the day.
    RecordStats,
    /// Deleting an icon nothing uses any more.
    ForgetIcon,
    /// Storing the icons confirmed before icons were stored fitted to their box, fitted.
    ShrinkIcons,
    /// Queueing previews of the SVGs uploaded before SVGs had them.
    QueueSvgPreviews,
    /// Deleting the files of deleted messages kept past the deployment's retention.
    PurgeEvidence,
    /// Sizing the NATS streams to their settings and the memory NATS has.
    FitStreams,
    /// Deleting a removed identity provider's links to accounts.
    ForgetIdentityProvider,
    /// Banning a community's members and erasing what it held, as its takedown from the
    /// dashboard asked.
    TakeDownCommunity,
    /// Delivering one notice to another deployment (`app::federation::notices`).
    DeliverNotice,
    /// Banning the accounts a bulk ban names, from a community or the deployment, as a ban of
    /// each one person would (`app::bulk_ban`).
    BulkBan,
    /// Telling the deployments the emigration gates no longer admit that this deployment's
    /// users there are refused (`app::federation::notices`).
    TellRefused,
    /// Publishing an event about a bot to its communities, a batch at a time
    /// (`app::profile_fanout`).
    AnnounceUser,
    /// Taking a deleted bot out of its communities, a batch at a time (`app::bot_retirement`).
    RetireBot,
}

crate::wire_name_traits!(JobKind);
#[cfg(feature = "database")]
crate::text_sql_traits!(JobKind);

impl JobKind {
    pub const ALL: &'static [Self] = <Self as strum::VariantArray>::VARIANTS;
}
