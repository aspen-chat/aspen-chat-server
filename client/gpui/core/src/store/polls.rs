//! Polls, with the caller's own votes and write-ins on them, which an anonymous poll's record
//! never says.

use super::RecordStore;
use super::topic::{Missing, Topic, Touched};
use aspen_wire::PollId;
use aspen_wire::message_enum::Poll;
use aspen_wire::message_enum::server_event::PollEvent;
use aspen_wire::poll::{OwnWriteIn, PollVote};
use std::collections::{BTreeSet, HashMap};

/// The options of a poll the caller chose, ascending.
pub type Options = BTreeSet<u32>;

static NO_OPTIONS: Options = BTreeSet::new();

impl RecordStore {
    /// Topic `Poll(id)`.
    pub fn poll(&self, id: PollId) -> Option<&Poll> {
        self.polls.get(&id)
    }

    /// Topic `Poll(id)`: the options the caller voted for on the poll.
    pub fn my_votes(&self, poll: PollId) -> &Options {
        self.my_votes.get(&poll).unwrap_or(&NO_OPTIONS)
    }

    /// Topic `Poll(id)`: the options the caller wrote in on the poll and still stand.
    pub fn my_write_ins(&self, poll: PollId) -> &Options {
        self.my_write_ins.get(&poll).unwrap_or(&NO_OPTIONS)
    }

    /// Holds a poll the caller just opened, unless the stream delivered it first, in which case
    /// the streamed copy may already carry votes and is kept.
    pub fn add_poll(&mut self, poll: Poll) {
        self.batch(|store| {
            if !store.polls.contains_key(&poll.id) {
                let id = poll.id;
                store.put_poll(poll);
                store.set_my_votes(id, Options::new());
            }
        });
    }

    /// Records the caller's own vote as cast or withdrawn. The tally itself arrives by event;
    /// this only tracks which options are theirs. A vote on a poll of one choice replaces the
    /// one it had.
    pub fn set_my_vote(&mut self, poll: PollId, option: u32, voted: bool) {
        self.batch(|store| {
            let current = store.my_votes(poll);
            if current.contains(&option) == voted {
                return;
            }
            let single = store
                .polls
                .get(&poll)
                .is_some_and(|held| !held.multiple_choice);
            let mut next = if voted && single {
                Options::new()
            } else {
                current.clone()
            };
            if voted {
                next.insert(option);
            } else {
                next.remove(&option);
            }
            store.set_my_votes(poll, next);
        });
    }

    /// Records that the caller's write-in at `option` was added or removed.
    pub fn set_my_write_in(&mut self, poll: PollId, option: u32, mine: bool) {
        self.batch(|store| {
            let written = store.my_write_ins.entry(poll).or_default();
            if mine {
                written.insert(option);
            } else {
                written.remove(&option);
            }
            store.touch(Topic::Poll(poll));
        });
    }

    /// Installs a poll as a request that changed it answered (closing it), as an `update` event
    /// naming every field would: in place of the one held, and nothing when none is.
    pub fn update_poll(&mut self, poll: Poll) {
        self.batch(|store| {
            let id = poll.id;
            store.touch_record(Touched::Poll(id));
            if store.polls.contains_key(&id) {
                store.put_poll(poll);
                store.forget_removed_write_ins(id);
            }
        });
    }

    pub(super) fn apply_poll(&mut self, event: PollEvent) {
        let write_ins_changed = matches!(
            &event,
            PollEvent::Update {
                write_ins: Some(_),
                ..
            }
        );
        match event {
            PollEvent::Create(poll) => {
                self.touch_record(Touched::Poll(poll.id));
                self.put_poll(poll);
            }
            update @ PollEvent::Update { id, .. } => {
                self.touch_record(Touched::Poll(id));
                if let Some(mut poll) = self.polls.get(&id).cloned() {
                    poll.merge(update);
                    self.put_poll(poll);
                    if write_ins_changed {
                        self.forget_removed_write_ins(id);
                    }
                }
            }
            PollEvent::Delete { id } => self.remove_poll(id),
        }
    }

    /// The caller's own votes and write-ins as they stand, from whichever of their devices
    /// changed them; what this one recorded of its own write is the same, so applying both is
    /// harmless.
    pub(super) fn put_own_votes(&mut self, poll: PollId, options: Vec<u32>, write_ins: Vec<u32>) {
        self.touch_record(Touched::Poll(poll));
        self.set_my_votes(poll, options.into_iter().collect());
        self.my_write_ins
            .insert(poll, write_ins.into_iter().collect());
        self.touch(Topic::Poll(poll));
    }

