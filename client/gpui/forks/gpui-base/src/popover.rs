use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Context, DismissEvent, ElementId, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton, ParentElement as _,
    Render, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, StyleRefinement,
    Styled, Subscription, Window, div, prelude::FluentBuilder as _,
};

use crate::{
    DeferredPopover, Departure, FocusTrapElement as _, GlobalState, Popup, ResolvedPosition,
    Selectable, StyledExt as _,
    actions::{Cancel, Confirm},
};

const CONTEXT: &str = "Popover";
const CONTENT_CONTEXT: &str = "PopoverContent";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("space", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTENT_CONTEXT)),
        // The content is still a descendant of the trigger's dispatch node.
        // Leave activation to its controls, not the trigger or an outer dialog.
        // More deeply scoped input bindings retain precedence.
        KeyBinding::new("enter", gpui::NoAction, Some(CONTENT_CONTEXT)),
        KeyBinding::new("space", gpui::NoAction, Some(CONTENT_CONTEXT)),
    ]);
}

type OpenChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// State and focus lifecycle for an unstyled popover.
///
/// Applications own trigger/content construction, positioning, appearance, and
/// animation. This state owns the controlled open lifecycle, dismissal, focus
/// capture and restoration, and deferred-popup registration.
pub struct PopoverState {
    focus_handle: FocusHandle,
    tracked_focus_handle: Option<FocusHandle>,
    previous_focus_handle: Option<FocusHandle>,
    open: bool,
    on_open_change: Option<OpenChangeHandler>,
    dismiss_subscription: Option<Subscription>,
    /// Held while open, so that a state collected without being closed — this
    /// lives in element state — takes its registration with it.
    deferred_context: Option<DeferredPopover>,
    /// Aspen fork: the content's leaving since the popover last closed, during which it is
    /// still drawn (`Departure`).
    departure: Option<Departure>,
}

impl PopoverState {
    pub fn new(default_open: bool, cx: &mut App) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            tracked_focus_handle: None,
            previous_focus_handle: None,
            open: default_open,
            on_open_change: None,
            dismiss_subscription: None,
            // A popover that starts open is still an open popup: it owns a
            // deferred interaction context from the start, so a popup opened
            // from inside it is nested and a press in that popup does not
            // dismiss it. Without this, only a popover opened by a transition
            // (its trigger, `show`, a controlled `open`) would register one.
            deferred_context: default_open.then(|| GlobalState::register_deferred_popover(cx)),
            departure: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Aspen fork: what had focus as the popover opened, which closing gives it back to.
    #[doc(hidden)]
    pub fn previous_focus(&self) -> Option<FocusHandle> {
        self.previous_focus_handle.clone()
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.toggle_open(window, cx);
        }
    }

    /// Whether a popup opened from inside this popover, such as a select's
    /// menu, is open.
    fn has_nested_popup(&self, cx: &App) -> bool {
        self.deferred_context
            .as_ref()
            .is_some_and(|context| GlobalState::has_deferred_popover_after(context, cx))
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.toggle_open(window, cx);
        }
    }

    #[doc(hidden)]
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        self.deferred_context = open.then(|| GlobalState::register_deferred_popover(cx));
    }

    #[doc(hidden)]
    pub fn sync_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.transition_to(open, false, window, cx);
    }

    /// Moves focus into the popover when it opens, or back to where it was
    /// when it closes. On close, `restore` is set only if focus was inside the
    /// popover, and holds the handle to give focus back to, if any. Skipped if
    /// a later transition has already flipped `open`.
    fn move_focus(
        &self,
        opening: bool,
        restore: Option<Option<FocusHandle>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.open != opening {
            return;
        }
        if opening {
            self.tracked_focus_handle
                .clone()
                .unwrap_or_else(|| self.focus_handle.clone())
                .focus(window, cx);
            return;
        }
        match restore {
            Some(Some(previous)) => previous.focus(window, cx),
            // Nothing had focus when the popover opened, so nothing has it now. Left
            // alone, focus would stay on the closed popover's own handle, which is no
            // longer in the tree.
            Some(None) => window.blur(cx),
            None => {}
        }
    }

    #[doc(hidden)]
    pub fn toggle_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transition_to(!self.open, true, window, cx);
    }

    fn transition_to(
        &mut self,
        opening: bool,
        announce: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open == opening {
            return;
        }
        if opening {
            self.previous_focus_handle = window.focused(cx);
        }
        self.set_open(opening, cx);
        // Aspen fork: closed, the content leaves before it goes.
        self.departure = if opening { None } else { Departure::start(cx) };

        // Read now, while the last frame still has the popover's content.
        let restore = if self.open {
            None
        } else {
            let previous = self.previous_focus_handle.take();
            self.focus_handle
                .contains_focused(window, cx)
                .then_some(previous)
        };
        if announce {
            self.move_focus(self.open, restore, window, cx);
        } else {
            // A controlled popover syncs `open` while it renders, and that can
            // be in the middle of another element's prepaint: `MotionReveal`
            // lays out its child there. Elements before it have already
            // reported focus to the accessibility tree for this frame, so
            // focus moves after the frame instead of reporting a second one.
            let state = cx.entity().downgrade();
            let opening = self.open;
            window.defer(cx, move |window, cx| {
                _ = state.update(cx, |state, cx| {
                    state.move_focus(opening, restore, window, cx)
                });
            });
        }

        if self.open {
            // Weak: the subscription is stored on this state, so a strong
            // handle would keep the state, and its deferred-popover
            // registration, alive after its trigger is gone.
            let state = cx.entity().downgrade();
            self.dismiss_subscription =
                Some(
                    window.subscribe(&cx.entity(), cx, move |_, _: &DismissEvent, window, cx| {
                        _ = state.update(cx, |state, cx| state.dismiss(window, cx));
                        window.refresh();
                    }),
                );
        } else {
            self.dismiss_subscription = None;
        }

        if announce && let Some(callback) = self.on_open_change.as_ref() {
            callback(&opening, window, cx);
        }
        cx.notify();
    }

    #[doc(hidden)]
    pub fn track_focus(&mut self, focus_handle: Option<FocusHandle>) {
        self.tracked_focus_handle = focus_handle;
    }

    #[doc(hidden)]
    pub fn set_on_open_change(&mut self, handler: Option<OpenChangeHandler>) {
        self.on_open_change = handler;
    }

    #[doc(hidden)]
    pub fn on_action_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(window, cx);
    }
}

