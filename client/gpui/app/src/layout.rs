//! Where the window stands against the TypeScript client's one layout breakpoint
//! (`core::layout::medium_screen`).

use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, Direction};
use aspen_client_core::layout::{medium_screen, medium_width};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Icon as Glyph;
use gpui_kit::component::button::{Button, ButtonCustomVariant};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, Hsla, IntoElement, Length, ParentElement as _, Pixels, Styled as _,
    Window, div, px, rems,
};

/// How large a square about a control's middle answers a finger, however small the control is
/// drawn (`tap-target`, the smallest a fingertip reliably hits).
pub const TOUCH_AREA: Pixels = px(44.);

/// Whether the window lays out as a wide screen (`useMediaQuery(MEDIUM_SCREEN)`): a phone's
/// finger is the coarse pointer that makes a short window a phone's.
pub fn medium_window(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let rem = f32::from(window.rem_size());
    let fine_pointer = !touch_only();
    medium_screen(
        f32::from(viewport.width) / rem,
        f32::from(viewport.height) / rem,
        fine_pointer,
    )
}

/// Whether the window is as wide as a medium one, however short it is
/// (`useMediaQuery(MEDIUM_WIDTH)`): a phone held upright is narrower, and held sideways is not.
pub fn medium_width_window(window: &Window) -> bool {
    medium_width(f32::from(window.viewport_size().width) / f32::from(window.rem_size()))
}

/// How large a small button is drawn under a finger where 8px lie between it and the next: from the
/// middle of one to the next's is [`TOUCH_AREA`].
pub const FINGER_BUTTON: Pixels = px(36.);

/// The least a button of a bar is drawn under a finger, where its neighbours leave it
/// [`TOUCH_AREA`].
const BAR_FINGER_BUTTON: f32 = 32.;

/// A button that is only an icon, `side` pixels across with `pad` pixels around it, as the
/// TypeScript client makes one of an icon's size and the button's padding.
pub trait IconButton {
    fn around(self, icon: impl Into<Glyph>, side: f32, pad: f32) -> Self;

    /// As [`IconButton::around`], one of a bar, which a finger gets larger.
    fn in_a_bar(self, icon: impl Into<Glyph>, side: f32, pad: f32) -> Self;
}

impl IconButton for Button {
    fn around(self, icon: impl Into<Glyph>, side: f32, pad: f32) -> Self {
        self.icon(icon.into().size(px(side)))
            .size(px(side + 2. * pad))
    }

    fn in_a_bar(self, icon: impl Into<Glyph>, side: f32, pad: f32) -> Self {
        let button = self.around(icon, side, pad);
        if touch_only() && side + 2. * pad < BAR_FINGER_BUTTON {
            button.size(px(BAR_FINGER_BUTTON))
        } else {
            button
        }
    }
}

/// A button of the common size in a row with a large one.
pub trait BesideLarge {
    /// As tall as the large one, as a row stretches its buttons in the TypeScript client.
    fn beside_large(self) -> Self;
}

impl BesideLarge for Button {
    fn beside_large(self) -> Self {
        self.h(rems(2.5))
    }
}

/// How a button whose words are in `ink`, pointed at or not, is drawn on `ground`, and on `pointed`
/// while it is pointed at or pressed; a ghost button's words take the full ink then.
pub fn toned(
    ink: impl Into<Hsla>,
    ground: impl Into<Hsla>,
    pointed: impl Into<Hsla>,
    cx: &App,
) -> ButtonCustomVariant {
    let pointed = pointed.into();
    ButtonCustomVariant::new(cx)
        .foreground(ink.into())
        .color(ground.into())
        .hover(pointed)
        .active(pointed)
}

/// How a button of the accent's words alone is drawn, for what a list offers to do besides itself.
pub fn accent_words(cx: &App) -> ButtonCustomVariant {
    let tokens = cx.tokens();
    toned(
        tokens.accent,
        gpui_kit::transparent_black(),
        tokens.surface_hover,
        cx,
    )
}

