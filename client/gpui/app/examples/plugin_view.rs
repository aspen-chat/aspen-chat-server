//! Drives a plugin's view of a channel headlessly against a running deployment, through the
//! bridge, and saves what it shows: the calendar plugin's page loads, says hello, and reads its
//! events through the plugin's routes as the person; an event another member adds arrives as the
//! plugin's event and is shown; a press in the page answers for the person, as the deployment
//! then holds; a change of theme reaches the page, as does a font of the person's own, which the page
//! draws from its file; and the channel opened from the app's own
//! list shows the view beneath its header:
//! `cargo build -p aspen-browser && cargo run -p aspen_gpui --example plugin_view -- <origin> <directory>`.
//! The deployment must run `plugins/calendar` (`aspen-ul plugins install … --mode everywhere`,
//! then `plugins enable com.aspen-chat.calendar`) and allow registration without an invite. The
//! helper is `ASPEN_BROWSER`, or the one cargo built beside this example's directory.

#[path = "support/pages.rs"]
#[allow(
    dead_code,
    reason = "this driver shows a deployment's page, not one of its own"
)]
mod pages;
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is little"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::net::{Client, MemoryStorage, PluginRouteCall, Spawn};
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{Status, Sync, SyncListener};
use aspen_client_io::Io;
use aspen_gpui::plugin_channel::{PluginChannel, plugin_channel};
use aspen_gpui::theme::{self, Choices, Contrast, Scheme, SchemeChoice};
use aspen_wire::ChannelId;
use aspen_wire::message_enum::Message;
use futures::StreamExt;
use futures::channel::mpsc;
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt, TestQueryExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use support::drive::{click_channel, linger, listed_channel, save, settle};

const PLUGIN: &str = "com.aspen-chat.calendar";
const KIND: &str = "com.aspen-chat.calendar:calendar";

/// Tells the view what the sync changed, on the window's turn.
struct Notes(mpsc::UnboundedSender<Vec<Topic>>);

impl SyncListener for Notes {
    fn changed(&self, topics: &[Topic]) {
        let _ = self.0.unbounded_send(topics.to_vec());
    }

    fn status(&self, _: Status) {}

    fn arrived(&self, _: &Message, _: bool) {}
}

struct Harness {
    view: Entity<PluginChannel>,
    _notes: Task<()>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    pages::use_built_helper();
    let io = Io::new().unwrap();

    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let channel = calendar(&owner, &member);

    let mut cx = support::drive::app();
    let light = Choices {
        scheme: SchemeChoice::Light,
        ..Choices::default()
    };
    cx.update(|cx| theme::apply(light, WindowAppearance::Light, cx));
    let (window, sync) = open(&mut cx, &io, member.clone(), channel);
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();

    settle(&mut cx, window, |_| sync.status() == Status::Live);
    println!("the sync is live");
    let light_tokens = light.palette.tokens(Scheme::Light, Contrast::Standard);
    let accent = rgb(light_tokens.accent);
    // The page draws its form, whose button is in the theme's accent, once it has been told hello
    // and its events have been read through the plugin's route.
    let runs = wait_for_runs(&mut cx, window, accent, 1, "the calendar read and drawn");
    println!("the form's button is at {:?}", runs[0]);
    save(&mut cx, window, &directory, "plugin-view-empty");

    // Another member adds an event; the plugin tells the channel, and the page reads again.
    let added = block_on(owner.plugin_route(
        PLUGIN,
        PluginRouteCall {
            method: "POST".into(),
            path: format!("calendars/{}/events", channel.0),
            query: None,
            body: Some(
                json!({ "title": "Launch party", "start": "2030-01-01T18:00:00Z" }).to_string(),
            ),
            content_type: None,
        },
    ))
    .expect("adding an event");
    assert_eq!(added.status, 201, "adding an event: {}", added.body);
    let runs = wait_for_runs(&mut cx, window, accent, 2, "the event the plugin told of");
    save(&mut cx, window, &directory, "plugin-view-event");

