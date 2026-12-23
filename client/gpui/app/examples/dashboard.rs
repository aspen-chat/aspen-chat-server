//! Drives the Administration Dashboard headlessly against a running deployment, checking what
//! each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example dashboard -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers four accounts: an administrator, given the deployment's top role by `admin grant` with
//! the moderation permissions `admin allow`s to it while it runs, a member who owns a community,
//! someone they share a DM with, and someone holding no role. The administrator renames the
//! member's community, deletes a message in it, and reads the DM, so the moderation log has an
//! entry of each kind. Then the administrator's window opens the dashboard from the rail, shows
//! each tab, finds the member in the user directory, lists their DMs, bans them from the deployment
//! and lifts the ban, then does both again from the plane at the end of their card, finds their
//! community and counts what banning it would reach, turns on developer mode in Settings, and reads
//! the moderation log, its community, channel, message, and DM each named, and copies an entry's id
//! by the ID wizard's button. The window of the account holding no role offers no dashboard. Then
//! the administrator bans by join time from the users directory, over a window typed between two
//! times, after one typed backwards is refused, the directory read again once it ends; and last
//! opens the member's DM from their list of DMs, which the administrator's own DM list does not
//! take in. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine.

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
use aspen_client_core::composer::schedule::local_date_time;
use aspen_client_core::i18n::{self, DateFieldPiece, tr};
use aspen_client_core::net::Runtime as _;
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_wire::report::BuiltinCategory;
use aspen_wire::{ChannelId, CommunityId, MessageId, ReportCaseId, UserId};
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::admin::{
    MODERATION, Person, SCREENS, TopRole, WINDOW, content_scroller, dashboard_entry,
    open_dashboard, operator, press_label, press_role, press_within, request, searched, settle,
    shows,
};
use support::drive::{
    click_within, find_with_role, linger, reveal_in, reveal_in_settings, save, shows_within,
    sign_in_at, type_into, within,
};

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
    open_dashboard(cx, window);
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
    card(cx, window, admin, member, directory);
}

/// Opens the member's card from their row, whose plane at its end offers what the row does, and
/// bans them and lifts the ban from there, the plane following the row's state throughout.
fn card(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    member: &Person,
    directory: &Path,
) {
    const PLANE: &str = "card-extra";
    press_label(cx, window, &tr::admin::open_card(&member.name));
    let ban = tr::deployments::ban_label(&member.name);
    shows_within(cx, window, PLANE, &ban);
    shows_within(
        cx,
        window,
        PLANE,
        &tr::admin::user_dms_heading(&member.name),
    );
    shows_within(
        cx,
        window,
        PLANE,
        &tr::admin::deployment_role_of(&member.name),
    );
    save(cx, window, directory, "user-card");

    click_within(cx, window, PLANE, &ban);
    shows(cx, window, &tr::members::ban_now());
    press_label(cx, window, &tr::members::ban_now());
    let lift = tr::deployments::lift_ban_label(&member.name);
    shows_within(cx, window, PLANE, &lift);
    block_on(admin.client.call(operations::read_user_ban(&member.id)))
        .expect("the deployment holds the ban made from the card");
    save(cx, window, directory, "user-card-banned");

    click_within(cx, window, PLANE, &lift);
    shows_within(cx, window, PLANE, &ban);
    let lifted = block_on(admin.client.call(operations::read_user_ban(&member.id)));
    assert!(
        lifted.is_err_and(|error| error.is(ProblemCode::NotFound)),
        "the ban made from the card was lifted"
    );
    support::drive::press(cx, window, "escape");
    settle(cx, window, "the card closed", |window| {
        window.find_all_by_role(Role::Dialog).is_empty()
    });
}

