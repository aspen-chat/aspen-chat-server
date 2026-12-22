//! The desktop's browser: the helper process `aspen-browser` (`client/gpui/browser`), which draws
//! each view off screen with CEF and sends its frames back. The app starts the helper when a view
//! first opens, from beside its own executable (on macOS, from inside its bundle; or from
//! `ASPEN_BROWSER`, for development), and lets it go a while after the last view closes by closing
//! its input, which ends it.
//!
//! Each helper is spoken to by two threads: one writes the app's commands to its input, the
//! other reads its events, making each frame an image GPUI can draw, and hands them to a task
//! on the app's thread, which passes each to its view.

use super::{BrowserView, full_screen};
use aspen_browser_protocol::{Command, Event, VERSION, ViewId};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, BufWriter};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// How long the helper is kept once its last view has closed, so that scrolling past one video
/// to the next does not start Chromium again.
const IDLE: Duration = Duration::from_secs(60);

/// How often a helper with no views checks whether it has been idle for [`IDLE`].
const IDLE_CHECK: Duration = Duration::from_secs(5);

/// The environment variable naming the helper to run in place of the one beside the app.
const HELPER_VARIABLE: &str = "ASPEN_BROWSER";

/// The app's one helper, shared by every view; a view holds it to close itself when dropped.
#[derive(Clone)]
pub struct Link(Rc<RefCell<Shared>>);

struct Shared {
    helper: Helper,
    /// The views open in the running helper, by the id the app gave each.
    views: HashMap<ViewId, WeakEntity<BrowserView>>,
    next_view: ViewId,
    /// When the last view closed, while none is open, on the executor's clock.
    idle_since: Option<Instant>,
    executor: BackgroundExecutor,
    /// Counts the helpers started, so what a helper that has ended says is not taken for its
    /// successor's.
    generation: u64,
    _keys: Option<Subscription>,
}

enum Helper {
    NotRunning,
    Running {
        commands: Sender<Command>,
        generation: u64,
    },
    /// The helper is missing or would not start; views offer the system browser instead.
    Unavailable,
}

/// What the reader thread hands the app's thread.
enum Incoming {
    Frame {
        view: ViewId,
        image: Arc<RenderImage>,
    },
    Event(Event),
    /// The helper's output ended: it exited, whether asked to or not. `heard` is whether it said
    /// anything first; a helper that ends having said nothing would not start.
    Ended {
        heard: bool,
    },
}

struct Global(Link);

impl gpui_kit::Global for Global {}

impl Link {
    /// The app's helper link, made on first use.
    pub fn get(cx: &mut App) -> Link {
        if let Some(Global(link)) = cx.try_global::<Global>() {
            return link.clone();
        }
        let link = Link(Rc::new(RefCell::new(Shared {
            helper: Helper::NotRunning,
            views: HashMap::new(),
            next_view: 1,
            idle_since: None,
            executor: cx.background_executor().clone(),
            generation: 0,
            _keys: None,
        })));
        let keys = cx.intercept_keystrokes({
            let link = link.clone();
            move |event, window, cx| link.intercept(event, window, cx)
        });
        link.0.borrow_mut()._keys = Some(keys);
        cx.set_global(Global(link.clone()));
        link
    }

    /// Opens a view in the helper, starting it if it is not running, and returns the view's id,
    /// or `None` when the helper is unavailable.
    pub fn open(
        &self,
        owner: WeakEntity<BrowserView>,
        open: impl FnOnce(ViewId) -> Command,
        cx: &mut App,
    ) -> Option<ViewId> {
        if matches!(self.0.borrow().helper, Helper::NotRunning) {
            self.start(cx);
        }
        let mut shared = self.0.borrow_mut();
        let Helper::Running { commands, .. } = &shared.helper else {
            return None;
        };
        let commands = commands.clone();
        let view = shared.next_view;
        shared.next_view += 1;
        shared.views.insert(view, owner);
        shared.idle_since = None;
        drop(shared);
        commands.send(open(view)).ok()?;
        Some(view)
    }

    /// Sends `command` to the running helper; nothing when it is not running, since then its
    /// views have heard that it ended.
    pub fn send(&self, command: Command) {
        if let Helper::Running { commands, .. } = &self.0.borrow().helper {
            let _ = commands.send(command);
        }
    }

