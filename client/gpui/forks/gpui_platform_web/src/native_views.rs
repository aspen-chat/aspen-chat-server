//! Aspen fork: elements of the page shown inside the window (`gpui::NativeView`): another site's
//! page in an `<iframe>`, a `<video>` whose pixels the page may not read.
//!
//! Each lies under the canvas, where the renderer erases what was painted before it, so whatever
//! is painted after it covers it and blends with it. It is attached to the document once and never
//! moved in it, since a browser loads an iframe again when it is; where it goes is set as each
//! scene is drawn, so the two move in the same frame.
//!
//! **The pointer.** The canvas itself takes none. An element over it of the same size does (the
//! window's input), and where a view shows with nothing of the application's that blocks the mouse
//! in front of it, that one is left out, by having its parts around the place take the pointer in
//! its stead. There the pointer falls through to the view, as the browser decides for itself, with
//! no event of ours in between: a page under the pointer tells the document around it nothing, so
//! a canvas that gave the pointer up by what it last heard would not know when to take it back,
//! and a touch has no move before it to learn from. Cutting the place out of one element with a
//! `clip-path` does as much for a press, but Chromium then scrolls nothing in a frame under it.
//!
//! **Scrolling** a page has no use for goes on to the box around it, as everywhere on the web.
//! That box scrolls too, through an extent far longer than anyone travels, in which the view stays
//! put; what it scrolls by is what the application hears as scrolling there.
//!
//! **The keyboard.** A press in a page takes the document's focus into it, which the window hears
//! of only as its own `blur`; the application is then told of the press, as one outside all it
//! draws, and of the view's focus. Tab reaches a view by the application's own order. The focus is
//! then put on an element just before the page (or just after it, going backwards) while the
//! browser has yet to act on the key, and the browser takes it to the first the page has. On the
//! page's far side another such element takes it from the page, and the application is given the
//! key that brought it there.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use gpui::{
    Bounds, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, NativeViewCovers, NativeViewId, PlatformInput, ScaledPixels, Scene, ScrollDelta,
    ScrollEvent, ScrollSource, TouchPhase, point, px,
};
use wasm_bindgen::prelude::*;

use crate::events::EventListenerHandle;
use crate::exposed::{Rect, exposed};
use crate::window::WebWindowInner;

/// The height of the extent a view's box scrolls through, short of the most a browser lays out.
const EXTENT: i32 = 8_000_000;
/// Where the box rests, and goes back to after scrolling.
const REST: i32 = EXTENT / 2;

/// How much wider than its view a box is, in CSS pixels, so that a scrollbar it has lies past the
/// view, where it is clipped.
const SCROLLBAR_ROOM: f64 = 40.;

pub(crate) struct NativeViews {
    /// Holds every view, under the canvas.
    beneath: web_sys::HtmlElement,
    /// Over the canvas: what hears the pointer.
    input: web_sys::HtmlElement,
    attached: RefCell<Vec<Rc<Attached>>>,
    covers: RefCell<Vec<NativeViewCovers>>,
    /// Where the pointer is left to the views, and the window's whole.
    holes: RefCell<(Vec<Rect>, Option<Rect>)>,
    /// What takes the pointer around them in the input's stead.
    around: RefCell<Vec<web_sys::HtmlElement>>,
    /// The view the application's focus is.
    focused: Cell<Option<NativeViewId>>,
    on_focused: RefCell<Option<Box<dyn FnMut(NativeViewId)>>>,
    /// The Tab the application is being given.
    tab: Cell<Option<Tab>>,
    /// The browser is left a Tab to act on, which goes into a view from beside it.
    entering: Cell<bool>,
    /// The window itself moves the document's focus.
    placing: Cell<bool>,
}

#[derive(Clone, Copy)]
struct Tab {
    /// Shift-Tab.
    backward: bool,
    /// The browser has yet to act on the key itself.
    unspent: bool,
}

