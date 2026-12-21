//! Each surface's index: what its search finds, in its order, named by the TypeScript client's
//! ids (`userSettings.ts`, `communitySettings.ts`, `adminSettings.ts`) where it has the same
//! thing. Only what this client draws is listed; each entry is anchored once where it is drawn.

use super::{Availability, Entry, SettingDialog, allowed_if, offered_if};
use crate::settings::Section;
use aspen_client_core::admin::tab_label;
use aspen_client_core::admin::{AdminTab, allowed_tabs};
use aspen_client_core::community_settings::{CommunityTab, community_tabs_for};
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use aspen_wire::CommunityId;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::permissions::Permissions;
use std::collections::HashSet;

/// Everything a settings search finds, on every surface. Each is in one index and anchored once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
pub enum Setting {
    #[strum(serialize = "user.account")]
    UserAccount,
    #[strum(serialize = "user.security")]
    UserSecurity,
    #[strum(serialize = "user.security.password")]
    UserSecurityPassword,
    #[strum(serialize = "user.security.authenticator")]
    UserSecurityAuthenticator,
    #[strum(serialize = "user.security.passkeys")]
    UserSecurityPasskeys,
    #[strum(serialize = "user.security.identities")]
    UserSecurityIdentities,
    #[strum(serialize = "user.security.recovery")]
    UserSecurityRecovery,
    #[strum(serialize = "user.security.devices")]
    UserSecurityDevices,
    #[strum(serialize = "user.security.signIns")]
    UserSecuritySignIns,
    #[strum(serialize = "user.security.deleteAccount")]
    UserSecurityDeleteAccount,
    #[strum(serialize = "user.email")]
    UserEmail,
    #[strum(serialize = "user.email.address")]
    UserEmailAddress,
    #[strum(serialize = "user.email.showOnProfile")]
    UserEmailShowOnProfile,
    #[strum(serialize = "user.email.digest")]
    UserEmailDigest,
    #[strum(serialize = "user.accounts")]
    UserAccounts,
    #[strum(serialize = "user.accounts.useSeveral")]
    UserAccountsUseSeveral,
    #[strum(serialize = "user.audio")]
    UserAudio,
    #[strum(serialize = "user.audio.microphone")]
    UserAudioMicrophone,
    #[strum(serialize = "user.audio.inputVolume")]
    UserAudioInputVolume,
    #[strum(serialize = "user.audio.speaker")]
    UserAudioSpeaker,
    #[strum(serialize = "user.audio.outputVolume")]
    UserAudioOutputVolume,
    #[strum(serialize = "user.audio.notificationOutput")]
    UserAudioNotificationOutput,
    #[strum(serialize = "user.audio.camera")]
    UserAudioCamera,
    /// This client's alone: the TypeScript client plays H.264 through the browser's own codecs.
    #[strum(serialize = "user.audio.h264")]
    UserAudioH264,
    #[strum(serialize = "user.notifications")]
    UserNotifications,
    #[strum(serialize = "user.notifications.system")]
    UserNotificationsSystem,
    #[strum(serialize = "user.notifications.push")]
    UserNotificationsPush,
    #[strum(serialize = "user.notifications.sounds")]
    UserNotificationsSounds,
    #[strum(serialize = "user.desktop")]
    UserDesktop,
    #[strum(serialize = "user.desktop.hideOnClose")]
    UserDesktopHideOnClose,
    #[strum(serialize = "user.desktop.openAtLogin")]
    UserDesktopOpenAtLogin,
    #[strum(serialize = "user.language")]
    UserLanguage,
    /// This client's alone: the TypeScript client's browser checks spelling itself.
    #[strum(serialize = "user.language.spelling")]
    UserLanguageSpelling,
    #[strum(serialize = "user.appearance")]
    UserAppearance,
    #[strum(serialize = "user.appearance.theme")]
    UserAppearanceTheme,
    #[strum(serialize = "user.appearance.palette")]
    UserAppearancePalette,
    #[strum(serialize = "user.appearance.contrast")]
    UserAppearanceContrast,
    #[strum(serialize = "user.appearance.zoom")]
    UserAppearanceZoom,
    #[strum(serialize = "user.appearance.messageTextSize")]
    UserAppearanceMessageTextSize,
    #[strum(serialize = "user.appearance.messageSpacing")]
    UserAppearanceMessageSpacing,
    #[strum(serialize = "user.appearance.motionSpeed")]
    UserAppearanceMotionSpeed,
    #[strum(serialize = "user.appearance.nameColors")]
    UserAppearanceNameColors,
    #[strum(serialize = "user.appearance.titleBar")]
    UserAppearanceTitleBar,
    #[strum(serialize = "user.messages.emoticons")]
    UserMessagesEmoticons,
    #[strum(serialize = "user.accessibility.announce")]
    UserAccessibilityAnnounce,
    #[strum(serialize = "user.fonts")]
    UserFonts,
    #[strum(serialize = "user.privacy.typing")]
    UserPrivacyTyping,
    #[strum(serialize = "user.blocked")]
    UserBlocked,
    #[strum(serialize = "user.otherServers")]
    UserOtherServers,
    #[strum(serialize = "user.developer.mode")]
    UserDeveloperMode,
    #[strum(serialize = "user.developer.idWizard")]
    UserDeveloperIdWizard,
    #[strum(serialize = "user.developer.bots")]
    UserDeveloperBots,
    #[strum(serialize = "community.tab.overview")]
    CommunityTabOverview,
    #[strum(serialize = "community.name")]
    CommunityName,
    #[strum(serialize = "community.icon")]
    CommunityIcon,
    #[strum(serialize = "community.joining")]
    CommunityJoining,
    #[strum(serialize = "community.defaultChannel")]
    CommunityDefaultChannel,
    #[strum(serialize = "community.suppressJoinMessages")]
    CommunitySuppressJoinMessages,
    #[strum(serialize = "community.notifications")]
    CommunityNotifications,
    #[strum(serialize = "community.nickname")]
    CommunityNickname,
    #[strum(serialize = "community.ownership")]
    CommunityOwnership,
    #[strum(serialize = "community.transfer")]
    CommunityTransfer,
    #[strum(serialize = "community.delete")]
    CommunityDelete,
    #[strum(serialize = "community.leave")]
    CommunityLeave,
    #[strum(serialize = "community.tab.layout")]
    CommunityTabLayout,
    #[strum(serialize = "community.tab.roles")]
    CommunityTabRoles,
    #[strum(serialize = "community.tab.members")]
    CommunityTabMembers,
    #[strum(serialize = "community.tab.emoji")]
    CommunityTabEmoji,
    #[strum(serialize = "community.emoji.add")]
    CommunityEmojiAdd,
    #[strum(serialize = "community.tab.plugins")]
    CommunityTabPlugins,
    #[strum(serialize = "community.banned")]
    CommunityBanned,
    #[strum(serialize = "community.voiceMuted")]
    CommunityVoiceMuted,
    #[strum(serialize = "admin.tab.overview")]
    AdminTabOverview,
    #[strum(serialize = "admin.growth")]
    AdminGrowth,
    #[strum(serialize = "admin.tab.fleet")]
    AdminTabFleet,
    #[strum(serialize = "admin.voiceServers")]
    AdminVoiceServers,
    #[strum(serialize = "admin.fleetHealth")]
    AdminFleetHealth,
    #[strum(serialize = "admin.tab.invites")]
    AdminTabInvites,
    #[strum(serialize = "admin.tab.roles")]
    AdminTabRoles,
    #[strum(serialize = "admin.tab.reports")]
    AdminTabReports,
    #[strum(serialize = "admin.tab.reportCategories")]
    AdminTabReportCategories,
    #[strum(serialize = "admin.tab.users")]
    AdminTabUsers,
    #[strum(serialize = "admin.tab.communities")]
    AdminTabCommunities,
    #[strum(serialize = "admin.tab.settings")]
    AdminTabSettings,
    #[strum(serialize = "admin.profile")]
    AdminProfile,
    #[strum(serialize = "admin.profile.displayName")]
    AdminProfileDisplayName,
    #[strum(serialize = "admin.profile.icon")]
    AdminProfileIcon,
    #[strum(serialize = "admin.documents")]
    AdminDocuments,
    #[strum(serialize = "admin.policies")]
    AdminPolicies,
    #[strum(serialize = "admin.policies.registrationInviteRequired")]
    AdminPoliciesRegistrationInviteRequired,
    #[strum(serialize = "admin.policies.requireTwoFactor")]
    AdminPoliciesRequireTwoFactor,
    #[strum(serialize = "admin.policies.botsEnabled")]
    AdminPoliciesBotsEnabled,
    #[strum(serialize = "admin.policies.fileTransfers")]
    AdminPoliciesFileTransfers,
    #[strum(serialize = "admin.policies.emailRequired")]
    AdminPoliciesEmailRequired,
    #[strum(serialize = "admin.policies.emailVerificationRequired")]
    AdminPoliciesEmailVerificationRequired,
    #[strum(serialize = "admin.policies.newsletterEnabled")]
    AdminPoliciesNewsletterEnabled,
    #[strum(serialize = "admin.policies.botsMaxPerUser")]
    AdminPoliciesBotsMaxPerUser,
    #[strum(serialize = "admin.policies.largeCommunityMembers")]
    AdminPoliciesLargeCommunityMembers,
    #[strum(serialize = "admin.policies.customEmojiLimit")]
    AdminPoliciesCustomEmojiLimit,
    #[strum(serialize = "admin.policies.uploadQuotaGib")]
    AdminPoliciesUploadQuotaGib,
    #[strum(serialize = "admin.policies.evidenceRetentionDays")]
    AdminPoliciesEvidenceRetentionDays,
    #[strum(serialize = "admin.policies.mana")]
    AdminPoliciesMana,
    #[strum(serialize = "admin.policies.manaMaxRecharge")]
    AdminPoliciesManaMaxRecharge,
    #[strum(serialize = "admin.policies.manaMax")]
    AdminPoliciesManaMax,
    #[strum(serialize = "admin.policies.manaAttachmentCost")]
    AdminPoliciesManaAttachmentCost,
    #[strum(serialize = "admin.policies.streams")]
    AdminPoliciesStreams,
    #[strum(serialize = "admin.policies.eventStreamMib")]
    AdminPoliciesEventStreamMib,
    #[strum(serialize = "admin.policies.voiceReportStreamMib")]
    AdminPoliciesVoiceReportStreamMib,
    #[strum(serialize = "admin.tab.newsletter")]
    AdminTabNewsletter,
    #[strum(serialize = "admin.tab.federation")]
    AdminTabFederation,
    #[strum(serialize = "admin.federation.gates")]
    AdminFederationGates,
    #[strum(serialize = "admin.federation.add")]
    AdminFederationAdd,
    #[strum(serialize = "admin.tab.identityProviders")]
    AdminTabIdentityProviders,
    #[strum(serialize = "admin.tab.plugins")]
    AdminTabPlugins,
    #[strum(serialize = "admin.tab.moderation")]
    AdminTabModeration,
    #[strum(serialize = "admin.tab.transfers")]
    AdminTabTransfers,
    #[strum(serialize = "admin.tab.jobs")]
    AdminTabJobs,
}

