//! A person's profile: the caller's own, as their editor holds it and writes it back as a merge
//! patch (`profile.ts`), and what someone else's card offers the caller (`ProfileCard.tsx`).

use aspen_wire::IconId;
use aspen_wire::message_enum::User;
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::user::CustomStatus;

/// A status as one line: the emoji, when there is one, then the text.
pub fn status_line(status: &CustomStatus) -> String {
    match &status.emoji {
        None => status.text.clone(),
        Some(emoji) => format!("{emoji} {}", status.text),
    }
}

/// The fields the profile editor changes, as it holds them: blank means not set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileForm {
    pub icon: Option<IconId>,
    pub display_name: String,
    pub pronouns: String,
    pub bio: String,
    pub status_text: String,
    pub status_emoji: Option<String>,
}

impl ProfileForm {
    /// What the editor first holds for `user`.
    pub fn of(user: &User) -> ProfileForm {
        ProfileForm {
            icon: user.icon,
            display_name: user.display_name.clone().unwrap_or_default(),
            pronouns: user.pronouns.clone().unwrap_or_default(),
            bio: user.bio.clone().unwrap_or_default(),
            status_text: user
                .status
                .as_ref()
                .map(|status| status.text.clone())
                .unwrap_or_default(),
            status_emoji: user.status.as_ref().and_then(|status| status.emoji.clone()),
        }
    }

    /// The merge patch that takes `user` to what the form holds: every field it changed, `None`
    /// within clearing one. Text of only white space is blank and clears its field; a status
    /// emoji without text is dropped, since a status is its text.
    pub fn patch(&self, user: &User) -> UserUpdateRequest {
        let changed = |now: Option<String>, held: &Option<String>| {
            (now.as_ref() != held.as_ref()).then_some(now)
        };
        let status = blank_to_none(&self.status_text).map(|text| CustomStatus {
            text,
            emoji: self.status_emoji.clone(),
        });
        UserUpdateRequest {
            icon: (self.icon != user.icon).then_some(self.icon),
            display_name: changed(blank_to_none(&self.display_name), &user.display_name),
            pronouns: changed(blank_to_none(&self.pronouns), &user.pronouns),
            bio: changed(blank_to_none(&self.bio), &user.bio),
            status: (status != user.status).then_some(status),
        }
    }
}

/// Whether a patch changes nothing, which the editor then does not send.
pub fn patch_is_empty(patch: &UserUpdateRequest) -> bool {
    let UserUpdateRequest {
        icon,
        display_name,
        pronouns,
        bio,
        status,
    } = patch;
    icon.is_none()
        && display_name.is_none()
        && pronouns.is_none()
        && bio.is_none()
        && status.is_none()
}

/// `text` folded as a search at base strength compares it (`useFilter({ sensitivity: "base" })`):
/// decomposed, its combining marks dropped, and lower-cased, so `e` finds `É` and `é`.
pub fn folded(text: &str) -> String {
    let marks = icu_normalizer::properties::CanonicalCombiningClassMap::new();
    icu_normalizer::DecomposingNormalizerBorrowed::new_nfd()
        .normalize_iter(text.chars())
        .filter(|c| marks.get32_u8(u32::from(*c)) == 0)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `user`'s name or handle holds `query`, both [`folded`]; the list of blocked users
/// is searched so.
pub fn finds(user: &User, query: &str) -> bool {
    let query = folded(query.trim());
    folded(crate::identity::shown_name(user)).contains(&query)
        || folded(&crate::identity::handle_of(user)).contains(&query)
}

fn blank_to_none(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// What a card offers the caller to do to the person it shows, as `ProfileCard.tsx` decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CardReach {
    /// Message: opens their one-to-one DM.
    pub message: bool,
    /// Call: opens that DM and joins its call.
    pub call: bool,
    /// Block or Unblock, and Report profile.
    pub block_and_report: bool,
}

/// Who a card shows, relative to the caller and where it was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardFacts {
    /// Whether it is the caller's own card.
    pub mine: bool,
    /// Whether the person is the deployment's system account, which sends notices and is not
    /// messaged, called, blocked, or reported.
    pub system: bool,
    pub bot: bool,
    /// Whether the caller blocked them, here or on another deployment they use
    /// (`RecordStore::silenced`).
    pub blocked: bool,
    /// Whether the caller holds Message any user across the deployment, which reaches anyone.
    pub messages_anyone: bool,
    /// Whether the card was opened inside the caller's one-to-one DM with them, where messaging
    /// them is where the caller already is.
    pub in_their_dm: bool,
}

