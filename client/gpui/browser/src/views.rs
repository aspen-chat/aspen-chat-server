//! The views the app has opened, kept on CEF's UI thread, and the app's commands carried out
//! there.
//!
//! Every CEF call that can call back into this module (a resize asks for the view's size, a click
//! may change the cursor) is made with the state let go first, so no callback finds it borrowed.

use crate::{client, outbox, shell};
use aspen_browser_protocol::{
    Command, Event, Face, Ime, Key, KeyKind, MAX_VIEW_PIXELS, Modifiers, Mouse, MouseButton, Page,
    Size, ViewId,
};
use aspen_embed_shell::ToShell;
use cef::rc::Rc as _;
use cef::sys::cef_event_flags_t;
use cef::{
    Browser, BrowserHost, BrowserSettings, CefString, CompositionUnderline, ContentSettingTypes,
    ContentSettingValues, ImplBrowser, ImplBrowserHost, ImplFrame, ImplRequestContext, ImplTask,
    KeyEvent, KeyEventType, MouseButtonType, MouseEvent, PaintElementType, Range, RequestContext,
    RequestContextSettings, Task, ThreadId, WindowInfo, WrapTask,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::sync::{Arc, Mutex};

/// What a view's handlers on other threads read: the IO thread serves its shell page and passes
/// on what that page sends.
pub struct Shared {
    pub view: ViewId,
    pub page: Page,
    /// What the plugin view's next `hello` says, kept current by the app, and written into its
    /// shell page whenever the page is served.
    pub context: Mutex<Option<serde_json::Value>>,
    /// The person's own faces a plugin view's theme names, kept and written so too.
    pub faces: Mutex<Vec<Face>>,
}

struct View {
    browser: Option<Browser>,
    size: Size,
    visible: bool,
    shared: Arc<Shared>,
    /// The page as CEF last drew it, `width` by `height` device pixels, BGRA.
    picture: Picture,
    /// A `<select>`'s list, drawn by CEF apart from the page, and where it lies over the page in
    /// logical pixels, while one is open.
    popup: Option<Popup>,
    /// The app has not yet taken the last frame sent.
    in_flight: bool,
    /// The page has changed since the last frame sent.
    pending: bool,
}

#[derive(Default)]
struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

#[derive(Default)]
struct Popup {
    rect: cef::Rect,
    picture: Picture,
}

#[derive(Default)]
struct State {
    views: HashMap<ViewId, View>,
    /// Each open browser's view, by the browser's identifier.
    browsers: HashMap<i32, ViewId>,
    /// Every page shares one request context, in memory, so nothing a page keeps reaches disk.
    context: Option<RequestContext>,
    quitting: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Reads the app's commands from `input` on a thread of their own and carries each out on CEF's UI
/// thread, in order. When the app closes its end, every view closes and the helper quits.
pub fn listen(mut input: File) {
    std::thread::Builder::new()
        .name("commands".into())
        .spawn(move || {
            loop {
                match aspen_browser_protocol::read::<Command>(&mut input) {
                    Ok(Some(command)) => on_ui(move || carry_out(command)),
                    Ok(None) => break,
                    Err(error) => {
                        eprintln!("aspen-browser: the app's commands could not be read: {error}");
                        break;
                    }
                }
            }
            quit();
        })
        .expect("the commands' thread starts");
}

/// Closes every view and then quits, from any thread.
pub fn quit() {
    on_ui(|| {
        let (hosts, closed) = STATE.with_borrow_mut(|state| {
            state.quitting = true;
            let hosts = state
                .views
                .drain()
                .filter_map(|(_, view)| view.browser?.host())
                .collect::<Vec<_>>();
            (hosts, state.browsers.is_empty())
        });
        if closed {
            cef::quit_message_loop();
        }
        for host in hosts {
            host.close_browser(1);
        }
    });
}

/// Runs `work` on CEF's UI thread.
fn on_ui(work: impl FnOnce() + Send + 'static) {
    let mut task = OnUi::new(Arc::new(Mutex::new(Some(Box::new(work)))));
    cef::post_task(ThreadId::UI, Some(&mut task));
}

type Work = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

cef::wrap_task! {
    struct OnUi {
        work: Work,
    }

    impl Task {
        fn execute(&self) {
            let work = self.work.lock().ok().and_then(|mut work| work.take());
            if let Some(work) = work {
                work();
            }
        }
    }
}

/// The host of `view`'s browser, if it is open.
fn host(view: ViewId) -> Option<BrowserHost> {
    STATE.with_borrow(|state| state.views.get(&view)?.browser.as_ref()?.host())
}

fn carry_out(command: Command) {
    match command {
        Command::Hello { .. } => eprintln!("aspen-browser: the app said hello twice"),
        Command::Open {
            view,
            page,
            size,
            background,
            context,
            faces,
        } => open(view, page, size, background, context, faces),
        Command::Resize { view, size } => {
            let scaled = STATE.with_borrow_mut(|state| {
                let view = state.views.get_mut(&view)?;
                let scaled = view.size.scale != size.scale;
                view.size = size;
                Some(scaled)
            });
            if let (Some(scaled), Some(host)) = (scaled, host(view)) {
                if scaled {
                    host.notify_screen_info_changed();
                }
                host.was_resized();
            }
        }
        Command::Visible { view, visible } => {
            let changed = STATE.with_borrow_mut(|state| {
                let view = state.views.get_mut(&view)?;
                Some(std::mem::replace(&mut view.visible, visible) != visible)
            });
            if changed == Some(true) {
                if let Some(host) = host(view) {
                    host.was_hidden(i32::from(!visible));
                }
                if visible {
                    send_frame(view);
                }
            }
        }
        Command::Mouse { view, event } => {
            if let Some(host) = host(view) {
                mouse(&host, event);
            }
        }
        Command::Key { view, event } => {
            if let Some(host) = host(view) {
                host.send_key_event(Some(&key(event)));
            }
        }
        Command::Ime { view, event } => {
            if let Some(host) = host(view) {
                ime(&host, event);
            }
        }
        Command::Focus { view, focused } => {
            if let Some(host) = host(view) {
                host.set_focus(i32::from(focused));
            }
        }
        Command::FocusInto { view } => {
            if let Some(host) = host(view) {
                host.set_focus(1);
            }
            run_in_shell(view, &ToShell::Enter);
        }
        Command::Context { view, context } => {
            let Ok(context) = serde_json::from_str::<serde_json::Value>(&context) else {
                eprintln!("aspen-browser: a view's context is not JSON");
                return;
            };
            STATE.with_borrow(|state| {
                if let Some(view) = state.views.get(&view)
                    && let Ok(mut held) = view.shared.context.lock()
                {
                    *held = Some(context.clone());
                }
            });
            run_in_shell(view, &ToShell::Context { context });
        }
        Command::Faces { view, faces } => {
            STATE.with_borrow(|state| {
                if let Some(view) = state.views.get(&view)
                    && let Ok(mut held) = view.shared.faces.lock()
                {
                    held.clone_from(&faces);
                }
            });
            run_in_shell(view, &ToShell::Faces { faces });
        }
        Command::Post { view, message } => match serde_json::from_str(&message) {
            Ok(message) => run_in_shell(view, &ToShell::Post { message }),
            Err(_) => eprintln!("aspen-browser: a message for a view is not JSON"),
        },
        Command::LeaveFullScreen { view } => {
            if let Some(host) = host(view) {
                // The app gives the view its own size back, which resizes the page.
                host.exit_fullscreen(1);
            }
        }
        Command::FrameTaken { view } => {
            let pending = STATE.with_borrow_mut(|state| {
                let view = state.views.get_mut(&view)?;
                view.in_flight = false;
                Some(view.pending)
            });
            if pending == Some(true) {
                send_frame(view);
            }
        }
        Command::Close { view } => {
            let browser = STATE.with_borrow_mut(|state| state.views.remove(&view)?.browser);
            if let Some(host) = browser.and_then(|browser| browser.host()) {
                host.close_browser(1);
            }
        }
    }
}

/// Hands `message` to `view`'s shell page, in the main frame, which only ever holds the shell.
/// What is run there is only ever a [`ToShell`]'s script, so nothing the app passes on can be
/// script.
fn run_in_shell(view: ViewId, message: &ToShell) {
    let frame = STATE.with_borrow(|state| state.views.get(&view)?.browser.as_ref()?.main_frame());
    if let Some(frame) = frame {
        frame.execute_java_script(
            Some(&CefString::from(message.script().as_str())),
            Some(&CefString::from(shell::url(view).as_str())),
            0,
        );
    }
}

fn open(
    view: ViewId,
    page: Page,
    size: Size,
    background: u32,
    context: Option<String>,
    faces: Vec<Face>,
) {
    let refused = STATE.with_borrow(|state| state.quitting || state.views.contains_key(&view));
    if refused {
        eprintln!("aspen-browser: view {view} cannot be opened");
        return;
    }
    let context = match context.map(|context| serde_json::from_str(&context)) {
        None => None,
        Some(Ok(context)) => Some(context),
        Some(Err(_)) => {
            eprintln!("aspen-browser: view {view}'s context is not JSON");
            None
        }
    };
    let shared = Arc::new(Shared {
        view,
        page,
        context: Mutex::new(context),
        faces: Mutex::new(faces),
    });
    let mut context = STATE.with_borrow_mut(|state| {
        state.views.insert(
            view,
            View {
                browser: None,
                size,
                visible: false,
                shared: shared.clone(),
                picture: Picture::default(),
                popup: None,
                in_flight: false,
                pending: false,
            },
        );
        state
            .context
            .get_or_insert_with(|| {
                let context = cef::request_context_create_context(
                    Some(&RequestContextSettings::default()),
                    None,
                )
                .expect("CEF makes a request context");
                // Chromium counts the shell, whose answers come from no address, as on the public
                // internet, and so refuses to load a page from a private or loopback address into
                // its frame: a plugin's view on a deployment at home or in development. The shell
                // may reach them; a page in its frame may not unless the frame delegates it (`allow`),
                // which neither frame does, so a page from the internet still cannot.
                let shell = CefString::from(aspen_embed_shell::SHELL_ORIGIN);
                for kind in [
                    ContentSettingTypes::LOCAL_NETWORK,
                    ContentSettingTypes::LOOPBACK_NETWORK,
                ] {
                    context.set_content_setting(
                        Some(&shell),
                        Some(&shell),
                        kind,
                        ContentSettingValues::ALLOW,
                    );
                }
                context
            })
            .clone()
    });
    let window = WindowInfo::default().set_as_windowless(Default::default());
    let settings = BrowserSettings {
        windowless_frame_rate: 60,
        background_color: background,
        ..Default::default()
    };
    let mut client = client::build(shared);
    let browser = cef::browser_host_create_browser_sync(
        Some(&window),
        Some(&mut client),
        Some(&CefString::from(shell::url(view).as_str())),
        Some(&settings),
        None,
        Some(&mut context),
    );
    let Some(browser) = browser else {
        eprintln!("aspen-browser: CEF did not make view {view}'s browser");
        STATE.with_borrow_mut(|state| state.views.remove(&view));
        outbox::send(Event::Crashed { view });
        return;
    };
    let identifier = browser.identifier();
    let host = browser.host();
    STATE.with_borrow_mut(|state| {
        state.browsers.insert(identifier, view);
        if let Some(open) = state.views.get_mut(&view) {
            open.browser = Some(browser);
        }
    });
    if let Some(host) = host {
        host.notify_screen_info_changed();
        host.was_resized();
        host.was_hidden(1);
    }
}

/// The browser numbered `identifier` closed.
pub fn closed(browser: Option<&mut Browser>) {
    let Some(identifier) = browser.map(|browser| browser.identifier()) else {
        return;
    };
    let quit = STATE.with_borrow_mut(|state| {
        state.browsers.remove(&identifier);
        state.quitting && state.browsers.is_empty()
    });
    if quit {
        cef::quit_message_loop();
    }
}

/// The size `view`'s page is laid out at, in logical pixels, and the scale it is drawn at, kept
/// within what a frame can carry.
pub fn layout(view: ViewId) -> Option<(i32, i32, f32)> {
    STATE.with_borrow(|state| state.views.get(&view).map(|view| drawn(view.size)))
}

/// `size` as it is drawn: at least a pixel each way, at most 4096 logical pixels each way, and at
/// a scale no larger than keeps the picture within [`MAX_VIEW_PIXELS`].
fn drawn(size: Size) -> (i32, i32, f32) {
    let width = size.width.clamp(1, 4096);
    let height = size.height.clamp(1, 4096);
    let mut scale = if size.scale.is_finite() && size.scale > 0. {
        size.scale.min(8.)
    } else {
        1.
    };
    let device = |scale: f32| {
        (width as f32 * scale).ceil() as usize * (height as f32 * scale).ceil() as usize
    };
    while device(scale) > MAX_VIEW_PIXELS {
        scale *= 0.99;
    }
    (width as i32, height as i32, scale)
}

/// CEF drew `kind` of `view`: the page, or an open `<select>`'s list.
pub fn painted(view: ViewId, kind: PaintElementType, pixels: &[u8], width: u32, height: u32) {
    STATE.with_borrow_mut(|state| {
        let Some(view) = state.views.get_mut(&view) else {
            return;
        };
        let picture = if kind == PaintElementType::POPUP {
            &mut view.popup.get_or_insert_with(Popup::default).picture
        } else {
            &mut view.picture
        };
        picture.width = width;
        picture.height = height;
        picture.pixels.clear();
        picture.pixels.extend_from_slice(pixels);
        view.pending = true;
    });
    send_frame(view);
}

/// An open `<select>`'s list moved to `rect`, in logical pixels within the view.
pub fn popup_moved(view: ViewId, rect: cef::Rect) {
    STATE.with_borrow_mut(|state| {
        if let Some(view) = state.views.get_mut(&view) {
            view.popup.get_or_insert_with(Popup::default).rect = rect;
        }
    });
}

/// An open `<select>`'s list closed; the page beneath is drawn again without it.
pub fn popup_closed(view: ViewId) {
    STATE.with_borrow_mut(|state| {
        if let Some(view) = state.views.get_mut(&view) {
            view.popup = None;
            view.pending = true;
        }
    });
    send_frame(view);
}

/// Sends `view`'s picture, with any open list drawn over it, if the view is on screen, has changed
/// since the last frame sent, and the app has taken that frame.
fn send_frame(view: ViewId) {
    let frame = STATE.with_borrow_mut(|state| {
        let open = state.views.get_mut(&view)?;
        if !open.visible || open.in_flight || !open.pending || open.picture.pixels.is_empty() {
            return None;
        }
        open.in_flight = true;
        open.pending = false;
        let mut pixels = open.picture.pixels.clone();
        if let Some(popup) = &open.popup {
            let scale = drawn(open.size).2;
            compose(&mut pixels, &open.picture, popup, scale);
        }
        Some(Event::Frame {
            view,
            width: open.picture.width,
            height: open.picture.height,
            pixels,
        })
    });
    if let Some(frame) = frame {
        outbox::send(frame);
    }
}

/// Draws `popup` over `pixels`, a copy of `page`, where it lies at `scale`, cut off at the page's
/// edges.
fn compose(pixels: &mut [u8], page: &Picture, popup: &Popup, scale: f32) {
    let left = (popup.rect.x as f32 * scale).round() as i64;
    let top = (popup.rect.y as f32 * scale).round() as i64;
    for row in 0..i64::from(popup.picture.height) {
        let y = top + row;
        if y < 0 || y >= i64::from(page.height) {
            continue;
        }
        let from = left.max(0);
        let to = (left + i64::from(popup.picture.width)).min(i64::from(page.width));
        if from >= to {
            continue;
        }
        let source = ((row * i64::from(popup.picture.width) + (from - left)) * 4) as usize;
        let target = ((y * i64::from(page.width) + from) * 4) as usize;
        let length = ((to - from) * 4) as usize;
        if let (Some(source), Some(target)) = (
            popup.picture.pixels.get(source..source + length),
            pixels.get_mut(target..target + length),
        ) {
            target.copy_from_slice(source);
        }
    }
}

fn flags(modifiers: Modifiers) -> u32 {
    let flag = |held: bool, flag: cef_event_flags_t| if held { flag.0 } else { 0 };
    flag(modifiers.shift, cef_event_flags_t::EVENTFLAG_SHIFT_DOWN)
        | flag(modifiers.control, cef_event_flags_t::EVENTFLAG_CONTROL_DOWN)
        | flag(modifiers.alt, cef_event_flags_t::EVENTFLAG_ALT_DOWN)
        | flag(
            modifiers.platform,
            cef_event_flags_t::EVENTFLAG_COMMAND_DOWN,
        )
        | flag(
            modifiers.left_button,
            cef_event_flags_t::EVENTFLAG_LEFT_MOUSE_BUTTON,
        )
        | flag(
            modifiers.middle_button,
            cef_event_flags_t::EVENTFLAG_MIDDLE_MOUSE_BUTTON,
        )
        | flag(
            modifiers.right_button,
            cef_event_flags_t::EVENTFLAG_RIGHT_MOUSE_BUTTON,
        )
}

fn at(x: f32, y: f32, modifiers: Modifiers) -> MouseEvent {
    MouseEvent {
        x: x.round() as i32,
        y: y.round() as i32,
        modifiers: flags(modifiers),
    }
}

fn button(button: MouseButton) -> MouseButtonType {
    match button {
        MouseButton::Left => MouseButtonType::LEFT,
        MouseButton::Middle => MouseButtonType::MIDDLE,
        MouseButton::Right => MouseButtonType::RIGHT,
    }
}

fn mouse(host: &BrowserHost, event: Mouse) {
    match event {
        Mouse::Move { x, y, modifiers } => {
            host.send_mouse_move_event(Some(&at(x, y, modifiers)), 0);
        }
        Mouse::Leave { x, y, modifiers } => {
            host.send_mouse_move_event(Some(&at(x, y, modifiers)), 1);
        }
        Mouse::Press {
            x,
            y,
            button: pressed,
            clicks,
            modifiers,
        } => host.send_mouse_click_event(
            Some(&at(x, y, modifiers)),
            button(pressed),
            0,
            i32::try_from(clicks).unwrap_or(1),
        ),
        Mouse::Release {
            x,
            y,
            button: released,
            clicks,
            modifiers,
        } => host.send_mouse_click_event(
            Some(&at(x, y, modifiers)),
            button(released),
            1,
            i32::try_from(clicks).unwrap_or(1),
        ),
        Mouse::Wheel {
            x,
            y,
            delta_x,
            delta_y,
            modifiers,
        } => {
            // CEF counts a wheel's turn up and to the left as positive, as Windows does.
            host.send_mouse_wheel_event(
                Some(&at(x, y, modifiers)),
                (-delta_x).round() as i32,
                (-delta_y).round() as i32,
            );
        }
    }
}

fn key(event: Key) -> KeyEvent {
    KeyEvent {
        type_: match event.kind {
            KeyKind::Down => KeyEventType::RAWKEYDOWN,
            KeyKind::Up => KeyEventType::KEYUP,
            KeyKind::Char => KeyEventType::CHAR,
        },
        modifiers: flags(event.modifiers),
        windows_key_code: event.windows_key_code,
        native_key_code: event.native_key_code,
        character: event.character,
        unmodified_character: event.unmodified_character,
        ..Default::default()
    }
}

fn range(span: aspen_browser_protocol::Span) -> Range {
    Range {
        from: span.start,
        to: span.end,
    }
}

fn ime(host: &BrowserHost, event: Ime) {
    match event {
        Ime::Compose {
            text,
            replacing,
            selected,
        } => {
            let length = text.encode_utf16().count() as u32;
            let underline = CompositionUnderline {
                range: Range {
                    from: 0,
                    to: length,
                },
                ..Default::default()
            };
            host.ime_set_composition(
                Some(&CefString::from(text.as_str())),
                Some(&[underline]),
                replacing.map(range).as_ref(),
                Some(&range(selected)),
            );
        }
        Ime::Commit { text, replacing } => host.ime_commit_text(
            Some(&CefString::from(text.as_str())),
            replacing.map(range).as_ref(),
            0,
        ),
        Ime::Finish => host.ime_finish_composing_text(0),
        Ime::Cancel => host.ime_cancel_composition(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_is_drawn_within_a_frame() {
        let sizes = [
            (640, 360, 1.),
            (640, 360, 2.),
            (4096, 4096, 1.),
            (4096, 4096, 2.),
            (9000, 20, 3.),
            (0, 0, 1.),
            (10, 10, f32::NAN),
            (10, 10, -1.),
        ];
        for (width, height, scale) in sizes {
            let (width, height, scale) = drawn(Size {
                width,
                height,
                scale,
            });
            assert!((1..=4096).contains(&width) && (1..=4096).contains(&height));
            assert!(scale > 0.);
            let device =
                (width as f32 * scale).ceil() as usize * (height as f32 * scale).ceil() as usize;
            assert!(device <= MAX_VIEW_PIXELS, "{width}x{height} at {scale}");
        }
        assert_eq!(
            drawn(Size {
                width: 640,
                height: 360,
                scale: 2.,
            }),
            (640, 360, 2.)
        );
    }

    #[test]
    fn a_list_is_drawn_over_the_page_and_cut_at_its_edges() {
        let page = Picture {
            width: 4,
            height: 3,
            pixels: vec![0; 4 * 3 * 4],
        };
        let popup = Popup {
            rect: cef::Rect {
                x: 1,
                y: 1,
                width: 4,
                height: 4,
            },
            picture: Picture {
                width: 4,
                height: 4,
                pixels: vec![9; 4 * 4 * 4],
            },
        };
        let mut pixels = page.pixels.clone();
        compose(&mut pixels, &page, &popup, 1.);
        let covered: Vec<bool> = pixels.chunks(4).map(|pixel| pixel[0] == 9).collect();
        assert_eq!(
            covered,
            [
                false, false, false, false, //
                false, true, true, true, //
                false, true, true, true,
            ]
        );
    }
}
