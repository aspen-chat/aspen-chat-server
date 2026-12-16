//! Calls: each voice channel's or DM's session, who is in it and whether they speak, and who it
//! rings; and whose presence is worth following, which calls add to.

use super::RecordStore;
use super::topic::{Topic, Touched};
use aspen_wire::message_enum::server_event::{
    VoiceParticipantEvent, VoiceRingEvent, VoiceSessionEvent,
};
use aspen_wire::message_enum::{VoiceParticipant, VoiceRing, VoiceSession};
use aspen_wire::{ChannelId, CommunityId, UserId, VoiceSessionId};
use chrono::{DateTime, Utc};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use std::collections::HashMap;

/// Someone in a call, as the stream last told of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceParticipantState {
    pub user: UserId,
    pub session: VoiceSessionId,
    pub channel: ChannelId,
    pub joined_at: DateTime<Utc>,
    pub muted: bool,
    pub sharing_screen: bool,
    pub deafened: bool,
    /// On hold: a phone call has their device, and nothing of theirs reaches the call, nor
    /// anything of the call them. `muted` and `deafened` are their own choices beside it.
    pub held: bool,
    pub speaking: bool,
    /// When they last started speaking, by the store's clock; `None` if never seen speaking.
    pub last_spoke_at: Option<i64>,
}

impl VoiceParticipantState {
    /// Sets whether they speak, noting `now` as when they last began if this starts them;
    /// answers whether it changed.
    fn set_speaking(&mut self, speaking: bool, now: i64) -> bool {
        let changed = self.speaking != speaking;
        if changed && speaking {
            self.last_spoke_at = Some(now);
        }
        self.speaking = speaking;
        changed
    }
}

/// A channel's call, or none.
#[derive(Debug, Clone, Serialize)]
pub struct ChannelVoice<'a> {
    pub session: Option<&'a VoiceSession>,
    /// In the order they joined.
    pub participants: Vec<&'a VoiceParticipantState>,
    /// Who a DM's call is ringing. A ring ends at its `until` with no event, so these include
    /// rings that have run out; readers compare `until` with the clock.
    pub rings: Vec<&'a VoiceRing>,
}

/// Each session's participants, by user.
pub(super) type Participants = IndexMap<UserId, VoiceParticipantState>;