/// 1 where the inline end is the right, -1 where it is the left, by which a distance across the
/// window becomes one along the way text runs.
pub fn toward_end() -> f64 {
    match i18n::shown().direction {
        Direction::LeftToRight => 1.,
        Direction::RightToLeft => -1.,
    }
}

/// `cells`, each in its place in a grid of `columns`: row after row, each from the inline start,
/// where gpui by itself places them from the left.
pub fn in_grid(cells: Vec<AnyElement>, columns: u16) -> impl Iterator<Item = Div> {
    let columns = columns as i16;
    let from_the_left = toward_end() > 0.;
    // A grid's lines are counted from 1.
    let places = (1..).flat_map(move |row| (0..columns).map(move |column| (row, column)));
    places.zip(cells).map(move |((row, column), cell)| {
        let line = if from_the_left {
            1 + column
        } else {
            columns - column
        };
        // A grid of its own, so a cell fills its place both ways.
        div()
            .grid()
            .grid_cols(1)
            .grid_rows(1)
            .min_w_0()
            .min_h_0()
            .row_start(row)
            .col_start(line)
            .child(cell)
    })
}

/// The level of the heading that titles a pane of the conversation (a channel's, a DM's, a
/// thread's): 1 on one pane, where the pane is the page alone and its title the page's, and 2
/// beside the sidebar, whose title is the page's.
pub fn pane_heading_level(window: &Window) -> usize {
    if medium_window(window) { 2 } else { 1 }
}

/// A list, `width` wide, and beside it what was picked in it; on one pane the list is above, each
/// the whole width (`flex flex-col gap-4 md:flex-row`).
pub fn list_and_pick(
    list: impl IntoElement,
    width: Length,
    pick: Option<impl IntoElement>,
    window: &Window,
    cx: &App,
) -> Div {
    let beside = medium_window(window);
    div()
        .flex()
        .w_full()
        .gap_4()
        .map(|panes| match beside {
            true => panes.flex_row_dir(cx).items_start(),
            false => panes.flex_col(),
        })
        .child(
            div()
                .flex_none()
                .map(|pane| match beside {
                    true => pane.w(width),
                    false => pane.w_full(),
                })
                .child(list),
        )
        .children(pick.map(|pick| {
            div()
                .min_w_0()
                .map(|pane| match beside {
                    true => pane.flex_1(),
                    false => pane.w_full(),
                })
                .child(pick)
        }))
}

/// Whether the device's one pointer is a finger (`(pointer: coarse)` with no fine pointer, the
/// TypeScript client's `touchOnly`): a phone's or a tablet's, whatever the window's size. A
/// browser says it of the device it runs on.
#[cfg(not(target_family = "wasm"))]
pub fn touch_only() -> bool {
    #[cfg(test)]
    if testing::TOUCH_ONLY.get() {
        return true;
    }
    cfg!(any(target_os = "ios", target_os = "android"))
}

#[cfg(test)]
pub mod testing {
    use std::cell::Cell;

    thread_local! {
        pub(super) static TOUCH_ONLY: Cell<bool> = const { Cell::new(false) };
    }

    /// Has this thread's test run as on a device whose one pointer is a finger, until dropped.
    pub struct TouchOnly(());

    impl TouchOnly {
        pub fn new() -> TouchOnly {
            TOUCH_ONLY.set(true);
            TouchOnly(())
        }
    }

    impl Drop for TouchOnly {
        fn drop(&mut self) {
            TOUCH_ONLY.set(false);
        }
    }
}

#[cfg(target_family = "wasm")]
pub use browser::{follow_pointer, touch_only};

#[cfg(target_family = "wasm")]
mod browser {
    use crate::web_page::MediaQuery;
    use futures::StreamExt as _;
    use gpui_kit::{App, Task};

    const TOUCH_ONLY: &str = "(hover: none) and (pointer: coarse)";

    thread_local! {
        static QUERY: Option<MediaQuery> = MediaQuery::new(TOUCH_ONLY);
    }

