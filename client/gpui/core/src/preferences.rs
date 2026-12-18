//! User preferences, as the TypeScript client's `PreferenceStore` (`packages/protocol/src/
//! preferences.ts`) keeps them, under the same keys and in the same shapes, so either client
//! reads what the other wrote.
//!
//! A preference belongs to the install ([`Device`]), kept in the platform's storage under
//! [`STORAGE_PREFIX`], or to the user ([`Account`]), kept on their deployment, where each of
//! their devices reads it and a change on one reaches the others through the event stream
//! (`userPreferencesChanged`, which `Sync` follows). Its scope is part of its type, so a device
//! preference cannot be sent to the deployment nor an account one written to storage.
//!
//! Values are JSON. Each definition parses what was kept into its type; a value that does not
//! parse reads as the definition's fallback, so a stale or foreign entry never surprises the
//! code reading it.

use crate::net::Storage;
use aspen_wire::UserId;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::rc::Rc;

/// What every device preference's storage key begins with: the TypeScript client's prefix in
/// web storage, so a page of either client on one origin reads the other's.
pub const STORAGE_PREFIX: &str = "aspen.preference.";

/// The scope of preferences kept by this install.
#[derive(Debug, Clone, Copy)]
pub struct Device;

/// The scope of preferences kept on the user's deployment, the same on each of their devices.
#[derive(Debug, Clone, Copy)]
pub struct Account;

/// One preference: where it is kept (`S`, [`Device`] or [`Account`]), under what key, what it
/// reads as when nothing usable is kept, and how a kept value is read.
pub struct Preference<T, S> {
    /// Stable and namespaced (`rail.order`); the storage key after [`STORAGE_PREFIX`] for a
    /// device preference, the deployment's key for an account one.
    pub key: Cow<'static, str>,
    pub fallback: fn() -> T,
    /// The value kept, or `None` when it is not one this build can read.
    pub parse: fn(&Value) -> Option<T>,
    pub scope: PhantomData<S>,
}

pub type DevicePreference<T> = Preference<T, Device>;
pub type AccountPreference<T> = Preference<T, Account>;

impl<T, S> Preference<T, S> {
    /// The value `raw` holds, or the fallback when there is none or it does not parse.
    fn read(&self, raw: Option<&Value>) -> T {
        raw.and_then(|raw| (self.parse)(raw))
            .unwrap_or_else(|| (self.fallback)())
    }
}

/// An account preference with a value for it, for [`PreferenceStore::patch`], which writes
/// several in one request.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountValue {
    pub key: String,
    pub value: Value,
}

impl AccountValue {
    pub fn new<T: Serialize>(preference: &AccountPreference<T>, value: &T) -> AccountValue {
        AccountValue {
            key: preference.key.to_string(),
            value: serde_json::to_value(value).expect("a preference's value is JSON"),
        }
    }
}

/// Every preference held: this install's, read from its storage when first asked for, and the
/// account's, as the deployment last answered. Each change answers the keys whose values it
/// changed, which `Sync` tells the views as `Topic::Preference`.
pub struct PreferenceStore {
    storage: Rc<dyn Storage>,
    /// Device values read or written this run, by key: `None` for a key with nothing usable
    /// kept. Writes land here first, so a value holds for the run when storage refuses it.
    device: RefCell<HashMap<String, Option<Value>>>,
    account: Map<String, Value>,
    /// When the account's preferences were last written, as the deployment said; `None` before
    /// they are read, and when the user has written none.
    updated_at: Option<DateTime<Utc>>,
    account_loaded: bool,
}

impl PreferenceStore {
    pub fn new(storage: Rc<dyn Storage>) -> PreferenceStore {
        PreferenceStore {
            storage,
            device: RefCell::new(HashMap::new()),
            account: Map::new(),
            updated_at: None,
            account_loaded: false,
        }
    }

    /// The install's storage, where device preferences are kept beside what else the install
    /// notes (the uploads sent messages wait for).
    pub fn storage(&self) -> Rc<dyn Storage> {
        Rc::clone(&self.storage)
    }

    pub fn device<T>(&self, preference: &DevicePreference<T>) -> T {
        let key = preference.key.as_ref();
        let mut device = self.device.borrow_mut();
        let raw = device.entry(key.to_owned()).or_insert_with(|| {
            self.storage
                .get(&format!("{STORAGE_PREFIX}{key}"))
                .and_then(|kept| serde_json::from_str(&kept).ok())
        });
        preference.read(raw.as_ref())
    }

    /// Whether the account preferences have been read since sign-in; until they are, each
    /// reads as its fallback.
    pub fn account_loaded(&self) -> bool {
        self.account_loaded
    }

    pub fn account<T>(&self, preference: &AccountPreference<T>) -> T {
        preference.read(self.account.get(preference.key.as_ref()))
    }

    /// Whether the ID wizard offers to copy ids (`useIdWizard`): only while developer mode is on.
    pub fn id_wizard(&self) -> bool {
        self.account(&DEVELOPER_MODE) && self.account(&ID_WIZARD)
    }

    /// When the account preferences held were written, as the deployment said.
    pub fn updated_at(&self) -> Option<DateTime<Utc>> {
        self.updated_at
    }

    /// Keeps `value` on this install; the key, when its value changed.
    pub fn set_device<T: Serialize>(
        &self,
        preference: &DevicePreference<T>,
        value: &T,
    ) -> Option<String> {
        let key = preference.key.to_string();
        let value = serde_json::to_value(value).expect("a preference's value is JSON");
        let before = self
            .device
            .borrow_mut()
            .insert(key.clone(), Some(value.clone()));
        self.storage
            .set(&format!("{STORAGE_PREFIX}{key}"), &value.to_string());
        (before != Some(Some(value))).then_some(key)
    }

