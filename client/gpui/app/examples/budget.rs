//! Holds the message list to its budgets headlessly against a running deployment, in an optimised
//! build, which is what people run:
//! `cargo run --release -p aspen_gpui --features loopback-http --example budget --
//! http://127.0.0.1:19500 <directory>`, the feature letting an optimised build speak to a
//! deployment without TLS on this machine. Fails when input ever waited longer than [`INPUT_DELAY`]
//! (from its arrival to the end of the frame that handles it) while a channel opens, its pages land
//! as it is read back and down again, the line saying a page is on its way comes and goes, or focus
//! moves from row to row: through short lines, and through long Markdown, tables, and pictures,
//! each with and without assistive technology reading the window; and while the rich messages in
//! view are selected, which draws their selected lines twice, as the wheel turns, and while a long
//! draft is selected a held key at a time, each beside the same without a selection. Fails too when
//! 300 short messages hold more memory than [`ROWS_MEMORY`] over a channel holding none. Saves a
//! screen in the directory of where a wait stuck. The deployment must allow registration without an
//! invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;

use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, MessageId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::drive::{
    channel_row, in_view, linger, open_channel, press, save, settle, sign_in, wheel,
};
use support::{Posted, new_channel, posting};

/// The longest input may wait (the TypeScript client's bar: a long task, 50 ms).
const INPUT_DELAY: Duration = Duration::from_millis(50);
/// What 300 short messages may add to the process's anonymous memory over an empty channel: 20 KiB
/// a message. They add about 2 MiB, their records, parsed text, and the few rows laid out; the
/// allocator's arenas and the glyphs met first vary it by half a MiB from run to run. Laying every
/// row out, or holding each one's shaped lines, costs several times the limit.
const ROWS_MEMORY: u64 = 6 << 20;

/// How many messages the channels read back hold: past the store's window of 300, so reading back
/// to the first drops the newest and reading down again reads them anew.
const MESSAGES: usize = 420;
/// How many the channel whose memory is measured holds: a whole window.
const WINDOW: usize = 300;
/// How often input arrives: a wheel or a held key on a display of 120 Hz.
const EVERY: Duration = Duration::from_millis(8);
/// What one turn of the wheel moves the list by.
const NOTCH: f32 = 160.;
/// A line of a long draft, as written.
const DRAFT: &str =
    "A draft long enough to wrap across the box, its words selected a key at a time; ";

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("the budgets are an optimised build's: run this with --release");
        std::process::exit(1);
    }
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    // Each channel is written by someone else, since the deployment bounds how often one person
    // posts anywhere.
    let others = [(); 2].map(|()| support::register(&io, &origin));
    let owner = support::signed_in(&io, &origin, &name);
    let community =
        support::shared_community(&owner, &support::signed_in(&io, &origin, &others[0]));
    support::join(
        &owner,
        &support::signed_in(&io, &origin, &others[1]),
        &community,
    );
    let channel = |label: &str| new_channel(&owner, community.id, label);
    let empty = channel("empty");
    let warming = posting(&origin, &others[0], channel("warming"), 40, short);
    let window_full = posting(&origin, &others[0], channel("window"), WINDOW, short);
    let lines = posting(&origin, &others[1], channel("lines"), MESSAGES, short);
    let rich = posting(&origin, &name, channel("rich"), MESSAGES, varied);
    let [warming, window_full, lines, rich] = [warming, window_full, lines, rich]
        .map(|posting| posting.join().expect("the channel's messages were posted"));

    // Read, so each opens at its newest message rather than at the first unread.
    for seeded in [&warming, &window_full, &lines, &rich] {
        let position = support::request(json!({ "lastRead": seeded.newest() }));
        block_on(owner.call(operations::put_read_state(&seeded.channel, &position)))
            .expect("reading the channel");
    }

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let mut failures = Vec::new();
    failures.extend(memory(&mut cx, window, &warming, empty, &window_full));

    // As the app runs: motion as it is, and a window drawn when a frame is asked of it.
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
    cx.draw_on_frames();
    for read_aloud in [false, true] {
        if read_aloud {
            listen(&mut cx, window);
        }
        for (what, seeded) in [("short lines", &lines), ("rich messages", &rich)] {
            let what = if read_aloud {
                format!("{what}, read aloud")
            } else {
                what.to_owned()
            };
            let mut meter = Meter::new(&mut cx, window);
            meter.open(seeded);
            failures.extend(meter.judged(&format!("{what}: opening the channel")));
            meter.read(seeded.first(), NOTCH);
            failures.extend(meter.judged(&format!("{what}: reading back")));
            meter.read(seeded.newest(), -NOTCH);
            failures.extend(meter.judged(&format!("{what}: reading down again")));
            meter.move_focus();
            failures.extend(meter.judged(&format!("{what}: moving focus")));
            // Away, so the next pass opens the channel anew.
            open_channel(&mut cx, window, empty);
            linger(&mut cx, window, Duration::from_millis(300));
        }
    }
    // Selected text is drawn, its ground over it, and drawn again in the selection's ink within
    // the ground: the rich messages in view selected as the wheel turns, and a long draft
    // selected a key at a time, each beside the same with nothing selected.
    for selected in [false, true] {
        let what = if selected {
            "selected"
        } else {
            "nothing selected"
        };
        let mut meter = Meter::new(&mut cx, window);
        meter.open(&rich);
        if selected {
            meter.select_shown();
        }
        meter.turn_wheel(60);
        failures.extend(meter.judged(&format!("rich messages, {what}: turning the wheel")));
        open_channel(&mut cx, window, empty);
        linger(&mut cx, window, Duration::from_millis(300));
    }
    open_channel(&mut cx, window, lines.channel);
    settle(&mut cx, window, |window| {
        support::drive::shows_box(window, "lines")
    });
    support::drive::click_box(&mut cx, window, "lines");
    support::drive::paste(&mut cx, window, &DRAFT.repeat(12));
    for selected in [false, true] {
        let what = if selected {
            "selected"
        } else {
            "nothing selected"
        };
        let key = if selected { "shift-left" } else { "left" };
        let mut meter = Meter::new(&mut cx, window);
        meter.hold(key, 400);
        failures.extend(meter.judged(&format!("a long draft, {what}: a held {key}")));
        press(&mut cx, window, "end");
    }
    if !failures.is_empty() {
        eprintln!("over budget:\n{}", failures.join("\n"));
        std::process::exit(1);
    }
}