impl CardReach {
    pub fn of(facts: CardFacts) -> CardReach {
        if facts.mine || facts.system {
            return CardReach::default();
        }
        // The row holding Message and Call shows only when one of them is offered.
        let row = (!facts.blocked || facts.messages_anyone) && (!facts.in_their_dm || !facts.bot);
        CardReach {
            message: row && !facts.in_their_dm,
            call: row && !facts.bot && !facts.blocked,
            block_and_report: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::record;
    use serde_json::json;

    #[test]
    fn a_search_finds_a_name_whatever_its_case_and_accents() {
        let user: User = record(
            "user",
            json!({ "name": "renee", "displayName": "Renée Ödegaard" }),
        );
        assert!(finds(&user, "renee"));
        assert!(finds(&user, "ODEGAARD"));
        assert!(finds(&user, "  rénée "));
        assert!(finds(&user, "@renee"));
        assert!(!finds(&user, "renata"));
        assert_eq!(folded("Straße É"), "straße e");
    }

    fn kate() -> User {
        record(
            "user",
            json!({
                "name": "kate1024",
                "displayName": "Kate",
                "pronouns": "she/her",
                "status": { "text": "shipping", "emoji": "🚀" },
            }),
        )
    }

    #[test]
    fn a_status_reads_as_its_emoji_then_its_text() {
        let away = |emoji: Option<&str>| CustomStatus {
            text: "away".into(),
            emoji: emoji.map(str::to_owned),
        };
        assert_eq!(status_line(&away(None)), "away");
        assert_eq!(status_line(&away(Some("🌴"))), "🌴 away");
    }

    /// `profile.test.ts`'s cases, which the TypeScript client's patch passes.
    #[test]
    fn a_patch_holds_only_what_changed_and_clears_blanks() {
        let user = kate();
        let form = ProfileForm::of(&user);
        assert!(patch_is_empty(&form.patch(&user)));

        let patch = ProfileForm {
            pronouns: "  ".into(),
            bio: " new bio ".into(),
            ..form.clone()
        }
        .patch(&user);
        assert_eq!(patch.pronouns, Some(None));
        assert_eq!(patch.bio, Some(Some("new bio".into())));
        assert_eq!(patch.display_name, None);
        assert_eq!(patch.status, None);

        let patch = ProfileForm {
            status_emoji: None,
            ..form.clone()
        }
        .patch(&user);
        assert_eq!(
            patch.status,
            Some(Some(CustomStatus {
                text: "shipping".into(),
                emoji: None
            }))
        );

        let cleared = ProfileForm {
            status_text: String::new(),
            ..form.clone()
        }
        .patch(&user);
        assert_eq!(cleared.status, Some(None));

        let icon = IconId(uuid::Uuid::from_u128(7));
        let given = ProfileForm {
            icon: Some(icon),
            ..form.clone()
        }
        .patch(&user);
        assert_eq!(given.icon, Some(Some(icon)));
        let mut with_icon = user.clone();
        with_icon.icon = Some(icon);
        assert_eq!(form.patch(&with_icon).icon, Some(None));

        let plain: User = record("user", json!({ "name": "bob" }));
        let emoji_alone = ProfileForm {
            status_emoji: Some("🍕".into()),
            ..ProfileForm::of(&plain)
        };
        assert!(patch_is_empty(&emoji_alone.patch(&plain)));
    }

    fn facts() -> CardFacts {
        CardFacts {
            mine: false,
            system: false,
            bot: false,
            blocked: false,
            messages_anyone: false,
            in_their_dm: false,
        }
    }

    #[test]
    fn someone_elses_card_offers_messaging_calling_blocking_and_reporting() {
        assert_eq!(
            CardReach::of(facts()),
            CardReach {
                message: true,
                call: true,
                block_and_report: true
            }
        );
    }

    #[test]
    fn the_callers_own_card_and_the_system_accounts_offer_none_of_it() {
        let none = CardReach::default();
        assert_eq!(
            CardReach::of(CardFacts {
                mine: true,
                ..facts()
            }),
            none
        );
        assert_eq!(
            CardReach::of(CardFacts {
                system: true,
                ..facts()
            }),
            none
        );
    }

    #[test]
    fn a_block_takes_messaging_and_calling_unless_the_caller_messages_anyone() {
        let blocked = CardFacts {
            blocked: true,
            ..facts()
        };
        assert_eq!(
            CardReach::of(blocked),
            CardReach {
                message: false,
                call: false,
                block_and_report: true
            }
        );
        assert_eq!(
            CardReach::of(CardFacts {
                messages_anyone: true,
                ..blocked
            }),
            CardReach {
                message: true,
                call: false,
                block_and_report: true
            }
        );
    }

    #[test]
    fn inside_their_dm_there_is_no_message_and_a_bot_is_never_called() {
        let in_dm = CardFacts {
            in_their_dm: true,
            ..facts()
        };
        assert_eq!(
            CardReach::of(in_dm),
            CardReach {
                message: false,
                call: true,
                block_and_report: true
            }
        );
        let bot = CardFacts {
            bot: true,
            ..facts()
        };
        assert_eq!(
            CardReach::of(bot),
            CardReach {
                message: true,
                call: false,
                block_and_report: true
            }
        );
        assert_eq!(
            CardReach::of(CardFacts { bot: true, ..in_dm }),
            CardReach {
                message: false,
                call: false,
                block_and_report: true
            }
        );
    }
}