    /// Holds the account preferences the deployment answered with, replacing those held; the
    /// keys whose values changed. Answering with what is held changes nothing, so an
    /// announcement of a write this device made, or one read twice, is told to no one.
    pub fn replace_account(
        &mut self,
        values: Map<String, Value>,
        updated_at: Option<DateTime<Utc>>,
    ) -> Vec<String> {
        let changed = changed_keys(&self.account, &values);
        self.account = values;
        self.updated_at = updated_at;
        self.account_loaded = true;
        changed
    }

    /// Forgets the account's preferences, as at sign-out; this install's stay. The keys that
    /// changed.
    pub fn clear_account(&mut self) -> Vec<String> {
        let changed = changed_keys(&self.account, &Map::new());
        self.account = Map::new();
        self.updated_at = None;
        self.account_loaded = false;
        changed
    }

    /// Whether the deployment's announcement of a write at `written` tells of preferences newer
    /// than those held, which are then read again.
    pub fn stale_at(&self, written: DateTime<Utc>) -> bool {
        !self.account_loaded || self.updated_at.is_none_or(|held| held < written)
    }

    /// The request body writing `values` together: a JSON Merge Patch of the account's
    /// preferences, so no reader, here or on another device, sees some written without the
    /// rest.
    pub fn patch(values: &[AccountValue]) -> Map<String, Value> {
        values
            .iter()
            .map(|entry| (entry.key.clone(), entry.value.clone()))
            .collect()
    }
}

