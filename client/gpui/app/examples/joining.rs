//! Drives getting into a community headlessly against a running deployment: the home of someone
//! in none, joining with a pasted invite, making a community from the rail, an invite that has
//! expired, one revoked, and one of a community the reader is already in, and a community's
//! invites as a member and as its owner, the QR code read back from the screen. Saves a PNG of
//! each state: `cargo run -p aspen_gpui --example joining -- http://127.0.0.1:19460 <directory>`.
//! Registers its accounts, so the deployment must allow registration without an invite. A
//! development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{UserPreferencesPatch, operations};
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{AccountValue, DEVELOPER_MODE, PreferenceStore};
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use std::time::Instant;
use support::drive::{click_label, linger, save, shows_box, sign_in, type_into};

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

/// The link a QR code on the window's screen holds; the screen holds one.
fn scanned(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
    let screen = cx.capture_screenshot(window).unwrap();
    let mut prepared =
        rqrr::PreparedImage::prepare(image::DynamicImage::ImageRgba8(screen).to_luma8());
    let grids = prepared.detect_grids();
    assert_eq!(grids.len(), 1, "one code on the screen");
    grids[0].decode().expect("the code on the screen scans").1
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
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": garden,
        })),
    )))
    .expect("making the community")
    .record
    .id;
    // A second community, never joined, whose invites are the ones that do not work.
    let elsewhere = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": format!("Elsewhere {}", fastrand::u16(..)),
        })),
    )))
    .expect("making a second community")
    .record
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
    settle(&mut cx, window, |window| shows_box(window, "general"));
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
        !shows(window, &tr::community_name_label()) && shows_box(window, "general")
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
        shows_box(window, "general") && !shows(window, &tr::open_community())
    });
    save(&mut cx, window, &directory, "opened-from-invite");

    // A member without Manage invites is shown their own invites alone, and makes one with a
    // code the deployment chooses.
    click_label(&mut cx, window, &tr::invite_people());
    settle(&mut cx, window, |window| {
        shows(window, &tr::no_invites_yet())
    });
    assert!(
        !shows_in(&mut cx, window, &open) && !shows_in(&mut cx, window, &tr::custom_invite_code()),
        "a member is shown neither the owner's invite nor a code of their own to choose"
    );
    save(&mut cx, window, &directory, "invites-member");
    click_label(&mut cx, window, "Close");
    linger(&mut cx, window, Duration::from_millis(500));

    // The community the reader made is theirs to manage: an invite that has ended says so, and
    // one made with a code and an end of their choosing shows its code, which holds its link.
    let mine = support::signed_in(&io, &origin, &me);
    let made_id = block_on(mine.call(operations::list_user_communities(
        &"@me".to_owned(),
        &operations::ListUserCommunitiesQuery { include: None },
    )))
    .expect("reading the reader's communities")
    .data
    .into_iter()
    .find(|held| held.name == made)
    .expect("the community made")
    .id;
    let ended_soon = chrono::Utc::now() + chrono::Duration::seconds(2);
    let ended = block_on(mine.call(operations::create_invite(
        &made_id,
        &request(json!({ "expiresAt": ended_soon })),
    )))
    .expect("inviting")
    .code;
    std::thread::sleep(
        (ended_soon - chrono::Utc::now())
            .to_std()
            .unwrap_or_default()
            + Duration::from_secs(1),
    );
    click_label(&mut cx, window, &made);
    // Its channels are named as the other's are, so nothing tells the switch but time.
    linger(&mut cx, window, Duration::from_millis(500));
    click_label(&mut cx, window, &tr::invite_people());
    settle(&mut cx, window, |window| {
        shows(window, &ended) && shows(window, &tr::expired())
    });
    click_label(&mut cx, window, &tr::expiry_label());
    settle(&mut cx, window, |window| shows(window, &tr::expiry::day()));
    click_label(&mut cx, window, &tr::expiry::day());
    let code = format!("garden{}", fastrand::u16(..));
    type_into(&mut cx, window, &tr::custom_invite_code(), &code);
    click_label(&mut cx, window, &tr::create_invite());
    settle(&mut cx, window, |window| {
        shows(window, &tr::qr::invite_label(&code))
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "invite-made");
    let web_client = block_on(mine.call(operations::get_deployment_profile()))
        .expect("reading the deployment's profile")
        .web_client_url;
    let domain = block_on(mine.call(operations::auth_methods(&Default::default())))
        .expect("reading the deployment's methods")
        .federation_domain;
    let link = format!(
        "{web_client}/invite/{code}{}",
        domain
            .map(|domain| format!("?at={domain}"))
            .unwrap_or_default()
    );
    assert_eq!(scanned(&mut cx, window), link);
    let held = block_on(mine.call(operations::get_invite(&code, &no_include())))
        .expect("reading the invite made")
        .data;
    let lasts = held.expires_at.expect("an end") - chrono::Utc::now();
    assert!(
        (lasts - chrono::Duration::days(1)).num_minutes().abs() < 5,
        "made to last a day: {lasts}"
    );

    // Its link is copied, its end changed to never, and it is revoked.
    // The invite just made is the newest, at the top.
    click_first(&mut cx, window, &tr::copy_link());
    settle(&mut cx, window, |window| shows(window, &tr::copied()));
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(link.as_str()));
    click_label(&mut cx, window, &tr::change_invite_expiry(&code));
    settle(&mut cx, window, |window| {
        shows(window, &tr::expiry::never())
    });
    click_label(&mut cx, window, &tr::expiry::never());
    settle(&mut cx, window, |window| {
        shows(window, &tr::never_expires())
    });
    // The app shows the change by its event, which the deployment publishes just before it
    // commits, so a read may still find the end the invite had.
    settle(&mut cx, window, |_| {
        block_on(mine.call(operations::get_invite(&code, &no_include())))
            .expect("reading the invite changed")
            .data
            .expires_at
            .is_none()
    });

    // With the ID wizard on, written from another device, each invite offers Copy invite ID,
    // which copies its code, as the TypeScript client's does.
    block_on(mine.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[AccountValue::new(
            &DEVELOPER_MODE,
            &true,
        )])),
    )))
    .expect("turning developer mode on");
    let copy_id = tr::bots::copy_id(tr::bots::id_of::invite());
    settle(&mut cx, window, |window| shows(window, &copy_id));
    save(&mut cx, window, &directory, "invite-copy-id");
    click_first(&mut cx, window, &copy_id);
    settle(&mut cx, window, |window| {
        shows(window, &tr::bots::copied_id(tr::bots::id_of::invite()))
    });
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some(code.as_str()),
        "Copy invite ID copied its code"
    );

    let rows = cx
        .update_window(window, |_, window, _| {
            window.find_all_by_label(&tr::revoke()).len()
        })
        .unwrap();
    click_first(&mut cx, window, &tr::revoke());
    settle(&mut cx, window, |window| {
        window.find_all_by_label(&tr::revoke()).len() == rows - 1
    });
    save(&mut cx, window, &directory, "invite-revoked");
    let gone = block_on(mine.call(operations::get_invite(&code, &no_include())));
    assert!(
        gone.is_err_and(|error| error.is(aspen_client_api::ProblemCode::NotFound)),
        "revoked on the deployment"
    );
}

/// Clicks the topmost of the elements labelled `label`.
fn click_first(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let first = window.find_all_by_label(label).remove(0);
        support::drive::click(window, &first, cx);
    })
    .unwrap();
}

fn no_include() -> operations::GetInviteQuery {
    operations::GetInviteQuery { include: None }
}

/// Whether the window shows `label`, drawn afresh.
fn shows_in(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shows(window, label)
    })
    .unwrap()
}
