//! How the app moves, as the TypeScript client's motion tokens (`styles.css`, Motion) and
//! `useMotion` (`features/layout/motion.ts`) decide it; see `client/docs/architecture/motion.md`.
//!
//! Two settings decide it. The reader's animation speed (`MOTION_SPEED`, kept with the front
//! account) stretches or shortens every animation, and at 0 turns animations off. The device's
//! own "reduce motion" setting keeps fades but drops travel and growth: the distances and scales
//! below go to nothing, where gpui-kit on its own would stop every animation. Every animation
//! reaches the speed through GPUI's [`App::motion_scale`], which scales each [`Animation`]'s
//! duration (and gpui-kit's transitions and springs) wherever it was written, and off through
//! [`App::reduce_motion`], under which GPUI draws each one's last frame at once.
//! gpui-kit's own tokens (`Theme::motion`) are set from the same two, so its dialogs and
//! popovers travel no distance on a device that reduces motion.

use aspen_client_core::preferences::MOTION_SPEED;
use aspen_client_core::sync::Sync;
use gpui_kit::base::{ReduceMotionPreference, SystemReducedMotion, set_reduce_motion_preference};
use gpui_kit::component::Theme;
use gpui_kit::*;
use std::time::Duration;

/// The durations at the normal speed, as the TypeScript client's tokens hold them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    /// `--motion-fast`: something leaving, a popover arriving.
    Fast,
    /// `--motion-base`: most things arriving.
    Base,
    /// `--motion-slow`: a panel's slide, a pop.
    Slow,
    /// `--motion-settle`: something settling into place under a press.
    Settle,
    /// `--motion-highlight`: a highlight, which must last long enough to be seen.
    Highlight,
}

impl Token {
    /// The duration at the normal speed, which [`App::motion_scale`] stretches as an
    /// [`Animation`] is drawn.
    pub const fn written(self) -> Duration {
        match self {
            Token::Fast => Duration::from_millis(160),
            Token::Base => Duration::from_millis(200),
            Token::Slow => Duration::from_millis(270),
            Token::Settle => Duration::from_millis(300),
            Token::Highlight => Duration::from_millis(1600),
        }
    }
}

/// How far something travels as it appears, in pixels (`--motion-distance`).
const DISTANCE: f32 = 4.;
/// How far a panel slides in from its edge (`--motion-panel-distance`).
const PANEL_DISTANCE: f32 = 24.;
/// What something growing into place starts at (`--motion-zoom`).
const ZOOM: f32 = 0.96;
/// How far something that changed swells at its height (`--motion-pop`).
const POP: f32 = 1.18;

/// How the app may move now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// The reader's animation speed: 0 for off, else a multiple of the normal speed up to
    /// `MAX_MOTION_SPEED`.
    pub speed: f64,
    /// The device asks to reduce motion: things may fade, but not travel or grow.
    pub reduced: bool,
    /// Every animation is drawn at once, whatever the reader chose: the drivers, whose
    /// executor's clock stands still, set it so what they show is settled.
    pub still: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            speed: 1.,
            reduced: false,
            still: false,
        }
    }
}

impl Global for Motion {}

impl Motion {
    pub fn of(cx: &App) -> Motion {
        cx.try_global::<Motion>().copied().unwrap_or_default()
    }

    /// Animations are off: everything happens at once.
    pub fn off(self) -> bool {
        self.still || self.speed == 0.
    }

    /// How much longer than written each animation takes (0.5 at twice the speed).
    pub fn scale(self) -> f32 {
        if self.speed > 0. {
            (1. / self.speed) as f32
        } else {
            1.
        }
    }

    /// `token`'s duration as drawn now, for motion the app times itself rather than through an
    /// [`Animation`] (a timer ending a highlight): nothing when animations are off.
    pub fn duration(self, token: Token) -> Duration {
        if self.off() {
            Duration::ZERO
        } else {
            token.written().mul_f32(self.scale())
        }
    }

    /// How far something travels as it appears: nothing where the device reduces motion.
    pub fn distance(self) -> Pixels {
        px(if self.travels() { DISTANCE } else { 0. })
    }

    /// How far a panel slides in from its edge: nothing where the device reduces motion.
    pub fn panel_distance(self) -> Pixels {
        px(if self.travels() { PANEL_DISTANCE } else { 0. })
    }

    /// What something growing into place starts at: its own size where motion is reduced.
    pub fn zoom(self) -> f32 {
        if self.travels() { ZOOM } else { 1. }
    }

    /// How far something that changed swells: not at all where motion is reduced.
    pub fn pop(self) -> f32 {
        if self.travels() { POP } else { 1. }
    }