/// The keys whose values differ between `before` and `after`, in sorted order.
fn changed_keys(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<String> = before
        .keys()
        .chain(after.keys())
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

fn strings(raw: &Value) -> Option<Vec<String>> {
    raw.as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

/// How the user arranged the community rail, across every deployment they use: each entry's
/// rail key ([`crate::rail::rail_key`]), a folder as `folder:{id}`. Communities it does not name
/// follow those it does.
pub const RAIL_ORDER: AccountPreference<Vec<String>> = Preference {
    key: Cow::Borrowed("rail.order"),
    fallback: Vec::new,
    parse: strings,
    scope: PhantomData,
};

/// Whether a message box turns emoticons typed in it into emoji (`:)` into 🙂). On unless the
/// user turns it off, on every device they use.
pub const EMOTICON_EMOJI: AccountPreference<bool> = Preference {
    key: Cow::Borrowed("composing.emoticonEmoji"),
    fallback: || true,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether others are told when the caller is typing; they still see others typing. On unless
/// turned off under Privacy, on every device the caller uses (`Sync` follows it).
pub const TYPING_NOTICES: AccountPreference<bool> = Preference {
    key: Cow::Borrowed("privacy.typingNotices"),
    fallback: || true,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether the caller works with bots: the ID wizard and their bots dialog, under Settings'
/// Developer section. Off until turned on, on every device the caller uses.
pub const DEVELOPER_MODE: AccountPreference<bool> = Preference {
    key: Cow::Borrowed("developer.mode"),
    fallback: || false,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether everything with an id offers to copy it, last among its controls, while
/// [`DEVELOPER_MODE`] is on. On unless turned off, and kept while developer mode is off.
pub const ID_WIZARD: AccountPreference<bool> = Preference {
    key: Cow::Borrowed("developer.idWizard"),
    fallback: || true,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// The language the app shows: a tag of a catalogue it has (`i18n::languages`), or
/// [`crate::i18n::AUTOMATIC`] to follow the platform's languages. A tag this build lacks reads as
/// itself and resolves as automatic does, so a newer client's choice is kept, not overwritten.
pub const LANGUAGE: AccountPreference<String> = Preference {
    key: Cow::Borrowed("language"),
    fallback: || crate::i18n::AUTOMATIC.to_owned(),
    parse: |raw| raw.as_str().map(str::to_owned),
    scope: PhantomData,
};

/// The sizes message text may be drawn at, in pixels for body text, smallest first.
pub const MESSAGE_TEXT_SIZES: [u8; 5] = [14, 16, 18, 20, 24];

/// How large messages are drawn: their text and everything with it (names, times, reactions, the
/// message box), in pixels for body text; one of [`MESSAGE_TEXT_SIZES`].
pub const MESSAGE_TEXT_SIZE: AccountPreference<u8> = Preference {
    key: Cow::Borrowed("look.messageTextSize"),
    fallback: || 16,
    parse: |raw| {
        let size = raw.as_f64()?;
        MESSAGE_TEXT_SIZES
            .into_iter()
            .find(|allowed| f64::from(*allowed) == size)
    },
    scope: PhantomData,
};

/// The line spacings messages may be drawn at, as multiples of the normal, tightest first:
/// Normal, Wide, and Wider.
pub const MESSAGE_SPACINGS: [f64; 3] = [1., 1.2, 1.4];

/// How far apart the lines and paragraphs of messages are drawn; one of [`MESSAGE_SPACINGS`].
pub const MESSAGE_SPACING: AccountPreference<f64> = Preference {
    key: Cow::Borrowed("look.messageSpacing"),
    fallback: || 1.,
    parse: |raw| {
        let spacing = raw.as_f64()?;
        MESSAGE_SPACINGS
            .into_iter()
            .find(|allowed| *allowed == spacing)
    },
    scope: PhantomData,
};

/// The fastest animations may be made, as a multiple of their normal speed.
pub const MAX_MOTION_SPEED: f64 = 2.;

/// How fast the app's animations run, as a multiple of their normal speed, at which most take
/// 200 milliseconds or less; 0 turns them off. It follows the account, so every device moves
/// alike, while each device's own "reduce motion" setting still keeps movement out of its fades.
pub const MOTION_SPEED: AccountPreference<f64> = Preference {
    key: Cow::Borrowed("look.motionSpeed"),
    fallback: || 1.,
    parse: |raw| {
        let speed = raw.as_f64()?;
        (speed.is_finite() && (0. ..=MAX_MOTION_SPEED).contains(&speed)).then_some(speed)
    },
    scope: PhantomData,
};

/// Whether this install shows the system's notifications for messages the caller's notification
/// settings ask to be told of. Off until turned on.
pub const DESKTOP_NOTIFICATIONS: DevicePreference<bool> = Preference {
    key: Cow::Borrowed("notifications.desktop"),
    fallback: || false,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether this install plays a sound for such messages. On until turned off.
pub const NOTIFICATION_SOUNDS: DevicePreference<bool> = Preference {
    key: Cow::Borrowed("notifications.sounds"),
    fallback: || true,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether names are drawn in their roles' colours (`NAME_COLORS`). On unless turned off on this
/// device.
pub const NAME_COLORS: DevicePreference<bool> = Preference {
    key: Cow::Borrowed("look.nameColors"),
    fallback: || true,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// Whether a screen reader reads out each message that arrives in the conversation on screen
/// (`ANNOUNCE_MESSAGES`). Off until turned on on this device.
pub const ANNOUNCE_MESSAGES: DevicePreference<bool> = Preference {
    key: Cow::Borrowed("a11y.announceMessages"),
    fallback: || false,
    parse: Value::as_bool,
    scope: PhantomData,
};

/// The loudest a person's voice, or a call's own volume, may be set: a gain, 1 being as sent.
pub const MAX_USER_VOLUME: f64 = 2.;

/// A volume as kept: a gain from 0 to [`MAX_USER_VOLUME`].
fn parse_volume(raw: &Value) -> Option<f64> {
    raw.as_f64()
        .filter(|gain| (0. ..=MAX_USER_VOLUME).contains(gain))
}

/// How loud calls play on this install, everyone's voice and shared sound alike: a gain laid
/// over each person's own volume.
pub const OUTPUT_VOLUME: DevicePreference<f64> = Preference {
    key: Cow::Borrowed("audio.outputVolume"),
    fallback: || 1.,
    parse: parse_volume,
    scope: PhantomData,
};

/// How loud `user`'s voice is to this user alone.
pub fn user_volume(user: UserId) -> DevicePreference<f64> {
    Preference {
        key: Cow::Owned(format!("voice.volume.{}", user.0)),
        fallback: || 1.,
        parse: parse_volume,
        scope: PhantomData,
    }
}

/// Whether this user has silenced `user`'s voice for themself, keeping their volume.
pub fn user_muted(user: UserId) -> DevicePreference<bool> {
    Preference {
        key: Cow::Owned(format!("voice.muted.{}", user.0)),
        fallback: || false,
        parse: Value::as_bool,
        scope: PhantomData,
    }
}

/// How loud `user`'s voice plays: nothing while muted for this user, else their volume.
pub fn effective_user_volume(preferences: &PreferenceStore, user: UserId) -> f64 {
    if preferences.device(&user_muted(user)) {
        0.
    } else {
        preferences.device(&user_volume(user))
    }
}

/// How loud the sound of what `user` shares (a screen's or a game's) is to this user alone, apart
/// from their voice.
pub fn stream_volume(user: UserId) -> DevicePreference<f64> {
    Preference {
        key: Cow::Owned(format!("voice.streamVolume.{}", user.0)),
        fallback: || 1.,
        parse: parse_volume,
        scope: PhantomData,
    }
}

/// Whether this user has silenced the sound of what `user` shares for themself, keeping its
/// volume and their voice.
pub fn stream_muted(user: UserId) -> DevicePreference<bool> {
    Preference {
        key: Cow::Owned(format!("voice.streamMuted.{}", user.0)),
        fallback: || false,
        parse: Value::as_bool,
        scope: PhantomData,
    }
}

/// How loud the sound of what `user` shares plays: nothing while muted for this user, else its
/// volume.
pub fn effective_stream_volume(preferences: &PreferenceStore, user: UserId) -> f64 {
    if preferences.device(&stream_muted(user)) {
        0.
    } else {
        preferences.device(&stream_volume(user))
    }
}

/// Where this install stands with the question that offers Cisco's OpenH264 (`media::h264`).
pub const OPENH264_QUESTION: DevicePreference<crate::media::h264::Question> = Preference {
    key: Cow::Borrowed("video.openh264"),
    fallback: || crate::media::h264::Question::Unasked,
    parse: crate::media::h264::Question::parse,
    scope: PhantomData,
};

/// The spell checker the reader chose on this device, or the system's (`spelling`). Never synced:
/// it names files of this computer's.
pub const SPELL_CHECKER: DevicePreference<crate::spelling::Chosen> = Preference {
    key: Cow::Borrowed("spelling.checker"),
    fallback: || crate::spelling::Chosen::System,
    parse: crate::spelling::Chosen::parse,
    scope: PhantomData,
};

/// How loud this user's microphone is sent: a gain over what it captures, 1 as captured.
pub const INPUT_VOLUME: DevicePreference<f64> = Preference {
    key: Cow::Borrowed("audio.inputVolume"),
    fallback: || 1.,
    parse: parse_volume,
    scope: PhantomData,
};

/// The microphone calls capture.
pub const AUDIO_INPUT: DevicePreference<DeviceChoice> = Preference {
    key: Cow::Borrowed("audio.input"),
    fallback: || DeviceChoice::Default,
    parse: DeviceChoice::parse,
    scope: PhantomData,
};

/// The camera calls send, when the user turns it on.
pub const VIDEO_INPUT: DevicePreference<DeviceChoice> = Preference {
    key: Cow::Borrowed("video.input"),
    fallback: || DeviceChoice::Default,
    parse: DeviceChoice::parse,
    scope: PhantomData,
};

/// The speaker calls play through.
pub const AUDIO_OUTPUT: DevicePreference<DeviceChoice> = Preference {
    key: Cow::Borrowed("audio.output"),
    fallback: || DeviceChoice::Default,
    parse: DeviceChoice::parse,
    scope: PhantomData,
};

/// The speaker the app's notification sounds play through (the chime, the ringtone, and a
/// deployment lost and back); [`NotificationChoice::SameAsVoice`] follows [`AUDIO_OUTPUT`].
pub const NOTIFICATION_OUTPUT: DevicePreference<NotificationChoice> = Preference {
    key: Cow::Borrowed("audio.notificationOutput"),
    fallback: || NotificationChoice::SameAsVoice,
    parse: NotificationChoice::parse,
    scope: PhantomData,
};

/// Where notification sounds play: wherever voice chat plays, or a device of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationChoice {
    /// The voice chat's speaker, kept as `"voice"`.
    SameAsVoice,
    Device(DeviceChoice),
}

impl NotificationChoice {
    /// A choice as kept, or `None` when it is not one.
    pub fn parse(raw: &Value) -> Option<NotificationChoice> {
        if raw.as_str() == Some("voice") {
            return Some(NotificationChoice::SameAsVoice);
        }
        DeviceChoice::parse(raw).map(NotificationChoice::Device)
    }

    /// The device it means, given the voice chat's.
    pub fn resolve(&self, voice: &DeviceChoice) -> DeviceChoice {
        match self {
            NotificationChoice::SameAsVoice => voice.clone(),
            NotificationChoice::Device(device) => device.clone(),
        }
    }
}

impl Serialize for NotificationChoice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            NotificationChoice::SameAsVoice => serializer.serialize_str("voice"),
            NotificationChoice::Device(device) => device.serialize(serializer),
        }
    }
}

/// The most UTF-16 code units a device's id is kept with, and its label cut to, as the
/// TypeScript client counts a string's length.
const DEVICE_ID_MAX: usize = 512;
const DEVICE_LABEL_MAX: usize = 256;

/// A chosen microphone, speaker, or camera. Its id and its label are both kept: an id can change
/// (a browser salts its ids, and a device plugged into another port may be named anew), so when
/// the id is no longer among the devices the label finds it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceChoice {
    /// Whatever the system routes to, kept as `"default"`.
    Default,
    Named {
        id: String,
        label: String,
    },
}

impl DeviceChoice {
    /// A choice as kept, or `None` when it is not one: an id of 1 to [`DEVICE_ID_MAX`] code
    /// units and a label, which is cut to [`DEVICE_LABEL_MAX`].
    pub fn parse(raw: &Value) -> Option<DeviceChoice> {
        if raw.as_str() == Some("default") {
            return Some(DeviceChoice::Default);
        }
        let id = raw.get("id")?.as_str()?;
        let label = raw.get("label")?.as_str()?;
        let units = id.encode_utf16().count();
        if units == 0 || units > DEVICE_ID_MAX {
            return None;
        }
        Some(DeviceChoice::Named {
            id: id.to_owned(),
            label: utf16_prefix(label, DEVICE_LABEL_MAX).to_owned(),
        })
    }

    /// The device of `devices`, each an id and a label, that the choice means: the one of its
    /// id, else the first whose label, not empty, is its label; `None` for the system's default
    /// or a device that is gone.
    pub fn resolve<'a>(
        &self,
        devices: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<&'a str> {
        let DeviceChoice::Named { id, label } = self else {
            return None;
        };
        let devices: Vec<(&str, &str)> = devices.into_iter().collect();
        devices
            .iter()
            .find(|(held, _)| held == id)
            .or_else(|| {
                devices
                    .iter()
                    .find(|(_, held)| !held.is_empty() && held == label)
            })
            .map(|(held, _)| *held)
    }
}

impl Serialize for DeviceChoice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            DeviceChoice::Default => serializer.serialize_str("default"),
            DeviceChoice::Named { id, label } => {
                serde_json::json!({ "id": id, "label": label }).serialize(serializer)
            }
        }
    }
}

