//! When a sender captured what it sends, on its own clock: the line through its recent sender
//! reports, each of which pairs a time on that clock with the RTP time of the same instant.
//!
//! One report alone also gives a capture time, counted on from it at the codec's nominal rate,
//! but each report carries the sender's error in pairing the two. Chromium's microphone reports
//! scatter by up to ±9 ms from one to the next (its screen's sound and its pictures by under
//! 1 ms), so stamping by the latest report alone moves every packet of the next five seconds by
//! that report's error, and a receiver, which synchronises by what this server stamps, sees the
//! sound jump against the picture with each report. A receiver connected straight to the sender
//! fits a line through its last 20 reports and averages the scatter away (libwebrtc's
//! `RtpToNtpEstimator`); this does the same, so a stream forwarded here keeps timing as good as
//! a direct one.

use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

/// How many reports the line is fitted through: libwebrtc's own, about 100 s of a microphone's
/// reports and 6 to 20 s of a camera's.
const REPORTS: usize = 20;

/// The furthest the fitted rate may stray from the nominal one: far beyond any real clock (a
/// crystal's error is in the tens of parts per million), so it only refuses a fit made of reports
/// that do not belong to one stream.
const MAX_RATE_ERROR: f64 = 0.01;

/// How far a new report may fall from where the reports before it say it should before they
/// are taken for another stream's (a sender that restarted its encoder, with a new RTP origin)
/// and dropped.
const MAX_JUMP: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq)]
struct Report {
    /// Seconds after the first report kept.
    at: f64,
    /// The RTP time, unwrapped from the first report kept.
    rtp: i64,
}

/// The reports of one stream (one SSRC; `reset` when it changes), kept to fit its clock.
pub struct SenderClock {
    nominal: f64,
    /// The first report kept: its time on the sender's clock and its RTP time.
    origin: Option<(SystemTime, u32)>,
    reports: VecDeque<Report>,
    /// The latest report as it came, to tell a new one from the same one again: str0m hands
    /// every packet the latest report of its stream.
    latest: Option<(SystemTime, u32)>,
}

impl SenderClock {
    /// For a stream whose RTP clock runs at `rate` ticks a second.
    pub fn new(rate: u32) -> Self {
        Self {
            nominal: f64::from(rate),
            origin: None,
            reports: VecDeque::with_capacity(REPORTS),
            latest: None,
        }
    }

    pub fn reset(&mut self) {
        self.origin = None;
        self.reports.clear();
        self.latest = None;
    }

    /// Takes a sender report's pairing of `ntp` with `rtp`, once.
    pub fn report(&mut self, ntp: SystemTime, rtp: u32) {
        if self.latest == Some((ntp, rtp)) {
            return;
        }
        self.latest = Some((ntp, rtp));
        let Some((origin_ntp, origin_rtp)) = self.origin else {
            self.start(ntp, rtp);
            return;
        };
        let at = seconds_between(origin_ntp, ntp);
        let Some(last) = self.reports.back().copied() else {
            self.start(ntp, rtp);
            return;
        };
        let rtp = last.rtp + i64::from(rtp.wrapping_sub(rtp_of(origin_rtp, last.rtp)) as i32);
        let report = Report { at, rtp };
        // A report from no later than the last one kept says nothing new of the rate.
        if report.at <= last.at {
            return;
        }
        let expected = self.at_of(report.rtp);
        if (expected - report.at).abs() > MAX_JUMP.as_secs_f64() {
            self.start(ntp, rtp_of(origin_rtp, report.rtp));
            return;
        }
        if self.reports.len() == REPORTS {
            self.reports.pop_front();
        }
        self.reports.push_back(report);
    }

    /// When the sample at RTP time `rtp` was captured, on the sender's clock; `None` before the
    /// stream's first report.
    pub fn sent_at(&self, rtp: u32) -> Option<SystemTime> {
        let (origin_ntp, origin_rtp) = self.origin?;
        let last = self.reports.back()?;
        // The packet is within half the RTP range of the latest report either way.
        let unwrapped = last.rtp + i64::from(rtp.wrapping_sub(rtp_of(origin_rtp, last.rtp)) as i32);
        let at = self.at_of(unwrapped);
        Some(if at >= 0.0 {
            origin_ntp + Duration::from_secs_f64(at)
        } else {
            origin_ntp - Duration::from_secs_f64(-at)
        })
    }

