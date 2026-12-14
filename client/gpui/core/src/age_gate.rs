//! Whether the app opens to its person at all. Aspen is for adults: before anything else of the
//! app shows, the device is asked for its user's age where it can be, and otherwise the person is
//! asked whether they are 18 or older. Their answer belongs to the install, not to an account,
//! and is never sent to a deployment. `client/docs/architecture/age-gate.md` describes the whole;
//! `spec/age_gate_vectors.json` holds this and the TypeScript client's `ageGate.ts` to the same
//! decisions, under the same storage keys, so either reads what the other kept.

use crate::net::Storage;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;

/// Where an install keeps that its person said they are 18 or older, as `yes`.
pub const OVER_18_KEY: &str = "aspen.over18";
/// Where an install keeps when its person said they are not, as an RFC 3339 instant.
pub const NOT_OVER_18_KEY: &str = "aspen.notOver18";
/// How long a "No" keeps the app closed before the question is asked again: three days.
pub const NOT_OVER_18_MS: i64 = 3 * 24 * 60 * 60 * 1000;

/// What the device says of its user's age. The device's answer is never kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgeSignal {
    /// The age range the device gives starts at 18 or above.
    Adult,
    /// The range starts below 18, or has no lower bound.
    Minor,
    /// The device gives no range: it cannot be asked, its user declined to share one, or asking
    /// failed. The person's own answer decides.
    None,
}

/// What the gate does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Gate {
    /// The app opens.
    Open,
    /// The person is asked "Are you 18 or older?".
    Asking,
    /// Only the refusal shows.
    Blocked,
}

/// What the install's person answered, as it stands at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredAnswer {
    /// They said yes.
    Adult,
    /// They said no within [`NOT_OVER_18_MS`].
    Blocked,
}

/// What the gate does at `now_ms` (the device's clock, which stamped the answer), the device
/// having said `signal`: its signal first, which leaves what was answered unread unless it gives
/// none, then the kept answer, and the question where there is none.
pub fn gate_after(signal: AgeSignal, storage: &dyn Storage, now_ms: i64) -> Gate {
    match signal {
        AgeSignal::Minor => Gate::Blocked,
        AgeSignal::Adult => Gate::Open,
        AgeSignal::None => match stored_age_answer(storage, now_ms) {
            Some(StoredAnswer::Adult) => Gate::Open,
            Some(StoredAnswer::Blocked) => Gate::Blocked,
            None => Gate::Asking,
        },
    }
}

/// What the install's person answered, as it stands at `now_ms`; `None` when the question is to
/// be asked. A "No" outweighs a "Yes" kept beside it. A "No" dated after `now_ms` (the clock was
/// set back) is still within its window, and one whose date cannot be read is dated `now_ms`
/// afresh, so it holds for the window rather than lifting at once or holding for ever. Storage
/// that keeps nothing reads as no answer, so the question is asked at every launch.
pub fn stored_age_answer(storage: &dyn Storage, now_ms: i64) -> Option<StoredAnswer> {
    if let Some(said) = storage.get(NOT_OVER_18_KEY) {
        match DateTime::parse_from_rfc3339(&said) {
            Err(_) => {
                storage.set(NOT_OVER_18_KEY, &instant(now_ms));
                return Some(StoredAnswer::Blocked);
            }
            Ok(said) if now_ms - said.timestamp_millis() < NOT_OVER_18_MS => {
                return Some(StoredAnswer::Blocked);
            }
            Ok(_) => {}
        }
    }
    (storage.get(OVER_18_KEY).as_deref() == Some("yes")).then_some(StoredAnswer::Adult)
}

/// Keeps the person's answer for the install: a "Yes" for good, dropping any "No", and a "No"
/// with the instant it was given, dropping any "Yes".
pub fn store_age_answer(storage: &dyn Storage, over_18: bool, now_ms: i64) {
    if over_18 {
        storage.set(OVER_18_KEY, "yes");
        storage.remove(NOT_OVER_18_KEY);
    } else {
        storage.set(NOT_OVER_18_KEY, &instant(now_ms));
        storage.remove(OVER_18_KEY);
    }
}

