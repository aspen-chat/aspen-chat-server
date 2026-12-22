//! Drives links in messages headlessly against a running deployment: a link to a message, a
//! channel, a DM, a thread, a community, and the dashboard opening where it leads, flashing the
//! message it names, and what is said where it leads somewhere the reader may not go; and links
//! the system hands the app (`aspen://app/…`), to a channel (signed in, and signed out, where it
//! opens once the reader signs in), to an invite, to another device's
//! sign-in code, opening on a screen of its own, and to no page; and a sign-in code this device
//! shows, blurred once it stops working. At a message, until the reader scrolls on from it, a
//! channel, and a thread it checks the address the web build's page would show. Saves a PNG of
//! each state: `cargo run -p aspen_gpui --example links -- http://127.0.0.1:19460 <directory>`.
//! Registers accounts who share a community, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::{CreateMessageAnswer, ListChannelMessagesQuery};
use aspen_client_core::admin::{AdminTab, tab_label};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{BoxOf, linger, newest_text, open_app_link, save, shows_box, sign_in};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and names every labelled element, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    if !settled_within(cx, window, Duration::from_secs(20), &mut done) {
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
}

/// Whether the screen comes to be `done` within `limit`.
fn settled_within(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    limit: Duration,
    done: &mut impl FnMut(&mut Window) -> bool,
) -> bool {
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
            return true;
        }
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Presses the link in the newest message of the conversation whose message box is `of` until
/// the screen is `done`: the message posted from another session may not
/// have arrived when first pressed. A press that left the conversation is not pressed again:
/// what it opened may take longer than one wait to finish arriving.
fn follow_newest_link(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    of: BoxOf<'_>,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    for _ in 0..5 {
        let still_here = cx
            .update_window(window, |_, window, _| shows_box(window, of))
            .unwrap();
        if !still_here {
            break;
        }
        click_newest_text(cx, window, of, px(20.));
        if settled_within(cx, window, Duration::from_secs(2), &mut done) {
            return;
        }
    }
    settle(cx, window, done);
}

/// One account the drive uses: its name, its id, and a session for checking what it holds.
struct Person {
    name: String,
    id: UserId,
    client: Client,
}

impl Person {
    fn new(io: &Io, origin: &str, name: String) -> Person {
        let client = support::signed_in(io, origin, &name);
        let id = client.session().expect("signed in").user_id;
        Person { name, id, client }
    }

