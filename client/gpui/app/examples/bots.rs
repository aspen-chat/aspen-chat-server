//! Drives the user's bots headlessly against a running deployment, as the TypeScript client
//! offers them from Settings' developer mode, checking what each step leaves on the deployment
//! and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example bots -- <origin> <directory> <operator command…>`, where
//! the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers an owner, who makes a community, turns developer mode on, and makes a bot: its
//! token is shown once and copied, then a new one issued after asking, the bot made public, and
//! its display name, pronouns, status, and bio edited from its profile, the note offering it to
//! someone gives shown, and the link that adds it, suggesting Send messages, copied and posted in
//! the community. Following the link opens the add screen, which adds the bot with that
//! permission on a role of its own; the same link handed to the app as an `aspen://app` link
//! opens the add screen too. Then the bot is deleted after asking, and the community with it. Bots and communities an
//! earlier run left, known by their names, are deleted first, signed in as the owners their
//! names carry; the operator command gives the owner the deployment's top role, which reads the
//! user directory they are found in. The deployment must allow registration without an invite.
//! A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations::{self, ListCommunitiesQuery, ListUsersQuery};
use aspen_client_core::community_settings::permission_name;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_wire::CommunityId;
use aspen_wire::message_enum::User;
use aspen_wire::permissions::Permission;
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::admin::{Person, SCREENS, operator, press_role, request, settle, shows};
use support::drive::{
    click, input, linger, newest_text, open_app_link, reveal, reveal_in_settings, save, shows_box,
    sign_in, within,
};

/// What the bots this driver makes are named after: this, then the owner's name.
const BOT_PREFIX: &str = "drive";

/// What the communities this driver makes are named after: this, then the owner's name.
const COMMUNITY_PREFIX: &str = "Bots of ";

/// Waits until `read` holds, reading the deployment again every tenth of a second.
fn until<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    read: impl Fn() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    for _ in 0..200 {
        let now = read();
        if holds(&now) {
            return now;
        }
        linger(cx, window, Duration::from_millis(100));
    }
    panic!("{what} never happened");
}

/// Scrolls to the one element labelled `label` with `role` and clicks it.
fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, role: Role) {
    settle(cx, window, label, |window| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|element| element.role() == Some(role))
    });
    reveal(cx, window, label);
    press_role(cx, window, label, role);
}

/// Clicks the text field labelled `label` and types `text` into it.
fn type_in(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    press(cx, window, label, Role::TextInput);
    input(cx, window, text);
}

/// What the clipboard holds as text.
fn clipboard(cx: &mut HeadlessAppContext) -> String {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("the clipboard holds text")
}

/// Whether something labelled `label` is drawn.
fn showing(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        !window.find_all_by_label(label).is_empty()
    })
    .unwrap()
}

/// The bots `person` owns, as the deployment says.
fn bots_of(person: &Person) -> Vec<User> {
    block_on(person.client.call(operations::list_bots()))
        .expect("reading the bots")
        .data
}

/// Deletes the bots and communities earlier runs left, signed in as the owners their names
/// carry. The user directory, which `admin` reads, finds the bots by name.
fn clear_leftovers(io: &Io, origin: &str, admin: &Person) {
    let found = block_on(admin.client.call(operations::list_users(&ListUsersQuery {
        filter_name: Some(BOT_PREFIX.to_owned()),
        limit: Some(100),
        ..Default::default()
    })))
    .expect("searching the user directory")
    .data;
    let communities = block_on(admin.client.call(operations::list_communities(
        &ListCommunitiesQuery {
            filter_name: Some(COMMUNITY_PREFIX.to_owned()),
            limit: Some(100),
            ..Default::default()
        },
    )))
    .expect("searching the communities directory")
    .data;
    // A run that failed before making its bot leaves only its community, named for its owner.
    let owners: std::collections::BTreeSet<String> = found
        .iter()
        .filter(|entry| entry.bot)
        .filter_map(|entry| entry.name.strip_prefix(BOT_PREFIX))
        .chain(
            communities
                .iter()
                .filter_map(|community| community.name.strip_prefix(COMMUNITY_PREFIX)),
        )
        .filter(|owner| owner.starts_with("gpui") && *owner != admin.name)
        .map(str::to_owned)
        .collect();
    for owner in owners {
        let client = support::signed_in(io, origin, &owner);
        for bot in block_on(client.call(operations::list_bots()))
            .expect("reading a leftover owner's bots")
            .data
            .into_iter()
            .filter(|bot| aspen_client_core::identity::username(bot).starts_with(BOT_PREFIX))
        {
            block_on(client.call(operations::delete_bot(&bot.id)))
                .expect("deleting a leftover bot");
        }
        for community in block_on(client.call(operations::list_user_communities(
            &"@me".to_owned(),
            &Default::default(),
        )))
        .expect("reading a leftover owner's communities")
        .data
        .into_iter()
        .filter(|community| community.name.starts_with(COMMUNITY_PREFIX))
        {
            block_on(client.call(operations::delete_community(&community.id)))
                .expect("deleting a leftover community");
        }
    }
}

