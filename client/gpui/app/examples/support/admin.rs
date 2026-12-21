//! What the dashboard's drivers share (`dashboard.rs`, `dashboard2.rs`): waiting for what the
//! dashboard draws and pressing it, the accounts they act as, and the deployment's operator
//! command, which grants an account the deployment's top role.

use super::drive::{click_label, find_with_role, linger, reveal_where, save, within};
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::UserId;
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

/// Where the screens are saved, and the screen of a wait that times out.
pub static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Wide enough for the dashboard's tables beside its rail of tabs.
pub const WINDOW: Size<Pixels> = size(px(1440.), px(900.));

/// The moderation permissions `admin grant`'s Administrator role leaves out, which the
/// directories' actions and the moderation log's entries need.
pub const MODERATION: [&str; 5] = [
    "moderateCommunities",
    "reviewReports",
    "removeContent",
    "banUsers",
    "messageAnyUser",
];

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times
/// out saves the screen as `failed.png` and names every label drawn, to show where it stopped.
pub fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .find_all_by_role(Role::Button)
                        .into_iter()
                        .chain(window.find_all_by_role(Role::Link))
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("the screen never showed {what}; it shows {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until something labelled `label` is drawn, one thing or several.
pub fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

/// Waits until something labelled `label` is drawn, then clicks it.
pub fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    shows(cx, window, label);
    click_label(cx, window, label);
}

/// Waits until the one element labelled `label` with `role` is drawn, then clicks it.
pub fn press_role(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, role: Role) {
    settle(cx, window, label, |window| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|element| element.role() == Some(role))
    });
    cx.update_window(window, |_, window, cx| {
        let element = find_with_role(window, label, role);
        super::drive::click(window, &element, cx);
    })
    .unwrap();
}

/// The rail's way to the dashboard, if it is drawn. It is known by its id, since its name grows
/// the count of reports waiting once that has loaded.
pub fn dashboard_entry(window: &Window) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .find(|link| within(link, "rail-admin"))
}

/// Opens the dashboard from the rail.
pub fn open_dashboard(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, "the rail's way to the dashboard", |window| {
        dashboard_entry(window).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let entry = dashboard_entry(window).expect("the rail's way to the dashboard");
        super::drive::click(window, &entry, cx);
    })
    .unwrap();
    shows(cx, window, &tr::admin::tabs());
}

/// The dashboard's open tab, which scrolls: the largest scroller inside it, since a tab may
/// scroll parts of itself too.
pub fn content_scroller(window: &mut Window) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::ScrollView)
        .into_iter()
        .filter(|element| within(element, "admin-content"))
        .max_by(|a, b| {
            let area = |element: &ElementSnapshot| {
                f32::from(element.bounds().size.width) * f32::from(element.bounds().size.height)
            };
            area(a).total_cmp(&area(b))
        })
}

/// Waits until an element labelled `label` is drawn inside the element named `container`,
/// scrolls the tab to it, then clicks it, where others elsewhere share the label.
pub fn press_within(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    container: &str,
) {
    let inside = |window: &Window| {
        window
            .find_all_by_label(label)
            .into_iter()
            .find(|element| within(element, container))
    };
    settle(cx, window, label, |window| inside(window).is_some());
    // What an earlier press said drops in over the top of the pane, where the next control may be.
    super::drive::clear_toasts(cx, window);
    reveal_where(cx, window, label, inside, content_scroller);
    cx.update_window(window, |_, window, cx| {
        let element = inside(window).unwrap();
        super::drive::click(window, &element, cx);
    })
    .unwrap();
}

/// Lets the search's pause after typing pass, which runs on the executor's clock, standing still
/// here, and waits for the read it starts.
pub fn searched(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.advance_clock(Duration::from_millis(
        aspen_client_core::admin::SEARCH_DELAY_MS + 50,
    ));
    linger(cx, window, Duration::from_millis(300));
}

/// Someone the drive acts as, signed in apart from the window for its own requests.
pub struct Person {
    pub name: String,
    pub id: UserId,
    pub client: Client,
}

impl Person {
    pub fn new(io: &Io, origin: &str) -> Person {
        let name = super::register(io, origin);
        let client = super::signed_in(io, origin, &name);
        let id = block_on(client.call(operations::get_user(&"@me".to_owned())))
            .expect("reading oneself")
            .id;
        Person { name, id, client }
    }
}

pub fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Runs the deployment's operator subcommand `args`, which must succeed.
pub fn operator(command: &[String], args: &[&str]) {
    let status = Command::new(&command[0])
        .args(&command[1..])
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("running the operator command");
    assert!(status.success(), "{args:?} failed: {status}");
}
