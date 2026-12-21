//! Drives the app headlessly against a deployment older than this build, saving a PNG of each
//! state: `cargo run -p aspen_gpui --example older -- http://127.0.0.1:21400 <directory>`, the
//! origin an Ultra Lite deployment built from a commit before `View all channels` was a
//! permission (`f77fcbc6`). It signs in, reads and writes a channel, and then, in a community's
//! role editor, saves a role renamed and given that permission, which the deployment refuses: its
//! refusal is shown, everything changed in the editor stays, and the role on the deployment is as
//! it was. Without the permission the rest is saved. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::community_settings::permission_name;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::message_enum::Role as CommunityRole;
use aspen_wire::permissions::Permission;
use aspen_wire::{CommunityId, RoleId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use support::drive::{
    box_value, click, click_label, linger, press, reveal_in, save, settle, settle_on, shows_box,
    sign_in, type_into_box,
};

const BEFORE: &str = "Helpers";
const AFTER: &str = "Greeters";

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the older deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let role = block_on(owner.call(operations::create_role(
        &seeded.community,
        &support::request(json!({ "name": BEFORE, "permissions": ["viewChannel"] })),
    )))
    .expect("making a role")
    .id;

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &owner_name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    type_into_box(&mut cx, window, "general", "Written by a newer client");
    press(&mut cx, window, "enter");
    settle_on(&mut cx, window, "the message sent", |window| {
        box_value(window, "general").is_empty()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "channel");

    click_label(&mut cx, window, &tr::community_settings::open());
    shows(&mut cx, window, &tr::community_settings::roles_tab());
    click_label(&mut cx, window, &tr::community_settings::roles_tab());
    shows(&mut cx, window, BEFORE);
    click_label(&mut cx, window, BEFORE);
    shows(&mut cx, window, &tr::roles::name_label());
    // Of what the label names, its field alone holds a value.
    cx.update_window(window, |_, window, cx| {
        let field = window
            .find_all_by_label(&tr::roles::name_label())
            .into_iter()
            .find(|field| field.value().is_some())
            .expect("the role's name");
        click(window, &field, cx);
    })
    .unwrap();
    key(&mut cx, window, "secondary-a");
    key(&mut cx, window, "backspace");
    for character in AFTER.chars() {
        key(&mut cx, window, &character.to_string());
    }
    save(&mut cx, window, &directory, "role-renamed");
    let typed = cx
        .update_window(window, |_, window, _| name_shown(window))
        .unwrap();
    assert_eq!(typed.as_deref(), Some(AFTER), "the name was not typed");
    let unknown = permission_name(Permission::ViewAllChannels);
    press_in_panel(&mut cx, window, &unknown);
    press_in_panel(&mut cx, window, &tr::roles::save());
    settle_on(&mut cx, window, "the deployment's refusal", |window| {
        window.try_find("role-failed").is_some()
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "role-refused");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let refusal = window.find("role-failed");
        let said = refusal.label().unwrap_or_default();
        assert!(!said.is_empty(), "the refusal says nothing");
        println!("the refusal reads: {said}");
        let name = name_shown(window);
        assert_eq!(name.as_deref(), Some(AFTER), "the name typed was lost");
        let ticked = window
            .find_all_by_label(&unknown)
            .into_iter()
            .find_map(|control| control.checked());
        assert_eq!(ticked, Some(true), "the permission ticked was lost");
        assert!(
            window.try_find("role-unsaved").is_some(),
            "the editor no longer says it holds changes not saved"
        );
    })
    .unwrap();
    let held = role_of(&owner, seeded.community, role);
    assert_eq!(held.name, BEFORE, "a refused save renamed the role");

    // Without what the deployment refuses, the rest is saved and the refusal goes.
    press_in_panel(&mut cx, window, &unknown);
    press_in_panel(&mut cx, window, &tr::roles::save());
    settle_on(&mut cx, window, "the role saved", |window| {
        window.try_find("role-unsaved").is_none() && window.try_find("role-failed").is_none()
    });
    // The client may hear of the change before the deployment commits it, so what the deployment
    // holds is waited for.
    settle_on(&mut cx, window, "the name the deployment holds", |_| {
        role_of(&owner, seeded.community, role).name == AFTER
    });
    save(&mut cx, window, &directory, "role-saved");
}

fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, label, |window| {
        window.try_find_by_label(label).is_some()
    });
}

/// Presses `key` in an update of its own that draws nothing, as the platform does: the editor
/// hears of the change before it next draws, where the test kit's own `press` draws first, which
/// the editor answers by showing the role's name as saved.
fn key(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| {
        let key = Keystroke::parse_with_os(key, cx.platform_info().os).expect("a key");
        window.dispatch_keystroke(key, cx);
    })
    .unwrap();
}

/// Scrolls `label` into view in the open tab, then clicks it.
fn press_in_panel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    reveal_in(cx, window, label, |window| {
        window.find_all_by_role(Role::TabPanel).into_iter().next()
    });
    click_label(cx, window, label);
}

/// The role's name as the editor shows it.
fn name_shown(window: &Window) -> Option<String> {
    window
        .find_all_by_label(&tr::roles::name_label())
        .into_iter()
        .find_map(|field| field.value().map(str::to_owned))
}

/// `role` as the deployment holds it.
fn role_of(owner: &Client, community: CommunityId, role: RoleId) -> CommunityRole {
    block_on(owner.call(operations::list_roles(&community)))
        .expect("listing the roles")
        .data
        .into_iter()
        .find(|held| held.id == role)
        .expect("the role is still there")
}