    /// Posts `content` in `channel`, returning the message.
    fn post(&self, channel: ChannelId, content: &str) -> MessageId {
        match block_on(self.client.call(operations::create_message(
            &channel,
            &request(json!({ "content": content })),
        )))
        .expect("posting")
        {
            CreateMessageAnswer::Status201(message) => message.id,
            CreateMessageAnswer::Status202(_) => panic!("the message was held"),
        }
    }
}

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Clicks the newest message's last line of text, `into` it, in the conversation whose message
/// box is `of`: its body's column starts 4rem past the channel list's edge, and
/// its last line ends a little above the box.
fn click_newest_text(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    of: BoxOf<'_>,
    into: Pixels,
) {
    cx.update_window(window, |_, window, cx| {
        let at = newest_text(window, of, into);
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

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let names: [String; 3] = std::array::from_fn(|_| support::register(&io, &origin));
    let seeded = support::seed_community(&io, &origin, &names[0], &names[1]);
    let [me, pal, stranger] = names.map(|name| Person::new(&io, &origin, name));
    let general = seeded.channel;
    let community = block_on(me.client.call(operations::get_channel(&general)))
        .expect("reading general")
        .community
        .expect("general is a community's");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    links_in_messages(
        &mut cx, window, &origin, &me, &pal, &stranger, community, general, &directory,
    );
    app_links(
        &mut cx, window, &io, &origin, &me, &stranger, community, &directory,
    );
    sign_in_codes(&mut cx, window, &io, &origin, &directory);
}

/// A channel's link handed to a signed-out install leaves the sign-in screen showing, as the
/// TypeScript client's router does at the link's path, and opens once the reader signs in.
fn signed_out_channel_link(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    me: &Person,
    community: CommunityId,
    channel: ChannelId,
    directory: &Path,
) {
    let window = support::drive::open(cx, io, support::drive::fresh_profile());
    support::drive::answer_yes(cx, window);
    settle(cx, window, |window| {
        shows(window, &tr::deployment_url_label())
    });
    open_app_link(
        cx,
        window,
        &format!(
            "aspen://app/communities/{}/channels/{}",
            community.0, channel.0
        ),
    );
    linger(cx, window, Duration::from_millis(500));
    assert!(
        cx.update_window(window, |_, window, _| shows(
            window,
            &tr::deployment_url_label()
        ))
        .unwrap(),
        "the sign-in screen stays while the link waits"
    );
    save(cx, window, directory, "app-link-signed-out");
    support::drive::type_into(cx, window, &tr::deployment_url_label(), origin);
    support::drive::click_label(cx, window, &tr::r#continue());
    settle(cx, window, |window| shows(window, &tr::username_label()));
    support::drive::type_into(cx, window, &tr::username_label(), &me.name);
    support::drive::type_into(cx, window, &tr::password_label(), support::PASSWORD);
    support::drive::press(cx, window, "enter");
    settle(cx, window, |window| shows_box(window, "random"));
    save(cx, window, directory, "app-link-signed-in");
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
}

/// Another device's sign-in code handed to the app opens on a screen of its own, which leaving
/// takes home; and a code this device shows, offering its account, is blurred under what says
/// it is spent once it stops working, so nothing scans it.
fn sign_in_codes(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    directory: &Path,
) {
    let phone = support::client(io, origin);
    let (link, _) =
        block_on(phone.start_device_link("Driver phone")).expect("the other device's code");
    let server: String = url::form_urlencoded::byte_serialize(origin.as_bytes()).collect();
    open_app_link(
        cx,
        window,
        &format!("aspen://app/device-link?server={server}#{}", link.id),
    );
    settle(cx, window, |window| {
        shows(window, &tr::device_link::screen_heading())
            && shows(window, &tr::device_link::approve())
            && !shows_box(window, "general")
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "app-link-sign-in-code");
    support::drive::click_label(cx, window, &tr::device_link::decline());
    settle(cx, window, |window| {
        !shows(window, &tr::device_link::screen_heading()) && shows_box(window, "general")
    });

    support::drive::click_label(cx, window, &tr::settings::title());
    support::drive::show_section(cx, window, Section::Account);
    support::drive::click_label(cx, window, &tr::security::open());
    settle(cx, window, |window| {
        shows(window, &tr::security::change_password())
    });
    support::drive::reveal(cx, window, &tr::device_link::offer());
    support::drive::click_label(cx, window, &tr::device_link::offer());
    settle(cx, window, |window| {
        shows(window, &tr::device_link::code_label())
    });
    linger(cx, window, Duration::from_millis(500));
    // The code drawn is read back as a scanner would, for its id.
    let shown = cx.capture_screenshot(window).unwrap();
    let mut prepared = rqrr::PreparedImage::prepare(image::DynamicImage::from(shown).to_luma8());
    let grids = prepared.detect_grids();
    let scanned = grids
        .iter()
        .find_map(|grid| grid.decode().ok())
        .expect("the code shown scans")
        .1;
    let id = url::Url::parse(&scanned)
        .expect("the code is a link")
        .fragment()
        .expect("the link names its code")
        .to_owned();
    block_on(phone.cancel_device_link(&id)).expect("ending the code");
    // A headless app's timers fire only as its clock is moved on, and the code's poll runs on
    // one.
    let started = Instant::now();
    while !settled_within(cx, window, Duration::ZERO, &mut |window| {
        shows(window, &tr::device_link::expired())
    }) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the code never said it was spent"
        );
        cx.advance_clock(Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(50));
    }
    linger(cx, window, Duration::from_millis(500));
    let blurred = cx.capture_screenshot(window).unwrap();
    assert!(
        rqrr::PreparedImage::prepare(image::DynamicImage::from(blurred).to_luma8())
            .detect_grids()
            .iter()
            .all(|grid| grid.decode().is_err()),
        "a spent code does not scan"
    );
    save(cx, window, directory, "sign-in-code-expired");
}

/// Waits for the page address of what `window` shows to be `expected`.
fn addressed(cx: &mut HeadlessAppContext, window: AnyWindowHandle, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let shown = support::drive::shown_path(cx, window);
        if shown.as_deref() == Some(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the address is {shown:?}, not {expected:?}"
        );
        linger(cx, window, Duration::from_millis(100));
    }
}

/// Links the system hands the app (`aspen://app/…`): a channel's opens it, an invite's shows
/// the invite, and one naming no route of the app says there is nothing there, with a way home.
#[expect(
    clippy::too_many_arguments,
    reason = "a step of the driver, given what it reaches"
)]
fn app_links(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    me: &Person,
    stranger: &Person,
    community: CommunityId,
    directory: &Path,
) {
    let random = block_on(
        me.client
            .call(operations::list_community_channels(&community)),
    )
    .expect("listing the channels")
    .data
    .into_iter()
    .find(|channel| channel.name == "random")
    .expect("the seeded community has random")
    .id;
    open_app_link(
        cx,
        window,
        &format!(
            "aspen://app/communities/{}/channels/{}",
            community.0, random.0
        ),
    );
    settle(cx, window, |window| shows_box(window, "random"));
    save(cx, window, directory, "app-link-channel");
    signed_out_channel_link(cx, io, origin, me, community, random, directory);

    let theirs_name = format!("Theirs {}", fastrand::u16(..));
    let theirs = block_on(stranger.client.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": theirs_name,
        })),
    )))
    .expect("making the stranger's community")
    .record
    .id;
    let invite = block_on(
        stranger
            .client
            .call(operations::create_invite(&theirs, &request(json!({})))),
    )
    .expect("inviting");
    open_app_link(cx, window, &format!("aspen://app/invite/{}", invite.code));
    settle(cx, window, |window| {
        shows(window, &tr::invited_to(&theirs_name))
    });
    save(cx, window, directory, "app-link-invite");

    open_app_link(cx, window, "aspen://app/no/such/page");
    settle(cx, window, |window| {
        shows(window, &tr::not_found_heading()) && shows(window, &tr::back_home())
    });
    save(cx, window, directory, "app-link-not-found");
    support::drive::click_label(cx, window, &tr::back_home());
    settle(cx, window, |window| {
        !shows(window, &tr::not_found_heading()) && shows_box(window, "general")
    });
}

