//! Drives polls and the system notices headlessly against a running deployment, checking what
//! the deployment holds after each change and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example polls -- <origin> <directory> <operator command…>`, where
//! the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! An owner makes a community, which a second account joins: the join is announced in its
//! default channel, and, with the deployment's large-community threshold set to two members while
//! it runs (`settings set --large-community-members 2`, set back at the end), so is the
//! community's growing large. The owner then opens a poll from the message box (an emoji on one
//! option, write-ins allowed), votes, sees the other account's vote and write-in arrive, writes in
//! an answer of their own, lists who voted for one answer, removes the other's write-in, and
//! closes the poll, whose closing is announced. Calls leave their notices only when a voice server
//! reports one, which no request can do; `core::notices`' tests hold their words. Registers two
//! accounts, so the deployment must allow registration without an invite. A development build
//! only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations::{self, GetPollQuery};
use aspen_client_api::{WriteInRequest, WriteInRequestLabel};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::polls::{Outcome, choice_name, outcome, outcome_text, total_votes};
use aspen_client_io::Io;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::{Message, Poll};
use aspen_wire::{ChannelId, PollId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::admin::Setting;
use support::drive::{
    click, click_label, click_within, in_scope, input, linger, press, save, shows_box, sign_in,
    type_into,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

const QUESTION: &str = "Where shall we meet?";
const OPTIONS: [&str; 3] = ["The library", "The park", "The café"];
/// What the other account writes in, which the owner, the poll's creator, then removes.
const THEIRS: &str = "The station";
const MINE: &str = "The pier";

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

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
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
}

fn newest(reader: &Person, channel: ChannelId) -> Vec<Message> {
    support::newest_messages(&reader.client, channel, 20)
}

fn poll(reader: &Person, poll: PollId) -> Poll {
    block_on(
        reader
            .client
            .call(operations::get_poll(&poll, &GetPollQuery::default())),
    )
    .expect("reading the poll")
    .data
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let command: Vec<String> = args.collect();
    assert!(!command.is_empty(), "the operator command");
    let _large_at_two = Setting::set(&command, "large-community-members", "2");
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let [owner, pal] = [(); 2].map(|_| {
        let name = support::register(&io, &origin);
        Person::new(&io, &origin, name)
    });

    let community = block_on(owner.client.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": format!("Polls {}", fastrand::u16(..)) })),
    )))
    .expect("making the community")
    .record;
    let general = support::default_channel(&community);
    let community = community.id;
    let general = block_on(
        owner
            .client
            .call(operations::list_community_channels(&community)),
    )
    .expect("listing its channels")
    .data
    .into_iter()
    .find(|channel| channel.id == general)
    .expect("a community lists its default channel");
    let invite = block_on(
        owner
            .client
            .call(operations::create_invite(&community, &request(json!({})))),
    )
    .expect("inviting");
    block_on(pal.client.call(operations::join_community(
        &community,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &owner.name);
    settle(&mut cx, window, |window| shows_box(window, &general.name));
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    notices(&mut cx, window, &owner, &pal, general.id, &directory);
    let made = create(&mut cx, window, &owner, general.id, &directory);
    vote(&mut cx, window, &owner, &pal, made, &directory);
    write_ins(&mut cx, window, &owner, &pal, made, &directory);
    close(&mut cx, window, &owner, general.id, made, &directory);
    println!("every check passed");
}

/// The other account's joining, and the community growing large with it, each a notice in the
/// default channel naming what happened.
fn notices(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Person,
    pal: &Person,
    channel: ChannelId,
    directory: &Path,
) {
    let held = until_held(
        cx,
        window,
        "the join and growth notices",
        || newest(owner, channel),
        |messages| {
            messages.iter().any(|message| {
                message.kind == MessageKind::MemberJoined && message.author == pal.id
            }) && messages
                .iter()
                .any(|message| message.kind == MessageKind::CommunityGrew)
        },
    );
    let grew = held
        .iter()
        .find(|message| message.kind == MessageKind::CommunityGrew)
        .expect("the community grew large on its second member");
    assert_eq!(grew.growth.as_ref().map(|growth| growth.members), Some(2));
    // The joiner is named as a chip that opens their card.
    let chip = tr::profile::show(&pal.name);
    // The member list names them too; the chip is the one among the messages.
    settle(cx, window, |window| {
        in_scope(window, "messages", &chip).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "notices");
    click_within(cx, window, "messages", &chip);
    let card = tr::profile::card_label(&pal.name);
    settle(cx, window, |window| shows(window, &card));
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "notice-card");
    press(cx, window, "escape");
    settle(cx, window, |window| !shows(window, &card));
}

/// Opens a poll from the message box's poll tool: a question, three options (one with an emoji),
/// write-ins allowed, the duration a day. Returns the poll the deployment holds.
fn create(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Person,
    channel: ChannelId,
    directory: &Path,
) -> PollId {
    click_label(cx, window, &tr::poll::open());
    settle(cx, window, |window| shows(window, &tr::poll::question()));
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "create-empty");
    // The question has the keyboard when the form opens.
    input(cx, window, QUESTION);
    for (at, option) in OPTIONS.iter().enumerate().take(2) {
        type_into(cx, window, &tr::poll::option_placeholder(at + 1), option);
    }
    click_label(cx, window, &tr::poll::add_option());
    settle(cx, window, |window| {
        shows(window, &tr::poll::option_placeholder(3))
    });
    type_into(cx, window, &tr::poll::option_placeholder(3), OPTIONS[2]);

    // The first option's emoji, from the picker in a popover: a search, then the rocket found.
    click_where(cx, window, &tr::poll::pick_emoji(1), Role::Button);
    settle(cx, window, |window| shows(window, &tr::emoji_search()));
    input(cx, window, "rocket");
    let rocket = |window: &Window| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .find(|option| {
                option
                    .label()
                    .is_some_and(|label| label.starts_with("rocket"))
            })
    };
    settle(cx, window, |window| rocket(window).is_some());
    cx.update_window(window, |_, window, cx| {
        let found = rocket(window).unwrap();
        click(window, &found, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        shows(window, &tr::poll::change_emoji(1)) && !shows(window, &tr::emoji_search())
    });
    click_label(cx, window, &tr::poll::allow_write_ins());
    settle(cx, window, |window| {
        window.find_by_label(&tr::poll::allow_write_ins()).checked() == Some(true)
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "create-filled");
    // The form runs past a short window, and its button with it.
    support::drive::reveal_in(
        cx,
        window,
        &tr::poll::create(),
        support::drive::dialog_surface,
    );
    click_label(cx, window, &tr::poll::create());
    let card = tr::poll::label(QUESTION);
    settle(cx, window, |window| {
        !shows(window, &tr::poll::question()) && shows(window, &card)
    });

    let message = until_held(
        cx,
        window,
        "the poll's message",
        || newest(owner, channel),
        |messages| {
            messages
                .iter()
                .any(|message| message.kind == MessageKind::Poll)
        },
    )
    .into_iter()
    .find(|message| message.kind == MessageKind::Poll)
    .unwrap();
    let made = message.poll.expect("a poll's message names its poll");
    let held = poll(owner, made);
    assert_eq!(held.question, QUESTION);
    let labels: Vec<&str> = held
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(labels, OPTIONS);
    assert_eq!(held.options[0].emoji.as_deref(), Some("🚀"));
    assert!(
        held.options[1..]
            .iter()
            .all(|option| option.emoji.is_none())
    );
    assert!(held.allow_write_ins && !held.multiple_choice && !held.anonymous);
    let open_for = held.closes_at - held.created_at;
    assert_eq!(
        open_for.num_hours(),
        24,
        "a poll is open for a day unless chosen"
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "created");
    made
}

/// Clicks the one element labelled `label` of `role`, where an element of another role shares
/// the label (a popover and the control that opens it).
fn click_where(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, role: Role) {
    cx.update_window(window, |_, window, cx| {
        let mut found: Vec<_> = window
            .find_all_by_label(label)
            .into_iter()
            .filter(|element| element.role() == Some(role))
            .collect();
        assert_eq!(found.len(), 1, "{} elements labelled {label}", found.len());
        click(window, &found.pop().unwrap(), cx);
    })
    .unwrap();
}

/// The owner votes for the first option from the card, and the other account's vote, cast
/// elsewhere, arrives in the tally.
fn vote(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Person,
    pal: &Person,
    made: PollId,
    directory: &Path,
) {
    let held = poll(owner, made);
    let first = choice_name(&held, 0, |_| false).unwrap();
    click_label(cx, window, &tr::poll::vote(&first));
    settle(cx, window, |window| {
        shows(window, &tr::poll::unvote(&first))
    });
    let held = until_held(
        cx,
        window,
        "the owner's vote",
        || poll(owner, made),
        |poll| poll.results[0].count == 1,
    );
    assert_eq!(held.results[0].voters.as_deref(), Some(&[owner.id][..]));

    block_on(pal.client.call(operations::add_vote(&made, &1))).expect("the other account votes");
    // Each answer is described with its count.
    let park = tr::poll::option_label(OPTIONS[1], 1u32);
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::poll::vote(OPTIONS[1]))
            .is_some_and(|answer| answer.description() == Some(park.as_str()))
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "voted");

    // Who voted for the second answer, read from the deployment.
    click_label(cx, window, &tr::poll::see_voters(OPTIONS[1]));
    let heading = tr::poll::voters_heading(OPTIONS[1]);
    settle(cx, window, |window| {
        shows(window, &heading) && shows(window, &pal.name)
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "voters");
    press(cx, window, "escape");
    settle(cx, window, |window| !shows(window, &heading));
}