impl Setting {
    /// Its id, as the TypeScript client names it.
    pub fn name(self) -> &'static str {
        self.into()
    }
}

/// What decides which of Settings' controls this build and account offer.
pub struct UserContext {
    /// What this build's calls offer: Audio and video where it makes calls at all, and the
    /// microphone, speaker, and input volume where its calls take them.
    pub call: crate::calls::Capabilities,
    /// A build that lets the user choose the speaker notification sounds play through
    /// (`sounds::CHOOSES_SPEAKER`), which Audio and video holds whether it makes calls or not.
    pub notification_speaker: bool,
    /// The account signs in at other servers, which Settings lists.
    pub other_servers: bool,
    /// A platform whose reader may keep the system's title bar (`title_bar::CHOOSABLE`).
    pub title_bar: bool,
    /// A build that shows the system's notifications (`notify`), which the phones', woken by
    /// push instead, do not.
    pub system_notifications: bool,
    pub desktop: Desktop,
    /// The account is of this deployment rather than of another, whose home keeps its password,
    /// its identity providers, its sign-ins, and the account itself.
    pub home: bool,
    /// The deployment sends email and the account is a person of it (`email::offered`).
    pub email: bool,
    /// A build that keeps a font library to choose text and code fonts from
    /// (`fonts::library::installed`).
    pub fonts: bool,
    /// A build that looks for OpenH264 to play H.264 videos with, and has a library or Cisco's
    /// build to offer (`h264::has_entry`).
    pub h264: bool,
    /// A build that looks for a spell checker the system may lack (`spelling::Entry`).
    pub spelling: bool,
}

