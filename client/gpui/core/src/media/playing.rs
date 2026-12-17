//! What a sound's or a video's player shows and does, as `InlineAudio` and `InlineVideo` in
//! `Attachments.tsx` decide it: its times, the steps of its position, its play control, and its
//! volume, which each player starts at as the reader last chose it in any.

/// A number of seconds, cut down to whole ones, as `m:ss` under an hour and `h:mm:ss` from
/// there; with `longest` an hour or more, as `h:mm:ss` whatever it is, so a position and the
/// length it is shown against line up (`formatClock`).
pub fn clock(seconds: f64, longest: f64) -> String {
    // A negative or absent time is no time; `as` saturates what is past `u64`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let total = if seconds.is_finite() && seconds > 0. {
        seconds.floor() as u64
    } else {
        0
    };
    let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 || longest >= 3600. {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    }
}

/// How many steps a sound's position counts from its start to its end (`scrubSteps`): one press
/// of an arrow key moves it a step, and the thumb comes to rest on one as it is dragged. A step is
/// about a second, or a tenth of one in a sound too short for whole seconds to scrub through, and
/// divides the length exactly, so its end can be reached. None for a length not known, or of
/// nothing, which leaves nothing to scrub.
pub fn scrub_steps(duration: Option<f64>) -> Option<u32> {
    let duration = duration.filter(|duration| duration.is_finite() && *duration > 0.)?;
    let step = if duration < 10. { 0.1 } else { 1. };
    // A length past `u32`'s seconds is a file no one plays; `as` saturates it.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (duration / step).round() as u32;
    Some(steps.max(1))
}

/// Where the thumb of a position of `steps` stands for `position` seconds into `duration`.
pub fn step_of(position: f64, duration: f64, steps: u32) -> f32 {
    if duration <= 0. {
        return 0.;
    }
    #[allow(clippy::cast_possible_truncation)]
    let step = (position.clamp(0., duration) / duration * f64::from(steps)) as f32;
    step
}

/// The seconds a thumb at `step` of `steps` stands for.
pub fn seconds_at(step: f32, duration: f64, steps: u32) -> f64 {
    if steps == 0 {
        return 0.;
    }
    (f64::from(step) / f64::from(steps) * duration).clamp(0., duration)
}

/// What a player's times read: shown beside its position, and read out for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Times {
    /// The time played, as long as the length is written.
    pub elapsed: String,
    /// The length, where known.
    pub total: Option<String>,
}

impl Times {
    pub fn of(position: f64, duration: Option<f64>) -> Times {
        Times {
            elapsed: clock(position, duration.unwrap_or(position)),
            total: duration.map(|duration| clock(duration, duration)),
        }
    }

    /// As shown beside the position: `elapsed / total`, or the time played alone.
    pub fn shown(&self) -> String {
        match &self.total {
            Some(total) => format!("{} / {total}", self.elapsed),
            None => self.elapsed.clone(),
        }
    }
}

/// What the play control does, which its icon and name say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Play,
    Pause,
    /// Played to its end: playing again starts it over.
    Replay,
}

impl Control {
    pub fn of(playing: bool, ended: bool) -> Control {
        if playing {
            Control::Pause
        } else if ended {
            Control::Replay
        } else {
            Control::Play
        }
    }
}

/// A player's volume: the level chosen, from 0 to 1, and whether it is muted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub level: f32,
    pub muted: bool,
}

/// How a player's mute control is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loudness {
    /// Muted, or turned all the way down.
    Silent,
    /// Under half.
    Low,
    High,
}

impl Volume {
    /// A player's volume as it starts: at `chosen`, the level last chosen in any player.
    pub fn starting(chosen: f32) -> Volume {
        Volume {
            level: chosen.clamp(0., 1.),
            muted: false,
        }
    }

    /// Whether nothing is heard: muted, or turned all the way down.
    pub fn silent(self) -> bool {
        self.muted || self.level == 0.
    }

    /// The level sound plays at.
    pub fn gain(self) -> f32 {
        if self.muted { 0. } else { self.level }
    }

    pub fn loudness(self) -> Loudness {
        if self.silent() {
            Loudness::Silent
        } else if self.level < 0.5 {
            Loudness::Low
        } else {
            Loudness::High
        }
    }

