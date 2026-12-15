//! Drives the Administration Dashboard headlessly against a running deployment, checking what
//! each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example dashboard -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers four accounts: an administrator, given the deployment's top role by `admin grant`
//! with the moderation permissions `admin allow`s to it, a member who owns a community, someone
//! they share a DM with, and someone holding no role. The administrator renames the member's
//! community, deletes a message in it, and reads the DM, so the moderation log has an entry of
//! each kind. Then the administrator's window opens the dashboard from the rail, shows each tab,
//! finds the member in the user directory, lists their DMs, bans them from the deployment and
//! lifts the ban, finds their community and counts what banning it would reach, turns on developer
//! mode in Settings, and reads the moderation log, its community, channel, message, and DM each
//! named, and copies an entry's id by the ID wizard's button. The window of the account
//! holding no role offers no dashboard. The deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::ProblemCode;
use aspen_client_api::operations;
use aspen_client_api::operations::{
    ListChannelMessagesQuery, ListReportCasesQuery, ReadModerationLogQuery,
};
use aspen_client_api::{ReportCase, ReportKind, ReportStatus};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::report::BuiltinCategory;
use aspen_wire::{ChannelId, CommunityId, MessageId, ReportCaseId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;
use support::drive::{
    click_label, find_with_role, linger, reveal_in, reveal_where, save, settings_scroller,
    sign_in_at, type_into, within,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Wide enough for the dashboard's tables beside its rail of tabs.
const WINDOW: Size<Pixels> = size(px(1440.), px(900.));

/// The moderation permissions `admin grant`'s Administrator role leaves out, which the
/// directories' actions and the moderation log's entries need.
const MODERATION: [&str; 5] = [
    "moderateCommunities",
    "reviewReports",
    "removeContent",
    "banUsers",
    "messageAnyUser",
];

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times
/// out saves the screen as `failed.png` and names every label drawn, to show where it stopped.
fn settle(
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
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

/// Waits until something labelled `label` is drawn, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    shows(cx, window, label);
    click_label(cx, window, label);
}

/// Waits until the one element labelled `label` with `role` is drawn, then clicks it.
fn press_role(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, role: Role) {
    settle(cx, window, label, |window| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|element| element.role() == Some(role))
    });
    cx.update_window(window, |_, window, cx| {
        let element = find_with_role(window, label, role);
        support::drive::click(window, &element, cx);
    })
    .unwrap();
}

