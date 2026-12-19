//! A page shown in the app by the desktop's browser helper: the frames it draws, painted as an
//! image, and the pointer, keys, input method, and focus passed back to it.

use super::helper::{Heard, Link};
use super::{EmbedEvent, NoticeAction, Port, full_screen, keys, notice, unavailable};
use aspen_browser_protocol::{
    Command, Cursor, Event, Face, Ime, Modifiers, Mouse, MouseButton as PageButton, Page, Size,
    Span, ViewId,
};
use aspen_client_core::i18n::tr;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

/// How long a frame may go unpainted before the view counts as out of sight: the app paints
/// what is on screen whenever something changes, and a frame is such a change.
const UNSEEN_AFTER: Duration = Duration::from_millis(500);

/// The pixels a wheel's notch scrolls a page, as Chromium scrolls on Linux.
const WHEEL_LINE: Pixels = px(40.);

enum State {
    /// The view opens in the helper once it is laid out, when its size is known.
    Opening,
    Showing(ViewId),
    /// The helper is missing or would not start.
    Unavailable,
    /// The helper or the page's renderer ended under the view.
    Crashed,
    /// A plugin's view went to another page; see `EmbedEvent::Left`.
    Left,
}

/// A page the app shows inside itself: a provider's player in a video card, a plugin's view of a
/// channel, or a mail. It is drawn by the browser helper, which starts when the first view opens.
pub struct BrowserView {
    page: Page,
    /// The address the system's browser opens when the page cannot be shown here.
    outside: Option<String>,
    /// What a plugin's view says on leaving, from the plugin channel, which names the plugin.
    left: Option<SharedString>,
    context: Option<serde_json::Value>,
    faces: Vec<Face>,
    link: Link,
    state: State,
    focus: FocusHandle,
    focused: bool,
    picture: Option<Arc<RenderImage>>,
    /// Pictures replaced since the last paint, whose textures the next paint gives back.
    superseded: Vec<Arc<RenderImage>>,
    /// A frame has arrived that has not been painted, so the helper waits to send the next.
    unpainted: bool,
    unseen_check: Option<Task<()>>,
    visible: bool,
    size: Option<Size>,
    bounds: Bounds<Pixels>,
    window: Option<AnyWindowHandle>,
    cursor: CursorStyle,
    typing: Entity<Typing>,
    pressed: Option<PageButton>,
    hovered: bool,
    /// The page shows part of itself full screen, so the view is drawn over the whole window
    /// (`full_screen`) rather than in its place.
    full: bool,
}

impl EventEmitter<EmbedEvent> for BrowserView {}

impl BrowserView {
    pub fn new(
        page: Page,
        outside: Option<String>,
        left: Option<SharedString>,
        context: Option<serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> BrowserView {
        let link = Link::get(cx);
        let typing = cx.new(|_| Typing {
            link: link.clone(),
            view: None,
            composition: None,
            composing: None,
        });
        BrowserView {
            page,
            outside,
            left,
            context,
            faces: Vec::new(),
            link,
            state: State::Opening,
            focus: cx.focus_handle().tab_stop(true),
            focused: false,
            picture: None,
            superseded: Vec::new(),
            unpainted: false,
            unseen_check: None,
            visible: false,
            size: None,
            bounds: Bounds::default(),
            window: None,
            cursor: CursorStyle::Arrow,
            typing,
            pressed: None,
            hovered: false,
            full: false,
        }
    }

    /// For a plugin's view: posts `message` to the page over its port, while it has one.
    pub fn post(&self, message: &serde_json::Value) {
        if let State::Showing(view) = self.state {
            self.link.send(Command::Post {
                view,
                message: message.to_string(),
            });
        }
    }

    /// For a plugin's view: posts `message` over `port`, if that is still the page's port. A
    /// page shown in the helper has one port, so a page opened again (after it left, or the
    /// helper ended) is a view of its own, with a port of its own.
    pub fn reply(&self, port: Port, message: &serde_json::Value) {
        if self.view().map(Port) == Some(port) {
            self.post(message);
        }
    }

    /// For a plugin's view: what its next `hello` says.
    pub fn set_context(&mut self, context: serde_json::Value) {
        if let State::Showing(view) = self.state {
            self.link.send(Command::Context {
                view,
                context: context.to_string(),
            });
        }
        self.context = Some(context);
    }

    /// For a plugin's view: the person's own faces drawn now, which the theme of its next `hello`
    /// and of each theme posted after names.
    pub fn set_faces(&mut self, faces: Vec<Face>) {
        self.faces.clone_from(&faces);
        self.send(|view| Command::Faces { view, faces });
    }

    fn view(&self) -> Option<ViewId> {
        match self.state {
            State::Showing(view) => Some(view),
            State::Opening | State::Unavailable | State::Crashed | State::Left => None,
        }
    }

    fn send(&self, command: impl FnOnce(ViewId) -> Command) {
        if let Some(view) = self.view() {
            self.link.send(command(view));
        }
    }

    /// Closes the page in the helper and opens it again.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
        self.state = State::Opening;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.set_full(false, cx);
        if let Some(view) = self.view() {
            self.link.close(view);
        }
        if let Some(picture) = self.picture.take() {
            self.superseded.push(picture);
        }
        self.unpainted = false;
        self.visible = false;
        self.size = None;
        self.typing.update(cx, |typing, _| {
            typing.view = None;
            typing.composition = None;
            typing.composing = None;
        });
        self.unseen_check = None;
    }

