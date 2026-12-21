use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, DismissEvent, Element, ElementId, Entity,
    FocusHandle, Focusable, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    InteractiveElement, IntoElement, KeyBinding, LayoutId, LongPressEvent, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Position, Size, Style, StyleRefinement, Styled,
    Subscription, TouchPhase, Window, actions, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};

use crate::{input::AnyInputState, menu::PopupMenu, native_menu::NativeMenu, root::WindowState};

actions!(
    menu,
    [
        /// Open the context menu of the focused element, as a right click on it
        /// would. Bound to Shift+F10, the keyboard's way to a context menu on
        /// Windows and Linux, and in macOS's accessibility keyboard navigation.
        ShowContextMenu
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("shift-f10", ShowContextMenu, None)]);
}

/// Where a trigger is, as last painted, for the keyboard to open its menu.
pub(crate) type KeyboardTrigger = Rc<RefCell<Option<Rc<Trigger>>>>;

/// Open the menu of `trigger` from the keyboard, at its bottom start corner
/// (a pixel up, inside it: the trigger that holds the position draws the
/// menu). Whether it had been painted, and so could be opened.
pub(crate) fn open_from_keyboard(
    trigger: &KeyboardTrigger,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(trigger) = trigger.borrow().clone() else {
        return false;
    };
    let bounds = trigger.hitbox.bounds;
    // The menu's anchor corner is logical (`TopLeft` in LTR, `TopRight` in
    // RTL), so open it from the trigger's start corner and the menu grows in
    // the reading direction. The right edge is exclusive: stay a pixel inside.
    let x = if gpui_base::LayoutDirection::global(cx).is_rtl() {
        (bounds.right() - px(1.)).max(bounds.left())
    } else {
        bounds.left()
    };
    let at = point(x, (bounds.bottom() - px(1.)).max(bounds.top()));
    open_menu(&trigger, at, None, window, cx);
    true
}

/// A extension trait for adding a context menu to an element.
pub trait ContextMenuExt: InteractiveElement + ParentElement + Styled {
    /// Add a context menu to the element.
    ///
    /// This will changed the element to be `relative` positioned, and add a child `ContextMenu` element.
    /// Because the `ContextMenu` element is positioned `absolute`, it will not affect the layout of the parent element.
    ///
    /// The menu also opens from the keyboard ([`ShowContextMenu`], Shift+F10)
    /// while focus is on the element or inside it.
    #[track_caller]
    fn context_menu(
        mut self,
        f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> ContextMenu<Self>
    where
        Self: Sized,
    {
        let keyboard = KeyboardTrigger::default();
        self.interactivity().on_action({
            let keyboard = keyboard.clone();
            move |_: &ShowContextMenu, window, cx| {
                if !open_from_keyboard(&keyboard, window, cx) {
                    cx.propagate();
                }
            }
        });
        // The ID must be stable across renders, otherwise the element state
        // (open menu) is lost on every re-render.
        let caller = std::panic::Location::caller();
        let id = self
            .interactivity()
            .element_id
            .clone()
            .map(|id| ElementId::Name(format!("context-menu-{:?}", id).into()))
            .unwrap_or_else(|| ElementId::CodeLocation(*caller));
        let mut menu = ContextMenu::new(id, self).menu(f);
        menu.keyboard = keyboard;
        menu
    }
}

impl<E: InteractiveElement + ParentElement + Styled> ContextMenuExt for E {}

/// A context menu that can be shown on right-click.
pub struct ContextMenu<E: ParentElement + Styled + Sized> {
    id: ElementId,
    element: Option<E>,
    menu: Option<Rc<MenuBuilder>>,
    // This is not in use, just for style refinement forwarding.
    _ignore_style: StyleRefinement,
    anchor: Anchor,
    keyboard: KeyboardTrigger,
    claims_long_press: Option<Rc<LongPressClaim>>,
    held_menu: Option<Rc<MenuBuilder>>,
}

impl<E: ParentElement + Styled> ContextMenu<E> {
    /// Create a new context menu with the given ID.
    pub fn new(id: impl Into<ElementId>, element: E) -> Self {
        Self {
            id: id.into(),
            element: Some(element),
            menu: None,
            anchor: Anchor::TopLeft,
            _ignore_style: StyleRefinement::default(),
            keyboard: KeyboardTrigger::default(),
            claims_long_press: None,
            held_menu: None,
        }
    }

    /// Aspen fork: a long press starting where `claims` holds opens this menu,
    /// ahead of whatever inside the trigger would take it (a tooltip shown by
    /// a press, text a press selects): a link drawn inside a message's text,
    /// whose menu its press opens. Where it does not hold, the press goes on
    /// as it would.
    #[must_use]
    pub fn claims_long_press(
        mut self,
        claims: impl Fn(Point<Pixels>, &Window, &App) -> bool + 'static,
    ) -> Self {
        self.claims_long_press = Some(Rc::new(claims));
        self
    }

    /// Aspen fork: a finger held anywhere on the trigger opens this menu, one
    /// of its own, centred beneath the trigger, or above it where there is no
    /// room beneath, so what the finger is on stays in view. The press is
    /// claimed ahead of whatever inside the trigger would take it.
    #[must_use]
    pub fn held_menu(
        mut self,
        f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.held_menu = Some(Rc::new(f));
        self
    }

    /// Where this trigger is once painted, for the keyboard to open its
    /// menu from outside the element (a list's chosen row, say).
    pub(crate) fn keyboard_trigger(&self) -> KeyboardTrigger {
        self.keyboard.clone()
    }

    /// Build the context menu using the given builder function.
    #[must_use]
    fn menu<F>(mut self, builder: F) -> Self
    where
        F: Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    {
        self.menu = Some(Rc::new(builder));
        self
    }

    fn with_element_state<R>(
        &mut self,
        id: &GlobalElementId,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut Self, &mut ContextMenuState, &mut Window, &mut App) -> R,
    ) -> R {
        window.with_optional_element_state::<ContextMenuState, _>(
            Some(id),
            |element_state, window| {
                let mut element_state = element_state.unwrap().unwrap_or_default();
                let result = f(self, &mut element_state, window, cx);
                (result, Some(element_state))
            },
        )
    }
}