/// The dashboard's open tab, which scrolls: the largest scroller inside it, since a tab may
/// scroll parts of itself too.
fn content_scroller(window: &Window) -> Option<ElementSnapshot> {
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
fn press_within(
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
    reveal_where(cx, window, label, inside, content_scroller);
    cx.update_window(window, |_, window, cx| {
        let element = inside(window).unwrap();
        support::drive::click(window, &element, cx);
    })
    .unwrap();
}

/// Lets the search's pause after typing pass, which runs on the executor's clock, standing still
/// here, and waits for the read it starts.
fn searched(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.advance_clock(Duration::from_millis(
        aspen_client_core::admin::SEARCH_DELAY_MS + 50,
    ));
    linger(cx, window, Duration::from_millis(300));
}

/// Someone the drive acts as, signed in apart from the window for its own requests.
struct Person {
    name: String,
    id: UserId,
    client: Client,
}

impl Person {
    fn new(io: &Io, origin: &str) -> Person {
        let name = support::register(io, origin);
        let client = support::signed_in(io, origin, &name);
        let id = block_on(client.call(operations::get_user(&"@me".to_owned())))
            .expect("reading oneself")
            .id;
        Person { name, id, client }
    }
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Runs the deployment's operator subcommand `args`, which must succeed.
fn operator(command: &[String], args: &[&str]) {
    let status = Command::new(&command[0])
        .args(&command[1..])
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("running the operator command");
    assert!(status.success(), "{args:?} failed: {status}");
}

/// What the moderation log is made to hold.
struct Logged {
    community: CommunityId,
    community_name: String,
    channel: ChannelId,
    dm: ChannelId,
}

/// The administrator renames the member's community, deletes a message in it, and reads the
/// DM the member shares with `pal`, and the log holds each.
fn moderate(io: &Io, origin: &str, admin: &Person, member: &Person, pal: &Person) -> Logged {
    let seeded = support::seed_community(io, origin, &member.name, &pal.name);
    let community = block_on(member.client.call(operations::get_channel(&seeded.channel)))
        .expect("reading general")
        .community
        .expect("general is a community's");
    let community_name = format!("Moderated {}", fastrand::u16(..));
    block_on(admin.client.call(operations::update_community(
        &community,
        &request(json!({ "name": community_name })),
    )))
    .expect("renaming the member's community as a moderator");
    block_on(
        admin
            .client
            .call(operations::delete_message(&seeded.newest)),
    )
    .expect("deleting the member's message as a moderator");
    let dm = block_on(member.client.call(operations::open_dm(&request(json!({
        "recipients": [pal.id],
    })))))
    .expect("opening a DM")
    .id;
    support::post(io, origin, &member.name, &dm, "Between us.");
    block_on(admin.client.call(operations::list_channel_messages(
        &dm,
        &ListChannelMessagesQuery {
            before: None,
            after: None,
            around: None,
            limit: Some(10),
            include: None,
        },
    )))
    .expect("reading the DM as a moderator");
    let log = block_on(admin.client.call(operations::read_moderation_log(
        &ReadModerationLogQuery {
            cursor: None,
            limit: None,
        },
    )))
    .expect("reading the moderation log");
    let mine: Vec<&str> = log
        .data
        .iter()
        .filter(|entry| entry.actor == Some(admin.id))
        .map(|entry| entry.action.as_str())
        .collect();
    for action in ["renameCommunity", "deleteMessage", "readDm"] {
        assert!(mine.contains(&action), "the log lacks {action}: {mine:?}");
    }
    Logged {
        community,
        community_name,
        channel: seeded.channel,
        dm,
    }
}

/// Opens the dashboard from the rail, and shows each tab the administrator may open.
fn tabs(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    press_role(cx, window, &tr::admin::open(), Role::Link);
    shows(cx, window, &tr::admin::tabs());
    save(cx, window, directory, "dashboard");
    cx.update_window(window, |_, window, _| {
        let tabs = window.find_by_label(&tr::admin::tabs());
        assert_eq!(tabs.role(), Some(Role::Navigation));
    })
    .unwrap();
}

/// Finds the member in the user directory, lists their DMs, bans them and lifts the ban.
fn users(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    member: &Person,
    pal: &Person,
    directory: &Path,
) {
    press_role(cx, window, &tr::admin::users(), Role::Link);
    shows(cx, window, &tr::admin::search_users());
    type_into(cx, window, &tr::admin::search_users(), &member.name);
    searched(cx, window);
    let ban = tr::deployments::ban_label(&member.name);
    shows(cx, window, &ban);
    save(cx, window, directory, "users");

    press_label(cx, window, &tr::admin::user_dms_heading(&member.name));
    // The DM they share with their pal is listed, named by its people.
    settle(cx, window, "the member's DM", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|link| link.label().is_some_and(|label| label.contains(&pal.name)))
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "user-dms");
    support::drive::press(cx, window, "escape");

    press_label(cx, window, &ban);
    // The dialog is named as the button that opens it is.
    shows(cx, window, &tr::members::ban_now());
    save(cx, window, directory, "user-ban");
    press_label(cx, window, &tr::members::ban_now());
    let lift = tr::deployments::lift_ban_label(&member.name);
    shows(cx, window, &lift);
    let held = block_on(admin.client.call(operations::read_user_ban(&member.id)))
        .expect("the deployment holds the ban");
    assert_eq!(held.until, None, "the ban stands until lifted");
    save(cx, window, directory, "user-banned");

    press_label(cx, window, &lift);
    shows(cx, window, &ban);
    let lifted = block_on(admin.client.call(operations::read_user_ban(&member.id)));
    assert!(
        lifted.is_err_and(|error| error.is(ProblemCode::NotFound)),
        "the ban was lifted"
    );
}

/// Finds the member's community in the community directory and bans it, hiding what it holds.
fn communities(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    logged: &Logged,
    directory: &Path,
) {
    press_role(cx, window, &tr::admin::communities(), Role::Link);
    shows(cx, window, &tr::admin::search_communities());
    type_into(
        cx,
        window,
        &tr::admin::search_communities(),
        &logged.community_name,
    );
    searched(cx, window);
    let ban = tr::admin::ban_community_label(&logged.community_name);
    shows(cx, window, &ban);
    save(cx, window, directory, "communities");
    let row_button = cx
        .update_window(window, |_, window, _| window.find_by_label(&ban).bounds())
        .unwrap();
    press_label(cx, window, &ban);
    // The dialog is named as the button that opens it is; Continue shows once the deployment
    // has counted what the ban reaches.
    press_label(cx, window, &tr::admin::hide_contents());
    save(cx, window, directory, "community-ban");
    press_label(cx, window, &tr::admin::ban_community_continue());
    let action = tr::admin::confirm_ban_community_action(&logged.community_name);
    let heading = tr::admin::confirm_ban_community_heading(&logged.community_name);
    settle(cx, window, &heading, |window| {
        window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "community-ban-confirm");
    // The row's ban button shares the button's name, so the one pressed is the confirmation's.
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_label(&action)
            .into_iter()
            .find(|element| element.role() == Some(Role::Button) && element.bounds() != row_button)
            .expect("the confirmation's button");
        support::drive::click(window, &button, cx);
    })
    .unwrap();
    // The directory reads again without the community, the deployment having deleted it.
    shows(cx, window, &tr::admin::no_matches());
    let gone = block_on(
        admin
            .client
            .call(operations::get_community_reach(&logged.community)),
    );
    assert!(
        gone.is_err_and(|error| error.is(ProblemCode::NotFound)),
        "the community is deleted"
    );
    save(cx, window, directory, "community-banned");
}

