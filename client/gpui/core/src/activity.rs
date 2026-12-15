//! What the activity feed decides apart from drawing it (`filter.ts`, `unread.ts`, `threads.ts`
//! in the TypeScript client): its tabs, what the reader leaves out of it and what each
//! deployment is asked for because of that, the Unread tab's entries, and a thread's replies
//! folded into one entry. `spec/activity_vectors.json` holds the two clients to the same answers.

use crate::notify_rules::ActivityView;
use crate::preferences::DevicePreference;
use crate::search::Listed;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashSet;
use std::marker::PhantomData;

/// How many messages one page of the feed holds (`ACTIVITY_PAGE`).
pub const ACTIVITY_PAGE: i32 = 25;

/// How many entries the Unread tab shows at a time (`UNREAD_PAGE`); each reads its channel's
/// latest page.
pub const UNREAD_PAGE: usize = 10;

/// How many of a thread's latest replies, or a channel's latest unread messages, an entry shows
/// (`ENTRY_MESSAGES_SHOWN`).
pub const ENTRY_MESSAGES_SHOWN: usize = 5;

/// A tab of the feed: what is unread everywhere, a channel or thread to an entry, or the
/// messages of one of the server's views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityTab {
    Unread,
    Mentions,
    Dms,
    Threads,
    All,
}

impl ActivityTab {
    /// The tabs in the order they stand.
    pub const ALL: [ActivityTab; 5] = [
        ActivityTab::Unread,
        ActivityTab::Mentions,
        ActivityTab::Dms,
        ActivityTab::Threads,
        ActivityTab::All,
    ];

    /// The server's view the tab lists; `None` for Unread, which lists places, its threads read
    /// from the `threads` view's unread replies.
    pub fn view(self) -> Option<ActivityView> {
        match self {
            ActivityTab::Unread => None,
            ActivityTab::Mentions => Some(ActivityView::Mentions),
            ActivityTab::Dms => Some(ActivityView::Dms),
            ActivityTab::Threads => Some(ActivityView::Threads),
            ActivityTab::All => Some(ActivityView::All),
        }
    }
}

/// The tab the feed opens on, as this device remembers (`ACTIVITY_TAB`); Unread until one is
/// chosen.
pub const ACTIVITY_TAB: DevicePreference<ActivityTab> = crate::preferences::Preference {
    key: Cow::Borrowed("activity.tab"),
    fallback: || ActivityTab::Unread,
    parse: |raw| serde_json::from_value(raw.clone()).ok(),
    scope: PhantomData,
};

/// What the feed leaves out, as this device remembers it (`ACTIVITY_HIDDEN`): whole
/// deployments, single communities, and a deployment's DMs, each by [`hidden_key`]. Everything
/// else shows, so a community joined later shows until it too is left out.
pub const ACTIVITY_HIDDEN: DevicePreference<Vec<String>> = crate::preferences::Preference {
    key: Cow::Borrowed("activity.hidden"),
    fallback: Vec::new,
    parse: |raw| match raw {
        Value::Array(keys) => keys
            .iter()
            .map(|key| key.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    },
    scope: PhantomData,
};

/// What may be left out of the feed: a deployment (`None` the home), or one of its communities
/// or its DMs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedPart<'a> {
    Deployment {
        domain: Option<&'a str>,
    },
    Community {
        domain: Option<&'a str>,
        community: CommunityId,
    },
    Dms {
        domain: Option<&'a str>,
    },
}

/// The key a part is remembered by in [`ACTIVITY_HIDDEN`].
pub fn hidden_key(part: FeedPart) -> String {
    match part {
        FeedPart::Deployment { domain } => format!("deployment:{}", domain.unwrap_or_default()),
        FeedPart::Community { domain, community } => {
            format!("community:{}:{}", domain.unwrap_or_default(), community.0)
        }
        FeedPart::Dms { domain } => format!("dms:{}", domain.unwrap_or_default()),
    }
}

/// A community no one belongs to, standing for "none of them" where a read must name at least
/// one community to leave every other out.
pub const NO_COMMUNITY: CommunityId = CommunityId(uuid::Uuid::nil());

/// What one deployment's feed is asked for: its DMs or not, and the communities it is narrowed
/// to (`None`, every one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFilter {
    pub dms: bool,
    pub communities: Option<Vec<CommunityId>>,
}

