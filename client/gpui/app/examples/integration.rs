//! Drives what joins one area of the app to another headlessly against a running deployment,
//! checking what each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example integration -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers two accounts sharing a community, the first given the deployment's top role by
//! `admin grant` with Ban users `admin allow`ed to it. Settings' search finds a section of Sign-in
//! and security and opens that dialog on it, and a part of Email, where the account adds an
//! address, verifies it by the code mailed to it (read from the Mailpit `MAILPIT` names, as
//! `--example signin` reads it), chooses what it receives and when, sees a change made elsewhere,
//! and removes the address. Enter does what each kind of dialog decides: it saves
//! the profile editor (a form), makes a channel from the name typed in Add new (a form's field),
//! and does nothing in the ban dialog (no form). With developer mode on, the other account's menu
//! copies their id and bans them from the deployment. The deployment must allow registration
//! without an invite, and send mail. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::CommunityInclude;
use aspen_client_api::operations;
use aspen_client_api::operations::GetCommunityQuery;
use aspen_client_api::{EmailAccount, EmailAccountUpdateRequest, ProblemCode};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::{Client, me as at_me};
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_wire::message_enum::User;
use aspen_wire::{CommunityId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{
    click, click_label, find_with_role, linger, press, reveal, reveal_in_settings, save, shows_box,
    sign_in, type_into,
};
use support::mail::Mail;

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times
/// out saves the screen as `failed.png` and names every label drawn, to show where it stopped.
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
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .elements()
                        .iter()
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("the screen never showed {what}; its labels are {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs the app, real time passing, until the deployment holds what `holds` looks for, as `read`
/// reads it.
fn until_held<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(100));
        let value = read();
        if holds(&value) {
            return value;
        }
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployment never held {what}");
        }
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Waits until something labelled `label` is drawn, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| shows(window, label));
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
        click(window, &element, cx);
    })
    .unwrap();
}

/// The element whose id is the name `id`, if it is drawn.
fn named(window: &Window, id: &str) -> Option<ElementSnapshot> {
    window.elements().into_iter().find(
        |element| matches!(element.path().last(), Some(ElementId::Name(name)) if name.as_ref() == id),
    )
}

/// Whether the element labelled `label` lies within what the scroller whose id is `scroller`
/// shows.
fn in_view(window: &Window, scroller: &str, label: &str) -> bool {
    let shown = named(window, scroller).map(|element| element.bounds());
    let at = window
        .try_find_by_label(label)
        .map(|element| element.bounds());
    shown
        .zip(at)
        .is_some_and(|(shown, at)| shown.contains(&at.center()))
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

struct Person {
    name: String,
    id: UserId,
    client: Client,
}

impl Person {
    fn signed_in(io: &Io, origin: &str, name: String) -> Person {
        let client = support::signed_in(io, origin, &name);
        let id = Person::read(&client).id;
        Person { name, id, client }
    }

    fn read(client: &Client) -> User {
        block_on(client.call(operations::get_user(&"@me".to_owned()))).expect("reading oneself")
    }

    fn record(&self) -> User {
        Person::read(&self.client)
    }

    fn email(&self) -> EmailAccount {
        block_on(self.client.call(operations::get_email(&at_me()))).expect("reading the address")
    }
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
    let mail = Mail::from_env(&io);
    let (me, pal) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    operator(&command, &["admin", "grant", &me]);
    operator(&command, &["admin", "allow", "banUsers"]);
    let seeded = support::seed_community(&io, &origin, &me, &pal);
    let me = Person::signed_in(&io, &origin, me);
    let pal = Person::signed_in(&io, &origin, pal);
    let community = block_on(me.client.call(operations::get_channel(&seeded.channel)))
        .expect("reading general")
        .community
        .expect("general is a community's");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    settle(&mut cx, window, "general", |window| {
        shows_box(window, "general")
    });
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    search_security(&mut cx, window, &directory);
    email(&mut cx, window, &me, &mail, &directory);
    enter_saves_the_profile(&mut cx, window, &me, &directory);
    enter_makes_a_channel(&mut cx, window, &me, community, &directory);
    developer(&mut cx, window, &directory);
    copy_id(&mut cx, window, &pal, &directory);
    ban_from_deployment(&mut cx, window, &me, &pal, &directory);
}

/// Settings' search finds a section of Sign-in and security, which lives in a dialog of its own:
/// picking it opens the dialog scrolled to the section.
fn search_security(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    press_role(cx, window, &tr::settings::title(), Role::Button);
    settle(cx, window, "settings", |window| {
        shows(window, &tr::sign_out())
    });
    type_into(
        cx,
        window,
        &tr::setting_search::label(),
        &tr::security::sign_ins_heading(),
    );
    let going = "setting-go-user.security.signIns";
    settle(cx, window, "the sign-ins found", |window| {
        named(window, going).is_some()
    });
    save(cx, window, directory, "search-security-found");
    cx.update_window(window, |_, window, cx| {
        let row = named(window, going).expect("the sign-ins found");
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "the sign-ins in view", |window| {
        in_view(
            window,
            "security-scroll",
            &tr::security::sign_out_everywhere(),
        )
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            !in_view(window, "security-scroll", &tr::security::change_password()),
            "the dialog did not scroll to the sign-ins: its top is still in view"
        );
    })
    .unwrap();
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "search-security-revealed");
    press(cx, window, "escape");
    settle(cx, window, "sign-in and security closed", |window| {
        !shows(window, &tr::security::sign_out_everywhere())
    });
    press(cx, window, "escape");
    settle(cx, window, "settings closed", |window| {
        !shows(window, &tr::sign_out())
    });
}