/// Which of the desktop app's choices its shell offers (`background::offered`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Desktop {
    /// A tray, which closing the window may leave the app in.
    pub hide_on_close: bool,
    /// Opening, hidden, at sign-in to the computer.
    pub open_at_login: bool,
}

fn nowhere() -> Vec<String> {
    Vec::new()
}

fn account() -> Vec<String> {
    vec![tr::settings::account()]
}

fn security() -> Vec<String> {
    vec![tr::settings::account(), tr::security::title()]
}

fn email() -> Vec<String> {
    vec![tr::settings::account(), tr::email::title()]
}

fn audio() -> Vec<String> {
    vec![tr::settings::audio()]
}

fn developer() -> Vec<String> {
    vec![tr::settings::developer()]
}

fn notifications() -> Vec<String> {
    vec![tr::notifications::settings()]
}

fn desktop() -> Vec<String> {
    vec![tr::desktop_background::settings()]
}

fn appearance() -> Vec<String> {
    vec![tr::settings::appearance()]
}

fn with_calls(context: &UserContext) -> super::Availability {
    offered_if(context.call.calls)
}

fn with_notification_speaker(context: &UserContext) -> super::Availability {
    offered_if(context.notification_speaker)
}

fn with_audio_device_choice(context: &UserContext) -> super::Availability {
    offered_if(context.call.calls && context.call.audio_device_choice)
}

fn with_video(context: &UserContext) -> super::Availability {
    offered_if(context.call.calls && context.call.video)
}

fn with_input_volume(context: &UserContext) -> super::Availability {
    offered_if(context.call.calls && context.call.input_volume)
}

fn with_system_notifications(context: &UserContext) -> super::Availability {
    offered_if(context.system_notifications)
}

fn with_title_bar(context: &UserContext) -> super::Availability {
    offered_if(context.title_bar)
}

fn with_desktop(context: &UserContext) -> super::Availability {
    offered_if(context.desktop.hide_on_close || context.desktop.open_at_login)
}

fn with_hide_on_close(context: &UserContext) -> super::Availability {
    offered_if(context.desktop.hide_on_close)
}

fn with_open_at_login(context: &UserContext) -> super::Availability {
    offered_if(context.desktop.open_at_login)
}

fn at_home(context: &UserContext) -> super::Availability {
    offered_if(context.home)
}

fn with_email(context: &UserContext) -> super::Availability {
    offered_if(context.email)
}

fn with_fonts(context: &UserContext) -> super::Availability {
    offered_if(context.fonts)
}

fn with_h264(context: &UserContext) -> super::Availability {
    offered_if(context.call.calls && context.h264)
}

fn with_spelling(context: &UserContext) -> super::Availability {
    offered_if(context.spelling)
}

/// A part of Email, which picking it opens.
const fn in_email(id: Setting, label: fn() -> String) -> Entry<UserContext, Section> {
    Entry {
        dialog: Some(SettingDialog::Email),
        availability: Some(with_email),
        ..user(Section::Account, id, label, email)
    }
}

/// A section of Sign-in and security, which picking it opens.
const fn in_security(id: Setting, label: fn() -> String) -> Entry<UserContext, Section> {
    Entry {
        dialog: Some(SettingDialog::Security),
        ..user(Section::Account, id, label, security)
    }
}

/// A user setting of `section`, with no hint or tags.
const fn user(
    section: Section,
    id: Setting,
    label: fn() -> String,
    place: fn() -> Vec<String>,
) -> Entry<UserContext, Section> {
    Entry {
        id,
        label,
        hint: None,
        place,
        tags: None,
        tab: Some(section),
        dialog: None,
        availability: None,
    }
}

