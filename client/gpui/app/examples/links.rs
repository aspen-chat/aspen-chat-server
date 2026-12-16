//! Drives links in messages headlessly against a running deployment: a link to a message, a
//! channel, a DM, a thread, a community, and the dashboard opening where it leads, flashing the
//! message it names, and what is said where it leads somewhere the reader may not go; and links
//! the system hands the app (`aspen://app/…`), to a channel, to an invite, and to no page. Saves a
//! PNG of each state: `cargo run -p aspen_gpui --example links -- http://127.0.0.1:19460
//! <directory>`. Registers accounts who share a community, so the deployment must allow
//! registration without an invite. A development build only, since the address is plain HTTP at
//! this machine.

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
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{linger, open_app_link, save, sign_in};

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

/// Presses the link in the newest message of the conversation whose message box is labelled
/// `box_label` until the screen is `done`: the message posted from another session may not
/// have arrived when first pressed. A press that left the conversation is not pressed again:
/// what it opened may take longer than one wait to finish arriving.
fn follow_newest_link(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    box_label: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    for _ in 0..5 {
        let still_here = cx
            .update_window(window, |_, window, _| shows(window, box_label))
            .unwrap();
        if !still_here {
            break;
        }
        click_newest_text(cx, window, box_label, px(20.));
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

/// Whether the conversation open is the channel named `name`, by its message box.
fn showing(window: &Window, name: &str) -> bool {
    shows(window, &tr::message_placeholder(name))
}

/// Clicks the newest message's last line of text, `into` it, in the conversation whose message
/// box is labelled `box_label`: its body's column starts 4rem past the channel list's edge, and
/// its last line ends a little above the box.
fn click_newest_text(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    box_label: &str,
    into: Pixels,
) {
    cx.update_window(window, |_, window, cx| {
        let composer = window.find_by_label(box_label).bounds();
        // The edge the channel list is sized by lies on its end.
        let edge = window.find("pane-edge").bounds().center().x;
        let at = point(edge + px(64.) + into, composer.origin.y - px(46.));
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
    settle(&mut cx, window, |window| showing(window, "general"));
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    links_in_messages(
        &mut cx, window, &origin, &me, &pal, &stranger, community, general, &directory,
    );
    app_links(&mut cx, window, &me, &stranger, community, &directory);
}

/// Links the system hands the app (`aspen://app/…`): a channel's opens it, an invite's shows
/// the invite, and one naming no route of the app says there is nothing there, with a way home.
fn app_links(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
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
    settle(cx, window, |window| showing(window, "random"));
    save(cx, window, directory, "app-link-channel");

    let theirs_name = format!("Theirs {}", fastrand::u16(..));
    let theirs = block_on(
        stranger
            .client
            .call(operations::create_community(&request(json!({
                "name": theirs_name,
            })))),
    )
    .expect("making the stranger's community")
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
        !shows(window, &tr::not_found_heading())
            && shows(window, &tr::message_placeholder("general"))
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
    click_role_starting(cx, window, Role::ListBoxOption, "random");
    settle(cx, window, |window| showing(window, "random"));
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
    settle(cx, window, |window| showing(window, "general"));
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "link-to-message");

    // A link to a channel opens it at its newest messages.
    click_role_starting(cx, window, Role::ListBoxOption, "random");
    settle(cx, window, |window| showing(window, "random"));
    pal.post(random, &place(community, general));
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, &tr::message_placeholder("random"), |window| {
        showing(window, "general")
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "link-to-channel");

    // A link to a DM opens the DMs at it.
    let dm = block_on(me.client.call(operations::open_dm(&request(json!({
        "recipients": [pal.id],
    })))))
    .expect("opening a DM")
    .id;
    pal.post(dm, "Here is our DM.");
    pal.post(general, &format!("{base}/dms/{}", dm.0));
    linger(cx, window, Duration::from_millis(500));
    let in_dm = tr::dms::placeholder(&pal.name);
    follow_newest_link(cx, window, &tr::message_placeholder("general"), |window| {
        shows(window, &in_dm)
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
    follow_newest_link(cx, window, &in_dm, |window| {
        showing(window, "general") && shows(window, &tr::threads::close())
    });
    save(cx, window, directory, "link-to-thread");
    support::drive::click_label(cx, window, &tr::threads::close());
    settle(cx, window, |window| !shows(window, &tr::threads::close()));

    // A link to another community of the caller's opens it at its landing channel.
    let elsewhere_name = format!("Elsewhere {}", fastrand::u16(..));
    let elsewhere = block_on(me.client.call(operations::create_community(&request(json!({
        "name": elsewhere_name,
    })))))
    .expect("making a second community")
    .id;
    pal.post(general, &format!("{base}/communities/{}", elsewhere.0));
    linger(cx, window, Duration::from_millis(800));
    follow_newest_link(cx, window, &tr::message_placeholder("general"), |window| {
        shows(window, &elsewhere_name) && showing(window, "general")
    });
    save(cx, window, directory, "link-to-community");

    // A channel of a community the caller is not in is said to be one they do not belong to.
    let theirs = block_on(
        stranger
            .client
            .call(operations::create_community(&request(json!({
                "name": "Not yours",
            })))),
    )
    .expect("making the stranger's community");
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
    follow_newest_link(cx, window, &tr::message_placeholder("general"), |window| {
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
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    let theirs_dm = block_on(pal.client.call(operations::open_dm(&request(json!({
        "recipients": [stranger.id],
    })))))
    .expect("opening a DM between others")
    .id;
    click_role_starting(cx, window, Role::Link, &tr::dms::label());
    click_role_starting(cx, window, Role::ListBoxOption, &pal.name);
    settle(cx, window, |window| shows(window, &in_dm));
    pal.post(dm, &format!("{base}/dms/{}", theirs_dm.0));
    linger(cx, window, Duration::from_millis(500));
    follow_newest_link(cx, window, &in_dm, |window| {
        shows(window, &tr::dms::not_found())
    });
    save(cx, window, directory, "link-not-in-dm");

    // A message deleted, and one the reader may not read, are said to be so where they would be.
    let gone = pal.post(general, "Soon gone.");
    block_on(pal.client.call(operations::delete_message(&gone))).expect("deleting a message");
    let unreadable = stranger.post(their_channel, "Only for my community.");
    click_role_starting(cx, window, Role::ListBoxOption, &pal.name);
    settle(cx, window, |window| shows(window, &in_dm));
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
    follow_newest_link(cx, window, &in_dm, |window| {
        !shows(window, &in_dm) && shows(window, &tr::admin::not_allowed())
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