    /// The helper this view was open in has ended; `heard` is whether it ever spoke, since a
    /// helper that never did would not start.
    pub(super) fn helper_ended(&mut self, heard: bool, cx: &mut Context<Self>) {
        self.close(cx);
        self.state = if heard {
            State::Crashed
        } else {
            State::Unavailable
        };
        cx.notify();
    }

    pub(super) fn heard(&mut self, view: ViewId, heard: Heard, cx: &mut Context<Self>) {
        if self.view() != Some(view) {
            return;
        }
        match heard {
            Heard::Frame(picture) => {
                if let Some(old) = self.picture.replace(picture) {
                    self.superseded.push(old);
                }
                self.unpainted = true;
                self.watch_unseen(cx);
                cx.notify();
            }
            Heard::Event(event) => self.event(event, cx),
        }
    }

    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Cursor { cursor, .. } => {
                self.cursor = cursor_style(cursor);
                cx.notify();
            }
            Event::Loading { .. } | Event::Frame { .. } => {}
            Event::LoadFailed { code, text, .. } => {
                log::warn!("a view's shell did not load: {text} ({code})");
                self.close(cx);
                self.state = State::Crashed;
                cx.notify();
            }
            Event::Crashed { .. } => {
                self.close(cx);
                self.state = State::Crashed;
                cx.notify();
            }
            Event::Bridge { view, message } => match serde_json::from_str(&message) {
                Ok(message) => cx.emit(EmbedEvent::Message {
                    port: Port(view),
                    message,
                }),
                Err(error) => log::warn!("a view's message is not JSON: {error}"),
            },
            Event::Left { .. } => {
                self.close(cx);
                self.state = State::Left;
                cx.emit(EmbedEvent::Left);
                cx.notify();
            }
            Event::OpenUrl { url, .. } => {
                if super::opens_outside(&url) {
                    cx.open_url(&url);
                }
            }
            Event::FocusOut { forward, .. } => {
                let Some(window) = self.window else {
                    return;
                };
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        if forward {
                            window.focus_next(cx);
                        } else {
                            window.focus_prev(cx);
                        }
                    });
                });
            }
            Event::FullScreen { full, .. } => {
                if !full || self.page.frame().may_go_full_screen() {
                    self.set_full(full, cx);
                }
            }
            Event::Composition { bounds, .. } => {
                let bounds = Bounds::new(
                    point(px(bounds.x), px(bounds.y)),
                    size(px(bounds.width), px(bounds.height)),
                );
                self.typing
                    .update(cx, |typing, _| typing.composition = Some(bounds));
            }
        }
    }

    /// Draws the view over the whole window, or back in its place.
    fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        let Some(window) = self.window else {
            return;
        };
        if self.full == full {
            return;
        }
        self.full = full;
        cx.notify();
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                if full {
                    full_screen::show(&view, window, cx);
                } else {
                    full_screen::hide(&view, window, cx);
                }
            });
        });
    }

    /// The person left full screen: the view goes back to its place at once, whether or not the
    /// page answers.
    pub(super) fn leave_full_screen(&mut self, cx: &mut Context<Self>) {
        self.send(|view| Command::LeaveFullScreen { view });
        self.set_full(false, cx);
    }

    pub(super) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// After a frame arrives, counts the view out of sight if the frame goes unpainted, and
    /// tells the page it is hidden, as a page in a background tab is.
    fn watch_unseen(&mut self, cx: &mut Context<Self>) {
        if self.unseen_check.is_some() {
            return;
        }
        self.unseen_check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNSEEN_AFTER).await;
            let _ = this.update(cx, |this, _| {
                this.unseen_check = None;
                if this.unpainted && this.visible {
                    this.visible = false;
                    this.send(|view| Command::Visible {
                        view,
                        visible: false,
                    });
                }
            });
        }));
    }

    fn prepaint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Hitbox {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.bounds = bounds;
        self.window = Some(window.window_handle());
        let size = Size {
            width: f32::from(bounds.size.width).ceil().max(1.) as u32,
            height: f32::from(bounds.size.height).ceil().max(1.) as u32,
            scale: window.scale_factor(),
        };
        match self.state {
            State::Opening => {
                let page = self.page.clone();
                let context = self.context.as_ref().map(ToString::to_string);
                let faces = self.faces.clone();
                let background = background(cx.theme().background);
                let opened = self.link.open(
                    cx.entity().downgrade(),
                    |view| Command::Open {
                        view,
                        page,
                        size,
                        background,
                        context,
                        faces,
                    },
                    cx,
                );
                self.state = match opened {
                    Some(view) => State::Showing(view),
                    None => State::Unavailable,
                };
                self.typing.update(cx, |typing, _| typing.view = opened);
                self.size = Some(size);
                if opened.is_none() {
                    cx.notify();
                }
            }
            State::Showing(view) if self.size != Some(size) => {
                self.size = Some(size);
                self.link.send(Command::Resize { view, size });
            }
            State::Showing(_) | State::Unavailable | State::Crashed | State::Left => {}
        }
        hitbox
    }

    fn paint(
        &mut self,
        bounds: Bounds<Pixels>,
        hitbox: &Hitbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for picture in self.superseded.drain(..) {
            let _ = window.drop_image(picture);
        }
        if let Some(picture) = &self.picture {
            let drawn = picture.size(0);
            let scale = window.scale_factor();
            let image = Bounds::new(
                bounds.origin,
                size(
                    px(drawn.width.0 as f32 / scale),
                    px(drawn.height.0 as f32 / scale),
                ),
            );
            let _ =
                window.paint_image(bounds, image, Corners::default(), picture.clone(), 0, false);
        }
        let Some(view) = self.view() else {
            return;
        };
        let seen = window.content_mask().bounds.intersects(&bounds);
        if seen != self.visible {
            self.visible = seen;
            self.link.send(Command::Visible {
                view,
                visible: seen,
            });
        }
        if seen && self.unpainted {
            self.unpainted = false;
            self.link.send(Command::FrameTaken { view });
        }
        let focused = self.focus.is_focused(window);
        if focused != self.focused {
            self.focused = focused;
            self.link.send(if focused {
                Command::FocusInto { view }
            } else {
                Command::Focus {
                    view,
                    focused: false,
                }
            });
        }
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, self.typing.clone()),
            cx,
        );
        window.set_cursor_style(self.cursor, hitbox);
        self.listen(hitbox, window, cx);
    }

    fn listen(&self, hitbox: &Hitbox, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let moved = hitbox.clone();
        window.on_mouse_event({
            let entity = entity.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let hovered = moved.is_hovered(window);
                let _ = entity.update(cx, |this, _| this.pointer_moved(event, hovered));
            }
        });
        let pressed = hitbox.clone();
        window.on_mouse_event({
            let entity = entity.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                // Where a menu is open over the page, a right press that goes past it to open
                // another is not the page's.
                if phase != DispatchPhase::Bubble
                    || !pressed.is_hovered(window)
                    || !pressed.is_hovered_at(event.position, window)
                {
                    return;
                }
                let _ = entity.update(cx, |this, cx| this.pointer_down(event, window, cx));
                cx.stop_propagation();
            }
        });
        window.on_mouse_event({
            let entity = entity.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let _ = entity.update(cx, |this, _| this.pointer_up(event));
            }
        });
        // A player passes the wheel on, so that a list holding a video card scrolls over it; a
        // plugin's view fills its channel and takes the wheel, as its frame does in the web
        // client.
        if matches!(self.page, Page::PluginView { .. }) {
            let wheeled = hitbox.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !wheeled.is_hovered(window) {
                    return;
                }
                let _ = entity.update(cx, |this, _| this.wheel(event));
                cx.stop_propagation();
            });
        }
    }

    /// Where `position` falls in the page, in its logical pixels.
    fn at(&self, position: Point<Pixels>) -> (f32, f32) {
        let at = position - self.bounds.origin;
        (f32::from(at.x), f32::from(at.y))
    }

    fn modifiers(&self, modifiers: &gpui_kit::Modifiers) -> Modifiers {
        let mut held = keys::modifiers(modifiers);
        match self.pressed {
            Some(PageButton::Left) => held.left_button = true,
            Some(PageButton::Middle) => held.middle_button = true,
            Some(PageButton::Right) => held.right_button = true,
            None => {}
        }
        held
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, hovered: bool) {
        let (x, y) = self.at(event.position);
        let modifiers = self.modifiers(&event.modifiers);
        if hovered || self.pressed.is_some() {
            self.hovered = hovered;
            self.send(|view| Command::Mouse {
                view,
                event: Mouse::Move { x, y, modifiers },
            });
        } else if self.hovered {
            self.hovered = false;
            self.send(|view| Command::Mouse {
                view,
                event: Mouse::Leave { x, y, modifiers },
            });
        }
    }

    fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(button) = page_button(event.button) else {
            return;
        };
        window.focus(&self.focus, cx);
        let (x, y) = self.at(event.position);
        self.pressed = Some(button);
        let modifiers = self.modifiers(&event.modifiers);
        let clicks = u32::try_from(event.click_count).unwrap_or(1);
        self.send(|view| Command::Mouse {
            view,
            event: Mouse::Press {
                x,
                y,
                button,
                clicks,
                modifiers,
            },
        });
    }

    fn pointer_up(&mut self, event: &MouseUpEvent) {
        let Some(button) = page_button(event.button) else {
            return;
        };
        if self.pressed != Some(button) {
            return;
        }
        let (x, y) = self.at(event.position);
        let modifiers = self.modifiers(&event.modifiers);
        self.pressed = None;
        let clicks = u32::try_from(event.click_count).unwrap_or(1);
        self.send(|view| Command::Mouse {
            view,
            event: Mouse::Release {
                x,
                y,
                button,
                clicks,
                modifiers,
            },
        });
    }

    fn wheel(&mut self, event: &ScrollEvent) {
        let (x, y) = self.at(event.position);
        let delta = event.delta.pixel_delta(WHEEL_LINE);
        let modifiers = self.modifiers(&event.modifiers);
        // GPUI counts a turn that shows what lies above as positive; a page counts scrolling
        // down as positive.
        self.send(|view| Command::Mouse {
            view,
            event: Mouse::Wheel {
                x,
                y,
                delta_x: -f32::from(delta.x),
                delta_y: -f32::from(delta.y),
                modifiers,
            },
        });
    }

    /// Passes a key going down to the page if this view has the focus; returns whether it did.
    /// While an input method composes, its keys are its own.
    pub(super) fn key_down(&self, keystroke: &Keystroke, window: &Window, cx: &App) -> bool {
        let Some(view) = self.view() else {
            return false;
        };
        if !self.focus.is_focused(window) || self.typing.read(cx).composing.is_some() {
            return false;
        }
        for event in keys::pressed(keystroke) {
            self.link.send(Command::Key { view, event });
        }
        true
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let key = keys::released(&event.keystroke);
        self.send(|view| Command::Key { view, event: key });
    }

    /// The page as the helper draws it, filling what it is put in, with the pointer, keys, and focus
    /// that reach it.
    pub(super) fn surface(&self, cx: &mut Context<Self>) -> AnyElement {
        let prepainted = cx.entity();
        let painted = cx.entity();
        div()
            .id("browser-view")
            .test_support()
            .size_full()
            .track_focus(&self.focus)
            .role(Role::Iframe)
            .aria_label(SharedString::from(self.page.title().to_owned()))
            .on_key_up(cx.listener(Self::key_up))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        prepainted.update(cx, |this, cx| this.prepaint(bounds, window, cx))
                    },
                    move |bounds, hitbox, window, cx| {
                        painted.update(cx, |this, cx| this.paint(bounds, &hitbox, window, cx))
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}

