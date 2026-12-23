//! Drives other deployments headlessly against two running deployments that federate, checking
//! what each holds after each step and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example accounts -- <home origin> <other origin> <directory>`.
//!
//! The account signs in at its home, adds the other server from the rail's add dialog with an
//! invite to a community there, joins it, and finds it on the rail beside the home's, marked as
//! another deployment's; it reports the host's message there (the other deployment taking the
//! report and the home holding no such message), posts there, goes home and back, and leaves the
//! server from Settings. Then several accounts are turned on, another account, of the other
//! deployment, is added with the sign-in screen's forms and brought to the front, the switcher
//! brings the first back, and the second is signed out from Settings before several accounts are
//! turned off. Last, several accounts are turned on again, the second account added again, and
//! several turned off with it in front: it stays signed in, its server becomes the one the install
//! chose, and the app opened again over the same storage opens there, signed in. Both deployments
//! must allow registration without an invite, let their users sign in at each other
//! (`aspen-ul settings set --users-emigration open --users-immigration open`), and be reached over
//! HTTPS: run the driver with `SSL_CERT_FILE` naming a bundle that trusts their certificates.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::ProblemCode;
use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::accounts::AccountRegistry;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, MemoryStorage, SERVER_URL_KEY, Storage};
use aspen_client_io::{Io, Profile};
use aspen_gpui::settings::Section;
use aspen_wire::ChannelId;
use aspen_wire::message_enum::Community;
use aspen_wire::report::BuiltinCategory;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{
    Kept, WINDOW, answer_yes, click_label, hover_newest, linger, open, reveal, reveal_in_settings,
    save, shows_box, sign_in_into, type_into, type_into_box,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and says what it waited for.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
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
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the screen never showed {what}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether the rail's row named `name` (followed by its marks, if any) is the one shown.
fn chosen(window: &Window, name: &str) -> bool {
    let marked = format!("{name}, ");
    window.find_all_by_role(Role::Link).into_iter().any(|row| {
        row.label()
            .is_some_and(|label| label == name || label.starts_with(&marked))
            && row.selected() == Some(true)
    })
}

/// Waits until something labelled `label` is drawn.
fn wait_for(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| shows(window, label));
}

/// Waits until a control labelled `label` is drawn, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    wait_for(cx, window, label);
    click_label(cx, window, label);
}

/// Runs the app, real time passing, until what `read` reads holds, as `holds` judges it.
fn until_held<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(200));
        let value = read();
        if holds(&value) {
            return value;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployments never held {what}");
        }
    }
}

/// The domains the account's home lists as the other deployments it signs in to.
fn foreign_domains(home: &Client) -> Vec<String> {
    block_on(home.call(operations::list_foreign_deployments()))
        .expect("listing the other deployments")
        .data
        .into_iter()
        .map(|deployment| deployment.domain)
        .collect()
}

/// A community made by `owner`, with an invite to it.
fn community_with_invite(owner: &Client, name: &str) -> (Community, String) {
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": name,
        })),
    )))
    .expect("making the community")
    .record;
    let invite = block_on(owner.call(operations::create_invite(
        &community.id,
        &request(json!({})),
    )))
    .expect("inviting")
    .code;
    (community, invite)
}