/// Finds the member's community in the community directory, opens it as a moderator, and bans it,
/// hiding what it holds.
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

    // The community, which the administrator is not in, opens as a moderator's, said to be so.
    press_label(
        cx,
        window,
        &tr::admin::open_community_label(&logged.community_name),
    );
    let general = block_on(admin.client.call(operations::get_channel(&logged.channel)))
        .expect("reading the community's channel as a moderator")
        .name;
    // Its channels are listed, its default channel among them.
    settle(cx, window, "the community's channels", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| row.label().is_some_and(|label| label.starts_with(&general)))
    });
    shows(cx, window, &tr::community_settings::moderator_note());
    cx.update_window(window, |_, window, _| {
        assert!(
            window
                .try_find_by_label(&tr::community_not_found())
                .is_none(),
            "a moderator is told the community they opened is not found"
        );
    })
    .unwrap();
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "community-moderated");
    open_dashboard(cx, window);
    // The rail's tab, not the overview's total that links to it under the same name.
    let tab = |window: &Window| {
        window.elements().into_iter().find(|element| {
            element.path().last().is_some_and(|last| {
                matches!(last, ElementId::Name(name) if name.as_ref() == "admin-tab-communities")
            })
        })
    };
    settle(cx, window, "the Communities tab", |window| {
        tab(window).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let tab = tab(window).expect("the Communities tab");
        support::drive::click(window, &tab, cx);
    })
    .unwrap();
    shows(cx, window, &tr::admin::search_communities());
    type_into(
        cx,
        window,
        &tr::admin::search_communities(),
        &logged.community_name,
    );
    searched(cx, window);
    shows(cx, window, &ban);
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

/// Turns on developer mode in Settings, which leaves the ID wizard on, as it is unless turned off.
fn developer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    // The button, not the dashboard's tab of the deployment's settings, which shares its name.
    press_role(cx, window, &tr::settings::title(), Role::Button);
    let mode = tr::bots::developer_mode();
    reveal_in_settings(cx, window, Section::Developer, &mode);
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

/// Reads the moderation log: the community renamed, the message deleted, and the DM read, each
/// named: the community and its channel, deleted by then, by their names, and the DM as a link
/// to it.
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
    let entries = block_on(admin.client.call(operations::read_moderation_log(
        &ReadModerationLogQuery {
            cursor: None,
            limit: None,
        },
    )))
    .expect("reading the moderation log")
    .data;
    let deleting = entries
        .iter()
        .find(|entry| {
            entry.actor == Some(admin.id)
                && entry.action == "deleteMessage"
                && entry.community == Some(logged.community)
        })
        .expect("the log holds the message deleted in the member's community");
    assert_eq!(deleting.channel, Some(logged.channel));
    let channel_name = &deleting
        .details
        .channel
        .as_ref()
        .expect("the log names the channel")
        .name;
    shows(cx, window, &tr::admin::log_deleted(&logged.community_name));
    shows(
        cx,
        window,
        &tr::admin::log_deleted(format!("#{channel_name}")),
    );
    let reading = entries
        .iter()
        .find(|entry| {
            entry.actor == Some(admin.id)
                && entry.action == "readDm"
                && entry.channel == Some(logged.dm)
        })
        .expect("the log holds the DM read");
    let dm_link = format!("log-dm-{}-{}", reading.id, logged.dm.0);
    settle(cx, window, "the link to the DM read", |window| {
        window.elements().iter().any(|element| {
            element.path().last().is_some_and(
                |last| matches!(last, ElementId::Name(name) if name.as_ref() == dm_link),
            )
        })
    });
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