/// The other account writes in an answer, which arrives; the owner writes in their own from the
/// card's field, which also votes for it; and the owner, who made the poll, removes the other's.
fn write_ins(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Person,
    pal: &Person,
    made: PollId,
    directory: &Path,
) {
    block_on(pal.client.call(operations::add_write_in(
        &made,
        &WriteInRequest {
            label: WriteInRequestLabel::try_from(THEIRS).unwrap(),
        },
    )))
    .expect("the other account writes in");
    settle(cx, window, |window| shows(window, &tr::poll::vote(THEIRS)));

    type_into(cx, window, &tr::poll::write_in(), MINE);
    click_label(cx, window, &tr::poll::write_in_submit());
    settle(cx, window, |window| {
        shows(window, &tr::poll::unvote(MINE)) && !shows(window, &tr::poll::write_in())
    });
    let held = until_held(
        cx,
        window,
        "the owner's write-in",
        || poll(owner, made),
        |poll| {
            poll.write_ins
                .iter()
                .flatten()
                .any(|written| written.label == MINE && written.written_by == Some(owner.id))
        },
    );
    let mine = held.options.len()
        + held
            .write_ins
            .iter()
            .position(|written| {
                written
                    .as_ref()
                    .is_some_and(|written| written.label == MINE)
            })
            .unwrap();
    assert_eq!(
        held.results[mine].voters.as_deref(),
        Some(&[owner.id][..]),
        "writing in votes for the answer"
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "written-in");

    click_label(cx, window, &tr::poll::remove_write_in(THEIRS));
    settle(cx, window, |window| shows(window, &tr::poll::remove()));
    save(cx, window, directory, "remove-write-in");
    click_label(cx, window, &tr::poll::remove());
    settle(cx, window, |window| {
        !shows(window, &tr::poll::vote(THEIRS)) && !shows(window, &tr::poll::remove())
    });
    until_held(
        cx,
        window,
        "the other's write-in removed",
        || poll(owner, made),
        |poll| {
            poll.write_ins.iter().any(Option::is_none)
                && !poll
                    .write_ins
                    .iter()
                    .flatten()
                    .any(|written| written.label == THEIRS)
        },
    );
}