impl<E: ParentElement + Styled> ParentElement for ContextMenu<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if let Some(element) = &mut self.element {
            element.extend(elements);
        }
    }
}

impl<E: ParentElement + Styled> Styled for ContextMenu<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        if let Some(element) = &mut self.element {
            element.style()
        } else {
            &mut self._ignore_style
        }
    }
}

struct ContextMenuSharedState {
    menu_view: Option<Entity<PopupMenu>>,
    /// Kept while open so replacing the menu preserves its input's selection
    /// after the input has left the focused-input registry.
    selection_input: Option<AnyInputState>,
    open: bool,
    /// Aspen fork: the menu's leaving since it was last dismissed, during which it is still
    /// drawn (`gpui_base::Departure`).
    departure: Option<gpui_base::Departure>,
    position: Point<Pixels>,
    /// Aspen fork: the trigger a held menu opened beneath, rather than at
    /// `position`.
    beneath: Option<Bounds<Pixels>>,
    /// Registered on this element's dispatch node every frame and never
    /// focused, so the menu can resolve its shortcut hints against the
    /// trigger's key contexts on the frame it opens: GPUI looks a handle up in
    /// the previously rendered frame, where the menu's own element is not yet.
    trigger_focus_handle: Option<FocusHandle>,
    _subscription: Option<Subscription>,
}

pub struct ContextMenuState {
    element: Option<AnyElement>,
    /// Whether this trigger draws the open menu this frame.
    ///
    /// Triggers without an `ElementId` fall back to their code location, so
    /// rows rendered from one call site share the element state and all see
    /// the menu as open. Only the trigger that was pressed draws it: stacked
    /// copies of one `PopupMenu` share an item's pending-click state, and the
    /// covered copies clear it on mouse up before the visible one fires.
    draws_menu: Rc<Cell<bool>>,
    shared_state: Rc<RefCell<ContextMenuSharedState>>,
}

impl Default for ContextMenuState {
    fn default() -> Self {
        Self {
            element: None,
            draws_menu: Rc::default(),
            shared_state: Rc::new(RefCell::new(ContextMenuSharedState {
                menu_view: None,
                selection_input: None,
                open: false,
                departure: None,
                position: Default::default(),
                beneath: None,
                trigger_focus_handle: None,
                _subscription: None,
            })),
        }
    }
}

/// The deferred menu layer of one trigger.
///
/// Every trigger that shares the open state carries one, but only the trigger
/// whose bounds contain the press builds and lays out the menu, so an open
/// menu is rendered once per frame rather than once per row.
struct DeferredMenu {
    draws: Rc<Cell<bool>>,
    menu_view: Entity<PopupMenu>,
    position: Point<Pixels>,
    beneath: Option<Bounds<Pixels>>,
    anchor: Anchor,
    /// Aspen fork: set while the dismissed menu leaves.
    departure: Option<gpui_base::Departure>,
    menu: Option<AnyElement>,
}

impl DeferredMenu {
    /// Aspen fork: over the shield that keeps a press outside it from what is beneath, which a
    /// leaving menu has none of.
    fn build_menu(&self, window: &mut Window, cx: &App) -> AnyElement {
        use crate::beyond_window::ExtendBeyondWindow as _;

        div()
            .when(self.departure.is_none(), |this| {
                this.child(gpui_base::shield(window, cx))
                    .child(PopupMenu::claims_back(&self.menu_view))
            })
            .child(
                deferred(self.menu(window))
                    .with_priority(gpui_base::POPUP_PRIORITY)
                    .extend_beyond_window(cx),
            )
            .into_any_element()
    }

    /// Aspen fork: the menu hangs from the point by its anchor corner, and
    /// turns to whichever side has room, along each axis on its own, as a
    /// web popover's `bottom start` placement does; it is snapped inside the
    /// window only when neither side has room. The point is a target of no
    /// size, whose corner opposite the anchor is the point itself, so
    /// `attach` flips the menu over it. A held menu hangs beneath its trigger
    /// instead, a little away from it.
    fn menu(&self, window: &Window) -> impl IntoElement + use<> {
        let (target, corner, anchor, offset) = match self.beneath {
            Some(trigger) => (
                trigger,
                Anchor::BottomCenter,
                Anchor::TopCenter,
                point(px(0.), px(8.)),
            ),
            None => (
                Bounds::new(self.position, Size::default()),
                self.anchor.opposite(),
                self.anchor,
                Point::default(),
            ),
        };
        anchored()
            .attach(target, corner)
            .offset(offset)
            // Aspen fork: nor under what the system draws over the window's edges.
            .snap_to_window_with_margin(crate::window_border::edge_margins(px(8.), window))
            .anchor(anchor)
            .child(match self.departure {
                // Aspen fork: dismissed, it leaves where it rests.
                Some(departure) => {
                    gpui_base::Departing::new(departure, self.menu_view.clone()).into_any_element()
                }
                // Aspen fork: it arrives from the side its anchor hangs it on.
                None => gpui_base::Arriving::from_anchor(
                    "context-menu-arrival",
                    anchor,
                    self.menu_view.clone(),
                )
                .into_any_element(),
            })
    }
}

impl Element for DeferredMenu {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // An empty absolute placeholder, where the menu's `anchored` root used
        // to sit, so the trigger's own layout is unchanged.
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.draws.get() {
            return;
        }
        let mut menu = self.build_menu(window, cx);
        menu.prepaint_as_root(bounds.origin, window.viewport_size().into(), window, cx);
        self.menu = Some(menu);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(menu) = &mut self.menu {
            menu.paint(window, cx);
        }
    }
}