/// The host and port of `origin`, as deployments name each other.
fn domain_of(origin: &str) -> String {
    let url = url::Url::parse(origin).expect("an origin");
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap()),
        None => url.host_str().unwrap().to_owned(),
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let home_origin = args.next().expect("the home deployment's origin");
    let other_origin = args.next().expect("the other deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let other_domain = domain_of(&other_origin);

    let me = support::register(&io, &home_origin);
    let home = support::signed_in(&io, &home_origin, &me);
    let home_name = format!("Home base {}", fastrand::u16(..));
    let (_, _) = community_with_invite(&home, &home_name);
    let host_name = support::register(&io, &other_origin);
    let host = support::signed_in(&io, &other_origin, &host_name);
    let abroad_name = format!("Over there {}", fastrand::u16(..));
    let (abroad, invite) = community_with_invite(&host, &abroad_name);
    let abroad_channel = support::default_channel(&abroad);

    // One device's storage and saved sign-ins, which the app is opened over again at the end.
    let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
    let vault = Rc::new(Kept::default());
    let profile = || Profile {
        storage: storage.clone(),
        vault: Some(vault.clone()),
        page_origin: None,
    };
    let mut cx = support::drive::app();
    let window = sign_in_into(&mut cx, &io, &home_origin, &me, profile(), WINDOW);
    settle(&mut cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });
    save(&mut cx, window, &directory, "home");

    // The add dialog's last option signs in at another server, at the invite given there.
    press_label(&mut cx, window, &tr::add_community());
    press_label(&mut cx, window, &tr::deployments::use_other());
    wait_for(&mut cx, window, &tr::deployments::domain());
    type_into(&mut cx, window, &tr::deployments::domain(), &other_domain);
    type_into(
        &mut cx,
        window,
        &tr::deployments::community_invite(),
        &invite,
    );
    save(&mut cx, window, &directory, "add-server");
    click_label(&mut cx, window, &tr::deployments::sign_in());
    wait_for(&mut cx, window, &tr::invited_to(&abroad_name));
    save(&mut cx, window, &directory, "invite-abroad");
    let listed = until_held(
        &mut cx,
        window,
        "the other server among the home's",
        || foreign_domains(&home),
        |listed| listed.contains(&other_domain),
    );
    assert_eq!(listed, vec![other_domain.clone()]);

    // Joining opens the community, which stands on the rail named with its deployment.
    click_label(&mut cx, window, &tr::join());
    settle(&mut cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });
    let foreign_row = tr::deployments::community_at(&abroad_name, &other_domain);
    wait_for(&mut cx, window, &foreign_row);
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "joined-abroad");

    // The host's message, reported before the account posts, whose own message reads the channel:
    // the window is never activated, so the app marks nothing read on its own, as a page without
    // focus does not (`unread_abroad` drives that).
    reporting_abroad(
        &mut cx,
        window,
        &io,
        &home,
        &host,
        abroad_channel,
        &other_origin,
        &directory,
    );

    // What is posted there is posted on that deployment.
    let text = format!("Hello from home {}", fastrand::u16(..));
    type_into_box(&mut cx, window, "general", &text);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    until_held(
        &mut cx,
        window,
        "the message posted abroad",
        || support::newest_messages(&host, abroad_channel, 5),
        |messages| messages.iter().any(|message| message.content == text),
    );
    save(&mut cx, window, &directory, "posted-abroad");

    // The home's community shows the home again, and the rail goes back.
    assert!(
        cx.update_window(window, |_, window, _| chosen(window, &foreign_row))
            .unwrap()
    );
    click_label(&mut cx, window, &home_name);
    settle(&mut cx, window, "the home's community", |window| {
        chosen(window, &home_name) && shows_box(window, "general")
    });
    save(&mut cx, window, &directory, "back-home");
    click_label(&mut cx, window, &foreign_row);
    settle(&mut cx, window, "the other server's community", |window| {
        chosen(window, &foreign_row) && shows_box(window, "general")
    });
    save(&mut cx, window, &directory, "abroad-again");

    // Settings lists the server, and leaving it, pressed twice, signs out there and off the
    // home's list; its community leaves the rail.
    press_label(&mut cx, window, &tr::settings::title());
    let leave = tr::deployments::leave_label(&other_domain);
    reveal_in_settings(&mut cx, window, Section::OtherServers, &leave);
    save(&mut cx, window, &directory, "other-servers");
    click_label(&mut cx, window, &leave);
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "leave-confirm");
    click_label(&mut cx, window, &leave);
    until_held(
        &mut cx,
        window,
        "the home forgetting the other server",
        || foreign_domains(&home),
        Vec::is_empty,
    );
    settle(
        &mut cx,
        window,
        "the rail without the other server",
        |window| !shows(window, &foreign_row),
    );
    // The section went with the last server, and whoever was in it is taken to the first.
    settle(&mut cx, window, "Settings' first section", |window| {
        window.try_find(Section::OtherServers.tab_id()).is_none()
            && window
                .find(Section::Account.tab_id())
                .try_focused()
                .ok()
                .flatten()
                == Some(true)
            && window.find("settings").label() == Some(Section::Account.name().as_str())
    });
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "left");
    println!("other deployments: every step held");

    several_accounts(
        &mut cx,
        window,
        &directory,
        &other_origin,
        &me,
        &host_name,
        &home_name,
    );
    println!("several accounts: every step held");

    kept_when_turned_off(
        &mut cx,
        window,
        &directory,
        &other_origin,
        &host_name,
        &abroad_name,
        &storage,
    );
    // Opened again over the same storage and saved sign-ins, as after a restart, the app opens
    // on the other server, signed in as the account kept.
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    let window = open(&mut cx, &io, profile());
    settle(&mut cx, window, "the app opened again", |window| {
        shows(window, &tr::age_gate::question()) || shows_box(window, "general")
    });
    if cx
        .update_window(window, |_, window, _| {
            shows(window, &tr::age_gate::question())
        })
        .unwrap()
    {
        answer_yes(&mut cx, window);
    }
    settle(
        &mut cx,
        window,
        "the account kept, signed in on its own server",
        |window| chosen(window, &abroad_name) && shows_box(window, "general"),
    );
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "reopened-on-kept");
    println!("turned off with another in front: every step held");
}