/// Everything Settings (`settings.rs`) holds that its search finds, in its order.
pub static USER_SETTINGS: &[Entry<UserContext, Section>] = &[
    user(
        Section::Account,
        Setting::UserAccount,
        tr::settings::account,
        nowhere,
    ),
    user(
        Section::Account,
        Setting::UserSecurity,
        tr::security::open,
        account,
    ),
    Entry {
        availability: Some(at_home),
        ..in_security(
            Setting::UserSecurityPassword,
            tr::security::password_heading,
        )
    },
    in_security(
        Setting::UserSecurityAuthenticator,
        tr::security::authenticator_heading,
    ),
    in_security(
        Setting::UserSecurityPasskeys,
        tr::security::passkeys_heading,
    ),
    Entry {
        availability: Some(at_home),
        ..in_security(
            Setting::UserSecurityIdentities,
            tr::security::identities_heading,
        )
    },
    in_security(
        Setting::UserSecurityRecovery,
        tr::security::recovery_heading,
    ),
    Entry {
        availability: Some(at_home),
        ..in_security(Setting::UserSecurityDevices, tr::device_link::heading)
    },
    Entry {
        availability: Some(at_home),
        ..in_security(Setting::UserSecuritySignIns, tr::security::sign_ins_heading)
    },
    Entry {
        availability: Some(at_home),
        ..in_security(
            Setting::UserSecurityDeleteAccount,
            tr::security::delete_account_heading,
        )
    },
    Entry {
        availability: Some(with_email),
        ..user(
            Section::Account,
            Setting::UserEmail,
            tr::email::open,
            account,
        )
    },
    in_email(Setting::UserEmailAddress, tr::email::address_heading),
    Entry {
        hint: Some(tr::email::show_on_profile_hint),
        ..in_email(Setting::UserEmailShowOnProfile, tr::email::show_on_profile)
    },
    Entry {
        hint: Some(tr::email::digest_hint),
        ..in_email(Setting::UserEmailDigest, tr::email::digest)
    },
    user(
        Section::Account,
        Setting::UserAccounts,
        tr::accounts::heading,
        account,
    ),
    Entry {
        hint: Some(tr::settings::hints::use_several),
        ..user(
            Section::Account,
            Setting::UserAccountsUseSeveral,
            tr::accounts::use_several,
            || vec![tr::settings::account(), tr::accounts::heading()],
        )
    },
    user(
        Section::Notifications,
        Setting::UserNotifications,
        tr::notifications::settings,
        nowhere,
    ),
    Entry {
        hint: Some(tr::notifications::desktop_hint),
        availability: Some(with_system_notifications),
        ..user(
            Section::Notifications,
            Setting::UserNotificationsSystem,
            tr::notifications::desktop,
            notifications,
        )
    },
    Entry {
        hint: Some(tr::notifications::push_hint),
        // Waking a phone by push is the TypeScript client's on Android and iOS; no build of
        // this client is woken by it, so it is listed, as on a computer, as not available.
        availability: Some(|_| super::Availability::Unavailable),
        ..user(
            Section::Notifications,
            Setting::UserNotificationsPush,
            tr::notifications::push,
            notifications,
        )
    },
    Entry {
        hint: Some(tr::notifications::sounds_hint),
        ..user(
            Section::Notifications,
            Setting::UserNotificationsSounds,
            tr::notifications::sounds,
            notifications,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::announce_messages),
        ..user(
            Section::Accessibility,
            Setting::UserAccessibilityAnnounce,
            tr::settings::announce_messages,
            || vec![tr::settings::accessibility()],
        )
    },
    Entry {
        availability: Some(with_notification_speaker),
        ..user(
            Section::Audio,
            Setting::UserAudio,
            tr::settings::audio,
            nowhere,
        )
    },
    Entry {
        availability: Some(with_audio_device_choice),
        ..user(
            Section::Audio,
            Setting::UserAudioMicrophone,
            tr::settings::microphone,
            audio,
        )
    },
    Entry {
        availability: Some(with_input_volume),
        ..user(
            Section::Audio,
            Setting::UserAudioInputVolume,
            tr::voice::input_volume,
            audio,
        )
    },
    Entry {
        availability: Some(with_audio_device_choice),
        ..user(
            Section::Audio,
            Setting::UserAudioSpeaker,
            tr::settings::speaker,
            audio,
        )
    },
    Entry {
        availability: Some(with_calls),
        ..user(
            Section::Audio,
            Setting::UserAudioOutputVolume,
            tr::voice::output_volume,
            audio,
        )
    },
    Entry {
        availability: Some(with_notification_speaker),
        ..user(
            Section::Audio,
            Setting::UserAudioNotificationOutput,
            tr::settings::notification_output,
            audio,
        )
    },
    Entry {
        availability: Some(with_video),
        ..user(
            Section::Audio,
            Setting::UserAudioCamera,
            tr::settings::camera,
            audio,
        )
    },
    Entry {
        hint: Some(tr::openh264::search_hint),
        availability: Some(with_h264),
        ..user(
            Section::Audio,
            Setting::UserAudioH264,
            tr::openh264::heading,
            audio,
        )
    },
    user(
        Section::Appearance,
        Setting::UserAppearance,
        tr::settings::appearance,
        nowhere,
    ),
    user(
        Section::Appearance,
        Setting::UserAppearanceTheme,
        tr::theme_mode_label,
        appearance,
    ),
    user(
        Section::Appearance,
        Setting::UserAppearancePalette,
        tr::palette_label,
        appearance,
    ),
    Entry {
        hint: Some(tr::settings::hints::contrast),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceContrast,
            tr::contrast_label,
            appearance,
        )
    },
    user(
        Section::Appearance,
        Setting::UserAppearanceZoom,
        tr::settings::zoom,
        appearance,
    ),
    Entry {
        hint: Some(tr::settings::hints::message_text_size),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceMessageTextSize,
            tr::settings::message_text_size,
            appearance,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::message_spacing),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceMessageSpacing,
            tr::settings::message_spacing,
            appearance,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::motion),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceMotionSpeed,
            tr::settings::motion_speed,
            appearance,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::name_colors),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceNameColors,
            tr::settings::name_colors,
            appearance,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::title_bar),
        availability: Some(with_title_bar),
        ..user(
            Section::Appearance,
            Setting::UserAppearanceTitleBar,
            tr::settings::title_bar,
            appearance,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::emoticon_emoji),
        ..user(
            Section::Messages,
            Setting::UserMessagesEmoticons,
            tr::settings::emoticon_emoji,
            || vec![tr::settings::messages()],
        )
    },
    Entry {
        hint: Some(tr::settings::hints::language),
        ..user(
            Section::Language,
            Setting::UserLanguage,
            tr::settings::language_label,
            || vec![tr::settings::language()],
        )
    },
    Entry {
        hint: Some(tr::spelling::search_hint),
        availability: Some(with_spelling),
        ..user(
            Section::Language,
            Setting::UserLanguageSpelling,
            tr::spelling::heading,
            || vec![tr::settings::language()],
        )
    },
    Entry {
        hint: Some(tr::settings::hints::typing_notices),
        ..user(
            Section::Privacy,
            Setting::UserPrivacyTyping,
            tr::settings::typing_notices,
            || vec![tr::settings::privacy()],
        )
    },
    Entry {
        hint: Some(tr::blocking::blocked_users_hint),
        ..user(
            Section::Privacy,
            Setting::UserBlocked,
            tr::blocking::blocked_users,
            || vec![tr::settings::privacy()],
        )
    },
    Entry {
        hint: Some(tr::settings::hints::fonts),
        availability: Some(with_fonts),
        ..user(
            Section::Fonts,
            Setting::UserFonts,
            tr::fonts::heading,
            nowhere,
        )
    },
    Entry {
        availability: Some(with_desktop),
        ..user(
            Section::Desktop,
            Setting::UserDesktop,
            tr::desktop_background::settings,
            nowhere,
        )
    },
    Entry {
        hint: Some(tr::settings::hints::hide_on_close),
        availability: Some(with_hide_on_close),
        ..user(
            Section::Desktop,
            Setting::UserDesktopHideOnClose,
            tr::desktop_background::hide_on_close,
            desktop,
        )
    },
    Entry {
        hint: Some(tr::desktop_background::open_at_login_hint),
        availability: Some(with_open_at_login),
        ..user(
            Section::Desktop,
            Setting::UserDesktopOpenAtLogin,
            tr::desktop_background::open_at_login,
            desktop,
        )
    },
    Entry {
        availability: Some(|context| offered_if(context.other_servers)),
        ..user(
            Section::OtherServers,
            Setting::UserOtherServers,
            tr::deployments::other_servers,
            nowhere,
        )
    },
    Entry {
        hint: Some(tr::bots::developer_mode_hint),
        ..user(
            Section::Developer,
            Setting::UserDeveloperMode,
            tr::bots::developer_mode,
            developer,
        )
    },
    Entry {
        hint: Some(tr::bots::id_wizard_hint),
        ..user(
            Section::Developer,
            Setting::UserDeveloperIdWizard,
            tr::bots::id_wizard,
            developer,
        )
    },
    user(
        Section::Developer,
        Setting::UserDeveloperBots,
        tr::bots::manage,
        developer,
    ),
];

