//! Drives how the panes beside a channel share the window, headlessly against a running
//! deployment, saving each state as a PNG:
//! `cargo run -p aspen_gpui --example panes -- http://127.0.0.1:21300 <directory>`.
//! With a thread's panel and the member list open, at 1100 and 1344 px, the channel's header
//! keeps its buttons whole, beside its name and how many are online, never over them. The
//! deployment must allow registration without an invite. A development build only, since the
//! address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use support::drive::{BoxOf, click, hover_newest, save, settle, shows_box, sign_in_at, within};

/// The widths the header is checked at: the drivers' own, and wide.
const WIDTHS: [f32; 2] = [1100., 1344.];

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    support::seed_community(&io, &origin, &name, &other);

    let mut cx = support::drive::app();
    let cx = &mut cx;
    let window = sign_in_at(cx, &io, &origin, &name, size(px(WIDTHS[1]), px(720.)));
    settle(cx, window, |window| shows_box(window, "general"));
    open_thread(cx, window);
    for width in WIDTHS {
        cx.simulate_window_resize(window, size(px(width), px(720.)));
        settle(cx, window, |_| true);
        save(cx, window, &directory, &format!("header-{width}"));
        header_clear(cx, window, width);
    }
    println!("the header keeps its buttons clear at {WIDTHS:?} px");
}

/// Opens a new thread on general's newest message, beside the channel.
fn open_thread(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    hover_newest(cx, window, "general");
    cx.update_window(window, |_, window, cx| {
        let start = window
            .find_all_by_label(&tr::threads::reply_in_thread())
            .into_iter()
            .find(|button| within(button, "message-actions"))
            .expect("Reply in thread among the message's actions");
        click(window, &start, cx);
    })
    .unwrap();
    settle(cx, window, |window| shows_box(window, BoxOf::Thread));
}

/// Fails unless the channel header's buttons lie whole within the channel's column, and the
/// channel's name and count lie within the room left of them, the count on the name's line or out
/// of sight below it.
fn header_clear(cx: &mut HeadlessAppContext, window: AnyWindowHandle, width: f32) {
    cx.update_window(window, |_, window, _| {
        let bounds = |id: &'static str| {
            window
                .try_find(id)
                .unwrap_or_else(|| panic!("no {id} at {width} px"))
                .bounds()
        };
        let (main, title, buttons, heading) = (
            bounds("channel-header"),
            bounds("channel-title"),
            bounds("channel-buttons"),
            bounds("channel-heading"),
        );
        assert!(
            buttons.left() >= main.left() && buttons.right() <= main.right(),
            "at {width} px the header's buttons {buttons:?} are cut by the channel's column {main:?}"
        );
        assert!(
            title.right() <= buttons.left(),
            "at {width} px the title {title:?} reaches under the buttons {buttons:?}"
        );
        assert!(
            heading.right() <= title.right(),
            "at {width} px the name {heading:?} reaches past its room {title:?}"
        );
        if let Some(online) = window.try_find("channel-online").map(|it| it.bounds())
            && online.top() < title.bottom()
        {
            assert!(
                online.right() <= title.right(),
                "at {width} px the count {online:?} is drawn past its room {title:?}"
            );
        }
    })
    .unwrap();
}