    fn start(&mut self, ntp: SystemTime, rtp: u32) {
        self.origin = Some((ntp, rtp));
        self.reports.clear();
        self.reports.push_back(Report { at: 0.0, rtp: 0 });
    }

    /// Seconds after the origin at which the sender's clock read `rtp`: on the line fitted
    /// through the reports kept, or, with one report or a fit too far from the nominal rate,
    /// counted on from the latest report at the nominal rate.
    fn at_of(&self, rtp: i64) -> f64 {
        let Some(last) = self.reports.back() else {
            return 0.0;
        };
        if let Some((mean_at, mean_rtp, rate)) = self.fit() {
            mean_at + (rtp as f64 - mean_rtp) / rate
        } else {
            last.at + (rtp - last.rtp) as f64 / self.nominal
        }
    }

    /// The least-squares line through the reports kept: the mean report's time and RTP time, and
    /// the slope, the rate the sender's RTP clock runs at against its own clock. `None` with
    /// fewer than two reports or a rate further from the nominal one than `MAX_RATE_ERROR`.
    fn fit(&self) -> Option<(f64, f64, f64)> {
        if self.reports.len() < 2 {
            return None;
        }
        let n = self.reports.len() as f64;
        let mean_at = self.reports.iter().map(|r| r.at).sum::<f64>() / n;
        let mean_rtp = self.reports.iter().map(|r| r.rtp as f64).sum::<f64>() / n;
        let (mut covariance, mut variance) = (0.0, 0.0);
        for r in &self.reports {
            let dt = r.at - mean_at;
            covariance += dt * (r.rtp as f64 - mean_rtp);
            variance += dt * dt;
        }
        if variance <= 0.0 {
            return None;
        }
        let rate = covariance / variance;
        ((rate / self.nominal - 1.0).abs() <= MAX_RATE_ERROR).then_some((mean_at, mean_rtp, rate))
    }
}

/// The RTP time `unwrapped` ticks after `origin`, as the sender wrote it.
fn rtp_of(origin: u32, unwrapped: i64) -> u32 {
    origin.wrapping_add(unwrapped as u32)
}