impl<E: ParentElement + Styled + IntoElement + 'static> Element for ContextMenu<E> {
    type RequestLayoutState = ContextMenuState;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        // At the pointer, the menu opens toward the end edge.
        let anchor = gpui_base::logical_anchor(self.anchor, gpui_base::LayoutDirection::global(cx));

        self.with_element_state(
            id.unwrap(),
            window,
            cx,
            |this, state: &mut ContextMenuState, window, cx| {
                let (position, beneath, open, departure) = {
                    let shared_state = state.shared_state.borrow();
                    (
                        shared_state.position,
                        shared_state.beneath,
                        shared_state.open,
                        shared_state.departure,
                    )
                };
                // Aspen fork: a dismissed menu is drawn while it leaves.
                let departure = departure.filter(|departure| !open && departure.leaving(cx));
                state
                    .shared_state
                    .borrow_mut()
                    .trigger_focus_handle
                    .get_or_insert_with(|| cx.focus_handle());
                let menu_view = state.shared_state.borrow().menu_view.clone();
                let draws_menu = Rc::new(Cell::new(false));
                let menu_element = menu_view
                    .filter(|menu| (open || departure.is_some()) && !menu.read(cx).is_empty())
                    .map(|menu_view| DeferredMenu {
                        draws: draws_menu.clone(),
                        menu_view,
                        position,
                        beneath,
                        anchor,
                        departure,
                        menu: None,
                    });

                let mut element = this
                    .element
                    .take()
                    .expect("Element should exists.")
                    .children(menu_element)
                    .into_any_element();

                let layout_id = element.request_layout(window, cx);

                (
                    layout_id,
                    ContextMenuState {
                        element: Some(element),
                        draws_menu,
                        shared_state: state.shared_state.clone(),
                    },
                )
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(trigger_focus) = request_layout
            .shared_state
            .borrow()
            .trigger_focus_handle
            .as_ref()
        {
            window.set_focus_handle(trigger_focus, cx);
        }
        let position = request_layout.shared_state.borrow().position;
        request_layout.draws_menu.set(bounds.contains(&position));
        if let Some(element) = &mut request_layout.element {
            element.prepaint(window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let trigger = Rc::new(Trigger {
            shared_state: request_layout.shared_state.clone(),
            builder: self.menu.clone(),
            hitbox: hitbox.clone(),
            parent: PAINTING_TRIGGER.with(|current| current.borrow().clone()),
        });

        // Aspen fork: a long press opens a menu only where the trigger says
        // so, with a menu of its own for it (`held_menu`) or a claim to the
        // press (`claims_long_press`): what a finger held on anything else
        // does is the app's to say. It is taken as it is captured, before
        // anything inside the trigger (a tooltip, a selection) can take it as
        // it bubbles.
        if self.held_menu.is_some() || self.claims_long_press.is_some() {
            let trigger = trigger.clone();
            let claims = self.claims_long_press.clone();
            let held = self.held_menu.clone().map(|builder| {
                Rc::new(Trigger {
                    shared_state: trigger.shared_state.clone(),
                    builder: Some(builder),
                    hitbox: trigger.hitbox.clone(),
                    // Nothing outside it stands in for it.
                    parent: None,
                })
            });
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if event.phase != TouchPhase::Started
                    || !phase.capture()
                    || window.default_prevented()
                    || !trigger.hitbox.is_hovered(window)
                {
                    return;
                }
                let at = event.start_position;
                let claimed = claims.as_ref().is_some_and(|claims| claims(at, window, cx));
                let (trigger, beneath) = match &held {
                    _ if claimed => (&trigger, None),
                    Some(held) => (held, Some(trigger.hitbox.bounds)),
                    None => return,
                };
                window.prevent_default();
                cx.stop_propagation();
                open_menu(trigger, at, beneath, window, cx);
            });
        }

        // Register before child paint so bubbling reaches the innermost
        // trigger first, after its input has had a chance to take focus.
        window.on_mouse_event({
            let trigger = trigger.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Right
                    || !trigger.hitbox.is_hovered(window)
                {
                    return;
                }
                // Aspen fork: the right clicks a browser keeps its own menu
                // for get none of the app's. With Shift held the press is
                // left to the platform, and one a control inside claimed (an
                // input, for its cut, copy, and paste) stays that control's.
                if event.modifiers.shift
                    || gpui_base::GlobalState::take_context_menu_claim(event.position, cx)
                {
                    return;
                }
                cx.stop_propagation();
                // Aspen fork: over text selected within the trigger, the menu
                // is the one that copies it.
                if gpui_base::TextSelection::selected_within(trigger.hitbox.bounds, window, cx) {
                    NativeMenu::new()
                        .menu(crate::input::text_menu_words(cx).copy, Box::new(gpui_base::input::Copy))
                        .show(event.position, window, cx);
                    return;
                }
                open_menu(&trigger, event.position, None, window, cx);
            }
        });

        *self.keyboard.borrow_mut() = Some(trigger.clone());

        // Triggers painted inside this one record it as their parent, so an
        // inner trigger with nothing to offer can hand the press outward.
        let parent = PAINTING_TRIGGER.with(|current| current.replace(Some(trigger)));
        if let Some(element) = &mut request_layout.element {
            element.paint(window, cx);
        }
        PAINTING_TRIGGER.with(|current| *current.borrow_mut() = parent);
    }
}

type MenuBuilder = dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu;

/// Aspen fork: whether a long press starting at a point is the trigger's own.
type LongPressClaim = dyn Fn(Point<Pixels>, &Window, &App) -> bool;

/// A context menu trigger as painted in the current frame.
pub(crate) struct Trigger {
    shared_state: Rc<RefCell<ContextMenuSharedState>>,
    builder: Option<Rc<MenuBuilder>>,
    hitbox: Hitbox,
    /// The trigger this one was painted inside, if any.
    parent: Option<Rc<Trigger>>,
}

thread_local! {
    /// The innermost trigger whose children are being painted.
    static PAINTING_TRIGGER: RefCell<Option<Rc<Trigger>>> = const { RefCell::new(None) };
}