/// The longest start of `text` within `units` UTF-16 code units that ends between characters.
fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut counted = 0;
    for (at, character) in text.char_indices() {
        counted += character.len_utf16();
        if counted > units {
            return &text[..at];
        }
    }
    text
}

/// The tints a rail folder may take; `Accent` is the palette's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderColor {
    Accent,
    Sky,
    Violet,
    Rose,
    Amber,
    Slate,
}

impl FolderColor {
    /// Every tint, in the order the folder menu offers them.
    pub const ALL: [FolderColor; 6] = [
        FolderColor::Accent,
        FolderColor::Sky,
        FolderColor::Violet,
        FolderColor::Rose,
        FolderColor::Amber,
        FolderColor::Slate,
    ];
}

/// A folder of communities on the rail. `members` are rail keys, in the folder's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RailFolder {
    pub id: String,
    /// What the user called it; empty until they name it.
    pub name: String,
    pub color: FolderColor,
    /// Whether it is unfolded in the rail, which follows the account like the rest.
    pub open: bool,
    pub members: Vec<String>,
}

/// Reads the folders a client wrote: what a newer client added to a folder is ignored, a tint
/// this build does not know reads as the accent, and an entry that is not a folder is dropped.
fn folders(raw: &Value) -> Option<Vec<RailFolder>> {
    let entries = raw.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_object()?;
                let id = entry.get("id")?.as_str()?.to_owned();
                let members = strings(entry.get("members")?)?;
                Some(RailFolder {
                    id,
                    name: entry
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    color: entry
                        .get("color")
                        .and_then(|color| serde_json::from_value(color.clone()).ok())
                        .unwrap_or(FolderColor::Accent),
                    open: entry.get("open") == Some(&Value::Bool(true)),
                    members,
                })
            })
            .collect(),
    )
}