/// The `status` cases about `subject`, as the administrator reads them, every page of them: a
/// deployment other drives ran against holds more than one page.
fn cases_of(admin: &Person, subject: UserId, status: ReportStatus) -> Vec<ReportCase> {
    let mut cases = Vec::new();
    let mut cursor = None;
    loop {
        let query = ListReportCasesQuery {
            filter_status: Some(status),
            cursor,
            limit: Some(100),
        };
        let page = block_on(admin.client.call(operations::list_report_cases(&query)))
            .expect("reading report cases");
        cases.extend(
            page.cases
                .into_iter()
                .filter(|case| case.subject == subject),
        );
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return cases,
        }
    }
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
    // The open dialog hides the case beneath it, so the case is gone only once the dialog is.
    settle(cx, window, "the resolved case leaving", |window| {
        window.try_find_by_label(&tr::reports::resolve()).is_none()
            && !window
                .find_all_by_label(&tr::reports::take_action())
                .iter()
                .any(|element| within(element, &message_case))
    });
    let started = std::time::Instant::now();
    let done = loop {
        let resolved = cases_of(admin, member.id, ReportStatus::Resolved)
            .into_iter()
            .find(|case| case.id == reported.message_case)
            .and_then(|case| case.resolution);
        if let Some(done) = resolved {
            break done;
        }
        if started.elapsed() > Duration::from_secs(20) {
            let open = cases_of(admin, member.id, ReportStatus::Open)
                .iter()
                .any(|case| case.id == reported.message_case);
            save(cx, window, directory, "report-unresolved");
            panic!("the message's case was not resolved; still open: {open}");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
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
    let _moderating = TopRole::allowing(&command, &admin.client, &MODERATION);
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
            dashboard_entry(window).is_none(),
            "someone holding no deployment role is offered the dashboard"
        );
    })
    .unwrap();
    save(&mut cx, other, &directory, "no-dashboard");

    bulk_ban(&mut cx, window, &io, &origin, &admin, &nobody, &directory);
    open_listed_dm(&mut cx, window, &member, &pal, &directory);
}

/// The keys that type `at` into a date field, segment by segment in the app language's order.
fn typed_keys(at: chrono::NaiveDateTime) -> Vec<String> {
    use chrono::{Datelike, Timelike};
    let layout = i18n::date_field_layout();
    let mut keys = Vec::new();
    for piece in &layout.pieces {
        let digits = match piece {
            DateFieldPiece::Year => format!("{:04}", at.year()),
            DateFieldPiece::Month => format!("{:02}", at.month()),
            DateFieldPiece::Day => format!("{:02}", at.day()),
            DateFieldPiece::Hour if layout.day_periods.is_some() => {
                format!("{:02}", (at.hour() + 11) % 12 + 1)
            }
            DateFieldPiece::Hour => format!("{:02}", at.hour()),
            DateFieldPiece::Minute => format!("{:02}", at.minute()),
            DateFieldPiece::DayPeriod => {
                let periods = layout.day_periods.as_ref().expect("a twelve-hour clock");
                let period = &periods[usize::from(at.hour() >= 12)];
                period
                    .chars()
                    .next()
                    .expect("a named half of the day")
                    .to_lowercase()
                    .to_string()
            }
            DateFieldPiece::Literal(_) => String::new(),
        };
        keys.extend(digits.chars().map(String::from));
    }
    keys
}

/// Chooses the date field named `label` and types `at` into it from its first segment, which
/// Left reaches in a language read left to right.
fn type_time(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    at: chrono::NaiveDateTime,
) {
    cx.update_window(window, |_, window, cx| {
        let field = window
            .find_all_by_label(label)
            .into_iter()
            .last()
            .expect("the date field");
        support::drive::click(window, &field, cx);
    })
    .unwrap();
    for _ in 0..8 {
        support::drive::press(cx, window, "left");
    }
    for key in typed_keys(at) {
        support::drive::press(cx, window, &key);
    }
}

/// Searches the users directory for `name` alone.
fn search_users(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    type_into(cx, window, &tr::admin::search_users(), "");
    support::drive::press(cx, window, "secondary-a");
    support::drive::input(cx, window, name);
    searched(cx, window);
}