impl RecordStore {
    /// Topic `Voice(channel)`: the call on the channel and who is in it.
    pub fn channel_voice(&self, channel: ChannelId) -> ChannelVoice<'_> {
        let Some(session) = self
            .voice_sessions
            .values()
            .find(|session| session.channel == channel)
        else {
            return ChannelVoice {
                session: None,
                participants: Vec::new(),
                rings: Vec::new(),
            };
        };
        let mut participants: Vec<&VoiceParticipantState> = self
            .voice_participants
            .get(&session.id)
            .map(|participants| participants.values().collect())
            .unwrap_or_default();
        participants.sort_by_key(|participant| participant.joined_at);
        let rings = self
            .voice_rings
            .get(&session.id)
            .map(|rings| rings.values().collect())
            .unwrap_or_default();
        ChannelVoice {
            session: Some(session),
            participants,
            rings,
        }
    }

    /// Topic `Rings`: the calls ringing the caller, in DMs and group DMs, including rings that
    /// have run out by the clock (see `ChannelVoice::rings`).
    pub fn my_rings(&self) -> Vec<&VoiceRing> {
        let Some(me) = self.my_user_id else {
            return Vec::new();
        };
        self.voice_rings
            .values()
            .flat_map(|rings| rings.values())
            .filter(|ring| ring.user == me)
            .collect()
    }

    pub(super) fn apply_voice_session(&mut self, event: VoiceSessionEvent) {
        self.touch_record(Touched::Voice(match &event {
            VoiceSessionEvent::Create(session) => session.id,
            VoiceSessionEvent::Delete { id } => *id,
        }));
        match event {
            VoiceSessionEvent::Create(session) => self.put_voice_session(session),
            VoiceSessionEvent::Delete { id } => self.remove_voice_session(id),
        }
    }

    pub(super) fn apply_voice_ring(&mut self, event: VoiceRingEvent) {
        self.touch_record(Touched::Voice(match &event {
            VoiceRingEvent::Create(ring) => ring.session,
            VoiceRingEvent::Delete { session, .. } => *session,
        }));
        match event {
            VoiceRingEvent::Create(ring) => self.put_voice_ring(ring),
            VoiceRingEvent::Delete { session, user } => self.remove_voice_ring(session, user),
        }
    }

    pub(super) fn apply_voice_participant(&mut self, event: VoiceParticipantEvent) {
        self.touch_record(Touched::Voice(match &event {
            VoiceParticipantEvent::Create(participant) => participant.session,
            VoiceParticipantEvent::Update { session, .. }
            | VoiceParticipantEvent::Delete { session, .. } => *session,
        }));
        match event {
            VoiceParticipantEvent::Create(participant) => self.put_voice_participant(participant),
            VoiceParticipantEvent::Update {
                session,
                user,
                muted,
                deafened,
                sharing_screen,
                held,
                speaking,
            } => {
                let now = (self.now)();
                if let Some(current) = self
                    .voice_participants
                    .get_mut(&session)
                    .and_then(|participants| participants.get_mut(&user))
                {
                    current.muted = muted.unwrap_or(current.muted);
                    current.deafened = deafened.unwrap_or(current.deafened);
                    current.sharing_screen = sharing_screen.unwrap_or(current.sharing_screen);
                    current.held = held.unwrap_or(current.held);
                    if let Some(speaking) = speaking {
                        current.set_speaking(speaking, now);
                    }
                    let channel = current.channel;
                    self.touch(Topic::Voice(channel));
                }
            }
            VoiceParticipantEvent::Delete { session, user } => {
                if let Some(participant) = self
                    .voice_participants
                    .get_mut(&session)
                    .and_then(|participants| participants.shift_remove(&user))
                {
                    self.touch(Topic::Voice(participant.channel));
                }
            }
        }
    }

    /// Someone in the call on `channel` began or stopped speaking. A deployment that carries
    /// `speaking` in the participant record sends its `update` just before, which leaves this
    /// nothing to change; one that predates it tells of speaking by this alone.
    pub(super) fn voice_speaking(&mut self, channel: ChannelId, user: UserId, speaking: bool) {
        let now = (self.now)();
        let Some(session) = self
            .voice_sessions
            .values()
            .find(|session| session.channel == channel)
            .map(|session| session.id)
        else {
            return;
        };
        self.touch_record(Touched::Voice(session));
        if let Some(current) = self
            .voice_participants
            .get_mut(&session)
            .and_then(|participants| participants.get_mut(&user))
            && current.set_speaking(speaking, now)
        {
            self.touch(Topic::Voice(channel));
        }
    }

    pub(super) fn put_voice_session(&mut self, session: VoiceSession) {
        let (id, channel) = (session.id, session.channel);
        self.voice_sessions.insert(id, session);
        self.voice_participants.entry(id).or_default();
        self.touch(Topic::Voice(channel));
    }

    /// Ends a call, and with it who was in it and whom it rang, which go too when the call
    /// itself was never held (its creation missed), so a ring cannot outlast its call.
    pub(super) fn remove_voice_session(&mut self, id: VoiceSessionId) {
        let session = self.voice_sessions.shift_remove(&id);
        self.voice_participants.remove(&id);
        if self.voice_rings.remove(&id).is_some() {
            self.touch(Topic::Rings);
        }
        if let Some(session) = session {
            self.touch(Topic::Voice(session.channel));
        }
    }

    /// Ends the calls on a channel removed.
    pub(super) fn remove_channel_voice(&mut self, channel: ChannelId) {
        let ended: Vec<VoiceSessionId> = self
            .voice_sessions
            .values()
            .filter(|session| session.channel == channel)
            .map(|session| session.id)
            .collect();
        for id in ended {
            self.remove_voice_session(id);
        }
    }

    pub(super) fn put_voice_ring(&mut self, ring: VoiceRing) {
        let channel = ring.channel;
        self.voice_rings
            .entry(ring.session)
            .or_default()
            .insert(ring.user, ring);
        self.touch(Topic::Voice(channel));
        self.touch(Topic::Rings);
    }

    fn remove_voice_ring(&mut self, session: VoiceSessionId, user: UserId) {
        if let Some(ring) = self
            .voice_rings
            .get_mut(&session)
            .and_then(|rings| rings.shift_remove(&user))
        {
            self.touch(Topic::Voice(ring.channel));
            self.touch(Topic::Rings);
        }
    }

    /// Holds someone in a call as the stream or a read told of them, keeping when they last
    /// began speaking from the participant held before, if any.
    pub(super) fn put_voice_participant(&mut self, participant: VoiceParticipant) {
        let VoiceParticipant {
            session,
            user,
            channel,
            joined_at,
            muted,
            deafened,
            sharing_screen,
            held,
            speaking,
        } = participant;
        let now = (self.now)();
        let participants = self.voice_participants.entry(session).or_default();
        let mut state = VoiceParticipantState {
            user,
            session,
            channel,
            joined_at,
            muted,
            sharing_screen,
            deafened,
            held,
            speaking: false,
            last_spoke_at: None,
        };
        if let Some(current) = participants.get(&user) {
            state.speaking = current.speaking;
            state.last_spoke_at = current.last_spoke_at;
        }
        state.set_speaking(speaking, now);
        participants.insert(user, state);
        self.touch(Topic::Voice(channel));
    }

    /// Forgets every call, which a bootstrap reads again with the communities: anything it does
    /// not bring is over.
    pub(super) fn forget_voice(&mut self) {
        for session in std::mem::take(&mut self.voice_sessions).into_values() {
            self.touch(Topic::Voice(session.channel));
        }
        self.voice_participants.clear();
        self.voice_rings.clear();
        self.touch(Topic::Rings);
    }

    /// Installs the calls a read brought, each but those the stream changed since the read was
    /// sent at `since` (as `ingest` judges). A read that brings participants, or rings, brings all
    /// of them for the sessions it brings.
    pub(super) fn install_voice(
        &mut self,
        sessions: Option<Vec<VoiceSession>>,
        participants: Option<Vec<VoiceParticipant>>,
        rings: Option<Vec<VoiceRing>>,
        since: Option<i64>,
    ) {
        let sessions: Vec<VoiceSession> = sessions
            .unwrap_or_default()
            .into_iter()
            .filter(|session| self.fresh(Touched::Voice(session.id), since))
            .collect();
        let read: Vec<(VoiceSessionId, ChannelId)> = sessions
            .iter()
            .map(|session| (session.id, session.channel))
            .collect();
        for session in sessions {
            self.put_voice_session(session);
        }
        if let Some(participants) = participants {
            let participants: Vec<VoiceParticipant> = participants
                .into_iter()
                .filter(|participant| self.fresh(Touched::Voice(participant.session), since))
                .collect();
            // When someone last began speaking is the store's own, so a read keeps it for each
            // participant it still brings, laid back before the read's participant goes over it.
            let mut before: HashMap<VoiceSessionId, Participants> = read
                .iter()
                .filter_map(|(id, _)| {
                    self.voice_participants
                        .insert(*id, IndexMap::new())
                        .map(|held| (*id, held))
                })
                .collect();
            for participant in participants {
                let (session, user) = (participant.session, participant.user);
                if let Some(held) = before
                    .get_mut(&session)
                    .and_then(|held| held.shift_remove(&user))
                {
                    self.voice_participants
                        .entry(session)
                        .or_default()
                        .insert(user, held);
                }
                self.put_voice_participant(participant);
            }
            for (_, channel) in &read {
                self.touch(Topic::Voice(*channel));
            }
        }
        if let Some(rings) = rings {
            for (id, _) in &read {
                self.voice_rings.insert(*id, IndexMap::new());
            }
            for ring in rings {
                if self.fresh(Touched::Voice(ring.session), since) {
                    self.put_voice_ring(ring);
                }
            }
            self.touch(Topic::Rings);
        }
    }

    // Whose presence to follow

    /// The users whose presence to watch on the event stream, at most `limit`, the most wanted
    /// first: the caller, whose own is shown in the user bar, everyone in a call, the members
    /// shown for the `focus` communities (those on screen), then those of every other community.
    pub fn presence_watch_list(&self, focus: &[CommunityId], limit: usize) -> Vec<UserId> {
        let mut ids: IndexSet<UserId> = self.my_user_id.into_iter().collect();
        let communities: Vec<CommunityId> = self
            .communities()
            .iter()
            .map(|community| community.id)
            .collect();
        for community in &communities {
            self.add_callers(&mut ids, *community);
        }
        let (focused, rest): (Vec<CommunityId>, Vec<CommunityId>) = communities
            .into_iter()
            .partition(|community| focus.contains(community));
        for community in focused.into_iter().chain(rest) {
            if ids.len() >= limit {
                break;
            }
            ids.extend(self.member_ids(community));
        }
        ids.into_iter().take(limit).collect()
    }

    /// The users whose presence is worth asking for: the caller, whose own is shown in the user
    /// bar, the members shown for every community the caller is in, and everyone in a call.
    pub fn presence_candidates(&self) -> Vec<UserId> {
        let mut ids: IndexSet<UserId> = self.my_user_id.into_iter().collect();
        for community in self.communities() {
            ids.extend(self.member_ids(community.id));
            self.add_callers(&mut ids, community.id);
        }
        ids.into_iter().collect()
    }

    /// Adds everyone in a call in one of the community's channels.
    fn add_callers(&self, ids: &mut IndexSet<UserId>, community: CommunityId) {
        for channel in self.channels(community) {
            ids.extend(
                self.channel_voice(channel.id)
                    .participants
                    .iter()
                    .map(|participant| participant.user),
            );
        }
    }
}
