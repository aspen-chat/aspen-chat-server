//! Drives touch-only (`layout::touch_only`) headlessly against a running deployment, the platform
//! saying which pointers are attached as a device's does (`HeadlessAppContext::set_pointers`):
//! `cargo run -p aspen_gpui --example touch_only -- http://127.0.0.1:20420 <directory>`.
//!
//! - A wide window with only a touchscreen is touch-only, so Settings fills it edge to edge.
//! - A mouse plugged in while Settings is open gives it its margins at once, and taking the mouse
//!   away fills the window again.
//! - A narrow window with a mouse and a touchscreen is not touch-only: Settings keeps its margins,
//!   until the mouse is taken away.
//!
//! The deployment must allow registration without an invite. Saves a screen of each state.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use support::drive::{
    click_label, dialog_surface, press, reveal, save, settle_on, sign_in, sign_in_at,
};

const FINGER: Pointers = Pointers {
    fine: false,
    coarse: true,
};
const FINGER_AND_MOUSE: Pointers = Pointers {
    fine: true,
    coarse: true,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let mut cx = support::drive::app();

    cx.set_pointers(FINGER);
    let wide = sign_in_at(&mut cx, &io, &origin, &name, size(px(1280.), px(800.)));
    open_settings(&mut cx, wide);
    fills(&mut cx, wide, true, &directory, "wide-finger");
    cx.set_pointers(FINGER_AND_MOUSE);
    fills(&mut cx, wide, false, &directory, "wide-mouse-plugged-in");
    cx.set_pointers(FINGER);
    fills(&mut cx, wide, true, &directory, "wide-mouse-taken-away");
    press(&mut cx, wide, "escape");
    println!(
        "a wide window with only a finger is touch-only, and follows a mouse coming and going"
    );

    // A window this narrow shows Settings' button only beside no conversation, so it narrows
    // once Settings are open.
    cx.set_pointers(FINGER_AND_MOUSE);
    let narrow = sign_in(&mut cx, &io, &origin, &name);
    open_settings(&mut cx, narrow);
    cx.simulate_window_resize(narrow, size(px(390.), px(844.)));
    fills(&mut cx, narrow, false, &directory, "narrow-mouse");
    cx.set_pointers(FINGER);
    fills(&mut cx, narrow, true, &directory, "narrow-mouse-taken-away");
    println!("a narrow window with a mouse is not touch-only, until the mouse is taken away");
    println!("touch_only: every check passed");
}

fn open_settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let settings = tr::settings::title();
    settle_on(cx, window, "the home", |window| {
        window.try_find_by_label(&settings).is_some()
    });
    reveal(cx, window, &settings);
    click_label(cx, window, &settings);
    settle_on(cx, window, "Settings", |window| {
        dialog_surface(window).is_some()
    });
}

/// Waits for Settings to fill the window edge to edge (`filled`), or to keep a margin on each
/// side, and saves a screen of it as `name`.
fn fills(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    filled: bool,
    directory: &Path,
    name: &str,
) {
    let what = if filled {
        "Settings filling the window"
    } else {
        "Settings within margins"
    };
    settle_on(cx, window, what, |window| {
        let whole = window.viewport_size();
        dialog_surface(window).is_some_and(|surface| {
            let bounds = surface.bounds();
            let edge_to_edge = bounds.left() <= px(0.) && bounds.right() >= whole.width;
            let margins = bounds.left() > px(0.) && bounds.right() < whole.width;
            if filled { edge_to_edge } else { margins }
        })
    });
    save(cx, window, directory, name);
}
