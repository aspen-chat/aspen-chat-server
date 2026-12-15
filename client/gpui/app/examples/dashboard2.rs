//! Drives the rest of the Administration Dashboard headlessly against a running deployment, as
//! `dashboard.rs` drives its directories, reports, and moderation log, checking what each change
//! leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example dashboard2 -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers an administrator, given the deployment's top role by `admin grant` with the
//! moderation permissions `admin allow`s to it, and a member. The administrator's window opens
//! the dashboard and walks the overview's figures and growth charts (the crosshair by pointer and
//! by key, and the table of every value), then the fleet's health and its voice servers, adding
//! one, telling it to take no new calls, changing it, and removing it, the jobs preview, and the
//! file transfer log, of anyone and of one person. The deployment must allow
//! registration without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{VoiceServer, operations};
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::admin::{
    MODERATION, Person, SCREENS, WINDOW, content_scroller, operator, press_role, press_within,
    settle, shows,
};
use support::drive::{click, linger, reveal_in, save, sign_in_at};

/// Opens the dashboard from the rail.
fn open_dashboard(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    press_role(cx, window, &tr::admin::open(), Role::Link);
    shows(cx, window, &tr::admin::tabs());
}

/// Opens the tab named `label` from the dashboard's rail.
fn open_tab(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    press_role(cx, window, label, Role::Link);
}

/// Moves the pointer over `element`'s point `x` of the way across and halfway down.
fn hover_at(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, x: f32) {
    cx.update_window(window, |_, window, cx| {
        let element = window.find_by_label(label);
        let bounds = element.bounds();
        let position = point(
            bounds.origin.x + bounds.size.width * x,
            bounds.origin.y + bounds.size.height / 2.,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
    })
    .unwrap();
}

/// The overview: its figures, the growth charts, the crosshair under the pointer and from the
/// keys, a range chosen, and the table of every value.
fn overview(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    open_tab(cx, window, &tr::admin::overview());
    let users_chart = tr::admin::chart_label(tr::admin::users(), tr::admin::ranges::three_months());
    shows(cx, window, &users_chart);
    // Every figure has arrived: the registration figure names its policy.
    settle(cx, window, "the registration figure", |window| {
        window.find_all_by_role(Role::Group).iter().any(|group| {
            group.label().is_some_and(|label| {
                label.starts_with(&tr::admin::registration())
                    && label.contains(&tr::admin::open_registration())
            })
        })
    });
    save(cx, window, directory, "overview");

    hover_at(cx, window, &users_chart, 0.6);
    settle(cx, window, "the crosshair's readout", |window| {
        !window.find_all_by_role(Role::Status).is_empty()
    });
    save(cx, window, directory, "overview-hover");

    // The keys move the crosshair from the latest step.
    hover_at(cx, window, &tr::admin::growth(), 0.01);
    cx.update_window(window, |_, window, cx| {
        let chart = window.find_by_label(&users_chart);
        support::drive::click(window, &chart, cx);
    })
    .unwrap();
    support::drive::press(cx, window, "home");
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "overview-keys");

    press_role(cx, window, &tr::admin::ranges::all_time(), Role::Button);
    shows(
        cx,
        window,
        &tr::admin::chart_label(tr::admin::users(), tr::admin::ranges::all_time()),
    );
    press_role(cx, window, &tr::admin::show_table(), Role::Button);
    shows(cx, window, &tr::admin::show_charts());
    settle(cx, window, "the growth table", |window| {
        window
            .find_all_by_role(Role::Table)
            .iter()
            .any(|table| table.label() == Some(tr::admin::growth().as_str()))
    });
    save(cx, window, directory, "overview-table");
    press_role(cx, window, &tr::admin::show_charts(), Role::Button);
}

/// The voice servers the deployment holds, as the administrator reads them apart from the window.
fn voice_servers(admin: &Person) -> Vec<VoiceServer> {
    block_on(admin.client.call(operations::list_voice_servers()))
        .expect("reading the voice servers")
        .data
}