/// Waits for the checkbox labelled `label` to be checked as `checked`.
fn checked(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, checked: bool) {
    settle(cx, window, label, |window| {
        window.find_all_by_label(label).iter().any(|element| {
            element.role() == Some(Role::CheckBox) && element.checked() == Some(checked)
        })
    });
}

/// Scrolls the element labelled `label` into view, then clicks the one with `role`.
fn press_shown(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, role: Role) {
    settle(cx, window, label, |window| shows(window, label));
    reveal(cx, window, label);
    press_role(cx, window, label, role);
}

/// Settings' search finds Email's address, and opens Email on it. There the account adds an
/// address (Enter in its field saves it), verifies it with the code mailed to it (Enter in the
/// code's field), shows it on the profile, takes the digest (by this device's time zone), picks a
/// zone and an hour, sees a change another device makes, and removes the address.
fn email(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    mail: &Mail,
    directory: &Path,
) {
    press_role(cx, window, &tr::settings::title(), Role::Button);
    settle(cx, window, "settings' email", |window| {
        shows(window, &tr::email::open())
    });
    type_into(
        cx,
        window,
        &tr::setting_search::label(),
        &tr::email::address_heading(),
    );
    let going = "setting-go-user.email.address";
    settle(cx, window, "the address found", |window| {
        named(window, going).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let row = named(window, going).expect("the address found");
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "email's address in view", |window| {
        in_view(window, "email-scroll", &tr::email::add_address())
    });
    save(cx, window, directory, "email-found");

    let address = format!("{}@example.test", me.name);
    press_shown(cx, window, &tr::email::add_address(), Role::Button);
    settle(cx, window, "the address field", |window| {
        shows(window, &tr::email::address_label())
    });
    type_into(cx, window, &tr::email::address_label(), &address);
    press(cx, window, "enter");
    until_held(
        cx,
        window,
        "the address, unverified",
        || me.email(),
        |held| held.address.as_deref() == Some(address.as_str()) && !held.verified,
    );
    settle(cx, window, "the code's field", |window| {
        shows(window, &tr::email::code_label())
    });
    save(cx, window, directory, "email-unverified");
    let code = mail.code(&address, 6);
    type_into(cx, window, &tr::email::code_label(), &code);
    press(cx, window, "enter");
    until_held(
        cx,
        window,
        "the address verified",
        || me.email(),
        |held| held.verified,
    );
    settle(cx, window, "the preferences", |window| {
        shows(window, &tr::email::show_on_profile()) && !shows(window, &tr::email::code_label())
    });

    press_shown(cx, window, &tr::email::show_on_profile(), Role::CheckBox);
    until_held(
        cx,
        window,
        "the address shown",
        || me.email(),
        |held| held.shown,
    );
    checked(cx, window, &tr::email::show_on_profile(), true);

    let device = jiff::tz::TimeZone::system()
        .iana_name()
        .unwrap_or("UTC")
        .to_owned();
    press_shown(cx, window, &tr::email::digest(), Role::CheckBox);
    let held = until_held(cx, window, "the digest", || me.email(), |held| held.digest);
    assert_eq!(
        held.digest_time_zone, device,
        "the digest is not by this device's time zone"
    );

    let zone = tr::email::time_zone();
    settle(cx, window, "the digest's time zone", |window| {
        shows(window, &zone)
    });
    reveal(cx, window, &zone);
    type_into(cx, window, &zone, "");
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
    type_into(cx, window, &zone, "tokyo");
    settle(cx, window, "Tokyo listed", |window| {
        window
            .find_all_by_label("Asia/Tokyo")
            .iter()
            .any(|element| element.role() == Some(Role::ListBoxOption))
    });
    save(cx, window, directory, "email-zones");
    press_shown(cx, window, "Asia/Tokyo", Role::ListBoxOption);
    until_held(
        cx,
        window,
        "the digest by Tokyo",
        || me.email(),
        |held| held.digest_time_zone == "Asia/Tokyo",
    );

    let hour = tr::email::digest_hour();
    press_shown(cx, window, &hour, Role::Button);
    // Ten, which the list shows as it opens on eight, the hour an account starts with.
    let ten = i18n::hour(10);
    settle(cx, window, "the hours", |window| {
        window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .any(|item| item.label() == Some(ten.as_str()))
    });
    save(cx, window, directory, "email-hours");
    cx.update_window(window, |_, window, cx| {
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some(ten.as_str()))
            .expect("ten o'clock");
        click(window, &item, cx);
    })
    .unwrap();
    until_held(
        cx,
        window,
        "the digest at ten",
        || me.email(),
        |held| held.digest_hour == 10,
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "email-preferences");

    // Another device hides the address; the open dialog follows.
    block_on(me.client.call(operations::update_email(
        &at_me(),
        &EmailAccountUpdateRequest {
            shown: Some(false),
            ..Default::default()
        },
    )))
    .expect("hiding the address elsewhere");
    checked(cx, window, &tr::email::show_on_profile(), false);

    press_shown(cx, window, &tr::email::remove_address(), Role::Button);
    until_held(
        cx,
        window,
        "the address removed",
        || me.email(),
        |held| held.address.is_none(),
    );
    settle(cx, window, "no address", |window| {
        shows(window, &tr::email::add_address())
    });
    save(cx, window, directory, "email-removed");
    press(cx, window, "escape");
    settle(cx, window, "email closed", |window| {
        !shows(window, &tr::email::add_address())
    });
    press(cx, window, "escape");
    settle(cx, window, "settings closed", |window| {
        !shows(window, &tr::sign_out())
    });
}

