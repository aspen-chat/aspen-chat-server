//! A picture made full screen: drawn over the whole window, letterboxed, with the window itself made
//! full screen for as long as it shows ([`Filling`]), as a message's video is too (`players`). The
//! call's are someone's camera or a shared screen. Escape, F, a double click, or the button in its
//! corner leave it, as does the picture's ceasing to be shown (the camera turned off, the share
//! ended, the call left, the stage left).

use super::live::{Calls, Expanded};
use crate::icons::Icon;
use crate::person_chip::name_in;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use gpui_kit::base::claims_back;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon as KitIcon, Sizable as _};
use gpui_kit::*;
use std::rc::Rc;

/// Whether `event` is F, which makes the large shared screen full screen and leaves it
/// (`isFullScreenKey`): pressed alone, not held down.
pub fn is_full_screen_key(event: &KeyDownEvent) -> bool {
    !event.is_held && !event.keystroke.modifiers.modified() && event.keystroke.key == "f"
}

/// A picture filling the window, and what the window was before it did, so leaving puts it back.
#[derive(Default)]
pub struct Filling {
    focus: Option<FocusHandle>,
    /// Whether the overlay shows.
    open: bool,
    /// Whether entering made the window full screen. A window already full screen is left so.
    made_window_full: bool,
    /// Whether the window has been full screen since, which a system may take a moment over and a
    /// browser may refuse.
    window_was_full: bool,
    /// What held focus before, given it back on leaving.
    focused_before: Option<FocusHandle>,
}

impl Filling {
    /// Makes the window full screen, if it is not, and takes focus, so Escape and F reach the
    /// overlay; nothing while it already fills the window.
    pub fn enter(&mut self, window: &mut Window, cx: &mut App) {
        if self.open {
            return;
        }
        self.open = true;
        self.focused_before = window.focused(cx);
        if !window.is_fullscreen() {
            window.toggle_fullscreen();
            self.made_window_full = true;
            self.window_was_full = false;
        }
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        window.focus(&focus, cx);
    }

    /// Puts the window and the focus back; nothing where it does not fill the window.
    pub fn leave(&mut self, window: &mut Window, cx: &mut App) {
        if !self.open {
            return;
        }
        self.open = false;
        if self.made_window_full && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.made_window_full = false;
        if let Some(before) = self.focused_before.take() {
            window.focus(&before, cx);
        }
    }

    /// Whether the window has left full screen by itself, as the system, or a browser on Escape,
    /// may take it out: the picture leaves it too. Asked whenever the window changes.
    pub fn window_left(&mut self, window: &Window) -> bool {
        if !self.made_window_full {
            return false;
        }
        if window.is_fullscreen() {
            self.window_was_full = true;
        }
        self.window_was_full && !window.is_fullscreen()
    }

    /// What is drawn over the window, named `label`, for the picture to lie in, which `leave`
    /// leaves; `None` while nothing fills the window.
    pub fn overlay(
        &self,
        id: impl Into<ElementId>,
        label: String,
        leave: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Option<Stateful<Div>> {
        let focus = self.focus.as_ref().filter(|_| self.open)?;
        let leave = Rc::new(leave);
        Some(
            div()
                .id(id)
                .role(Role::Dialog)
                .aria_label(label)
                .track_focus(focus)
                .absolute()
                .inset_0()
                .bg(black())
                // Nothing under the picture takes the pointer: the voice channel's header puts
                // its share button where the leave button sits.
                .occlude()
                .child(claims_back({
                    let leave = leave.clone();
                    move |window, cx| leave(window, cx)
                }))
                .on_key_down({
                    let leave = leave.clone();
                    move |event, window, cx| {
                        let keystroke = &event.keystroke;
                        let escape = !keystroke.modifiers.modified() && keystroke.key == "escape";
                        if escape || is_full_screen_key(event) {
                            cx.stop_propagation();
                            leave(window, cx);
                        }
                    }
                })
                .on_click(move |event, window, cx| {
                    if event.click_count() == 2 {
                        leave(window, cx);
                    }
                }),
        )
    }
}

/// The call's picture filling the window.
#[derive(Default)]
pub struct FullScreen(Filling);

impl FullScreen {
    /// Follows `calls`' expanded picture, filling the window with it or leaving, and forgets one
    /// that stopped being shown, so coming back to the call does not make it full screen again.
    pub fn follow(&mut self, calls: &Entity<Calls>, window: &mut Window, cx: &mut App) {
        let (wanted, asked) = {
            let calls = calls.read(cx);
            (calls.expanded(), calls.asked_expanded())
        };
        if wanted.is_some() {
            self.0.enter(window, cx);
        } else {
            self.0.leave(window, cx);
        }
        if wanted.is_none() && asked.is_some() {
            calls.update(cx, |calls, cx| calls.expand(None, cx));
        }
    }

    /// Follows the window out of full screen ([`Filling::window_left`]).
    pub fn window_changed(&mut self, calls: &Entity<Calls>, window: &Window, cx: &mut App) {
        if self.0.window_left(window) && calls.read(cx).asked_expanded().is_some() {
            calls.update(cx, |calls, cx| calls.expand(None, cx));
        }
    }

    /// The overlay, while a picture is full screen.
    pub fn render(
        &self,
        calls: &Entity<Calls>,
        sync: &Sync,
        community: Option<aspen_wire::CommunityId>,
        cx: &App,
    ) -> Option<AnyElement> {
        let (expanded, picture) = {
            let calls = calls.read(cx);
            (calls.expanded()?, calls.expanded_picture())
        };
        let label = match expanded {
            Expanded::Camera(user) => tr::voice::users_camera(name_in(user, community, sync)),
            Expanded::Screen(None) => tr::voice::your_screen(),
            Expanded::Screen(Some(user)) => tr::voice::users_screen(name_in(user, community, sync)),
        };
        let leaving = calls.clone();
        let leave_button = calls.clone();
        let overlay = self.0.overlay("call-full-screen", label, move |_, cx| {
            leaving.update(cx, |calls, cx| calls.expand(None, cx));
        })?;
        Some(
            overlay
                .test_support()
                .children(picture.map(|picture| picture.filling(ObjectFit::Contain, Pixels::ZERO)))
                .child(
                    div()
                        .absolute()
                        .top_2()
                        .right_2()
                        .rounded_md()
                        .bg(black().opacity(0.6))
                        .text_color(white())
                        .child(
                            Button::new("call-exit-full-screen")
                                .ghost()
                                .small()
                                .icon(KitIcon::new(Icon::CornersIn).small().text_color(white()))
                                .accessibility_label(tr::voice::exit_full_screen())
                                .tooltip(tr::voice::exit_full_screen())
                                .accessibility_description(tr::voice::exit_full_screen_hint())
                                .on_click(move |_, _, cx| {
                                    leave_button.update(cx, |calls, cx| calls.expand(None, cx));
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}