/// Reads the moderation log: the community renamed, the message deleted, and the DM read, each
/// named.
/// Turns on developer mode in Settings, which leaves the ID wizard on, as it is unless turned off.
fn developer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    // The button, not the dashboard's tab of the deployment's settings, which shares its name.
    press_role(cx, window, &tr::settings::title(), Role::Button);
    let mode = tr::bots::developer_mode();
    reveal_in(cx, window, &mode, settings_scroller);
    press_role(cx, window, &mode, Role::CheckBox);
    settle(cx, window, &mode, |window| {
        find_with_role(window, &mode, Role::CheckBox).checked() == Some(true)
            && find_with_role(window, &tr::bots::id_wizard(), Role::CheckBox).checked()
                == Some(true)
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "settings-developer");
    support::drive::press(cx, window, "escape");
    linger(cx, window, Duration::from_millis(300));
}

fn moderation_log(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    logged: &Logged,
    directory: &Path,
) {
    press_role(cx, window, &tr::admin::moderation_log(), Role::Link);
    shows(cx, window, &tr::admin::log_open_dm());
    shows(
        cx,
        window,
        &tr::admin::log_renamed_to(&logged.community_name),
    );
    shows(cx, window, &tr::admin::log_deleted_message());
    let _ = (logged.community, logged.channel, logged.dm);
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "moderation-log");

    let copy = tr::bots::copy_id(tr::bots::id_of::log_entry());
    shows(cx, window, &copy);
    cx.update_window(window, |_, window, cx| {
        let first = window.find_all_by_label(&copy).remove(0);
        support::drive::click(window, &first, cx);
    })
    .unwrap();
    let copied = tr::bots::copied_id(tr::bots::id_of::log_entry());
    shows(cx, window, &copied);
    let held = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .expect("the ID wizard copied nothing");
    let entry = block_on(admin.client.call(operations::read_moderation_log(
        &ReadModerationLogQuery {
            cursor: None,
            limit: Some(1),
        },
    )))
    .expect("reading the moderation log");
    assert_eq!(
        held,
        entry.data[0].id.to_string(),
        "the newest entry's id was not copied"
    );
    save(cx, window, directory, "moderation-log-copied");
}