/// The account reports the host's message from its menu abroad, and the report reaches the other
/// deployment, which then refuses the same report again as already made, and not the home, which
/// holds no such message.
#[allow(
    clippy::too_many_arguments,
    reason = "what the step needs of the run, each named where it is used"
)]
fn reporting_abroad(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    home: &Client,
    host: &Client,
    channel: ChannelId,
    other_origin: &str,
    directory: &Path,
) {
    let message = match block_on(host.call(operations::create_message(
        &channel,
        &request(json!({ "content": "Cheap watches, today only" })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    };
    let spam = |client: &Client| {
        block_on(client.call(operations::list_report_categories()))
            .expect("reading the report categories")
            .data
            .into_iter()
            .find(|category| category.builtin == Some(BuiltinCategory::Spam))
            .expect("the spam category")
    };
    let there = spam(host);

    // The row's id, as the message list names it.
    let row = ElementId::Name(format!("message-{message}").into());
    settle(cx, window, "the host's message", |window| {
        window
            .elements()
            .iter()
            .any(|element| element.path().last() == Some(&row))
    });
    hover_newest(cx, window, "general");
    press_label(cx, window, &tr::more_message_actions());
    press_label(cx, window, &tr::reports::report_message());
    press_label(cx, window, &tr::reports::category_label());
    press_label(cx, window, &there.name);
    save(cx, window, directory, "report-abroad");
    click_label(cx, window, &tr::reports::send());
    // A refusal would keep the dialog open, saying why; sent, it leaves.
    settle(cx, window, "the report sent", |window| {
        window.try_find_by_label(&tr::reports::send()).is_none()
            && window
                .try_find_by_label(&tr::reports::report_message_heading())
                .is_none()
    });
    save(cx, window, directory, "reported-abroad");

    // The same account, signed in there again as the app signs in, has reported it there.
    let abroad = support::client(io, other_origin);
    let issued =
        block_on(home.issue_assertion(&domain_of(other_origin), false)).expect("an assertion");
    block_on(abroad.sign_in_with_assertion(issued.assertion, None)).expect("signing in there");
    match block_on(abroad.call(operations::report_message(
        &message,
        &request(json!({ "category": there.id })),
    ))) {
        Err(error) => assert!(
            error.is(ProblemCode::AlreadyReported),
            "a second report there was refused otherwise: {error}"
        ),
        Ok(_) => panic!("the other deployment holds no report of the message"),
    }
    // The home has no such message to have reported.
    match block_on(home.call(operations::report_message(
        &message,
        &request(json!({ "category": spam(home).id })),
    ))) {
        Err(error) => assert!(
            error.is(ProblemCode::NotFound),
            "the home refused a report of the other deployment's message otherwise: {error}"
        ),
        Ok(_) => panic!("the home took a report of a message it does not hold"),
    }
}

/// Whether the account shown is the one named `name`: the message box says it posts as them.
fn posting_as(window: &Window, name: &str) -> bool {
    shows(window, &tr::accounts::acting_as(name))
}

/// Clicks the switcher menu's item for the account named `name`, whatever it says awaits there.
fn choose_account(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    let unread = tr::accounts::unread(name);
    settle(cx, window, "the account in the switcher's menu", |window| {
        !window.find_all_by_role(Role::MenuItem).is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label == name || label == unread || label.starts_with(&format!("{name}, "))
                })
            })
            .unwrap_or_else(|| panic!("no account named {name} in the switcher's menu"));
        support::drive::click(window, &item, cx);
    })
    .unwrap();
}

