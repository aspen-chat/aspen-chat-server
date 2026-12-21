//! Drives how the panes beside a channel share the window, headlessly against a running
//! deployment, saving each state as a PNG:
//! `cargo run -p aspen_gpui --example panes -- http://127.0.0.1:21300 <directory>`.
//! The member list stands beside the channel only while the channel keeps 360 px with every pane at
//! its kept width, and is otherwise the drawer the members button opens, which leaves the reader's
//! choice of the pane as it was: a thread opened at 1100 px moves it aside and closing the thread
//! brings it back, the window widened to 1344 px has room for it beside a thread and one a pixel
//! narrower has not, a list the reader hid stays hidden through it all, and a list kept narrower
//! by its edge's keys stands beside a thread at 1300 px. With a thread's panel and the member list
//! open, at 1024, 1100 and 1344 px, the channel's header keeps its buttons whole, beside its name
//! and how many are online, never over them. While the channel is short of 360 px, the channel list
//! gives way toward its narrowest and then the thread's panel toward its, as drawn and as their
//! edges say, and the widths kept come back with the room; an edge dragged moves from where it is
//! drawn, and one dragged wider than the room allows stops, and keeps where it stopped. The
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
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use support::drive::{
    BoxOf, click, click_label, hover_newest, press, save, settle, shows_box, sign_in_at, within,
};

/// The widths the header is checked at: medium, the drivers' own, and wide.
const WIDTHS: [f32; 3] = [1024., 1100., 1344.];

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
    stepping_aside(cx, window, &directory);
    giving_way(cx, window, &directory);
    resize(cx, window, WIDTHS[1]);
    open_thread(cx, window);
    for width in WIDTHS {
        resize(cx, window, width);
        save(cx, window, &directory, &format!("header-{width}"));
        header_clear(cx, window, width);
    }
    println!(
        "the member list steps aside for the channel's room, and the header keeps its buttons clear at {WIDTHS:?} px"
    );
}

fn resize(cx: &mut HeadlessAppContext, window: AnyWindowHandle, width: f32) {
    cx.simulate_window_resize(window, size(px(width), px(720.)));
    settle(cx, window, |_| true);
}

/// Where the member list is: its pane beside the channel, its drawer, or neither.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Members {
    Beside,
    Drawer,
    Hidden,
}