impl Drop for BrowserView {
    fn drop(&mut self) {
        if let Some(view) = self.view() {
            self.link.close(view);
        }
    }
}

impl Render for BrowserView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.state {
            // Drawn over the window instead; its place is kept.
            State::Opening | State::Showing(_) if self.full => div().size_full().into_any_element(),
            State::Opening | State::Showing(_) => self.surface(cx),
            State::Unavailable => unavailable(self.outside.clone(), cx),
            State::Crashed | State::Left => {
                let (text, again) = match (&self.state, &self.left) {
                    (State::Left, Some(left)) => (left.to_string(), tr::plugins::reload_view()),
                    _ => (tr::embed::crashed(), tr::embed::reload()),
                };
                let entity = cx.entity().downgrade();
                notice(
                    text,
                    Some(NoticeAction::new(again, move |_, cx| {
                        let _ = entity.update(cx, |this, cx| this.reload(cx));
                    })),
                    cx,
                )
            }
        }
    }
}

/// The text typed into the page, an input method's among it. It is an entity of its own because the
/// window holds what it types into from one frame to the next, which would keep a view dropped
/// while full screen, and so drawn again, from ever going.
struct Typing {
    link: Link,
    /// The view in the helper, while it shows.
    view: Option<ViewId>,
    /// Where the page's composition is, relative to the view.
    composition: Option<Bounds<Pixels>>,
    /// How long the text being composed is, in UTF-16 code units, while there is one.
    composing: Option<usize>,
}