/// What `setting` is called, and its hint, as they are said together.
pub(super) fn said_as(setting: Setting) -> String {
    fn named<Context, Tab>(entries: &[Entry<Context, Tab>], setting: Setting) -> Option<String> {
        let entry = entries.iter().find(|entry| entry.id == setting)?;
        let hint = entry.hint.map(|hint| hint());
        Some(
            std::iter::once((entry.label)())
                .chain(hint)
                .collect::<Vec<_>>()
                .join(", "),
        )
    }
    named(USER_SETTINGS, setting)
        .or_else(|| named(COMMUNITY_SETTINGS, setting))
        .or_else(|| named(ADMIN_SETTINGS, setting))
        .unwrap_or_default()
}

/// What decides which of a community's settings the reader may use.
pub struct CommunityContext {
    /// The tabs their access opens.
    pub tabs: Vec<CommunityTab>,
    /// Holds Manage community: the name, the icon, and where new members start.
    pub manage: bool,
    /// A moderator of the deployment, who may rename and delete any community.
    pub moderator: bool,
    pub member: bool,
    pub owner: bool,
    /// May set their own nickname here, or has one to see.
    pub nickname: bool,
    pub ban_members: bool,
    pub manage_calls: bool,
    pub manage_emoji: bool,
}

impl CommunityContext {
    /// What the reader holds in `community`, which community settings also draws its tabs and
    /// the Overview's sections by.
    pub fn of(store: &RecordStore, community: CommunityId) -> Self {
        let access = store.access(community);
        let has = |permission| access.as_ref().is_some_and(|access| access.has(permission));
        let me = store.my_user_id();
        let member = me
            .and_then(|me| store.member_roles(community, me))
            .is_some();
        let nickname = has(Permissions::CHANGE_NICKNAME)
            || me.is_some_and(|me| store.nickname(community, me).is_some());
        Self {
            tabs: community_tabs_for(access.as_ref()),
            manage: has(Permissions::MANAGE_COMMUNITY),
            moderator: access.as_ref().is_some_and(|access| access.moderator),
            member,
            owner: access.as_ref().is_some_and(|access| access.owner),
            nickname,
            ban_members: has(Permissions::BAN_MEMBERS),
            manage_calls: has(Permissions::MANAGE_CALLS),
            manage_emoji: has(Permissions::MANAGE_CUSTOM_EMOJI),
        }
    }
}