    pub fn touch_only() -> bool {
        QUERY.with(|query| query.as_ref().is_some_and(MediaQuery::matches))
    }

    /// Draws every window again when the answer changes, as when a tablet is given a keyboard
    /// with a touchpad, for as long as the task is held.
    pub fn follow_pointer(cx: &App) -> Task<()> {
        let changes = QUERY.with(|query| query.as_ref().map(MediaQuery::changes));
        cx.spawn(async move |cx| {
            let Some(mut changes) = changes else {
                return;
            };
            while changes.next().await.is_some() {
                cx.update(|cx| cx.refresh_windows());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, ElementId, Pixels, TestAppContext, div, point, rgb, size};

    /// Controls by name, each where it is drawn: left, top, width, and height.
    struct Drawn(&'static [(&'static str, [f32; 4])]);

    impl Render for Drawn {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .children(self.0.iter().map(|(name, [x, y, width, height])| {
                    div()
                        .id(ElementId::from(*name))
                        .absolute()
                        .left(px(*x))
                        .top(px(*y))
                        .w(px(*width))
                        .h(px(*height))
                        .bg(rgb(0))
                        .on_click(|_, _, _| {})
                }))
        }
    }

    /// The name of the control a press at each of `points` reaches.
    fn reached(
        cx: &mut TestAppContext,
        drawn: &'static [(&'static str, [f32; 4])],
        area: Option<Pixels>,
        points: &[(f32, f32)],
    ) -> Vec<Option<&'static str>> {
        let window = cx.add_window(|window, _| {
            window.set_touch_area(area);
            Drawn(drawn)
        });
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                points
                    .iter()
                    .map(|(x, y)| {
                        let at = window.control_at(point(px(*x), px(*y)))?;
                        let found = drawn.iter().find(|(_, [left, top, width, height])| {
                            at.origin == point(px(*left), px(*top))
                                && at.size == size(px(*width), px(*height))
                        });
                        Some(found.expect("a control that was drawn").0)
                    })
                    .collect()
            })
            .unwrap()
    }

    #[gpui_kit::test]
    fn a_small_control_answers_a_finger_around_it(cx: &mut TestAppContext) {
        const DRAWN: &[(&str, [f32; 4])] = &[("small", [100., 100., 20., 20.])];
        let points = [(110., 110.), (89., 131.), (87., 110.), (110., 133.)];
        assert_eq!(
            reached(cx, DRAWN, Some(TOUCH_AREA), &points),
            [Some("small"), Some("small"), None, None]
        );
        assert_eq!(
            reached(cx, DRAWN, None, &points),
            [Some("small"), None, None, None]
        );
    }

    #[gpui_kit::test]
    fn between_two_controls_the_nearer_is_pressed(cx: &mut TestAppContext) {
        const DRAWN: &[(&str, [f32; 4])] = &[
            ("first", [100., 100., 20., 20.]),
            ("second", [124., 100., 20., 20.]),
        ];
        // Within the first, though in the second's area, and to either side of halfway between.
        let points = [(119., 110.), (121., 110.), (123., 110.)];
        assert_eq!(
            reached(cx, DRAWN, Some(TOUCH_AREA), &points),
            [Some("first"), Some("first"), Some("second")]
        );
    }

    #[gpui_kit::test]
    fn a_row_gives_way_to_its_own_button_and_to_no_other_rows(cx: &mut TestAppContext) {
        const DRAWN: &[(&str, [f32; 4])] = &[
            ("row", [0., 100., 300., 32.]),
            ("next row", [0., 132., 300., 32.]),
            ("options", [270., 106., 20., 20.]),
        ];
        let points = [(260., 116.), (280., 130.), (280., 134.), (200., 116.)];
        assert_eq!(
            reached(cx, DRAWN, Some(TOUCH_AREA), &points),
            [
                Some("options"),
                Some("options"),
                Some("next row"),
                Some("row")
            ]
        );
    }
}
