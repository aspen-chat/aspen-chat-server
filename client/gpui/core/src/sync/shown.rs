//! What a view shows, told to the store so it never lets go of it past a bound
//! (`RecordStore::subscribe`): a channel's window while its list is drawn, a message drawn by id
//! outside any window while something draws it.

use super::{Inner, Sync};
use crate::store::Topic;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

/// One subscription to a topic, ended when it drops.
#[must_use = "the topic is shown only while this is held"]
pub struct Shown {
    sync: Weak<Inner>,
    topic: Topic,
}

impl Drop for Shown {
    /// Ends the subscription. Never dropped while the store is borrowed, as no view holds a
    /// borrow of it across its own changes.
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            inner.store.borrow_mut().unsubscribe(&self.topic);
        }
    }
}

impl Sync {
    /// Notes that something shows `topic` until the returned subscription drops. A window whose
    /// reactions a block changed while nothing showed it has them read again.
    pub fn show(&self, topic: Topic) -> Shown {
        self.0.store.borrow_mut().subscribe(topic.clone());
        if let Topic::Messages(channel) = topic {
            self.window_shown(channel);
        }
        Shown {
            sync: Rc::downgrade(&self.0),
            topic,
        }
    }
}

/// The topics one view shows, followed as what it draws changes: each call to
/// [`ShownSet::settle`] subscribes to the topics new to it and ends the subscriptions to those it
/// no longer names. Everything it holds is let go of when it drops.
pub struct ShownSet {
    sync: Sync,
    held: HashMap<Topic, Shown>,
}

impl ShownSet {
    pub fn new(sync: Sync) -> Self {
        ShownSet {
            sync,
            held: HashMap::new(),
        }
    }

    /// Shows exactly `topics` from now on. A topic held before and named again keeps its
    /// subscription, so nothing it protects is let go of between the two.
    pub fn settle(&mut self, topics: impl IntoIterator<Item = Topic>) {
        let wanted: HashSet<Topic> = topics.into_iter().collect();
        self.held.retain(|topic, _| wanted.contains(topic));
        for topic in wanted {
            if !self.held.contains_key(&topic) {
                let shown = self.sync.show(topic.clone());
                self.held.insert(topic, shown);
            }
        }
    }

    pub fn shows(&self, topic: &Topic) -> bool {
        self.held.contains_key(topic)
    }
}
