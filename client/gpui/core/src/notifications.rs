//! How the app tells of what the caller's notification settings ask for, beside deciding it
//! (`notify_rules`, `RecordStore::notifies`): how long a system notification waits for the
//! deployment's wording of its message, and how often that wording may be read
//! (`messageBody.ts`), and when a deployment's lost event stream is heard (`connectionSounds.ts`).
//! `spec/notification_vectors.json` holds these to the TypeScript client's.

use crate::sounds::Sound;
use crate::sync::Status;
use futures::future::{Either, select};
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

/// How long a system notification waits for the deployment's wording of its message before it
/// shows the app's own: a notification that comes a moment late is still news, and one that
/// waits on a slow deployment is not.
pub const SERVER_TEXT_WAIT: Duration = Duration::from_millis(1500);

/// How many readings of the deployment's wording may start at once, and how long until another
/// may: five, and one more every three seconds, so twenty a minute once a burst is spent. Each
/// is a `GET /messages/{message}`, which counts toward everything the caller does on that
/// deployment (1200 requests a minute, `server/app/src/rate_limits.toml`), and a busy channel
/// set to tell of every message can post faster than that. Messages past the budget are worded
/// by the app.
pub const TEXT_READS_AT_ONCE: u32 = 5;
pub const TEXT_READ_EVERY_MS: i64 = 3000;

/// One deployment's budget of readings ([`TEXT_READS_AT_ONCE`], [`TEXT_READ_EVERY_MS`]).
#[derive(Debug)]
pub struct ReadBudget {
    left: u32,
    /// When the budget was last counted up, on the clock `take` is given.
    counted_at: Option<i64>,
}

impl Default for ReadBudget {
    fn default() -> ReadBudget {
        ReadBudget {
            left: TEXT_READS_AT_ONCE,
            counted_at: None,
        }
    }
}

impl ReadBudget {
    /// Takes a reading from the budget at `now_ms`; `false` when none is left.
    pub fn take(&mut self, now_ms: i64) -> bool {
        let counted_at = self.counted_at.get_or_insert(now_ms);
        let earned = (now_ms - *counted_at).div_euclid(TEXT_READ_EVERY_MS);
        if earned > 0 {
            self.left = u32::try_from(earned).map_or(TEXT_READS_AT_ONCE, |earned| {
                self.left.saturating_add(earned).min(TEXT_READS_AT_ONCE)
            });
            *counted_at += earned * TEXT_READ_EVERY_MS;
        }
        if self.left == 0 {
            return false;
        }
        // A full budget earns nothing, so its next reading is counted from when it was spent.
        if self.left == TEXT_READS_AT_ONCE {
            *counted_at = now_ms;
        }
        self.left -= 1;
        true
    }
}

/// What a notification says of a message: what `read` answers (the deployment's wording,
/// `Sync::notification_text`), or `fallback`, the app's own, when the read fails, answers
/// nothing (a deployment of a version that writes none), or has not answered when `late` does.
pub async fn message_body<E>(
    read: impl Future<Output = Result<Option<String>, E>>,
    fallback: String,
    late: impl Future<Output = ()>,
) -> String {
    match select(pin!(read), pin!(late)).await {
        Either::Left((Ok(Some(text)), _)) if !text.is_empty() => text,
        Either::Left(_) | Either::Right(_) => fallback,
    }
}

/// How long a deployment's event stream may be down before the caller hears that it is: long
/// enough for the stream's first few reconnection attempts (at once, then after half a second,
/// one, and two), so a blip nobody would otherwise notice makes no sound.
pub const DISCONNECTED_GRACE: Duration = Duration::from_secs(5);

/// What a deployment's sync moving to a status asks of whoever plays its connection's sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionStep {
    Nothing,
    /// Start waiting [`DISCONNECTED_GRACE`], replacing any wait, and then call
    /// [`ConnectionSounds::grace_passed`].
    Wait,
    /// Stop any wait.
    CallOff,
    Play(Sound),
}

/// When one deployment's lost event stream is heard (`watchConnectionSounds`): `Disconnected`
/// once it drops from live and has not come back within [`DISCONNECTED_GRACE`], and
/// `Reconnected` when it is live again after that. Coming back within the grace (live, or
/// resyncing what it missed) or being stopped (signing out) calls it off, and a stream stopped
/// after it was heard plays no `Reconnected`.
#[derive(Debug)]
pub struct ConnectionSounds {
    status: Status,
    waiting: bool,
    heard: bool,
}

impl ConnectionSounds {
    /// Following a sync whose status is `status` now.
    pub fn new(status: Status) -> ConnectionSounds {
        ConnectionSounds {
            status,
            waiting: false,
            heard: false,
        }
    }

    /// The sync moved to `status`.
    pub fn moved(&mut self, status: Status) -> ConnectionStep {
        let before = std::mem::replace(&mut self.status, status);
        match status {
            Status::Reconnecting if before == Status::Live => {
                self.waiting = true;
                ConnectionStep::Wait
            }
            Status::Reconnecting => ConnectionStep::Nothing,
            Status::Live if self.heard => {
                self.heard = false;
                self.call_off();
                ConnectionStep::Play(Sound::Reconnected)
            }
            Status::Stopped => {
                self.heard = false;
                self.call_off()
            }
            Status::Live
            | Status::Bootstrapping
            | Status::Connecting
            | Status::Resyncing
            | Status::Failed => self.call_off(),
        }
    }

