//! Takes the desktop app through the states its memory is measured in, in a real window on the
//! real GPU, and says when each is reached: the app as `aspen-desktop` runs it (`Root`, its fonts
//! and icons) over a profile held in memory, signed in by password before the window opens, as a
//! second launch finds a saved sign-in. It opens channels through `aspen_gpui::automation` and
//! scrolls them with the wheel, as a person reading back would.
//!
//! ```text
//! cargo run --release -p aspen-desktop --features automation,loopback-http \
//!     --example memory -- <scenario> [--origin URL] [--user NAME] [--password PASSWORD] \
//!     [--size WIDTHxHEIGHT] [NAME=CHANNEL ...]
//! ```
//!
//! - `bare`: a GPUI window showing one paragraph, and nothing of the app.
//! - `signin`: the sign-in screen of the deployment at `--origin`, signed in to nothing.
//! - `empty`: signed in, in the channel the deployment opens on.
//! - `channel NAME=CHANNEL`: the channel at its latest messages; then read back with the wheel
//!   to its oldest, every row drawn on the way, and down again to the newest.
//! - `tour NAME=CHANNEL ...`: each channel in turn, read back and down again, in one session.
//!
//! On reaching each state and letting it settle, it prints `MEASURE <label> key=value ...` (what
//! the conversation holds and what the decoded pictures take), then holds still for `HOLD` while
//! whoever reads the process's memory reads it, and quits after the last. `measure.py` beside this
//! runs it and reads `/proc`; `seed.py` makes the channels. The deployment must be reached over
//! plain HTTP on this machine, which a release build allows only with `loopback-http`.

// How `aspen-desktop` sets up its allocator, so what is measured is what ships.
#[path = "../../src/allocator.rs"]
mod allocator;

use aspen_client_core::age_gate::store_age_answer;
use aspen_client_core::net::{
    Client, ClientOptions, LoginOutcome, MemoryDeviceCredentialStore, MemoryStorage, Runtime,
    SERVER_URL_KEY, SESSION_KEY, SessionVault, Storage, UnrecordedSession, VaultBackend,
    VaultOpening, VaultRead,
};
use aspen_client_io::{Io, Profile};
use aspen_gpui::Root;
use aspen_gpui::automation::ConversationState;
use aspen_wire::ChannelId;
use futures::executor::LocalPool;
use futures::future::LocalBoxFuture;
use futures::task::LocalSpawnExt;
use gpui_kit::*;
use std::cell::RefCell;
use std::process::exit;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a state is left alone before it is measured: pictures decoded, the event stream
/// caught up, and nothing drawn but the cursor.
const SETTLE: Duration = Duration::from_secs(6);
/// How long a state is held after it is announced, for its memory to be read.
const HOLD: Duration = Duration::from_secs(5);
/// How many frames are drawn just before a state is announced. A window on screen draws on every
/// change and every blink of the caret, so the code and driver pages drawing touches are resident
/// in use; left idle, the kernel may take them back, and a reading would show less than a person
/// looking at the window costs.
const REDRAWS: usize = 5;
/// How long the sign-in screen is given to read the deployment's profile and draw its welcome,
/// which says nothing a waiting program can read.
const SIGN_IN_SCREEN: Duration = Duration::from_secs(8);
/// The longest any one step may take before the run is given up on.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a condition being waited for is looked at again.
const POLL: Duration = Duration::from_millis(100);
/// What one wheel step scrolls, as a share of the list's height: enough overlap that every row
/// is drawn on the way.
const STEP_SHARE: f32 = 0.8;
/// The pause between wheel steps, in which the rows scrolled to are drawn and their pictures
/// asked for.
const STEP_PAUSE: Duration = Duration::from_millis(150);

enum Scenario {
    Bare,
    SignIn,
    Empty,
    Channel(Vec<(String, ChannelId)>),
    Tour(Vec<(String, ChannelId)>),
}