/// Opens the menu of the innermost trigger with something to offer at
/// `position`, starting from `trigger`.
///
/// The innermost trigger stops the press so outer triggers never see it, but
/// its builder may return an empty menu (a `DataTable` or `Tree` without a
/// menu of its own does). The press then falls through to the enclosing
/// triggers under the pointer, innermost first.
///
/// Aspen fork: `beneath` is the trigger a held menu opens beneath, rather than at the
/// position.
fn open_menu(
    trigger: &Rc<Trigger>,
    position: Point<Pixels>,
    beneath: Option<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    // A managed tooltip on the trigger (a Kit `Button`'s, say) only hides on a
    // left press; the menu opening over it must not leave it up.
    if let Some(overlay) = WindowState::tooltip_overlay(window, cx) {
        overlay.update(cx, |overlay, cx| overlay.hide(cx));
    }

    let mut candidates = vec![trigger.clone()];
    let mut parent = trigger.parent.clone();
    while let Some(trigger) = parent {
        if trigger.hitbox.is_hovered(window) {
            candidates.push(trigger.clone());
        }
        parent = trigger.parent.clone();
    }

    // Capture the focused element to restore focus to on dismiss.
    // If focus is still on a previous menu, keep its captured focus.
    let previous_focus_handle = window.focused(cx).and_then(|focused| {
        candidates
            .iter()
            .find_map(|trigger| {
                let shared_state = trigger.shared_state.borrow();
                shared_state
                    .menu_view
                    .as_ref()
                    .filter(|menu| menu.read(cx).focus_handle == focused)
                    .map(|menu| menu.read(cx).previous_focus_handle.clone())
            })
            .unwrap_or(Some(focused))
    });

    // Retain the old menu's owner before clearing replacement state.
    let previous_selection_input = candidates.iter().find_map(|trigger| {
        let state = trigger.shared_state.borrow();
        let menu_focused = state.menu_view.as_ref().is_some_and(|menu| {
            let focus = menu.focus_handle(cx);
            focus.is_focused(window) || focus.contains_focused(window, cx)
        });
        state
            .selection_input
            .as_ref()
            .filter(|input| menu_focused || input.focus_handle(cx).is_focused(window))
            .cloned()
    });
    for trigger in &candidates {
        // Clear any existing menu view to allow immediate replacement.
        let mut shared_state = trigger.shared_state.borrow_mut();
        shared_state.menu_view = None;
        shared_state.selection_input = None;
        shared_state._subscription = None;
        shared_state.open = false;
        shared_state.departure = None;
    }

    // Use defer to build the menu in the next frame, avoiding race conditions
    window.defer(cx, {
        move |window, cx| {
            // Resolve after pointer dispatch: the inner input has
            // now taken focus and published its state, even if it
            // was unfocused in the last rendered frame.
            let selection_input =
                WindowState::try_update(window, cx, |state, _, _| state.focused_input.clone())
                    .flatten()
                    .filter(|input| input.focus_handle(cx).is_focused(window))
                    .or(previous_selection_input);
            // An empty menu is never drawn, so nothing would dismiss it and
            // hand focus back: skip it and leave focus where it is.
            let Some((shared_state, menu)) = candidates.into_iter().find_map(|trigger| {
                let builder = trigger.builder.clone()?;
                let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                    builder(menu, window, cx)
                });
                (!menu.read(cx).is_empty()).then(|| (trigger.shared_state.clone(), menu))
            }) else {
                return;
            };
            {
                let mut shared_state = shared_state.borrow_mut();
                shared_state.position = position;
                shared_state.beneath = beneath;
                shared_state.open = true;
            }
            let trigger_focus_handle = shared_state.borrow().trigger_focus_handle.clone();
            menu.update(cx, |menu, cx| {
                menu.set_trigger_focus(trigger_focus_handle, cx);
                menu.set_previous_focus(previous_focus_handle, cx);
            });

            // A menu on another element must not keep the last
            // focused input highlighted. An explicit action target
            // takes precedence over where the press landed.
            let selection_input = selection_input.filter(|input| {
                let Some(bounds) = input.input_bounds(cx) else {
                    return false;
                };
                match menu.read(cx).action_context.as_ref() {
                    Some(target) => target == &input.focus_handle(cx),
                    None => bounds.contains(&position),
                }
            });
            if let Some(input) = selection_input.as_ref() {
                input.set_selection_focus(Some(menu.focus_handle(cx)), cx);
            }

            // Focus before the menu's first frame, not while prepainting it:
            // a frame reports one focused accessibility node, and the element
            // that held focus may already have claimed it by then.
            menu.focus_handle(cx).focus(window, cx);
            // Aspen fork: opened from the keyboard (Shift+F10, the Menu key),
            // the menu opens on its first item.
            if window.last_input_was_keyboard() {
                menu.update(cx, |menu, cx| menu.select_first_item(cx));
            }

            // Set up the subscription for dismiss handling.
            // Hold a Weak here, not a strong clone: the closure
            // would otherwise close the cycle
            // `shared_state -> _subscription -> closure ->
            // shared_state`, so a menu left open when the window
            // closes leaks its PopupMenu entity.
            let _subscription = window.subscribe(&menu, cx, {
                let shared_state = Rc::downgrade(&shared_state);
                move |_, _: &DismissEvent, window, cx| {
                    if let Some(shared_state) = shared_state.upgrade() {
                        let mut state = shared_state.borrow_mut();
                        // Aspen fork: it leaves before it goes.
                        if state.open {
                            state.departure = gpui_base::Departure::start(cx);
                        }
                        state.open = false;
                        state.selection_input = None;
                        window.refresh();
                    }
                }
            });

            // Update the shared state with the built menu and subscription
            {
                let mut state = shared_state.borrow_mut();
                state.menu_view = Some(menu.clone());
                state.selection_input = selection_input;
                state._subscription = Some(_subscription);
                window.refresh();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::PopupMenuItem;
    use crate::theme::Theme;
    use gpui::{
        Context, FocusHandle, IntoElement, KeyBinding, Render, TestAppContext, VisualTestContext,
        actions, point, px,
    };
    use std::cell::Cell;

    actions!(context_menu_test, [RemoveTab, CopyText]);

    /// The regression shape: the action handler lives on the trigger's
    /// ancestor (like an action bar), which is NOT on the focus path while
    /// focus is in the content area.
    struct TestRoot {
        content_focus: FocusHandle,
        received: Rc<Cell<bool>>,
    }

    impl Render for TestRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let received = self.received.clone();
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(40.))
                        .track_focus(&self.content_focus),
                )
                .child(
                    div()
                        .id("action-bar")
                        .h(px(60.))
                        .on_action(move |_: &RemoveTab, _, _| received.set(true))
                        .child(
                            div()
                                .id("tab")
                                .size_full()
                                .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab))),
                        ),
                )
        }
    }

    #[gpui::test]
    fn action_bubbles_from_trigger_and_focus_restores_on_dismiss(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::default());
            super::super::popup_menu::init(cx);
        });

        let received = Rc::new(Cell::new(false));
        let (root, cx) = cx.add_window_view({
            let received = received.clone();
            move |window, cx| {
                let content_focus = cx.focus_handle();
                content_focus.focus(window, cx);
                TestRoot {
                    content_focus,
                    received,
                }
            }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        // Right-click inside the tab to open the context menu.
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Right,
            position: point(px(50.), px(70.)),
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        });
        // The menu entity is built and focused in a deferred callback, then
        // rendered on the next draw.
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        // Select "Close" and confirm. Keyboard confirm and mouse click share
        // the same `confirm` path in `PopupMenu`.
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();

        // The action must reach the handler on the trigger's ancestor chain,
        // even though the action bar was never on the focus path.
        assert!(received.get());
        // And dismiss must restore focus to where it was before the menu
        // opened, keeping the dangling-focus fix (#2614).
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });
    }

    /// Focus inside a trigger: Shift+F10 opens its menu, as a right click
    /// would, so a keyboard user reaches what the menu offers.
    struct KeyboardRoot {
        field: FocusHandle,
        received: Rc<Cell<bool>>,
    }

    impl Render for KeyboardRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let received = self.received.clone();
            div()
                .size_full()
                .on_action(move |_: &RemoveTab, _, _| received.set(true))
                .child(
                    div()
                        .id("tab")
                        .w(px(100.))
                        .h(px(30.))
                        .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab)))
                        .child(div().id("field").size_full().track_focus(&self.field)),
                )
        }
    }

    #[gpui::test]
    fn shift_f10_opens_the_menu_of_the_focused_element(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let received = Rc::new(Cell::new(false));
        let (_, cx) = cx.add_window_view({
            let received = received.clone();
            move |window, cx| {
                let field = cx.focus_handle();
                field.focus(window, cx);
                KeyboardRoot { field, received }
            }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();

        assert!(
            received.get(),
            "Shift+F10 must open the menu, and its item run"
        );
    }

    /// Aspen fork: a menu opened from the keyboard opens on its first item,
    /// so Enter at once does what that item does.
    #[gpui::test]
    fn shift_f10_opens_the_menu_on_its_first_item(cx: &mut TestAppContext) {
        struct TwoItems {
            field: FocusHandle,
            ran: Rc<Cell<Option<&'static str>>>,
        }

        impl Render for TwoItems {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let (closed, copied) = (self.ran.clone(), self.ran.clone());
                div()
                    .size_full()
                    .on_action(move |_: &RemoveTab, _, _| closed.set(Some("close")))
                    .on_action(move |_: &CopyText, _, _| copied.set(Some("copy")))
                    .child(
                        div()
                            .id("tab")
                            .w(px(100.))
                            .h(px(30.))
                            .context_menu(|menu, _, _| {
                                menu.menu("Close", Box::new(RemoveTab))
                                    .menu("Copy", Box::new(CopyText))
                            })
                            .child(div().id("field").size_full().track_focus(&self.field)),
                    )
            }
        }

        cx.update(|cx| crate::init(cx));
        let ran = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view({
            let ran = ran.clone();
            move |window, cx| {
                let field = cx.focus_handle();
                field.focus(window, cx);
                TwoItems { field, ran }
            }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        assert_eq!(ran.get(), Some("close"));
    }

    const CONTEXT: &str = "context_menu_test";

    /// The story shape: nothing is focused, the key binding lives in the key
    /// context of the trigger's ancestor, and other content outside that
    /// context paints after the trigger.
    struct UnfocusedRoot {
        frames: Rc<Cell<usize>>,
    }

    impl Render for UnfocusedRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.frames.set(self.frames.get() + 1);
            div()
                .size_full()
                .child(
                    div()
                        .key_context(CONTEXT)
                        .on_action(|_: &CopyText, _, _| {})
                        .child(
                            div()
                                .id("tab")
                                .w(px(100.))
                                .h(px(30.))
                                .context_menu(|menu, _, _| menu.menu("Copy", Box::new(CopyText))),
                        ),
                )
                .child(div().child("Status"))
        }
    }

    /// The issue shape (#3134): rows rendered from one call site without an
    /// `ElementId` share the context menu's element state.
    struct RowsRoot {
        clicked: Rc<Cell<usize>>,
    }

    impl Render for RowsRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children((0..3).map(|_| {
                let clicked = self.clicked.clone();
                div()
                    .w(px(100.))
                    .h(px(30.))
                    .context_menu(move |menu, _, _| {
                        let clicked = clicked.clone();
                        menu.item(
                            PopupMenuItem::new("Favorite")
                                .on_click(move |_, _, _| clicked.set(clicked.get() + 1)),
                        )
                    })
            }))
        }
    }

    #[gpui::test]
    fn item_click_fires_once_from_rows_without_an_id(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let clicked = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |_, _| RowsRoot { clicked }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Right-click the second row; the menu opens at the press position.
        let press = point(px(10.), px(40.));
        cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Click the first item, which sits inside the menu's content padding.
        let item = point(press.x + px(30.), press.y + px(17.));
        cx.simulate_mouse_move(item, None, Default::default());
        cx.simulate_click(item, Default::default());
        cx.run_until_parked();

        assert_eq!(
            clicked.get(),
            1,
            "the item's on_click must fire exactly once"
        );
    }

    const LEAVING: std::time::Duration = std::time::Duration::from_millis(160);

    /// Aspen fork: a dismissed menu is drawn where it rested while it leaves, as
    /// `gpui_base::PopupDeparture` says, its items answering no press, then goes; where motion
    /// is off it goes at once.
    #[gpui::test]
    fn a_dismissed_menu_leaves_before_it_goes(cx: &mut TestAppContext) {
        for reduce_motion in [false, true] {
            cx.update(|cx| {
                crate::init(cx);
                cx.set_reduce_motion(reduce_motion);
                cx.set_global(gpui_base::PopupDeparture {
                    duration: LEAVING,
                    easing: gpui_base::motion::Easing::Linear,
                });
            });
            let clicked = Rc::new(Cell::new(0));
            let (_, cx) = cx.add_window_view({
                let clicked = clicked.clone();
                move |_, _| RowsRoot { clicked }
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let press = point(px(10.), px(40.));
            cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
            cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let [open] = menus_drawn(cx)[..] else {
                panic!("one menu must open");
            };

            cx.simulate_keystrokes("escape");
            cx.update(|window, cx| window.draw(cx).clear(cx));
            if reduce_motion {
                assert_eq!(menus_drawn(cx), [], "with motion off the menu goes at once");
                continue;
            }
            assert_eq!(
                menus_drawn(cx),
                [open],
                "the dismissed menu is drawn where it rested"
            );
            let item = point(press.x + px(30.), press.y + px(17.));
            cx.simulate_mouse_move(item, None, Default::default());
            cx.simulate_click(item, Default::default());
            cx.run_until_parked();
            assert_eq!(clicked.get(), 0, "the leaving menu's item took a press");

            cx.executor().advance_clock(LEAVING / 2);
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(menus_drawn(cx).len(), 1, "still leaving halfway");
            cx.executor().advance_clock(LEAVING);
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(menus_drawn(cx), [], "the menu is gone once it has left");
        }
    }

    /// Opening a context menu and closing the window without dismissing the
    /// menu must release the `PopupMenu` entity (#3223): the dismiss
    /// subscription used to capture a strong `Rc` clone of `shared_state`,
    /// and the app-global listener registry kept that clone alive even after
    /// the window (and its element state) was gone, so the menu entity
    /// survived the window. The subscription now holds a `Weak` instead.
    #[gpui::test]
    fn open_without_dismiss_releases_the_menu_entity(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let before = cx.update(|cx| cx.leak_detector_snapshot());

        {
            let (_, cx) = cx.add_window_view(|_, _| RowsRoot {
                clicked: Rc::new(Cell::new(0)),
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });

            // Right-click the first row; the menu opens and is left open.
            let press = point(px(10.), px(10.));
            cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
            cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });

            // Close the window without dismissing the menu.
            cx.update(|window, _| window.remove_window());
            cx.run_until_parked();
        }

        // The app itself is still alive here, so the global listener registry
        // (which held the subscription's strong `Rc` clone) is too: any entity
        // leaked by the old cycle is still reachable and detected.
        cx.update(|cx| cx.assert_no_new_leaks(&before));
    }

    /// Records whether the content held focus as each frame began.
    struct FocusRecordingRoot {
        content_focus: FocusHandle,
        content_focused_at_render: Rc<Cell<bool>>,
    }

    impl Render for FocusRecordingRoot {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.content_focused_at_render
                .set(self.content_focus.is_focused(window));
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(40.))
                        .track_focus(&self.content_focus),
                )
                .child(
                    div()
                        .id("tab")
                        .h(px(60.))
                        .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab))),
                )
        }
    }

    /// The issue shape (#3364): a frame reports one focused accessibility
    /// node, claimed in prepaint by whichever focused element comes first.
    /// Moving focus to the menu while prepainting it let the previous focus
    /// claim the frame first, which aborts debug builds.
    #[gpui::test]
    fn menu_takes_focus_before_its_first_frame(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let content_focused_at_render = Rc::new(Cell::new(false));
        let (root, cx) = cx.add_window_view({
            let content_focused_at_render = content_focused_at_render.clone();
            move |window, cx| {
                let content_focus = cx.focus_handle();
                content_focus.focus(window, cx);
                FocusRecordingRoot {
                    content_focus,
                    content_focused_at_render,
                }
            }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(content_focused_at_render.get());

        cx.simulate_mouse_down(
            point(px(50.), px(70.)),
            MouseButton::Right,
            Default::default(),
        );

        assert!(
            !content_focused_at_render.get(),
            "focus must leave the content before the frame that draws the menu"
        );
        cx.update(|window, cx| {
            let focused = window.focused(cx);
            assert!(focused.is_some() && focused.as_ref() != Some(&content_focus));
        });
    }

    /// Focus in the content, beside a trigger whose builder has nothing to
    /// offer.
    struct EmptyMenuRoot {
        content_focus: FocusHandle,
    }

    impl Render for EmptyMenuRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(40.))
                        .track_focus(&self.content_focus),
                )
                .child(div().id("tab").h(px(60.)).context_menu(|menu, _, _| menu))
        }
    }

    /// A builder may have nothing to offer where the press landed. The empty
    /// menu is never drawn, so nothing would dismiss it and hand focus back:
    /// it must not take focus, or actions dispatched through focus have
    /// nowhere to go until something else is focused.
    #[gpui::test]
    fn an_empty_menu_leaves_focus_where_it_was(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let (root, cx) = cx.add_window_view(|window, cx| {
            let content_focus = cx.focus_handle();
            content_focus.focus(window, cx);
            EmptyMenuRoot { content_focus }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let press = point(px(50.), px(70.));
        cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });
    }

    #[gpui::test]
    fn shortcut_hint_is_painted_on_the_frame_the_menu_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-c", CopyText, Some(CONTEXT))]);
        });
        let frames = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let frames = frames.clone();
            move |_, _| UnfocusedRoot { frames }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.focused(cx).is_none());
        });
        let frames_before_open = frames.get();

        // Right-click inside the tab; the menu is built in a deferred callback
        // and drawn on the frame that follows.
        cx.simulate_mouse_down(
            point(px(10.), px(10.)),
            MouseButton::Right,
            Default::default(),
        );

        assert_eq!(
            frames.get(),
            frames_before_open + 1,
            "the press must be followed by exactly one frame for this to test the first one"
        );
        assert!(
            cx.debug_bounds("kbd:ctrl-c").is_some(),
            "the shortcut hint must be painted on the same frame as its item"
        );
    }

    /// A button below an open menu, to see whether the click that closes the
    /// menu also reaches it.
    struct ClickBelowRoot {
        clicked: Rc<Cell<bool>>,
    }

    impl Render for ClickBelowRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicked = self.clicked.clone();
            div()
                .size_full()
                .child(
                    div()
                        .id("trigger")
                        .h(px(30.))
                        .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab))),
                )
                .child(
                    div()
                        .id("below")
                        .h(px(100.))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| clicked.set(true)),
                )
        }
    }

    /// Aspen fork: upstream lets the click through unless each menu asks for it to be kept.
    #[gpui::test]
    fn the_click_that_closes_the_menu_does_not_reach_the_ui_below(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::default());
            super::super::popup_menu::init(cx);
        });
        let clicked = Rc::new(Cell::new(false));
        let (_, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |_, _| ClickBelowRoot { clicked }
        });
        let cx: &mut VisualTestContext = cx;
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Right,
            position: point(px(50.), px(15.)),
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        cx.simulate_click(point(px(50.), px(100.)), Default::default());
        cx.run_until_parked();
        assert!(!clicked.get());

        // The menu closed, the next click reaches it.
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        cx.simulate_click(point(px(50.), px(100.)), Default::default());
        assert!(clicked.get());
    }

    use gpui::AppContext as _;
    const TOOLTIP_MARK: u32 = 0x7a135e;

    /// A trigger with a managed tooltip (as a Kit `Button` has) that also opens a context menu.
    struct ManagedTrigger;

    impl Render for ManagedTrigger {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use crate::tooltip::ManagedTooltipExt as _;
            div().size_full().child(
                div()
                    .id("trigger")
                    .w(px(200.))
                    .h(px(40.))
                    .managed_tooltip(|_, cx| {
                        cx.new(|_| crate::tooltip::Tooltip::new("Tip").bg(gpui::rgb(TOOLTIP_MARK)))
                            .into()
                    })
                    .context_menu(|menu, _, _| menu.label("Item")),
            )
        }
    }

    fn tooltip_painted(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let mark: gpui::Background = gpui::rgb(TOOLTIP_MARK).into();
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == mark)
        })
    }

    fn wait(cx: &mut VisualTestContext) {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn opening_the_menu_hides_the_triggers_managed_tooltip(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), move |window, cx| {
                let view = cx.new(|_| ManagedTrigger);
                cx.new(|cx| crate::Root::new(view, window, cx))
            })
        });
        let window = cx.foreground_executor().block_test(window).unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        _ = tooltip_painted(cx);

        let at = point(px(50.), px(20.));
        cx.simulate_mouse_move(at, None, Default::default());
        _ = tooltip_painted(cx);
        wait(cx);
        assert!(tooltip_painted(cx), "the tooltip shows after its delay");

        cx.simulate_mouse_down(at, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(at, MouseButton::Right, Default::default());
        cx.run_until_parked();
        assert!(!tooltip_painted(cx), "opening the menu hides the tooltip");
        wait(cx);
        assert!(
            !tooltip_painted(cx),
            "and it stays hidden while the menu is open"
        );
    }

    /// A keyboard-opened context menu hangs from the trigger's start corner.
    /// The anchor corner is logical, so in RTL the menu must open from the
    /// trigger's right edge; from the left edge it opens outside the trigger.
    #[gpui::test]
    fn shift_f10_opens_the_menu_from_the_triggers_start_corner_in_rtl(cx: &mut TestAppContext) {
        use gpui_base::{LayoutDirection, TestSupportExt as _, test_support::find};

        struct StartCornerRoot {
            field: FocusHandle,
        }

        impl Render for StartCornerRoot {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().p(px(200.)).child(
                    div()
                        .id("tab")
                        .test_support()
                        .w(px(100.))
                        .h(px(30.))
                        .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab)))
                        .child(div().id("field").size_full().track_focus(&self.field)),
                )
            }
        }

        cx.update(crate::init);
        for direction in [LayoutDirection::Ltr, LayoutDirection::Rtl] {
            cx.update(|cx| direction.set_global(cx));
            let (_, cx) = cx.add_window_view(|window, cx| {
                let field = cx.focus_handle();
                field.focus(window, cx);
                StartCornerRoot { field }
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));

            cx.simulate_keystrokes("shift-f10");
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));

            cx.update(|window, _| {
                let trigger = find(window, &[], &"tab".into())
                    .expect("the trigger")
                    .bounds();
                let menu = find(window, &[], &"popup-menu".into())
                    .expect("Shift+F10 must open the menu")
                    .bounds();
                // The menu's anchor corner is its top start corner: the left
                // edge in LTR, the right edge (one pixel inside) in RTL.
                let (menu_start, trigger_start) = if direction.is_rtl() {
                    (menu.right(), trigger.right() - px(1.))
                } else {
                    (menu.left(), trigger.left())
                };
                assert_eq!(
                    menu_start, trigger_start,
                    "{direction:?}: the menu {menu:?} must open at the trigger's start edge {trigger:?}"
                );
            });
        }
    }

    /// Two triggers side by side filling the window, the first 200 pixels
    /// wide, each with a menu of an item named for it and a submenu, a
    /// focusable button at the first's top start, which takes focus on any
    /// press by preventing default, and a field at the second's top start
    /// that claims its own right press, as an input does.
    struct TwoTriggersRoot {
        built: Rc<RefCell<Vec<&'static str>>>,
        button: FocusHandle,
    }

    impl Render for TwoTriggersRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let trigger = |id: &'static str, built: Rc<RefCell<Vec<&'static str>>>| {
                div()
                    .id(id)
                    .h_full()
                    .context_menu(move |menu, window, cx| {
                        built.borrow_mut().push(id);
                        menu.menu(id, Box::new(RemoveTab))
                            .submenu("More", window, cx, |menu, _, _| {
                                menu.menu("Inner", Box::new(CopyText))
                            })
                    })
            };
            div()
                .size_full()
                .flex()
                .child(
                    trigger("first", self.built.clone()).w(px(200.)).child(
                        div()
                            .id("button")
                            .size(px(40.))
                            .track_focus(&self.button),
                    ),
                )
                .child(
                    trigger("second", self.built.clone()).flex_1().child(
                        div()
                            .id("field")
                            .size(px(40.))
                            .on_mouse_down(MouseButton::Right, |event, _, cx| {
                                gpui_base::GlobalState::claim_context_menu(event.position, cx)
                            }),
                    ),
                )
        }
    }

    fn two_triggers(
        cx: &mut TestAppContext,
    ) -> (Rc<RefCell<Vec<&'static str>>>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::default());
            super::super::popup_menu::init(cx);
        });
        let built = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let built = built.clone();
            move |_, cx| TwoTriggersRoot {
                built,
                button: cx.focus_handle(),
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (built, cx)
    }

    fn right_click(cx: &mut VisualTestContext, at: Point<Pixels>, modifiers: gpui::Modifiers) {
        cx.simulate_mouse_move(at, None, modifiers);
        cx.simulate_mouse_down(at, MouseButton::Right, modifiers);
        cx.simulate_mouse_up(at, MouseButton::Right, modifiers);
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// The menus drawn, by the bounds of each.
    fn menus_drawn(cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
        cx.update(|window, _| {
            gpui_base::test_support::find_all(window, &[], &"popup-menu".into())
                .into_iter()
                .map(|menu| menu.bounds())
                .collect()
        })
    }

    /// Aspen fork: a right click on the open menu does nothing: the menu stays
    /// as it was, and its owner's is not built again.
    #[gpui::test]
    fn a_right_click_on_the_open_menu_does_nothing(cx: &mut TestAppContext) {
        let (built, cx) = two_triggers(cx);
        right_click(cx, point(px(100.), px(100.)), Default::default());
        let [menu] = menus_drawn(cx)[..] else {
            panic!("one menu must open");
        };
        right_click(cx, menu.center(), Default::default());
        assert_eq!(*built.borrow(), ["first"], "the menu was built again");
        assert_eq!(menus_drawn(cx), [menu], "the menu must stay as it was");
    }

    /// Aspen fork: a right click on another trigger while a menu is open, even
    /// one with its submenu open, closes it and opens the other's at once.
    #[gpui::test]
    fn a_right_click_behind_an_open_menu_opens_the_next_at_once(cx: &mut TestAppContext) {
        let (built, cx) = two_triggers(cx);
        right_click(cx, point(px(20.), px(20.)), Default::default());
        let [first] = menus_drawn(cx)[..] else {
            panic!("the first trigger's menu must open");
        };
        // Its second row is the submenu: hovering it opens it.
        let submenu_row = point(first.center().x, first.bottom() - px(16.));
        cx.simulate_mouse_move(submenu_row, None, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let next = point(px(380.), px(180.));
        right_click(cx, next, Default::default());
        assert_eq!(*built.borrow(), ["first", "second"]);
        let menus = menus_drawn(cx);
        assert_eq!(menus.len(), 1, "the first menu must close: {menus:?}");
        assert_eq!(
            menus[0].origin, next,
            "the next menu must open at the pointer"
        );
    }

    /// Aspen fork: with Shift held the right click is left to the platform,
    /// and a press a control inside the trigger claimed stays that control's.
    /// A control that only takes focus on the press does not claim it.
    #[gpui::test]
    fn shift_and_a_claimed_press_open_no_menu(cx: &mut TestAppContext) {
        let (built, cx) = two_triggers(cx);
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        right_click(cx, point(px(100.), px(100.)), shift);
        right_click(cx, point(px(210.), px(10.)), Default::default());
        assert!(built.borrow().is_empty(), "built {:?}", built.borrow());
        assert!(menus_drawn(cx).is_empty());

        // A control that only takes focus leaves the press to the menu.
        right_click(cx, point(px(10.), px(10.)), Default::default());
        assert_eq!(*built.borrow(), ["first"]);
        assert_eq!(menus_drawn(cx).len(), 1);
    }

    /// Aspen fork: the menu hangs from the point by its top start corner, and
    /// turns to whichever side of the point has room, on each axis.
    #[gpui::test]
    fn the_menu_turns_to_the_side_of_the_point_with_room(cx: &mut TestAppContext) {
        let (_, cx) = two_triggers(cx);
        let viewport = cx.update(|window, _| window.viewport_size());
        let (left, top) = (px(300.), px(20.));
        let (right, bottom) = (viewport.width - px(10.), viewport.height - px(10.));
        for (at, corner) in [
            (point(left, top), Anchor::TopLeft),
            (point(right, top), Anchor::TopRight),
            (point(left, bottom), Anchor::BottomLeft),
            (point(right, bottom), Anchor::BottomRight),
        ] {
            right_click(cx, at, Default::default());
            let [menu] = menus_drawn(cx)[..] else {
                panic!("a menu must open at {at:?}");
            };
            assert_eq!(
                menu.corner(corner),
                at,
                "the menu {menu:?} must hang from the point by its {corner:?} corner"
            );
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    /// Aspen fork: selectable text inside a trigger that claims its long press
    /// only where `claims` says, counting the menus built.
    struct ClaimingRoot {
        text: Entity<gpui_base::TextViewState>,
        claims: bool,
        built: Rc<Cell<usize>>,
    }

    impl Render for ClaimingRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let built = self.built.clone();
            let claims = self.claims;
            div()
                .w(px(300.))
                .child(gpui_base::TextSelectionLayer)
                .child(
                    div()
                        .id("line")
                        .child(gpui_base::TextView::new(&self.text).selectable(true))
                        .context_menu(move |menu, _, _| {
                            built.set(built.get() + 1);
                            menu.menu("Copy", Box::new(CopyText))
                        })
                        .claims_long_press(move |_, _, _| claims),
                )
        }
    }

    /// Aspen fork: a long press over selectable text selects it, unless the
    /// trigger claims the press, which opens its menu.
    #[gpui::test]
    fn a_long_press_claimed_over_text_opens_the_menu(cx: &mut TestAppContext) {
        for claims in [false, true] {
            cx.update(|cx| crate::init(cx));
            let built = Rc::new(Cell::new(0));
            let (_, cx) = cx.add_window_view({
                let built = built.clone();
                move |_, cx| ClaimingRoot {
                    text: cx.new(|cx| gpui_base::TextViewState::markdown("quick select value", cx)),
                    claims,
                    built,
                }
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let start_position = point(px(10.), px(16.));
            cx.simulate_event(LongPressEvent {
                phase: TouchPhase::Started,
                start_position,
                position: start_position,
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            assert_eq!(built.get(), usize::from(claims), "claimed: {claims}");
        }
    }
}