    fn travels(self) -> bool {
        !self.reduced && !self.off()
    }
}

/// Marks [`install`] done.
struct Following;

impl Global for Following {}

/// Changes how the app moves and puts every window's motion in step with it.
fn set(change: impl FnOnce(&mut Motion), cx: &mut App) {
    let mut motion = Motion::of(cx);
    change(&mut motion);
    if cx.try_global::<Motion>() == Some(&motion) {
        return;
    }
    cx.set_global(motion);
    apply(motion, cx);
}

fn apply(motion: Motion, cx: &mut App) {
    cx.set_motion_scale(motion.scale());
    // An explicit choice, which gpui-kit's own reading of the device's setting leaves alone.
    set_reduce_motion_preference(
        if motion.off() {
            ReduceMotionPreference::Reduce
        } else {
            ReduceMotionPreference::Allow
        },
        cx,
    );
    Theme::update(cx, |theme| {
        let tokens = &mut theme.motion;
        if motion.travels() {
            let written = gpui_kit::component::MotionTokens::default();
            tokens.distance_short = written.distance_short;
            tokens.distance_medium = written.distance_medium;
        } else {
            tokens.distance_short = rems(0.);
            tokens.distance_medium = rems(0.);
        }
    });
}

/// Follows the account's animation speed, once its preferences are read; until then the speed
/// stays as it was. Called for the account in front of the window, whose preferences the app
/// follows.
pub fn follow_account(sync: &Sync, cx: &mut App) {
    let preferences = sync.preferences();
    if !preferences.account_loaded() {
        return;
    }
    let speed = preferences.account(&MOTION_SPEED);
    drop(preferences);
    set(|motion| motion.speed = speed, cx);
}

/// Draws every animation at once from now on, whatever the reader and the device ask for: the
/// drivers' executor clock stands still, so motion would never finish there.
pub fn hold_still(still: bool, cx: &mut App) {
    set(|motion| motion.still = still, cx);
}

/// Takes GPUI's "reduce motion" flag over for the app's own two settings and follows the
/// device's reduce-motion setting, which gpui-kit reads on each desktop (macOS's Reduce motion,
/// Windows' Animation effects, the desktop portal's `reduced-motion` on Linux) and reports as
/// [`SystemReducedMotion`]. Called once, before the first window draws.
pub fn install(cx: &mut App) {
    if cx.has_global::<Following>() {
        return;
    }
    cx.set_global(Following);
    let follow = |cx: &mut App| {
        let reduced = cx
            .try_global::<SystemReducedMotion>()
            .is_some_and(|system| system.0);
        set(|motion| motion.reduced = reduced, cx);
    };
    follow(cx);
    cx.observe_global::<SystemReducedMotion>(follow).detach();
    apply(Motion::of(cx), cx);
}

#[cfg(test)]
mod tests {
    use super::{Motion, Token};
    use gpui_kit::px;
    use std::time::Duration;

    #[test]
    fn the_speed_scales_durations_and_off_ends_them() {
        let normal = Motion::default();
        assert_eq!(normal.duration(Token::Base), Duration::from_millis(200));
        let fast = Motion {
            speed: 2.,
            ..normal
        };
        assert_eq!(fast.scale(), 0.5);
        assert_eq!(fast.duration(Token::Highlight), Duration::from_millis(800));
        let slow = Motion {
            speed: 0.25,
            ..normal
        };
        assert_eq!(slow.duration(Token::Slow), Duration::from_millis(1080));
        let off = Motion {
            speed: 0.,
            ..normal
        };
        assert!(off.off());
        assert_eq!(off.duration(Token::Highlight), Duration::ZERO);
        assert_eq!(
            off.scale(),
            1.,
            "off is reduce_motion, never a scale of zero"
        );
        assert!(
            Motion {
                still: true,
                ..normal
            }
            .off()
        );
    }

    /// A device that reduces motion keeps the fades at their speed and drops travel and growth.
    #[test]
    fn reduced_motion_fades_without_travelling() {
        let reduced = Motion {
            reduced: true,
            ..Motion::default()
        };
        assert!(!reduced.off());
        assert_eq!(reduced.duration(Token::Base), Duration::from_millis(200));
        assert_eq!(reduced.distance(), px(0.));
        assert_eq!(reduced.panel_distance(), px(0.));
        assert_eq!(reduced.zoom(), 1.);
        assert_eq!(reduced.pop(), 1.);
        let normal = Motion::default();
        assert_eq!(normal.distance(), px(4.));
        assert_eq!(normal.panel_distance(), px(24.));
        assert_eq!(normal.zoom(), 0.96);
        assert_eq!(normal.pop(), 1.18);
    }
}
