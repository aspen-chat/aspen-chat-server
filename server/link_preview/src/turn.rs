//! Whose turn it is to fetch: a server's places for fetching, and each site's budget of the time
//! they spend.
//!
//! A server fetches at most [`PLACES`] pages or pictures at once. A site that answers slowly, or
//! not at all, would hold every place for as long as links to it kept being sent, so each site
//! ([`site`]: a registrable domain, by the Public Suffix List) has a budget of fetching time,
//! [`SITE_BUDGET`], an eighth of what the places give in a minute, refilled evenly over the minute.
//! Each fetch is charged the time it took, from taking its place. A link whose site has spent its
//! budget waits for it to refill holding no place, so links to every other site go on being
//! fetched, and takes a place only to fetch. Nothing waits past its deadline: a link whose turn
//! has not come by then goes without a preview.

use moka::sync::Cache;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::Instant;
use url::{Host, Url};

/// The most pages or pictures one server fetches at once. Each holds at most a page of
/// `fetch::MAX_METADATA_BYTES` or a picture of the server's limit on them, so this bounds the
/// memory fetching takes.
pub const PLACES: usize = 64;

/// The part of the places' time one site may spend.
const SITE_SHARE: u64 = 8;

/// How long a spent budget takes to refill.
const REFILL: Duration = Duration::from_secs(60);

/// The fetching time one site may spend in [`REFILL`]: [`PLACES`] x 60 s / [`SITE_SHARE`],
/// 480 s a minute.
pub const SITE_BUDGET: Duration =
    Duration::from_secs(REFILL.as_secs() * PLACES as u64 / SITE_SHARE);

/// How many sites' budgets are remembered. A site forgotten starts again with a whole budget, so
/// this is set well past the sites one server's messages link to in [`FORGET_AFTER`].
const MAX_SITES: u64 = 10_000;

/// How long a site's budget is remembered after its last fetch: long enough to refill from any
/// debt a fetch bounded by a deadline can leave, so forgetting it changes nothing.
const FORGET_AFTER: Duration = Duration::from_secs(2 * REFILL.as_secs());

/// The site `url` is charged to: its host's registrable domain (`www.example.co.uk` is
/// `example.co.uk`), so one site's many subdomains share one budget. A host that is itself a
/// public suffix, or an address, is a site of its own.
pub fn site(url: &Url) -> String {
    match url.host() {
        Some(Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.');
            psl::domain_str(domain).unwrap_or(domain).to_string()
        }
        Some(Host::Ipv4(address)) => address.to_string(),
        Some(Host::Ipv6(address)) => address.to_string(),
        None => String::new(),
    }
}

/// One site's budget: what is left of it as of `at`, which is below zero while the fetches
/// charged to it have taken more than it held.
#[derive(Debug)]
struct Budget {
    left_nanos: i128,
    at: Instant,
}

impl Budget {
    fn whole(now: Instant) -> Self {
        Self {
            left_nanos: SITE_BUDGET.as_nanos() as i128,
            at: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.at).as_nanos() as i128;
        let refilled = elapsed * SITE_BUDGET.as_nanos() as i128 / REFILL.as_nanos() as i128;
        self.left_nanos = (self.left_nanos + refilled).min(SITE_BUDGET.as_nanos() as i128);
        self.at = now;
    }

    /// Takes `reserved` from what is left while anything is, and otherwise answers how long
    /// until something is.
    fn reserve(&mut self, now: Instant, reserved: Duration) -> Result<(), Duration> {
        self.refill(now);
        if self.left_nanos > 0 {
            self.left_nanos -= reserved.as_nanos() as i128;
            return Ok(());
        }
        let owed =
            (1 - self.left_nanos) * REFILL.as_nanos() as i128 / SITE_BUDGET.as_nanos() as i128;
        Err(Duration::from_nanos(
            u64::try_from(owed + 1).unwrap_or(u64::MAX),
        ))
    }

    /// Gives back what was reserved and takes what was spent instead, never past a whole
    /// budget: what refilled while the reservation was out and was cut off then stays cut off,
    /// which errs towards less.
    fn settle(&mut self, now: Instant, reserved: Duration, spent: Duration) {
        self.refill(now);
        self.left_nanos = (self.left_nanos + reserved.as_nanos() as i128
            - spent.as_nanos() as i128)
            .min(SITE_BUDGET.as_nanos() as i128);
    }
}