fn overview() -> Vec<String> {
    vec![tr::community_settings::overview_tab()]
}

fn joining() -> Vec<String> {
    vec![
        tr::community_settings::overview_tab(),
        tr::community_settings::joining_heading(),
    ]
}

fn members() -> Vec<String> {
    vec![tr::community_settings::members_tab()]
}

fn emoji() -> Vec<String> {
    vec![tr::community_settings::emoji_tab()]
}

fn ownership() -> Vec<String> {
    vec![
        tr::community_settings::overview_tab(),
        tr::community_settings::owner_heading(),
    ]
}

/// A community setting on `tab`, with no hint or tags.
const fn community(
    id: Setting,
    label: fn() -> String,
    place: fn() -> Vec<String>,
    tab: CommunityTab,
) -> Entry<CommunityContext, CommunityTab> {
    Entry {
        id,
        label,
        hint: None,
        place,
        tags: None,
        tab: Some(tab),
        dialog: None,
        availability: None,
    }
}

/// Everything community settings (`manage::settings`) holds that its search finds, in its order.
pub static COMMUNITY_SETTINGS: &[Entry<CommunityContext, CommunityTab>] = &[
    community(
        Setting::CommunityTabOverview,
        tr::community_settings::overview_tab,
        nowhere,
        CommunityTab::Overview,
    ),
    Entry {
        availability: Some(|c| allowed_if(c.manage || c.moderator)),
        ..community(
            Setting::CommunityName,
            tr::community_settings::name_label,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.manage)),
        ..community(
            Setting::CommunityIcon,
            tr::change_community_icon,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.manage)),
        ..community(
            Setting::CommunityJoining,
            tr::community_settings::joining_heading,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        hint: Some(tr::community_settings::default_channel_hint),
        availability: Some(|c| allowed_if(c.manage)),
        ..community(
            Setting::CommunityDefaultChannel,
            tr::community_settings::default_channel_label,
            joining,
            CommunityTab::Overview,
        )
    },
    Entry {
        hint: Some(tr::community_settings::suppress_join_messages_hint),
        availability: Some(|c| allowed_if(c.manage)),
        ..community(
            Setting::CommunitySuppressJoinMessages,
            tr::community_settings::suppress_join_messages,
            joining,
            CommunityTab::Overview,
        )
    },
    Entry {
        hint: Some(tr::notifications::community_hint),
        availability: Some(|c| offered_if(c.member)),
        ..community(
            Setting::CommunityNotifications,
            tr::notifications::notify_me,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        hint: Some(tr::profile::nickname_hint),
        availability: Some(|c| {
            if c.member {
                allowed_if(c.nickname)
            } else {
                Availability::Unavailable
            }
        }),
        ..community(
            Setting::CommunityNickname,
            tr::profile::nickname,
            overview,
            CommunityTab::Overview,
        )
    },
    community(
        Setting::CommunityOwnership,
        tr::community_settings::owner_heading,
        overview,
        CommunityTab::Overview,
    ),
    Entry {
        availability: Some(|c| allowed_if(c.owner)),
        ..community(
            Setting::CommunityTransfer,
            tr::community_settings::transfer_label,
            ownership,
            CommunityTab::Overview,
        )
    },
    Entry {
        hint: Some(tr::community_settings::delete_hint),
        availability: Some(|c| allowed_if(c.owner || c.moderator)),
        ..community(
            Setting::CommunityDelete,
            tr::community_settings::delete_heading,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        availability: Some(|c| offered_if(c.member && !c.owner)),
        ..community(
            Setting::CommunityLeave,
            tr::community_settings::leave,
            overview,
            CommunityTab::Overview,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.tabs.contains(&CommunityTab::Layout))),
        ..community(
            Setting::CommunityTabLayout,
            tr::channel_layout::tab,
            nowhere,
            CommunityTab::Layout,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.tabs.contains(&CommunityTab::Roles))),
        ..community(
            Setting::CommunityTabRoles,
            tr::community_settings::roles_tab,
            nowhere,
            CommunityTab::Roles,
        )
    },
    community(
        Setting::CommunityTabMembers,
        tr::community_settings::members_tab,
        nowhere,
        CommunityTab::Members,
    ),
    Entry {
        availability: Some(|c| allowed_if(c.ban_members)),
        ..community(
            Setting::CommunityBanned,
            tr::members::banned_heading,
            members,
            CommunityTab::Members,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.manage_calls)),
        ..community(
            Setting::CommunityVoiceMuted,
            tr::members::voice_muted_heading,
            members,
            CommunityTab::Members,
        )
    },
    community(
        Setting::CommunityTabEmoji,
        tr::community_settings::emoji_tab,
        nowhere,
        CommunityTab::Emoji,
    ),
    Entry {
        availability: Some(|c| allowed_if(c.manage_emoji)),
        ..community(
            Setting::CommunityEmojiAdd,
            tr::emoji_panel::add_heading,
            emoji,
            CommunityTab::Emoji,
        )
    },
    Entry {
        availability: Some(|c| allowed_if(c.tabs.contains(&CommunityTab::Plugins))),
        ..community(
            Setting::CommunityTabPlugins,
            tr::plugins::tab,
            nowhere,
            CommunityTab::Plugins,
        )
    },
];

/// What decides which of the dashboard's settings the reader may use: the tabs their deployment
/// permissions open (`allowed_tabs`), which its rail shows, and the permissions themselves, which
/// decide the parts of a tab drawn only to some.
pub struct AdminContext {
    pub tabs: Vec<AdminTab>,
    pub permissions: HashSet<DeploymentPermission>,
}

