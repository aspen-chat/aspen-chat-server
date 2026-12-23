//! Aspen fork: a touchscreen's touches, as Wayland's `wl_touch` and X11's XInput 2.2 report them,
//! to GPUI's raw touch events, from which GPUI recognizes taps, pans and long presses itself.
//!
//! Both name a touch by an id they hand out again once it ends, and Wayland says where a touch
//! ended only by where it last moved. So this keeps, for each touch in flight, its GPUI id, the
//! window it began in (which hears it to its end, in that window's coordinates), and where it
//! last was.

use std::hash::Hash;

use gpui::{Pixels, Point, TouchEvent, TouchId, TouchIds, TouchPhase};
use gpui_util::collections::FxHashMap;

/// The touches in flight, each keyed by the platform's id `K` and heard by a window `W`.
pub(crate) struct Touches<K, W> {
    ids: TouchIds<K>,
    contacts: FxHashMap<K, Contact<W>>,
}

struct Contact<W> {
    window: W,
    position: Point<Pixels>,
}

impl<K, W> Default for Touches<K, W> {
    fn default() -> Self {
        Self {
            ids: TouchIds::default(),
            contacts: FxHashMap::default(),
        }
    }
}

impl<K: Copy + Eq + Hash, W: Clone> Touches<K, W> {
    /// A touch `key` began in `window` at `position`. A touch the platform still had under
    /// `key`, whose end it never reported, is cancelled first, so no touch is left open.
    pub(crate) fn down(
        &mut self,
        key: K,
        window: W,
        position: Point<Pixels>,
    ) -> Vec<(W, TouchEvent)> {
        let mut events = Vec::with_capacity(1);
        events.extend(self.finish(key, TouchPhase::Cancelled, None));
        if let Some(id) = self.ids.start(key) {
            self.contacts.insert(
                key,
                Contact {
                    window: window.clone(),
                    position,
                },
            );
            events.push((window, touch(id, TouchPhase::Started, position)));
        }
        events
    }

    /// Touch `key` moved to `position`, in the coordinates of the window it began in.
    pub(crate) fn motion(&mut self, key: K, position: Point<Pixels>) -> Option<(W, TouchEvent)> {
        let id = self.ids.active(key)?;
        let contact = self.contacts.get_mut(&key)?;
        contact.position = position;
        Some((
            contact.window.clone(),
            touch(id, TouchPhase::Moved, position),
        ))
    }

    /// Touch `key` lifted, at `position` where the platform says it, or else where it last was.
    pub(crate) fn up(
        &mut self,
        key: K,
        position: Option<Point<Pixels>>,
    ) -> Option<(W, TouchEvent)> {
        self.finish(key, TouchPhase::Ended, position)
    }

    /// The platform took every touch in flight, as for a gesture of its own: each is cancelled
    /// where it last was.
    pub(crate) fn cancel_all(&mut self) -> Vec<(W, TouchEvent)> {
        let keys: Vec<K> = self.contacts.keys().copied().collect();
        keys.into_iter()
            .filter_map(|key| self.finish(key, TouchPhase::Cancelled, None))
            .collect()
    }

    fn finish(
        &mut self,
        key: K,
        phase: TouchPhase,
        position: Option<Point<Pixels>>,
    ) -> Option<(W, TouchEvent)> {
        let id = self.ids.end(key)?;
        let contact = self.contacts.remove(&key)?;
        Some((
            contact.window,
            touch(id, phase, position.unwrap_or(contact.position)),
        ))
    }
}

fn touch(id: TouchId, phase: TouchPhase, position: Point<Pixels>) -> TouchEvent {
    TouchEvent {
        id,
        phase,
        position,
        predicted_position: None,
        force: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn phases(events: &[(u32, TouchEvent)]) -> Vec<(u32, TouchId, TouchPhase, Point<Pixels>)> {
        events
            .iter()
            .map(|(window, event)| (*window, event.id, event.phase, event.position))
            .collect()
    }

    #[test]
    fn a_touch_is_heard_by_the_window_it_began_in_to_its_end() {
        let mut touches = Touches::<i32, u32>::default();
        let started = touches.down(3, 10, at(1., 2.));
        let id = started[0].1.id;
        assert_eq!(
            phases(&started),
            [(10, id, TouchPhase::Started, at(1., 2.))]
        );

        let moved = touches.motion(3, at(5., 6.)).expect("moved");
        assert_eq!(phases(&[moved]), [(10, id, TouchPhase::Moved, at(5., 6.))]);

        // Wayland's up names no position: the touch ends where it last moved.
        let ended = touches.up(3, None).expect("ended");
        assert_eq!(phases(&[ended]), [(10, id, TouchPhase::Ended, at(5., 6.))]);

        assert!(touches.motion(3, at(7., 7.)).is_none());
        assert!(touches.up(3, None).is_none());
    }

    #[test]
    fn an_end_at_a_position_ends_there() {
        let mut touches = Touches::<u32, u32>::default();
        touches.down(1, 10, at(1., 1.));
        let ended = touches.up(1, Some(at(4., 4.))).expect("ended");
        assert_eq!(ended.1.position, at(4., 4.));
    }

    #[test]
    fn a_platform_id_used_again_is_a_new_touch() {
        let mut touches = Touches::<i32, u32>::default();
        let first = touches.down(0, 10, at(0., 0.))[0].1.id;
        touches.up(0, None);
        let second = touches.down(0, 11, at(0., 0.))[0].1.id;
        assert_ne!(first, second);
    }

    #[test]
    fn a_down_for_a_touch_never_ended_cancels_it_first() {
        let mut touches = Touches::<i32, u32>::default();
        let first = touches.down(0, 10, at(1., 1.))[0].1.id;
        let events = touches.down(0, 11, at(2., 2.));
        let second = events[1].1.id;
        assert_ne!(first, second);
        assert_eq!(
            phases(&events),
            [
                (10, first, TouchPhase::Cancelled, at(1., 1.)),
                (11, second, TouchPhase::Started, at(2., 2.)),
            ]
        );
    }

    #[test]
    fn cancelling_ends_every_touch_where_it_last_was() {
        let mut touches = Touches::<i32, u32>::default();
        let a = touches.down(0, 10, at(1., 1.))[0].1.id;
        let b = touches.down(1, 11, at(2., 2.))[0].1.id;
        touches.motion(1, at(3., 3.));
        let mut cancelled = phases(&touches.cancel_all());
        cancelled.sort_by_key(|(_, id, _, _)| *id);
        assert_eq!(
            cancelled,
            [
                (10, a, TouchPhase::Cancelled, at(1., 1.)),
                (11, b, TouchPhase::Cancelled, at(3., 3.)),
            ]
        );
        assert!(touches.cancel_all().is_empty());
        assert!(touches.motion(0, at(0., 0.)).is_none());
    }
}