/// A link to each place pressed in turn, each posted by `pal` as the newest message of the
/// conversation shown.
#[allow(clippy::too_many_arguments)]
fn links_in_messages(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    origin: &str,
    me: &Person,
    pal: &Person,
    stranger: &Person,
    community: CommunityId,
    general: ChannelId,
    directory: &Path,
) {
    let base = origin.trim_end_matches('/');
    let channels = block_on(
        me.client
            .call(operations::list_community_channels(&community)),
    )
    .expect("listing the channels")
    .data;
    let random = channels
        .iter()
        .find(|channel| channel.name == "random")
        .expect("the seeded community has random")
        .id;
    // A message of general's history that its first page does not hold.
    let far_back = block_on(pal.client.call(operations::list_channel_messages(
        &general,
        &ListChannelMessagesQuery {
            limit: Some(100),
            ..Default::default()
        },
    )))
    .expect("reading general")
    .data
    .into_iter()
    .find(|message| message.content.ends_with("(1)"))
    .expect("general holds its second seeded message")
    .id;
    let place = |community: CommunityId, channel: ChannelId| {
        format!("{base}/communities/{}/channels/{}", community.0, channel.0)
    };

    // A message linked to is shown beneath the link, read for a message that arrived by event;
    // the way to it opens its channel around it, flashed.
    click_role_starting(cx, window, Role::Link, "random");
    settle(cx, window, |window| shows_box(window, "random"));
    pal.post(
        random,
        &format!("{}/messages/{}", place(community, general), far_back.0),
    );
    settle(cx, window, |window| {
        shows(window, &tr::reports::jump_to_message())
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "linked-message");
    click_role_starting(cx, window, Role::Link, &tr::reports::jump_to_message());
    settle(cx, window, |window| shows_box(window, "general"));
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "link-to-message");
    // The address names the message until the reader scrolls on from it.
    let path = |channel: ChannelId| format!("/communities/{}/channels/{}", community.0, channel.0);
    addressed(
        cx,
        window,
        &format!("{}/messages/{}", path(general), far_back.0),
    );
    cx.update_window(window, |_, window, cx| {
        window.scroll(
            SharedString::from("messages"),
            ScrollDelta::Pixels(point(px(0.), px(-40.))),
            cx,
        )
    })
    .unwrap();
    addressed(cx, window, &path(general));
    every_own_scroll_leaves_a_link(
        cx,
        window,
        &format!("{}/messages/{}", path(general), far_back.0),
        &path(general),
        directory,
    );

    // A link to a channel opens it at its newest messages.
    click_role_starting(cx, window, Role::Link, "random");
    settle(cx, window, |window| shows_box(window, "random"));
    addressed(cx, window, &path(random));
    pal.post(random, &place(community, general));
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, BoxOf::Channel("random"), |window| {
        shows_box(window, "general")
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "link-to-channel");
    addressed(cx, window, &path(general));

    // A link to a DM opens the DMs at it.
    let dm = block_on(me.client.call(operations::open_dm(&request(json!({
        "recipients": [pal.id],
    })))))
    .expect("opening a DM")
    .id;
    pal.post(dm, "Here is our DM.");
    pal.post(general, &format!("{base}/dms/{}", dm.0));
    linger(cx, window, Duration::from_millis(500));
    let in_dm = BoxOf::Dm(&pal.name);
    follow_newest_link(cx, window, BoxOf::Channel("general"), |window| {
        shows_box(window, in_dm)
    });
    save(cx, window, directory, "link-to-dm");

    // A link to a thread opens its channel with the thread beside it.
    let starter = pal.post(general, "A thread starts here.");
    let thread = block_on(pal.client.call(operations::open_thread(&starter)))
        .expect("starting a thread")
        .id;
    block_on(pal.client.call(operations::reply_in_thread(
        &starter,
        &request(json!({ "content": "The first reply." })),
    )))
    .expect("replying in the thread");
    pal.post(
        dm,
        &format!("{}/threads/{}", place(community, general), thread.0),
    );
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, in_dm, |window| {
        shows_box(window, "general") && shows(window, &tr::threads::close())
    });
    save(cx, window, directory, "link-to-thread");
    addressed(
        cx,
        window,
        &format!("{}/threads/{}", path(general), thread.0),
    );
    // Below the thread's starter, whose reply count opens the thread when pressed, a plain line,
    // so a press at the newest message made before the next link arrives presses nothing.
    pal.post(general, "Past the thread.");
    support::drive::click_label(cx, window, &tr::threads::close());
    settle(cx, window, |window| !shows(window, &tr::threads::close()));
    addressed(cx, window, &path(general));

    // A link to another community of the caller's opens it at its landing channel.
    let elsewhere_name = format!("Elsewhere {}", fastrand::u16(..));
    let elsewhere = block_on(me.client.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": elsewhere_name,
        })),
    )))
    .expect("making a second community")
    .record
    .id;
    pal.post(general, &format!("{base}/communities/{}", elsewhere.0));
    linger(cx, window, Duration::from_millis(800));
    // The rail names the community from the start, so its general is told apart from this one's
    // by the random channel only this one has.
    follow_newest_link(cx, window, BoxOf::Channel("general"), |window| {
        shows(window, &elsewhere_name) && shows_box(window, "general") && !shows(window, "random")
    });
    save(cx, window, directory, "link-to-community");

    // A channel of a community the caller is not in is said to be one they do not belong to.
    let theirs = block_on(stranger.client.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": "Not yours",
        })),
    )))
    .expect("making the stranger's community")
    .record;
    let their_channel = support::default_channel(&theirs);
    let theirs = theirs.id;
    me.post(
        block_on(
            me.client
                .call(operations::list_community_channels(&elsewhere)),
        )
        .expect("listing the second community's channels")
        .data
        .iter()
        .find(|channel| channel.name == "general")
        .expect("a community starts with general")
        .id,
        &place(theirs, their_channel),
    );
    linger(cx, window, Duration::from_millis(800));
    follow_newest_link(cx, window, BoxOf::Channel("general"), |window| {
        shows(window, &tr::community_not_found())
    });
    save(cx, window, directory, "link-not-a-member");

    // A DM of others' is said not to be found.
    let invite = block_on(
        me.client
            .call(operations::create_invite(&community, &request(json!({})))),
    )
    .expect("inviting");
    block_on(stranger.client.call(operations::join_community(
        &community,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    let theirs_dm = block_on(pal.client.call(operations::open_dm(&request(json!({
        "recipients": [stranger.id],
    })))))
    .expect("opening a DM between others")
    .id;
    click_role_starting(cx, window, Role::Link, &tr::dms::label());
    click_role_starting(cx, window, Role::Link, &pal.name);
    settle(cx, window, |window| shows_box(window, in_dm));
    pal.post(dm, &format!("{base}/dms/{}", theirs_dm.0));
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, in_dm, |window| {
        shows(window, &tr::dms::not_found())
    });
    save(cx, window, directory, "link-not-in-dm");

    // A message deleted, and one the reader may not read, are said to be so where they would be.
    let gone = pal.post(general, "Soon gone.");
    block_on(pal.client.call(operations::delete_message(&gone))).expect("deleting a message");
    let unreadable = stranger.post(their_channel, "Only for my community.");
    click_role_starting(cx, window, Role::Link, &pal.name);
    settle(cx, window, |window| shows_box(window, in_dm));
    pal.post(
        dm,
        &format!(
            "{}/messages/{}\n{}/messages/{}",
            place(community, general),
            gone.0,
            place(theirs, their_channel),
            unreadable.0,
        ),
    );
    settle(cx, window, |window| {
        shows(window, &tr::reports::embed_deleted())
            && shows(window, &tr::reports::embed_unavailable())
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "linked-gone-and-unreadable");

    // A link to the dashboard opens it here, which tells someone it does not offer it to so,
    // rather than leaving for the browser.
    pal.post(dm, &format!("{base}/admin/roles"));
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, in_dm, |window| {
        !shows_box(window, in_dm) && shows(window, &tr::admin::not_allowed())
    });
    let tabs = cx
        .update_window(window, |_, window, _| {
            shows(window, &tab_label(AdminTab::Roles))
        })
        .unwrap();
    assert!(
        !tabs,
        "the dashboard offers no tabs to someone it is not for"
    );
    assert_eq!(
        cx.opened_url(),
        None,
        "a link to the home's dashboard opens nothing in the browser"
    );
    save(cx, window, directory, "link-to-dashboard");
}

/// A message row wholly in view and where it stands: what tells that the list moved.
fn a_drawn_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
) -> (ElementId, Bounds<Pixels>) {
    cx.update_window(window, |_, window, _| {
        let elements = window.elements();
        let list = elements
            .iter()
            .find(|element| element.path().last() == Some(&ElementId::Name("messages".into())))
            .expect("the message list")
            .bounds();
        elements
            .into_iter()
            .find_map(|element| match element.path().last() {
                Some(ElementId::Name(name))
                    if name.starts_with("message-")
                        && element.bounds().top() >= list.top()
                        && element.bounds().bottom() <= list.bottom() =>
                {
                    Some((ElementId::Name(name.clone()), element.bounds()))
                }
                _ => None,
            })
    })
    .unwrap()
    .expect("the list draws a message wholly in view")
}

