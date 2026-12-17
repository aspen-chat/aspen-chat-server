//! Drives telling of messages headlessly against a running deployment, saving a PNG of each
//! state: `cargo run -p aspen_gpui --example notify -- http://127.0.0.1:20260 <directory>`.
//!
//! The app's notifications go to the test platform, which records them, and its sounds to a
//! tone measured rather than played (`CallAudio`), so nothing reaches this machine's desktop or
//! speakers. Another account posts while the reader:
//!
//! - looks at the channel, in the window in front: nothing is told, while a message in another
//!   channel is, by the chime and a notification titled with who and where, saying what the
//!   deployment says it says;
//! - clicks that notification: the window comes to the front at its channel;
//! - is in do not disturb: nothing is told, and no channel is marked unread, until it ends;
//! - turns several accounts on: a notification names the account it is for.
//!
//! The app reaches the deployment through a gate the driver runs, which it shuts: a blip shorter
//! than the grace is not heard; a loss past it is, and so is the return.
//!
//! Registers two accounts who share a community, so the deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine,
//! and one with WebRTC, whose cues the sounds are.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_webrtc::{Audio, PlayedLevel};
use aspen_gpui::calls::live::CallAudio;
use aspen_wire::user::PresenceOverride;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::drive::{
    click_label, linger, reveal_in_settings, save, settle, settle_on, shows_box, sign_in,
};

/// A sound measures at least this while it plays; the chime, the quietest, at about 0.05.
const SOUNDING: f64 = 0.02;
/// The most the speaker may measure while nothing sounds.
const QUIET: f64 = 0.005;

/// The loudest the app's sounds have played.
#[derive(Default)]
struct Loudest(Mutex<f64>);

impl Loudest {
    fn sink(self: &Arc<Self>) -> PlayedLevel {
        let loudest = Arc::clone(self);
        Arc::new(move |level| {
            let mut held = loudest.0.lock().unwrap();
            *held = held.max(level);
        })
    }

    fn get(&self) -> f64 {
        *self.0.lock().unwrap()
    }

    fn reset(&self) {
        *self.0.lock().unwrap() = 0.;
    }
}

/// Passes the app's connections to the deployment on, until shut: then every connection open is
/// closed and each new one refused, as a network gone would.
struct Gate {
    origin: String,
    shut: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Gate {
    fn start(upstream: &str) -> Gate {
        let upstream = url::Url::parse(upstream).expect("the deployment's origin");
        let address = format!(
            "{}:{}",
            upstream.host_str().expect("a host"),
            upstream.port_or_known_default().expect("a port")
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("the gate's port");
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (shut, open) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (gate_shut, gate_open) = (shut.clone(), open.clone());
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                if gate_shut.load(Ordering::SeqCst) {
                    let _ = client.shutdown(Shutdown::Both);
                    continue;
                }
                let Ok(server) = TcpStream::connect(&address) else {
                    continue;
                };
                let mut held = gate_open.lock().unwrap();
                for stream in [&client, &server] {
                    held.push(stream.try_clone().unwrap());
                }
                drop(held);
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Gate { origin, shut, open }
    }

    fn shut(&self) {
        self.shut.store(true, Ordering::SeqCst);
        for stream in self.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn reopen(&self) {
        self.shut.store(false, Ordering::SeqCst);
    }
}

/// An empty window, brought to the front to put the app's behind it.
struct Elsewhere;

impl Render for Elsewhere {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Waits until something labelled `label` is drawn.
fn wait_for(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| shows(window, label));
}

/// Waits for the notification whose body says `body`, and answers it.
fn told(cx: &mut HeadlessAppContext, window: AnyWindowHandle, body: &str) -> SystemNotification {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(100));
        if let Some(shown) = cx
            .shown_system_notifications()
            .into_iter()
            .find(|shown| shown.body.contains(body))
        {
            return shown;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "no notification told of {body:?}; shown: {:?}",
            cx.shown_system_notifications()
        );
    }
}

/// Asserts that no notification has said `body`.
fn untold(cx: &mut HeadlessAppContext, body: &str) {
    let shown = cx.shown_system_notifications();
    assert!(
        shown.iter().all(|shown| !shown.body.contains(body)),
        "a notification told of {body:?}: {shown:?}"
    );
}

fn activate(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
}

fn active(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.is_window_active())
        .unwrap()
}

