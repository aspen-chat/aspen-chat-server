//! A channel's foot at rest: the typing line over the message box's form, which holds an empty
//! one-line box beside its buttons. The user bar at the sidebar's foot is as tall, so the rules
//! over the two meet in one line, as the TypeScript client's `composer-foot-height` holds them.
//! The composer is drawn with these dimensions and the user bar adds them up, so the two cannot
//! drift apart: a change to the composer's padding, box, or buttons is a change here. Anything
//! more in the form (a reply, a file, a second line) makes the composer alone taller.

use crate::message_text::{BODY, LINE_HEIGHT, MessageText};
use gpui_kit::component::Size;
use gpui_kit::{App, Pixels, Rems, Window, px, rems};

/// The typing line's height: one line of message text at the normal size and spacing.
pub const TYPING_LINE: Rems = rems(BODY.0 * LINE_HEIGHT);
/// The rule over the form, between it and the typing line (`--composer-rule`).
pub const FORM_RULE: Pixels = px(1.);
/// The form's padding above the box and below it (`--composer-pad-top` and
/// `--composer-pad-bottom`).
pub const FORM_PAD_TOP: Pixels = px(12.);
pub const FORM_PAD_BOTTOM: Pixels = px(4.);
/// The height of the box's buttons, and the least height of the box (`composer-control`).
pub const CONTROL: Pixels = px(42.);
/// The rule about the box, which the text input draws.
const BOX_RULE: Pixels = px(1.);

/// The foot's height at rest: the typing line, then the form around the box holding one line of
/// its text at the message text size and spacing ([`MessageText::field`]), within the text
/// input's own padding and rule, or around its buttons, whichever is taller. Each length is added
/// as layout gives it, rounded to the window's device pixels on its own, so the sum is the
/// composer's height at every zoom and not a device pixel off it; a line's height is first
/// rounded to a whole pixel (`TextStyle::line_height_in_pixels`).
pub fn foot_height(window: &Window, cx: &App) -> Pixels {
    let rem = window.rem_size();
    let line = MessageText::current(cx)
        .field_line_height()
        .to_pixels(rem)
        .round();
    let edge = window.pixel_snap(Size::default().input_py()) + window.laid_out_stroke(BOX_RULE);
    let boxed = (window.laid_out_measure(line) + edge * 2.).max(window.pixel_snap(CONTROL));
    window.pixel_snap(TYPING_LINE.to_pixels(rem))
        + window.laid_out_stroke(FORM_RULE)
        + window.pixel_snap(FORM_PAD_TOP)
        + boxed
        + window.pixel_snap(FORM_PAD_BOTTOM)
}