/// Empties the text field labelled `label` inside `container` and types `text` into it.
fn retype(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    container: &str,
    text: &str,
) {
    press_within(cx, window, label, container);
    support::drive::press(cx, window, "ctrl-a");
    support::drive::press(cx, window, "backspace");
    support::drive::input(cx, window, text);
}

/// The fleet: its health (the API servers, the voice servers, the database's latency, and NATS's
/// memory), then a voice server added, set to take no new calls, changed, and removed, checking
/// what the deployment holds after each.
fn fleet(cx: &mut HeadlessAppContext, window: AnyWindowHandle, admin: &Person, directory: &Path) {
    open_tab(cx, window, &tr::admin::fleet());
    // The API server this deployment runs has reported, and the latency has been read.
    settle(cx, window, "the API server's status", |window| {
        !window.find_all_by_label(&tr::admin::healthy()).is_empty()
            || !window.find_all_by_label(&tr::admin::failing()).is_empty()
    });
    let queries = tr::admin::chart_label(
        tr::admin::latency_queries(),
        tr::admin::latency_ranges::one_hour(),
    );
    settle(cx, window, "the database's latency", |window| {
        !window.find_all_by_label(&queries).is_empty()
            || !window
                .find_all_by_label(&tr::admin::latency_none())
                .is_empty()
    });
    save(cx, window, directory, "fleet");
    let charted = cx
        .update_window(window, |_, window, _| {
            !window.find_all_by_label(&queries).is_empty()
        })
        .unwrap();
    if charted {
        reveal_in(cx, window, &queries, content_scroller);
        hover_at(cx, window, &queries, 0.95);
        settle(cx, window, "the latency's readout", |window| {
            !window.find_all_by_role(Role::Status).is_empty()
        });
    } else {
        reveal_in(cx, window, &tr::admin::latency_none(), content_scroller);
    }
    save(cx, window, directory, "fleet-latency");
    press_role(
        cx,
        window,
        &tr::admin::latency_ranges::one_day(),
        Role::Button,
    );
    shows(
        cx,
        window,
        &tr::admin::chart_label(
            tr::admin::latency_queries(),
            tr::admin::latency_ranges::one_day(),
        ),
    );
    reveal_in(cx, window, &tr::admin::nats_streams(), content_scroller);
    save(cx, window, directory, "fleet-nats");

    // A voice server added shows how to set it up at once.
    let before: Vec<_> = voice_servers(admin)
        .into_iter()
        .map(|server| server.id)
        .collect();
    reveal_in(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        content_scroller,
    );
    press_role(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        Role::Button,
    );
    // Named after the administrator, so a run never meets one an earlier run left behind.
    let name = format!("Voice of {}", admin.name);
    let name = name.as_str();
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::name(),
        "voice-add-form",
        name,
    );
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::url(),
        "voice-add-form",
        "https://voice-drive.example.test",
    );
    save(cx, window, directory, "voice-server-add");
    press_within(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        "voice-add-form",
    );
    let mut waited = 0;
    let added = loop {
        let held = voice_servers(admin);
        if held.len() > before.len() {
            let mut new: Vec<VoiceServer> = held
                .into_iter()
                .filter(|server| !before.contains(&server.id))
                .collect();
            assert_eq!(new.len(), 1, "one voice server is added");
            break new.remove(0);
        }
        waited += 1;
        assert!(waited < 200, "the voice server was never added");
        linger(cx, window, Duration::from_millis(100));
    };
    assert_eq!(added.name, name, "the voice server takes the name typed");
    assert_eq!(
        added.capacity, 100,
        "a new voice server takes the default capacity"
    );
    assert!(added.enabled, "a new voice server takes new calls");
    let row = format!("voice-server-{}", added.id);
    let id_line = format!("id = \"{}\"", added.id.0);
    shows(cx, window, &id_line);
    reveal_in(cx, window, &id_line, content_scroller);
    save(cx, window, directory, "voice-server-setup");

    // It is told to take no new calls.
    press_within(cx, window, &tr::admin::voice_server_admin::enabled(), &row);
    let mut waited = 0;
    while voice_servers(admin)
        .iter()
        .any(|server| server.id == added.id && server.enabled)
    {
        waited += 1;
        assert!(waited < 200, "the voice server was never disabled");
        linger(cx, window, Duration::from_millis(100));
    }
    let disabled = format!(
        "{} · {}",
        tr::admin::voice_server_admin::capacity(100),
        tr::admin::voice_server_admin::disabled()
    );
    shows(cx, window, &disabled);

    // Its capacity is changed.
    press_within(cx, window, &tr::admin::voice_server_admin::edit(), &row);
    let form = format!("voice-edit-{}-form", added.id);
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::capacity_label(),
        &form,
        "250",
    );
    save(cx, window, directory, "voice-server-edit");
    press_within(cx, window, &tr::admin::voice_server_admin::save(), &form);
    let mut waited = 0;
    while !voice_servers(admin)
        .iter()
        .any(|server| server.id == added.id && server.capacity == 250)
    {
        waited += 1;
        assert!(waited < 200, "the capacity never changed");
        linger(cx, window, Duration::from_millis(100));
    }
    let changed = format!(
        "{} · {}",
        tr::admin::voice_server_admin::capacity(250),
        tr::admin::voice_server_admin::disabled()
    );
    shows(cx, window, &changed);
    save(cx, window, directory, "voice-server-changed");

    // It is removed, after asking.
    let row_button = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_label(&tr::admin::voice_server_admin::remove())
                .into_iter()
                .find(|element| support::drive::within(element, &row))
                .expect("the row's Remove")
                .bounds()
        })
        .unwrap();
    press_within(cx, window, &tr::admin::voice_server_admin::remove(), &row);
    let heading = tr::admin::voice_server_admin::remove_heading(name);
    settle(cx, window, &heading, |window| {
        window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "voice-server-remove");
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_label(&tr::admin::voice_server_admin::remove())
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::Button)
                    && element.bounds() != row_button
                    && !support::drive::within(element, "admin-voice-servers-list")
            })
            .expect("the confirmation's button");
        click(window, &button, cx);
    })
    .unwrap();
    settle(
        cx,
        window,
        "the voice server gone from the list",
        |window| {
            !window
                .find_all_by_role(Role::ListItem)
                .iter()
                .any(|item| item.label() == Some(name))
        },
    );
    assert!(
        !voice_servers(admin)
            .iter()
            .any(|server| server.id == added.id),
        "the voice server is removed"
    );
    assert_eq!(
        voice_servers(admin).len(),
        before.len(),
        "only it was removed"
    );
}

