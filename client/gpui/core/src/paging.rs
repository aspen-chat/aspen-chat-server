//! When the message list reads another page of history: well ahead of the reader in the way
//! they are heading, never at the end behind them, and never so that the page's arrival drops
//! what is being read (`historyPaging.ts`'s `loadNearEnds` and `roomFor`).

use crate::store::WINDOW_MAX_MESSAGES;
use crate::sync::HISTORY_PAGE_SIZE;

/// How close to the end of the window the reader is heading for, in screens of the list, the
/// next page is read: far enough that a reader flinging through history meets what is loaded
/// rather than its end.
pub const LOAD_AHEAD_SCREENS: f32 = 20.;
/// How close to either end the next page is read while which way the reader is going is
/// unknown. The end behind a reader is never read: each page read at one end of a full window
/// drops messages from the other, so reading at both would trade pages back and forth for as
/// long as the reader is near both, changing what is above the view each time.
pub const LOAD_UNSURE_SCREENS: f32 = 2.;

/// How much of the screen Page Up and Page Down keep in view, in pixels.
pub const PAGE_OVERLAP_PX: f32 = 40.;

/// Which way the reader last moved through the list, by their own wheel, keys, scroll bar, or
/// focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heading {
    Older,
    Newer,
}

/// Where the view stands in the list's content, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The content above the top of the view.
    pub above: f32,
    /// The content below the bottom of the view.
    pub below: f32,
    /// The view's own height.
    pub view: f32,
}

/// Whether to read a page at each end, given which ends the window has more at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ends {
    pub older: bool,
    pub newer: bool,
}

/// The ends of the window a page is read at now: those within reach of the view in the way the
/// reader is heading (`LOAD_AHEAD_SCREENS`), or of either end while that is unknown
/// (`LOAD_UNSURE_SCREENS`), that have more to read.
pub fn ends_to_read(place: Place, heading: Option<Heading>, more: Ends) -> Ends {
    let near = place.view
        * match heading {
            None => LOAD_UNSURE_SCREENS,
            Some(Heading::Older | Heading::Newer) => LOAD_AHEAD_SCREENS,
        };
    Ends {
        older: more.older && heading != Some(Heading::Newer) && place.above < near,
        newer: more.newer && heading != Some(Heading::Older) && place.below < near,
    }
}

/// The message of a window `len` long that a page read `way` would drop nearest the view, as an
/// index into the window, oldest first; `None` when the window has room for the page.
pub fn nearest_dropped(way: Heading, len: usize) -> Option<usize> {
    let page = usize::try_from(HISTORY_PAGE_SIZE).unwrap_or(0);
    let dropped = (len + page).checked_sub(WINDOW_MAX_MESSAGES)?;
    if dropped == 0 {
        return None;
    }
    match way {
        // Reading older drops the newest, the nearest of them the oldest dropped.
        Heading::Older => len.checked_sub(dropped),
        Heading::Newer => Some(dropped - 1),
    }
}

/// Whether a page read `way` leaves what it drops well out of view: `distance`, how far the
/// nearest message it drops (`nearest_dropped`) lies past the view on the far side, is at least
/// `LOAD_UNSURE_SCREENS` of `view`. A message whose place the list does not know (one it has not
/// laid out) leaves room, as the TypeScript client takes a row it has not drawn.
pub fn room_for(distance: Option<f32>, view: f32) -> bool {
    distance.is_none_or(|distance| distance > view * LOAD_UNSURE_SCREENS)
}

/// One step of turning the list's rows from one window into another: at row `at` of the list as
/// the steps before have left it, `removed` rows go and `inserted` come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splice {
    pub at: usize,
    pub removed: usize,
    pub inserted: usize,
}

