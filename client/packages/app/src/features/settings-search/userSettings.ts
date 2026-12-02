import type { Messages } from "@/i18n/messages";
import { offeredIf, settingIndex } from "./settingEntries";

/** What decides which of Settings' controls this device, deployment, and account offer. */
export interface UserSettingsContext {
  /** The microphone and speaker can be chosen (`VoiceCall.hasAudioDeviceChoice`). */
  audioDeviceChoice: boolean;
  /** The microphone's volume can be set (`VoiceCall.hasInputVolume`). */
  inputVolume: boolean;
  /** Not a phone: the system's notifications are offered. */
  systemNotifications: boolean;
  /** A phone that can be woken by push. */
  push: boolean;
  /** The desktop app, which can run without its window. */
  background: boolean;
  /** The desktop app, where its own title bar may be traded for the system's. */
  titleBar: boolean;
  /** The desktop build that updates itself. */
  updates: boolean;
  /** The user signs in to other servers with their home account. */
  otherServers: boolean;
  /** The deployment sends email and the account is a person of it. */
  email: boolean;
  /** The account is of this deployment rather than of another, whose home keeps its password. */
  home: boolean;
}

const account = (m: Messages) => [m.settings.account];
const security = (m: Messages) => [m.settings.account, m.security.title];
const email = (m: Messages) => [m.settings.account, m.email.title];
const audio = (m: Messages) => [m.settings.audio];
const notifications = (m: Messages) => [m.notifications.settings];
const desktop = (m: Messages) => [m.desktopBackground.settings];
const appearance = (m: Messages) => [m.settings.appearance];
const developer = (m: Messages) => [m.bots.developerMode];
const nowhere = () => [];