/// The places of one server and the budgets of the sites it fetches from.
pub struct Turns {
    places: Semaphore,
    sites: Cache<String, Arc<Mutex<Budget>>>,
}

/// This server's [`Turns`], which every preview fetch takes a turn of.
pub fn turns() -> &'static Turns {
    static TURNS: OnceLock<Turns> = OnceLock::new();
    TURNS.get_or_init(|| Turns::new(PLACES))
}

impl Turns {
    fn new(places: usize) -> Self {
        Self {
            places: Semaphore::new(places),
            sites: Cache::builder()
                .max_capacity(MAX_SITES)
                .time_to_idle(FORGET_AFTER)
                .build(),
        }
    }

    /// A turn to fetch `url`: once its site has budget left, waiting for it holding no place,
    /// and then a place. `None` when either does not come by `deadline`, which is the most the
    /// fetch may then take: the site's budget holds that much for it until the turn ends.
    pub async fn take(&self, url: &Url, deadline: Instant) -> Option<Turn<'_>> {
        let budget = self.sites.get_with(site(url), || {
            Arc::new(Mutex::new(Budget::whole(Instant::now())))
        });
        let reserved = loop {
            let now = Instant::now();
            let reserved = deadline
                .checked_duration_since(now)
                .filter(|d| !d.is_zero())?;
            let wait = match lock(&budget).reserve(now, reserved) {
                Ok(()) => break reserved,
                Err(wait) => wait,
            };
            if wait >= reserved {
                return None;
            }
            tokio::time::sleep(wait).await;
        };
        let mut charge = Charge {
            budget,
            reserved,
            since: None,
        };
        let place = tokio::time::timeout_at(deadline, self.places.acquire())
            .await
            .ok()?
            .ok()?;
        charge.since = Some(Instant::now());
        Some(Turn {
            _place: place,
            charge: Some(charge),
        })
    }
}

fn lock(budget: &Mutex<Budget>) -> std::sync::MutexGuard<'_, Budget> {
    budget.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a turn holds of its site's budget, settled when dropped: the time since it took its
/// place, or nothing if it never took one.
struct Charge {
    budget: Arc<Mutex<Budget>>,
    reserved: Duration,
    since: Option<Instant>,
}

impl Drop for Charge {
    fn drop(&mut self) {
        let now = Instant::now();
        let spent = self
            .since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        lock(&self.budget).settle(now, self.reserved, spent);
    }
}

/// A place to fetch in, charged to its site until [`Turn::fetched`] or until it is dropped.
pub struct Turn<'a> {
    _place: SemaphorePermit<'a>,
    charge: Option<Charge>,
}

