//! What the call's files panel decides (`files.ts`, `callFiles.ts`), apart from the engine that
//! moves the files (`voice_client::transfers`): how long an offer may stand, which ways an offer
//! may reach its receiver, the name a received file is saved under, the time an offer has left,
//! and the lines a transfer is drawn as between its two sides' tiles.

/// How long an offer may stand, in seconds, as the offer dialog lists them.
pub const VALIDITY_CHOICES: [u32; 5] = [60, 300, 900, 1800, 3600];

/// The choice the offer dialog starts on: thirty minutes, the protocol's default lifetime of an
/// offer (`DEFAULT_OFFER_SECONDS` in the TypeScript client's protocol package).
pub const DEFAULT_VALIDITY: u32 = 30 * 60;

/// What the offer dialog calls a choice of how long an offer stands (`files.validity`, keyed by
/// its seconds as the TypeScript client reads it), or the seconds in full for one the catalogue
/// has no words for.
pub fn validity_name(seconds: u32) -> String {
    match crate::i18n::key_at(&format!("files.validity.{seconds}")) {
        Some(key) => crate::i18n::format(key, &[]),
        None => crate::i18n::seconds(u64::from(seconds)),
    }
}

/// One way an offered file can travel to its receiver, as the receiver chooses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receive {
    /// Straight between the two devices where a connection can be made, through the relay
    /// where it cannot and the server relays.
    DirectPreferred,
    /// Through the voice server's relay alone.
    RelayOnly,
}

/// The ways an offer can reach this user: direct when its sender allows it (`allow_direct`),
/// relayed when the server relays (`relay_mbps` is its limit).
pub fn receive_modes(allow_direct: bool, relay_mbps: Option<u32>) -> Vec<Receive> {
    allow_direct
        .then_some(Receive::DirectPreferred)
        .into_iter()
        .chain(relay_mbps.map(|_| Receive::RelayOnly))
        .collect()
}

/// Whether the call has files to show: the user may offer one, or there are some to take or
/// under way.
pub fn has_files(can_transfer: bool, incoming: usize, transfers: usize) -> bool {
    can_transfer || incoming > 0 || transfers > 0
}

/// A name safe to save a received file under: no directories, and no control characters; `file`
/// when nothing is left. The name is shown without its format characters first
/// (`media::plain_file_name`), as every name someone else chose is.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == '/' || c == '\\' { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "file".to_owned()
    } else {
        cleaned.to_owned()
    }
}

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

/// The time an offer has left, `ms` of it, rounded up to the second (`formatTimeLeft`).
pub fn time_left(ms: i64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let seconds = (ms as f64 / 1000.).ceil();
    clock(seconds, seconds)
}

/// A tile's box, relative to the drawing the links are in, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// The gap between call tiles, in pixels, which a link between two tiles in a row runs along.
pub const TILE_GAP: f32 = 12.;

/// How far apart, in pixels, the links between the same two tiles run, each in a lane of its
/// own so they do not overlap.
const LANE: f32 = 6.;

/// The route of a link from one tile to another, as the four points of its three straight runs
/// with right-angle turns: out of the sender's bottom (or top, when the receiver is above), along
/// the gap between rows, and into the receiver. Tiles in one row are joined a gap's width below
/// it. `lane` shifts the runs sideways and along the gap (`linkPath`).
pub fn link_path(from: Box, to: Box, gap: f32, lane: u32) -> [(f32, f32); 4] {
    #[allow(clippy::cast_precision_loss)]
    let shift = lane as f32 * LANE;
    let from_x = from.left + from.width / 2. + shift;
    let to_x = to.left + to.width / 2. + shift;
    let from_bottom = from.top + from.height;
    let to_bottom = to.top + to.height;
    let same_row = (from.top - to.top).abs() < from.height.min(to.height) / 2.;
    if same_row {
        let below = from_bottom.max(to_bottom) + gap + shift / 3.;
        return [
            (from_x, from_bottom),
            (from_x, below),
            (to_x, below),
            (to_x, to_bottom),
        ];
    }
    if to.top > from.top {
        let between = (from_bottom + to.top) / 2. + shift / 3.;
        return [
            (from_x, from_bottom),
            (from_x, between),
            (to_x, between),
            (to_x, to.top),
        ];
    }
    let between = (from.top + to_bottom) / 2. + shift / 3.;
    [
        (from_x, from.top),
        (from_x, between),
        (to_x, between),
        (to_x, to_bottom),
    ]
}

/// A dash's length and the gap after it, in pixels (`stroke-dasharray="6 6"`).
pub const DASH: f32 = 6.;