/// Waits `duration`, then asserts the app's sounds stayed quiet since `sounds` was reset.
fn quiet_for(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    sounds: &Loudest,
    duration: Duration,
    what: &str,
) {
    linger(cx, window, duration);
    assert!(
        sounds.get() < QUIET,
        "{what}: a sound played at {:.3}",
        sounds.get()
    );
}

/// Waits until the app's sounds play, since `sounds` was reset.
fn heard(cx: &mut HeadlessAppContext, window: AnyWindowHandle, sounds: &Loudest, what: &str) {
    let started = Instant::now();
    while sounds.get() < SOUNDING {
        linger(cx, window, Duration::from_millis(100));
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{what} was not heard"
        );
    }
    println!("{what} was heard at {:.3}", sounds.get());
}

/// Posts `content` to `channel` as `author`.
fn post(author: &Client, channel: &aspen_wire::ChannelId, content: &str) {
    let posted = block_on(author.call(operations::create_message(
        channel,
        &serde_json::from_value(json!({ "content": content })).unwrap(),
    )))
    .expect("posting");
    assert!(
        matches!(posted, CreateMessageAnswer::Status201(_)),
        "{content:?} was held"
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let gate = Gate::start(&origin);

    let io = aspen_client_io::Io::new().unwrap();
    let other = support::register(&io, &origin);
    let me = support::register(&io, &origin);
    let other_client = support::signed_in(&io, &origin, &other);
    let me_client = support::signed_in(&io, &origin, &me);
    let community = support::shared_community(&other_client, &me_client);
    let general = support::default_channel(&community);
    let random = block_on(
        other_client.call(operations::create_channel(
            &serde_json::from_value(json!({
                "community": community.id, "name": "random", "sortIndex": 1, "ty": "text",
            }))
            .unwrap(),
        )),
    )
    .expect("making a second channel")
    .id;

    let mut cx = support::drive::app();
    let sounds = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: Arc::new(|_| {}),
            cues: sounds.sink(),
        }));
        // The test platform records notifications only for an app that says who it is.
        cx.set_app_identity("com.aspen_chat.Aspen", "Aspen");
    });
    let window = sign_in(&mut cx, &io, &gate.origin, &me);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    let elsewhere: AnyWindowHandle = cx
        .open_window(size(px(200.), px(200.)), |_, cx| cx.new(|_| Elsewhere))
        .unwrap()
        .into();

    turn_on_notifications(&mut cx, window, &directory);
    activate(&mut cx, window);
    linger(&mut cx, window, Duration::from_millis(300));
    assert!(active(&mut cx, window), "the app's window is in front");

    // In view, a message is not told of; one in another channel is, by the chime and the
    // notification, which says who and where, and what the deployment says it says.
    sounds.reset();
    post(&other_client, &general, "Seen where it is said");
    post(&other_client, &random, "Told of in random");
    let shown = told(&mut cx, window, "Told of in random");
    untold(&mut cx, "Seen where it is said");
    assert_eq!(
        shown.title.as_ref(),
        tr::notifications::title_in_channel(&other, "random", &community.name)
    );
    heard(&mut cx, window, &sounds, "the chime");
    save(&mut cx, window, &directory, "told");

    // Behind another window, a message in the channel open is told of too.
    activate(&mut cx, elsewhere);
    linger(&mut cx, window, Duration::from_millis(300));
    assert!(!active(&mut cx, window), "the app's window is behind");
    post(&other_client, &general, "Told of from behind");
    let behind = told(&mut cx, window, "Told of from behind");

    // Clicking a notification brings the window to the front at its channel.
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: shown.tag.clone(),
        action_id: None,
    });
    settle(&mut cx, window, |window| shows_box(window, "random"));
    assert!(
        active(&mut cx, window),
        "a clicked notification brings the window to the front"
    );
    save(&mut cx, window, &directory, "opened");
    assert_ne!(
        behind.tag, shown.tag,
        "each message's notification is its own"
    );

    // In do not disturb, nothing is told and nothing is marked unread; once it ends, it is.
    let general_unread = tr::unread_label("general");
    settle_on(&mut cx, window, "general marked unread", |window| {
        shows(window, &general_unread)
    });
    block_on(
        me_client.call(operations::put_presence_override(
            &serde_json::from_value(json!({
                "presenceOverride": PresenceOverride::DoNotDisturb,
            }))
            .unwrap(),
        )),
    )
    .expect("choosing do not disturb");
    settle_on(
        &mut cx,
        window,
        "general unmarked in do not disturb",
        |window| !shows(window, &general_unread) && shows(window, "general"),
    );
    save(&mut cx, window, &directory, "do-not-disturb");
    activate(&mut cx, elsewhere);
    sounds.reset();
    post(&other_client, &general, "Kept from do not disturb");
    quiet_for(
        &mut cx,
        window,
        &sounds,
        Duration::from_secs(2),
        "in do not disturb",
    );
    block_on(me_client.call(operations::delete_presence_override()))
        .expect("leaving do not disturb");
    settle_on(&mut cx, window, "general marked unread again", |window| {
        shows(window, &general_unread)
    });
    post(&other_client, &general, "Told of after do not disturb");
    told(&mut cx, window, "Told of after do not disturb");
    untold(&mut cx, "Kept from do not disturb");

    connection(&mut cx, window, &gate, &sounds);

    // With several accounts on, a notification names the account it is for.
    several_accounts(&mut cx, window);
    activate(&mut cx, elsewhere);
    post(&other_client, &general, "Told of to one of several");
    let named = told(&mut cx, window, "Told of to one of several");
    assert_eq!(
        named.title.as_ref(),
        tr::accounts::notification_title(
            tr::notifications::title_in_channel(&other, "general", &community.name),
            &me
        )
    );
    println!("notify: every step held");
}

