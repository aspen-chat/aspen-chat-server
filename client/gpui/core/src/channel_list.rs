//! What the channel list and the community rail decide about what they draw: a channel's
//! mark, its group, where a community opens, how an unread or muted row is marked and named,
//! and what each place on the rail says of itself. The TypeScript client decides these in
//! `ChannelSidebar.tsx`, `CommunityRail.tsx`, `channelGlyphKind.ts`, `landing.ts`, and
//! `muteEnd.ts`; `spec/landing_vectors.json` holds the two to the same landing channel.

use crate::dms::dm_title_of;
use crate::i18n::{self, LocalTime, tr};
use crate::notify_rules::UnreadPlace;
use crate::preferences::RailFolder;
use crate::reorder::Step;
use crate::store::{MuteInForce, RecordStore};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::{Category, Channel, Community};
use aspen_wire::{CategoryId, ChannelId};
use std::collections::{HashMap, HashSet};

/// The mark a channel list draws beside a channel's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphKind {
    Text,
    Voice,
    Plugin,
    /// For the types no community's list holds.
    Other,
}

/// Which mark a channel of type `ty` takes in a list of a community's channels.
pub fn glyph_kind(ty: ChannelType) -> GlyphKind {
    match ty {
        ChannelType::Text => GlyphKind::Text,
        ChannelType::Voice => GlyphKind::Voice,
        ChannelType::Plugin => GlyphKind::Plugin,
        ChannelType::Thread
        | ChannelType::Dm
        | ChannelType::GroupDm
        | ChannelType::Unrecognized => GlyphKind::Other,
    }
}

/// A community's channels, split into those under each category and the top-level rest, each
/// in the order it was given.
#[derive(Debug)]
pub struct ChannelGroups<'a> {
    pub top_level: Vec<&'a Channel>,
    /// Every category given, in its order, with its channels; a category may have none.
    pub categories: Vec<(&'a Category, Vec<&'a Channel>)>,
}

/// Splits `channels` by their categories, as the TypeScript client's `groupChannels` does. A
/// channel naming a category that is not among `categories` (one deleted, its channels not yet
/// moved) lists at the top level, so it is never lost from the list.
pub fn group_channels<'a>(
    channels: &[&'a Channel],
    categories: &[&'a Category],
) -> ChannelGroups<'a> {
    let at: HashMap<_, usize> = categories
        .iter()
        .enumerate()
        .map(|(index, category)| (category.id, index))
        .collect();
    let mut groups: Vec<(&Category, Vec<&Channel>)> = categories
        .iter()
        .map(|category| (*category, Vec::new()))
        .collect();
    let mut top_level = Vec::new();
    for channel in channels {
        match channel.parent_category.and_then(|id| at.get(&id)) {
            Some(&index) => groups[index].1.push(channel),
            None => top_level.push(*channel),
        }
    }
    ChannelGroups {
        top_level,
        categories: groups,
    }
}

/// The channel a community opens at: its default channel when the reader holds it, which is
/// where new members' join messages are posted, and otherwise its first text channel. `None`
/// for `community` before its record is known.
pub fn landing_channel<'a>(
    community: Option<&Community>,
    channels: &[&'a Channel],
) -> Option<&'a Channel> {
    let preferred = community.and_then(|community| community.default_channel);
    preferred
        .and_then(|id| channels.iter().find(|channel| channel.id == id))
        .or_else(|| {
            channels
                .iter()
                .find(|channel| channel.ty == ChannelType::Text)
        })
        .copied()
}

/// The channels a category shows: all of them while it is open, and while it is folded the
/// current channel and those `shown_when_folded` keeps in view
/// ([`RecordStore::shown_when_collapsed`]).
pub fn visible_channels<'a>(
    channels: &[&'a Channel],
    folded: bool,
    current: Option<ChannelId>,
    shown_when_folded: impl Fn(ChannelId) -> bool,
) -> Vec<&'a Channel> {
    channels
        .iter()
        .filter(|channel| !folded || Some(channel.id) == current || shown_when_folded(channel.id))
        .copied()
        .collect()
}

