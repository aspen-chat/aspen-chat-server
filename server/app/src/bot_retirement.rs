//! Taking a deleted bot out of its communities, a batch at a time.
//!
//! A bot belongs to as many communities as add it (`community::MembershipCap::Exempt`), so
//! deleting one (`user::retire`) ends no membership in the request. What it could still do ends
//! there: the account is marked deleted, its token deleted, its sign-ins ended and its streams
//! told so, and its calls rechecked by its `user` deletion, published to its own subject and
//! its owner's. A `retireBot` job saved in the same transaction then ends `BATCH` of its
//! memberships a step, each step in a transaction of its own, announcing each as any departure
//! is (`community::end_membership`) and the bot's deletion to those communities after them.
//!
//! The job waits while an event about the bot is still being announced to its communities
//! (`profile_fanout::announcing`), so no community hears of a change to the bot after hearing
//! it is gone.

use crate::context::GlobalServerContext;
use crate::jobs::{Claimed, JobClass, JobKind, NewJob, Outcome};
use crate::{CommunityId, EventScope, UserId};
use aspen_schema::{community, community_user};
use aspen_wire::message_enum::server_event::{ServerEvent, UserEvent};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};

/// Memberships a step ends.
const BATCH: i64 = 50;

/// How long the job waits for an announcement about the bot still under way before looking
/// again.
const WAIT_FOR_ANNOUNCEMENTS: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Retiring {
    bot: UserId,
}

/// Saves the job that takes `bot`, deleted in the caller's transaction, out of its communities.
pub(crate) async fn enqueue(conn: &mut AsyncPgConnection, bot: UserId) -> crate::Result<()> {
    crate::jobs::enqueue(
        conn,
        NewJob::new(JobKind::RetireBot, JobClass::Normal, &Retiring { bot })?
            .keyed(bot.0.to_string()),
    )
    .await?;
    Ok(())
}

/// A step of `retireBot`: ends the next `BATCH` of the bot's memberships.
pub async fn step(state: &GlobalServerContext, job: &Claimed) -> crate::Result<Outcome> {
    let Retiring { bot } = job.payload()?;
    let mut conn = state.connection_pool.get().await?;
    if crate::profile_fanout::announcing(conn.as_mut(), bot).await? {
        return Ok(Outcome::Later(WAIT_FOR_ANNOUNCEMENTS));
    }
    let more = conn
        .transaction(|conn| leave_next(state, conn.as_mut(), bot, BATCH).scope_boxed())
        .await?;
    Ok(if more {
        Outcome::Progress(serde_json::Value::Null)
    } else {
        Outcome::Done
    })
}

/// Ends up to `batch` of `bot`'s memberships, in order of community, and tells the live
/// communities among them the bot is gone; answers whether a whole batch went, so there may be
/// more. Each ended membership is gone from the next read, so no place in the walk is kept.
async fn leave_next(
    publisher: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    bot: UserId,
    batch: i64,
) -> crate::Result<bool> {
    let memberships: Vec<(CommunityId, bool)> = community_user::table
        .inner_join(community::table)
        .select((community_user::community, community::deleted_at.is_null()))
        .filter(community_user::user.eq(bot))
        .order_by(community_user::community.asc())
        .limit(batch)
        .load(conn)
        .await?;
    for (community, _) in &memberships {
        crate::community::end_membership(publisher, conn, bot, *community).await?;
    }
    let live: Vec<CommunityId> = memberships
        .iter()
        .filter(|(_, live)| *live)
        .map(|(community, _)| *community)
        .collect();
    if !live.is_empty() {
        crate::publish_event(
            publisher,
            conn,
            EventScope::UserIn {
                user: bot,
                communities: live,
            },
            &ServerEvent::User(UserEvent::Delete { id: bot }),
        )
        .await?;
    }
    Ok(memberships.len() as i64 == batch)
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use crate::events::TestBus;
    use diesel_async::SimpleAsyncConnection;
    use futures_util::StreamExt;

    /// A bot's memberships end a batch at a time, every one of them, and each live community
    /// hears of the departure and then of the deletion; a deleted one hears no deletion.
    #[tokio::test]
    async fn every_membership_ends_a_batch_at_a_time() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let bot = UserId::new();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot,
                                   deleted_at)
                 VALUES ('{id}', 'r{id}', '', now(), now(), true, now())"#,
            id = bot.0,
        ))
        .await
        .unwrap();
        let mut live = Vec::new();
        for deleted in [false, false, false, false, false, true] {
            let community = CommunityId::new();
            conn.batch_execute(&format!(
                r#"INSERT INTO community (id, name, deleted_at)
                     VALUES ('{c}', 'c', {deleted});
                 INSERT INTO community_user ("user", community) VALUES ('{bot}', '{c}');"#,
                c = community.0,
                bot = bot.0,
                deleted = if deleted { "now()" } else { "NULL" },
            ))
            .await
            .unwrap();
            if !deleted {
                live.push(community);
            }
        }
        let bus = TestBus::new().await;
        let mut steps = 0;
        while leave_next(&bus, &mut conn, bot, 2).await.unwrap() {
            steps += 1;
        }
        assert_eq!(steps, 3, "three whole batches, then an empty one");
        let left: i64 = community_user::table
            .filter(community_user::user.eq(bot))
            .count()
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(left, 0);
        let (mut read, held) = bus
            .bus
            .ordered(
                crate::ASPEN_NATS_STREAM_NAME,
                aspen_bus::Start::BySequence(0),
            )
            .await
            .unwrap();
        let mut told: std::collections::HashMap<CommunityId, Vec<&'static str>> =
            Default::default();
        for _ in 0..held {
            let message = read.next().await.unwrap().unwrap();
            let Some(crate::events::SubjectOwner::Community(community)) =
                crate::events::subject_owner(&message.subject)
            else {
                continue;
            };
            let event: serde_json::Value = serde_json::from_slice(&message.payload).unwrap();
            let bot_id = bot.0.to_string();
            told.entry(community).or_default().push(
                match (
                    event["serverEvent"].as_str(),
                    event["type"].as_str(),
                    event["id"].as_str(),
                ) {
                    (Some("userCommunity"), Some("delete"), _) => "left",
                    (Some("user"), Some("delete"), Some(id)) if id == bot_id => "deleted",
                    _ => panic!("told {event}"),
                },
            );
        }
        for community in &live {
            assert_eq!(told[community], ["left", "deleted"]);
        }
        let deleted = told.keys().find(|community| !live.contains(community));
        assert_eq!(
            deleted.map(|community| &told[community][..]),
            Some(&["left"][..]),
            "the deleted community's departure is ended as any is, and no deletion told there"
        );
    }
}