struct Options {
    scenario: Scenario,
    origin: String,
    user: String,
    password: String,
    size: Size<Pixels>,
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    allocator::tune();
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            exit(2);
        }
    };
    if let Scenario::Bare = options.scenario {
        bare(options.size);
        return;
    }
    let io = Io::new().unwrap_or_else(|error| fail(&error));
    let storage = Rc::new(MemoryStorage::default());
    store_age_answer(&*storage, true, io.now_ms());
    storage.set(SERVER_URL_KEY, &options.origin);
    let vault = Rc::new(Kept::default());
    if !matches!(options.scenario, Scenario::SignIn) {
        sign_in(&io, &options, vault.clone());
    }
    let profile = Profile {
        storage,
        vault: Some(vault),
        page_origin: None,
    };
    let Options { scenario, size, .. } = options;
    gpui_kit::application()
        .with_assets(aspen_gpui::icons::Assets::default())
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = aspen_gpui::fonts::install(cx) {
                fail(&error.to_string());
            }
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size, cx)),
                ..Default::default()
            };
            let opening = gpui_kit::open_window(window_options, cx, move |window, cx| {
                cx.new(|cx| Root::new(io, profile, window, cx))
            });
            cx.spawn(async move |cx| {
                let (window, root) = opening
                    .await
                    .unwrap_or_else(|error| fail(&error.to_string()));
                let driver = Driver { window, root };
                driver.run(scenario, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
            cx.activate(true);
        });
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let usage = "usage: memory <bare|signin|empty|channel|tour> [--origin URL] [--user NAME] \
                 [--password PASSWORD] [--size WIDTHxHEIGHT] [NAME=CHANNEL ...]";
    let scenario = arguments.next().ok_or(usage)?;
    let mut options = Options {
        scenario: Scenario::Bare,
        origin: "http://127.0.0.1:19300".into(),
        user: "bob1024".into(),
        password: "hunter22!!".into(),
        size: size(px(1280.), px(800.)),
    };
    let mut channels = Vec::new();
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{argument} takes a value"))
        };
        match argument.as_str() {
            "--origin" => options.origin = value()?,
            "--user" => options.user = value()?,
            "--password" => options.password = value()?,
            "--size" => {
                let given = value()?;
                let (width, height) = given
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
                    .ok_or_else(|| format!("--size takes WIDTHxHEIGHT, not {given}"))?;
                options.size = size(px(width), px(height));
            }
            named => {
                let (name, id) = named.split_once('=').ok_or(usage)?;
                let id = uuid::Uuid::parse_str(id).map_err(|error| format!("{named}: {error}"))?;
                channels.push((name.to_owned(), ChannelId::from(id)));
            }
        }
    }
    options.scenario = match scenario.as_str() {
        "bare" => Scenario::Bare,
        "signin" => Scenario::SignIn,
        "empty" => Scenario::Empty,
        "channel" if channels.len() == 1 => Scenario::Channel(channels),
        "channel" => return Err("channel takes one NAME=CHANNEL".into()),
        "tour" if !channels.is_empty() => Scenario::Tour(channels),
        "tour" => return Err("tour takes one NAME=CHANNEL or more".into()),
        _ => return Err(usage.into()),
    };
    Ok(options)
}

fn fail(error: &str) -> ! {
    eprintln!("memory: {error}");
    exit(1);
}

/// Signs in as `options.user`, keeping the session in `vault` as the app keeps a saved sign-in.
fn sign_in(io: &Io, options: &Options, vault: Rc<Kept>) {
    let mut pool = LocalPool::new();
    let spawner = pool.spawner();
    let spawn: aspen_client_core::net::Spawn = Rc::new(move |future| {
        spawner
            .spawn_local(future)
            .expect("the pool runs until the vault has written");
    });
    let vault = match pool.run_until(SessionVault::open(vault, spawn)) {
        VaultOpening::Open(vault) => vault,
        VaultOpening::Unavailable | VaultOpening::Unreadable => {
            fail("the vault held in memory would not open")
        }
    };
    let client = Client::new(ClientOptions {
        base_url: options.origin.clone(),
        loopback_plain_text: true,
        transport: Rc::new(io.clone()),
        runtime: Rc::new(io.clone()),
        sessions: vault.store(SESSION_KEY),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: io.solver(),
    })
    .unwrap_or_else(|error| fail(&format!("{error:?}")));
    match pool.run_until(client.login(&options.user, &options.password)) {
        Ok(LoginOutcome::SignedIn(_)) => {}
        Ok(LoginOutcome::SecondFactorRequired { .. }) => {
            fail(&format!("{} signs in with a second factor", options.user))
        }
        Err(error) => fail(&format!("signing in: {error:?}")),
    }
    pool.run_until(vault.settled());
}