    // The first accent run is the event's "I'm going", the second the form's button.
    let going = runs[0];
    cx.update_window(window, |_, window, cx| {
        let at = point(px(going.0 as f32 / scale), px(going.1 as f32 / scale));
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    wait_for_runs(&mut cx, window, accent, 1, "the press answered");
    let events = read_events(&member, channel);
    assert_eq!(events[0]["youAreGoing"], json!(true), "{events}");
    assert_eq!(events[0]["goingCount"], json!(2), "{events}");
    println!("the deployment holds the member going");
    save(&mut cx, window, &directory, "plugin-view-going");

    let dark = Choices {
        scheme: SchemeChoice::Dark,
        ..light
    };
    cx.update(|cx| theme::apply(dark, WindowAppearance::Light, cx));
    let surface = rgb(dark
        .palette
        .tokens(Scheme::Dark, Contrast::Standard)
        .surface);
    let started = Instant::now();
    loop {
        linger(&mut cx, window, Duration::from_millis(100));
        let image = cx.capture_screenshot(window).unwrap();
        if image.get_pixel(4, 4).0[..3] == surface {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the page never took the dark theme"
        );
    }
    println!("saw the page take the dark theme");
    save(&mut cx, window, &directory, "plugin-view-dark");

    own_font(&mut cx, window, &directory);

    // The channel pressed in the app's own list shows the plugin's view beneath its header.
    let app = support::drive::sign_in(&mut cx, &io, &origin, &member_name);
    settle(&mut cx, app, |window| {
        listed_channel(window, "calendar").is_some()
    });
    click_channel(&mut cx, app, "calendar");
    settle(&mut cx, app, |window| {
        !window.find_all_by_role(Role::Iframe).is_empty()
    });
    linger(&mut cx, app, Duration::from_secs(3));
    println!("the app shows the plugin's view of the channel");
    save(&mut cx, app, &directory, "plugin-channel-in-app");
}

/// Chooses a font of the person's own for text, which the page can draw only from the file it is
/// handed: the stack names its family by an alias no system has, so a page without the file goes
/// on drawing its text as it did. The fonts are Linux's, FreeBSD's, and macOS's alone.
#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
fn own_font(_: &mut HeadlessAppContext, _: AnyWindowHandle, _: &Path) {}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
fn own_font(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    use aspen_client_core::font_library::FontRole;
    use aspen_gpui::fonts::library;
    const FACE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fonts/intelonemono/IntelOneMono[wght].ttf"
    );
    let kept = directory.join("library");
    let _ = std::fs::remove_dir_all(&kept);
    let storage: Rc<MemoryStorage> = Rc::default();
    let adding = cx.update(|cx| {
        library::install(kept, cx);
        library::add(vec![FACE.into()], storage.clone(), cx)
    });
    assert_eq!(done(cx, window, adding), Ok(Vec::new()), "adding the font");
    linger(cx, window, Duration::from_millis(500));
    let before = cx.capture_screenshot(window).unwrap();

    let family = Some("Intel One Mono".to_owned());
    let choosing = cx.update(|cx| library::choose(FontRole::Text, family.clone(), storage, cx));
    assert_eq!(
        done(cx, window, choosing),
        Ok(library::Chosen::Applied(family)),
        "choosing the font"
    );
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(100));
        let after = cx.capture_screenshot(window).unwrap();
        let changed = before
            .pixels()
            .zip(after.pixels())
            .filter(|(before, after)| before != after)
            .count();
        if changed > 2000 {
            println!("saw the page take the person's own font ({changed} pixels)");
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the page never drew in the person's own font: {changed} pixels changed"
        );
    }
    save(cx, window, directory, "plugin-view-own-font");
    cx.update(|cx| aspen_gpui::fonts::set_chosen(FontRole::Text, None, cx));
}

/// Runs the app until `task` is done, and what it came to.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
fn done<T: 'static>(cx: &mut HeadlessAppContext, window: AnyWindowHandle, task: Task<T>) -> T {
    let answer = Rc::new(std::cell::RefCell::new(None));
    let answered = answer.clone();
    cx.update(|cx| {
        cx.spawn(async move |_| *answered.borrow_mut() = Some(task.await))
            .detach()
    });
    settle(cx, window, |_| answer.borrow().is_some());
    answer.take().unwrap()
}