    /// Closes `view`, which the helper forgets.
    pub fn close(&self, view: ViewId) {
        let mut shared = self.0.borrow_mut();
        if shared.views.remove(&view).is_none() {
            return;
        }
        if shared.views.is_empty() {
            shared.idle_since = Some(shared.executor.now());
        }
        drop(shared);
        self.send(Command::Close { view });
    }

    fn start(&self, cx: &mut App) {
        let started = spawn(crate::no_devices::installed(cx));
        let mut shared = self.0.borrow_mut();
        let Started {
            input,
            output,
            child,
        } = match started {
            Ok(started) => started,
            Err(error) => {
                log::warn!("the browser helper is unavailable: {error}");
                shared.helper = Helper::Unavailable;
                return;
            }
        };
        let (commands, queued) = std::sync::mpsc::channel();
        shared.generation += 1;
        let generation = shared.generation;
        shared.helper = Helper::Running {
            commands: commands.clone(),
            generation,
        };
        shared.idle_since = None;
        drop(shared);

        let shown = aspen_client_core::i18n::shown();
        let _ = commands.send(Command::Hello {
            version: VERSION,
            locale: shown.locale,
            accept_languages: shown.languages.join(","),
        });

        let (sender, mut incoming) = unbounded();
        std::thread::Builder::new()
            .name("browser-commands".into())
            .spawn(move || write_commands(input, queued))
            .expect("the system starts a thread");
        std::thread::Builder::new()
            .name("browser-events".into())
            .spawn(move || read_events(output, child, sender))
            .expect("the system starts a thread");

        let link = self.clone();
        cx.spawn(async move |cx| {
            while let Some(incoming) = incoming.next().await {
                let ended = matches!(incoming, Incoming::Ended { .. });
                cx.update(|cx| link.heard(generation, incoming, cx));
                if ended {
                    break;
                }
            }
        })
        .detach();

        let link = self.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(IDLE_CHECK).await;
                if !link.ends_if_idle(generation) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Lets the helper of `generation` go if it has been idle long enough. Returns whether it
    /// is still running.
    fn ends_if_idle(&self, generation: u64) -> bool {
        let mut shared = self.0.borrow_mut();
        let current = matches!(
            shared.helper,
            Helper::Running { generation: running, .. } if running == generation
        );
        if !current {
            return false;
        }
        let now = shared.executor.now();
        if shared
            .idle_since
            .is_some_and(|since| now.saturating_duration_since(since) >= IDLE)
        {
            // Dropping the last sender ends the writer, which closes the helper's input.
            shared.helper = Helper::NotRunning;
            return false;
        }
        true
    }

    fn heard(&self, generation: u64, incoming: Incoming, cx: &mut App) {
        let mut shared = self.0.borrow_mut();
        let current = matches!(
            shared.helper,
            Helper::Running { generation: running, .. } if running == generation
        );
        if !current {
            return;
        }
        let (view, heard) = match incoming {
            Incoming::Frame { view, image } => (view, Heard::Frame(image)),
            Incoming::Event(event) => (event_view(&event), Heard::Event(event)),
            Incoming::Ended { heard } => {
                shared.helper = if heard {
                    Helper::NotRunning
                } else {
                    log::warn!("the browser helper ended before it said anything");
                    Helper::Unavailable
                };
                let owners: Vec<_> = shared.views.drain().map(|(_, owner)| owner).collect();
                drop(shared);
                for owner in owners {
                    let _ = owner.update(cx, |view, cx| view.helper_ended(heard, cx));
                }
                return;
            }
        };
        let Some(owner) = shared.views.get(&view).cloned() else {
            return;
        };
        drop(shared);
        let _ = owner.update(cx, |owner, cx| owner.heard(view, heard, cx));
    }

    /// Passes a key going down to the focused view, if a view of the helper has the focus, so
    /// that the page has every key, as a focused iframe does, before the app's own bindings.
    /// Escape leaves a page's full screen wherever the focus is, and never reaches the page, as in
    /// a browser.
    fn intercept(&self, event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
        let keystroke = &event.keystroke;
        if keystroke.key == "escape"
            && !keystroke.modifiers.modified()
            && full_screen::leave(window, cx)
        {
            cx.stop_propagation();
            return;
        }
        let owners: Vec<_> = self.0.borrow().views.values().cloned().collect();
        for owner in owners {
            let Some(owner) = owner.upgrade() else {
                continue;
            };
            let taken = owner.read(cx).key_down(&event.keystroke, window, cx);
            if taken {
                cx.stop_propagation();
                return;
            }
        }
    }
}

/// What a view hears from its helper.
pub enum Heard {
    Frame(Arc<RenderImage>),
    Event(Event),
}

fn event_view(event: &Event) -> ViewId {
    match event {
        Event::Frame { view, .. }
        | Event::Cursor { view, .. }
        | Event::Loading { view, .. }
        | Event::LoadFailed { view, .. }
        | Event::Bridge { view, .. }
        | Event::Left { view }
        | Event::OpenUrl { view, .. }
        | Event::FocusOut { view, .. }
        | Event::Composition { view, .. }
        | Event::FullScreen { view, .. }
        | Event::Crashed { view } => *view,
    }
}

/// Where the helper is: `ASPEN_BROWSER`, or beside the app's executable; on macOS, in the app bundle
/// of its own that CEF needs, inside the app's (`Contents/Frameworks/aspen-browser.app`, laid out by
/// `desktop/macos/bundle.py`).
fn helper_path() -> std::io::Result<PathBuf> {
    if let Some(path) = std::env::var_os(HELPER_VARIABLE) {
        return Ok(PathBuf::from(path));
    }
    let app = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    let helper = app.parent().map_or_else(PathBuf::new, |macos| {
        macos.join("../Frameworks/aspen-browser.app/Contents/MacOS/aspen-browser")
    });
    #[cfg(not(target_os = "macos"))]
    let helper = app.with_file_name(format!("aspen-browser{}", std::env::consts::EXE_SUFFIX));
    Ok(helper)
}

/// A helper just started.
struct Started {
    input: ChildStdin,
    output: ChildStdout,
    child: Child,
}

/// Starts the helper, muted when `muted` (`crate::no_devices`).
fn spawn(muted: bool) -> std::io::Result<Started> {
    let path = helper_path()?;
    if !path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} is not there", path.display()),
        ));
    }
    let mut command = std::process::Command::new(&path);
    if muted {
        command.env("ASPEN_BROWSER_MUTED", "1");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let errors = child.stderr.take().expect("its errors are piped");
    // Its lines go to the app's log, under a target of their own (the desktop app's log file
    // names them `browser`). The thread ends when the helper does.
    std::thread::Builder::new()
        .name("aspen-browser-errors".into())
        .spawn(move || {
            for line in BufReader::new(errors).lines() {
                match line {
                    Ok(line) if line.trim().is_empty() => {}
                    Ok(line) => log::info!(target: super::LOG_TARGET, "{line}"),
                    Err(_) => break,
                }
            }
        })?;
    Ok(Started {
        input: child.stdin.take().expect("its input is piped"),
        output: child.stdout.take().expect("its output is piped"),
        child,
    })
}

