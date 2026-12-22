//! What the dashboard's drivers share (`dashboard.rs`, `dashboard2.rs`): waiting for what the
//! dashboard draws and pressing it, the accounts they act as, and the deployment's operator
//! command, which grants an account the deployment's top role and allows that role more for as
//! long as a driver runs ([`TopRole`]).

use super::drive::{click_label, find_with_role, linger, reveal_where, save, within};
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::UserId;
use aspen_wire::deployment::DeploymentPermission;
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
pub const MODERATION: [DeploymentPermission; 5] = [
    DeploymentPermission::ModerateCommunities,
    DeploymentPermission::ReviewReports,
    DeploymentPermission::RemoveContent,
    DeploymentPermission::BanUsers,
    DeploymentPermission::MessageAnyUser,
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
    let status = run_operator(command, args).expect("running the operator command");
    assert!(status.success(), "{args:?} failed: {status}");
}

fn run_operator(command: &[String], args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
    Command::new(&command[0])
        .args(&command[1..])
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
}

/// Permissions a driver allowed the deployment's top role or denied it, changed back when this is
/// dropped (a panic's unwinding too), so the next driver on a shared deployment finds the role as
/// this one did. Only what would change is changed, and so only that is changed back.
#[must_use = "the permissions are changed back when this is dropped"]
pub struct TopRole {
    command: Vec<String>,
    allowed: bool,
    changed: Vec<DeploymentPermission>,
}

impl TopRole {
    /// Allows the top role each of `permissions` it lacks, reading what it allows as `holder`,
    /// who holds it (`admin grant`).
    pub fn allowing(
        command: &[String],
        holder: &Client,
        permissions: &[DeploymentPermission],
    ) -> Self {
        TopRole::change(command, holder, permissions, true)
    }

    /// Denies the top role each of `permissions` it allows, reading what it allows as `holder`,
    /// who holds it (`admin grant`).
    pub fn denying(
        command: &[String],
        holder: &Client,
        permissions: &[DeploymentPermission],
    ) -> Self {
        TopRole::change(command, holder, permissions, false)
    }

    fn change(
        command: &[String],
        holder: &Client,
        permissions: &[DeploymentPermission],
        allowed: bool,
    ) -> Self {
        let roles = block_on(holder.call(operations::list_deployment_roles()))
            .expect("reading the deployment roles")
            .data;
        // The server's top role is its last by position, then id.
        let top = roles
            .iter()
            .max_by_key(|role| (role.position, role.id))
            .expect("the top role `admin grant` gave");
        let changing = permissions
            .iter()
            .copied()
            .filter(|permission| top.permissions.contains(permission) != allowed);
        let mut role = TopRole {
            command: command.to_vec(),
            allowed,
            changed: Vec::new(),
        };
        for permission in in_order(changing, allowed) {
            operator(command, &["admin", verb(allowed), permission.into()]);
            role.changed.push(permission);
        }
        role
    }
}

impl Drop for TopRole {
    fn drop(&mut self) {
        let back = !self.allowed;
        for permission in in_order(self.changed.iter().copied(), back) {
            let name: &str = permission.into();
            // A panic here, while a panic unwinds, would abort and hide the first.
            match run_operator(&self.command, &["admin", verb(back), name]) {
                Ok(status) if status.success() => {}
                failed => eprintln!("could not {} {name} again: {failed:?}", verb(back)),
            }
        }
    }
}

/// A deployment setting a driver changed, set back to what it was when this is dropped (a
/// panic's unwinding too).
#[must_use = "the setting is set back when this is dropped"]
pub struct Setting {
    command: Vec<String>,
    name: &'static str,
    /// What it was, when setting it changed it.
    was: Option<String>,
}

impl Setting {
    /// Sets `name`, as `settings show` names it and `settings set --{name}` takes it, to `value`.
    pub fn set(command: &[String], name: &'static str, value: &str) -> Self {
        let shown = Command::new(&command[0])
            .args(&command[1..])
            .args(["settings", "show"])
            .stderr(std::process::Stdio::null())
            .output()
            .expect("running the operator command");
        assert!(
            shown.status.success(),
            "settings show failed: {}",
            shown.status
        );
        // `settings show` prints a line `name: value` for each setting.
        let was = String::from_utf8(shown.stdout)
            .expect("settings show prints text")
            .lines()
            .find_map(|line| {
                line.split_once(": ")
                    .filter(|(key, _)| *key == name)
                    .map(|(_, was)| was.to_owned())
            })
            .unwrap_or_else(|| panic!("settings show names no {name}"));
        let changed = was != value;
        if changed {
            operator(command, &["settings", "set", &format!("--{name}"), value]);
        }
        Setting {
            command: command.to_vec(),
            name,
            was: changed.then_some(was),
        }
    }
}

impl Drop for Setting {
    fn drop(&mut self) {
        let Some(was) = &self.was else { return };
        let flag = format!("--{}", self.name);
        // A panic here, while a panic unwinds, would abort and hide the first.
        match run_operator(&self.command, &["settings", "set", &flag, was]) {
            Ok(status) if status.success() => {}
            failed => eprintln!("could not set {} back to {was}: {failed:?}", self.name),
        }
    }
}

fn verb(allow: bool) -> &'static str {
    if allow { "allow" } else { "deny" }
}

/// `permissions` in an order the operator takes them: the server refuses to deny a permission
/// while one including it is allowed, so in denying, those that include others go first.
fn in_order(
    permissions: impl Iterator<Item = DeploymentPermission>,
    allow: bool,
) -> Vec<DeploymentPermission> {
    let (including, included): (Vec<_>, Vec<_>) =
        permissions.partition(|permission| !permission.includes().is_empty());
    if allow {
        included.into_iter().chain(including).collect()
    } else {
        including.into_iter().chain(included).collect()
    }
}
