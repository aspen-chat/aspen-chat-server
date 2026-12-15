//! Putting several deployments' pages of messages in one list, newest first, as message search
//! and the activity feed do (`merge.ts`, `rounds.ts` in the TypeScript client);
//! `spec/search_vectors.json` holds the two clients to the same answers.

use aspen_wire::MessageId;
use aspen_wire::message_enum::Message;

/// How many messages one request of a search asks for (`SEARCH_PAGE`).
pub const SEARCH_PAGE: i32 = 25;

/// Something listed by when it was said, which a merged list orders.
pub trait Listed {
    fn id(&self) -> MessageId;
    /// When it was said, in milliseconds since the epoch.
    fn time_ms(&self) -> i64;
}

impl<T: Listed> Listed for &T {
    fn id(&self) -> MessageId {
        (*self).id()
    }

    fn time_ms(&self) -> i64 {
        (*self).time_ms()
    }
}

impl Listed for Message {
    fn id(&self) -> MessageId {
        self.id
    }

    fn time_ms(&self) -> i64 {
        self.timestamp.timestamp_millis()
    }
}

/// One deployment's messages so far (`key`, its domain or empty for the home), newest first.
#[derive(Debug, Clone)]
pub struct SourceResults<'a, T> {
    pub key: &'a str,
    pub messages: &'a [T],
    /// Whether it has nothing older to give.
    pub exhausted: bool,
    /// The moment it has read back to, in milliseconds, when that is further than its oldest
    /// message (a search's round may read past the last message it found); `None` when it is
    /// that message.
    pub read_to: Option<i64>,
}

/// Several deployments' messages in one list, newest first by when they were said and then by
/// id, as far as they can be shown in order: a deployment with more to give may still have
/// messages newer than another's oldest, so nothing older than where any such deployment has
/// read to is shown until it has given its next page. One that has more to give and has read
/// nothing holds back everything.
pub fn merge<'a, T: Listed>(sources: &[SourceResults<'a, T>]) -> Vec<(&'a str, &'a T)> {
    let cutoff = sources
        .iter()
        .filter(|source| !source.exhausted)
        .map(|source| {
            source
                .read_to
                .or_else(|| source.messages.last().map(Listed::time_ms))
                .unwrap_or(i64::MAX)
        })
        .max()
        .unwrap_or(i64::MIN);
    let mut merged: Vec<(&'a str, &'a T)> = sources
        .iter()
        .flat_map(|source| {
            source
                .messages
                .iter()
                .map(move |message| (source.key, message))
        })
        .filter(|(_, message)| message.time_ms() >= cutoff)
        .collect();
    merged.sort_by(|(_, a), (_, b)| {
        b.time_ms()
            .cmp(&a.time_ms())
            .then_with(|| b.id().cmp(&a.id()))
    });
    merged
}

/// The moment a position in history names: the time a UUIDv7 holds, in milliseconds.
pub fn position_time(position: MessageId) -> i64 {
    // The first 48 bits of a UUIDv7 are its milliseconds; they always fit.
    i64::try_from(position.0.as_u128() >> 80).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::Value;

    #[derive(Debug, Deserialize)]
    struct Said {
        id: MessageId,
        timestamp: chrono::DateTime<chrono::Utc>,
    }

    impl Listed for Said {
        fn id(&self) -> MessageId {
            self.id
        }

        fn time_ms(&self) -> i64 {
            self.timestamp.timestamp_millis()
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Source {
        key: String,
        exhausted: bool,
        read_to: Option<i64>,
        messages: Vec<Said>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Placed {
        key: String,
        id: MessageId,
    }

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../spec/search_vectors.json")).unwrap()
    }

    #[test]
    fn merges_as_the_vectors_do() {
        let vectors = vectors();
        for case in vectors["merge"].as_array().unwrap() {
            let sources: Vec<Source> = serde_json::from_value(case["sources"].clone()).unwrap();
            let expected: Vec<Placed> = serde_json::from_value(case["expected"].clone()).unwrap();
            let results: Vec<SourceResults<Said>> = sources
                .iter()
                .map(|source| SourceResults {
                    key: &source.key,
                    messages: &source.messages,
                    exhausted: source.exhausted,
                    read_to: source.read_to,
                })
                .collect();
            let merged: Vec<Placed> = merge(&results)
                .into_iter()
                .map(|(key, message)| Placed {
                    key: key.to_owned(),
                    id: message.id,
                })
                .collect();
            assert_eq!(merged, expected, "{}", case["name"]);
        }
    }

    #[test]
    fn reads_positions_as_the_vectors_do() {
        let vectors = vectors();
        for case in vectors["positionTime"].as_array().unwrap() {
            let position: MessageId = serde_json::from_value(case["position"].clone()).unwrap();
            assert_eq!(
                position_time(position),
                case["ms"].as_i64().unwrap(),
                "{position}"
            );
        }
    }
}