/// Where the row `id` stands now, `None` once it is not drawn.
fn row_bounds(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    id: &ElementId,
) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        window
            .elements()
            .into_iter()
            .find(|element| element.path().last() == Some(id))
            .map(|element| element.bounds())
    })
    .unwrap()
}

/// Waits until `row` stands somewhere other than where it stood: the list moved.
fn moved_from(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    (id, from): &(ElementId, Bounds<Pixels>),
    by: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while row_bounds(cx, window, id) == Some(*from) {
        assert!(Instant::now() < deadline, "{by} never moved the list");
        linger(cx, window, Duration::from_millis(50));
    }
}

/// The linked message leaves the address on each of the reader's own ways of moving the list
/// (the scrollbar, Page Down, and the arrow keys moving focus past the view), and not while the
/// list stays put, though its files load and focus moves within the view.
fn every_own_scroll_leaves_a_link(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    linked: &str,
    unlinked: &str,
    directory: &Path,
) {
    let reopen = |cx: &mut HeadlessAppContext| {
        click_role_starting(cx, window, Role::Link, "random");
        settle(cx, window, |window| shows_box(window, "random"));
        click_role_starting(cx, window, Role::Link, &tr::reports::jump_to_message());
        settle(cx, window, |window| shows_box(window, "general"));
        addressed(cx, window, linked);
        linger(cx, window, Duration::from_millis(1500));
        addressed(cx, window, linked);
    };
    // Focus in a row the list draws whole, by a press on its empty end.
    let focus_a_row = |cx: &mut HeadlessAppContext| {
        let (_, row) = a_drawn_row(cx, window);
        // Clear of the scrollbar, which stands over the rows' ends.
        let at = point(row.right() - px(40.), row.bottom() - px(4.));
        cx.update_window(window, |_, window, cx| {
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        linger(cx, window, Duration::from_millis(300));
        let focused = cx
            .update_window(window, |_, window, _| {
                window
                    .elements()
                    .into_iter()
                    .filter(|element| element.try_focused().ok().flatten() == Some(true))
                    .map(|element| format!("{:?}", element.path()))
                    .collect::<Vec<_>>()
            })
            .unwrap();
        assert!(
            focused.iter().any(|path| path.contains("Name(\"message-")),
            "focus is not in a row but in {focused:?}"
        );
        addressed(cx, window, linked);
    };

    // The scrollbar pressed and dragged up.
    reopen(cx);
    let from = a_drawn_row(cx, window);
    cx.update_window(window, |_, window, cx| {
        let list = window
            .elements()
            .into_iter()
            .find(|element| element.path().last() == Some(&ElementId::Name("messages".into())))
            .expect("the message list")
            .bounds();
        let x = list.right() - px(5.);
        window.drag(
            point(x, list.center().y),
            point(x, list.top() + px(20.)),
            cx,
        )
    })
    .unwrap();
    moved_from(cx, window, &from, "the scrollbar's drag");
    save(cx, window, directory, "link-left-by-the-scrollbar");
    addressed(cx, window, unlinked);

    // Page Down, from the row focus is in.
    reopen(cx);
    focus_a_row(cx);
    let from = a_drawn_row(cx, window);
    support::drive::press(cx, window, "pagedown");
    moved_from(cx, window, &from, "Page Down");
    addressed(cx, window, unlinked);

    // Down moves focus a row at a time; the link holds while the rows are in view, and goes
    // once the list moves to show the one focused.
    reopen(cx);
    focus_a_row(cx);
    let from = a_drawn_row(cx, window);
    let mut presses = 0;
    loop {
        support::drive::press(cx, window, "down");
        linger(cx, window, Duration::from_millis(300));
        if row_bounds(cx, window, &from.0) != Some(from.1) {
            break;
        }
        assert_eq!(
            support::drive::shown_path(cx, window).as_deref(),
            Some(linked),
            "focus moving within the view kept the link"
        );
        presses += 1;
        assert!(presses < 40, "Down never moved the list");
    }
    addressed(cx, window, unlinked);
}

/// Clicks the element of `role` whose label starts with `start`, once one shows.
fn click_role_starting(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    role: Role,
    start: &str,
) {
    let find = |window: &Window| {
        window.find_all_by_role(role).into_iter().find(|element| {
            element
                .label()
                .is_some_and(|label| label.starts_with(start))
        })
    };
    settle(cx, window, |window| find(window).is_some());
    cx.update_window(window, |_, window, cx| {
        let element = find(window).unwrap();
        support::drive::click(window, &element, cx);
    })
    .unwrap();
}