impl AdminContext {
    pub fn of(permissions: HashSet<DeploymentPermission>) -> AdminContext {
        AdminContext {
            tabs: allowed_tabs(&permissions),
            permissions,
        }
    }

    fn on(&self, tab: AdminTab) -> super::Availability {
        allowed_if(self.tabs.contains(&tab))
    }

    fn needs(&self, permission: DeploymentPermission) -> super::Availability {
        allowed_if(self.permissions.contains(&permission))
    }
}

/// A tab of the dashboard, which its link in the rail stands for.
macro_rules! admin_tab {
    ($id:ident, $tab:ident) => {
        Entry {
            id: Setting::$id,
            label: || tab_label(AdminTab::$tab),
            hint: None,
            place: nowhere,
            tags: None,
            tab: Some(AdminTab::$tab),
            dialog: None,
            availability: Some(|c: &AdminContext| c.on(AdminTab::$tab)),
        }
    };
}

/// A part of the dashboard's Settings tab, which whoever may open the tab may use.
const fn on_settings(
    id: Setting,
    label: fn() -> String,
    hint: Option<fn() -> String>,
    place: fn() -> Vec<String>,
) -> Entry<AdminContext, AdminTab> {
    Entry {
        id,
        label,
        hint,
        place,
        tags: None,
        tab: Some(AdminTab::Settings),
        dialog: None,
        availability: Some(|c| c.on(AdminTab::Settings)),
    }
}

fn admin_settings() -> Vec<String> {
    vec![tab_label(AdminTab::Settings)]
}

fn deployment_profile() -> Vec<String> {
    vec![tab_label(AdminTab::Settings), tr::admin::profile_title()]
}

fn policies() -> Vec<String> {
    vec![tab_label(AdminTab::Settings), tr::admin::policies_title()]
}

fn policies_email() -> Vec<String> {
    vec![
        tab_label(AdminTab::Settings),
        tr::admin::policies_title(),
        tr::admin::email_heading(),
    ]
}

fn policies_mana() -> Vec<String> {
    vec![
        tab_label(AdminTab::Settings),
        tr::admin::policies_title(),
        tr::admin::mana_heading(),
    ]
}

fn policies_streams() -> Vec<String> {
    vec![
        tab_label(AdminTab::Settings),
        tr::admin::policies_title(),
        tr::admin::streams_heading(),
    ]
}

