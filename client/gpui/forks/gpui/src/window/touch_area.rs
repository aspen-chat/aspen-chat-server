//! Aspen fork: what a finger presses near ([`Window::set_touch_area`]).

use super::{Frame, Hitbox, HitboxBehavior, HitboxId, Window};
use crate::{Bounds, ContentMask, Pixels, Point, bounds, px, size};
use smallvec::SmallVec;

/// What a press does on a hitbox that answers one.
#[derive(Copy, Clone, Debug)]
pub(crate) enum Control {
    /// It is pressed anywhere in it, and in the touch area around it that this does not clip.
    Pressed(ContentMask<Pixels>),
    /// It is pressed only where it draws something to press, as a link within a paragraph is.
    PressedWithin,
    /// A finger presses what is behind it.
    Passed,
}

/// `drawn`, widened about its middle to be no less than `area` either way.
fn widened(drawn: Bounds<Pixels>, area: Pixels) -> Bounds<Pixels> {
    let size = size(drawn.size.width.max(area), drawn.size.height.max(area));
    let middle = drawn.center();
    bounds(
        crate::point(middle.x - size.width / 2., middle.y - size.height / 2.),
        size,
    )
}

/// The square of how far `position` is from `drawn`, 0 within it.
fn distance(drawn: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let beyond = |from: Pixels, to: Pixels, at: Pixels| f32::from((from - at).max(at - to).max(px(0.)));
    let across = beyond(drawn.left(), drawn.right(), position.x);
    let down = beyond(drawn.top(), drawn.bottom(), position.y);
    across * across + down * down
}

fn contains(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    outer.left() <= inner.left()
        && outer.right() >= inner.right()
        && outer.top() <= inner.top()
        && outer.bottom() >= inner.bottom()
}

impl Frame {
    /// The control a press at `position` reaches by its touch area alone: the nearest whose area
    /// `position` is in and nothing covers there. A control pressed where it is drawn keeps the
    /// press unless it has room to spare, being no smaller than the area, or the other is within
    /// it, as a button at the end of a row is.
    pub(crate) fn reached_by_touch(
        &self,
        position: Point<Pixels>,
        area: Pixels,
    ) -> Option<HitboxId> {
        let mut near = SmallVec::<[&Hitbox; 4]>::new();
        let mut pressed = None;
        for hitbox in self.hitboxes.iter().rev() {
            let control = self.controls.get(&hitbox.id);
            if matches!(control, Some(Control::Passed)) {
                continue;
            }
            if hitbox
                .bounds
                .intersect(&hitbox.content_mask.bounds)
                .contains(&position)
            {
                if control.is_some() {
                    pressed = Some(hitbox.bounds);
                    break;
                }
                if hitbox.behavior != HitboxBehavior::Normal {
                    break;
                }
            } else if let Some(Control::Pressed(clip)) = control
                && widened(hitbox.bounds, area)
                    .intersect(&clip.bounds)
                    .contains(&position)
            {
                near.push(hitbox);
            }
        }
        let kept = pressed
            .filter(|pressed| pressed.size.width < area || pressed.size.height < area);
        near.into_iter()
            .filter(|hitbox| kept.is_none_or(|kept| contains(kept, hitbox.bounds)))
            .min_by(|one, other| {
                distance(one.bounds, position).total_cmp(&distance(other.bounds, position))
            })
            .map(|hitbox| hitbox.id)
    }
}

impl Window {
    /// Aspen fork: has every control (an element with a click listener, or a
    /// [`touch_control`](crate::InteractiveElement::touch_control)) answer a press anywhere in
    /// a square this large about its middle, however small it is drawn, without moving anything.
    /// `None`, as a window starts, has each answer only where it is drawn, as suits a mouse.
    /// Between two whose areas overlap, the nearer is pressed, and what is clipped away from a
    /// control's area, or covered, is none of it.
    pub fn set_touch_area(&mut self, area: Option<Pixels>) {
        self.touch_area = area;
    }

    /// Aspen fork: see [`Self::set_touch_area`]. A control that stands against another of its kind,
    /// as a menu's items do, is drawn larger where this is set, since the two share what is
    /// between them.
    pub fn touch_area(&self) -> Option<Pixels> {
        self.touch_area
    }

    /// Aspen fork: where the control a press at `position` reaches is drawn.
    pub fn control_at(&self, position: Point<Pixels>) -> Option<Bounds<Pixels>> {
        let hit_test = self.rendered_frame.hit_test(position, self.touch_area);
        hit_test.ids[..hit_test.hover_hitbox_count]
            .iter()
            .find(|id| match self.rendered_frame.controls.get(id) {
                Some(Control::Pressed(_) | Control::PressedWithin) => true,
                Some(Control::Passed) | None => false,
            })
            .and_then(|id| {
                let hitboxes = &self.rendered_frame.hitboxes;
                hitboxes.iter().find(|hitbox| hitbox.id == *id)
            })
            .map(|hitbox| hitbox.bounds)
    }

    /// Says a press on `hitbox` does something.
    pub(crate) fn mark_control(&mut self, hitbox: HitboxId, control: Control) {
        self.next_frame.controls.insert(hitbox, control);
    }
}
