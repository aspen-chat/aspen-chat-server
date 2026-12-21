//! How the panes beside a channel share the window's width. The member list stands beside the
//! channel only while the channel would keep [`CHANNEL_ROOM`] with every pane at the width the
//! reader keeps for it, the member list counted whether it is shown or not; otherwise it is the
//! drawer the members button opens. While the channel is still short of its room, the channel list
//! and then an open thread's panel give way toward their narrowest ([`given_way`]). Nothing of this
//! is stored: it is worked out on each draw from the window and the widths asked for, so a thread
//! opened without room moves the list aside and closing it brings the list back, and the widths
//! the reader keeps come back with the room.

use super::Home;
use super::rail::RAIL_WIDTH;
use gpui_kit::Window;

/// The least the channel keeps beside the panes, in pixels.
pub(super) const CHANNEL_ROOM: f32 = 360.;

/// A pane that gives way: the width asked of it, kept or as dragged, and its narrowest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Asked {
    pub width: f32,
    pub min: f32,
}

impl Asked {
    fn room_to_give(self) -> f32 {
        (self.width - self.min).max(0.)
    }
}

/// The widths the channel list and an open thread's panel are drawn at in `room`, the window's
/// width less the rail's, beside `members`, the member list's width where it stands beside the
/// channel and 0 elsewhere: as asked while the channel keeps [`CHANNEL_ROOM`]; short of it, the
/// channel list gives way toward its narrowest first, the reader having opened the thread to read
/// it, then the thread's panel toward its. Where both are at their narrowest the channel keeps
/// what is left.
pub(super) fn given_way(
    room: f32,
    list: Asked,
    thread: Option<Asked>,
    members: f32,
) -> (f32, Option<f32>) {
    let channel = room - list.width - thread.map_or(0., |thread| thread.width) - members;
    let short = (CHANNEL_ROOM - channel).max(0.);
    let from_list = short.min(list.room_to_give());
    let short = short - from_list;
    let thread = thread.map(|thread| thread.width - short.min(thread.room_to_give()));
    (list.width - from_list, thread)
}

impl Home {
    /// Has the channel list and an open thread's panel give way where the channel is short of its
    /// room ([`given_way`]), on a window where they stand beside it (`shares`); elsewhere each is
    /// drawn as asked.
    pub(super) fn give_way(&mut self, shares: bool, window: &Window) {
        if !shares {
            self.pane.give_way(None);
            self.thread_pane.give_way(None);
            return;
        }
        let room = f32::from(window.viewport_size().width) - RAIL_WIDTH;
        let thread = self
            .thread
            .is_some()
            .then(|| self.thread_pane.asked(&self.sync));
        let members = match self.members_open
            && self.member_community().is_some()
            && self.members_beside(window)
        {
            true => self.members_pane.width(&self.sync),
            false => 0.,
        };
        let (list, thread) = given_way(room, self.pane.asked(&self.sync), thread, members);
        self.pane.give_way(Some(list));
        self.thread_pane.give_way(thread);
    }
}