/// What to ask a deployment for, given what is `hidden` and the `communities` the reader
/// belongs to there; `None` when nothing of it shows. The `dms` view holds no community's
/// messages, so it names none and shows nothing where the DMs are hidden.
pub fn read_filter(
    hidden: &HashSet<String>,
    domain: Option<&str>,
    communities: &[CommunityId],
    view: Option<ActivityView>,
) -> Option<ReadFilter> {
    if hidden.contains(&hidden_key(FeedPart::Deployment { domain })) {
        return None;
    }
    let dms = !hidden.contains(&hidden_key(FeedPart::Dms { domain }));
    if view == Some(ActivityView::Dms) {
        return dms.then_some(ReadFilter {
            dms,
            communities: None,
        });
    }
    let shown: Vec<CommunityId> = communities
        .iter()
        .copied()
        .filter(|&community| {
            !hidden.contains(&hidden_key(FeedPart::Community { domain, community }))
        })
        .collect();
    if shown.len() == communities.len() {
        return Some(ReadFilter {
            dms,
            communities: None,
        });
    }
    if shown.is_empty() && !dms {
        return None;
    }
    Some(ReadFilter {
        dms,
        communities: Some(if shown.is_empty() {
            vec![NO_COMMUNITY]
        } else {
            shown
        }),
    })
}

/// Whether a message of `community` (`None` for a DM) on `domain` shows in the feed.
pub fn shows(
    hidden: &HashSet<String>,
    domain: Option<&str>,
    community: Option<CommunityId>,
) -> bool {
    let part = match community {
        Some(community) => FeedPart::Community { domain, community },
        None => FeedPart::Dms { domain },
    };
    !hidden.contains(&hidden_key(FeedPart::Deployment { domain }))
        && !hidden.contains(&hidden_key(part))
}

/// A channel or DM with something unread on one deployment (`key`), and its newest unread
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadPlace {
    pub key: String,
    pub channel: ChannelId,
    pub newest: MessageId,
}

/// An entry of the Unread tab: a channel or DM, or a thread the reader follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadEntry {
    pub key: String,
    pub channel: ChannelId,
    pub newest: MessageId,
    pub thread: bool,
}

/// One deployment's unread thread replies read so far (`key`), newest first, and whether it has
/// more to give.
#[derive(Debug, Clone, Copy)]
pub struct ThreadReplies<'a, T> {
    pub key: &'a str,
    pub replies: &'a [T],
    pub exhausted: bool,
}

/// What a listed message says of where it was said.
pub trait InChannel: Listed {
    fn channel(&self) -> ChannelId;
}

impl InChannel for aspen_wire::message_enum::Message {
    fn channel(&self) -> ChannelId {
        self.channel_id
    }
}

impl<T: InChannel> InChannel for &T {
    fn channel(&self) -> ChannelId {
        (*self).channel()
    }
}

/// The Unread tab's entries, newest first: every unread channel and DM (`channels`, which each
/// deployment's store holds whole), and each followed thread with unread replies in `threads`,
/// a thread standing once, where its newest reply does. A deployment with more replies to give
/// may still have threads newer than its oldest reply read, so nothing older than the oldest
/// reply of any such deployment is shown until it has given its next page.
pub fn unread_entries<T: InChannel>(
    channels: &[UnreadPlace],
    threads: &[ThreadReplies<T>],
) -> Vec<UnreadEntry> {
    let cutoff = threads
        .iter()
        .filter(|feed| !feed.exhausted)
        .filter_map(|feed| feed.replies.last().map(Listed::id))
        .max();
    let mut folded: IndexMap<(&str, ChannelId), UnreadEntry> = IndexMap::new();
    for feed in threads {
        for reply in feed.replies {
            let entry = folded
                .entry((feed.key, reply.channel()))
                .or_insert_with(|| UnreadEntry {
                    key: feed.key.to_owned(),
                    channel: reply.channel(),
                    newest: reply.id(),
                    thread: true,
                });
            entry.newest = entry.newest.max(reply.id());
        }
    }
    let mut entries: Vec<UnreadEntry> = channels
        .iter()
        .map(|place| UnreadEntry {
            key: place.key.clone(),
            channel: place.channel,
            newest: place.newest,
            thread: false,
        })
        .chain(folded.into_values())
        .filter(|entry| cutoff.is_none_or(|cutoff| entry.newest >= cutoff))
        .collect();
    // Newest first; entries of one moment keep the order they were made in, channels first.
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.newest));
    entries
}