fn short(n: usize, _: &Client, _: &Io) -> serde_json::Value {
    json!({ "content": format!("Message {n} of the history.") })
}

/// What costs a row the most to draw: long Markdown of every kind, a tall table, a long block of
/// code, pictures, and paragraphs in several scripts.
fn varied(n: usize, owner: &Client, io: &Io) -> serde_json::Value {
    let paragraph = "The quick brown fox jumps over **the lazy dog** and back, again and *again*, \
                     past `inline code`, a ||spoiler||, and ~~what was struck~~, until it rests. ";
    let content = match n % 6 {
        0 => format!(
            "# Release {n}\n\n{}\n\n> A quote, over lines.\n> And more of it.\n\n## What changed\n\n{}\n\n{}",
            paragraph.repeat(4),
            (1..=12)
                .map(|at| format!("- item {at}: **bold**, `code`, and some words after it\n"))
                .collect::<String>(),
            paragraph.repeat(5),
        ),
        1 => format!(
            "| Check | Result | Took | By | Note |\n| --- | :---: | ---: | --- | --- |\n{}",
            (1..=24)
                .map(|at| format!(
                    "| check {at} | **passed** | {at}.{n} s | `ci` | nothing to say |\n"
                ))
                .collect::<String>()
        ),
        2 => format!(
            "```rust\n{}```",
            (1..=40)
                .map(|at| format!(
                    "fn line_{at}(value: u32) -> Option<u32> {{ value.checked_add({n}) }} // {at}\n"
                ))
                .collect::<String>()
        ),
        // A picture as often as the deployment lets one person upload.
        3 if n % 18 == 3 => {
            let shade = u8::try_from(n % 256).unwrap();
            let picture = support::upload(
                owner,
                io,
                support::picture(1200, 900, ImageFormat::Png, [shade, 90, 255 - shade]),
                &format!("picture-{n}.png"),
                "image/png",
                json!({}),
            );
            return json!({ "content": format!("Picture {n}."), "attachments": [picture] });
        }
        4 => format!(
            "{n} {}\n\n{}\n\n{}",
            "مرحبا بكم في القناة، هذه رسالة طويلة تلتف على أسطر عدة. ".repeat(8),
            "你好，世界。今天的会议在三点，请大家准时参加。".repeat(10),
            "สวัสดีทุกคน วันนี้เรามีประชุมตอนบ่ายสามโมง ".repeat(6),
        ),
        _ => format!("{n} {}", paragraph.repeat(14)),
    };
    json!({ "content": content })
}

