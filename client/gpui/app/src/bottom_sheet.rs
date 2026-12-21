//! A sheet of choices at the bottom of a touch screen, as the TypeScript client's `Drawer` at the
//! `bottom` edge: a message's actions, or a picker. It is a dialog (`Dialog::bottom_sheet`), so it
//! opens over a dialog, keeps the focus in it, and gives it back as it goes.

use crate::dialogs::{self, Enter};
use crate::message_actions::ACTION_ICON;
use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::component::{Icon, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// Opens a sheet that `build` fills, named `label` for assistive technology alone.
#[cfg_attr(debug_assertions, track_caller)]
pub fn open(
    window: &mut Window,
    cx: &mut App,
    label: impl Into<SharedString>,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    let label = label.into();
    dialogs::open(window, cx, Enter::Nothing, move |dialog, window, cx| {
        build(dialog.title(label.clone()).bottom_sheet(), window, cx)
    })
}

/// What a choice of a sheet does, once the sheet is on its way out.
pub(crate) type OnPress = Rc<dyn Fn(&mut Window, &mut App)>;

/// One choice of a sheet of them, as a row: its icon, then its name, across the sheet's width.
/// Pressing it puts the sheet away before it does anything, so what it opens opens in the
/// sheet's place, and what it focuses keeps the focus the sheet gives back.
#[derive(IntoElement)]
pub struct Choice {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    disabled: bool,
    danger: bool,
    on_press: Option<OnPress>,
}

impl Choice {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<Icon>,
        label: impl Into<SharedString>,
    ) -> Choice {
        Choice {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            disabled: false,
            danger: false,
            on_press: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Choice {
        self.disabled = disabled;
        self
    }

    /// Whether it destroys something, and is coloured to say so.
    pub fn danger(mut self, danger: bool) -> Choice {
        self.danger = danger;
        self
    }

    pub fn on_press(mut self, on_press: impl Fn(&mut Window, &mut App) + 'static) -> Choice {
        self.on_press = Some(Rc::new(on_press));
        self
    }
}

impl RenderOnce for Choice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let (ink, icon_ink) = if self.danger {
            (tokens.danger, tokens.danger)
        } else {
            (tokens.ink, tokens.ink_muted)
        };
        // gpui-base's button: the kit's own centres what it holds, and has no icon apart from its
        // label.
        base::Button::new(self.id)
            .accessibility_label(self.label.clone())
            .disabled(self.disabled)
            .when(self.disabled, |row| row.opacity(0.5))
            .flex()
            .flex_row_dir(cx)
            .w_full()
            .flex_none()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .text_color(ink)
            .child(
                self.icon
                    .flex_none()
                    .size(px(ACTION_ICON))
                    .text_color(icon_ink),
            )
            .child(div().flex_1().min_w_0().text_start(cx).child(self.label))
            .focus_visible(|row| row.bg(tokens.surface_hover))
            .active(|row| row.bg(tokens.surface_hover))
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                if let Some(on_press) = &self.on_press {
                    on_press(window, cx);
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::open;
    use gpui_kit::component::{Root, WindowExt as _};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, BackGestureEvent, BackGesturePhase, Bounds, Context, Entity, FocusHandle,
        InputEvent as _, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _,
        Pixels, Render, Size, Styled as _, TestAppContext, TouchEvent, TouchId, TouchPhase,
        VisualTestContext, Window, div, point, px, size,
    };
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    const ROW: Pixels = px(50.);
    /// How far a finger goes before it moves anything, which what it then moves does not go.
    const SLOP: Pixels = px(8.);
    const WINDOW: Size<Pixels> = size(px(400.), px(800.));

    /// What the sheet opens over, focused.
    struct Beneath(FocusHandle);

    impl Render for Beneath {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().track_focus(&self.0).size_full()
        }
    }

    struct Sheeted<'a> {
        cx: &'a mut VisualTestContext,
        beneath: Entity<Beneath>,
        first: FocusHandle,
    }

    /// A window a sheet of `rows` rows is open in.
    fn sheeted<'a>(cx: &'a mut TestAppContext, rows: usize) -> Sheeted<'a> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let beneath = cx.new(|cx| Beneath(cx.focus_handle()));
        let shown = beneath.clone();
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(shown, window, cx));
        cx.simulate_resize(WINDOW);
        let first = cx.update(|window, cx| {
            beneath.read(cx).0.clone().focus(window, cx);
            cx.focus_handle().tab_stop(true)
        });
        let mut sheeted = Sheeted { cx, beneath, first };
        sheeted.open(rows);
        sheeted
    }

    impl Sheeted<'_> {
        fn open(&mut self, rows: usize) {
            let first = self.first.clone();
            self.cx.update(|window, cx| {
                open(window, cx, "Choices", move |sheet, _, _| {
                    let first = first.clone();
                    sheet.children((0..rows).map(move |row| {
                        let choice = div().id(row).flex_none().h(ROW);
                        if row == 0 {
                            choice.track_focus(&first)
                        } else {
                            choice
                        }
                    }))
                })
            });
            self.settle();
        }

        fn settle(&mut self) {
            self.cx.run_until_parked();
            for _ in 0..2 {
                self.draw();
            }
        }

        fn draw(&mut self) {
            self.cx.update(|window, cx| window.render_frame(cx));
        }

        fn bounds(&mut self) -> Bounds<Pixels> {
            self.cx.debug_bounds("dialog-0").expect("an open sheet")
        }

        fn is_open(&mut self) -> bool {
            self.cx.update(|window, cx| window.has_active_dialog(cx))
        }

        /// A finger's touch at `y`, `after` milliseconds from the one before it.
        fn touch(&mut self, phase: TouchPhase, y: f32, after: u64) {
            self.cx
                .executor()
                .advance_clock(Duration::from_millis(after));
            self.cx.simulate_event(TouchEvent {
                id: TouchId(1),
                phase,
                position: point(px(200.), px(y)),
                predicted_position: None,
                force: None,
            });
            self.draw();
        }

        /// Pulls from `from` down by `by`, slowly, without letting go.
        fn pull(&mut self, from: f32, by: f32) {
            self.touch(TouchPhase::Started, from, 0);
            for step in 1..=10u8 {
                self.touch(TouchPhase::Moved, from + by * f32::from(step) / 10., 100);
            }
        }

        fn back(&mut self, phase: BackGesturePhase) -> bool {
            self.cx.update(|window, cx| {
                let event = BackGestureEvent {
                    phase,
                    start_position: point(px(200.), px(400.)),
                    progress: 0.,
                };
                window
                    .dispatch_event(event.to_platform_input(), cx)
                    .default_prevented
            })
        }
    }

    #[gpui_kit::test]
    fn it_lies_across_the_bottom_and_keeps_the_focus(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        let bounds = sheet.bounds();
        assert_eq!((bounds.left(), bounds.right()), (px(0.), WINDOW.width));
        assert_eq!(bounds.bottom(), WINDOW.height);
        assert!(bounds.size.height >= ROW * 4. && bounds.size.height < ROW * 5.);
        let (first, beneath) = (sheet.first.clone(), sheet.beneath.clone());
        sheet.cx.update(|window, cx| {
            assert!(!beneath.read(cx).0.is_focused(window));
            assert!(!first.is_focused(window), "it opens on no choice");
        });
        for _ in 0..3 {
            sheet.cx.simulate_keystrokes("tab");
            sheet.cx.update(|window, _| {
                assert!(first.is_focused(window), "Tab stays in it");
            });
        }

        sheet.cx.simulate_keystrokes("escape");
        sheet.settle();
        assert!(!sheet.is_open());
        sheet.cx.update(|window, cx| {
            assert!(beneath.read(cx).0.is_focused(window));
        });
    }

    #[gpui_kit::test]
    fn what_it_holds_scrolls_within_most_of_the_window(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 40);
        assert_eq!(sheet.bounds().size.height, WINDOW.height * 0.85);
    }

    #[gpui_kit::test]
    fn a_press_above_it_puts_it_away(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        let inside = sheet.bounds().origin + point(px(20.), px(60.));
        sheet.cx.simulate_click(inside, Modifiers::default());
        sheet.settle();
        assert!(sheet.is_open());
        sheet
            .cx
            .simulate_click(point(px(200.), px(300.)), Modifiers::default());
        sheet.settle();
        assert!(!sheet.is_open());
    }

    #[gpui_kit::test]
    fn the_back_gesture_puts_it_away(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        assert!(sheet.back(BackGesturePhase::Started), "it claims it");
        sheet.back(BackGesturePhase::Cancelled);
        assert!(sheet.is_open());
        sheet.back(BackGesturePhase::Started);
        sheet.back(BackGesturePhase::Committed);
        sheet.settle();
        assert!(!sheet.is_open());
        assert!(!sheet.back(BackGesturePhase::Started));
    }

    #[gpui_kit::test]
    fn it_follows_a_finger_and_goes_the_way_it_is_mostly(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        let rest = sheet.bounds().top();
        sheet.pull(650., 60.);
        assert_eq!(sheet.bounds().top(), rest + px(60.) - SLOP);
        // Up past where it rests it does not go.
        sheet.touch(TouchPhase::Moved, 600., 100);
        assert_eq!(sheet.bounds().top(), rest);
        sheet.touch(TouchPhase::Ended, 600., 100);
        sheet.pull(650., 80.);
        sheet.touch(TouchPhase::Ended, 730., 100);
        sheet.settle();
        assert!(sheet.is_open(), "less than half was pulled away");
        assert_eq!(sheet.bounds().top(), rest);

        sheet.pull(650., 140.);
        sheet.touch(TouchPhase::Ended, 790., 100);
        sheet.settle();
        assert!(!sheet.is_open(), "more than half was pulled away");
    }

    #[gpui_kit::test]
    fn it_goes_the_way_it_is_thrown(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        // Most of it away, thrown back up.
        sheet.pull(650., 140.);
        for y in [780., 765., 750.] {
            sheet.touch(TouchPhase::Moved, y, 16);
        }
        sheet.touch(TouchPhase::Ended, 750., 4);
        sheet.settle();
        assert!(sheet.is_open());

        // Little of it away, thrown down.
        sheet.touch(TouchPhase::Started, 650., 1000);
        for y in [665., 680., 695.] {
            sheet.touch(TouchPhase::Moved, y, 16);
        }
        sheet.touch(TouchPhase::Ended, 695., 4);
        sheet.settle();
        assert!(!sheet.is_open());
    }

    #[gpui_kit::test]
    fn it_is_thrown_by_moves_that_waited_behind_a_slow_frame(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        let late = |sheet: &mut Sheeted, phase, y, after, delay| {
            let delay = Duration::from_millis(delay);
            sheet.cx.simulate_input_delay(delay);
            sheet.touch(phase, y, after);
        };
        // All but the press heard at once, 60 ms on.
        sheet.touch(TouchPhase::Started, 650., 0);
        late(&mut sheet, TouchPhase::Moved, 665., 60, 44);
        late(&mut sheet, TouchPhase::Moved, 680., 0, 28);
        late(&mut sheet, TouchPhase::Moved, 695., 0, 12);
        late(&mut sheet, TouchPhase::Ended, 695., 0, 8);
        sheet.settle();
        assert!(!sheet.is_open(), "it was thrown down");

        // Moved as far, and at rest when it lifted, though both were heard at once.
        sheet.open(4);
        late(&mut sheet, TouchPhase::Started, 650., 1000, 0);
        late(&mut sheet, TouchPhase::Moved, 665., 260, 244);
        late(&mut sheet, TouchPhase::Moved, 695., 0, 212);
        late(&mut sheet, TouchPhase::Ended, 695., 0, 0);
        sheet.settle();
        assert!(sheet.is_open(), "it was let go of at rest");
    }

    #[gpui_kit::test]
    fn a_pull_scrolls_what_is_scrolled_down_first(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 40);
        let rest = sheet.bounds().top();
        // Up, its content scrolls.
        sheet.touch(TouchPhase::Started, 600., 0);
        for y in [580., 550., 500.] {
            sheet.touch(TouchPhase::Moved, y, 100);
        }
        sheet.touch(TouchPhase::Ended, 500., 200);
        // Down, it scrolls back and goes on scrolling, though it comes to its top.
        sheet.pull(400., 80.);
        sheet.touch(TouchPhase::Moved, 700., 100);
        assert_eq!(sheet.bounds().top(), rest);
        sheet.touch(TouchPhase::Ended, 700., 200);
        // The next pull is the sheet's.
        sheet.pull(400., 80.);
        assert_eq!(sheet.bounds().top(), rest + px(80.) - SLOP);
    }

    #[gpui_kit::test]
    fn a_pull_is_left_to_what_scrolls_by_itself(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 0);
        sheet.cx.update(|window, cx| window.close_dialog(cx));
        sheet.settle();
        let scrolled = Rc::new(Cell::new(true));
        let scrolls = scrolled.clone();
        sheet.cx.update(|window, cx| {
            open(window, cx, "A picker", move |sheet, _, _| {
                let scrolls = scrolls.clone();
                sheet
                    .bottom_sheet_scrolls_up(move |at, _| at.y > px(650.) && scrolls.get())
                    .child(div().h(px(300.)))
            })
        });
        sheet.settle();
        let rest = sheet.bounds().top();
        sheet.pull(700., 60.);
        sheet.touch(TouchPhase::Ended, 760., 200);
        assert_eq!(sheet.bounds().top(), rest);
        // Above what scrolls, and once that is at its top, the pull is the sheet's.
        sheet.pull(600., 60.);
        assert_eq!(sheet.bounds().top(), rest + px(60.) - SLOP);
        sheet.touch(TouchPhase::Ended, 660., 200);
        scrolled.set(false);
        sheet.pull(700., 60.);
        assert_eq!(sheet.bounds().top(), rest + px(60.) - SLOP);
    }

    #[gpui_kit::test]
    fn it_slides_its_height_or_fades_where_motion_is_reduced(cx: &mut TestAppContext) {
        let mut sheet = sheeted(cx, 4);
        for reduced in [false, true] {
            sheet.cx.update(|window, cx| {
                window.close_dialog(cx);
                cx.set_reduce_motion(false);
                cx.set_global(gpui_kit::base::SystemReducedMotion(reduced));
            });
            sheet.cx.executor().advance_clock(Duration::from_secs(2));
            sheet.settle();
            sheet.open(4);
            let first = sheet.bounds().top();
            sheet.cx.executor().advance_clock(Duration::from_secs(2));
            sheet.settle();
            let rest = sheet.bounds().top();
            assert_eq!(rest + sheet.bounds().size.height, WINDOW.height);
            if reduced {
                assert_eq!(first, rest);
            } else {
                assert!(
                    first > rest + ROW,
                    "it began at {first} and rests at {rest}"
                );
            }
        }
    }
}