/// Saved sign-ins kept in memory, which the app's `Root` opens as it would the system's store.
#[derive(Default)]
struct Kept(RefCell<Option<String>>);

impl VaultBackend for Kept {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        let read = VaultRead::Ok(self.0.borrow().clone());
        Box::pin(async move { read })
    }

    fn write(&self, contents: String) -> LocalBoxFuture<'static, bool> {
        *self.0.borrow_mut() = Some(contents);
        Box::pin(async { true })
    }
}

struct Driver {
    window: AnyWindowHandle,
    root: Entity<Root>,
}

impl Driver {
    async fn run(&self, scenario: Scenario, cx: &mut AsyncApp) {
        match scenario {
            Scenario::Bare => unreachable!("a bare window has no app to drive"),
            Scenario::SignIn => {
                cx.background_executor().timer(SIGN_IN_SCREEN).await;
                self.measure("signin", cx).await;
            }
            Scenario::Empty => {
                self.until("the first channel to open", cx, |state| {
                    state.is_some_and(|state| !state.loading)
                })
                .await;
                self.measure("empty", cx).await;
            }
            Scenario::Channel(channels) => {
                let (name, channel) = &channels[0];
                self.open(*channel, cx).await;
                self.measure(&format!("{name}-latest"), cx).await;
                self.read_back(cx).await;
                self.measure(&format!("{name}-oldest"), cx).await;
                self.read_down(cx).await;
                self.measure(&format!("{name}-window"), cx).await;
            }
            Scenario::Tour(channels) => {
                for (at, (name, channel)) in channels.iter().enumerate() {
                    self.open(*channel, cx).await;
                    self.read_back(cx).await;
                    self.read_down(cx).await;
                    self.measure(&format!("tour-{:02}-{name}", at + 1), cx)
                        .await;
                }
            }
        }
    }

    fn state(&self, cx: &mut AsyncApp) -> Option<ConversationState> {
        cx.update(|cx| self.root.read(cx).conversation_state(cx))
    }

    /// Waits until `done` holds of the open conversation, or fails the run.
    async fn until(
        &self,
        what: &str,
        cx: &mut AsyncApp,
        done: impl Fn(Option<ConversationState>) -> bool,
    ) -> Option<ConversationState> {
        let started = Instant::now();
        loop {
            let state = self.state(cx);
            if done(state) {
                return state;
            }
            if started.elapsed() > STEP_TIMEOUT {
                fail(&format!("waited too long for {what}: {state:?}"));
            }
            cx.background_executor().timer(POLL).await;
        }
    }

    /// Opens `channel` once the deployment's channels are in, and waits for its latest
    /// messages to be laid out.
    async fn open(&self, channel: ChannelId, cx: &mut AsyncApp) {
        let started = Instant::now();
        loop {
            let opened = cx
                .update_window(self.window, |_, window, cx| {
                    self.root
                        .update(cx, |root, cx| root.open_channel(channel, window, cx))
                })
                .unwrap_or_else(|error| fail(&error.to_string()));
            if opened {
                break;
            }
            if started.elapsed() > STEP_TIMEOUT {
                fail(&format!("channel {channel} never came to be held"));
            }
            cx.background_executor().timer(POLL).await;
        }
        self.until("the channel's latest messages", cx, |state| {
            state.is_some_and(|state| state.held > 0 && !state.loading && state.at_bottom)
        })
        .await;
    }