/// The user's folders of communities on the rail, written with [`RAIL_ORDER`] in one request.
pub const RAIL_FOLDERS: AccountPreference<Vec<RailFolder>> = Preference {
    key: Cow::Borrowed("rail.folders"),
    fallback: Vec::new,
    parse: folders,
    scope: PhantomData,
};

/// A pane's width as this install keeps it, with the pane's layout version: a width kept under
/// another version is set aside for the default, so an update that changes a pane enough to
/// need it resets that pane alone by raising its version.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PaneWidth {
    pub version: u32,
    pub width: f32,
}

fn pane_width(raw: &Value) -> Option<PaneWidth> {
    let kept = raw.as_object()?;
    let version = u32::try_from(kept.get("version")?.as_u64()?).ok()?;
    let width = kept.get("width")?.as_f64()?;
    width.is_finite().then_some(PaneWidth {
        version,
        width: width as f32,
    })
}

/// A pane whose width the reader sets by dragging its edge, as the TypeScript client's
/// `paneSizes.ts` sizes it, in pixels.
pub struct PaneSizing {
    pub preference: DevicePreference<Option<PaneWidth>>,
    pub version: u32,
    pub fallback: f32,
    /// The default width under a coarse pointer, whose larger targets may need more room.
    pub coarse_fallback: f32,
    pub min: f32,
    pub max: f32,
}

impl PaneSizing {
    /// `width` within the pane's bounds, in whole pixels.
    pub fn clamp(&self, width: f32) -> f32 {
        width.clamp(self.min, self.max).round()
    }

    /// The width kept for the pane, if one was kept under its version.
    pub fn kept(&self, preferences: &PreferenceStore) -> Option<f32> {
        preferences
            .device(&self.preference)
            .filter(|kept| kept.version == self.version)
            .map(|kept| self.clamp(kept.width))
    }

    /// What keeps `width` for the pane, clamped.
    pub fn keeping(&self, width: f32) -> Option<PaneWidth> {
        Some(PaneWidth {
            version: self.version,
            width: self.clamp(width),
        })
    }
}

/// The channel list, and the DM list in its place: as roomy as the call bar's row of buttons.
pub const CHANNEL_LIST: PaneSizing = PaneSizing {
    preference: Preference {
        key: Cow::Borrowed("layout.channelList.width"),
        fallback: || None,
        parse: |raw| pane_width(raw).map(Some),
        scope: PhantomData,
    },
    version: 1,
    fallback: 312.,
    coarse_fallback: 352.,
    min: 200.,
    max: 440.,
};

/// The Administration Dashboard's rail of tabs, sized as the channel list is.
pub const ADMIN_RAIL: PaneSizing = PaneSizing {
    preference: Preference {
        key: Cow::Borrowed("layout.adminRail.width"),
        fallback: || None,
        parse: |raw| pane_width(raw).map(Some),
        scope: PhantomData,
    },
    version: 1,
    fallback: 312.,
    coarse_fallback: 352.,
    min: 200.,
    max: 440.,
};

/// The member list, beside the channel on a large screen.
pub const MEMBER_LIST: PaneSizing = PaneSizing {
    preference: Preference {
        key: Cow::Borrowed("layout.memberList.width"),
        fallback: || None,
        parse: |raw| pane_width(raw).map(Some),
        scope: PhantomData,
    },
    version: 1,
    fallback: 224.,
    coarse_fallback: 224.,
    min: 180.,
    max: 400.,
};