/// The profile editor is a form: Enter in its display name saves it, as Save does, and it closes.
fn enter_saves_the_profile(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    directory: &Path,
) {
    press_label(cx, window, &tr::profile::edit());
    let field = tr::profile::display_name();
    settle(cx, window, "the profile editor", |window| {
        shows(window, &field)
    });
    type_into(cx, window, &field, "");
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
    type_into(cx, window, &field, "Entered Name");
    save(cx, window, directory, "enter-profile-typed");
    press(cx, window, "enter");
    until_held(
        cx,
        window,
        "the display name",
        || me.record(),
        |user| user.display_name.as_deref() == Some("Entered Name"),
    );
    settle(cx, window, "the editor closed", |window| {
        !shows(window, &field)
    });
    save(cx, window, directory, "enter-profile-saved");
}

/// Add new's channel form makes the channel from Enter in its name, as Create does.
fn enter_makes_a_channel(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    community: CommunityId,
    directory: &Path,
) {
    press_label(cx, window, &tr::add_new());
    press_label(cx, window, &tr::add_options::text_channel());
    let field = tr::channel_name_label();
    settle(cx, window, "the channel form", |window| {
        shows(window, &field)
    });
    type_into(cx, window, &field, "entered");
    press(cx, window, "enter");
    let query = GetCommunityQuery {
        include: Some(vec![CommunityInclude::Channels]),
    };
    until_held(
        cx,
        window,
        "the channel entered",
        || {
            block_on(
                me.client
                    .call(operations::get_community(&community, &query)),
            )
            .expect("reading the community")
            .included
        },
        |held| {
            held.channels
                .iter()
                .flatten()
                .any(|channel| channel.name == "entered")
        },
    );
    settle(cx, window, "the channel made open", |window| {
        !shows(window, &field) && shows_box(window, "entered")
    });
    save(cx, window, directory, "enter-channel-made");
}