/// The owner closes the poll early; its closing is announced with how it came out, and the
/// announcement's link goes back to the poll.
fn close(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Person,
    channel: ChannelId,
    made: PollId,
    directory: &Path,
) {
    click_label(cx, window, &tr::poll::close());
    // Closed, its answers take no votes.
    settle(cx, window, |window| {
        !shows(window, &tr::poll::close())
            && window
                .try_find_by_label(&tr::poll::vote(OPTIONS[1]))
                .is_some_and(|answer| answer.disabled() == Some(true))
    });
    let held = until_held(
        cx,
        window,
        "the poll closed",
        || poll(owner, made),
        |poll| poll.closed_at.is_some(),
    );
    let announced = until_held(
        cx,
        window,
        "the poll's closing announced",
        || newest(owner, channel),
        |messages| {
            messages
                .iter()
                .any(|message| message.kind == MessageKind::PollClosed)
        },
    )
    .into_iter()
    .find(|message| message.kind == MessageKind::PollClosed)
    .unwrap();
    assert_eq!(announced.poll, Some(made));
    // A single-choice poll holds one vote each, and writing in moves the writer's vote to what
    // they wrote: the other's vote went with the write-in the owner removed, so the owner's, on
    // their own write-in, is the only one left and wins.
    assert_eq!(total_votes(&held), 1);
    assert!(matches!(outcome(&held), Outcome::Winner { count: 1, .. }));
    println!("the announcement: {}", outcome_text(&held, |_| false));
    settle(cx, window, |window| shows(window, &tr::poll::show_poll()));
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "closed");
    click_label(cx, window, &tr::poll::show_poll());
    settle(cx, window, |window| {
        shows(window, &tr::poll::label(QUESTION))
    });
    save(cx, window, directory, "shown");
}