/// A thread's panel, beside its channel.
pub const THREAD_PANEL: PaneSizing = PaneSizing {
    preference: Preference {
        key: Cow::Borrowed("layout.threadPanel.width"),
        fallback: || None,
        parse: |raw| pane_width(raw).map(Some),
        scope: PhantomData,
    },
    version: 1,
    fallback: 384.,
    coarse_fallback: 384.,
    min: 300.,
    max: 760.,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;
    use serde_json::json;

    fn values(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    const THEME: AccountPreference<String> = Preference {
        key: Cow::Borrowed("look.theme"),
        fallback: || "light".to_owned(),
        parse: |raw| {
            raw.as_str()
                .filter(|theme| ["light", "dark"].contains(theme))
                .map(str::to_owned)
        },
        scope: PhantomData,
    };

    const VOLUME: DevicePreference<f64> = Preference {
        key: Cow::Borrowed("voice.volume.bob"),
        fallback: || 1.,
        parse: |raw| raw.as_f64().filter(|volume| (0. ..=2.).contains(volume)),
        scope: PhantomData,
    };

    #[test]
    fn device_preferences_are_kept_in_the_installs_storage_across_stores() {
        let storage = Rc::new(MemoryStorage::default());
        let first = PreferenceStore::new(storage.clone());
        assert_eq!(first.device(&VOLUME), 1.);
        assert_eq!(
            first.set_device(&VOLUME, &1.75),
            Some("voice.volume.bob".to_owned())
        );
        assert_eq!(first.set_device(&VOLUME, &1.75), None, "nothing changed");
        assert_eq!(
            storage.get("aspen.preference.voice.volume.bob").as_deref(),
            Some("1.75")
        );
        let second = PreferenceStore::new(storage);
        assert_eq!(second.device(&VOLUME), 1.75);
    }

    #[test]
    fn what_does_not_parse_reads_as_the_fallback() {
        let storage = Rc::new(MemoryStorage::default());
        storage.set("aspen.preference.voice.volume.bob", "not json");
        assert_eq!(PreferenceStore::new(storage.clone()).device(&VOLUME), 1.);
        storage.set("aspen.preference.voice.volume.bob", "3");
        assert_eq!(PreferenceStore::new(storage).device(&VOLUME), 1.);
    }

    /// A storage that keeps nothing, as a browser refusing web storage: a value still holds for
    /// the run.
    struct Refusing;

    impl Storage for Refusing {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) {}
        fn remove(&self, _: &str) {}
    }

    #[test]
    fn a_device_value_holds_for_the_run_when_storage_keeps_nothing() {
        let store = PreferenceStore::new(Rc::new(Refusing));
        store.set_device(&VOLUME, &0.5);
        assert_eq!(store.device(&VOLUME), 0.5);
    }

    #[test]
    fn account_preferences_read_as_the_deployment_answered_and_are_forgotten_at_sign_out() {
        let mut store = PreferenceStore::new(Rc::new(MemoryStorage::default()));
        assert!(!store.account_loaded());
        assert_eq!(store.account(&THEME), "light");
        let written = "2026-12-14T10:00:00Z".parse().unwrap();
        let changed = store.replace_account(
            values(json!({ "look.theme": "dark", "look.other": "x" })),
            Some(written),
        );
        assert_eq!(changed, ["look.other", "look.theme"]);
        assert!(store.account_loaded());
        assert_eq!(store.account(&THEME), "dark");
        assert_eq!(store.updated_at(), Some(written));
        assert_eq!(store.clear_account(), ["look.other", "look.theme"]);
        assert_eq!(store.account(&THEME), "light");
        assert!(!store.account_loaded());
    }

    #[test]
    fn answering_with_what_is_held_changes_nothing() {
        let mut store = PreferenceStore::new(Rc::new(MemoryStorage::default()));
        let written = "2026-12-14T10:00:00Z".parse().unwrap();
        store.replace_account(values(json!({ "look.theme": "dark" })), Some(written));
        let again = store.replace_account(values(json!({ "look.theme": "dark" })), Some(written));
        assert!(again.is_empty());
        let removed = store.replace_account(Map::new(), Some(written));
        assert_eq!(removed, ["look.theme"]);
    }

    #[test]
    fn an_announcement_is_read_only_when_it_is_newer_than_what_is_held() {
        let mut store = PreferenceStore::new(Rc::new(MemoryStorage::default()));
        let earlier = "2026-12-14T10:00:00Z".parse().unwrap();
        let later = "2026-12-14T10:00:01Z".parse().unwrap();
        assert!(store.stale_at(earlier), "nothing read yet");
        store.replace_account(Map::new(), None);
        assert!(store.stale_at(earlier), "nothing written when read");
        store.replace_account(Map::new(), Some(later));
        assert!(!store.stale_at(earlier));
        assert!(!store.stale_at(later));
        assert!(store.stale_at("2026-12-14T10:00:02Z".parse().unwrap()));
    }

    #[test]
    fn several_account_values_are_one_patch() {
        let folder = RailFolder {
            id: "f".into(),
            name: String::new(),
            color: FolderColor::Accent,
            open: false,
            members: vec!["a".into(), "b".into()],
        };
        let patch = PreferenceStore::patch(&[
            AccountValue::new(&RAIL_ORDER, &vec!["folder:f".to_owned(), "c".to_owned()]),
            AccountValue::new(&RAIL_FOLDERS, &vec![folder.clone()]),
        ]);
        assert_eq!(
            Value::Object(patch.clone()),
            json!({
                "rail.order": ["folder:f", "c"],
                "rail.folders": [
                    { "id": "f", "name": "", "color": "accent", "open": false, "members": ["a", "b"] }
                ],
            })
        );
        let mut store = PreferenceStore::new(Rc::new(MemoryStorage::default()));
        store.replace_account(patch, None);
        assert_eq!(store.account(&RAIL_ORDER), ["folder:f", "c"]);
        assert_eq!(store.account(&RAIL_FOLDERS), [folder]);
    }

    #[test]
    fn rail_folders_read_what_they_know_of_each_folder_and_drop_what_is_not_one() {
        let read = (RAIL_FOLDERS.parse)(&json!([
            { "id": "f", "name": "Games", "color": "rose", "open": true, "members": ["a"], "pinned": true },
            { "id": "g", "color": "tartan", "members": ["b"] },
            { "id": "h", "members": "not a list" },
            "not a folder",
            null,
        ]));
        assert_eq!(
            read,
            Some(vec![
                RailFolder {
                    id: "f".into(),
                    name: "Games".into(),
                    color: FolderColor::Rose,
                    open: true,
                    members: vec!["a".into()],
                },
                RailFolder {
                    id: "g".into(),
                    name: String::new(),
                    color: FolderColor::Accent,
                    open: false,
                    members: vec!["b".into()],
                },
            ])
        );
        assert_eq!((RAIL_FOLDERS.parse)(&json!({ "not": "a list" })), None);
        assert_eq!((RAIL_ORDER.parse)(&json!(["a", 1])), None);
    }

    #[test]
    fn a_pane_width_kept_under_another_version_is_set_aside() {
        let storage = Rc::new(MemoryStorage::default());
        let store = PreferenceStore::new(storage.clone());
        assert_eq!(CHANNEL_LIST.kept(&store), None);
        store.set_device(&CHANNEL_LIST.preference, &CHANNEL_LIST.keeping(1000.));
        assert_eq!(
            storage
                .get("aspen.preference.layout.channelList.width")
                .as_deref(),
            Some(r#"{"version":1,"width":440.0}"#)
        );
        assert_eq!(CHANNEL_LIST.kept(&store), Some(440.));
        storage.set(
            "aspen.preference.layout.channelList.width",
            r#"{"version":0,"width":300}"#,
        );
        assert_eq!(
            CHANNEL_LIST.kept(&PreferenceStore::new(storage.clone())),
            None
        );
        storage.set(
            "aspen.preference.layout.channelList.width",
            r#"{"version":1,"width":250}"#,
        );
        assert_eq!(
            CHANNEL_LIST.kept(&PreferenceStore::new(storage)),
            Some(250.)
        );
    }

    #[test]
    fn message_text_sizes_and_spacings_read_only_the_steps_offered() {
        assert_eq!((MESSAGE_TEXT_SIZE.parse)(&json!(20)), Some(20));
        assert_eq!((MESSAGE_TEXT_SIZE.parse)(&json!(20.0)), Some(20));
        assert_eq!((MESSAGE_TEXT_SIZE.parse)(&json!(17)), None);
        assert_eq!((MESSAGE_TEXT_SIZE.parse)(&json!("20")), None);
        assert_eq!((MESSAGE_SPACING.parse)(&json!(1.4)), Some(1.4));
        assert_eq!((MESSAGE_SPACING.parse)(&json!(1.3)), None);
        assert_eq!((MOTION_SPEED.parse)(&json!(0)), Some(0.));
        assert_eq!((MOTION_SPEED.parse)(&json!(1.75)), Some(1.75));
        assert_eq!((MOTION_SPEED.parse)(&json!(2)), Some(2.));
        assert_eq!((MOTION_SPEED.parse)(&json!(2.25)), None);
        assert_eq!((MOTION_SPEED.parse)(&json!(-0.25)), None);
        assert_eq!((MOTION_SPEED.parse)(&json!("1")), None);
        assert_eq!(
            (LANGUAGE.parse)(&json!("xx-from-a-newer-client")).as_deref(),
            Some("xx-from-a-newer-client")
        );
        assert_eq!((LANGUAGE.parse)(&json!(3)), None);
    }

    /// Every preference this client defines is in the vectors both clients pass, as they
    /// hold it.
    #[test]
    fn the_preferences_are_those_of_the_vectors() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../spec/preference_vectors.json")).unwrap();
        assert_eq!(vectors["storagePrefix"], STORAGE_PREFIX);
        assert_eq!(vectors["folderColors"], json!(FolderColor::ALL));
        assert_eq!(vectors["messageTextSizes"], json!(MESSAGE_TEXT_SIZES));
        let spacings: Vec<f64> = vectors["messageSpacings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|spacing| spacing.as_f64().unwrap())
            .collect();
        assert_eq!(spacings, MESSAGE_SPACINGS);

        fn account<T: Serialize>(preference: &AccountPreference<T>) -> Value {
            json!({
                "key": preference.key,
                "scope": "account",
                "fallback": (preference.fallback)(),
            })
        }
        fn device<T: Serialize>(preference: &DevicePreference<T>) -> Value {
            json!({
                "key": preference.key,
                "scope": "device",
                "fallback": (preference.fallback)(),
            })
        }
        let defined = [
            ("ACTIVITY_TAB", device(&crate::activity::ACTIVITY_TAB)),
            ("ACTIVITY_HIDDEN", device(&crate::activity::ACTIVITY_HIDDEN)),
            ("RAIL_ORDER", account(&RAIL_ORDER)),
            ("RAIL_FOLDERS", account(&RAIL_FOLDERS)),
            ("EMOTICON_EMOJI", account(&EMOTICON_EMOJI)),
            ("NAME_COLORS", device(&NAME_COLORS)),
            ("TYPING_NOTICES", account(&TYPING_NOTICES)),
            ("DEVELOPER_MODE", account(&DEVELOPER_MODE)),
            ("ID_WIZARD", account(&ID_WIZARD)),
            ("LANGUAGE", account(&LANGUAGE)),
            ("MESSAGE_TEXT_SIZE", account(&MESSAGE_TEXT_SIZE)),
            ("MESSAGE_SPACING", account(&MESSAGE_SPACING)),
            ("MOTION_SPEED", account(&MOTION_SPEED)),
            ("DESKTOP_NOTIFICATIONS", device(&DESKTOP_NOTIFICATIONS)),
            ("NOTIFICATION_SOUNDS", device(&NOTIFICATION_SOUNDS)),
            ("OUTPUT_VOLUME", device(&OUTPUT_VOLUME)),
            ("INPUT_VOLUME", device(&INPUT_VOLUME)),
            ("AUDIO_INPUT", device(&AUDIO_INPUT)),
            ("VIDEO_INPUT", device(&VIDEO_INPUT)),
            ("AUDIO_OUTPUT", device(&AUDIO_OUTPUT)),
            ("NOTIFICATION_OUTPUT", device(&NOTIFICATION_OUTPUT)),
        ];
        let listed = vectors["preferences"].as_array().unwrap();
        assert_eq!(
            listed.len(),
            defined.len(),
            "every preference defined is listed"
        );
        for (name, definition) in defined {
            let listed = listed
                .iter()
                .find(|listed| listed["name"] == name)
                .unwrap_or_else(|| panic!("{name} is not in the vectors"));
            for field in ["key", "scope"] {
                assert_eq!(listed[field], definition[field], "{name}'s {field}");
            }
            // A number is the same whole or not (`1` and `1.0`), as JSON reads it.
            match (listed["fallback"].as_f64(), definition["fallback"].as_f64()) {
                (Some(listed), Some(defined)) => assert_eq!(listed, defined, "{name}'s fallback"),
                _ => assert_eq!(
                    listed["fallback"], definition["fallback"],
                    "{name}'s fallback"
                ),
            }
        }

        assert_eq!(vectors["maxUserVolume"].as_f64(), Some(MAX_USER_VOLUME));
        assert_eq!(vectors["maxMotionSpeed"].as_f64(), Some(MAX_MOTION_SPEED));
        let user = UserId(uuid::Uuid::from_u128(1));
        let per_user = [
            ("userVolume", device(&user_volume(user))),
            ("userMuted", device(&user_muted(user))),
            ("streamVolume", device(&stream_volume(user))),
            ("streamMuted", device(&stream_muted(user))),
        ];
        let listed = vectors["perUser"].as_array().unwrap();
        assert_eq!(
            listed.len(),
            per_user.len(),
            "every per-user preference is listed"
        );
        for (name, definition) in per_user {
            let listed = listed
                .iter()
                .find(|listed| listed["name"] == name)
                .unwrap_or_else(|| panic!("{name} is not in the vectors"));
            let key = listed["key"]
                .as_str()
                .unwrap()
                .replace("{user}", &user.0.to_string());
            assert_eq!(definition["key"], key, "{name}'s key");
            assert_eq!(listed["scope"], definition["scope"], "{name}'s scope");
            match (listed["fallback"].as_f64(), definition["fallback"].as_f64()) {
                (Some(listed), Some(defined)) => assert_eq!(listed, defined, "{name}'s fallback"),
                _ => assert_eq!(
                    listed["fallback"], definition["fallback"],
                    "{name}'s fallback"
                ),
            }
        }

        let panes = [
            ("CHANNEL_LIST", &CHANNEL_LIST),
            ("ADMIN_RAIL", &ADMIN_RAIL),
            ("MEMBER_LIST", &MEMBER_LIST),
            ("THREAD_PANEL", &THREAD_PANEL),
        ];
        let listed = vectors["panes"].as_array().unwrap();
        assert_eq!(listed.len(), panes.len(), "every pane sized is listed");
        for (name, sizing) in panes {
            let listed = listed
                .iter()
                .find(|listed| listed["name"] == name)
                .unwrap_or_else(|| panic!("{name} is not in the vectors"));
            assert_eq!(
                listed["key"],
                sizing.preference.key.as_ref(),
                "{name}'s key"
            );
            assert_eq!(listed["version"], sizing.version, "{name}'s version");
            // Widths are numbers in JSON, whole or not, so they are compared as numbers.
            let widths = [
                ("fallback", sizing.fallback),
                ("coarseFallback", sizing.coarse_fallback),
                ("min", sizing.min),
                ("max", sizing.max),
            ];
            for (field, width) in widths {
                assert_eq!(
                    listed[field].as_f64(),
                    Some(f64::from(width)),
                    "{name}'s {field}"
                );
            }
        }
    }

    #[test]
    fn device_choices_read_and_resolve_as_the_vectors_say() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../spec/preference_vectors.json")).unwrap();
        for case in vectors["deviceChoices"].as_array().unwrap() {
            let parsed = DeviceChoice::parse(&case["raw"]);
            assert_eq!(
                parsed.map(|parsed| json!(parsed)).unwrap_or(Value::Null),
                case["parsed"],
                "{}",
                case["raw"]
            );
        }
        for case in vectors["deviceResolution"].as_array().unwrap() {
            let choice = DeviceChoice::parse(&case["choice"]).expect("a choice");
            let devices: Vec<(&str, &str)> = case["devices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|device| {
                    (
                        device["id"].as_str().unwrap(),
                        device["label"].as_str().unwrap(),
                    )
                })
                .collect();
            assert_eq!(
                json!(choice.resolve(devices)),
                case["resolved"],
                "{}",
                case["choice"]
            );
        }
        for case in vectors["notificationChoices"].as_array().unwrap() {
            let parsed = NotificationChoice::parse(&case["raw"]);
            assert_eq!(
                parsed.map(|parsed| json!(parsed)).unwrap_or(Value::Null),
                case["parsed"],
                "{}",
                case["raw"]
            );
        }
    }
}