/** Everything Settings (`SettingsDialog`) holds that its search finds, in its order. */
export const USER_SETTINGS = settingIndex<UserSettingsContext>()([
  { id: "user.account", label: (m) => m.settings.account, place: nowhere },
  { id: "user.security", label: (m) => m.security.open, place: account },
  {
    id: "user.security.password",
    label: (m) => m.security.passwordHeading,
    place: security,
    dialog: "security",
    availability: (c) => offeredIf(c.home),
  },
  {
    id: "user.security.authenticator",
    label: (m) => m.security.authenticatorHeading,
    place: security,
    dialog: "security",
  },
  {
    id: "user.security.passkeys",
    label: (m) => m.security.passkeysHeading,
    place: security,
    dialog: "security",
  },
  {
    id: "user.security.identities",
    label: (m) => m.security.identitiesHeading,
    place: security,
    dialog: "security",
    availability: (c) => offeredIf(c.home),
  },
  {
    id: "user.security.recovery",
    label: (m) => m.security.recoveryHeading,
    place: security,
    dialog: "security",
  },
  {
    id: "user.security.devices",
    label: (m) => m.deviceLink.heading,
    place: security,
    dialog: "security",
    availability: (c) => offeredIf(c.home),
  },
  {
    id: "user.security.signIns",
    label: (m) => m.security.signInsHeading,
    place: security,
    dialog: "security",
  },
  {
    id: "user.security.deleteAccount",
    label: (m) => m.security.deleteAccountHeading,
    place: security,
    dialog: "security",
  },
  {
    id: "user.email",
    label: (m) => m.email.open,
    place: account,
    availability: (c) => offeredIf(c.email),
  },
  {
    id: "user.email.address",
    label: (m) => m.email.addressHeading,
    place: email,
    dialog: "email",
    availability: (c) => offeredIf(c.email),
  },
  {
    id: "user.email.showOnProfile",
    label: (m) => m.email.showOnProfile,
    hint: (m) => m.email.showOnProfileHint,
    place: email,
    dialog: "email",
    availability: (c) => offeredIf(c.email),
  },
  {
    id: "user.email.digest",
    label: (m) => m.email.digest,
    hint: (m) => m.email.digestHint,
    place: email,
    dialog: "email",
    availability: (c) => offeredIf(c.email),
  },
  { id: "user.accounts", label: (m) => m.accounts.heading, place: nowhere },
  {
    id: "user.accounts.useSeveral",
    label: (m) => m.accounts.useSeveral,
    hint: (m) => m.accounts.useSeveralHint,
    place: (m) => [m.accounts.heading],
  },
  { id: "user.audio", label: (m) => m.settings.audio, place: nowhere },
  {
    id: "user.audio.microphone",
    label: (m) => m.settings.microphone,
    place: audio,
    availability: (c) => offeredIf(c.audioDeviceChoice),
  },
  {
    id: "user.audio.inputVolume",
    label: (m) => m.voice.inputVolume,
    place: audio,
    availability: (c) => offeredIf(c.inputVolume),
  },
  {
    id: "user.audio.speaker",
    label: (m) => m.settings.speaker,
    place: audio,
    availability: (c) => offeredIf(c.audioDeviceChoice),
  },
  { id: "user.audio.outputVolume", label: (m) => m.voice.outputVolume, place: audio },
  {
    id: "user.audio.notificationOutput",
    label: (m) => m.settings.notificationOutput,
    place: audio,
  },
  { id: "user.audio.camera", label: (m) => m.settings.camera, place: audio },
  { id: "user.notifications", label: (m) => m.notifications.settings, place: nowhere },
  {
    id: "user.notifications.system",
    label: (m) => m.notifications.desktop,
    hint: (m) => m.notifications.desktopHint,
    place: notifications,
    availability: (c) => offeredIf(c.systemNotifications),
  },
  {
    id: "user.notifications.push",
    label: (m) => m.notifications.push,
    hint: (m) => m.notifications.pushHint,
    place: notifications,
    availability: (c) => offeredIf(c.push),
  },
  {
    id: "user.notifications.sounds",
    label: (m) => m.notifications.sounds,
    hint: (m) => m.notifications.soundsHint,
    place: notifications,
  },
  {
    id: "user.desktop",
    label: (m) => m.desktopBackground.settings,
    place: nowhere,
    availability: (c) => offeredIf(c.background),
  },
  {
    id: "user.desktop.hideOnClose",
    label: (m) => m.desktopBackground.hideOnClose,
    hint: (m) => m.desktopBackground.hideOnCloseHint,
    place: desktop,
    availability: (c) => offeredIf(c.background),
  },
  {
    id: "user.desktop.openAtLogin",
    label: (m) => m.desktopBackground.openAtLogin,
    hint: (m) => m.desktopBackground.openAtLoginHint,
    place: desktop,
    availability: (c) => offeredIf(c.background),
  },
  {
    id: "user.language",
    label: (m) => m.settings.languageLabel,
    hint: (m) => m.settings.languageHint,
    place: (m) => [m.settings.language],
  },
  { id: "user.appearance", label: (m) => m.settings.appearance, place: nowhere },
  { id: "user.appearance.theme", label: (m) => m.themeModeLabel, place: appearance },
  { id: "user.appearance.palette", label: (m) => m.paletteLabel, place: appearance },
  {
    id: "user.appearance.contrast",
    label: (m) => m.contrastLabel,
    hint: (m) => m.contrastHint,
    place: appearance,
  },
  { id: "user.appearance.zoom", label: (m) => m.settings.zoom, place: appearance },
  {
    id: "user.appearance.messageTextSize",
    label: (m) => m.settings.messageTextSize,
    hint: (m) => m.settings.messageTextSizeHint,
    place: appearance,
  },
  {
    id: "user.appearance.messageSpacing",
    label: (m) => m.settings.messageSpacing,
    hint: (m) => m.settings.messageSpacingHint,
    place: appearance,
  },
  {
    id: "user.appearance.motionSpeed",
    label: (m) => m.settings.motionSpeed,
    hint: (m) => m.settings.motionHint,
    place: appearance,
  },
  {
    id: "user.appearance.nameColors",
    label: (m) => m.settings.nameColors,
    hint: (m) => m.settings.nameColorsHint,
    place: appearance,
  },
  {
    id: "user.appearance.titleBar",
    label: (m) => m.settings.titleBar,
    hint: (m) => m.settings.titleBarHint,
    place: appearance,
    availability: (c) => offeredIf(c.titleBar),
  },
  {
    id: "user.messages.emoticons",
    label: (m) => m.settings.emoticonEmoji,
    hint: (m) => m.settings.emoticonEmojiHint,
    place: (m) => [m.settings.messages],
  },
  {
    id: "user.accessibility.announce",
    label: (m) => m.settings.announceMessages,
    hint: (m) => m.settings.announceMessagesHint,
    place: (m) => [m.settings.accessibility],
  },
  { id: "user.fonts", label: (m) => m.fonts.heading, hint: (m) => m.fonts.hint, place: nowhere },
  {
    id: "user.privacy.typing",
    label: (m) => m.settings.typingNotices,
    hint: (m) => m.settings.typingNoticesHint,
    place: (m) => [m.settings.privacy],
  },
  {
    id: "user.blocked",
    label: (m) => m.blocking.blockedUsers,
    hint: (m) => m.blocking.blockedUsersHint,
    place: nowhere,
  },
  {
    id: "user.otherServers",
    label: (m) => m.deployments.otherServers,
    place: nowhere,
    availability: (c) => offeredIf(c.otherServers),
  },
  {
    id: "user.updates",
    label: (m) => m.updates.title,
    hint: (m) => m.updates.hint,
    place: nowhere,
    availability: (c) => offeredIf(c.updates),
  },
  {
    id: "user.developer.mode",
    label: (m) => m.bots.developerMode,
    hint: (m) => m.bots.developerModeHint,
    place: nowhere,
  },
  {
    id: "user.developer.idWizard",
    label: (m) => m.bots.idWizard,
    hint: (m) => m.bots.idWizardHint,
    place: developer,
  },
  { id: "user.developer.bots", label: (m) => m.bots.manage, place: developer },
]);