/// The dashes a line through `points` is drawn as, each a run of points along it (a dash may turn
/// a corner), `DASH` long with `DASH` between, starting `phase` pixels into the pattern, which
/// moves the dashes along the line: a phase rising with time marches them from its first point
/// toward its last.
pub fn dashes(points: &[(f32, f32)], phase: f32) -> Vec<Vec<(f32, f32)>> {
    let period = DASH * 2.;
    // Where in the pattern the line starts: a rising phase moves the pattern forward along it.
    let mut along = (-phase).rem_euclid(period);
    let mut drawn: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Option<Vec<(f32, f32)>> = None;
    for pair in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let length = (x1 - x0).hypot(y1 - y0);
        if length == 0. {
            continue;
        }
        let at = |distance: f32| {
            let t = distance / length;
            (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)
        };
        let mut covered = 0.;
        while covered < length {
            let in_dash = along < DASH;
            let left_in_part = if in_dash {
                DASH - along
            } else {
                period - along
            };
            let step = left_in_part.min(length - covered);
            if in_dash {
                let dash = current.get_or_insert_with(|| vec![at(covered)]);
                dash.push(at(covered + step));
            } else if let Some(dash) = current.take() {
                drawn.push(dash);
            }
            covered += step;
            along = (along + step) % period;
        }
    }
    drawn.extend(current);
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_validity_choice_has_words() {
        for seconds in VALIDITY_CHOICES {
            assert!(
                crate::i18n::key_at(&format!("files.validity.{seconds}")).is_some(),
                "{seconds} has no words"
            );
        }
        assert!(VALIDITY_CHOICES.contains(&DEFAULT_VALIDITY));
    }

    /// A route as SVG path data writes it, to a tenth of a pixel, as the TypeScript client's
    /// `linkPath` answers, so its tests read here as they do there.
    fn path(points: [(f32, f32); 4]) -> String {
        let at = |value: f32| {
            let tenths = (value * 10.).round() / 10.;
            format!("{tenths}")
        };
        let [(x0, y0), (_, y1), (x2, _), (_, y3)] = points;
        format!("M{},{} V{} H{} V{}", at(x0), at(y0), at(y1), at(x2), at(y3))
    }

    fn tile(left: f32, top: f32) -> Box {
        Box {
            left,
            top,
            width: 100.,
            height: 80.,
        }
    }

    #[test]
    fn starts_the_offer_dialog_on_the_protocol_default_lifetime() {
        assert_eq!(DEFAULT_VALIDITY, 1800);
        assert!(VALIDITY_CHOICES.contains(&DEFAULT_VALIDITY));
    }

    #[test]
    fn counts_time_left_down_to_the_second() {
        assert_eq!(time_left(59_001), "1:00");
        assert_eq!(time_left(5_000), "0:05");
        assert_eq!(time_left(3_600_000), "1:00:00");
        assert_eq!(time_left(-1), "0:00");
    }

    #[test]
    fn writes_minutes_and_seconds_under_an_hour_and_hours_from_there() {
        assert_eq!(clock(0., 0.), "0:00");
        assert_eq!(clock(65.9, 65.9), "1:05");
        assert_eq!(clock(3600., 3600.), "1:00:00");
        assert_eq!(clock(3725., 3725.), "1:02:05");
        assert_eq!(clock(-3., -3.), "0:00");
        assert_eq!(clock(303., 3720.), "0:05:03");
        assert_eq!(clock(303., 600.), "5:03");
    }

    #[test]
    fn offers_only_the_ways_the_sender_and_the_server_allow() {
        use Receive::{DirectPreferred, RelayOnly};
        assert_eq!(
            receive_modes(true, Some(50)),
            vec![DirectPreferred, RelayOnly]
        );
        assert_eq!(receive_modes(false, Some(50)), vec![RelayOnly]);
        assert_eq!(receive_modes(true, None), vec![DirectPreferred]);
        assert_eq!(receive_modes(false, None), vec![]);
    }

    #[test]
    fn shows_files_while_the_user_may_offer_or_there_are_some() {
        assert!(has_files(true, 0, 0));
        assert!(has_files(false, 1, 0));
        assert!(has_files(false, 0, 1));
        assert!(!has_files(false, 0, 0));
    }

    #[test]
    fn routes_links_with_right_angles_only() {
        // Same row: down, across, and back up below the row.
        assert_eq!(
            path(link_path(tile(0., 0.), tile(200., 0.), 12., 0)),
            "M50,80 V92 H250 V80"
        );
        // Receiver in a lower row: down into the gap, across, and down into it.
        assert_eq!(
            path(link_path(tile(0., 0.), tile(200., 92.), 12., 0)),
            "M50,80 V86 H250 V92"
        );
        // Receiver above: out of the top.
        assert_eq!(
            path(link_path(tile(200., 92.), tile(0., 0.), 12., 0)),
            "M250,92 V86 H50 V80"
        );
        // A second lane runs beside the first.
        let [(x0, _), (x1, y1), (x2, y2), (x3, _)] =
            link_path(tile(0., 0.), tile(200., 92.), 12., 2);
        assert_eq!((x0, x1, x2, x3), (62., 62., 262., 262.));
        assert_eq!(y1, y2);
        assert!((y1 - 90.).abs() < 0.01);
    }

    #[test]
    fn saves_under_a_name_with_no_directories_or_control_characters() {
        assert_eq!(safe_file_name("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(safe_file_name("a\\b\u{7}.txt"), "a_b.txt");
        assert_eq!(safe_file_name("  \u{0} "), "file");
    }

    #[test]
    fn dashes_a_line_and_marches_them_along_it() {
        let line = [(0., 0.), (30., 0.)];
        let starts = |phase: f32| -> Vec<f32> {
            dashes(&line, phase).iter().map(|dash| dash[0].0).collect()
        };
        // Six on, six off, from the start.
        assert_eq!(starts(0.), vec![0., 12., 24.]);
        assert_eq!(
            dashes(&line, 0.)[0],
            vec![(0., 0.), (6., 0.)],
            "a whole dash"
        );
        // A phase moves them toward the end, and the period brings them back.
        assert_eq!(starts(2.), vec![2., 14., 26.]);
        assert_eq!(starts(12.), starts(0.));
        // A dash turns a corner whole.
        let corner = [(0., 0.), (3., 0.), (3., 10.)];
        assert_eq!(dashes(&corner, 0.)[0], vec![(0., 0.), (3., 0.), (3., 3.)]);
        // Nothing to draw for a line of no length.
        assert!(dashes(&[(1., 1.), (1., 1.)], 0.).is_empty());
    }
}