/// Bans an account made just now by join time from the users directory, over a window typed on
/// the reader's clock, leaving out everyone else it picks; a window typed backwards is refused
/// first. The directory is read again once the ban ends, and shows it.
fn bulk_ban(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    admin: &Person,
    nobody: &Person,
    directory: &Path,
) {
    let offset = |at: i64| io.local_time(at).offset_seconds;
    // From the minute before it, to the minute, on the reader's clock.
    let from = local_date_time(io.now_ms() - 60_000, &offset);
    let fresh = Person::new(io, origin);
    press_role(cx, window, &tr::admin::users(), Role::Link);
    search_users(cx, window, &fresh.name);
    shows(cx, window, &tr::deployments::ban_label(&fresh.name));

    press_label(cx, window, &tr::bulk_ban::open());
    shows(cx, window, &tr::bulk_ban::windows::custom());
    save(cx, window, directory, "bulk-ban-deployment");
    press_label(cx, window, &tr::bulk_ban::windows::custom());
    type_time(cx, window, &tr::bulk_ban::from_label(), from);
    type_time(
        cx,
        window,
        &tr::bulk_ban::until_label(),
        from - chrono::Duration::hours(1),
    );
    press_label(cx, window, &tr::bulk_ban::preview());
    shows(cx, window, &tr::bulk_ban::window_backwards());
    save(cx, window, directory, "bulk-ban-backwards");
    type_time(
        cx,
        window,
        &tr::bulk_ban::until_label(),
        from + chrono::Duration::days(1),
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "bulk-ban-window");
    press_label(cx, window, &tr::bulk_ban::preview());
    shows(cx, window, &tr::bulk_ban::pick_none());
    press_label(cx, window, &tr::bulk_ban::pick_none());
    press_label(cx, window, &fresh.name);
    shows(cx, window, &tr::bulk_ban::confirm(1));
    save(cx, window, directory, "bulk-ban-deployment-preview");
    press_label(cx, window, &tr::bulk_ban::confirm(1));
    shows(cx, window, &tr::bulk_ban::status::done());
    save(cx, window, directory, "bulk-ban-deployment-done");
    // The ban is announced just before it is committed, so it may not read as made at once.
    settle(cx, window, "the fresh account's ban", |_| {
        match block_on(admin.client.call(operations::read_user_ban(&fresh.id))) {
            Ok(_) => true,
            Err(error) if error.is(ProblemCode::NotFound) => false,
            Err(error) => panic!("reading the fresh account's ban: {error}"),
        }
    });
    let spared = block_on(admin.client.call(operations::read_user_ban(&nobody.id)));
    assert!(
        spared.is_err_and(|error| error.is(ProblemCode::NotFound)),
        "an account left out was banned"
    );
    // Toasts and the dialog's corner have a Close of their own.
    press_within(cx, window, &tr::close(), "bulk-ban-close");
    // The directory was read again as the ban ended.
    shows(cx, window, &tr::deployments::lift_ban_label(&fresh.name));
    save(cx, window, directory, "bulk-ban-directory");
}

/// Opens the member's DM with their pal from the member's list of DMs, which the list does not
/// put in the store: the conversation is read as it opens.
fn open_listed_dm(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    member: &Person,
    pal: &Person,
    directory: &Path,
) {
    search_users(cx, window, &member.name);
    press_label(cx, window, &tr::admin::user_dms_heading(&member.name));
    settle(cx, window, "the member's DM", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|link| link.label().is_some_and(|label| label.contains(&pal.name)))
    });
    cx.update_window(window, |_, window, cx| {
        let link = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|link| link.label().is_some_and(|label| label.contains(&pal.name)))
            .expect("the DM's link");
        support::drive::click(window, &link, cx);
    })
    .unwrap();
    // Its one message, by the member, read as a DM link's is.
    shows(cx, window, &tr::show_message_actions());
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        assert!(
            !window
                .find_all_by_role(Role::Link)
                .iter()
                .any(|row| row.label().is_some_and(|label| label.contains(&pal.name))),
            "the administrator's own DM list took in the member's DM"
        );
    })
    .unwrap();
    save(cx, window, directory, "listed-dm-open");
}
