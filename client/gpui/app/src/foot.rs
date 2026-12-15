//! A channel's foot at rest: the typing line over the message box's form, which holds an empty
//! one-line box beside its buttons. The user bar at the sidebar's foot is as tall, so the rules
//! over the two meet in one line, as the TypeScript client's `composer-foot-height` holds them.
//! The composer is drawn with these dimensions and the user bar adds them up, so the two cannot
//! drift apart: a change to the composer's padding, box, or buttons is a change here.

use crate::message_text::{BODY, LINE_HEIGHT};
use gpui_kit::{Pixels, Rems, Window, px, rems};

/// The typing line's height: one line of message text at the normal size and spacing.
pub const TYPING_LINE: Rems = rems(BODY.0 * LINE_HEIGHT);
/// The form's padding above the box and below it.
pub const FORM_PAD_TOP: Pixels = px(8.);
pub const FORM_PAD_BOTTOM: Pixels = px(4.);
/// The height of the box's buttons and of the box holding one line (`composer-control`).
pub const CONTROL: Pixels = px(42.);

/// The foot's height at rest.
pub fn foot_height(window: &Window) -> Pixels {
    TYPING_LINE.to_pixels(window.rem_size()) + FORM_PAD_TOP + CONTROL + FORM_PAD_BOTTOM
}