/// One group of a community's channels as a move rearranges it: what `Sync::arrange_channels`
/// takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arranged {
    pub ordered: Vec<ChannelId>,
    /// The group's category, `None` for the top level.
    pub parent_category: Option<CategoryId>,
}

/// Where moving `channel` one place up or down from the keyboard puts it, among `groups`: each
/// group's category (`None` for the top level) and every channel of it in order, those a folded
/// category keeps out of view among them, as positions are worked out among all of them. It
/// trades places with its neighbour in its group, and from a group's first or last place it
/// steps into the group before, as its last channel, or the group after, as its first. `None`
/// at either end of the list, or for a channel no group holds.
pub fn step_channel(
    groups: &[(Option<CategoryId>, Vec<ChannelId>)],
    channel: ChannelId,
    step: Step,
) -> Option<Arranged> {
    let (group, index) = groups
        .iter()
        .enumerate()
        .find_map(|(group, (_, channels))| {
            let index = channels.iter().position(|held| *held == channel)?;
            Some((group, index))
        })?;
    let (category, channels) = &groups[group];
    let within = match step {
        Step::Up => index.checked_sub(1),
        Step::Down => Some(index + 1).filter(|to| *to < channels.len()),
    };
    if let Some(to) = within {
        let mut ordered = channels.clone();
        ordered.swap(index, to);
        return Some(Arranged {
            ordered,
            parent_category: *category,
        });
    }
    let (category, channels) = match step {
        Step::Up => &groups[group.checked_sub(1)?],
        Step::Down => groups.get(group + 1)?,
    };
    let mut ordered = channels.clone();
    match step {
        Step::Up => ordered.push(channel),
        Step::Down => ordered.insert(0, channel),
    }
    Some(Arranged {
        ordered,
        parent_category: *category,
    })
}

/// How a channel's row in the list is drawn and named.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRow {
    /// Marked as holding something the reader has not read: never while it is muted, nor
    /// while it is the channel open, whose unread is being read.
    pub marked: bool,
    /// Drawn in the faint ink, as a muted channel is unless it is the one open.
    pub dimmed: bool,
    pub mute: Option<MuteInForce>,
    /// Unread messages that tag the reader, counted on a muted channel as on any other.
    pub tags: i32,
    /// What assistive technology reads for the row: the name, said unread or muted, then the
    /// tags when there are any.
    pub accessible_name: String,
}

/// The row of `channel` as the store holds it now; `current` when it is the channel open, and
/// `hidden` when the reader's do not disturb is on, which shows nothing unread and no tags (the
/// TypeScript client's `useUnread` and `useMentions`, which ask it of the home deployment's
/// store for every deployment's channels).
pub fn channel_row(
    store: &RecordStore,
    channel: &Channel,
    current: bool,
    hidden: bool,
) -> ChannelRow {
    named_row(store, channel.id, &channel.name, current, hidden)
}

/// The row of a DM or group DM, called by its people ([`dm_title_of`]), as [`channel_row`].
pub fn dm_row(store: &RecordStore, channel: &Channel, current: bool, hidden: bool) -> ChannelRow {
    named_row(
        store,
        channel.id,
        &dm_title_of(store, channel),
        current,
        hidden,
    )
}

/// The row of the channel `id`, called `name`.
fn named_row(
    store: &RecordStore,
    id: ChannelId,
    name: &str,
    current: bool,
    hidden: bool,
) -> ChannelRow {
    let unread = !hidden && store.unread(id);
    let mute = store.mute(id);
    let tags = if hidden { 0 } else { store.mentions(id) };
    let muted = mute.is_some();
    let state_name = if muted {
        tr::muted_label(name)
    } else if unread {
        tr::unread_label(name)
    } else {
        name.to_owned()
    };
    ChannelRow {
        marked: unread && !muted && !current,
        dimmed: muted && !current,
        mute,
        tags,
        accessible_name: with_tags(state_name, i64::from(tags)),
    }
}