/// Turns on developer mode in Settings, which leaves the ID wizard on, as it is unless turned off.
fn developer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    press_role(cx, window, &tr::settings::title(), Role::Button);
    let mode = tr::bots::developer_mode();
    reveal_in_settings(cx, window, Section::Developer, &mode);
    press_role(cx, window, &mode, Role::CheckBox);
    settle(cx, window, &mode, |window| {
        find_with_role(window, &mode, Role::CheckBox).checked() == Some(true)
            && find_with_role(window, &tr::bots::id_wizard(), Role::CheckBox).checked()
                == Some(true)
    });
    save(cx, window, directory, "developer-mode");
    press(cx, window, "escape");
    settle(cx, window, "settings closed", |window| {
        !shows(window, &tr::sign_out())
    });
}

/// Right-clicks `name` on their newest message shown in general, and waits for their menu.
fn open_person_menu(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    press_label(cx, window, "general");
    let shown = tr::profile::show(name);
    let theirs = |window: &Window| {
        window
            .find_all_by_label(&shown)
            .into_iter()
            .filter(|element| support::drive::within(element, "messages"))
            .collect::<Vec<_>>()
    };
    settle(cx, window, "their name in the messages", |window| {
        !theirs(window).is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        let at = theirs(window).pop().expect("their name").bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    settle(cx, window, "their menu", |window| {
        shows(window, &tr::user_menu::copy_username())
    });
}

/// With the ID wizard on, a person's menu ends in Copy user ID, which copies their id.
fn copy_id(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pal: &Person, directory: &Path) {
    open_person_menu(cx, window, &pal.name);
    let copy = tr::bots::copy_id(tr::bots::id_of::user());
    settle(cx, window, "Copy user ID", |window| shows(window, &copy));
    cx.update_window(window, |_, window, _| {
        let last = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .next_back();
        assert_eq!(
            last.as_deref(),
            Some(copy.as_str()),
            "Copy user ID is not last"
        );
    })
    .unwrap();
    save(cx, window, directory, "person-menu-developer");
    click_label(cx, window, &copy);
    let copied = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .expect("Copy user ID copied nothing");
    assert_eq!(
        copied,
        pal.id.0.to_string(),
        "Copy user ID copied another id"
    );
}

/// A holder of Ban users bans a person from the deployment from their menu, through the
/// dashboard's ban dialog. Enter in its reason does nothing: the dialog is no form.
fn ban_from_deployment(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    directory: &Path,
) {
    let ban = || block_on(me.client.call(operations::read_user_ban(&pal.id)));
    open_person_menu(cx, window, &pal.name);
    press_label(cx, window, &tr::deployments::ban());
    let reason = tr::members::ban_reason_label();
    settle(cx, window, "the ban dialog", |window| {
        shows(window, &reason) && shows(window, &tr::members::ban_now())
    });
    type_into(cx, window, &reason, "Entered, not sent");
    press(cx, window, "enter");
    linger(cx, window, Duration::from_secs(1));
    cx.update_window(window, |_, window, _| {
        assert!(
            shows(window, &tr::members::ban_now()),
            "Enter closed the ban dialog"
        );
    })
    .unwrap();
    assert!(
        ban().is_err_and(|error| error.is(ProblemCode::NotFound)),
        "Enter banned them"
    );
    save(cx, window, directory, "ban-dialog-entered");
    press_label(cx, window, &tr::members::ban_now());
    let held = until_held(cx, window, "the ban", ban, Result::is_ok).unwrap();
    assert_eq!(held.until, None, "the ban stands until lifted");
    settle(cx, window, "the ban dialog closed", |window| {
        !shows(window, &reason)
    });
    save(cx, window, directory, "banned-from-deployment");
}