/// What a window's worth of short messages adds to memory over a channel with none, as a
/// failure when it is over [`ROWS_MEMORY`].
fn memory(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    warming: &Posted,
    empty: ChannelId,
    full: &Posted,
) -> Option<String> {
    // The fonts, glyphs, and icons a list of messages draws with are in memory before the
    // measure, from another channel's newest messages.
    open_channel(cx, window, warming.channel);
    awaited(cx, window, "the first lines", |window| {
        in_view(window, warming.newest())
    });
    open_channel(cx, window, empty);
    linger(cx, window, Duration::from_secs(1));
    let before = anonymous_memory()?;
    open_channel(cx, window, full.channel);
    awaited(cx, window, "the whole window", |window| {
        in_view(window, full.newest())
    });
    let mut strokes = 0;
    while !cx
        .update_window(window, |_, window, _| in_view(window, full.first()))
        .unwrap()
    {
        cx.update_window(window, |_, window, cx| {
            let wheel = wheel(window, 3. * NOTCH);
            window.dispatch_event(wheel, cx);
        })
        .unwrap();
        linger(cx, window, Duration::from_millis(40));
        strokes += 1;
        assert!(
            strokes < 2000,
            "reading back never reached the first message"
        );
    }
    linger(cx, window, Duration::from_secs(1));
    let added = anonymous_memory()?.saturating_sub(before);
    println!(
        "memory: {WINDOW} short messages add {:.1} MiB to {:.1} MiB",
        added as f64 / f64::from(1 << 20),
        before as f64 / f64::from(1 << 20),
    );
    (added > ROWS_MEMORY).then(|| {
        format!(
            "{WINDOW} short messages add {} KiB of memory, over {} KiB",
            added >> 10,
            ROWS_MEMORY >> 10
        )
    })
}

/// The process's anonymous memory, once the allocator has given back what it holds free; `None`
/// where the system does not say.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn anonymous_memory() -> Option<u64> {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: glibc's own function, which takes a count of bytes and touches only free memory.
    unsafe { malloc_trim(0) };
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let held = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"))?;
    let kib: u64 = held.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kib << 10)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn anonymous_memory() -> Option<u64> {
    println!("left out: memory, which this driver reads on Linux alone");
    None
}

/// Has assistive technology read the window, so each frame writes its tree as well.
fn listen(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let listening = cx
        .update_window(window, |_, window, _| {
            window.attach_a11y_adapter(|callbacks| {
                std::thread::spawn(move || {
                    let _ = (callbacks.activation)();
                    // Kept for as long as the window, so the adapter never reads as gone.
                    std::mem::forget(callbacks.deactivation);
                });
                Box::new(|_| {})
            })
        })
        .unwrap();
    assert!(listening, "the window hands its tree to an adapter");
    settle(cx, window, |window| window.is_a11y_active());
}

/// Runs the app turn by turn as a platform's loop does ([`HeadlessAppContext::turn`]) with input
/// arriving every [`EVERY`], and keeps how long each waited.
struct Meter<'a> {
    cx: &'a mut HeadlessAppContext,
    window: AnyWindowHandle,
    /// The frame the last turn drew.
    frame: Duration,
    /// When the last turn began.
    began: Instant,
    waits: Vec<Wait>,
    /// How many times the line saying a page is on its way came, and whether it is drawn.
    loadings: usize,
    loading: bool,
}

/// How long one input waited, and on what.
struct Wait {
    whole: Duration,
    /// The frame being drawn as it arrived.
    frame: Duration,
    turn: Turn,
}

impl<'a> Meter<'a> {
    fn new(cx: &'a mut HeadlessAppContext, window: AnyWindowHandle) -> Self {
        Meter {
            cx,
            window,
            frame: Duration::ZERO,
            began: Instant::now(),
            waits: Vec::new(),
            loadings: 0,
            loading: false,
        }
    }