/// `now_ms` as the TypeScript client's `toISOString` writes it: UTC, to the millisecond.
fn instant(now_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(now_ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        over_18_key: String,
        not_over_18_key: String,
        not_over_18_ms: i64,
        now: String,
        gate: Vec<GateCase>,
        answers: Vec<AnswerCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GateCase {
        name: String,
        signal: AgeSignal,
        #[serde(default)]
        storage_refuses: bool,
        stored: BTreeMap<String, String>,
        gate: Gate,
        kept: BTreeMap<String, String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AnswerCase {
        name: String,
        #[serde(default)]
        storage_refuses: bool,
        stored: BTreeMap<String, String>,
        over18: bool,
        kept: BTreeMap<String, String>,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!("../../../../spec/age_gate_vectors.json")).unwrap()
    }

    /// Storage that keeps nothing and reads nothing, as a browser that refuses web storage.
    struct Refusing;

    impl Storage for Refusing {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) {}
        fn remove(&self, _: &str) {}
    }

    /// A storage holding `stored`, or one that refuses (`None` beside it).
    fn storage(
        refuses: bool,
        stored: &BTreeMap<String, String>,
    ) -> (Rc<dyn Storage>, Option<Rc<MemoryStorage>>) {
        if refuses {
            return (Rc::new(Refusing), None);
        }
        let memory = Rc::new(MemoryStorage::default());
        for (key, value) in stored {
            memory.set(key, value);
        }
        (memory.clone(), Some(memory))
    }

    /// What `memory` holds of the age question's keys; nothing for storage that refuses.
    fn kept(memory: Option<&Rc<MemoryStorage>>) -> BTreeMap<String, String> {
        let Some(memory) = memory else {
            return BTreeMap::new();
        };
        [OVER_18_KEY, NOT_OVER_18_KEY]
            .into_iter()
            .filter_map(|key| Some((key.to_owned(), memory.get(key)?)))
            .collect()
    }

    #[test]
    fn keeps_the_answer_where_the_typescript_client_keeps_it() {
        let vectors = vectors();
        assert_eq!(vectors.over_18_key, OVER_18_KEY);
        assert_eq!(vectors.not_over_18_key, NOT_OVER_18_KEY);
        assert_eq!(vectors.not_over_18_ms, NOT_OVER_18_MS);
    }

    #[test]
    fn decides_as_the_vectors_say() {
        let vectors = vectors();
        let now = DateTime::parse_from_rfc3339(&vectors.now)
            .unwrap()
            .timestamp_millis();
        assert!(!vectors.gate.is_empty());
        for case in &vectors.gate {
            let (storage, memory) = storage(case.storage_refuses, &case.stored);
            assert_eq!(
                gate_after(case.signal, &*storage, now),
                case.gate,
                "{}",
                case.name
            );
            assert_eq!(kept(memory.as_ref()), case.kept, "{}", case.name);
        }
    }

    #[test]
    fn keeps_answers_as_the_vectors_say() {
        let vectors = vectors();
        let now = DateTime::parse_from_rfc3339(&vectors.now)
            .unwrap()
            .timestamp_millis();
        assert!(!vectors.answers.is_empty());
        for case in &vectors.answers {
            let (storage, memory) = storage(case.storage_refuses, &case.stored);
            store_age_answer(&*storage, case.over18, now);
            assert_eq!(kept(memory.as_ref()), case.kept, "{}", case.name);
        }
    }

    #[test]
    fn a_no_holds_for_three_days_from_when_it_was_given_and_then_asks() {
        let storage = MemoryStorage::default();
        let said = 1_797_249_600_000;
        store_age_answer(&storage, false, said);
        assert_eq!(gate_after(AgeSignal::None, &storage, said), Gate::Blocked);
        assert_eq!(
            gate_after(AgeSignal::None, &storage, said + NOT_OVER_18_MS - 1),
            Gate::Blocked
        );
        assert_eq!(
            gate_after(AgeSignal::None, &storage, said + NOT_OVER_18_MS),
            Gate::Asking
        );
        store_age_answer(&storage, true, said + NOT_OVER_18_MS);
        assert_eq!(
            gate_after(AgeSignal::None, &storage, said + 10 * NOT_OVER_18_MS),
            Gate::Open
        );
    }

    #[test]
    fn an_unreadable_no_dated_afresh_lifts_three_days_later() {
        let storage = MemoryStorage::default();
        storage.set(NOT_OVER_18_KEY, "not a date");
        let first = 1_797_249_600_000;
        assert_eq!(gate_after(AgeSignal::None, &storage, first), Gate::Blocked);
        assert_eq!(
            gate_after(AgeSignal::None, &storage, first + NOT_OVER_18_MS - 1),
            Gate::Blocked
        );
        assert_eq!(
            gate_after(AgeSignal::None, &storage, first + NOT_OVER_18_MS),
            Gate::Asking
        );
    }
}