/// Everything the Administration Dashboard (`admin`) holds that its search finds, in its rail's
/// order.
pub static ADMIN_SETTINGS: &[Entry<AdminContext, AdminTab>] = &[
    admin_tab!(AdminTabOverview, Overview),
    Entry {
        id: Setting::AdminGrowth,
        label: tr::admin::growth,
        hint: None,
        place: || vec![tab_label(AdminTab::Overview)],
        tags: None,
        tab: Some(AdminTab::Overview),
        dialog: None,
        availability: Some(|c| c.on(AdminTab::Overview)),
    },
    admin_tab!(AdminTabFleet, Fleet),
    Entry {
        id: Setting::AdminVoiceServers,
        label: tr::admin::voice_servers,
        hint: None,
        place: || vec![tab_label(AdminTab::Fleet)],
        tags: None,
        tab: Some(AdminTab::Fleet),
        dialog: None,
        availability: Some(|c| c.needs(DeploymentPermission::ManageVoiceServers)),
    },
    Entry {
        id: Setting::AdminFleetHealth,
        label: tr::admin::fleet,
        hint: Some(tr::admin::fleet_updated),
        place: || vec![tab_label(AdminTab::Fleet)],
        tags: None,
        tab: Some(AdminTab::Fleet),
        dialog: None,
        availability: Some(|c| c.needs(DeploymentPermission::ViewDashboard)),
    },
    admin_tab!(AdminTabInvites, Invites),
    admin_tab!(AdminTabRoles, Roles),
    admin_tab!(AdminTabReports, Reports),
    admin_tab!(AdminTabReportCategories, ReportCategories),
    admin_tab!(AdminTabUsers, Users),
    admin_tab!(AdminTabCommunities, Communities),
    admin_tab!(AdminTabSettings, Settings),
    on_settings(
        Setting::AdminProfile,
        tr::admin::profile_title,
        Some(tr::admin::profile_hint),
        admin_settings,
    ),
    on_settings(
        Setting::AdminProfileDisplayName,
        tr::admin::display_name,
        None,
        deployment_profile,
    ),
    on_settings(
        Setting::AdminProfileIcon,
        tr::admin::deployment_icon,
        None,
        deployment_profile,
    ),
    on_settings(
        Setting::AdminDocuments,
        tr::admin::documents_title,
        Some(tr::admin::documents_hint),
        admin_settings,
    ),
    on_settings(
        Setting::AdminPolicies,
        tr::admin::policies_title,
        Some(tr::admin::policies_hint),
        admin_settings,
    ),
    on_settings(
        Setting::AdminPoliciesRegistrationInviteRequired,
        tr::admin::registration_invite_required,
        Some(tr::admin::registration_invite_required_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesRequireTwoFactor,
        tr::admin::require_two_factor,
        Some(tr::admin::require_two_factor_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesBotsEnabled,
        tr::admin::bots_enabled,
        Some(tr::admin::bots_enabled_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesFileTransfers,
        tr::admin::file_transfers_allowed,
        Some(tr::admin::file_transfers_allowed_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesEmailRequired,
        tr::admin::email_required,
        Some(tr::admin::email_required_hint),
        policies_email,
    ),
    on_settings(
        Setting::AdminPoliciesEmailVerificationRequired,
        tr::admin::email_verification_required,
        Some(tr::admin::email_verification_required_hint),
        policies_email,
    ),
    on_settings(
        Setting::AdminPoliciesNewsletterEnabled,
        tr::admin::newsletter_enabled,
        Some(tr::admin::newsletter_enabled_hint),
        policies_email,
    ),
    on_settings(
        Setting::AdminPoliciesBotsMaxPerUser,
        tr::admin::bots_max_per_user,
        None,
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesLargeCommunityMembers,
        tr::admin::large_community_members,
        Some(tr::admin::large_community_members_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesCustomEmojiLimit,
        tr::admin::custom_emoji_limit,
        None,
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesUploadQuotaGib,
        tr::admin::upload_quota_gib,
        Some(tr::admin::upload_quota_gib_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesEvidenceRetentionDays,
        tr::admin::evidence_retention_days,
        Some(tr::admin::evidence_retention_days_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesMana,
        tr::admin::mana_heading,
        Some(tr::admin::mana_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesManaMaxRecharge,
        tr::admin::mana_max_recharge,
        Some(tr::admin::mana_max_recharge_hint),
        policies_mana,
    ),
    on_settings(
        Setting::AdminPoliciesManaMax,
        tr::admin::mana_max,
        Some(tr::admin::mana_max_hint),
        policies_mana,
    ),
    on_settings(
        Setting::AdminPoliciesManaAttachmentCost,
        tr::admin::mana_attachment_cost,
        Some(tr::admin::mana_attachment_cost_hint),
        policies_mana,
    ),
    on_settings(
        Setting::AdminPoliciesStreams,
        tr::admin::streams_heading,
        Some(tr::admin::streams_hint),
        policies,
    ),
    on_settings(
        Setting::AdminPoliciesEventStreamMib,
        tr::admin::event_stream_mib,
        None,
        policies_streams,
    ),
    on_settings(
        Setting::AdminPoliciesVoiceReportStreamMib,
        tr::admin::voice_report_stream_mib,
        None,
        policies_streams,
    ),
    admin_tab!(AdminTabNewsletter, Newsletter),
    admin_tab!(AdminTabFederation, Federation),
    Entry {
        id: Setting::AdminFederationGates,
        label: tr::federation::gates,
        hint: Some(tr::federation::gates_hint),
        place: || vec![tab_label(AdminTab::Federation)],
        tags: None,
        tab: Some(AdminTab::Federation),
        dialog: None,
        availability: Some(|c| c.on(AdminTab::Federation)),
    },
    Entry {
        id: Setting::AdminFederationAdd,
        label: tr::federation::add,
        hint: None,
        place: || vec![tab_label(AdminTab::Federation)],
        tags: None,
        tab: Some(AdminTab::Federation),
        dialog: None,
        availability: Some(|c| c.on(AdminTab::Federation)),
    },
    admin_tab!(AdminTabIdentityProviders, IdentityProviders),
    admin_tab!(AdminTabPlugins, Plugins),
    admin_tab!(AdminTabModeration, Moderation),
    admin_tab!(AdminTabTransfers, Transfers),
    admin_tab!(AdminTabJobs, Jobs),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use strum::VariantArray as _;

    /// Every source file of the app outside the settings search itself, which is where the
    /// anchors are.
    fn sources(directory: &Path, into: &mut Vec<String>) {
        for entry in std::fs::read_dir(directory).expect("the app's sources") {
            let path = entry.expect("a source").path();
            if path.ends_with("settings_search") {
                continue;
            }
            if path.is_dir() {
                sources(&path, into);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                into.push(std::fs::read_to_string(&path).expect("a source's text"));
            }
        }
    }

    /// How many times `Setting::{variant}` is written, as a whole name: not the start of a longer
    /// one (`UserAudio` in `UserAudioMicrophone`).
    fn written(sources: &[String], variant: &str) -> usize {
        let named = format!("Setting::{variant}");
        sources
            .iter()
            .map(|text| {
                text.match_indices(&named)
                    .filter(|(at, _)| {
                        text[at + named.len()..]
                            .chars()
                            .next()
                            .is_none_or(|next| !(next.is_alphanumeric() || next == '_'))
                    })
                    .count()
            })
            .sum()
    }

    /// Why a setting the index lists is drawn nowhere in this client.
    #[derive(Debug, Clone, Copy)]
    enum Undrawn {
        /// Listed as not available, as on a computer: no build of this client offers it.
        OfferedByNoBuild,
    }

    /// The settings listed and drawn nowhere, which have no anchor.
    const UNDRAWN: &[(Setting, Undrawn)] =
        &[(Setting::UserNotificationsPush, Undrawn::OfferedByNoBuild)];

    #[test]
    fn every_setting_is_indexed_and_anchored_once() {
        let indexed: Vec<Setting> = USER_SETTINGS
            .iter()
            .map(|entry| entry.id)
            .chain(COMMUNITY_SETTINGS.iter().map(|entry| entry.id))
            .chain(ADMIN_SETTINGS.iter().map(|entry| entry.id))
            .collect();
        let mut sources_read = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut sources_read,
        );
        assert!(sources_read.len() > 100, "the app's sources were not found");
        let mut wrong = Vec::new();
        for setting in Setting::VARIANTS {
            let entries = indexed.iter().filter(|id| *id == setting).count();
            if entries != 1 {
                wrong.push(format!("{} is in {entries} index entries", setting.name()));
            }
            let variant = format!("{setting:?}");
            let anchors = written(&sources_read, &variant);
            let drawn = !UNDRAWN.iter().any(|(undrawn, _)| undrawn == setting);
            if anchors != usize::from(drawn) {
                wrong.push(format!("{} is anchored {anchors} times", setting.name()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