/// The jobs preview: its three lists, counted once the first read lands.
fn jobs(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    open_tab(cx, window, &tr::admin::jobs());
    let uncounted = tr::admin::jobs_running("…");
    shows(cx, window, &uncounted);
    settle(cx, window, "the jobs counted", |window| {
        window.find_all_by_label(&uncounted).is_empty()
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "jobs");
}

/// The file transfer log, of anyone and then of the administrator, chosen by typing their name.
fn transfers(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    open_tab(cx, window, &tr::admin::file_transfers());
    let settled = |window: &mut Window| {
        !window
            .find_all_by_label(&tr::admin::no_file_transfers())
            .is_empty()
            || window
                .find_all_by_role(Role::Table)
                .iter()
                .any(|table| table.label() == Some(tr::admin::file_transfers().as_str()))
    };
    settle(cx, window, "the file transfer log", settled);
    save(cx, window, directory, "transfers");
    support::drive::type_into(cx, window, &tr::admin::file_transfers_of(), &admin.name);
    support::admin::searched(cx, window);
    press_role(cx, window, &admin.name, Role::ListBoxOption);
    settle(cx, window, "the log of the administrator", settled);
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "transfers-of");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let command: Vec<String> = args.collect();
    assert!(!command.is_empty(), "the operator command");
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let admin = Person::new(&io, &origin);
    let _member = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &admin.name]);
    for permission in MODERATION {
        operator(&command, &["admin", "allow", permission]);
    }

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    open_dashboard(&mut cx, window);
    overview(&mut cx, window, &directory);
    fleet(&mut cx, window, &admin, &directory);
    jobs(&mut cx, window, &directory);
    transfers(&mut cx, window, &admin, &directory);
}