    /// Scrolls up a step at a time until the list shows its oldest message's top and the
    /// deployment has none older.
    async fn read_back(&self, cx: &mut AsyncApp) {
        self.scroll_until("the oldest message", true, cx, |state| {
            state.at_top && !state.has_older && !state.loading
        })
        .await;
    }

    /// Scrolls down a step at a time to the newest message.
    async fn read_down(&self, cx: &mut AsyncApp) {
        self.scroll_until("the newest message", false, cx, |state| {
            state.at_bottom && !state.loading
        })
        .await;
    }

    async fn scroll_until(
        &self,
        what: &str,
        up: bool,
        cx: &mut AsyncApp,
        done: impl Fn(&ConversationState) -> bool,
    ) {
        let started = Instant::now();
        loop {
            let state = self
                .state(cx)
                .unwrap_or_else(|| fail("the conversation closed while it was read"));
            if done(&state) {
                return;
            }
            if started.elapsed() > STEP_TIMEOUT {
                fail(&format!("waited too long for {what}: {state:?}"));
            }
            let viewport = state.viewport;
            // A wheel turned away from the reader scrolls toward the top, a positive delta.
            let distance = viewport.size.height * STEP_SHARE;
            let delta = if up { distance } else { -distance };
            cx.update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    ScrollEvent {
                        position: viewport.center(),
                        delta: ScrollDelta::Pixels(point(px(0.), delta)),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap_or_else(|error| fail(&error.to_string()));
            cx.background_executor().timer(STEP_PAUSE).await;
        }
    }

    /// Lets the state settle, with every picture asked for decoded, then announces it and holds
    /// it while it is read.
    async fn measure(&self, label: &str, cx: &mut AsyncApp) {
        let started = Instant::now();
        while cx
            .update(|cx| self.root.read(cx).pictures_kept(cx))
            .is_some_and(|kept| kept.reading > 0)
        {
            if started.elapsed() > STEP_TIMEOUT {
                fail("pictures were still being read");
            }
            cx.background_executor().timer(POLL).await;
        }
        cx.background_executor().timer(SETTLE).await;
        redraw(self.window, cx).await;
        let (state, kept) = cx.update(|cx| {
            let root = self.root.read(cx);
            (root.conversation_state(cx), root.pictures_kept(cx))
        });
        let mut line = format!("MEASURE {label}");
        if let Some(state) = state {
            line += &format!(
                " held={} has_older={} at_latest={} viewport={}x{}",
                state.held,
                state.has_older,
                state.at_latest,
                f32::from(state.viewport.size.width),
                f32::from(state.viewport.size.height),
            );
        }
        if let Some(kept) = kept {
            line += &format!(" pictures={} picture_bytes={}", kept.ready, kept.bytes);
        }
        println!("{line}");
        cx.background_executor().timer(HOLD).await;
    }
}

/// Draws [`REDRAWS`] frames of `window`, a frame's time apart.
async fn redraw(window: AnyWindowHandle, cx: &mut AsyncApp) {
    for _ in 0..REDRAWS {
        cx.update_window(window, |_, window, _| window.refresh())
            .unwrap_or_else(|error| fail(&error.to_string()));
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}

/// A GPUI window showing one paragraph, and nothing of the app: GPUI's own floor.
fn bare(window_size: Size<Pixels>) {
    gpui_kit::application().run(move |cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, window_size, cx)),
            ..Default::default()
        };
        let opening = cx.open_window(options, |_, cx| cx.new(|_| Paragraph));
        cx.activate(true);
        cx.spawn(async move |cx| {
            let window = opening
                .await
                .unwrap_or_else(|error| fail(&error.to_string()));
            cx.background_executor().timer(SETTLE).await;
            redraw(window.into(), cx).await;
            println!("MEASURE bare");
            cx.background_executor().timer(HOLD).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

struct Paragraph;

impl Render for Paragraph {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p_4()
            .bg(white())
            .text_color(black())
            .child("A window with one paragraph in it, and nothing else.")
    }
}
