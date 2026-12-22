//! Telling a bot's communities what is about it, a batch at a time.
//!
//! A person belongs to at most `[limits] max_communities_per_user` communities, so an event
//! about them (`EventScope::UserEverywhere`) is published to each of them in the request that
//! makes it. A bot, a plugin's principal among them, belongs to as many as add it
//! (`community::MembershipCap::Exempt`), so an event about one reaches its own subject and its
//! profile subject in the request, and its communities through an `announceUser` job saved in
//! the same transaction, which publishes the same copy, with the same `Aspen-Event-Id`, to
//! `BATCH` of them a step in order of id. A plugin's note on a bot (`EventScope::PluginNote`)
//! goes the same way, to those of its communities where the plugin runs
//! (`plugin::annotation::shown_in`), as they stand at each step.
//!
//! Each event is a job of its own, keyed by the bot and the event's id (UUIDv7, so the keys of
//! one bot's jobs sort as their events were made), and a job waits while an older one of the
//! same bot stands, so every community receives a bot's events in the order they were
//! published. A community the bot joins after a walk passed it reads the bot as it stands when
//! it learns of the membership, which already holds the change.

use crate::context::GlobalServerContext;
use crate::jobs::{Claimed, JobClass, JobKind, NewJob, Outcome};
use crate::{CommunityId, UserId};
use aspen_schema::{community_user, user};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};

/// Communities a step publishes to.
const BATCH: i64 = 200;