/// The feed's messages (newest first, each with its deployment's key) with each thread's
/// replies folded into one entry: a thread stands once, where its newest reply in the feed
/// stands, and its older replies there are left out, since the entry shows the thread's latest
/// replies itself. `in_thread` says whether a deployment's channel is a thread; each entry says
/// whether it is a thread's.
pub fn fold_threads<'a, T: InChannel>(
    messages: &[(&'a str, &'a T)],
    in_thread: impl Fn(&str, ChannelId) -> bool,
) -> Vec<(&'a str, &'a T, bool)> {
    let mut folded = HashSet::new();
    messages
        .iter()
        .filter_map(|&(key, message)| {
            let thread = in_thread(key, message.channel());
            (!thread || folded.insert((key, message.channel()))).then_some((key, message, thread))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../spec/activity_vectors.json")).unwrap()
    }

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }

    fn hidden(value: &Value) -> HashSet<String> {
        read(value)
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Said {
        id: MessageId,
        channel_id: ChannelId,
        #[serde(default)]
        key: String,
    }

    impl Listed for Said {
        fn id(&self) -> MessageId {
            self.id
        }

        fn time_ms(&self) -> i64 {
            crate::search::position_time(self.id)
        }
    }

    impl InChannel for Said {
        fn channel(&self) -> ChannelId {
            self.channel_id
        }
    }

    #[test]
    fn the_tabs_are_the_vectors() {
        let tabs: Vec<ActivityTab> = read(&vectors()["tabs"]);
        assert_eq!(tabs, ActivityTab::ALL);
        assert_eq!((ACTIVITY_TAB.fallback)(), tabs[0]);
        assert_eq!((ACTIVITY_TAB.parse)(&json!("sideways")), None);
        assert_eq!((ACTIVITY_HIDDEN.parse)(&json!(["a", 1])), None);
        assert_eq!(
            (ACTIVITY_HIDDEN.parse)(&json!(["a"])),
            Some(vec!["a".to_owned()])
        );
    }

    #[test]
    fn keys_parts_as_the_vectors_do() {
        let vectors = vectors();
        assert_eq!(NO_COMMUNITY, read(&vectors["noCommunity"]));
        for case in vectors["hiddenKeys"].as_array().unwrap() {
            let part = &case["part"];
            let domain = part["domain"].as_str();
            let part = match part["kind"].as_str().unwrap() {
                "deployment" => FeedPart::Deployment { domain },
                "community" => FeedPart::Community {
                    domain,
                    community: read(&part["community"]),
                },
                "dms" => FeedPart::Dms { domain },
                other => panic!("no such part as {other}"),
            };
            assert_eq!(hidden_key(part), case["key"].as_str().unwrap());
        }
    }

    #[test]
    fn filters_reads_as_the_vectors_do() {
        let vectors = vectors();
        for case in vectors["readFilter"].as_array().unwrap() {
            let view: Option<ActivityView> = read(&case["view"]);
            let communities: Vec<CommunityId> = read(&case["communities"]);
            let filter = read_filter(
                &hidden(&case["hidden"]),
                case["domain"].as_str(),
                &communities,
                view,
            );
            let expected = match &case["expected"] {
                Value::Null => None,
                expected => Some(ReadFilter {
                    dms: expected["dms"].as_bool().unwrap(),
                    communities: read(&expected["communities"]),
                }),
            };
            assert_eq!(filter, expected, "{}", case["name"]);
        }
        for case in vectors["shows"].as_array().unwrap() {
            assert_eq!(
                shows(
                    &hidden(&case["hidden"]),
                    case["domain"].as_str(),
                    read(&case["community"])
                ),
                case["expected"].as_bool().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn lists_the_unread_as_the_vectors_do() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Place {
            key: String,
            channel_id: ChannelId,
            newest: MessageId,
        }
        #[derive(Deserialize)]
        struct Feed {
            key: String,
            exhausted: bool,
            messages: Vec<Said>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Expected {
            key: String,
            channel_id: ChannelId,
            newest: MessageId,
            thread: bool,
        }
        for case in vectors()["unreadEntries"].as_array().unwrap() {
            let channels: Vec<UnreadPlace> = read::<Vec<Place>>(&case["channels"])
                .into_iter()
                .map(|place| UnreadPlace {
                    key: place.key,
                    channel: place.channel_id,
                    newest: place.newest,
                })
                .collect();
            let feeds: Vec<Feed> = read(&case["threads"]);
            let threads: Vec<ThreadReplies<Said>> = feeds
                .iter()
                .map(|feed| ThreadReplies {
                    key: &feed.key,
                    replies: &feed.messages,
                    exhausted: feed.exhausted,
                })
                .collect();
            let expected: Vec<UnreadEntry> = read::<Vec<Expected>>(&case["expected"])
                .into_iter()
                .map(|entry| UnreadEntry {
                    key: entry.key,
                    channel: entry.channel_id,
                    newest: entry.newest,
                    thread: entry.thread,
                })
                .collect();
            assert_eq!(
                unread_entries(&channels, &threads),
                expected,
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn folds_threads_as_the_vectors_do() {
        for case in vectors()["foldThreads"].as_array().unwrap() {
            let threads: HashSet<String> = read(&case["threads"]);
            let messages: Vec<Said> = read(&case["messages"]);
            let listed: Vec<(&str, &Said)> = messages
                .iter()
                .map(|message| (message.key.as_str(), message))
                .collect();
            let folded: Vec<Value> = fold_threads(&listed, |key, channel| {
                threads.contains(&format!("{key}/{}", channel.0))
            })
            .into_iter()
            .map(|(key, message, thread)| json!({ "key": key, "id": message.id, "thread": thread }))
            .collect();
            assert_eq!(Value::Array(folded), case["expected"], "{}", case["name"]);
        }
    }
}