/// The cases `pal`'s reports opened about `member`: their message, and their profile.
struct Reported {
    message: MessageId,
    message_case: ReportCaseId,
    profile_case: ReportCaseId,
}

/// The open or `status` cases about `subject`, as the administrator reads them.
fn cases_of(admin: &Person, subject: UserId, status: ReportStatus) -> Vec<ReportCase> {
    let query = ListReportCasesQuery {
        filter_status: Some(status),
        cursor: None,
        limit: Some(100),
    };
    block_on(admin.client.call(operations::list_report_cases(&query)))
        .expect("reading report cases")
        .cases
        .into_iter()
        .filter(|case| case.subject == subject)
        .collect()
}

/// `pal` reports a message `member` posts in a community of their own, and `member`'s profile.
fn report(io: &Io, origin: &str, admin: &Person, member: &Person, pal: &Person) -> Reported {
    let seeded = support::seed_community(io, origin, &member.name, &pal.name);
    let message = support::post(
        io,
        origin,
        &member.name,
        &seeded.channel,
        "Buy cheap followers at example.com",
    );
    let categories = block_on(pal.client.call(operations::list_report_categories()))
        .expect("reading the report categories")
        .data;
    let spam = categories
        .iter()
        .find(|category| category.builtin == Some(BuiltinCategory::Spam))
        .expect("the deployment offers Spam")
        .id;
    block_on(pal.client.call(operations::report_message(
        &message,
        &request(json!({ "category": spam, "explanation": "Selling followers" })),
    )))
    .expect("reporting the message");
    block_on(pal.client.call(operations::report_profile(
        &member.id,
        &request(json!({ "category": spam, "aspects": ["bio"], "explanation": null })),
    )))
    .expect("reporting the profile");
    let open = cases_of(admin, member.id, ReportStatus::Open);
    let case = |kind: ReportKind| {
        open.iter()
            .find(|case| case.kind == kind)
            .unwrap_or_else(|| panic!("no open {kind:?} case"))
            .id
    };
    Reported {
        message,
        message_case: case(ReportKind::Message),
        profile_case: case(ReportKind::Profile),
    }
}

/// Reads the reported message's conversation, resolves its case with a warning and the
/// message's deletion, then dismisses the profile's case and restores it.
fn reports(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    member: &Person,
    reported: &Reported,
    directory: &Path,
) {
    press_role(cx, window, &tr::reports::title(), Role::Link);
    let message_case = format!("case-{}", reported.message_case);
    let profile_case = format!("case-{}", reported.profile_case);
    shows(
        cx,
        window,
        &tr::reports::case_heading(tr::reports::kind_message(), &member.name),
    );
    press_within(cx, window, &tr::reports::show_context(), &message_case);
    shows(cx, window, &tr::reports::hide_context());
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "reports");

    press_within(cx, window, &tr::reports::take_action(), &message_case);
    press_role(cx, window, &tr::reports::warn(), Role::CheckBox);
    shows(cx, window, &tr::reports::warn_text_label());
    let warning = "Please don't sell followers here.";
    type_into(cx, window, &tr::reports::warn_text_label(), warning);
    press_role(cx, window, &tr::reports::delete_message(), Role::CheckBox);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "report-resolve");
    press_role(cx, window, &tr::reports::resolve(), Role::Button);
    settle(cx, window, "the resolved case leaving", |window| {
        !window
            .find_all_by_label(&tr::reports::take_action())
            .iter()
            .any(|element| within(element, &message_case))
    });
    let resolved = cases_of(admin, member.id, ReportStatus::Resolved);
    let done = resolved
        .iter()
        .find(|case| case.id == reported.message_case)
        .and_then(|case| case.resolution.as_ref())
        .expect("the message's case was not resolved");
    assert_eq!(done.warning.as_deref(), Some(warning));
    assert_eq!(done.deleted_message, Some(true));
    let gone = block_on(member.client.call(operations::get_message(
        &reported.message,
        &operations::GetMessageQuery { include: None },
    )));
    assert!(gone.is_err(), "the reported message was not deleted");

    press_within(cx, window, &tr::reports::dismiss(), &profile_case);
    settle(cx, window, "the dismissed case leaving", |window| {
        !window
            .find_all_by_label(&tr::reports::dismiss())
            .iter()
            .any(|element| within(element, &profile_case))
    });
    assert!(
        cases_of(admin, member.id, ReportStatus::Dismissed)
            .iter()
            .any(|case| case.id == reported.profile_case),
        "the profile's case was not dismissed"
    );
    press_within(
        cx,
        window,
        &tr::reports::dismissed(),
        "admin-reports-statuses",
    );
    press_within(cx, window, &tr::reports::restore(), &profile_case);
    settle(cx, window, "the restored case leaving", |window| {
        !window
            .find_all_by_label(&tr::reports::restore())
            .iter()
            .any(|element| within(element, &profile_case))
    });
    assert!(
        cases_of(admin, member.id, ReportStatus::Open)
            .iter()
            .any(|case| case.id == reported.profile_case),
        "the profile's case was not restored"
    );

    press_within(
        cx,
        window,
        &tr::reports::resolved(),
        "admin-reports-statuses",
    );
    shows(cx, window, &tr::reports::did_warn(warning));
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "reports-resolved");
}