/// Turns the system's notifications on in Settings, then closes it.
fn turn_on_notifications(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    click_label(cx, window, &tr::settings::title());
    let desktop = tr::notifications::desktop();
    wait_for(cx, window, &desktop);
    reveal_in_settings(cx, window, &desktop);
    click_label(cx, window, &desktop);
    settle(cx, window, |window| {
        window.find_by_label(&desktop).checked() == Some(true)
    });
    reveal_in_settings(cx, window, &tr::settings::notification_output());
    save(cx, window, directory, "settings");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, |window| !shows(window, &desktop));
}

/// Turns several accounts on in Settings, then closes it.
fn several_accounts(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    click_label(cx, window, &tr::settings::title());
    let several = tr::accounts::use_several();
    wait_for(cx, window, &several);
    reveal_in_settings(cx, window, &several);
    click_label(cx, window, &several);
    wait_for(cx, window, &tr::accounts::add());
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, |window| !shows(window, &several));
}

/// Shuts the gate for less than the grace, which is not heard, then for longer, which is, as is
/// the deployment coming back.
fn connection(cx: &mut HeadlessAppContext, window: AnyWindowHandle, gate: &Gate, sounds: &Loudest) {
    linger(cx, window, Duration::from_secs(1));
    sounds.reset();
    gate.shut();
    linger(cx, window, Duration::from_secs(1));
    gate.reopen();
    quiet_for(
        cx,
        window,
        sounds,
        Duration::from_secs(8),
        "a blip shorter than the grace",
    );

    sounds.reset();
    gate.shut();
    quiet_for(
        cx,
        window,
        sounds,
        Duration::from_secs(4),
        "a loss within the grace",
    );
    heard(cx, window, sounds, "the deployment lost");
    // Past the lost sound's end, so the return is its own.
    linger(cx, window, Duration::from_secs(3));
    sounds.reset();
    gate.reopen();
    heard(cx, window, sounds, "the deployment back");
}
