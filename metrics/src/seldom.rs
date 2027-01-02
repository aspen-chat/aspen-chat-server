//! Logging what can happen once for each thing anyone sends, without a line for each.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Counts occurrences of one thing and says when to log it: at the first, then at most once every
/// `every`, with how many there were since it last said so. Shared by the threads that count.
pub struct Seldom {
    every: u64,
    /// Seconds since the Unix epoch of the last answer to log; 0 before the first.
    last: AtomicU64,
    since: AtomicU64,
}

impl Seldom {
    pub const fn new(every: Duration) -> Self {
        Self {
            every: every.as_secs(),
            last: AtomicU64::new(0),
            since: AtomicU64::new(0),
        }
    }

    /// Counts one, and gives how many were counted since it last gave a number, this one
    /// included, when it is time to log.
    pub fn count(&self) -> Option<u64> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.count_at(now)
    }

    fn count_at(&self, now: u64) -> Option<u64> {
        self.since.fetch_add(1, Ordering::Relaxed);
        let last = self.last.load(Ordering::Relaxed);
        let due = last == 0 || now >= last.saturating_add(self.every);
        (due && self
            .last
            .compare_exchange(last, now.max(1), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok())
        .then(|| self.since.swap(0, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_is_told_then_one_answer_an_interval_with_the_count_between() {
        let seldom = Seldom::new(Duration::from_secs(60));
        assert_eq!(seldom.count_at(1000), Some(1));
        for now in 1000..1060 {
            assert_eq!(seldom.count_at(now), None);
        }
        assert_eq!(seldom.count_at(1060), Some(61));
        assert_eq!(seldom.count_at(1061), None);
        assert_eq!(seldom.count_at(1119), None);
        assert_eq!(seldom.count_at(1120), Some(3));
    }
}