    pub(super) fn put_poll(&mut self, poll: Poll) {
        let id = poll.id;
        self.polls.insert(id, poll);
        self.missing.shift_remove(&Missing::Poll(id));
        self.touch(Topic::Poll(id));
    }

    fn set_my_votes(&mut self, poll: PollId, options: Options) {
        self.my_votes.insert(poll, options);
        self.touch(Topic::Poll(poll));
    }

    /// A poll the server ended, with its message or alone.
    pub(super) fn remove_poll(&mut self, id: PollId) {
        self.touch_record(Touched::Poll(id));
        self.forget_poll(id);
    }

    /// Forgets a poll with the caller's votes and write-ins on it, saying nothing of the server.
    pub(super) fn forget_poll(&mut self, id: PollId) {
        let poll = self.polls.remove(&id).is_some();
        let votes = self.my_votes.remove(&id).is_some();
        let written = self.my_write_ins.remove(&id).is_some();
        if poll || votes || written {
            self.touch(Topic::Poll(id));
        }
    }

    /// Drops the caller's votes and write-ins on answers the poll no longer offers, which anyone
    /// may have removed: a removed write-in keeps its index but loses its votes.
    fn forget_removed_write_ins(&mut self, id: PollId) {
        let Some(poll) = self.polls.get(&id) else {
            return;
        };
        let votes = still_offered(poll, self.my_votes(id));
        let written = still_offered(poll, self.my_write_ins(id));
        if let Some(votes) = votes {
            self.set_my_votes(id, votes);
        }
        if let Some(written) = written {
            self.my_write_ins.insert(id, written);
            self.touch(Topic::Poll(id));
        }
    }

    /// Installs the polls a read brought, and the caller's votes and write-ins on them, which
    /// come whole with the polls they are on: a poll with no vote listed is one they have not
    /// voted on. A poll the stream changed since the read began keeps what the stream gave.
    pub(super) fn install_polls(
        &mut self,
        polls: Option<Vec<Poll>>,
        votes: Option<Vec<PollVote>>,
        write_ins: Option<Vec<OwnWriteIn>>,
        since: Option<i64>,
    ) {
        let fresh: Vec<PollId> = polls
            .iter()
            .flatten()
            .map(|poll| poll.id)
            .filter(|id| self.fresh(Touched::Poll(*id), since))
            .collect();
        for poll in polls.into_iter().flatten() {
            if self.fresh(Touched::Poll(poll.id), since) {
                self.put_poll(poll);
            }
        }
        let Some(votes) = votes else {
            return;
        };
        let chosen = |store: &Self, picks: Vec<(PollId, u32)>| {
            let mut by_poll: HashMap<PollId, Options> =
                fresh.iter().map(|id| (*id, Options::new())).collect();
            let mut order: Vec<PollId> = fresh.clone();
            for (poll, option) in picks {
                if !by_poll.contains_key(&poll) {
                    if !store.fresh(Touched::Poll(poll), since) {
                        continue;
                    }
                    order.push(poll);
                }
                by_poll.entry(poll).or_default().insert(option);
            }
            order
                .into_iter()
                .filter_map(|poll| by_poll.remove(&poll).map(|options| (poll, options)))
                .collect::<Vec<_>>()
        };
        let votes = chosen(
            self,
            votes.into_iter().map(|v| (v.poll, v.option)).collect(),
        );
        for (poll, options) in votes {
            self.set_my_votes(poll, options);
        }
        let written = chosen(
            self,
            write_ins
                .into_iter()
                .flatten()
                .map(|w| (w.poll, w.option))
                .collect(),
        );
        for (poll, options) in written {
            self.my_write_ins.insert(poll, options);
            self.touch(Topic::Poll(poll));
        }
    }
}

/// `options` without those `poll` no longer offers, when it names any: answers past its own
/// options are write-ins, and one removed leaves its place empty.
fn still_offered(poll: &Poll, options: &Options) -> Option<Options> {
    let offered = poll.options.len();
    let removed = |option: &u32| {
        let option = *option as usize;
        option >= offered
            && poll
                .write_ins
                .get(option - offered)
                .is_none_or(Option::is_none)
    };
    options
        .iter()
        .any(removed)
        .then(|| options.iter().copied().filter(|o| !removed(o)).collect())
}