/// One element, in the boxes that place it:
///
/// ```text
/// clip      what shows of the view, which clips the rest
///   before  takes the focus for Tab to go into the page from, and from the page going backwards
///   bounds  the whole view, which scrolls
///     extent
///       view
///   after   as `before`, on the other side
/// ```
struct Attached {
    id: NativeViewId,
    view: web_sys::HtmlElement,
    clip: web_sys::HtmlElement,
    bounds: web_sys::HtmlElement,
    before: web_sys::HtmlElement,
    after: web_sys::HtmlElement,
    placed: RefCell<Option<Placed>>,
    /// How far down its extent the box was last heard to be.
    scrolled: Cell<i32>,
    listeners: RefCell<Vec<EventListenerHandle>>,
}

/// Where a view is, in CSS pixels of the canvas.
#[derive(Clone, PartialEq)]
struct Placed {
    bounds: Rect,
    visible: Rect,
    background: String,
    /// A part of it nothing covers, the largest there is.
    exposed: Option<Rect>,
}

/// Takes the view out of the page when dropped.
struct Attachment {
    window: Weak<WebWindowInner>,
    id: NativeViewId,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if let Some(window) = self.window.upgrade() {
            window.native_views.detach(self.id);
        }
    }
}

fn styled(element: &web_sys::HtmlElement, properties: &[(&str, &str)]) {
    let style = element.style();
    for (property, value) in properties {
        style.set_property(property, value).ok();
    }
}

fn div(document: &web_sys::Document, styles: &[(&str, &str)]) -> Option<web_sys::HtmlElement> {
    let made = document.create_element("div").ok()?.unchecked_into();
    styled(&made, styles);
    Some(made)
}

