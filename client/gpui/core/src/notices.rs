//! What the notices the deployment writes into a conversation say (`CallNotice.tsx`,
//! `CommunityGrewNotice.tsx` and `growth.ts`): each is a message with no content of its own,
//! worded here in the reader's language from what the message carries.

use crate::i18n::{self, tr};
use aspen_wire::message::CommunityGrowth;

/// The record a DM's call leaves when it ends: who started it, `name`, and how long it lasted.
/// A record that does not say how long (one a deployment wrote without it) lasted no time.
pub fn call_record(name: &str, seconds: Option<i32>) -> String {
    let seconds = seconds.map_or(0, |seconds| u64::try_from(seconds).unwrap_or(0));
    tr::voice::call_record(name, i18n::call_length(seconds))
}

/// What changed when a community, called `community`, became large: how many members it has,
/// that channels without a setting of their own now notify of tags alone, and, when it
/// happened, that its everyone role lost Mention everyone. A message that does not say what
/// changed counts no members and says nothing of Mention everyone.
pub fn growth_text(growth: Option<&CommunityGrowth>, community: &str) -> String {
    let mut parts = vec![
        tr::community_grew::members(community, growth.map_or(0, |growth| growth.members)),
        tr::community_grew::notifications(),
    ];
    if growth.is_some_and(|growth| growth.mention_everyone_taken) {
        parts.push(tr::community_grew::mention_everyone());
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_says_who_started_it_and_how_long_it_lasted() {
        assert_eq!(
            call_record("Ada", Some(125)),
            tr::voice::call_record("Ada", i18n::call_length(125))
        );
        assert!(call_record("Ada", Some(125)).contains("2 minutes and 5 seconds"));
        assert!(call_record("Ada", Some(3600 + 59)).contains("1 hour"));
        assert!(!call_record("Ada", Some(3600 + 59)).contains("second"));
        // No length, or one below none, is no time at all.
        assert!(call_record("Ada", None).contains("0 seconds"));
        assert!(call_record("Ada", Some(-4)).contains("0 seconds"));
    }

    #[test]
    fn a_community_that_grew_says_what_changed() {
        let taken = CommunityGrowth {
            members: 200,
            mention_everyone_taken: true,
        };
        let kept = CommunityGrowth {
            members: 1201,
            mention_everyone_taken: false,
        };
        assert_eq!(
            growth_text(Some(&taken), "Ferns"),
            [
                tr::community_grew::members("Ferns", 200),
                tr::community_grew::notifications(),
                tr::community_grew::mention_everyone(),
            ]
            .join(" ")
        );
        assert_eq!(
            growth_text(Some(&kept), "Ferns"),
            [
                tr::community_grew::members("Ferns", 1201),
                tr::community_grew::notifications(),
            ]
            .join(" ")
        );
        assert!(growth_text(Some(&kept), "Ferns").contains("1,201 members"));
        assert_eq!(
            growth_text(None, "Ferns"),
            [
                tr::community_grew::members("Ferns", 0),
                tr::community_grew::notifications(),
            ]
            .join(" ")
        );
    }
}