/// The splices that turn the rows of window `old` into those of `new`, each run of messages
/// gone or come one splice, so a row that stays is never laid out afresh and what is in view
/// stays where it is. `None` when the two hold messages they share in another order, which a
/// window never does: it is kept oldest first.
pub fn splices<T: Eq + std::hash::Hash>(old: &[T], new: &[T]) -> Option<Vec<Splice>> {
    let in_old: std::collections::HashSet<&T> = old.iter().collect();
    let in_new: std::collections::HashSet<&T> = new.iter().collect();
    let (mut i, mut j, mut at) = (0, 0, 0);
    let mut steps = Vec::new();
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            i += 1;
            j += 1;
            at += 1;
            continue;
        }
        let gone = i;
        while i < old.len() && !in_new.contains(&old[i]) {
            i += 1;
        }
        let came = j;
        while j < new.len() && !in_old.contains(&new[j]) {
            j += 1;
        }
        let (removed, inserted) = (i - gone, j - came);
        if removed == 0 && inserted == 0 {
            return None;
        }
        steps.push(Splice {
            at,
            removed,
            inserted,
        });
        at += inserted;
    }
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Ends = Ends {
        older: true,
        newer: true,
    };

    #[test]
    fn the_distances_are_the_typescript_clients() {
        let paging = include_str!("../../../packages/app/src/features/messages/historyPaging.ts");
        let scroller = include_str!("../../../packages/app/src/features/messages/listScroller.ts");
        for (source, declaration) in [
            (
                paging,
                format!("const LOAD_AHEAD_SCREENS = {LOAD_AHEAD_SCREENS};"),
            ),
            (
                paging,
                format!("const LOAD_UNSURE_SCREENS = {LOAD_UNSURE_SCREENS};"),
            ),
            (
                scroller,
                format!("const PAGE_OVERLAP_PX = {PAGE_OVERLAP_PX};"),
            ),
        ] {
            assert!(
                source.lines().any(|line| line == declaration),
                "the TypeScript client no longer declares {declaration}"
            );
        }
    }

    fn place(above: f32, below: f32) -> Place {
        Place {
            above,
            below,
            view: 100.,
        }
    }

    fn splice(at: usize, removed: usize, inserted: usize) -> Splice {
        Splice {
            at,
            removed,
            inserted,
        }
    }

    #[test]
    fn a_page_above_and_arrivals_below_are_one_splice_each() {
        assert_eq!(splices(&[3, 4], &[1, 2, 3, 4]), Some(vec![splice(0, 0, 2)]));
        assert_eq!(splices(&[3, 4], &[3, 4, 5]), Some(vec![splice(2, 0, 1)]));
        assert_eq!(splices::<u8>(&[], &[]), Some(vec![]));
    }

    #[test]
    fn a_page_read_into_a_full_window_adds_at_one_end_and_drops_at_the_other() {
        assert_eq!(
            splices(&[3, 4, 5, 6], &[1, 2, 3, 4]),
            Some(vec![splice(0, 0, 2), splice(4, 2, 0)])
        );
        assert_eq!(
            splices(&[3, 4, 5, 6], &[5, 6, 7]),
            Some(vec![splice(0, 2, 0), splice(2, 0, 1)])
        );
    }

    #[test]
    fn a_deleted_message_is_a_splice_where_it_was() {
        assert_eq!(splices(&[1, 2, 3], &[1, 3]), Some(vec![splice(1, 1, 0)]));
        assert_eq!(splices(&[1, 2, 3], &[1, 9, 3]), Some(vec![splice(1, 1, 1)]));
    }

    #[test]
    fn a_window_replaced_whole_is_one_splice() {
        assert_eq!(splices(&[1, 2], &[7, 8, 9]), Some(vec![splice(0, 2, 3)]));
    }

    #[test]
    fn messages_in_another_order_have_no_splices() {
        assert_eq!(splices(&[1, 2], &[2, 1]), None);
    }

    #[test]
    fn with_no_heading_both_ends_are_read_within_two_screens() {
        assert_eq!(ends_to_read(place(199., 199.), None, BOTH), BOTH);
        assert_eq!(ends_to_read(place(200., 200.), None, BOTH), Ends::default());
    }

    #[test]
    fn heading_one_way_reads_twenty_screens_ahead_and_never_behind() {
        let older = ends_to_read(place(1999., 10.), Some(Heading::Older), BOTH);
        assert_eq!(
            older,
            Ends {
                older: true,
                newer: false
            }
        );
        assert!(!ends_to_read(place(2000., 10.), Some(Heading::Older), BOTH).older);
        let newer = ends_to_read(place(10., 1999.), Some(Heading::Newer), BOTH);
        assert_eq!(
            newer,
            Ends {
                older: false,
                newer: true
            }
        );
    }

    #[test]
    fn an_end_with_nothing_more_is_not_read() {
        let more = Ends {
            older: false,
            newer: true,
        };
        assert_eq!(
            ends_to_read(place(0., 0.), None, more),
            Ends {
                older: false,
                newer: true
            }
        );
    }

    #[test]
    fn a_window_with_room_for_a_page_drops_nothing() {
        assert_eq!(nearest_dropped(Heading::Older, 0), None);
        assert_eq!(nearest_dropped(Heading::Older, 250), None);
        assert_eq!(nearest_dropped(Heading::Newer, 250), None);
    }

    #[test]
    fn a_full_window_drops_a_page_from_the_far_end() {
        // 300 held and 50 read: 50 go, the newest for a page older, the oldest for one newer.
        assert_eq!(nearest_dropped(Heading::Older, 300), Some(250));
        assert_eq!(nearest_dropped(Heading::Newer, 300), Some(49));
        // A live window grown past the bound drops more: of 600, all but the oldest 250.
        assert_eq!(nearest_dropped(Heading::Older, 600), Some(250));
        assert_eq!(nearest_dropped(Heading::Newer, 251), Some(0));
    }

    #[test]
    fn a_page_waits_while_what_it_drops_is_within_two_screens() {
        assert!(!room_for(Some(200.), 100.));
        assert!(room_for(Some(201.), 100.));
        assert!(!room_for(Some(-50.), 100.), "a message in view");
        assert!(room_for(None, 100.));
    }
}