/// How long a job whose bot has an older event still being announced waits before looking
/// again.
const WAIT_FOR_OLDER: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether what is about `user` reaches their communities through a job: whether they are a
/// bot, whose memberships the cap does not bound.
pub(crate) async fn fans_out(conn: &mut AsyncPgConnection, user: UserId) -> crate::Result<bool> {
    Ok(user::table
        .select(user::bot)
        .filter(user::id.eq(user))
        .first::<bool>(conn)
        .await
        .optional()?
        .unwrap_or(false))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Announcement {
    user: UserId,
    /// For a plugin's note, the plugin, whose communities alone it reaches; `None` for what
    /// reaches every one of the user's.
    #[serde(default)]
    plugin: Option<String>,
    headers: Vec<(String, String)>,
    payload: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Walked {
    /// The last community published to.
    after: CommunityId,
}

/// The key of the job announcing the event `event_id` about `user`. Keys of one user's jobs
/// share the prefix `{user}/` and sort as the events were made.
fn key(user: UserId, event_id: &str) -> String {
    format!("{}/{event_id}", user.0)
}

/// Saves the job that publishes an event about `user`, already published to their own
/// subjects with `headers` and `payload`, to each of their communities, or for a note of
/// `plugin`'s, each where it runs.
pub(crate) async fn enqueue(
    conn: &mut AsyncPgConnection,
    user: UserId,
    plugin: Option<String>,
    event_id: &str,
    headers: &aspen_bus::Headers,
    payload: &[u8],
) -> crate::Result<()> {
    let announcement = Announcement {
        user,
        plugin,
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        payload: String::from_utf8_lossy(payload).into_owned(),
    };
    crate::jobs::enqueue(
        conn,
        NewJob::new(JobKind::AnnounceUser, JobClass::Normal, &announcement)?
            .keyed(key(user, event_id)),
    )
    .await?;
    Ok(())
}

/// Whether a job announcing an older event about the same user as the job keyed `own` stands,
/// which that one waits for. One given up is not waited for.
async fn older_waiting(conn: &mut AsyncPgConnection, own: &str) -> crate::Result<bool> {
    let user = own.split_once('/').map_or("", |(user, _)| user);
    standing(conn, user, own).await
}

/// Whether a job announcing an event about `user` stands, which retiring a bot waits for
/// (`app::bot_retirement`), so no community hears of a change to it after hearing it is gone.
/// One given up is not waited for.
pub(crate) async fn announcing(conn: &mut AsyncPgConnection, user: UserId) -> crate::Result<bool> {
    // '0' follows '/', so every key `{user}/…` sorts below it.
    standing(conn, &user.0.to_string(), &format!("{}0", user.0)).await
}

/// Whether a job announcing an event about the user whose id is `user` stands with a key below
/// `below`. Bounded by the `(kind, key)` index: the user's keys are one range of it.
async fn standing(conn: &mut AsyncPgConnection, user: &str, below: &str) -> crate::Result<bool> {
    use aspen_schema::job;
    Ok(diesel::select(diesel::dsl::exists(
        job::table.filter(
            job::kind
                .eq(JobKind::AnnounceUser)
                .and(job::key.gt(format!("{user}/")))
                .and(job::key.lt(below))
                .and(job::failed_at.is_null()),
        ),
    ))
    .get_result(conn)
    .await?)
}

/// A step of `announceUser`: publishes the event to the next `BATCH` of the user's
/// communities, in order of id.
pub async fn step(state: &GlobalServerContext, job: &Claimed) -> crate::Result<Outcome> {
    let announcement: Announcement = job.payload()?;
    let after = job.progress::<Walked>()?.map(|walked| walked.after);
    let mut conn = state.connection_pool.get().await?;
    if older_waiting(conn.as_mut(), job.key.as_deref().unwrap_or_default()).await? {
        return Ok(Outcome::Later(WAIT_FOR_OLDER));
    }
    let job_id = job.id;
    conn.transaction(|conn| {
        async move {
            let last = announce_next(state, conn.as_mut(), &announcement, after, BATCH).await?;
            match last {
                Some(after) => {
                    crate::jobs::checkpoint(conn.as_mut(), job_id, &Walked { after }).await?;
                    Ok(Outcome::Continue)
                }
                None => Ok(Outcome::Done),
            }
        }
        .scope_boxed()
    })
    .await
}

/// Publishes `announcement` to the next `batch` of its user's communities after `after` (those
/// where its plugin runs, for a plugin's note), in order of id, answering the last of them when
/// there may be more.
async fn announce_next(
    publisher: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    announcement: &Announcement,
    after: Option<CommunityId>,
    batch: i64,
) -> crate::Result<Option<CommunityId>> {
    let mut next = match &announcement.plugin {
        // A plugin removed since is shown nowhere.
        Some(plugin) => {
            match crate::plugin::annotation::shown_in(conn, plugin, announcement.user).await? {
                Some(shown) => shown,
                None => return Ok(None),
            }
        }
        None => community_user::table
            .select(community_user::community)
            .filter(community_user::user.eq(announcement.user))
            .filter(community_user::community.eq_any(crate::community::live()))
            .into_boxed(),
    }
    .order_by(community_user::community.asc())
    .limit(batch);
    if let Some(after) = after {
        next = next.filter(community_user::community.gt(after));
    }
    let communities: Vec<CommunityId> = next.load(conn).await?;
    let mut headers = aspen_bus::Headers::new();
    for (name, value) in &announcement.headers {
        headers.insert(name.clone(), value.clone());
    }
    crate::events::publish_copies(
        publisher,
        conn,
        communities
            .iter()
            .copied()
            .map(crate::events::community_subject)
            .collect(),
        &headers,
        announcement.payload.clone().into_bytes().into(),
    )
    .await?;
    Ok(communities
        .last()
        .copied()
        .filter(|_| communities.len() as i64 == batch))
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use crate::events::TestBus;
    use diesel_async::SimpleAsyncConnection;
    use futures_util::StreamExt;

    async fn connect() -> Option<AsyncPgConnection> {
        let url = crate::database::test_database_url()?;
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        Some(conn)
    }

    async fn account(conn: &mut AsyncPgConnection, bot: bool) -> UserId {
        let user = UserId::new();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot)
                 VALUES ('{id}', 'f{id}', '', now(), now(), {bot})"#,
            id = user.0,
        ))
        .await
        .unwrap();
        user
    }

    /// Makes a community `user` belongs to, deleted when `deleted`.
    async fn joined(conn: &mut AsyncPgConnection, user: UserId, deleted: bool) -> CommunityId {
        let community = CommunityId::new();
        let deleted = if deleted { "now()" } else { "NULL" };
        conn.batch_execute(&format!(
            r#"INSERT INTO community (id, name, deleted_at) VALUES ('{c}', 'c', {deleted});
             INSERT INTO community_user ("user", community) VALUES ('{user}', '{c}');"#,
            c = community.0,
            user = user.0,
        ))
        .await
        .unwrap();
        community
    }

    #[tokio::test]
    async fn only_a_bot_fans_out() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let (bot, person) = (
            account(&mut conn, true).await,
            account(&mut conn, false).await,
        );
        assert!(fans_out(&mut conn, bot).await.unwrap());
        assert!(!fans_out(&mut conn, person).await.unwrap());
    }

    /// Walking a bot's communities a batch at a time reaches each live one once, with the
    /// event's own id, and stops on the batch that comes back short.
    #[tokio::test]
    async fn an_event_reaches_each_community_once_a_batch_at_a_time() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bot = account(&mut conn, true).await;
        let mut live = Vec::new();
        for _ in 0..5 {
            live.push(joined(&mut conn, bot, false).await);
        }
        let gone = joined(&mut conn, bot, true).await;
        let bus = TestBus::new().await;
        let announcement = Announcement {
            user: bot,
            plugin: None,
            headers: vec![(
                crate::events::EVENT_ID_HEADER.to_string(),
                "the-event".to_string(),
            )],
            payload: "{}".to_string(),
        };
        let mut after = None;
        let mut steps = 0;
        loop {
            steps += 1;
            match announce_next(&bus, &mut conn, &announcement, after, 2)
                .await
                .unwrap()
            {
                Some(last) => after = Some(last),
                None => break,
            }
        }
        let (mut read, held) = bus
            .bus
            .ordered(
                crate::ASPEN_NATS_STREAM_NAME,
                aspen_bus::Start::BySequence(0),
            )
            .await
            .unwrap();
        let mut reached = Vec::new();
        for _ in 0..held {
            let message = read.next().await.unwrap().unwrap();
            assert_eq!(
                message.headers.get(crate::events::EVENT_ID_HEADER),
                Some("the-event")
            );
            match crate::events::subject_owner(&message.subject) {
                Some(crate::events::SubjectOwner::Community(community)) => reached.push(community),
                other => panic!("published to {other:?}"),
            }
        }
        live.sort();
        assert_eq!(reached, live, "each live community once, in order of id");
        assert!(!reached.contains(&gone));
        assert_eq!(steps, 3);
    }

    /// A plugin's note on a bot reaches, a batch at a time, the bot's communities where the
    /// plugin is turned on, and none where it is turned off or that are deleted; a note of a
    /// plugin removed since reaches none.
    #[tokio::test]
    async fn a_plugins_note_reaches_the_communities_where_it_runs() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bot = account(&mut conn, true).await;
        let plugin = format!("org.example.fanout{}", uuid::Uuid::new_v4().simple());
        conn.batch_execute(&format!(
            "INSERT INTO plugin (id, version, manifest, mode, position)
                 VALUES ('{plugin}', '1.0.0', '{{}}', 'optIn', 0)"
        ))
        .await
        .unwrap();
        let turn = |community: CommunityId, enabled: bool| {
            format!(
                "INSERT INTO community_plugin (community, plugin, enabled, settings)
                     VALUES ('{}', '{plugin}', {enabled}, '{{}}')",
                community.0
            )
        };
        let mut running = Vec::new();
        for _ in 0..3 {
            let community = joined(&mut conn, bot, false).await;
            conn.batch_execute(&turn(community, true)).await.unwrap();
            running.push(community);
        }
        let off = joined(&mut conn, bot, false).await;
        conn.batch_execute(&turn(off, false)).await.unwrap();
        let elsewhere = joined(&mut conn, bot, false).await;
        let gone = joined(&mut conn, bot, true).await;
        conn.batch_execute(&turn(gone, true)).await.unwrap();
        let bus = TestBus::new().await;
        let announcement = Announcement {
            user: bot,
            plugin: Some(plugin.clone()),
            headers: Vec::new(),
            payload: "{}".to_string(),
        };
        let mut after = None;
        while let Some(last) = announce_next(&bus, &mut conn, &announcement, after, 2)
            .await
            .unwrap()
        {
            after = Some(last);
        }
        let (mut read, held) = bus
            .bus
            .ordered(
                crate::ASPEN_NATS_STREAM_NAME,
                aspen_bus::Start::BySequence(0),
            )
            .await
            .unwrap();
        let mut reached = Vec::new();
        for _ in 0..held {
            let message = read.next().await.unwrap().unwrap();
            match crate::events::subject_owner(&message.subject) {
                Some(crate::events::SubjectOwner::Community(community)) => reached.push(community),
                other => panic!("published to {other:?}"),
            }
        }
        running.sort();
        assert_eq!(
            reached, running,
            "each community where it runs once, in order"
        );
        assert!(![off, elsewhere, gone].iter().any(|c| reached.contains(c)));

        conn.batch_execute(&format!(
            "UPDATE plugin SET removed_at = now() WHERE id = '{plugin}'"
        ))
        .await
        .unwrap();
        let removed = TestBus::new().await;
        assert_eq!(
            announce_next(&removed, &mut conn, &announcement, None, 2)
                .await
                .unwrap(),
            None
        );
        let (_, held) = removed
            .bus
            .ordered(
                crate::ASPEN_NATS_STREAM_NAME,
                aspen_bus::Start::BySequence(0),
            )
            .await
            .unwrap();
        assert_eq!(held, 0);
    }

    /// The range [`standing`] reads holds only the user's keys when the column compares by
    /// bytes. A database made with a language's collation skips the `/` when it compares, and
    /// the range would then miss the user's later keys; the column's own collation keeps it bytes
    /// whatever the database's is.
    #[tokio::test]
    async fn job_keys_compare_by_their_bytes() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let collation: String = diesel::select(diesel::dsl::sql::<diesel::sql_types::Text>(
            "(SELECT c.collname::text FROM pg_attribute a \
              JOIN pg_collation c ON c.oid = a.attcollation \
              WHERE a.attrelid = 'job'::regclass AND a.attname = 'key')",
        ))
        .get_result(&mut conn)
        .await
        .unwrap();
        assert_eq!(collation, "C");
    }

    /// A job waits while an older one about the same bot stands, but not for one given up, nor
    /// for one about someone else.
    #[tokio::test]
    async fn an_announcement_waits_for_the_bots_older_ones() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let (bot, other) = (UserId::new(), UserId::new());
        let ids: Vec<String> = (0..3).map(|_| uuid::Uuid::now_v7().to_string()).collect();
        let (older, newer) = (key(bot, &ids[0]), key(bot, &ids[2]));
        for job in [&older, &newer, &key(other, &ids[1])] {
            crate::jobs::enqueue(
                &mut conn,
                NewJob::new(JobKind::AnnounceUser, JobClass::Normal, &())
                    .unwrap()
                    .keyed(job.clone()),
            )
            .await
            .unwrap();
        }
        assert!(older_waiting(&mut conn, &newer).await.unwrap());
        assert!(!older_waiting(&mut conn, &older).await.unwrap());
        assert!(
            !older_waiting(&mut conn, &key(other, &ids[0]))
                .await
                .unwrap()
        );
        conn.batch_execute(&format!(
            "UPDATE job SET failed_at = now() WHERE kind = 'announceUser' AND key = '{older}'"
        ))
        .await
        .unwrap();
        assert!(!older_waiting(&mut conn, &newer).await.unwrap());
        assert!(
            announcing(&mut conn, bot).await.unwrap(),
            "the newer one stands"
        );
        conn.batch_execute(&format!(
            "UPDATE job SET failed_at = now() WHERE kind = 'announceUser' AND key = '{newer}'"
        ))
        .await
        .unwrap();
        assert!(!announcing(&mut conn, bot).await.unwrap());
        assert!(announcing(&mut conn, other).await.unwrap());
    }
}