    /// A turn handling `input`, taken to have arrived at the worst moment: just after the last
    /// turn looked at its events, so it waited out the frame that turn drew, the tasks that were
    /// ready after it, and its own handling and frame.
    fn turn(&mut self, input: PlatformInput) {
        if let Some(rest) = EVERY.checked_sub(self.began.elapsed()) {
            std::thread::sleep(rest);
        }
        let elapsed = self.began.elapsed();
        self.began = Instant::now();
        let turn = self
            .cx
            .turn(self.window, elapsed, vec![input], held)
            .unwrap();
        self.waits.push(Wait {
            whole: self.frame + turn.tasks + turn.input + turn.frame,
            frame: self.frame,
            turn,
        });
        self.frame = turn.frame;
        let loading = self.seen(|window| {
            window.try_find("older-loading").is_some() || window.try_find("newer-loading").is_some()
        });
        self.loadings += usize::from(loading && !self.loading);
        self.loading = loading;
    }

    fn seen<T>(&mut self, look: impl FnOnce(&Window) -> T) -> T {
        self.cx
            .update_window(self.window, |_, window, _| look(window))
            .unwrap()
    }

    /// Opens the channel from the channel list, then moves the pointer over the window until its
    /// newest message is drawn.
    fn open(&mut self, seeded: &Posted) {
        let row = channel_row(seeded.channel);
        awaited(self.cx, self.window, "the channel list", |window| {
            !window.find_all(row.clone()).is_empty()
        });
        let position = self.seen(|window| window.find(row).bounds().center());
        let button = MouseButton::Left;
        for input in [
            MouseMoveEvent {
                position,
                ..Default::default()
            }
            .to_platform_input(),
            MouseDownEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            MouseUpEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        ] {
            self.turn(input);
        }
        let mut turns = 0;
        while !self.seen(|window| in_view(window, seeded.newest())) {
            let x = 400. + (turns % 200) as f32;
            self.turn(
                MouseMoveEvent {
                    position: point(px(x), px(300.)),
                    ..Default::default()
                }
                .to_platform_input(),
            );
            turns += 1;
            assert!(turns < 5000, "the channel never showed its newest message");
        }
    }

    /// Turns the wheel by `step` each time until `message` is drawn, pages landing on the way.
    fn read(&mut self, message: MessageId, step: f32) {
        let mut turns = 0;
        while !self.seen(|window| in_view(window, message)) {
            let wheel = self.seen(|window| wheel(window, step));
            self.turn(wheel);
            turns += 1;
            assert!(turns < 20_000, "reading never reached {message}");
        }
        assert!(
            self.loadings > 0,
            "a page was read while the list was, and said so"
        );
    }

