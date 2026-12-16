//! A channel's mana (the server's `app::mana`): a budget the channel spends as messages are
//! posted and earns back over time. The server tells those viewing a channel its level while it
//! is below full, at most twice a second as it is spent; between frames it recharges at a known
//! rate, in ticks of `MANA_TICK_MS`, so the app works it out itself.

use serde::{Deserialize, Serialize};

/// How often a pool earns back mana, as the server ticks.
pub const MANA_TICK_MS: i64 = 200;

/// How often the bar is drawn between levels: 15 frames a second, smoother than the ticks.
pub const MANA_FRAME_MS: f64 = 1000.0 / 15.0;

/// Below this share of its maximum the bar shows; it hides again once the pool is full.
pub const MANA_SHOW_BELOW: f64 = 0.6;

/// A channel's mana as last told: `level` in thousandths of mana, below zero in debt, at `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMana {
    pub level: i64,
    pub max: u32,
    /// Mana earned back a second.
    pub recharge: u32,
    /// When this device was told `level`, in milliseconds since 1970 by its own clock, which is
    /// the clock the level is worked out against afterwards: the server's and the device's may
    /// be minutes apart. The level is up to a tick older than that, and the server's coalescing
    /// of frames, which is small beside what clocks differ by.
    pub at: i64,
    /// When `level` was so by the server's clock, in milliseconds since 1970. It orders frames
    /// among themselves and is never set against this device's clock.
    pub server_at: i64,
    /// Whether anything waits for the channel's mana: its priority queue is in force.
    pub queued: bool,
}

impl ChannelMana {
    /// The most the pool holds, in thousandths of mana.
    fn full(&self) -> i64 {
        i64::from(self.max) * 1000
    }

    /// What a tick earns back, in thousandths of mana.
    fn per_tick(&self) -> i64 {
        i64::from(self.recharge) * MANA_TICK_MS
    }

    /// The level at `now`, in thousandths of mana, as the server's ticks would make it.
    pub fn at(&self, now: i64) -> i64 {
        let ticks = (now - self.at).max(0) / MANA_TICK_MS;
        self.full().min(
            self.level
                .saturating_add(ticks.saturating_mul(self.per_tick())),
        )
    }

    /// The level at `now` for drawing, in thousandths of mana: rising steadily between ticks
    /// rather than a tick at a time, so the bar moves smoothly. It is never above what the
    /// server's ticks will have made it by the next tick.
    pub fn drawn_at(&self, now: i64) -> i64 {
        let elapsed = (now - self.at).max(0);
        self.full().min(
            self.level
                .saturating_add(i64::from(self.recharge).saturating_mul(elapsed)),
        )
    }

    /// When the pool will be full again, in milliseconds since 1970; `None` when it earns
    /// nothing back and so never will be.
    pub fn full_at(&self) -> Option<i64> {
        let per_tick = u64::from(self.recharge) * MANA_TICK_MS.unsigned_abs();
        if per_tick == 0 {
            return None;
        }
        let missing = (self.full() - self.level).max(0).unsigned_abs();
        let ticks = i64::try_from(missing.div_ceil(per_tick)).unwrap_or(i64::MAX);
        Some(self.at.saturating_add(ticks.saturating_mul(MANA_TICK_MS)))
    }
}

/// A channel's mana setting typed as something other than digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAWholeNumber;

/// What a field of a channel's mana settings (`ChannelManaDialog`) asks for, as typed: `Ok(None)`
/// when it is empty, so the channel follows the deployment's; `Ok(Some(n))` for a whole number,
/// at least 1 and at most `ceiling`, the deployment's, where it names one (`ManaPolicy`), as the
/// web client's field clamps it; `Err` for anything else, which is not sent.
pub fn channel_setting(typed: &str, ceiling: Option<u32>) -> Result<Option<u32>, NotAWholeNumber> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    if !typed.chars().all(|c| c.is_ascii_digit()) {
        return Err(NotAWholeNumber);
    }
    // Past `u32` is past every ceiling: the most it may be.
    let asked = typed.parse::<u32>().unwrap_or(u32::MAX);
    Ok(Some(asked.max(1).min(ceiling.unwrap_or(u32::MAX).max(1))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mana_setting_is_empty_or_a_whole_number_within_the_deployments() {
        assert_eq!(channel_setting("", Some(50)), Ok(None));
        assert_eq!(channel_setting("  ", Some(50)), Ok(None));
        assert_eq!(channel_setting("20", Some(50)), Ok(Some(20)));
        assert_eq!(channel_setting(" 20 ", Some(50)), Ok(Some(20)));
        // Past the deployment's, its; below one, one.
        assert_eq!(channel_setting("51", Some(50)), Ok(Some(50)));
        assert_eq!(channel_setting("0", Some(50)), Ok(Some(1)));
        assert_eq!(channel_setting("99999999999999", Some(50)), Ok(Some(50)));
        assert_eq!(channel_setting("99999999999999", None), Ok(Some(u32::MAX)));
        assert_eq!(channel_setting("7", None), Ok(Some(7)));
        for refused in ["-3", "2.5", "ten", "1e3", "٣"] {
            assert_eq!(
                channel_setting(refused, Some(50)),
                Err(NotAWholeNumber),
                "{refused}"
            );
        }
    }

    fn mana(level: i64) -> ChannelMana {
        ChannelMana {
            level,
            max: 10,
            recharge: 2,
            at: 1_000,
            server_at: 0,
            queued: false,
        }
    }

    #[test]
    fn the_level_rises_by_whole_ticks_up_to_full() {
        // Two mana a second is 400 thousandths a tick.
        assert_eq!(mana(0).at(1_000), 0);
        assert_eq!(mana(0).at(1_199), 0);
        assert_eq!(mana(0).at(1_200), 400);
        assert_eq!(mana(-1_000).at(1_600), 200);
        assert_eq!(mana(9_900).at(1_200), 10_000);
        assert_eq!(mana(0).at(500), 0, "a time before it was told is as told");
    }

    #[test]
    fn the_drawn_level_rises_smoothly_and_never_past_full() {
        assert_eq!(mana(0).drawn_at(1_100), 200);
        assert_eq!(mana(9_900).drawn_at(2_000), 10_000);
    }

    #[test]
    fn the_pool_is_full_after_the_ticks_it_lacks() {
        assert_eq!(mana(0).full_at(), Some(1_000 + 25 * MANA_TICK_MS));
        assert_eq!(mana(9_999).full_at(), Some(1_000 + MANA_TICK_MS));
        assert_eq!(mana(10_000).full_at(), Some(1_000));
        let still = ChannelMana {
            recharge: 0,
            ..mana(0)
        };
        assert_eq!(still.full_at(), None);
    }
}