fn members(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Members {
    cx.update_window(window, |_, window, _| {
        match (
            window.try_find("member-pane").is_some(),
            window.try_find("member-drawer-list").is_some(),
        ) {
            (true, false) => Members::Beside,
            (false, true) => Members::Drawer,
            (false, false) => Members::Hidden,
            (true, true) => panic!("the member list is both beside the channel and a drawer"),
        }
    })
    .unwrap()
}

/// Fails unless the member list is `expected` at `width` px, saving the window as `name`.
fn members_are(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    name: &str,
    expected: Members,
) {
    settle(cx, window, |_| true);
    save(cx, window, directory, name);
    assert_eq!(members(cx, window), expected, "the member list: {name}");
}

/// The member list stepping aside for the channel's room, and coming back with it.
fn stepping_aside(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    members_are(cx, window, directory, "aside-1100", Members::Beside);
    open_thread(cx, window);
    members_are(cx, window, directory, "aside-1100-thread", Members::Hidden);
    // Aside, the button opens the drawer, which goes as a drawer does, and leaves the pane as it
    // was chosen.
    click_label(cx, window, &tr::show_members());
    members_are(cx, window, directory, "aside-drawer", Members::Drawer);
    press(cx, window, "escape");
    members_are(
        cx,
        window,
        directory,
        "aside-drawer-closed",
        Members::Hidden,
    );
    click_label(cx, window, &tr::threads::close());
    members_are(
        cx,
        window,
        directory,
        "aside-thread-closed",
        Members::Beside,
    );
    open_thread(cx, window);
    resize(cx, window, 1344.);
    members_are(cx, window, directory, "aside-1344", Members::Beside);
    resize(cx, window, 1343.);
    members_are(cx, window, directory, "aside-1343", Members::Hidden);
    // Room coming back puts the drawer away, and brings back the pane only where it was chosen.
    click_label(cx, window, &tr::show_members());
    members_are(cx, window, directory, "aside-1343-drawer", Members::Drawer);
    resize(cx, window, 1344.);
    members_are(cx, window, directory, "aside-room-back", Members::Beside);
    click_label(cx, window, &tr::hide_members());
    members_are(cx, window, directory, "aside-hidden", Members::Hidden);
    resize(cx, window, 1100.);
    click_label(cx, window, &tr::show_members());
    members_are(
        cx,
        window,
        directory,
        "aside-hidden-drawer",
        Members::Drawer,
    );
    resize(cx, window, 1344.);
    members_are(cx, window, directory, "aside-hidden-still", Members::Hidden);
    click_label(cx, window, &tr::show_members());
    members_are(cx, window, directory, "aside-shown-again", Members::Beside);
    // Kept at its narrowest, 180 px, the list stands beside a thread at 44 px less.
    let edge = tr::layout::resize_pane(tr::layout::member_list());
    click_label(cx, window, &edge);
    press(cx, window, "home");
    resize(cx, window, 1300.);
    members_are(
        cx,
        window,
        directory,
        "aside-narrowest-1300",
        Members::Beside,
    );
    resize(cx, window, 1299.);
    members_are(
        cx,
        window,
        directory,
        "aside-narrowest-1299",
        Members::Hidden,
    );
    resize(cx, window, 1344.);
    click_label(cx, window, &edge);
    press(cx, window, "enter");
    resize(cx, window, 1343.);
    members_are(
        cx,
        window,
        directory,
        "aside-default-again",
        Members::Hidden,
    );
    click_label(cx, window, &tr::threads::close());
    members_are(cx, window, directory, "aside-done", Members::Beside);
}

/// What the edge named `pane` says its pane's width is, which is the width it is drawn at.
fn edge_width(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pane: String) -> f64 {
    let edge = tr::layout::resize_pane(pane);
    cx.update_window(window, |_, window, _| {
        window
            .find_by_label(&edge)
            .numeric_value()
            .expect("the edge's width")
    })
    .unwrap()
}

/// Fails unless at `width` px the channel list and the thread's panel are drawn `list` and
/// `thread` wide, and the channel beside them `channel`.
fn widths_are(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    name: &str,
    [list, thread, channel]: [f64; 3],
) {
    settle(cx, window, |_| true);
    save(cx, window, directory, name);
    let drawn = [
        edge_width(cx, window, tr::layout::channel_list()),
        edge_width(cx, window, tr::layout::thread_panel()),
        cx.update_window(window, |_, window, _| {
            f64::from(f32::from(
                window
                    .try_find("channel-header")
                    .expect("the header")
                    .bounds()
                    .size
                    .width,
            ))
        })
        .unwrap()
        .round(),
    ];
    assert_eq!(
        drawn,
        [list, thread, channel],
        "{name}: the channel list, the thread's panel, and the channel"
    );
}

/// Drags the edge named `pane` by `by` px, rightward where positive, and lets it go.
fn drag_edge(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pane: String, by: f32) {
    let edge = tr::layout::resize_pane(pane);
    cx.update_window(window, |_, window, cx| {
        let from = window.find_by_label(&edge).bounds().center();
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.render_frame(cx);
        let steps = (by.abs() / 4.).ceil() as usize;
        for step in 1..=steps {
            let at = point(from.x + px(by * step as f32 / steps as f32), from.y);
            window.pointer_move(at, Some(MouseButton::Left), cx);
            window.render_frame(cx);
        }
        window.pointer_up(point(from.x + px(by), from.y), MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle(cx, window, |_| true);
}

/// The channel list, then the thread's panel, giving way while the channel is short of its room.
fn giving_way(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    resize(cx, window, 1100.);
    open_thread(cx, window);
    members_are(cx, window, directory, "giving-1100", Members::Hidden);
    widths_are(cx, window, directory, "giving-1100", [292., 384., 360.]);
    resize(cx, window, 1024.);
    widths_are(cx, window, directory, "giving-1024", [216., 384., 360.]);
    resize(cx, window, 1008.);
    widths_are(cx, window, directory, "giving-1008", [200., 384., 360.]);
    resize(cx, window, 1007.);
    widths_are(cx, window, directory, "giving-1007", [200., 383., 360.]);
    resize(cx, window, 900.);
    widths_are(cx, window, directory, "giving-900", [200., 300., 336.]);
    resize(cx, window, 1344.);
    widths_are(
        cx,
        window,
        directory,
        "giving-room-back",
        [312., 384., 360.],
    );
    members_are(cx, window, directory, "giving-room-back", Members::Beside);

    // An edge moves from where it is drawn: the list's, giving 20 px at 1100 px, narrows from 292.
    resize(cx, window, 1100.);
    let list = tr::layout::resize_pane(tr::layout::channel_list());
    click_label(cx, window, &list);
    press(cx, window, "left");
    widths_are(
        cx,
        window,
        directory,
        "giving-list-narrowed",
        [276., 384., 376.],
    );
    press(cx, window, "enter");
    widths_are(
        cx,
        window,
        directory,
        "giving-list-default",
        [292., 384., 360.],
    );
    // The thread's edge dragged 40 px wider takes it from the list, which gives way further; then
    // 200 px more stops where the list is at its narrowest, and keeps the width it stopped at.
    drag_edge(cx, window, tr::layout::thread_panel(), -40.);
    widths_are(
        cx,
        window,
        directory,
        "giving-thread-dragged",
        [252., 424., 360.],
    );
    drag_edge(cx, window, tr::layout::thread_panel(), -200.);
    widths_are(
        cx,
        window,
        directory,
        "giving-thread-stopped",
        [200., 476., 360.],
    );
    resize(cx, window, 1344.);
    members_are(cx, window, directory, "giving-thread-kept", Members::Hidden);
    widths_are(
        cx,
        window,
        directory,
        "giving-thread-kept",
        [312., 476., 492.],
    );
    click_label(
        cx,
        window,
        &tr::layout::resize_pane(tr::layout::thread_panel()),
    );
    press(cx, window, "enter");
    widths_are(cx, window, directory, "giving-done", [312., 384., 360.]);
    click_label(cx, window, &tr::threads::close());
    members_are(cx, window, directory, "giving-done", Members::Beside);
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