/// Clicks the newest message's text in the channel named `channel`, `into` it from its start:
/// its body's column starts 4rem past the channel list's edge, and its last line ends a little
/// above the channel's message box.
fn click_newest_text(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    channel: &str,
    into: Pixels,
) {
    cx.update_window(window, |_, window, cx| {
        let at = newest_text(window, channel, into);
        // Text takes a press only over what the last frame drew, and listens for its release
        // only once a frame has drawn it pressed.
        window.pointer_move(at, None, cx);
        window.render_frame(cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.render_frame(cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
}

/// Opens Settings, turns developer mode on, and opens the user's bots.
fn open_bots(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    shows(cx, window, &tr::settings::title());
    cx.update_window(window, |_, window, cx| {
        let settings = window
            .find_all_by_label(&tr::settings::title())
            .into_iter()
            .find(|element| element.role() == Some(Role::Button))
            .expect("the user bar's Settings button");
        click(window, &settings, cx);
    })
    .unwrap();
    reveal_in_settings(cx, window, Section::Developer, &tr::bots::manage());
    let manage_enabled = |window: &mut Window| {
        window
            .find_all_by_label(&tr::bots::manage())
            .iter()
            .any(|element| element.role() == Some(Role::Button) && element.disabled() != Some(true))
    };
    let on = cx
        .update_window(window, |_, window, _| manage_enabled(window))
        .unwrap();
    if !on {
        press_role(cx, window, &tr::bots::developer_mode(), Role::CheckBox);
        settle(cx, window, "developer mode on", manage_enabled);
    }
    save(cx, window, directory, "bots-developer");
    press_role(cx, window, &tr::bots::manage(), Role::Button);
    shows(cx, window, &tr::bots::make());
}

/// The one element labelled `label` inside the element `id` names that takes `role`.
fn found_in(window: &Window, id: &str, label: &str, role: Role) -> Option<ElementSnapshot> {
    let mut found: Vec<ElementSnapshot> = window
        .find_all_by_label(label)
        .into_iter()
        .filter(|element| within(element, id) && element.role() == Some(role))
        .collect();
    assert!(found.len() <= 1, "{} of {label:?} in {id}", found.len());
    found.pop()
}

/// Clicks the element labelled `label` inside the element `id` names that takes `role`.
fn press_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    id: &str,
    label: &str,
    role: Role,
) {
    settle(cx, window, label, |window| {
        found_in(window, id, label, role).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let element = found_in(window, id, label, role).unwrap();
        click(window, &element, cx);
    })
    .unwrap();
}

/// Replaces what the profile editor's field labelled `label` holds with `text`.
fn retype(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    role: Role,
    text: &str,
) {
    press_in(cx, window, "edit-profile", label, role);
    cx.update_window(window, |_, window, cx| {
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    })
    .unwrap();
    input(cx, window, text);
}

/// Closes the dialogs over the window.
fn close_dialogs(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.close_all_dialogs(cx);
    })
    .unwrap();
    settle(cx, window, "the dialogs closed", |window| {
        window.find_all_by_role(Role::Dialog).is_empty()
    });
}

/// The token of the bot `name` shown now, as copying it leaves on the clipboard.
fn copy_token(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) -> String {
    shows(cx, window, &tr::bots::token_heading(name));
    press(cx, window, &tr::bots::copy_token(), Role::Button);
    shows(cx, window, &tr::bots::copied());
    let token = clipboard(cx);
    assert!(!token.is_empty(), "the copied token is empty");
    assert!(
        showing(cx, window, &token),
        "the token copied is not the one shown"
    );
    token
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
    let owner = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &owner.name]);
    clear_leftovers(&io, &origin, &owner);

    let community = block_on(owner.client.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": format!("{COMMUNITY_PREFIX}{}", owner.name) })),
    )))
    .expect("making the community")
    .record;
    let channel = community
        .default_channel
        .expect("a community starts with a text channel");
    let channel_name = block_on(owner.client.call(operations::get_channel(&channel)))
        .expect("reading the default channel")
        .name;

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &owner.name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(&mut cx, window, "the channel's message box", |window| {
        shows_box(window, &channel_name)
    });

    open_bots(&mut cx, window, &directory);
    save(&mut cx, window, &directory, "bots-none");

    // A bot made, its token shown this once.
    let bot_name = format!("{BOT_PREFIX}{}", owner.name);
    let shown_name = format!("Drive {}", owner.name);
    type_in(&mut cx, window, &tr::bots::name_label(), &bot_name);
    type_in(
        &mut cx,
        window,
        &tr::bots::display_name_label(),
        &shown_name,
    );
    press(&mut cx, window, &tr::bots::make(), Role::Button);
    let made = until(
        &mut cx,
        window,
        "the bot made",
        || bots_of(&owner),
        |bots| {
            bots.iter()
                .any(|bot| aspen_client_core::identity::username(bot) == bot_name)
        },
    )
    .into_iter()
    .find(|bot| aspen_client_core::identity::username(bot) == bot_name)
    .unwrap();
    assert_eq!(made.display_name.as_deref(), Some(shown_name.as_str()));
    assert!(!made.bot_public, "a bot is made private");
    let first = copy_token(&mut cx, window, &shown_name);
    save(&mut cx, window, &directory, "bots-made");

    // Reopened, the token is no longer shown.
    close_dialogs(&mut cx, window);
    open_bots(&mut cx, window, &directory);
    shows(&mut cx, window, &shown_name);
    assert!(
        !showing(&mut cx, window, &tr::bots::token_heading(&shown_name)),
        "the token is shown again"
    );

    // A new token, after asking.
    press(&mut cx, window, &tr::bots::new_token(), Role::Button);
    shows(&mut cx, window, &tr::bots::new_token_confirm());
    save(&mut cx, window, &directory, "bots-new-token-confirm");
    press(&mut cx, window, &tr::bots::new_token(), Role::Button);
    let second = copy_token(&mut cx, window, &shown_name);
    assert_ne!(first, second, "the new token is the old one");
    save(&mut cx, window, &directory, "bots-new-token");

    // Made public.
    press(&mut cx, window, &tr::bots::public(), Role::CheckBox);
    until(
        &mut cx,
        window,
        "the bot made public",
        || bots_of(&owner),
        |bots| bots.iter().any(|bot| bot.id == made.id && bot.bot_public),
    );

    // Its profile edited: a display name, pronouns, a status, and a bio.
    press_in(
        &mut cx,
        window,
        "bot-editor",
        &tr::profile::edit(),
        Role::Button,
    );
    shows(&mut cx, window, &tr::profile::heading());
    save(&mut cx, window, &directory, "bots-profile");
    let shown_name = format!("Edited {}", owner.name);
    retype(
        &mut cx,
        window,
        &tr::profile::display_name(),
        Role::TextInput,
        &shown_name,
    );
    retype(
        &mut cx,
        window,
        &tr::profile::pronouns(),
        Role::TextInput,
        "it/its",
    );
    retype(
        &mut cx,
        window,
        &tr::profile::status(),
        Role::TextInput,
        "Answering",
    );
    retype(
        &mut cx,
        window,
        &tr::profile::bio(),
        Role::MultilineTextInput,
        "Made by the bots driver.",
    );
    save(&mut cx, window, &directory, "bots-profile-filled");
    press(&mut cx, window, &tr::save(), Role::Button);
    let edited = until(
        &mut cx,
        window,
        "the bot's profile saved",
        || bots_of(&owner),
        |bots| {
            bots.iter()
                .any(|bot| bot.id == made.id && bot.display_name.as_deref() == Some(&shown_name))
        },
    )
    .into_iter()
    .find(|bot| bot.id == made.id)
    .unwrap();
    assert_eq!(edited.pronouns.as_deref(), Some("it/its"));
    assert_eq!(
        edited.status.as_ref().map(|status| status.text.as_str()),
        Some("Answering")
    );
    assert_eq!(edited.bio.as_deref(), Some("Made by the bots driver."));
    settle(
        &mut cx,
        window,
        "the editor closed and the bot renamed",
        |window| {
            window.find_all_by_label(&tr::profile::heading()).is_empty()
                && !window.find_all_by_label(&shown_name).is_empty()
        },
    );
    save(&mut cx, window, &directory, "bots-profile-saved");

    // Offering it to someone says what that does.
    reveal(&mut cx, window, &tr::bots::transfer());
    press_in(
        &mut cx,
        window,
        "bot-editor",
        &tr::bots::transfer(),
        Role::Button,
    );
    shows(&mut cx, window, &tr::bots::transfer_hint());
    save(&mut cx, window, &directory, "bots-transfer");
    close_dialogs(&mut cx, window);
    open_bots(&mut cx, window, &directory);
    shows(&mut cx, window, &shown_name);

    // Its link, suggesting Send messages.
    press(&mut cx, window, &tr::bots::add_link_hint(), Role::Button);
    let send = permission_name(Permission::SendMessages);
    press(&mut cx, window, &send, Role::CheckBox);
    save(&mut cx, window, &directory, "bots-link");
    press(&mut cx, window, &tr::bots::copy_link(), Role::Button);
    shows(&mut cx, window, &tr::bots::copied());
    let link = clipboard(&mut cx);
    assert!(
        link.ends_with(&format!("/bots/{}/add?permissions=sendMessages", made.id.0)),
        "the link is {link}"
    );
    close_dialogs(&mut cx, window);

    // The link, posted, opens the add screen, which adds the bot with what it suggests.
    support::post(&io, &origin, &owner.name, &channel, &link);
    let heading = tr::bots::add_heading(&shown_name);
    for _ in 0..5 {
        if showing(&mut cx, window, &heading) {
            break;
        }
        click_newest_text(&mut cx, window, &channel_name, px(20.));
        linger(&mut cx, window, Duration::from_secs(1));
    }
    shows(&mut cx, window, &heading);
    settle(&mut cx, window, "Send messages offered", |window| {
        window.find_all_by_label(&send).iter().any(|element| {
            element.role() == Some(Role::CheckBox) && element.checked() == Some(true)
        })
    });
    save(&mut cx, window, &directory, "bots-add");
    press(&mut cx, window, &tr::bots::add(), Role::Button);
    let bot_role = until(
        &mut cx,
        window,
        "the bot's role",
        || {
            block_on(owner.client.call(operations::list_roles(&community.id)))
                .expect("reading the roles")
                .data
        },
        |roles| roles.iter().any(|role| role.bot == Some(made.id)),
    )
    .into_iter()
    .find(|role| role.bot == Some(made.id))
    .unwrap();
    assert_eq!(bot_role.permissions, [Permission::SendMessages]);
    block_on(owner.client.call(operations::get_community_member(
        &community.id,
        &made.id.0.to_string(),
    )))
    .expect("the bot is a member");
    // The community opens.
    settle(&mut cx, window, "the channel's message box", |window| {
        shows_box(window, &channel_name)
    });
    save(&mut cx, window, &directory, "bots-added");

    // The link as one the app shares where the deployment names no web client opens the add
    // screen too.
    open_app_link(
        &mut cx,
        window,
        &format!(
            "aspen://app/bots/{}/add?permissions=sendMessages",
            made.id.0
        ),
    );
    shows(&mut cx, window, &heading);
    settle(
        &mut cx,
        window,
        "Send messages offered by the app link",
        |window| {
            window.find_all_by_label(&send).iter().any(|element| {
                element.role() == Some(Role::CheckBox) && element.checked() == Some(true)
            })
        },
    );
    save(&mut cx, window, &directory, "bots-app-link");

    // Deleted, after asking.
    open_bots(&mut cx, window, &directory);
    press(&mut cx, window, &tr::bots::delete(), Role::Button);
    shows(&mut cx, window, &tr::bots::delete_confirm(&shown_name));
    save(&mut cx, window, &directory, "bots-delete");
    press(&mut cx, window, &tr::bots::delete(), Role::Button);
    until(
        &mut cx,
        window,
        "the bot deleted",
        || bots_of(&owner),
        |bots| !bots.iter().any(|bot| bot.id == made.id),
    );
    shows(&mut cx, window, &tr::bots::none());
    save(&mut cx, window, &directory, "bots-deleted");
    close_dialogs(&mut cx, window);

    delete_community(&owner, community.id);
    println!("every check passed");
}

/// Deletes the community the drive made, which takes the bot's membership with it.
fn delete_community(owner: &Person, community: CommunityId) {
    block_on(owner.client.call(operations::delete_community(&community)))
        .expect("deleting the community");
}