/// Whether the member list stands beside the channel in `room`, the window's width less the
/// rail's, with the channel list, the thread's panel where one is open, and the member list at
/// the widths kept for them. A drag counts once the edge is let go, so the list moves only then.
pub(super) fn members_beside(room: f32, list: f32, thread: Option<f32>, members: f32) -> bool {
    room - list - thread.unwrap_or(0.) - members >= CHANNEL_ROOM
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_core::preferences::{CHANNEL_LIST, MEMBER_LIST, THREAD_PANEL};

    /// The rail's width.
    const RAIL: f32 = 64.;

    fn beside(window: f32, list: f32, thread: Option<f32>, members: f32) -> bool {
        members_beside(window - RAIL, list, thread, members)
    }

    #[test]
    fn the_member_list_steps_aside_where_the_channel_would_keep_less_than_its_room() {
        let (list, thread, members) = (
            CHANNEL_LIST.fallback,
            THREAD_PANEL.fallback,
            MEMBER_LIST.fallback,
        );
        // At the default widths, with no thread: the channel keeps 360 at 960 px wide, and 359 at
        // a pixel narrower.
        let edge = RAIL + list + members + CHANNEL_ROOM;
        assert_eq!(edge, 960.);
        assert!(beside(edge, list, None, members));
        assert!(!beside(edge - 1., list, None, members));
        // With a thread open, 384 more: opening it at 1100 px moves the list aside, closing it
        // brings the list back, and the window widened to 1344 px has room for all of them.
        let edge = edge + thread;
        assert_eq!(edge, 1344.);
        assert!(!beside(1100., list, Some(thread), members));
        assert!(beside(1100., list, None, members));
        assert!(beside(edge, list, Some(thread), members));
        assert!(!beside(edge - 1., list, Some(thread), members));
    }

    fn asked(sizing: &aspen_client_core::preferences::PaneSizing, width: f32) -> Asked {
        Asked {
            width,
            min: sizing.min,
        }
    }

    /// The channel's width beside the panes as [`given_way`] draws them in a window `window` wide.
    fn channel(window: f32, list: Asked, thread: Option<Asked>, members: f32) -> f32 {
        let (list, thread) = given_way(window - RAIL, list, thread, members);
        window - RAIL - list - thread.unwrap_or(0.) - members
    }

    #[test]
    fn the_channel_list_then_the_thread_give_way_while_the_channel_is_short_of_its_room() {
        let list = asked(&CHANNEL_LIST, CHANNEL_LIST.fallback);
        let thread = asked(&THREAD_PANEL, THREAD_PANEL.fallback);
        let members = MEMBER_LIST.fallback;
        // With the member list beside it, the channel keeps its room at 1344 px, and nothing gives
        // way; at a pixel narrower the list does by that pixel.
        assert_eq!(
            given_way(1344. - RAIL, list, Some(thread), members),
            (312., Some(384.))
        );
        assert_eq!(
            given_way(1343. - RAIL, list, Some(thread), members),
            (311., Some(384.))
        );
        // With it aside at 1100 px, the list gives 20 px; at 1024 px, 96; with no thread, nothing.
        assert_eq!(
            given_way(1100. - RAIL, list, Some(thread), 0.),
            (292., Some(384.))
        );
        assert_eq!(
            given_way(1024. - RAIL, list, Some(thread), 0.),
            (216., Some(384.))
        );
        assert_eq!(given_way(1024. - RAIL, list, None, 0.), (312., None));
        assert_eq!(channel(1343., list, Some(thread), members), CHANNEL_ROOM);
        for window in [1100., 1024.] {
            assert_eq!(channel(window, list, Some(thread), 0.), CHANNEL_ROOM);
        }
        // Once the list is at its narrowest, at 1008 px, the thread gives way, to its narrowest at
        // 924 px; narrower, the channel keeps what is left.
        assert_eq!(
            given_way(1008. - RAIL, list, Some(thread), 0.),
            (200., Some(384.))
        );
        assert_eq!(
            given_way(1007. - RAIL, list, Some(thread), 0.),
            (200., Some(383.))
        );
        assert_eq!(
            given_way(924. - RAIL, list, Some(thread), 0.),
            (200., Some(300.))
        );
        assert_eq!(
            given_way(900. - RAIL, list, Some(thread), 0.),
            (200., Some(300.))
        );
        assert_eq!(channel(900., list, Some(thread), 0.), 336.);
    }

    #[test]
    fn panes_asked_narrower_than_they_give_way_to_are_drawn_as_asked() {
        // A list dragged to its narrowest gives nothing, so the thread gives all.
        let list = asked(&CHANNEL_LIST, CHANNEL_LIST.min);
        let thread = asked(&THREAD_PANEL, 500.);
        assert_eq!(
            given_way(1100. - RAIL, list, Some(thread), 0.),
            (200., Some(476.))
        );
        // Asked wider than the room allows, the list is drawn where the channel keeps its room.
        let list = asked(&CHANNEL_LIST, CHANNEL_LIST.max);
        assert_eq!(given_way(1100. - RAIL, list, None, 0.), (440., None));
        assert_eq!(given_way(800. - RAIL, list, None, 0.), (376., None));
        // A member list dragged wider takes from the list as it moves.
        let list = asked(&CHANNEL_LIST, CHANNEL_LIST.fallback);
        assert_eq!(given_way(1344. - RAIL, list, None, 300.), (312., None));
        assert_eq!(given_way(1000. - RAIL, list, None, 300.), (276., None));
    }

    #[test]
    fn dragged_widths_move_the_edge_the_list_steps_aside_at() {
        // Each pane at its narrowest, then at its widest.
        let narrowest = (CHANNEL_LIST.min, THREAD_PANEL.min, MEMBER_LIST.min);
        let edge = RAIL + narrowest.0 + narrowest.1 + narrowest.2 + CHANNEL_ROOM;
        assert!(beside(edge, narrowest.0, Some(narrowest.1), narrowest.2));
        assert!(!beside(
            edge - 1.,
            narrowest.0,
            Some(narrowest.1),
            narrowest.2
        ));
        let widest = (CHANNEL_LIST.max, THREAD_PANEL.max, MEMBER_LIST.max);
        let edge = RAIL + widest.0 + widest.1 + widest.2 + CHANNEL_ROOM;
        assert!(beside(edge, widest.0, Some(widest.1), widest.2));
        assert!(!beside(edge - 1., widest.0, Some(widest.1), widest.2));
        // A member list kept wider needs more room, and one kept narrower less.
        let (list, members) = (CHANNEL_LIST.fallback, MEMBER_LIST.fallback);
        assert!(!beside(960., list, None, members + 1.));
        assert!(beside(959., list, None, members - 1.));
    }
}