/// Adds two categories of the deployment's own, moves the first below the second, and hides it.
fn report_categories(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    press_role(cx, window, &tr::reports::categories_title(), Role::Link);
    let stamp = std::process::id();
    let (first, second) = (format!("Scams {stamp}"), format!("Impersonation {stamp}"));
    for name in [&first, &second] {
        let field = tr::reports::name_label();
        reveal_in(cx, window, &field, content_scroller);
        type_into(cx, window, &field, name);
        press_within(
            cx,
            window,
            &tr::reports::add(),
            "admin-report-categories-add",
        );
        shows(cx, window, &tr::reports::move_up(name));
    }
    let order = || -> Vec<String> {
        block_on(admin.client.call(operations::list_all_report_categories()))
            .expect("reading the categories")
            .data
            .into_iter()
            .filter(|category| category.builtin.is_none())
            .map(|category| category.name)
            .filter(|name| name.ends_with(&stamp.to_string()))
            .collect()
    };
    assert_eq!(order(), [first.clone(), second.clone()]);
    press_within(
        cx,
        window,
        &tr::reports::move_down(&first),
        "admin-report-categories-list",
    );
    settle(cx, window, "the category moving", |_| {
        order() == [second.clone(), first.clone()]
    });
    press_within(
        cx,
        window,
        &tr::reports::hide_label(&first),
        "admin-report-categories-list",
    );
    shows(cx, window, &tr::reports::show_label(&first));
    let hidden = block_on(admin.client.call(operations::list_all_report_categories()))
        .expect("reading the categories")
        .data
        .into_iter()
        .find(|category| category.name == first)
        .is_some_and(|category| category.hidden);
    assert!(hidden, "the category was not hidden");
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "report-categories");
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
    let member = Person::new(&io, &origin);
    let pal = Person::new(&io, &origin);
    let nobody = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &admin.name]);
    for permission in MODERATION {
        operator(&command, &["admin", "allow", permission]);
    }
    let logged = moderate(&io, &origin, &admin, &member, &pal);
    let reported = report(&io, &origin, &admin, &member, &pal);

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    tabs(&mut cx, window, &directory);
    reports(&mut cx, window, &admin, &member, &reported, &directory);
    report_categories(&mut cx, window, &admin, &directory);
    users(&mut cx, window, &admin, &member, &pal, &directory);
    communities(&mut cx, window, &admin, &logged, &directory);
    developer(&mut cx, window, &directory);
    moderation_log(&mut cx, window, &admin, &logged, &directory);

    let other = sign_in_at(&mut cx, &io, &origin, &nobody.name, WINDOW);
    linger(&mut cx, other, Duration::from_secs(2));
    cx.update_window(other, |_, window, _| {
        assert!(
            window.try_find_by_label(&tr::admin::open()).is_none(),
            "someone holding no deployment role is offered the dashboard"
        );
    })
    .unwrap();
    save(&mut cx, other, &directory, "no-dashboard");
}
