//! Tagging people in messages. A message's text tags a member as `<@user-id>`, a role as
//! `<@&role-id>`, and everyone who can see the channel as `@everyone`, wherever it renders as
//! text and not code (`app::markdown`). Each kind
//! takes a channel permission (Mention members, Mention roles, Mention everyone); a tag its
//! author may not make, or that names no member or role here, is left as plain text and counts
//! for no one. What does count is kept on the message as its record carries it
//! ([`Mentions`]), and once per tag in `mention`, from which each reader's unread tags in a
//! channel are counted (`app::read_state`). Editing a message's text tags afresh, with its
//! author's permissions as they are then.

use crate::context::GlobalServerContext;
use crate::events::{ChannelHome, channel_home, dm_recipients};
use crate::permissions::{ChannelAccess, Permissions};
use crate::{ChannelId, MessageId, RoleId, UserId};
use aspen_schema::{community_role, community_user, mention};
pub use aspen_wire::mention::Mentions;
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::ops::Range;
use uuid::Uuid;

/// The most distinct people and roles one message may tag; any beyond are plain text.
pub const MAX_TAGS: usize = 50;

/// The tags a message's text asks for, before permissions and membership are applied.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Requested {
    pub users: Vec<Uuid>,
    pub roles: Vec<Uuid>,
    pub everyone: bool,
}

impl Requested {
    /// Asks to tag `user` too, first, as a reply asks for the author of what it answers
    /// (`app::message::reply`), keeping to [`MAX_TAGS`] by leaving out the last role asked for,
    /// or with none the last person.
    pub fn with_user(mut self, user: UserId) -> Requested {
        if self.users.contains(&user.0) {
            return self;
        }
        if self.users.len() + self.roles.len() >= MAX_TAGS {
            if self.roles.is_empty() {
                self.users.pop();
            } else {
                self.roles.pop();
            }
        }
        self.users.insert(0, user.0);
        self
    }
}

/// Finds the tags in `content` wherever it is text as a message renders it (`app::markdown`),
/// never in code of any kind, each kept once in the order first written, at most [`MAX_TAGS`]
/// people and roles together.
pub fn parse(content: &str) -> Requested {
    let mut found = Requested::default();
    crate::markdown::text_runs(content, |run| {
        tokens(run, |token, _| match token {
            Token::Tag(tag) => {
                if found.users.len() + found.roles.len() < MAX_TAGS {
                    match tag {
                        Found::User(id) if !found.users.contains(&id) => found.users.push(id),
                        Found::Role(id) if !found.roles.contains(&id) => found.roles.push(id),
                        _ => {}
                    }
                }
            }
            Token::Everyone => found.everyone = true,
        });
    });
    found
}

/// What stands for a tag in a run of a message's text.
pub(crate) enum Token {
    Tag(Found),
    Everyone,
}

const EVERYONE: &str = "@everyone";

/// Gives `each` every tag written in `run`, a run of text as `markdown::text_runs` gives
/// them, with its length in bytes: `<@id>`, `<@&id>`, and `@everyone` where no word character
/// stands before or after it. This is the one reading of what a tag is, whoever asks.
pub(crate) fn tokens(run: &str, mut each: impl FnMut(Token, usize)) {
    let mut rest = run;
    let mut previous: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some((tag, len)) = tag_at(rest)
        {
            each(Token::Tag(tag), len);
            rest = &rest[len..];
            previous = Some('>');
            continue;
        }
        if c == '@' && starts_with_everyone(rest, previous) {
            each(Token::Everyone, EVERYONE.len());
        }
        previous = Some(c);
        rest = &rest[c.len_utf8()..];
    }
}

/// Where `text` tags everyone.
pub(crate) fn everyone_in(text: &str) -> impl Iterator<Item = Range<usize>> {
    text.match_indices(EVERYONE)
        .filter(|(at, _)| starts_with_everyone(&text[*at..], text[..*at].chars().next_back()))
        .map(|(at, tag)| at..at + tag.len())
}