    /// Selects the text of every message in view, by a press at the top of the list and a drag to
    /// its foot.
    fn select_shown(&mut self) {
        let list = self.seen(|window| window.find("messages").bounds());
        let from = point(list.left() + px(80.), list.top() + px(8.));
        let to = point(list.right() - px(40.), list.bottom() - px(8.));
        let button = MouseButton::Left;
        self.turn(
            MouseMoveEvent {
                position: from,
                ..Default::default()
            }
            .to_platform_input(),
        );
        self.turn(
            MouseDownEvent {
                button,
                position: from,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        );
        for step in 1..=20 {
            let position = from + (to - from) * (step as f32 / 20.);
            self.turn(
                MouseMoveEvent {
                    position,
                    pressed_button: Some(button),
                    ..Default::default()
                }
                .to_platform_input(),
            );
        }
        self.turn(
            MouseUpEvent {
                button,
                position: to,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        );
        // The drag is not what is measured.
        self.waits.clear();
        self.frame = Duration::ZERO;
    }

    /// Turns the wheel `notches` times up and as many down.
    fn turn_wheel(&mut self, notches: usize) {
        for step in [NOTCH, -NOTCH] {
            for _ in 0..notches {
                let wheel = self.seen(|window| wheel(window, step));
                self.turn(wheel);
            }
        }
    }

    /// Holds `key` for `presses` presses where the focus is.
    fn hold(&mut self, key: &'static str, presses: usize) {
        for _ in 0..presses {
            self.turn(
                KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: true,
                    prefer_character_input: false,
                }
                .to_platform_input(),
            );
        }
    }

    /// Moves focus up a hundred rows and down again, a held key's, from the message box.
    fn move_focus(&mut self) {
        let mut presses = 0;
        // A row can read as focused with focus in something it holds, where Up does not move
        // between rows.
        loop {
            press(self.cx, self.window, "shift-tab");
            presses += 1;
            assert!(presses < 60, "Shift+Tab never reached a row");
            let Some(row) = self.seen(focused_row) else {
                continue;
            };
            press(self.cx, self.window, "up");
            if self.seen(focused_row).is_some_and(|above| above != row) {
                break;
            }
        }
        self.frame = Duration::ZERO;
        let started = self.seen(focused_row);
        for key in ["up", "down"] {
            for _ in 0..100 {
                self.turn(
                    KeyDownEvent {
                        keystroke: Keystroke::parse(key).unwrap(),
                        is_held: true,
                        prefer_character_input: false,
                    }
                    .to_platform_input(),
                );
            }
            let reached = self.seen(focused_row);
            assert!(reached.is_some(), "focus left the rows");
            assert_eq!(
                reached == started,
                key == "down",
                "a hundred presses up moved focus to another row, and as many down back"
            );
        }
    }

    /// Says what was measured since last asked, and which of it is over budget.
    fn judged(&mut self, what: &str) -> Option<String> {
        let mut waits = std::mem::take(&mut self.waits);
        let loadings = std::mem::take(&mut self.loadings);
        waits.sort_by_key(|wait| wait.whole);
        let ms = |duration: Duration| duration.as_secs_f64() * 1000.;
        let at = |of: f64| ms(waits[((waits.len() - 1) as f64 * of) as usize].whole);
        let worst = waits.last().expect("input arrived");
        let mut frames: Vec<Duration> = waits.iter().map(|wait| wait.turn.frame).collect();
        frames.sort();
        println!(
            "{what}: frames drawn in {:.2} ms at the median",
            ms(frames[frames.len() / 2])
        );
        println!(
            "{what}: {} inputs, {loadings} pages announced; waited {:.1} ms at the median, {:.1} \
             at the 99th of a hundred, {:.1} at worst (the frame before {:.1}, tasks {:.1}, \
             handling {:.1}, its frame {:.1})",
            waits.len(),
            at(0.5),
            at(0.99),
            ms(worst.whole),
            ms(worst.frame),
            ms(worst.turn.tasks),
            ms(worst.turn.input),
            ms(worst.turn.frame),
        );
        let over = waits.iter().filter(|wait| wait.whole > INPUT_DELAY).count();
        (over > 0).then(|| {
            format!(
                "{what}: {over} inputs of {} waited past {} ms, {:.1} at worst",
                waits.len(),
                INPUT_DELAY.as_millis(),
                ms(worst.whole)
            )
        })
    }
}

/// The time that has passed for this thread: the wall's, less what the scheduler kept it waiting
/// for a processor other programs were using, which is none of the app's doing. The wall's alone
/// where the system does not say.
fn held() -> Duration {
    thread_local!(static STARTED: Instant = Instant::now());
    let waited = || {
        std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|read| read.split_ascii_whitespace().nth(1)?.parse().ok())
            .map_or(Duration::ZERO, Duration::from_nanos)
    };
    // Read again where the thread was kept waiting between the two readings.
    let mut before = waited();
    loop {
        let wall = STARTED.with(Instant::elapsed);
        let after = waited();
        if after == before {
            return wall.saturating_sub(after);
        }
        before = after;
    }
}

/// Waits as `settle` does for `done`, saving a screen of where the wait stuck before failing.
fn awaited(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    let mut ready = false;
    settle(cx, window, |window| {
        ready = done(window);
        ready || started.elapsed() > Duration::from_secs(45)
    });
    if !ready {
        let directory = std::env::args().nth(2).expect("the second argument");
        save(cx, window, Path::new(&directory), "stuck");
        panic!("{what} never came");
    }
}

/// The id of the message row focus is on, where it is on a row itself rather than on something in
/// one.
fn focused_row(window: &Window) -> Option<ElementId> {
    let focused = window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .max_by_key(|element| element.path().len())?;
    let id = focused.path().last()?.clone();
    matches!(&id, ElementId::Name(name) if name.starts_with("message-message-id-")).then_some(id)
}
