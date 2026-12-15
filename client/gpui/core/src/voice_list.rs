//! Who of a call is shown: listed under its voice channel, and tiled on the call screen. A call
//! may hold hundreds, so past a limit the people actually talking are kept in view. The
//! TypeScript client's `voiceList.ts`; `spec/voice_list_vectors.json` holds both to the same
//! cases.

use crate::store::VoiceParticipantState;
use std::cmp::Ordering;
use std::collections::HashSet;

/// The most people listed under a voice channel.
pub const VOICE_LIST_LIMIT: usize = 15;

/// The most people the call screen draws a tile for: a tile holds a person's controls and, once
/// cameras show, a camera's picture.
pub const CALL_TILES_LIMIT: usize = 24;

/// Who to list under a voice channel: everyone, in the order given (the order they joined),
/// while there are no more than `limit`; past that, the `limit` who spoke most recently, those
/// who never spoke last by when they joined, so the people talking stay in view.
pub fn visible_participants<'a>(
    participants: &[&'a VoiceParticipantState],
    limit: usize,
) -> Vec<&'a VoiceParticipantState> {
    let mut shown = participants.to_vec();
    if shown.len() > limit {
        shown.sort_by(|a, b| latest_spoken(a, b).then_with(|| join_order(a, b)));
        shown.truncate(limit);
    }
    shown
}

/// Who the call screen tiles: everyone while there are no more than `limit`; past that, those
/// whose camera is watched (`watched`), then [`visible_participants`] of the rest, `limit` in
/// all. Either way in the order given, so a tile keeps its place for as long as it is drawn.
pub fn tiled_participants<'a>(
    participants: &[&'a VoiceParticipantState],
    watched: impl Fn(&VoiceParticipantState) -> bool,
    limit: usize,
) -> Vec<&'a VoiceParticipantState> {
    if participants.len() <= limit {
        return participants.to_vec();
    }
    let mut shown: HashSet<_> = participants
        .iter()
        .filter(|participant| watched(participant))
        .take(limit)
        .map(|participant| participant.user)
        .collect();
    let rest: Vec<_> = participants
        .iter()
        .copied()
        .filter(|participant| !shown.contains(&participant.user))
        .collect();
    shown.extend(
        visible_participants(&rest, limit - shown.len())
            .into_iter()
            .map(|participant| participant.user),
    );
    participants
        .iter()
        .copied()
        .filter(|participant| shown.contains(&participant.user))
        .collect()
}

/// The most recent speaker first; those who never spoke after everyone who did.
fn latest_spoken(a: &VoiceParticipantState, b: &VoiceParticipantState) -> Ordering {
    match (a.last_spoke_at, b.last_spoke_at) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Who joined first, then by user id, so two who joined at one moment keep one order.
fn join_order(a: &VoiceParticipantState, b: &VoiceParticipantState) -> Ordering {
    a.joined_at
        .cmp(&b.joined_at)
        .then_with(|| a.user.cmp(&b.user))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::{ChannelId, UserId, VoiceSessionId};
    use chrono::{DateTime, Utc};
    use serde::Deserialize;
    use uuid::Uuid;

    #[derive(Deserialize)]
    struct Vectors {
        visible: Vec<Case>,
        tiled: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        name: String,
        limit: usize,
        #[serde(default)]
        watched: Vec<Uuid>,
        participants: Vec<Person>,
        shown: Vec<Uuid>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Person {
        user: Uuid,
        joined_at: DateTime<Utc>,
        last_spoke_at: Option<i64>,
    }

    fn state(person: &Person) -> VoiceParticipantState {
        VoiceParticipantState {
            user: UserId(person.user),
            session: VoiceSessionId(Uuid::nil()),
            channel: ChannelId(Uuid::nil()),
            joined_at: person.joined_at,
            muted: false,
            sharing_screen: false,
            deafened: false,
            held: false,
            speaking: false,
            last_spoke_at: person.last_spoke_at,
        }
    }

    fn users(shown: Vec<&VoiceParticipantState>) -> Vec<Uuid> {
        shown
            .into_iter()
            .map(|participant| participant.user.0)
            .collect()
    }

    #[test]
    fn choices_pass_the_vectors_the_typescript_client_passes() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/voice_list_vectors.json")).unwrap();
        assert!(!vectors.visible.is_empty() && !vectors.tiled.is_empty());
        for case in vectors.visible {
            let held: Vec<_> = case.participants.iter().map(state).collect();
            let participants: Vec<_> = held.iter().collect();
            let shown = visible_participants(&participants, case.limit);
            assert_eq!(users(shown), case.shown, "visible: {}", case.name);
        }
        for case in vectors.tiled {
            let held: Vec<_> = case.participants.iter().map(state).collect();
            let participants: Vec<_> = held.iter().collect();
            let watched =
                |participant: &VoiceParticipantState| case.watched.contains(&participant.user.0);
            let shown = tiled_participants(&participants, watched, case.limit);
            assert_eq!(users(shown), case.shown, "tiled: {}", case.name);
        }
    }
}