/// Turns several accounts on in Settings, adds the account `other` of `other_origin` from there
/// with the sign-in screen's forms, switches back to `me` from the rail, signs `other` out from
/// Settings, and turns several accounts off.
fn several_accounts(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    other_origin: &str,
    me: &str,
    other: &str,
    home_name: &str,
) {
    press_label(cx, window, &tr::settings::title());
    let several = tr::accounts::use_several();
    reveal_in_settings(cx, window, Section::Account, &several);
    click_label(cx, window, &several);
    wait_for(cx, window, &tr::accounts::add());
    reveal(cx, window, &tr::accounts::add());
    save(cx, window, directory, "several-on");

    // Adding signs in with the sign-in screen's own forms, here at the other deployment.
    click_label(cx, window, &tr::accounts::add());
    wait_for(cx, window, &tr::accounts::add_heading());
    press_label(cx, window, &tr::change_server());
    wait_for(cx, window, &tr::deployment_url_label());
    type_into(cx, window, &tr::deployment_url_label(), other_origin);
    click_label(cx, window, &tr::r#continue());
    wait_for(cx, window, &tr::username_label());
    type_into(cx, window, &tr::username_label(), other);
    type_into(cx, window, &tr::password_label(), support::PASSWORD);
    save(cx, window, directory, "add-account");
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(cx, window, "the added account in front", |window| {
        posting_as(window, other) && shows(window, &tr::accounts::switch())
    });
    linger(cx, window, Duration::from_secs(1));
    save(cx, window, directory, "added-account");

    // The switcher lists both, and brings the first back.
    click_label(cx, window, &tr::accounts::switch());
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "switcher");
    choose_account(cx, window, me);
    settle(cx, window, "the first account in front again", |window| {
        posting_as(window, me) && shows(window, home_name)
    });
    save(cx, window, directory, "switched-back");

    // Turning several accounts off asks first while another is held; keeping them keeps it.
    press_label(cx, window, &tr::settings::title());
    reveal_in_settings(cx, window, Section::Account, &several);
    click_label(cx, window, &several);
    wait_for(cx, window, &tr::accounts::turn_off());
    reveal(cx, window, &tr::accounts::turn_off());
    save(cx, window, directory, "turn-off-confirm");
    click_label(cx, window, &tr::accounts::keep());
    settle(cx, window, "several accounts kept", |window| {
        !shows(window, &tr::accounts::turn_off())
    });

    // Signing the other out, pressed twice, lets go of it; the first stays in front.
    let sign_out = tr::accounts::sign_out_named(other);
    wait_for(cx, window, &sign_out);
    reveal(cx, window, &sign_out);
    save(cx, window, directory, "accounts-listed");
    click_label(cx, window, &sign_out);
    linger(cx, window, Duration::from_millis(300));
    click_label(cx, window, &sign_out);
    settle(cx, window, "the other account let go of", |window| {
        !shows(window, &tr::accounts::switch_to_named(other))
            && !shows(window, &tr::accounts::sign_out_named(other))
    });
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, "the first account alone", |window| {
        !posting_as(window, me) && shows_box(window, "general")
    });
    save(cx, window, directory, "signed-out-other");

    // Alone, turning it off asks nothing, and the switcher goes.
    press_label(cx, window, &tr::settings::title());
    reveal_in_settings(cx, window, Section::Account, &several);
    click_label(cx, window, &several);
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, "no switcher", |window| {
        !shows(window, &tr::accounts::switch())
    });
    save(cx, window, directory, "several-off");
}

/// Turns several accounts on again, adds the account `other` of `other_origin` and leaves it in
/// front, then turns several accounts off: `other` stays signed in, alone, and the install keeps
/// its server as the one it chose, so the one account it holds is on that server.
fn kept_when_turned_off(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    other_origin: &str,
    other: &str,
    abroad_name: &str,
    storage: &Rc<dyn Storage>,
) {
    press_label(cx, window, &tr::settings::title());
    let several = tr::accounts::use_several();
    reveal_in_settings(cx, window, Section::Account, &several);
    click_label(cx, window, &several);
    wait_for(cx, window, &tr::accounts::add());
    reveal(cx, window, &tr::accounts::add());
    click_label(cx, window, &tr::accounts::add());
    wait_for(cx, window, &tr::accounts::add_heading());
    press_label(cx, window, &tr::change_server());
    wait_for(cx, window, &tr::deployment_url_label());
    type_into(cx, window, &tr::deployment_url_label(), other_origin);
    click_label(cx, window, &tr::r#continue());
    wait_for(cx, window, &tr::username_label());
    type_into(cx, window, &tr::username_label(), other);
    type_into(cx, window, &tr::password_label(), support::PASSWORD);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(cx, window, "the added account in front again", |window| {
        posting_as(window, other) && shows(window, &tr::accounts::switch())
    });

    // Turning several off asks first, then keeps the account in front.
    press_label(cx, window, &tr::settings::title());
    reveal_in_settings(cx, window, Section::Account, &several);
    click_label(cx, window, &several);
    wait_for(cx, window, &tr::accounts::turn_off());
    reveal(cx, window, &tr::accounts::turn_off());
    save(cx, window, directory, "turn-off-other-in-front");
    click_label(cx, window, &tr::accounts::turn_off());
    settle(cx, window, "several accounts off", |window| {
        !shows(window, &tr::accounts::turn_off()) && !shows(window, &tr::accounts::add())
    });
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, "the account kept, alone", |window| {
        !shows(window, &tr::accounts::switch())
            && chosen(window, abroad_name)
            && shows_box(window, "general")
    });
    save(cx, window, directory, "kept-other");

    // The install chose the kept account's server, and holds that account alone, on it.
    let chosen = until_held(
        cx,
        window,
        "the kept account's server chosen",
        || storage.get(SERVER_URL_KEY),
        |chosen| chosen.as_deref() == Some(other_origin),
    )
    .unwrap();
    let state = AccountRegistry::new(storage.clone()).state(&chosen);
    assert!(!state.enabled);
    let servers: Vec<&str> = state.accounts.iter().map(|a| &*a.server_url).collect();
    assert_eq!(servers, [other_origin]);
}