impl Turn<'_> {
    /// Ends the charge to the site, keeping the place, for work on what was fetched (storing a
    /// picture) that holds its bytes but waits on nothing of the site's.
    pub fn fetched(&mut self) {
        self.charge.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn a_site_is_its_registrable_domain() {
        for (link, expected) in [
            ("https://example.com/a", "example.com"),
            ("https://www.example.com/a", "example.com"),
            ("https://a.b.example.co.uk/", "example.co.uk"),
            ("https://example.com./", "example.com"),
            ("https://someone.github.io/", "someone.github.io"),
            ("https://github.io/", "github.io"),
            ("https://xn--bcher-kva.example/", "xn--bcher-kva.example"),
            (
                "https://www.xn--bcher-kva.example/",
                "xn--bcher-kva.example",
            ),
            ("https://bücher.example/", "xn--bcher-kva.example"),
            ("http://203.0.113.9/", "203.0.113.9"),
            ("http://[2001:db8::1]/", "2001:db8::1"),
        ] {
            assert_eq!(site(&url(link)), expected, "{link}");
        }
        assert_ne!(
            site(&url("https://a.example.com/")),
            site(&url("https://example.net/"))
        );
    }

    #[test]
    fn the_budget_is_an_eighth_of_the_places_minute() {
        assert_eq!(SITE_BUDGET, Duration::from_secs(480));
    }

    #[test]
    fn a_budget_refills_at_its_rate_and_no_further() {
        let start = Instant::now();
        let mut budget = Budget::whole(start);
        let all = SITE_BUDGET;
        budget.reserve(start, all).unwrap();
        budget.settle(start, all, all);
        let wait = budget.reserve(start, Duration::from_secs(1)).unwrap_err();
        assert!(wait <= Duration::from_millis(1), "{wait:?}");
        // An eighth of the places' time refills in step with the clock: a second's refill is
        // eight seconds of fetching.
        let later = start + Duration::from_secs(1);
        budget.refill(later);
        assert_eq!(budget.left_nanos, Duration::from_secs(8).as_nanos() as i128);
        budget.refill(later + REFILL * 10);
        assert_eq!(budget.left_nanos, SITE_BUDGET.as_nanos() as i128);
    }

    #[test]
    fn a_fetch_is_charged_what_it_took_not_what_was_reserved() {
        let start = Instant::now();
        let mut budget = Budget::whole(start);
        let reserved = Duration::from_secs(15);
        budget.reserve(start, reserved).unwrap();
        budget.settle(start, reserved, Duration::from_secs(2));
        assert_eq!(
            budget.left_nanos,
            (SITE_BUDGET - Duration::from_secs(2)).as_nanos() as i128
        );
    }

    #[test]
    fn a_spent_budget_says_how_long_until_it_refills() {
        let start = Instant::now();
        let mut budget = Budget::whole(start);
        budget.reserve(start, SITE_BUDGET).unwrap();
        // Sixteen seconds of debt is two seconds of refilling.
        budget.settle(start, SITE_BUDGET, SITE_BUDGET + Duration::from_secs(16));
        let wait = budget.reserve(start, Duration::from_secs(1)).unwrap_err();
        assert!(
            wait > Duration::from_secs(2) && wait < Duration::from_millis(2001),
            "{wait:?}"
        );
        assert!(budget.reserve(start + wait, Duration::from_secs(1)).is_ok());
    }

    /// Leaves `site`'s budget owing `debt`, as fetches taking more than it held would.
    fn owing(turns: &Turns, site_url: &Url, debt: Duration) {
        turns.sites.insert(
            site(site_url),
            Arc::new(Mutex::new(Budget {
                left_nanos: -(debt.as_nanos() as i128),
                at: Instant::now(),
            })),
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_spent_site_waits_without_a_place_while_others_fetch() {
        let turns = Turns::new(1);
        let slow = url("https://slow.example/");
        // Owing eight seconds is a second of refilling.
        owing(&turns, &slow, Duration::from_secs(8));
        let waiting = turns.take(&slow, Instant::now() + Duration::from_secs(15));
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut waiting)
                .await
                .is_err()
        );
        // It holds no place, so a link to another site takes the only one at once.
        let asked = Instant::now();
        let other = turns
            .take(
                &url("https://other.example/"),
                asked + Duration::from_secs(15),
            )
            .await;
        assert!(other.is_some());
        assert_eq!(Instant::now(), asked);
        drop(other);
        assert!(waiting.await.is_some());
        assert!(Instant::now() - asked <= Duration::from_millis(501));
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_whose_turn_cannot_come_in_time_is_turned_away_at_once() {
        let turns = Turns::new(1);
        let slow = url("https://slow.example/");
        owing(&turns, &slow, Duration::from_secs(80));
        let asked = Instant::now();
        assert!(
            turns
                .take(&slow, asked + Duration::from_secs(5))
                .await
                .is_none()
        );
        assert_eq!(Instant::now(), asked);
        // With ten seconds' refilling to go, a deadline past that is waited for.
        assert!(
            turns
                .take(&slow, asked + Duration::from_secs(15))
                .await
                .is_some()
        );
        assert!(Instant::now() - asked >= Duration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_is_charged_the_time_it_fetched_for() {
        let turns = Turns::new(1);
        let site_a = url("https://a.example/");
        let left = || {
            let budget = turns.sites.get(&site(&site_a)).unwrap();
            let mut budget = lock(&budget);
            budget.refill(Instant::now());
            Duration::from_nanos(budget.left_nanos as u64)
        };
        // Low enough that refilling never reaches a whole budget here.
        owing(&turns, &site_a, Duration::ZERO);
        lock(&turns.sites.get(&site(&site_a)).unwrap()).left_nanos = 1;
        let mut held = turns
            .take(&site_a, Instant::now() + Duration::from_secs(15))
            .await
            .unwrap();
        // A link whose turn does not come by its deadline is charged nothing.
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(turns.take(&site_a, deadline).await.is_none());
        held.fetched();
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(held);
        // Seven seconds have refilled 56; the turn fetched for two of them, and kept its place
        // five more without being charged.
        assert_eq!(left(), Duration::from_secs(54) + Duration::from_nanos(1));
    }
}
