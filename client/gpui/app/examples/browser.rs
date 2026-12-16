//! Drives a page in the desktop's browser view headlessly and saves what it shows: the page's
//! frames arrive and are painted, a click, typing, and a key reach it, the view draws at a new
//! size, a mail is drawn without running its script, the helper ends once the last view has been
//! closed a while, and a missing helper is said to be missing:
//! `cargo build -p aspen-browser && cargo run -p aspen_gpui --example browser -- <directory>`.
//! The helper is `ASPEN_BROWSER`, or the one cargo built beside this example's directory. Linux
//! only, since it finds the helper's process in `/proc`.

#[path = "support/pages.rs"]
mod pages;
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is little"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_gpui::embed::{self, BrowserView};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use support::drive::{linger, save, settle};

/// Red until pressed, then green with its field focused; yellow once "hi" is typed there, and
/// blue on Escape.
const PAGE: &str = "<!doctype html><style>html,body{margin:0;height:100%;background:red}\
input{position:absolute;left:0;top:0;width:8px;height:8px;opacity:0.01}</style>
<input id=field>
<script>
const field = document.getElementById('field');
document.addEventListener('mousedown', () => {
  document.body.style.background = 'green';
  setTimeout(() => field.focus());
});
field.addEventListener('input', () => {
  if (field.value === 'hi') document.body.style.background = 'yellow';
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') document.body.style.background = 'blue';
});
</script>";

/// A mail filling its frame in magenta, with a script that would turn it red if it ran.
const MAIL: &str = "<div id=mail style=\"position:fixed;inset:0;background:#f0f\"></div>\
<script>document.getElementById('mail').style.background = 'red';</script>";

/// Where the view sits in the window.
const AT: Pixels = px(20.);

struct Harness {
    view: Option<Entity<BrowserView>>,
    size: Size<Pixels>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(white()).p(AT).children(
            self.view
                .clone()
                .map(|view| div().w(self.size.width).h(self.size.height).child(view)),
        )
    }
}

fn main() {
    let directory = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("the directory to save screens in"),
    );
    std::fs::create_dir_all(&directory).unwrap();
    pages::use_built_helper();
    let page = pages::serve(PAGE);

    let mut cx = support::drive::app();
    let (window, harness) = open(&mut cx, &page);
    // The screenshot is in device pixels.
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();
    let pixel = |at: Pixels| (f32::from(at) * scale) as u32;
    let centre =
        |size: Size<Pixels>| point(pixel(AT + size.width / 2.), pixel(AT + size.height / 2.));
    let first = size(px(480.), px(270.));

    wait_for(
        &mut cx,
        window,
        centre(first),
        [255, 0, 0],
        "the page's first frame",
    );
    save(&mut cx, window, &directory, "browser-page");

    cx.update_window(window, |_, window, cx| {
        let at = point(AT + first.width / 2., AT + first.height / 2.);
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    wait_for(
        &mut cx,
        window,
        centre(first),
        [0, 128, 0],
        "the page pressed",
    );
    save(&mut cx, window, &directory, "browser-pressed");
    // The page focuses its field a moment after the press.
    linger(&mut cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, cx| window.input("hi", cx))
        .unwrap();
    wait_for(
        &mut cx,
        window,
        centre(first),
        [255, 255, 0],
        "the page typed into",
    );
    save(&mut cx, window, &directory, "browser-typed");

    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_for(
        &mut cx,
        window,
        centre(first),
        [0, 0, 255],
        "the page's key",
    );

    let second = size(px(240.), px(135.));
    cx.update(|cx| {
        harness.update(cx, |harness, cx| {
            harness.size = second;
            cx.notify();
        })
    });
    wait_for(
        &mut cx,
        window,
        centre(second),
        [0, 0, 255],
        "the page resized",
    );
    let outside = point(
        pixel(AT + second.width + px(20.)),
        pixel(AT + second.height + px(20.)),
    );
    let image = cx.capture_screenshot(window).unwrap();
    assert_eq!(
        image.get_pixel(outside.x, outside.y).0[..3],
        [255, 255, 255],
        "the old, larger frame is not drawn past the view"
    );
    save(&mut cx, window, &directory, "browser-resized");

    // A mail is written into a frame that runs nothing: its markup is drawn, and its script,
    // which would turn it red, never runs.
    cx.update(|cx| {
        let mail = embed::mail(MAIL.into(), "A mail".into(), cx);
        harness.update(cx, |harness, cx| {
            harness.view = Some(mail);
            cx.notify();
        })
    });
    wait_for(
        &mut cx,
        window,
        centre(second),
        [255, 0, 255],
        "the mail drawn",
    );
    linger(&mut cx, window, Duration::from_millis(500));
    let image = cx.capture_screenshot(window).unwrap();
    let at = centre(second);
    assert_eq!(
        image.get_pixel(at.x, at.y).0[..3],
        [255, 0, 255],
        "the mail's script ran"
    );
    save(&mut cx, window, &directory, "browser-mail");

    assert!(helper_running(), "the helper runs while a view is open");
    cx.update(|cx| {
        harness.update(cx, |harness, cx| {
            harness.view = None;
            cx.notify();
        })
    });
    linger(&mut cx, window, Duration::from_millis(100));
    cx.advance_clock(Duration::from_secs(30));
    linger(&mut cx, window, Duration::from_secs(1));
    assert!(
        helper_running(),
        "the helper stays a while after its last view closes"
    );
    cx.advance_clock(Duration::from_secs(40));
    let started = Instant::now();
    while helper_running() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the helper did not end once idle"
        );
        cx.advance_clock(Duration::from_secs(5));
        linger(&mut cx, window, Duration::from_millis(200));
    }
    println!("the helper ended once idle");

    // A fresh app whose helper is missing says so, and offers the system's browser.
    // SAFETY: the threads this process has started read no environment.
    unsafe { std::env::set_var("ASPEN_BROWSER", "/nonexistent/aspen-browser") };
    let mut cx = support::drive::app();
    let (window, _) = open(&mut cx, &page);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::embed::open_in_browser())
            .is_some()
    });
    save(&mut cx, window, &directory, "browser-missing");
}

fn open(cx: &mut HeadlessAppContext, page: &str) -> (AnyWindowHandle, Entity<Harness>) {
    let mut harness = None;
    let window = cx
        .open_window(size(px(640.), px(400.)), |window, cx| {
            let view = embed::player(
                page.to_owned(),
                "A test page".to_owned(),
                Some(page.to_owned()),
                cx,
            );
            let root = cx.new(|_| Harness {
                view: Some(view),
                size: size(px(480.), px(270.)),
            });
            harness = Some(root.clone());
            cx.new(|cx| base::Root::new(root, window, cx))
        })
        .unwrap()
        .into();
    (window, harness.unwrap())
}

/// Runs the app until the window's pixel at `at` is `colour`.
fn wait_for(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    at: Point<u32>,
    colour: [u8; 3],
    what: &str,
) {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(50));
        let image = cx.capture_screenshot(window).unwrap();
        let pixel = image.get_pixel(at.x, at.y).0;
        if pixel[..3] == colour {
            println!("saw {what}");
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "never saw {what}: the pixel is {pixel:?}"
        );
    }
}

/// Whether a helper this process started is running.
fn helper_running() -> bool {
    let us = std::process::id().to_string();
    std::fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            return false;
        };
        let field = |name: &str| {
            status
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .map(str::trim)
        };
        field("Name:") == Some("aspen-browser") && field("PPid:") == Some(us.as_str())
    })
}
