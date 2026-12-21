//! How the panes beside a channel share the window's width. The member list stands beside the
//! channel only while the channel would keep [`CHANNEL_ROOM`] with every pane at the width the
//! reader keeps for it, the member list counted whether it is shown or not; otherwise it is the
//! drawer the members button opens. Nothing of this is stored: it is worked out on each draw from
//! the window and the kept widths, so a thread opened without room moves the list aside and
//! closing it brings the list back, and the widths come back with the room.

/// The least the channel keeps beside the panes, in pixels.
pub(super) const CHANNEL_ROOM: f32 = 360.;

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