/// A community `owner` makes, which `member` joins, with a calendar channel; the channel.
fn calendar(owner: &Client, member: &Client) -> ChannelId {
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": format!("Plugins {}", fastrand::u16(..)),
        })),
    )))
    .expect("making the community")
    .record
    .id;
    let channel = block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "calendar", "sortIndex": 1, "ty": "plugin",
        "pluginType": KIND,
    })))))
    .expect("making the calendar")
    .id;
    let invite = block_on(owner.call(operations::create_invite(&community, &request(json!({})))))
        .expect("inviting");
    block_on(member.call(operations::join_community(
        &community,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    channel
}

fn request<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// The calendar's events, as `reader` reads them through the plugin's route.
fn read_events(reader: &Client, channel: ChannelId) -> Value {
    let answer = block_on(reader.plugin_route(
        PLUGIN,
        PluginRouteCall {
            method: "GET".into(),
            path: format!("calendars/{}/events", channel.0),
            query: None,
            body: None,
            content_type: None,
        },
    ))
    .expect("reading the events");
    serde_json::from_str(&answer.body).expect("the events are JSON")
}

/// A window showing `channel` as `client`'s person sees it, and the sync behind it.
fn open(
    cx: &mut HeadlessAppContext,
    io: &Io,
    client: Client,
    channel: ChannelId,
) -> (AnyWindowHandle, Sync) {
    let mut synced = None;
    let window = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            let executor = cx.foreground_executor().clone();
            let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
            let sync = Sync::new(
                client,
                Rc::new(io.clone()),
                Rc::new(io.clone()),
                spawn,
                Rc::new(MemoryStorage::default()),
            )
            .unwrap();
            let (sender, mut notes) = mpsc::unbounded();
            sync.listen(Rc::new(Notes(sender)));
            sync.start();
            let view = plugin_channel(sync.clone(), channel, cx);
            let pumped = view.clone();
            let notes = cx.spawn(async move |cx| {
                while let Some(topics) = notes.next().await {
                    pumped.update(cx, |view, cx| view.changed(&topics, cx));
                }
            });
            synced = Some(sync);
            let root = cx.new(|_| Harness {
                view,
                _notes: notes,
            });
            cx.new(|cx| base::Root::new(root, window, cx))
        })
        .unwrap()
        .into();
    (window, synced.unwrap())
}

fn rgb(colour: Rgba) -> [u8; 3] {
    let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    [channel(colour.r), channel(colour.g), channel(colour.b)]
}

/// Runs the app until the window shows exactly `count` separate bands of rows holding `colour`,
/// and returns the middle of each band's coloured pixels, in device pixels, top first.
fn wait_for_runs(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    colour: [u8; 3],
    count: usize,
    what: &str,
) -> Vec<(u32, u32)> {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(100));
        let image = cx.capture_screenshot(window).unwrap();
        let mut runs: Vec<(u32, u32, u32, u32)> = Vec::new();
        let mut open = false;
        for y in 0..image.height() {
            let xs: Vec<u32> = (0..image.width())
                .filter(|x| image.get_pixel(*x, y).0[..3] == colour)
                .collect();
            // A band is at least a few pixels wide, not a glyph's stray edge.
            if xs.len() >= 8 {
                let (left, right) = (xs[0], xs[xs.len() - 1]);
                if open {
                    let run = runs.last_mut().unwrap();
                    run.1 = y;
                    run.2 = run.2.min(left);
                    run.3 = run.3.max(right);
                } else {
                    runs.push((y, y, left, right));
                    open = true;
                }
            } else {
                open = false;
            }
        }
        if runs.len() == count {
            println!("saw {what}");
            return runs
                .into_iter()
                .map(|(top, bottom, left, right)| ((left + right) / 2, (top + bottom) / 2))
                .collect();
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "never saw {what}: {} bands of {colour:?}",
            runs.len()
        );
    }
}