    /// [`DISCONNECTED_GRACE`] passed since [`ConnectionStep::Wait`]: the sound to play, unless
    /// the wait was called off since.
    pub fn grace_passed(&mut self) -> Option<Sound> {
        if !std::mem::take(&mut self.waiting) {
            return None;
        }
        self.heard = true;
        Some(Sound::Disconnected)
    }

    fn call_off(&mut self) -> ConnectionStep {
        if std::mem::take(&mut self.waiting) {
            ConnectionStep::CallOff
        } else {
            ConnectionStep::Nothing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use futures::future::{pending, ready};
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../spec/notification_vectors.json"))
            .expect("the vectors parse")
    }

    #[test]
    fn the_waits_and_budget_are_the_vectors() {
        let vectors = vectors();
        assert_eq!(
            vectors["serverTextWaitMs"].as_u64(),
            Some(SERVER_TEXT_WAIT.as_millis() as u64)
        );
        assert_eq!(
            vectors["textReadsAtOnce"].as_u64(),
            Some(u64::from(TEXT_READS_AT_ONCE))
        );
        assert_eq!(
            vectors["textReadEveryMs"].as_i64(),
            Some(TEXT_READ_EVERY_MS)
        );
        assert_eq!(
            vectors["disconnectedGraceMs"].as_u64(),
            Some(DISCONNECTED_GRACE.as_millis() as u64)
        );
    }

    #[test]
    fn the_budget_takes_as_the_vectors_say() {
        for case in vectors()["readBudget"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let mut budget = ReadBudget::default();
            if let Some(every) = case["everyMs"].as_i64() {
                let until = case["untilMs"].as_i64().unwrap();
                let taken = (0..until)
                    .step_by(usize::try_from(every).unwrap())
                    .filter(|at| budget.take(*at))
                    .count();
                assert_eq!(Some(taken as u64), case["taken"].as_u64(), "{name}");
                continue;
            }
            for take in case["takes"].as_array().unwrap() {
                let at = take[0].as_i64().unwrap();
                let allowed = take[1].as_bool().unwrap();
                assert_eq!(budget.take(at), allowed, "{name}, at {at}");
            }
        }
    }

    fn status(name: &str) -> Status {
        match name {
            "stopped" => Status::Stopped,
            "bootstrapping" => Status::Bootstrapping,
            "connecting" => Status::Connecting,
            "live" => Status::Live,
            "reconnecting" => Status::Reconnecting,
            "resyncing" => Status::Resyncing,
            "failed" => Status::Failed,
            other => panic!("no status {other}"),
        }
    }

    #[test]
    fn a_lost_stream_is_heard_as_the_vectors_say() {
        let grace = DISCONNECTED_GRACE.as_millis() as i64;
        for case in vectors()["connectionSounds"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let mut sounds = ConnectionSounds::new(Status::Live);
            let mut deadline: Option<i64> = None;
            let mut played: Vec<Value> = Vec::new();
            let fire = |deadline: &mut Option<i64>,
                        sounds: &mut ConnectionSounds,
                        played: &mut Vec<Value>,
                        at: i64| {
                if let Some(due) = *deadline
                    && due <= at
                {
                    *deadline = None;
                    if let Some(sound) = sounds.grace_passed() {
                        played.push(serde_json::json!({ "at": due, "sound": sound }));
                    }
                }
            };
            for step in case["steps"].as_array().unwrap() {
                let at = step["at"].as_i64().unwrap();
                fire(&mut deadline, &mut sounds, &mut played, at);
                match sounds.moved(status(step["status"].as_str().unwrap())) {
                    ConnectionStep::Nothing => {}
                    ConnectionStep::Wait => deadline = Some(at + grace),
                    ConnectionStep::CallOff => deadline = None,
                    ConnectionStep::Play(sound) => {
                        played.push(serde_json::json!({ "at": at, "sound": sound }));
                    }
                }
            }
            fire(&mut deadline, &mut sounds, &mut played, i64::MAX);
            assert_eq!(Value::Array(played), case["played"], "{name}");
        }
    }

    #[test]
    fn a_body_is_the_deployments_wording_or_the_apps() {
        let own = || "own".to_owned();
        let body = |read: Result<Option<String>, ()>| {
            block_on(message_body(ready(read), own(), pending()))
        };
        assert_eq!(body(Ok(Some("hi @Bob :party:".into()))), "hi @Bob :party:");
        assert_eq!(body(Err(())), "own", "a failed read");
        assert_eq!(body(Ok(None)), "own", "a deployment that writes none");
        assert_eq!(body(Ok(Some(String::new()))), "own", "an empty wording");
        let late = block_on(message_body(
            pending::<Result<Option<String>, ()>>(),
            own(),
            ready(()),
        ));
        assert_eq!(late, "own", "a read slower than the wait");
    }
}
