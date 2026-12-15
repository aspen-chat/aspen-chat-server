//! Drives getting into a community headlessly against a running deployment: the home of someone
//! in none, joining with a pasted invite, making a community from the rail, and an invite that
//! has expired, one revoked, and one of a community the reader is already in. Saves a PNG of
//! each state: `cargo run -p aspen_gpui --example joining -- http://127.0.0.1:19460 <directory>`.
//! Registers its accounts, so the deployment must allow registration without an invite. A
//! development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use std::time::Instant;
use support::drive::{click_label, linger, save, sign_in, type_into};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and names every labelled element, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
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
            panic!("the screen did not settle; its labels are {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether the conversation open is the channel named `name`, by its message box.
fn showing(window: &Window, name: &str) -> bool {
    shows(window, &tr::message_placeholder(name))
}

/// Opens the rail's Add a community dialog at joining, and gives it `code`.
fn join_from_rail(cx: &mut HeadlessAppContext, window: AnyWindowHandle, code: &str) {
    click_label(cx, window, &tr::add_community());
    settle(cx, window, |window| shows(window, &tr::join_community()));
    click_label(cx, window, &tr::join_community());
    settle(cx, window, |window| {
        shows(window, &tr::invite_input_label())
    });
    type_into(cx, window, &tr::invite_input_label(), code);
    click_label(cx, window, &tr::r#continue());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let [owner, me] = std::array::from_fn(|_| support::register(&io, &origin));
    let owner = support::signed_in(&io, &origin, &owner);
    let garden = format!("Garden {}", fastrand::u16(..));
    let community = block_on(owner.call(operations::create_community(&request(json!({
        "name": garden,
    })))))
    .expect("making the community")
    .id;
    // A second community, never joined, whose invites are the ones that do not work.
    let elsewhere = block_on(owner.call(operations::create_community(&request(json!({
        "name": format!("Elsewhere {}", fastrand::u16(..)),
    })))))
    .expect("making a second community")
    .id;
    let invite = |community, body: serde_json::Value| {
        block_on(owner.call(operations::create_invite(&community, &request(body))))
            .expect("inviting")
            .code
    };
    let open = invite(community, json!({}));
    let soon = chrono::Utc::now() + chrono::Duration::seconds(3);
    let expiring = invite(elsewhere, json!({ "expiresAt": soon }));
    let revoked = invite(elsewhere, json!({}));
    block_on(owner.call(operations::revoke_invite(&revoked))).expect("revoking");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me);

    // Someone in no community is told so, and offered a way in.
    settle(&mut cx, window, |window| {
        shows(window, &tr::no_communities_heading())
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "empty-home");

    // A pasted code opens its invite screen, and joining opens the community.
    type_into(&mut cx, window, &tr::invite_input_label(), &open);
    click_label(&mut cx, window, &tr::r#continue());
    settle(&mut cx, window, |window| {
        shows(window, &tr::invited_to(&garden))
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "invite-screen");
    click_label(&mut cx, window, &tr::join());
    settle(&mut cx, window, |window| showing(window, "general"));
    // The deployment drops a stream whose reader joins a community no stream of that server
    // reads, and the client resumes within a second or so.
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "joined");

    // The rail's dialog makes a community, which opens.
    click_label(&mut cx, window, &tr::add_community());
    settle(&mut cx, window, |window| {
        shows(window, &tr::create_community())
    });
    save(&mut cx, window, &directory, "add-community");
    click_label(&mut cx, window, &tr::create_community());
    settle(&mut cx, window, |window| {
        shows(window, &tr::community_name_label())
    });
    let made = format!("Made here {}", fastrand::u16(..));
    type_into(&mut cx, window, &tr::community_name_label(), &made);
    click_label(&mut cx, window, &tr::create());
    // The dialog closes once the community is made and read whole, and it opens.
    settle(&mut cx, window, |window| {
        !shows(window, &tr::community_name_label()) && showing(window, "general")
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "community-made");

    // Text that names no invite is refused in the form.
    join_from_rail(&mut cx, window, "not a code");
    settle(&mut cx, window, |window| {
        shows(window, &tr::invite_input_invalid())
    });
    save(&mut cx, window, &directory, "join-not-an-invite");
    // The dialog's close button, which gpui-kit names in English alone.
    click_label(&mut cx, window, "Close");
    linger(&mut cx, window, Duration::from_millis(500));

    // An invite past its end says so, and offers no join.
    let wait = (soon - chrono::Utc::now()).to_std().unwrap_or_default();
    std::thread::sleep(wait + Duration::from_secs(1));
    join_from_rail(&mut cx, window, &expiring);
    settle(&mut cx, window, |window| {
        shows(window, &tr::invite_expired_heading())
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "invite-expired");

    // A revoked invite is said not to be found.
    join_from_rail(&mut cx, window, &revoked);
    settle(&mut cx, window, |window| {
        shows(window, &tr::invite_not_found())
    });
    save(&mut cx, window, &directory, "invite-not-found");

    // An invite of a community the reader is in opens it.
    join_from_rail(&mut cx, window, &open);
    settle(&mut cx, window, |window| {
        shows(window, &tr::already_member(&garden))
    });
    save(&mut cx, window, &directory, "already-member");
    click_label(&mut cx, window, &tr::open_community());
    settle(&mut cx, window, |window| {
        showing(window, "general") && !shows(window, &tr::open_community())
    });
    save(&mut cx, window, &directory, "opened-from-invite");
}
