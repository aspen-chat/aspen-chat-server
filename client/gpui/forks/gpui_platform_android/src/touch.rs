//! `MotionEvent` to GPUI's raw touch events.
//!
//! GPUI recognizes taps, pans, flings and long presses from `TouchEvent`s itself, so the
//! platform only reports which finger went where. Android hands each finger a pointer id that
//! it reuses for later touches, while GPUI wants an id that is never reused; the tracker maps
//! one to the other.

use std::collections::HashMap;

use android_activity::input::{MotionAction, MotionEvent};
use gpui::{Pixels, Point, TouchEvent, TouchId, TouchPhase, px};

#[derive(Default)]
pub(crate) struct TouchTracker {
    active: HashMap<i32, TouchId>,
    next_id: u64,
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
                let id = TouchId(self.next_id);
                self.next_id += 1;
                self.active.insert(pointer.pointer_id(), id);
                events.push(touch(
                    id,
                    TouchPhase::Started,
                    position(pointer.x(), pointer.y()),
                ));
            }
            MotionAction::Move => {
                for pointer in event.pointers() {
                    if let Some(&id) = self.active.get(&pointer.pointer_id()) {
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
                if let Some(id) = self.active.remove(&pointer.pointer_id()) {
                    events.push(touch(
                        id,
                        TouchPhase::Ended,
                        position(pointer.x(), pointer.y()),
                    ));
                }
            }
            MotionAction::Cancel => {
                for pointer in event.pointers() {
                    if let Some(id) = self.active.remove(&pointer.pointer_id()) {
                        events.push(touch(
                            id,
                            TouchPhase::Cancelled,
                            position(pointer.x(), pointer.y()),
                        ));
                    }
                }
                self.active.clear();
            }
            // Hover, wheel and button actions come from mice and styluses, which the glue's
            // default filter (touchscreen sources only) does not deliver anyway.
            _ => {}
        }
        events
    }

    /// Cancels every touch in flight, when the window goes away mid-gesture.
    pub(crate) fn cancel_all(&mut self, last_position: Point<Pixels>) -> Vec<TouchEvent> {
        self.active
            .drain()
            .map(|(_, id)| touch(id, TouchPhase::Cancelled, last_position))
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