impl EntityInputHandler for Typing {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing.unwrap_or(0);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.map(|length| 0..length)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if self.composing.take().is_some()
            && let Some(view) = self.view
        {
            self.link.send(Command::Ime {
                view,
                event: Ime::Finish,
            });
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let Some(view) = self.view else {
            return;
        };
        if self.composing.take().is_some() {
            self.link.send(Command::Ime {
                view,
                event: Ime::Commit {
                    text: text.to_owned(),
                    replacing: None,
                },
            });
        } else {
            for event in keys::typed_text(text) {
                self.link.send(Command::Key { view, event });
            }
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let Some(view) = self.view else {
            return;
        };
        let length = text.encode_utf16().count();
        if length == 0 {
            if self.composing.take().is_some() {
                self.link.send(Command::Ime {
                    view,
                    event: Ime::Cancel,
                });
            }
            return;
        }
        self.composing = Some(length);
        let selected = selected.unwrap_or(length..length);
        self.link.send(Command::Ime {
            view,
            event: Ime::Compose {
                text: text.to_owned(),
                replacing: None,
                selected: Span {
                    start: selected.start as u32,
                    end: selected.end as u32,
                },
            },
        });
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let composition = self.composition?;
        Some(Bounds::new(
            element.origin + composition.origin,
            composition.size,
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

fn page_button(button: MouseButton) -> Option<PageButton> {
    match button {
        MouseButton::Left => Some(PageButton::Left),
        MouseButton::Middle => Some(PageButton::Middle),
        MouseButton::Right => Some(PageButton::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// `colour` as CEF takes a background, `0xAARRGGBB`.
fn background(colour: Hsla) -> u32 {
    let colour = Rgba::from(colour);
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    channel(colour.a) << 24 | channel(colour.r) << 16 | channel(colour.g) << 8 | channel(colour.b)
}

/// The pointer GPUI shows for the page's `cursor`. GPUI has no pointer for waiting, help, a
/// cell, moving, or zooming, and cannot hide it over one element, so those show the arrow.
fn cursor_style(cursor: Cursor) -> CursorStyle {
    match cursor {
        Cursor::Default
        | Cursor::Wait
        | Cursor::Progress
        | Cursor::Help
        | Cursor::Cell
        | Cursor::Move
        | Cursor::ZoomIn
        | Cursor::ZoomOut
        | Cursor::None => CursorStyle::Arrow,
        Cursor::Pointer => CursorStyle::PointingHand,
        Cursor::Text => CursorStyle::IBeam,
        Cursor::VerticalText => CursorStyle::IBeamCursorForVerticalLayout,
        Cursor::Crosshair => CursorStyle::Crosshair,
        Cursor::Grab => CursorStyle::OpenHand,
        Cursor::Grabbing => CursorStyle::ClosedHand,
        Cursor::NotAllowed | Cursor::NoDrop => CursorStyle::OperationNotAllowed,
        Cursor::ContextMenu => CursorStyle::ContextualMenu,
        Cursor::Copy => CursorStyle::DragCopy,
        Cursor::Alias => CursorStyle::DragLink,
        Cursor::ResizeColumn => CursorStyle::ResizeColumn,
        Cursor::ResizeRow => CursorStyle::ResizeRow,
        Cursor::ResizeEast => CursorStyle::ResizeRight,
        Cursor::ResizeWest => CursorStyle::ResizeLeft,
        Cursor::ResizeNorth => CursorStyle::ResizeUp,
        Cursor::ResizeSouth => CursorStyle::ResizeDown,
        Cursor::ResizeEastWest => CursorStyle::ResizeLeftRight,
        Cursor::ResizeNorthSouth => CursorStyle::ResizeUpDown,
        Cursor::ResizeNorthEastSouthWest => CursorStyle::ResizeUpRightDownLeft,
        Cursor::ResizeNorthWestSouthEast => CursorStyle::ResizeUpLeftDownRight,
    }
}

#[cfg(test)]
mod tests {
    use super::background;
    use gpui_kit::{Hsla, rgb};

    #[test]
    fn a_background_is_written_alpha_first() {
        assert_eq!(background(Hsla::from(rgb(0x102030))), 0xff10_2030);
        assert_eq!(background(Hsla::transparent_black()), 0);
    }
}