/// Shows `element` in the window wherever the answer is an element of it. The window decides its
/// place and size from then on, and its `position`, `margin`, and `border`.
///
/// # Errors
///
/// Fails where the page refuses to hold it.
pub fn native_view(
    element: &web_sys::HtmlElement,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> anyhow::Result<gpui::NativeView> {
    // SAFETY: this platform's views are such elements, and a reference to one is live for the
    // call, in which the window takes its own.
    unsafe { gpui::NativeView::new(NonNull::from(element).cast(), window, cx) }
}

impl NativeViews {
    /// Puts what holds the views under `canvas`, and what hears the pointer over it.
    pub(crate) fn new(
        document: &web_sys::Document,
        canvas: &web_sys::HtmlCanvasElement,
    ) -> anyhow::Result<Self> {
        let covering = [
            ("position", "absolute"),
            ("left", "0"),
            ("top", "0"),
            ("width", "100%"),
            ("height", "100%"),
        ];
        let make = |styles: &[(&str, &str)]| {
            div(document, &covering)
                .inspect(|made| styled(made, styles))
                .ok_or_else(|| anyhow::anyhow!("Failed to make an element beside the canvas"))
        };
        let beneath = make(&[("overflow", "clip"), ("pointer-events", "none")])?;
        let input = make(&[
            ("outline", "none"),
            ("touch-action", "none"),
            ("-webkit-touch-callout", "none"),
            ("user-select", "none"),
            ("-webkit-user-select", "none"),
        ])?;
        input.set_tab_index(-1);
        input
            .set_attribute("aria-hidden", "true")
            .and_then(|()| canvas.before_with_node_1(&beneath))
            .and_then(|()| canvas.after_with_node_1(&input))
            .map_err(|error| {
                anyhow::anyhow!("Failed to put elements beside the canvas: {error:?}")
            })?;
        Ok(Self {
            beneath,
            input,
            attached: RefCell::default(),
            covers: RefCell::default(),
            holes: RefCell::default(),
            around: RefCell::default(),
            focused: Cell::default(),
            on_focused: RefCell::default(),
            tab: Cell::default(),
            entering: Cell::default(),
            placing: Cell::default(),
        })
    }

    /// The element that hears the pointer where the window's own content is.
    pub(crate) fn input(&self) -> &web_sys::HtmlElement {
        &self.input
    }

    /// Follows the canvas, shown at this size in CSS pixels.
    pub(crate) fn resize(&self, width: f64, height: f64) {
        for element in [&self.beneath, &self.input] {
            styled(
                element,
                &[
                    ("width", &format!("{width}px")),
                    ("height", &format!("{height}px")),
                ],
            );
        }
    }

    pub(crate) fn remove(&self) {
        self.attached.borrow_mut().clear();
        self.beneath.remove();
        self.input.remove();
    }

    /// Leaves the pointer to what is under the window in `holes`, of a window of this size.
    fn hear_around(&self, holes: Vec<Rect>, width: f64, height: f64) {
        let window = Rect {
            x: 0.,
            y: 0.,
            width,
            height,
        };
        let cut = (holes, Some(window));
        if *self.holes.borrow() == cut {
            return;
        }
        let holes = &cut.0;
        let (itself, parts) = if holes.is_empty() {
            ("auto", Vec::new())
        } else {
            ("none", exposed(window, holes))
        };
        styled(&self.input, &[("pointer-events", itself)]);
        let mut around = self.around.borrow_mut();
        while around.len() > parts.len() {
            if let Some(gone) = around.pop() {
                gone.remove();
            }
        }
        while around.len() < parts.len() {
            let styles = [("position", "absolute"), ("pointer-events", "auto")];
            let made = self
                .input
                .owner_document()
                .and_then(|document| div(&document, &styles))
                .filter(|made| self.input.append_child(made).is_ok());
            let Some(made) = made else {
                log::error!("the window cannot hear the pointer around a view");
                return;
            };
            around.push(made);
        }
        for (element, part) in around.iter().zip(&parts) {
            styled(
                element,
                &[
                    ("left", &format!("{}px", part.x)),
                    ("top", &format!("{}px", part.y)),
                    ("width", &format!("{}px", part.width)),
                    ("height", &format!("{}px", part.height)),
                ],
            );
        }
        *self.holes.borrow_mut() = cut;
    }

    pub(crate) fn set_covers(&self, covers: Vec<NativeViewCovers>) {
        *self.covers.borrow_mut() = covers;
    }

    pub(crate) fn on_focused(&self, callback: Box<dyn FnMut(NativeViewId)>) {
        *self.on_focused.borrow_mut() = Some(callback);
    }

    fn view(&self, id: NativeViewId) -> Option<Rc<Attached>> {
        self.attached
            .borrow()
            .iter()
            .find(|attached| attached.id == id)
            .cloned()
    }

    fn detach(&self, id: NativeViewId) {
        // The borrow ends before the element leaves the page, which may tell the window of a
        // change of focus.
        let gone = {
            let mut attached = self.attached.borrow_mut();
            let at = attached.iter().position(|attached| attached.id == id);
            at.map(|at| attached.remove(at))
        };
        if let Some(gone) = gone {
            gone.listeners.borrow_mut().clear();
            gone.clip.remove();
        }
        if self.focused.get() == Some(id) {
            self.focused.set(None);
        }
    }
}

impl Attached {
    fn new(
        document: &web_sys::Document,
        id: NativeViewId,
        view: web_sys::HtmlElement,
    ) -> Option<Self> {
        let clip = div(
            document,
            &[
                ("position", "absolute"),
                ("overflow", "clip"),
                ("visibility", "hidden"),
                ("pointer-events", "auto"),
                ("contain", "strict"),
            ],
        )?;
        let bounds = div(
            document,
            &[
                ("position", "absolute"),
                ("overflow", "hidden scroll"),
                ("overscroll-behavior", "contain"),
            ],
        )?;
        // A browser has Tab stop at a box that scrolls.
        bounds.set_tab_index(-1);
        let extent = div(document, &[("height", &format!("{EXTENT}px"))])?;
        let beside = || {
            div(
                document,
                &[
                    ("position", "absolute"),
                    ("left", "0"),
                    ("top", "0"),
                    ("width", "1px"),
                    ("height", "1px"),
                    ("outline", "none"),
                    ("pointer-events", "none"),
                ],
            )
            .inspect(|made| made.set_tab_index(0))
        };
        let (before, after) = (beside()?, beside()?);
        styled(
            &view,
            &[
                ("position", "sticky"),
                ("top", "0"),
                ("display", "block"),
                ("box-sizing", "border-box"),
                ("margin", "0"),
                ("border", "0"),
            ],
        );
        extent.append_child(&view).ok()?;
        bounds.append_child(&extent).ok()?;
        clip.append_with_node_3(&before, &bounds, &after).ok()?;
        Some(Self {
            id,
            view,
            clip,
            bounds,
            before,
            after,
            placed: RefCell::default(),
            scrolled: Cell::new(REST),
            listeners: RefCell::default(),
        })
    }

    fn place(&self, placed: Option<Placed>) {
        let mut held = self.placed.borrow_mut();
        if *held == placed {
            return;
        }
        match &placed {
            Some(at) => {
                styled(
                    &self.clip,
                    &[
                        ("left", &format!("{}px", at.visible.x)),
                        ("top", &format!("{}px", at.visible.y)),
                        ("width", &format!("{}px", at.visible.width)),
                        ("height", &format!("{}px", at.visible.height)),
                        ("background", &at.background),
                        ("visibility", "visible"),
                    ],
                );
                let height = format!("{}px", at.bounds.height);
                styled(
                    &self.bounds,
                    &[
                        ("left", &format!("{}px", at.bounds.x - at.visible.x)),
                        ("top", &format!("{}px", at.bounds.y - at.visible.y)),
                        ("width", &format!("{}px", at.bounds.width + SCROLLBAR_ROOM)),
                        ("height", &height),
                    ],
                );
                styled(
                    &self.view,
                    &[
                        ("width", &format!("{}px", at.bounds.width)),
                        ("height", &height),
                    ],
                );
                // A box of no size keeps no place to scroll to.
                if held.is_none() {
                    self.rest();
                }
            }
            // Hidden rather than taken out, so a page goes on as one scrolled out of sight does.
            None => styled(&self.clip, &[("visibility", "hidden")]),
        }
        *held = placed;
    }

    /// Puts the box back in the middle of its extent.
    fn rest(&self) {
        self.scrolled.set(REST);
        self.bounds.set_scroll_top(REST);
    }
}

impl WebWindowInner {
    /// Adds `view` to the page, hidden until a scene shows it.
    ///
    /// # Safety
    ///
    /// `view` points to a live [`web_sys::HtmlElement`].
    pub(crate) unsafe fn attach_native_view(
        self: &Rc<Self>,
        id: NativeViewId,
        view: NonNull<c_void>,
    ) -> Option<Box<dyn Any>> {
        // SAFETY: the caller's.
        let view = unsafe { view.cast::<web_sys::HtmlElement>().as_ref() }.clone();
        let document = self.browser_window.document()?;
        let attached = Rc::new(Attached::new(&document, id, view)?);
        self.native_views
            .beneath
            .append_child(&attached.clip)
            .ok()?;
        *attached.listeners.borrow_mut() = self.listen_to_view(&attached);
        self.native_views.attached.borrow_mut().push(attached);
        Some(Box::new(Attachment {
            window: Rc::downgrade(self),
            id,
        }))
    }

    fn listen_to_view(self: &Rc<Self>, attached: &Rc<Attached>) -> Vec<EventListenerHandle> {
        let listen = |target: &web_sys::HtmlElement,
                      event: &'static str,
                      heard: fn(&Rc<WebWindowInner>, &Attached)| {
            let (window, attached) = (Rc::downgrade(self), Rc::downgrade(attached));
            EventListenerHandle::add(target, event, move |_| {
                if let (Some(window), Some(attached)) = (window.upgrade(), attached.upgrade()) {
                    heard(&window, &attached);
                }
            })
        };
        vec![
            listen(&attached.bounds, "scroll", Self::view_scrolled),
            // Only once nothing moves it: putting it back in the middle of a gesture would end it.
            listen(&attached.bounds, "scrollend", |_, attached| attached.rest()),
            listen(&attached.before, "focus", |window, attached| {
                window.focus_left_view(attached, true);
            }),
            listen(&attached.after, "focus", |window, attached| {
                window.focus_left_view(attached, false);
            }),
        ]
    }

    /// Puts each view where `scene` has it, and cuts what hears the pointer to match.
    pub(crate) fn place_native_views(&self, scene: &Scene) {
        let views = &self.native_views;
        let attached = views.attached.borrow().clone();
        if attached.is_empty() && views.holes.borrow().0.is_empty() {
            return;
        }
        let Some(shown) = self.accessibility.shown() else {
            return;
        };
        let rect = |bounds: &Bounds<ScaledPixels>| Rect {
            x: f64::from(bounds.origin.x.as_f32()) * shown.scale,
            y: f64::from(bounds.origin.y.as_f32()) * shown.scale,
            width: f64::from(bounds.size.width.as_f32()) * shown.scale,
            height: f64::from(bounds.size.height.as_f32()) * shown.scale,
        };
        let covers = views.covers.borrow();
        let full_screen = self.full_screen_element();
        let mut holes = Vec::new();
        let mut came_back = None;
        for view in attached {
            // A view its own page made full screen is the browser's to place until it leaves.
            if full_screen.as_ref() == Some(&view.view) {
                continue;
            }
            let painted = scene
                .native_views
                .iter()
                .find(|painted| painted.id == view.id);
            let placed = painted.and_then(|painted| {
                let bounds = rect(&painted.bounds);
                let visible = bounds.intersect(&rect(&painted.content_mask.bounds));
                if visible.is_empty() {
                    return None;
                }
                let covers: Vec<_> = covers
                    .iter()
                    .filter(|covers| covers.id == view.id)
                    .flat_map(|covers| covers.covers.iter().map(rect))
                    .collect();
                let uncovered = exposed(visible, &covers);
                let area = |part: &Rect| part.width * part.height;
                let largest = uncovered
                    .iter()
                    .copied()
                    .max_by(|a, b| area(a).total_cmp(&area(b)));
                holes.extend(uncovered);
                let color = painted.background.to_rgb();
                Some(Placed {
                    bounds,
                    visible,
                    background: format!(
                        "rgb({} {} {} / {})",
                        color.r * 255.,
                        color.g * 255.,
                        color.b * 255.,
                        color.a
                    ),
                    exposed: largest,
                })
            });
            if placed.is_some()
                && view.placed.borrow().is_none()
                && views.focused.get() == Some(view.id)
            {
                came_back = Some(view.clone());
            }
            view.place(placed);
        }
        views.hear_around(holes, shown.width, shown.height);
        // A browser takes the focus from a page it hides, but the application still has it there.
        if let Some(view) = came_back
            && self.is_focus_in_window()
        {
            self.place_focus(&view.view);
        }
    }

    /// Gives `element` the document's focus, with nothing read into it by the window, which may be
    /// in the middle of an update.
    fn place_focus(&self, element: &web_sys::HtmlElement) {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let placing = self.native_views.placing.replace(true);
        let suppressed = self.suppress_focus_status_events.replace(true);
        if let Err(error) = element.focus_with_options(&options) {
            log::warn!("a view cannot be given the keyboard: {error:?}");
        }
        self.suppress_focus_status_events.set(suppressed);
        self.native_views.placing.set(placing);
    }

    /// The element full screen, if any.
    pub(crate) fn full_screen_element(&self) -> Option<web_sys::HtmlElement> {
        self.browser_window
            .document()?
            .fullscreen_element()?
            .dyn_into()
            .ok()
    }

    fn active_element(&self) -> Option<web_sys::Element> {
        self.browser_window.document()?.active_element()
    }

    /// The document's focus is the window's own, or nothing's.
    pub(crate) fn is_focus_in_window(&self) -> bool {
        self.active_element().is_none_or(|active| {
            active.tag_name() == "BODY"
                || active == **self.native_views.input()
                || self.accessibility.container().contains(Some(&active))
        })
    }

    /// The view the document's focus is in.
    fn view_with_focus(&self) -> Option<Rc<Attached>> {
        let active = self.active_element()?;
        let attached = self.native_views.attached.borrow();
        attached
            .iter()
            .find(|attached| active == *attached.view)
            .cloned()
    }

    /// The application's focus is the view `id`, or something of its own.
    pub(crate) fn set_focused_native_view(&self, id: Option<NativeViewId>) {
        let views = &self.native_views;
        views.focused.set(id);
        let Some(id) = id else {
            let of_a_view = self.active_element().is_some_and(|active| {
                views
                    .attached
                    .borrow()
                    .iter()
                    .any(|attached| attached.clip.contains(Some(&active)))
            });
            if of_a_view {
                let suppressed = self.suppress_focus_status_events.replace(true);
                self.take_focus();
                self.suppress_focus_status_events.set(suppressed);
            }
            return;
        };
        let Some(view) = views.view(id) else {
            return;
        };
        if self
            .active_element()
            .is_some_and(|active| active == *view.view)
        {
            return;
        }
        match views.tab.get() {
            Some(Tab {
                backward,
                unspent: true,
            }) => {
                views.entering.set(true);
                self.place_focus(if backward { &view.after } else { &view.before });
            }
            Some(Tab { unspent: false, .. }) | None => self.place_focus(&view.view),
        }
    }

    /// Gives the application a key press by `dispatch`, which the browser has yet to act on;
    /// `backward` when it is Tab (`false`) or Shift-Tab. Answers what `dispatch` did, and whether
    /// the key is left to the browser, for its focus to go into a view.
    pub(crate) fn tabbing<R>(
        &self,
        backward: Option<bool>,
        dispatch: impl FnOnce() -> R,
    ) -> (R, bool) {
        let views = &self.native_views;
        views.entering.set(false);
        views.tab.set(backward.map(|backward| Tab {
            backward,
            unspent: true,
        }));
        let result = dispatch();
        views.tab.set(None);
        (result, views.entering.get())
    }

    /// The focus came to the element beside a view: from the page, on its way past that end.
    fn focus_left_view(self: &Rc<Self>, view: &Attached, backward: bool) {
        let views = &self.native_views;
        if views.placing.get() {
            return;
        }
        if views.focused.get().is_none() {
            // Not from a page: the browser's own order, from outside the document.
            self.take_focus();
            return;
        }
        self.tell_focused(view.id);
        views.tab.set(Some(Tab {
            backward,
            unspent: false,
        }));
        let keystroke = Keystroke {
            modifiers: Modifiers {
                shift: backward,
                ..Modifiers::default()
            },
            key: "tab".to_owned(),
            key_char: None,
        };
        self.dispatch_input(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }));
        self.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
        views.tab.set(None);
        let beside = self
            .active_element()
            .is_some_and(|active| active == *view.before || active == *view.after);
        if beside {
            // The view is all the application's order holds, or nothing took the key.
            if views.focused.get() == Some(view.id) {
                self.place_focus(&view.view);
            } else {
                self.take_focus();
            }
        }
    }

    /// The document's focus may have gone into a view on its own: pressed, or by its page's doing.
    pub(crate) fn notice_focus_in_view(self: &Rc<Self>) {
        let views = &self.native_views;
        let Some(view) = self.view_with_focus() else {
            return;
        };
        if views.placing.get() || views.focused.get() == Some(view.id) {
            return;
        }
        let exposed = view.placed.borrow().as_ref().and_then(|at| at.exposed);
        if let Some(position) = exposed.and_then(|at| self.middle(&at)) {
            self.state.borrow_mut().mouse_position = position;
            let modifiers = Modifiers::default();
            self.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }));
            self.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
            }));
        }
        self.tell_focused(view.id);
    }

    fn tell_focused(&self, id: NativeViewId) {
        let views = &self.native_views;
        if views.focused.get() == Some(id) {
            return;
        }
        // Taken for the call, during which the application focuses the view.
        let Some(mut callback) = views.on_focused.borrow_mut().take() else {
            return;
        };
        callback(id);
        *views.on_focused.borrow_mut() = Some(callback);
    }

    /// The middle of `part`, in the window's pixels.
    fn middle(&self, part: &Rect) -> Option<gpui::Point<gpui::Pixels>> {
        let per_pixel =
            self.accessibility.shown()?.scale * f64::from(self.state.borrow().scale_factor);
        let at = |from: f64, length: f64| px(((from + length / 2.) / per_pixel) as f32);
        Some(point(at(part.x, part.width), at(part.y, part.height)))
    }

    /// The page left some scrolling, which its box took.
    fn view_scrolled(self: &Rc<Self>, view: &Attached) {
        let now = view.bounds.scroll_top();
        let travelled = now - view.scrolled.replace(now);
        if travelled == 0 {
            return;
        }
        // Near an end of it, whatever it takes to go on.
        if (now - REST).abs() > REST / 2 {
            view.rest();
        }
        let exposed = view.placed.borrow().as_ref().and_then(|at| at.exposed);
        let Some(position) = exposed.and_then(|at| self.middle(&at)) else {
            return;
        };
        let modifiers = self.state.borrow().modifiers;
        self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-travelled as f32))),
            modifiers,
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }));
    }
}