fn seconds_between(from: SystemTime, to: SystemTime) -> f64 {
    match to.duration_since(from) {
        Ok(later) => later.as_secs_f64(),
        Err(earlier) => -earlier.duration().as_secs_f64(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn t0() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    fn after(seconds: f64) -> SystemTime {
        if seconds >= 0.0 {
            t0() + Duration::from_secs_f64(seconds)
        } else {
            t0() - Duration::from_secs_f64(-seconds)
        }
    }

    /// The RTP time of `seconds` after `t0` on a clock starting at `origin` and running at `rate`.
    fn rtp(origin: u32, rate: f64, seconds: f64) -> u32 {
        origin.wrapping_add((seconds * rate).round() as i64 as u32)
    }

    fn millis_between(a: SystemTime, b: SystemTime) -> f64 {
        seconds_between(a, b) * 1000.0
    }

    #[test]
    fn nothing_is_known_before_the_first_report() {
        assert_eq!(SenderClock::new(RATE).sent_at(1234), None);
    }

    #[test]
    fn one_report_counts_on_at_the_nominal_rate_either_way() {
        let mut clock = SenderClock::new(RATE);
        clock.report(t0(), 1_000_000);
        let later = clock.sent_at(1_000_000 + 48_000).unwrap();
        assert!(millis_between(after(1.0), later).abs() < 0.001);
        let earlier = clock.sent_at(1_000_000 - 24_000).unwrap();
        assert!(millis_between(after(-0.5), earlier).abs() < 0.001);
    }

    /// The case that made this: reports every 5 s, each pairing off by up to ±9 ms. Stamped by
    /// the latest alone a packet is as far off as its report; on the line, the scatter averages
    /// out.
    #[test]
    fn scattered_reports_average_out() {
        let mut clock = SenderClock::new(RATE);
        let scatter = [
            9.0, -8.0, 7.0, -9.0, 3.0, 8.0, -6.0, -9.0, 5.0, 0.0, -4.0, 9.0,
        ];
        let mut worst_latest: f64 = 0.0;
        for (i, error_ms) in scatter.iter().cycle().take(40).enumerate() {
            let at = i as f64 * 5.0;
            // The report says the RTP time of `at` is that of `at` shifted by its error.
            clock.report(after(at), rtp(7, 48_000.0, at + error_ms / 1000.0));
            worst_latest = worst_latest.max(error_ms.abs());
        }
        let now = 39.0 * 5.0 + 2.5;
        let stamped = clock.sent_at(rtp(7, 48_000.0, now)).unwrap();
        let off = millis_between(after(now), stamped).abs();
        assert!(
            off < 3.0,
            "{off} ms off, against up to {worst_latest} ms by one report"
        );
    }

    #[test]
    fn a_clock_running_off_its_nominal_rate_is_followed() {
        let mut clock = SenderClock::new(RATE);
        // 0.2 % fast: 9.6 ms a 5 s stretch that counting at the nominal rate would gather.
        let rate = 48_096.0;
        for i in 0..20 {
            let at = f64::from(i) * 5.0;
            clock.report(after(at), rtp(0, rate, at));
        }
        let now = 19.0 * 5.0 + 4.9;
        let stamped = clock.sent_at(rtp(0, rate, now)).unwrap();
        assert!(millis_between(after(now), stamped).abs() < 0.1);
    }

    #[test]
    fn the_rtp_time_wraps_without_a_jump() {
        let mut clock = SenderClock::new(RATE);
        let origin = u32::MAX - 100_000;
        for i in 0..10 {
            let at = f64::from(i);
            clock.report(after(at), rtp(origin, 48_000.0, at));
        }
        let stamped = clock.sent_at(rtp(origin, 48_000.0, 9.5)).unwrap();
        assert!(millis_between(after(9.5), stamped).abs() < 0.1);
    }

    #[test]
    fn the_same_report_again_and_an_older_one_change_nothing() {
        let mut clock = SenderClock::new(RATE);
        clock.report(t0(), 0);
        clock.report(after(5.0), rtp(0, 48_000.0, 5.0));
        clock.report(after(5.0), rtp(0, 48_000.0, 5.0));
        clock.report(after(2.0), rtp(0, 48_000.0, 2.0 + 0.05));
        assert_eq!(clock.reports.len(), 2);
    }

    /// A sender that restarts its encoder starts its RTP times elsewhere: the reports before
    /// belong to another stream and are dropped, not averaged in.
    #[test]
    fn a_new_rtp_origin_starts_the_line_again() {
        let mut clock = SenderClock::new(RATE);
        for i in 0..10 {
            let at = f64::from(i);
            clock.report(after(at), rtp(0, 48_000.0, at));
        }
        clock.report(after(10.0), 3_000_000_000);
        assert_eq!(clock.reports.len(), 1);
        let stamped = clock.sent_at(3_000_000_000 + 4_800).unwrap();
        assert!(millis_between(after(10.1), stamped).abs() < 0.001);
    }

    #[test]
    fn reset_forgets_every_report() {
        let mut clock = SenderClock::new(RATE);
        clock.report(t0(), 0);
        clock.reset();
        assert_eq!(clock.sent_at(0), None);
    }

    /// Only the latest `REPORTS` are kept, so the line follows a clock whose rate changes.
    #[test]
    fn only_the_latest_reports_are_kept() {
        let mut clock = SenderClock::new(RATE);
        for i in 0..50 {
            let at = f64::from(i);
            clock.report(after(at), rtp(0, 48_000.0, at));
        }
        assert_eq!(clock.reports.len(), REPORTS);
    }
}