    /// Mutes a sound heard, or brings back one silent; unmuting one turned all the way down
    /// brings it to full, so it is heard. Answers the level now chosen, where the press chose
    /// one, for the next player to start at.
    pub fn toggle_mute(&mut self) -> Option<f32> {
        if self.silent() {
            self.muted = false;
            if self.level == 0. {
                self.level = 1.;
                return Some(1.);
            }
            None
        } else {
            self.muted = true;
            None
        }
    }

    /// Sets the level, which unmutes.
    pub fn set_level(&mut self, level: f32) {
        self.level = level.clamp(0., 1.);
        self.muted = false;
    }

    /// The level the volume slider shows: none while muted.
    pub fn shown_level(self) -> f32 {
        if self.muted { 0. } else { self.level }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_minutes_and_seconds_under_an_hour_and_hours_from_there() {
        assert_eq!(clock(0., 0.), "0:00");
        assert_eq!(clock(65.9, 65.9), "1:05");
        assert_eq!(clock(3600., 3600.), "1:00:00");
        assert_eq!(clock(3725., 3725.), "1:02:05");
        assert_eq!(clock(-3., -3.), "0:00");
        assert_eq!(clock(f64::NAN, 0.), "0:00");
        assert_eq!(clock(303., 3720.), "0:05:03");
        assert_eq!(clock(303., 600.), "5:03");
    }

    #[test]
    fn a_step_is_a_second_or_a_tenth_and_divides_the_length() {
        assert_eq!(scrub_steps(None), None);
        assert_eq!(scrub_steps(Some(0.)), None);
        assert_eq!(scrub_steps(Some(f64::INFINITY)), None);
        assert_eq!(scrub_steps(Some(2.)), Some(20));
        assert_eq!(scrub_steps(Some(9.96)), Some(100));
        assert_eq!(scrub_steps(Some(0.01)), Some(1));
        assert_eq!(scrub_steps(Some(10.)), Some(10));
        assert_eq!(scrub_steps(Some(185.4)), Some(185));
        // The last step is the end, whatever the length.
        let steps = scrub_steps(Some(185.4)).unwrap();
        assert_eq!(seconds_at(steps as f32, 185.4, steps), 185.4);
        assert_eq!(step_of(185.4, 185.4, steps), steps as f32);
        assert_eq!(step_of(400., 185.4, steps), steps as f32);
        assert_eq!(step_of(-1., 185.4, steps), 0.);
        assert_eq!(seconds_at(1., 2., 20), 0.1);
    }

    #[test]
    fn times_read_against_the_length_where_it_is_known() {
        let known = Times::of(65., Some(3725.));
        assert_eq!(known.shown(), "0:01:05 / 1:02:05");
        let unknown = Times::of(65., None);
        assert_eq!(unknown.total, None);
        assert_eq!(unknown.shown(), "1:05");
    }

    #[test]
    fn the_control_pauses_a_sound_playing_and_replays_one_ended() {
        assert_eq!(Control::of(false, false), Control::Play);
        assert_eq!(Control::of(true, false), Control::Pause);
        assert_eq!(Control::of(true, true), Control::Pause);
        assert_eq!(Control::of(false, true), Control::Replay);
    }

    #[test]
    fn unmuting_a_sound_turned_all_the_way_down_brings_it_to_full() {
        let mut volume = Volume::starting(0.3);
        assert_eq!(volume.loudness(), Loudness::Low);
        assert_eq!(volume.toggle_mute(), None);
        assert!(volume.silent());
        assert_eq!(volume.gain(), 0.);
        assert_eq!(volume.shown_level(), 0.);
        assert_eq!(volume.toggle_mute(), None);
        assert_eq!(volume.level, 0.3);
        volume.set_level(0.);
        assert_eq!(volume.loudness(), Loudness::Silent);
        assert_eq!(volume.toggle_mute(), Some(1.));
        assert_eq!(volume.loudness(), Loudness::High);
        volume.toggle_mute();
        volume.set_level(0.6);
        assert!(!volume.muted, "choosing a level unmutes");
        assert_eq!(Volume::starting(2.).level, 1.);
    }
}