/// Writes each command queued to the helper's input, until the queue's last sender is dropped
/// or the helper stops reading; either way its input closes, which ends it.
fn write_commands(input: ChildStdin, queued: Receiver<Command>) {
    let mut input = BufWriter::new(input);
    for command in queued {
        if aspen_browser_protocol::write(&mut input, &command).is_err() {
            break;
        }
    }
}

fn read_events(output: ChildStdout, mut child: Child, sender: UnboundedSender<Incoming>) {
    let mut output = BufReader::new(output);
    let mut heard = false;
    loop {
        match aspen_browser_protocol::read::<Event>(&mut output) {
            Ok(Some(Event::Frame {
                view,
                width,
                height,
                pixels,
            })) => {
                heard = true;
                let Some(image) = image(width, height, pixels) else {
                    log::warn!("the browser helper sent a frame of the wrong size");
                    continue;
                };
                if sender
                    .unbounded_send(Incoming::Frame { view, image })
                    .is_err()
                {
                    break;
                }
            }
            Ok(Some(event)) => {
                heard = true;
                if sender.unbounded_send(Incoming::Event(event)).is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(error) => {
                log::warn!("the browser helper said something unreadable: {error}");
                break;
            }
        }
    }
    let _ = sender.unbounded_send(Incoming::Ended { heard });
    match child.wait() {
        Ok(status) if status.success() => log::info!(target: super::LOG_TARGET, "ended"),
        Ok(status) => log::warn!(target: super::LOG_TARGET, "ended: {status}"),
        Err(error) => log::warn!(target: super::LOG_TARGET, "could not be waited for: {error}"),
    }
}

/// A frame's BGRA pixels as an image GPUI draws, whose pixels it takes as BGRA.
fn image(width: u32, height: u32, pixels: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}