/// `name` followed by the count of unread tags, when there are any.
fn with_tags(name: String, tags: i64) -> String {
    if tags > 0 {
        tr::with_mentions(name, tr::mentions(tags))
    } else {
        name
    }
}

/// The largest count a badge writes; above it, it writes `99+`.
pub const BADGE_MAX: i64 = 99;

/// The count a badge of unread tags writes, as the TypeScript client's `MentionBadge` does.
pub fn badge_text(count: i64) -> String {
    if count > BADGE_MAX {
        format!("{BADGE_MAX}+")
    } else {
        count.to_string()
    }
}

/// Until when a mute lasts, as the muted bell's tooltip and accessible name say it, and that the
/// mute is its category's when it is. `local` reads a moment, in milliseconds since the epoch,
/// on the reader's clock.
pub fn mute_text(mute: &MuteInForce, local: impl Fn(i64) -> LocalTime) -> String {
    let end = match mute.until {
        None => tr::mute::muted_for_good(),
        Some(until) => tr::mute::muted_until(i18n::month_day_time(local(until.timestamp_millis()))),
    };
    match mute.category {
        None => end,
        Some(_) => tr::mute::by_category(end),
    }
}

/// What a place on the rail shows of what is unread in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlaceMarks {
    pub unread: bool,
    /// Unread messages that tag the reader.
    pub tags: i64,
}

/// The marks of every place on one deployment's rail, read from its store at once. Do not
/// disturb hides every mark.
pub struct RailMarks {
    unread: HashSet<UnreadPlace>,
    hidden: bool,
}

impl RailMarks {
    /// `hidden` when the reader's do not disturb is on, which the TypeScript client asks of the
    /// home deployment's store for every deployment's places.
    pub fn read(store: &RecordStore, hidden: bool) -> RailMarks {
        RailMarks {
            unread: store.unread_places().into_iter().collect(),
            hidden,
        }
    }

    pub fn of(&self, store: &RecordStore, place: UnreadPlace) -> PlaceMarks {
        if self.hidden {
            return PlaceMarks::default();
        }
        PlaceMarks {
            unread: self.unread.contains(&place),
            tags: store.place_mentions(place),
        }
    }
}

/// What a folder on the rail shows: closed, it speaks for its communities, unread when any is
/// and with all their tags; open, its communities speak for themselves and it shows nothing.
pub fn folder_marks(open: bool, members: &[PlaceMarks]) -> PlaceMarks {
    if open {
        return PlaceMarks::default();
    }
    PlaceMarks {
        unread: members.iter().any(|marks| marks.unread),
        tags: members.iter().map(|marks| marks.tags).sum(),
    }
}

/// What assistive technology reads for a place on the rail: its name, said unread when it is,
/// then its tags when there are any.
pub fn place_label(name: &str, marks: PlaceMarks) -> String {
    let name = if marks.unread {
        tr::unread_label(name)
    } else {
        name.to_owned()
    };
    with_tags(name, marks.tags)
}

/// A folder's name as typed, without the space around it, as JavaScript's `trim`, which the
/// TypeScript client calls on it, takes off.
pub fn trimmed_folder_name(typed: &str) -> &str {
    typed.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// A folder's name as the rail shows it: the one it was given, or `Folder` while that is blank.
pub fn folder_name(folder: &RailFolder) -> String {
    if trimmed_folder_name(&folder.name).is_empty() {
        tr::folders::untitled()
    } else {
        folder.name.clone()
    }
}

/// What assistive technology reads for a folder on the rail: its name, whether it is open, and
/// how many communities it holds, said unread and with its tags as [`place_label`] says them.
pub fn folder_label(folder: &RailFolder, members: usize, marks: PlaceMarks) -> String {
    let name = folder_name(folder);
    let label = if folder.open {
        tr::folders::label_open(name, members)
    } else {
        tr::folders::label(name, members)
    };
    place_label(&label, marks)
}

#[cfg(test)]
mod tests;