/// Whether `rest`, text after `previous`, starts with a tag of everyone.
fn starts_with_everyone(rest: &str, previous: Option<char>) -> bool {
    rest.strip_prefix(EVERYONE)
        .is_some_and(|after| !after.chars().next().is_some_and(is_word))
        && !previous.is_some_and(is_word)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(crate) enum Found {
    User(Uuid),
    Role(Uuid),
}

/// The length of the id in a tag: a UUID's hyphenated form, as clients write and render it.
const TAG_ID_LEN: usize = 36;

/// The tag `<@id>` or `<@&id>` at the start of `text`, and its length in bytes. Only the bytes
/// a tag can hold are read, so text with many `<@` and no tag is read once.
pub(crate) fn tag_at(text: &str) -> Option<(Found, usize)> {
    let (role, body) = if let Some(body) = text.strip_prefix("<@&") {
        (true, body)
    } else {
        (false, text.strip_prefix("<@")?)
    };
    if body.as_bytes().get(TAG_ID_LEN) != Some(&b'>') {
        return None;
    }
    let id = Uuid::parse_str(body.get(..TAG_ID_LEN)?).ok()?;
    let len = text.len() - body.len() + TAG_ID_LEN + 1;
    Some((
        if role {
            Found::Role(id)
        } else {
            Found::User(id)
        },
        len,
    ))
}

/// The tags among `requested` that count in `channel`, posted by someone with `access`
/// there: people who belong where the channel is (the community, or the DM), the community's
/// roles but everyone's, and everyone, each only with its permission.
pub async fn resolve(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    channel: ChannelId,
    access: &ChannelAccess,
    requested: Requested,
) -> crate::Result<Mentions> {
    let mut mentions = Mentions {
        everyone: requested.everyone && access.has(Permissions::MENTION_EVERYONE),
        ..Mentions::default()
    };
    let users: Vec<UserId> = if access.has(Permissions::MENTION_MEMBERS) {
        requested.users.into_iter().map(UserId).collect()
    } else {
        Vec::new()
    };
    let roles: Vec<RoleId> = if access.has(Permissions::MENTION_ROLES) {
        requested.roles.into_iter().map(RoleId).collect()
    } else {
        Vec::new()
    };
    match channel_home(state, conn, channel).await? {
        ChannelHome::Community { community, .. } => {
            if !users.is_empty() {
                let members: Vec<UserId> = community_user::table
                    .select(community_user::user)
                    .filter(
                        community_user::community
                            .eq(community)
                            .and(community_user::user.eq_any(&users)),
                    )
                    .load(conn)
                    .await?;
                mentions.users = users.into_iter().filter(|u| members.contains(u)).collect();
            }
            if !roles.is_empty() {
                let known: Vec<RoleId> = community_role::table
                    .select(community_role::id)
                    .filter(
                        community_role::community
                            .eq(community)
                            .and(community_role::everyone.eq(false))
                            .and(community_role::deleted_at.is_null())
                            .and(community_role::id.eq_any(&roles)),
                    )
                    .load(conn)
                    .await?;
                mentions.roles = roles.into_iter().filter(|r| known.contains(r)).collect();
            }
        }
        ChannelHome::Direct(dm) => {
            if !users.is_empty() {
                let recipients = dm_recipients(conn, dm).await?;
                mentions.users = users
                    .into_iter()
                    .filter(|u| recipients.contains(u))
                    .collect();
            }
        }
    }
    Ok(mentions)
}

/// Replaces an edited message's tags with `mentions`, inside the caller's transaction.
pub async fn replace(
    conn: &mut AsyncPgConnection,
    message: MessageId,
    channel: ChannelId,
    mentions: &Mentions,
) -> crate::Result<()> {
    diesel::delete(mention::table.filter(mention::message.eq(message)))
        .execute(&mut *conn)
        .await?;
    record(conn, message, channel, mentions).await
}

/// Writes a new message's tags for the unread counts to read, inside the caller's transaction.
pub async fn record(
    conn: &mut AsyncPgConnection,
    message: MessageId,
    channel: ChannelId,
    mentions: &Mentions,
) -> crate::Result<()> {
    let mut rows = Vec::new();
    for user in &mentions.users {
        rows.push((
            mention::message.eq(message),
            mention::channel.eq(channel),
            mention::target_user.eq(Some(*user)),
            mention::target_role.eq(None::<RoleId>),
            mention::everyone.eq(false),
        ));
    }
    for role in &mentions.roles {
        rows.push((
            mention::message.eq(message),
            mention::channel.eq(channel),
            mention::target_user.eq(None::<UserId>),
            mention::target_role.eq(Some(*role)),
            mention::everyone.eq(false),
        ));
    }
    if mentions.everyone {
        rows.push((
            mention::message.eq(message),
            mention::channel.eq(channel),
            mention::target_user.eq(None::<UserId>),
            mention::target_role.eq(None::<RoleId>),
            mention::everyone.eq(true),
        ));
    }
    if !rows.is_empty() {
        diesel::insert_into(mention::table)
            .values(rows)
            .execute(conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "01a0e95a-8b0f-75df-a00b-29a4f0b878d1";
    const B: &str = "01a0e95a-8b0f-75df-a00b-29a4f0b878d2";

    fn id(text: &str) -> Uuid {
        Uuid::parse_str(text).unwrap()
    }

    #[test]
    fn people_roles_and_everyone_are_found_once_each() {
        let found = parse(&format!("hi <@{A}> and <@&{B}>, <@{A}> again, @everyone!"));
        assert_eq!(found.users, vec![id(A)]);
        assert_eq!(found.roles, vec![id(B)]);
        assert!(found.everyone);
    }

    #[test]
    fn a_reply_tags_its_original_author_first_within_the_limit() {
        let author = UserId(id(A));
        let tagged = parse(&format!("<@{B}>")).with_user(author);
        assert_eq!(tagged.users, vec![id(A), id(B)]);
        assert_eq!(
            parse(&format!("<@{A}>")).with_user(author).users,
            vec![id(A)]
        );
        let many: String = (0..MAX_TAGS)
            .map(|_| format!("<@&{}> ", Uuid::now_v7()))
            .collect();
        let full = parse(&many).with_user(author);
        assert_eq!(full.users, vec![id(A)]);
        assert_eq!(full.roles.len(), MAX_TAGS - 1);
    }

    #[test]
    fn code_is_not_tagging() {
        let found = parse(&format!(
            "`<@{A}>` and ``@everyone``\n```\n<@&{B}>\n```\nbut <@{B}>"
        ));
        assert_eq!(found.users, vec![id(B)]);
        assert!(found.roles.is_empty());
        assert!(!found.everyone);
    }

    #[test]
    fn no_kind_of_code_is_tagging() {
        let found = parse(&format!(
            "    <@{A}> indented\n\n````\n```\n<@{B}>\n```\n````\n\n- item `<@&{A}>`\n\n> ```\n> @everyone\n> ```"
        ));
        assert_eq!(found, Requested::default());
    }

    #[test]
    fn tags_in_markup_count() {
        let found = parse(&format!(
            "**<@{A}>** _@everyone_ [see <@&{B}>](https://example.com)"
        ));
        assert_eq!(found.users, vec![id(A)]);
        assert_eq!(found.roles, vec![id(B)]);
        assert!(found.everyone);
    }

    #[test]
    fn everyone_must_stand_alone() {
        assert!(!parse("mail@everyone.example").everyone);
        assert!(!parse("@everyones").everyone);
        assert!(parse("(@everyone)").everyone);
    }

    #[test]
    fn a_malformed_tag_is_text() {
        let found = parse("<@not-a-uuid> <@&> <@");
        assert_eq!(found, Requested::default());
    }

    #[test]
    fn a_tag_holds_a_hyphenated_id_and_nothing_else() {
        let simple = Uuid::parse_str(A).unwrap().simple().to_string();
        let found = parse(&format!("<@{simple}> <@{{{A}}}> <@{A} > <@{A}x>"));
        assert_eq!(found, Requested::default());
        assert_eq!(
            tag_at(&format!("<@&{A}>tail")).map(|(_, len)| len),
            Some(40)
        );
    }

    #[test]
    fn many_openings_and_no_tag_are_read_once() {
        let content = format!("{}>", "<@".repeat(200_000));
        assert_eq!(parse(&content), Requested::default());
    }

    #[test]
    fn tags_stop_at_the_cap() {
        let content: String = (0..MAX_TAGS + 5)
            .map(|n| format!("<@{}> ", Uuid::from_u128(n as u128 + 1)))
            .collect();
        assert_eq!(parse(&content).users.len(), MAX_TAGS);
    }
}
