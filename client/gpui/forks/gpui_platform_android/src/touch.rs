//! `MotionEvent` to GPUI's raw touch events.
//!
//! GPUI recognizes taps, pans, flings and long presses from `TouchEvent`s itself, so the
//! platform only reports which finger went where. Android hands each finger a pointer id that
//! it reuses for later touches, while GPUI wants an id that is never reused; the tracker maps
//! one to the other.

use android_activity::input::{MotionAction, MotionEvent};
use gpui::{Pixels, Point, TouchEvent, TouchId, TouchIds, TouchPhase, px};

#[derive(Default)]
pub(crate) struct TouchTracker {
    /// Keyed by Android's pointer id.
    ids: TouchIds<i32>,
}

impl TouchTracker {
    /// Translates one motion event into zero or more touch events. `scale` is the number of
    /// physical pixels per logical pixel.
    pub(crate) fn translate(&mut self, event: &MotionEvent<'_>, scale: f32) -> Vec<TouchEvent> {
        let position =
            |x: f32, y: f32| -> Point<Pixels> { Point::new(px(x / scale), px(y / scale)) };
        let mut events = Vec::new();
        match event.action() {
            MotionAction::Down | MotionAction::PointerDown => {
                let pointer = event.pointer_at_index(event.pointer_index());
                if let Some(id) = self.ids.start(pointer.pointer_id()) {
                    events.push(touch(
                        id,
                        TouchPhase::Started,
                        position(pointer.x(), pointer.y()),
                    ));
                }
            }
            MotionAction::Move => {
                for pointer in event.pointers() {
                    if let Some(id) = self.ids.active(pointer.pointer_id()) {
                        events.push(touch(
                            id,
                            TouchPhase::Moved,
                            position(pointer.x(), pointer.y()),
                        ));
                    }
                }
            }
            MotionAction::Up | MotionAction::PointerUp => {
                let pointer = event.pointer_at_index(event.pointer_index());
                if let Some(id) = self.ids.end(pointer.pointer_id()) {
                    events.push(touch(
                        id,
                        TouchPhase::Ended,
                        position(pointer.x(), pointer.y()),
                    ));
                }
            }
            MotionAction::Cancel => {
                for pointer in event.pointers() {
                    if let Some(id) = self.ids.end(pointer.pointer_id()) {
                        events.push(touch(
                            id,
                            TouchPhase::Cancelled,
                            position(pointer.x(), pointer.y()),
                        ));
                    }
                }
                // A touch Android left out of the cancel is cancelled too, so none is left open.
                let first = event.pointer_at_index(0);
                let at = position(first.x(), first.y());
                events.extend(
                    self.ids
                        .end_all()
                        .map(|id| touch(id, TouchPhase::Cancelled, at)),
                );
            }
            // Hover, wheel and button actions come from mice and styluses, which the glue's
            // default filter (touchscreen sources only) does not deliver anyway.
            _ => {}
        }
        events
    }

    /// Cancels every touch in flight, when the window goes away mid-gesture.
    pub(crate) fn cancel_all(&mut self, last_position: Point<Pixels>) -> Vec<TouchEvent> {
        self.ids
            .end_all()
            .map(|id| touch(id, TouchPhase::Cancelled, last_position))
            .collect()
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