impl Focusable for PopoverState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PopoverState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl EventEmitter<DismissEvent> for PopoverState {}

type TriggerBuilder = Box<dyn FnOnce(bool, &Window, &App) -> AnyElement>;
type ContentBuilder =
    Box<dyn FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> AnyElement>;

/// An unstyled popover owning trigger interaction, open state, dismissal, and focus.
///
/// Enter and Space on the trigger toggle the popover. Inside its content, those
/// keys belong to the focused control instead; Escape dismisses the popover and
/// restores the previous focus.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    style: StyleRefinement,
    anchor: Anchor,
    offset: gpui::Pixels,
    /// Aspen fork: see [`Popover::beside`].
    beside: bool,
    boundary: Option<gpui::Bounds<gpui::Pixels>>,
    on_position: Option<Box<dyn Fn(ResolvedPosition, gpui::Bounds<gpui::Pixels>)>>,
    default_open: bool,
    open: Option<bool>,
    tracked_focus_handle: Option<FocusHandle>,
    trigger: Option<TriggerBuilder>,
    content: Option<ContentBuilder>,
    mouse_button: MouseButton,
    overlay_closable: bool,
    on_open_change: Option<OpenChangeHandler>,
    /// Aspen fork: the surface holds a menu, and takes no role of its own (`menu`).
    menu: bool,
    /// Aspen fork: the dialog's name (`accessibility_label`).
    accessibility_label: Option<SharedString>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            anchor: Anchor::TopLeft,
            offset: gpui::px(0.),
            beside: false,
            boundary: None,
            on_position: None,
            default_open: false,
            open: None,
            tracked_focus_handle: None,
            trigger: None,
            content: None,
            mouse_button: MouseButton::Left,
            overlay_closable: true,
            on_open_change: None,
            menu: false,
            accessibility_label: None,
        }
    }

    /// Aspen fork: the popover holds a menu, which is what assistive technology
    /// meets on opening it. Its surface takes no role, rather than being read
    /// as an unnamed dialog around the menu.
    pub fn menu(mut self) -> Self {
        self.menu = true;
        self
    }

    /// Aspen fork: names the dialog the popover's surface is, as a dialog is
    /// named by its title, for a screen reader to say on opening it.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn anchor(mut self, anchor: impl Into<Anchor>) -> Self {
        self.anchor = anchor.into();
        self
    }

    /// Aspen fork: stands the popover beside its trigger, as [`Popup::beside`] says.
    pub fn beside(mut self) -> Self {
        self.beside = true;
        self
    }

    /// Gap from the trigger along the anchor's outward direction, zero by default.
    pub fn offset(mut self, offset: gpui::Pixels) -> Self {
        self.offset = offset;
        self
    }

    /// Keep the popup inside `boundary`, in window coordinates, rather than
    /// the whole window. See [`crate::Positioner::boundary`].
    pub fn boundary(mut self, boundary: gpui::Bounds<gpui::Pixels>) -> Self {
        self.boundary = Some(boundary);
        self
    }

    /// Observe geometry to supply presentation such as a pointer arrow.
    pub fn on_position(
        mut self,
        callback: impl Fn(ResolvedPosition, gpui::Bounds<gpui::Pixels>) + 'static,
    ) -> Self {
        self.on_position = Some(Box::new(callback));
        self
    }

    pub fn mouse_button(mut self, mouse_button: MouseButton) -> Self {
        self.mouse_button = mouse_button;
        self
    }

    pub fn trigger<T>(mut self, trigger: T) -> Self
    where
        T: Selectable + IntoElement + 'static,
    {
        self.trigger = Some(Box::new(|is_open, _, _| {
            let open = trigger.is_open();
            trigger.open(open || is_open).into_any_element()
        }));
        self
    }

    /// Supplies a trigger builder for higher-level presentation facades.
    #[doc(hidden)]
    pub fn trigger_with(
        mut self,
        trigger: impl FnOnce(bool, &Window, &App) -> AnyElement + 'static,
    ) -> Self {
        self.trigger = Some(Box::new(trigger));
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.tracked_focus_handle = Some(handle.clone());
        self
    }

    pub fn overlay_closable(mut self, closable: bool) -> Self {
        self.overlay_closable = closable;
        self
    }

    pub fn on_open_change(
        mut self,
        callback: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }

    pub fn content<F, E>(mut self, content: F) -> Self
    where
        E: IntoElement,
        F: FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> E + 'static,
    {
        self.content = Some(Box::new(move |state, window, cx| {
            content(state, window, cx).into_any_element()
        }));
        self
    }
}

/// A popover surface is a dialog: it takes focus and is dismissed with Escape,
/// which is what this role tells assistive technology to expect.
/// Aspen fork: named as asked, and a menu's is the menu alone.
fn surface(
    content: gpui::Stateful<gpui::Div>,
    menu: bool,
    label: Option<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    content.when(!menu, |this| {
        this.role(Role::Dialog)
            .when_some(label, |this, label| this.aria_label(label))
    })
}

/// Styles the trigger container: the element that takes part in the parent
/// layout and whose bounds the popup is anchored to.
impl Styled for Popover {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            PopoverState::new(self.default_open, cx)
        });
        state.update(cx, |state, cx| {
            state.track_focus(self.tracked_focus_handle);
            state.set_on_open_change(self.on_open_change);
            if let Some(open) = self.open {
                state.sync_open(open, window, cx);
            }
        });

        let open = state.read(cx).is_open();
        let focus_handle = state.read(cx).focus_handle(cx);
        let Some(trigger) = self.trigger else {
            return div().id("empty").into_any_element();
        };
        let parent_view_id = window.current_view();
        let popup = Popup::new(self.id, trigger(open, window, cx))
            .refine_style(&self.style)
            .shielded()
            .anchor(self.anchor)
            .offset(self.offset)
            .when(self.beside, |this| this.beside())
            .when_some(self.boundary, |this, boundary| this.boundary(boundary))
            .when_some(self.on_position, |this, callback| {
                this.on_position(callback)
            })
            .key_context(CONTEXT)
            .on_action({
                let state = state.clone();
                move |_: &Confirm, window, cx| {
                    state.update(cx, |state, cx| state.toggle_open(window, cx));
                    cx.notify(parent_view_id);
                }
            })
            // Aspen fork: pressed by a finger near it too.
            .when(self.mouse_button == MouseButton::Left, |popup| {
                popup.touch_control()
            })
            .on_mouse_down(self.mouse_button, {
                let state = state.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    state.update(cx, |state, cx| {
                        if state.is_open() == open {
                            state.toggle_open(window, cx);
                        }
                    });
                    cx.notify(parent_view_id);
                }
            });
        if !open {
            // Aspen fork: a closed popover's content is drawn while it leaves, answering nothing.
            let departure = state
                .read(cx)
                .departure
                .filter(|departure| departure.leaving(cx));
            let (Some(departure), Some(content)) = (departure, self.content) else {
                return popup.into_any_element();
            };
            let content = surface(div().id("content"), self.menu, self.accessibility_label)
                .tab_group()
                .child(state.update(cx, |state, cx| (content)(state, window, cx)));
            return popup.content(content).departs(departure).into_any_element();
        }

        let content = surface(div().id("content"), self.menu, self.accessibility_label)
            // Aspen fork: what is beside it is out of a screen reader's reach, as the shield
            // keeps it out of the pointer's.
            .when(!self.menu, |this| {
                this.a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            })
            .occlude()
            .tab_group()
            .track_focus(&focus_handle)
            .key_context(CONTENT_CONTEXT)
            .on_action(window.listener_for(&state, PopoverState::on_action_cancel))
            // Aspen fork
            .child(crate::claims_back({
                let state = state.clone();
                move |window, cx| {
                    state.update(cx, |state, cx| state.dismiss(window, cx));
                    cx.notify(parent_view_id);
                }
            }))
            .when_some(self.content, |this, content| {
                this.child(state.update(cx, |state, cx| (content)(state, window, cx)))
            })
            .when(self.overlay_closable, |this| {
                this.on_mouse_down_out({
                    let state = state.clone();
                    move |event, window, cx| {
                        if !state.read(cx).has_nested_popup(cx) {
                            state.update(cx, |state, cx| state.dismiss(window, cx));
                            cx.notify(parent_view_id);
                            return;
                        }
                        // Aspen fork: a press outside the popups closes the one in front alone.
                        // One of the right button goes on to what is beneath them all, to open
                        // its menu, so it closes them all.
                        if event.button != MouseButton::Right {
                            return;
                        }
                        // A popup opened from inside is drawn outside these
                        // bounds. A press outside it too closes it during this
                        // event; one inside it leaves it open, and is not a
                        // press outside the popover.
                        let state = state.clone();
                        window.defer(cx, move |window, cx| {
                            if !state.read(cx).has_nested_popup(cx) {
                                state.update(cx, |state, cx| state.dismiss(window, cx));
                                cx.notify(parent_view_id);
                            }
                        });
                    }
                })
            });
        // Aspen fork: Tab and Shift+Tab go round what is in it, since what is beside it is out of
        // reach (modal, above), as a dialog's do; a menu's keys are its own.
        let content = if self.menu {
            content.into_any_element()
        } else {
            content.focus_trap("content", &focus_handle).into_any_element()
        };
        popup.content(content).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, Render, point, px};
    use std::{cell::RefCell, rc::Rc};

    /// Popover state lives in element state, which is collected as soon as it
    /// stops being rendered — a trigger scrolled out of a virtual list, a panel
    /// closed with its menu open. A registration that outlived it would leave
    /// the application believing a popup is open for the rest of the session.
    #[gpui::test]
    fn a_state_dropped_while_open_closes_the_deferred_context(cx: &mut gpui::TestAppContext) {
        let state = cx.update(|cx| {
            GlobalState::init(cx);
            let state = cx.new(|cx| PopoverState::new(false, cx));
            state.update(cx, |state, cx| state.set_open(true, cx));
            assert!(GlobalState::is_in_deferred_context(cx));
            state
        });

        cx.update(|_| drop(state));
        cx.update(|cx| assert!(!GlobalState::is_in_deferred_context(cx)));
    }

    #[gpui::test]
    fn open_state_registers_and_unregisters_deferred_context(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            GlobalState::init(cx);
            let state = cx.new(|cx| PopoverState::new(false, cx));

            state.update(cx, |state, cx| state.set_open(true, cx));
            assert!(state.read(cx).is_open());
            assert!(GlobalState::is_in_deferred_context(cx));

            state.update(cx, |state, cx| state.set_open(false, cx));
            assert!(!state.read(cx).is_open());
            assert!(!GlobalState::is_in_deferred_context(cx));
        });
    }

    /// Aspen fork: a popover's surface is a dialog named as it is asked to be,
    /// and a menu's popover is the menu alone, with no dialog around it.
    #[test]
    fn a_popover_is_a_named_dialog_and_a_menus_is_the_menu() {
        use gpui::{Element as _, IntoElement as _, accesskit};

        let dialog = surface(div().id("named"), false, Some("Pick an emoji".into())).into_element();
        assert_eq!(dialog.a11y_role(), Some(Role::Dialog));
        let mut node = accesskit::Node::new(Role::Dialog);
        dialog.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Pick an emoji"));

        let menu = surface(div().id("menu"), true, Some("Unused".into())).into_element();
        assert_eq!(menu.a11y_role(), None);
    }

    struct PopoverHarness {
        changes: Rc<RefCell<Vec<bool>>>,
        default_open: bool,
    }

    struct KeyboardPopoverHarness {
        trigger_focus: FocusHandle,
    }

    impl Render for KeyboardPopoverHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popover::new("keyboard-popover")
                .trigger(
                    crate::Button::new("keyboard-trigger")
                        .track_focus(&self.trigger_focus)
                        .child("Open"),
                )
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "keyboard-popover-content".into())
                        .size(px(40.))
                })
        }
    }

    impl Render for PopoverHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let changes = self.changes.clone();
            Popover::new("base-popover")
                .default_open(self.default_open)
                .trigger_with(|_, _, _| div().child("Open").into_any_element())
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "base-popover-content".into())
                        .size(px(40.))
                })
                .on_open_change(move |open, _, _| changes.borrow_mut().push(*open))
        }
    }

    /// Aspen fork: while a popover is open, what is beside it is out of a screen reader's reach.
    #[gpui::test]
    fn an_open_popover_is_modal_to_assistive_technology(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (_, cx) = cx.add_window_view(|_, _| PopoverHarness {
            changes: Rc::default(),
            default_open: true,
        });
        cx.simulate_accessibility_activation();
        let modals = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let tree = cx.update(|window, _| window.debug_a11y_tree_json());
            let tree: serde_json::Value = serde_json::from_str(&tree.unwrap()).unwrap();
            let nodes = tree["nodes"].as_object().unwrap().values();
            nodes
                .map(|node| &node["aria"])
                .filter(|aria| aria["modal"] == true)
                .map(|aria| aria["role"].clone())
                .collect::<Vec<_>>()
        };
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(modals(cx), ["Dialog"]);

        cx.simulate_mouse_down(
            point(px(300.), px(300.)),
            MouseButton::Left,
            gpui::Modifiers::default(),
        );
        assert!(modals(cx).is_empty(), "a closed popover keeps nothing out");
    }

    struct TrapHarness {
        menu: bool,
        inside: FocusHandle,
    }

    impl Render for TrapHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let inside = self.inside.clone();
            Popover::new("trap-popover")
                .default_open(true)
                .when(self.menu, Popover::menu)
                .trigger_with(|_, _, _| div().child("Open").into_any_element())
                .content(move |_, _, _| div().id("inside").track_focus(&inside).size(px(40.)))
        }
    }

    /// Aspen fork: Tab goes round what is in an open popover, as it does in a dialog, and leaves a
    /// menu's popover to the menu's own keys.
    #[gpui::test]
    fn tab_goes_round_what_is_in_a_popover(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        for menu in [false, true] {
            let inside = cx.update(|cx| cx.focus_handle().tab_stop(true));
            let (_, cx) = cx.add_window_view(|_, _| TrapHarness {
                menu,
                inside: inside.clone(),
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.update(|window, cx| inside.focus(window, cx));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let trapped = cx.update(|window, cx| crate::active_focus_trap(window, cx).is_some());
            assert_eq!(trapped, !menu, "menu: {menu}");
        }
    }

    #[gpui::test]
    fn unstyled_popover_owns_pointer_open_and_outside_dismiss(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let changes = changes.clone();
            move |_, _| PopoverHarness {
                changes,
                default_open: false,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| assert!(window.focused(cx).is_none(), "nothing has focus yet"));

        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_some());
        cx.update(|window, cx| assert!(window.focused(cx).is_some(), "the popover takes focus"));

        cx.simulate_click(point(px(300.), px(300.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_none());
        assert_eq!(&*changes.borrow(), &[true, false]);
        // Nothing had focus when the popover opened, so nothing has it now, not the closed
        // popover's own handle.
        cx.update(|window, cx| {
            assert!(
                window.focused(cx).is_none(),
                "focus stays on {:?}",
                window.focused(cx)
            )
        });
    }

    struct NestedPopoverHarness;

    impl Render for NestedPopoverHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popover::new("outer-popover")
                .trigger_with(|_, _, _| div().size(px(40.)).child("Open").into_any_element())
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "outer-popover-content".into())
                        .size(px(40.))
                        .child(
                            Popover::new("inner-popover")
                                .trigger_with(|_, _, _| {
                                    div()
                                        .debug_selector(|| "inner-popover-trigger".into())
                                        .size(px(20.))
                                        .into_any_element()
                                })
                                .content(|_, _, _| {
                                    div()
                                        .debug_selector(|| "inner-popover-content".into())
                                        .size(px(120.))
                                }),
                        )
                })
        }
    }

    /// A popup opened from inside a popover, such as a select's menu, is drawn
    /// outside the popover's bounds. A press in it is not a press outside the
    /// popover. Aspen fork: a press outside both closes the one in front alone, as a browser's
    /// popovers do, and the next press closes the other.
    #[gpui::test]
    fn a_press_in_a_nested_popup_keeps_the_popover_open(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (_, cx) = cx.add_window_view(|_, _| NestedPopoverHarness);
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let outer = cx
            .debug_bounds("outer-popover-content")
            .expect("the outer popover opens");

        let inner_trigger = cx
            .debug_bounds("inner-popover-trigger")
            .expect("the outer popover holds the inner trigger");
        cx.simulate_click(inner_trigger.center(), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let inner = cx
            .debug_bounds("inner-popover-content")
            .expect("the inner popover opens");

        let in_inner_only = point(inner.right() - px(2.), inner.top() + px(2.));
        assert!(
            !outer.contains(&in_inner_only),
            "the press must land outside the outer popover's bounds"
        );
        cx.simulate_click(in_inner_only, Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("inner-popover-content").is_some());
        assert!(
            cx.debug_bounds("outer-popover-content").is_some(),
            "a press in the nested popup must not dismiss the popover"
        );

        cx.simulate_click(point(px(300.), px(300.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("inner-popover-content").is_none());
        assert!(
            cx.debug_bounds("outer-popover-content").is_some(),
            "a press outside both closes the one in front"
        );

        cx.simulate_click(point(px(300.), px(300.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("outer-popover-content").is_none());
    }

    #[gpui::test]
    fn default_open_renders_content_without_activation(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (_, cx) = cx.add_window_view(|_, _| PopoverHarness {
            changes: Rc::new(RefCell::new(Vec::new())),
            default_open: true,
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_some());
    }

    /// A trigger that keeps "open" and "selected" apart, the way a downstream
    /// sidebar row does: it is selected when it is the current view, and open
    /// only while its popover is showing.
    #[derive(IntoElement)]
    struct RecordingTrigger {
        calls: Rc<RefCell<Vec<(&'static str, bool)>>>,
        selected: bool,
        open: bool,
    }

    impl Selectable for RecordingTrigger {
        fn selected(mut self, selected: bool) -> Self {
            self.calls.borrow_mut().push(("selected", selected));
            self.selected = selected;
            self
        }

        fn is_selected(&self) -> bool {
            self.selected
        }

        fn open(mut self, open: bool) -> Self {
            self.calls.borrow_mut().push(("open", open));
            self.open = open;
            self
        }

        fn is_open(&self) -> bool {
            self.open
        }
    }

    impl RenderOnce for RecordingTrigger {
        fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
            div().size(px(40.)).child("Open")
        }
    }

    struct RecordingTriggerHarness {
        calls: Rc<RefCell<Vec<(&'static str, bool)>>>,
    }

    impl Render for RecordingTriggerHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popover::new("recording-popover")
                .trigger(RecordingTrigger {
                    calls: self.calls.clone(),
                    selected: false,
                    open: false,
                })
                .content(|_, _, _| div().size(px(40.)))
        }
    }

    #[gpui::test]
    fn an_open_popover_tells_its_trigger_it_is_open_not_selected(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let calls = calls.clone();
            move |_, _| RecordingTriggerHarness { calls }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        calls.borrow_mut().clear();

        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let calls = calls.borrow();
        assert!(
            calls.contains(&("open", true)),
            "an open popover marks its trigger open, got {calls:?}"
        );
        assert!(
            !calls.iter().any(|(name, _)| *name == "selected"),
            "opening must not touch the trigger's own selection, got {calls:?}"
        );
    }

    #[gpui::test]
    fn keyboard_activation_opens_the_popover(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| KeyboardPopoverHarness {
            trigger_focus: cx.focus_handle(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.update(|window, cx| {
            let focus = view.read(cx).trigger_focus.clone();
            focus.focus(window, cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));

        assert!(cx.debug_bounds("keyboard-popover-content").is_some());
    }

    struct LeavingHarness {
        presses: Rc<RefCell<usize>>,
    }

    impl Render for LeavingHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let presses = self.presses.clone();
            Popover::new("leaving-popover")
                .trigger_with(|_, _, _| div().size(px(40.)).child("Open").into_any_element())
                .content(move |_, _, _| {
                    let presses = presses.clone();
                    div()
                        .id("leaving-button")
                        .debug_selector(|| "leaving-popover-content".into())
                        .size(px(60.))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| *presses.borrow_mut() += 1)
                })
        }
    }

    const LEAVING: std::time::Duration = std::time::Duration::from_millis(160);

    fn leaving_window(
        cx: &mut gpui::TestAppContext,
        reduce_motion: bool,
    ) -> (&mut gpui::VisualTestContext, Rc<RefCell<usize>>) {
        cx.update(|cx| {
            crate::init(cx);
            cx.set_reduce_motion(reduce_motion);
            cx.set_global(crate::PopupDeparture {
                duration: LEAVING,
                easing: crate::motion::Easing::Linear,
            });
        });
        let presses = Rc::new(RefCell::new(0));
        let (_, cx) = cx.add_window_view({
            let presses = presses.clone();
            move |_, _| LeavingHarness { presses }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (cx, presses)
    }

    /// Aspen fork: a closed popover's content is drawn while it leaves, answering no press, and
    /// goes once its departure has passed.
    #[gpui::test]
    fn a_closed_popover_leaves_before_it_goes(cx: &mut gpui::TestAppContext) {
        let (cx, presses) = leaving_window(cx, false);
        let content = cx
            .debug_bounds("leaving-popover-content")
            .expect("the popover opens");
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            cx.debug_bounds("leaving-popover-content"),
            Some(content),
            "the closed popover is still drawn where it rested"
        );
        cx.simulate_mouse_down(content.center(), MouseButton::Left, Default::default());
        assert_eq!(*presses.borrow(), 0, "the leaving popover took a press");

        cx.executor().advance_clock(LEAVING / 2);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("leaving-popover-content").is_some());
        cx.executor().advance_clock(LEAVING);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            cx.debug_bounds("leaving-popover-content").is_none(),
            "the popover is gone once it has left"
        );

        // Opened again, it answers presses again.
        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = cx.debug_bounds("leaving-popover-content").unwrap();
        cx.simulate_mouse_down(content.center(), MouseButton::Left, Default::default());
        assert_eq!(*presses.borrow(), 1);
    }

    /// Aspen fork: with GPUI's reduce-motion flag set, a popover goes the moment it closes.
    #[gpui::test]
    fn a_closed_popover_goes_at_once_where_motion_is_off(cx: &mut gpui::TestAppContext) {
        let (cx, _) = leaving_window(cx, true);
        assert!(cx.debug_bounds("leaving-popover-content").is_some());
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("leaving-popover-content").is_none());
    }
}
