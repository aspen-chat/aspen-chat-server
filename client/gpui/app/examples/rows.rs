//! Drives the rows of the message list a person's blocks and roles shape, and the member list,
//! headlessly against a running deployment: messages by someone blocked collapsing into runs as
//! the block arrives from another device, the groups they break, moving past a closed run by
//! keyboard, reading marking a run's newest read, a link into a run opening it, Hide closing it,
//! and a blocked thread starter collapsed at the head of its thread; then the member list
//! beside the channel, its groups, its colours and those of tags and reactors, its drawer on a
//! smaller window, and the one-pane layout of a narrow one. Saves a screen of each state:
//! `cargo run -p aspen_gpui --example rows -- http://127.0.0.1:20420 <directory>`. The deployment
//! must allow registration without an invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use support::admin::Person;
use support::drive::{click, click_label, linger, press, save, sign_in, sign_in_at, within};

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
    let started = std::time::Instant::now();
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
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .elements()
                        .iter()
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("the screen never showed {what}; it showed {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

fn shot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    save(cx, window, SCREENS.get().unwrap(), name);
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn post(author: &Person, channel: ChannelId, content: &str) -> MessageId {
    match block_on(author.client.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

fn row_id(message: MessageId) -> ElementId {
    ElementId::Name(format!("message-{message}").into())
}

/// The row of `message` as drawn, if it is.
fn row_of(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    let id = row_id(message);
    window
        .elements()
        .into_iter()
        .find(|element| element.path().last() == Some(&id))
}

/// The message whose row has focus itself, not a control inside it: no element observed within
/// the row holds focus.
fn focused_row(window: &Window) -> Option<MessageId> {
    let holding: Vec<Vec<ElementId>> = window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .map(|element| element.path().to_vec())
        .collect();
    holding.iter().find_map(|path| {
        let row = row_message(path.last()?)?;
        let inner = holding
            .iter()
            .any(|other| other.len() > path.len() && other.starts_with(path));
        (!inner).then_some(row)
    })
}

/// The message whose row has the id `id` (`row_id`).
fn row_message(id: &ElementId) -> Option<MessageId> {
    let ElementId::Name(name) = id else {
        return None;
    };
    let uuid = name.strip_prefix("message-")?.strip_prefix("message-id-")?;
    let message = MessageId(uuid.parse().ok()?);
    (row_id(message) == *id).then_some(message)
}

/// Whether `message`'s row heads a group: one continuing a group is labelled with the author and
/// time it does not show, and a row heading one is not.
fn headed(window: &Window, message: MessageId) -> bool {
    row_of(window, message).is_some_and(|row| row.label().is_none())
}

/// The element labelled `label` inside the row of `message`.
fn in_row(window: &Window, message: MessageId, label: &str) -> Option<ElementSnapshot> {
    let row = row_id(message);
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| element.path().contains(&row))
}

/// The Show or Hide button of the run starting at `start`: inside the row of a closed run, and
/// above the rows of an open one.
fn run_button(window: &Window, start: MessageId) -> Option<ElementSnapshot> {
    let id = ElementId::Name(format!("blocked-run-{start}").into());
    window
        .elements()
        .into_iter()
        .find(|element| element.path().last() == Some(&id))
}

fn click_in_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
    label: &str,
) {
    cx.update_window(window, |_, window, cx| {
        let element = in_row(window, message, label)
            .unwrap_or_else(|| panic!("{label} in the row of {message}"));
        click(window, &element, cx);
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

    let me = Person::new(&io, &origin);
    let pal = Person::new(&io, &origin);
    let third = Person::new(&io, &origin);
    let community = support::shared_community(&me.client, &pal.client);
    let invite = block_on(me.client.call(operations::create_invite(
        &community.id,
        &request(json!({})),
    )))
    .expect("inviting");
    block_on(third.client.call(operations::join_community(
        &community.id,
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    let channel = support::default_channel(&community);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    let cast = Cast {
        origin,
        me,
        pal,
        third,
        community: community.id,
        channel,
    };
    blocked_runs(&mut cx, window, &cast);
    let tagged = member_list(&mut cx, window, &cast);
    member_list_narrower(&mut cx, &io, &cast, tagged);
    println!(
        "rows: every step passed; screens in {}",
        directory.display()
    );
}

/// The people and the channel the drive acts with: `me` signed in to the app, `pal` whom `me`
/// blocks, and `third`, whom nobody blocks, all members of `community`, whose first channel is
/// `channel`.
struct Cast {
    origin: String,
    me: Person,
    pal: Person,
    third: Person,
    community: CommunityId,
    channel: ChannelId,
}

/// Messages by `pal`, blocked from another of `me`'s devices while the channel is open, collapse
/// into runs between `third`'s.
fn blocked_runs(cx: &mut HeadlessAppContext, window: AnyWindowHandle, cast: &Cast) {
    let Cast {
        origin,
        me,
        pal,
        third,
        community,
        channel,
    } = cast;
    let (community, channel) = (*community, *channel);
    let t1 = post(third, channel, "Before the run");
    let p1 = post(pal, channel, "The first blocked message");
    let p2 = post(pal, channel, "The second blocked message");
    let t2 = post(third, channel, "Between the runs");
    let t3 = post(third, channel, "Still between them");
    let p3 = post(pal, channel, "A thread starter by the blocked person");
    let thread = block_on(pal.client.call(operations::open_thread(&p3)))
        .expect("opening a thread")
        .id;
    post(third, thread, "A reply in the blocked person's thread");

    let composer = tr::message_placeholder("general");
    settle(cx, window, "the channel", |window| {
        shows(window, &composer) && row_of(window, p3).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            row_of(window, p1).is_some(),
            "the message shows before the block"
        );
        assert!(
            !headed(window, t2) || !headed(window, t3),
            "third's messages group"
        );
    })
    .unwrap();
    shot(cx, window, "runs-before-block");

    block_on(me.client.call(operations::block_user(&pal.id))).expect("blocking");
    let two = tr::blocking::blocked_messages(2);
    let one = tr::blocking::blocked_messages(1);
    settle(cx, window, "both runs collapsed", |window| {
        row_of(window, p1).is_none()
            && in_row(window, p2, &tr::blocking::show()).is_some()
            && in_row(window, p3, &tr::blocking::show()).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            row_of(window, p2).and_then(|row| row.label().map(str::to_owned)),
            Some(two.clone()),
            "the run of two is one row, under its newest, saying how many"
        );
        assert_eq!(
            row_of(window, p3).and_then(|row| row.label().map(str::to_owned)),
            Some(one.clone()),
            "the run of one is a row too"
        );
        // The run stands between t1 and t2, so t2 heads a group of its own though t1 is its
        // author's, and t3 still continues it.
        assert!(headed(window, t1), "the first message heads its group");
        assert!(
            headed(window, t2),
            "a run breaks the group of the messages either side"
        );
        assert!(!headed(window, t3), "the message after continues its group");
    })
    .unwrap();
    shot(cx, window, "runs-collapsed");

    // The rows are one stop of the Tab key, the newest row in view: the run standing for p3,
    // reached back from the message box past the control in it. (Tab from the window's start
    // passes through the controls in the rows above, the names in the join notices among them,
    // which the drive cannot tell from the rows that hold them.) Up passes the closed run of two
    // as one row.
    click_label(cx, window, &composer);
    let mut presses = 0;
    loop {
        press(cx, window, "shift-tab");
        settle(cx, window, "a key's effect", |_| true);
        let focused = cx
            .update_window(window, |_, window, _| focused_row(window))
            .unwrap();
        if focused.is_some() {
            assert_eq!(focused, Some(p3), "the Tab stop is the closed run in view");
            break;
        }
        presses += 1;
        assert!(presses < 100, "Shift+Tab never reached a row");
    }
    for expected in [t3, t2, p2, t1] {
        press(cx, window, "up");
        settle(cx, window, "Up moving to the row above", |window| {
            focused_row(window) == Some(expected)
        });
    }
    shot(cx, window, "run-focused");
    press(cx, window, "down");
    settle(cx, window, "Down moving past the run", |window| {
        focused_row(window) == Some(p2)
    });
    press(cx, window, "down");
    settle(cx, window, "Down moving out of the run", |window| {
        focused_row(window) == Some(t2)
    });

    // More by the blocked person join the run at the foot; read, the run marks its newest read.
    let p4 = post(pal, channel, "Another blocked message");
    let p5 = post(pal, channel, "And one more");
    settle(cx, window, "the run grown to three", |window| {
        row_of(window, p5)
            .and_then(|row| row.label().map(str::to_owned))
            .as_deref()
            == Some(tr::blocking::blocked_messages(3).as_str())
            && row_of(window, p4).is_none()
    });
    // Only a window the reader is looking at reads what it shows.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let mut read = None;
    for _ in 0..100 {
        linger(cx, window, Duration::from_millis(200));
        let position = block_on(me.client.call(operations::get_read_state(&channel)))
            .expect("reading the read position")
            .last_read;
        read = Some(position);
        if position == p5 {
            break;
        }
    }
    assert_eq!(
        read,
        Some(p5),
        "the closed run's row marked its newest read"
    );

    // A link to a message inside a closed run opens the run and shows it.
    let link = post(
        third,
        channel,
        &format!(
            "{origin}/communities/{}/channels/{}/messages/{}",
            community.0, channel.0, p1.0
        ),
    );
    let chip = |window: &Window| {
        let row = row_id(link);
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|element| element.path().contains(&row))
    };
    settle(cx, window, "the link's chip", |window| {
        chip(window).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let chip = chip(window).unwrap();
        click(window, &chip, cx);
    })
    .unwrap();
    settle(cx, window, "the linked message's run open", |window| {
        row_of(window, p1).is_some() && run_button(window, p1).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            headed(window, p1) && headed(window, p2),
            "an open run's messages are each headed"
        );
        let hide = run_button(window, p1).unwrap();
        assert_eq!(hide.label(), Some(tr::blocking::hide().as_str()));
        assert_eq!(hide.expanded(), Some(true), "Hide says its run is open");
    })
    .unwrap();
    shot(cx, window, "run-opened-by-link");

    // Hide closes it, focus going to the run's row.
    cx.update_window(window, |_, window, cx| {
        let hide = run_button(window, p1).unwrap();
        click(window, &hide, cx);
    })
    .unwrap();
    settle(cx, window, "the run closed again", |window| {
        row_of(window, p1).is_none() && focused_row(window) == Some(p2)
    });
    cx.update_window(window, |_, window, _| {
        let show = in_row(window, p2, &tr::blocking::show()).unwrap();
        assert_eq!(show.expanded(), Some(false), "Show says its run is closed");
    })
    .unwrap();
    shot(cx, window, "run-closed");

    // Show opens the run at the foot, whose oldest starts a thread; its thread's head collapses
    // the starter as a run of one.
    click_in_row(cx, window, p5, &tr::blocking::show());
    settle(cx, window, "the run at the foot open", |window| {
        row_of(window, p3).is_some() && row_of(window, p4).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let summary = window.find(SharedString::from(format!("thread-summary-{}", thread.0)));
        click(window, &summary, cx);
    })
    .unwrap();
    settle(cx, window, "the thread's head collapsed", |window| {
        window
            .find_all_by_label(&tr::blocking::show())
            .iter()
            .any(|show| within(show, "thread-panel"))
    });
    shot(cx, window, "thread-starter-collapsed");
    cx.update_window(window, |_, window, cx| {
        let show = window
            .find_all_by_label(&tr::blocking::show())
            .into_iter()
            .find(|show| within(show, "thread-panel"))
            .unwrap();
        click(window, &show, cx);
    })
    .unwrap();
    settle(cx, window, "the thread's starter shown", |window| {
        window
            .find_all_by_label(&tr::blocking::hide())
            .iter()
            .any(|hide| within(hide, "thread-panel"))
    });
    shot(cx, window, "thread-starter-opened");
}

/// Whether the element whose path ends at `id` is drawn.
fn drawn(window: &Window, id: &str) -> bool {
    let id = ElementId::Name(id.to_owned().into());
    window
        .elements()
        .iter()
        .any(|element| element.path().last() == Some(&id))
}

/// The member list beside the channel on a large window: everyone online, `pal` marked blocked;
/// then a hoisted role in a colour, given to `me` and `third`, who are shown apart under it, its
/// colour on their names, on tags of `me` and of the role in text, and on the reactors; the
/// members button hiding the pane and showing it again. Returns the message with the tags, the
/// channel's newest.
fn member_list(cx: &mut HeadlessAppContext, window: AnyWindowHandle, cast: &Cast) -> MessageId {
    let Cast {
        me,
        pal,
        third,
        community,
        channel,
        ..
    } = cast;
    // The thread open since the runs are driven closes, leaving the channel room beside the
    // list. Everyone is connected: the app's `me`, and the others away, by their sessions.
    click_label(cx, window, &tr::threads::close());
    let online = tr::online_group(3.);
    settle(cx, window, "the member list", |window| {
        shows(window, &online) && !shows(window, &tr::threads::close())
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            drawn(window, &format!("member-blocked-{}", pal.id.0)),
            "the person blocked is marked so"
        );
        assert!(
            !drawn(window, &format!("member-blocked-{}", third.id.0)),
            "nobody else is"
        );
    })
    .unwrap();
    shot(cx, window, "members-pane");

    let helpers = block_on(me.client.call(operations::create_role(
        community,
        &request(json!({ "name": "Helpers", "permissions": [], "hue": 120, "hoist": true })),
    )))
    .expect("making a role shown apart")
    .id;
    for person in [me, third] {
        block_on(
            me.client
                .call(operations::add_member_role(community, &person.id, &helpers)),
        )
        .expect("giving the role");
    }
    let shown_apart = tr::role_group("Helpers", 2.);
    settle(cx, window, "the role shown apart", |window| {
        shows(window, &shown_apart) && shows(window, &tr::online_group(1.))
    });
    shot(cx, window, "members-shown-apart");

    let tagged = post(
        third,
        *channel,
        &format!("Thanks <@{}> and <@&{}>", me.id.0, helpers.0),
    );
    for person in [me, third] {
        block_on(
            person
                .client
                .call(operations::add_reaction(&tagged, &"👍".to_owned())),
        )
        .expect("reacting");
    }
    let chip = tr::you_reacted_with("👍");
    // The list stays where the link into the run left it, so the newest is scrolled to, the
    // wheel turned over the list just above the message box.
    let composer = tr::message_placeholder("general");
    for _ in 0..40 {
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                if in_row(window, tagged, &chip).is_some() {
                    return true;
                }
                let above =
                    window.find_by_label(&composer).bounds().top_center() - point(px(0.), px(80.));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: above,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }),
                    cx,
                );
                false
            })
            .unwrap();
        if shown {
            break;
        }
        cx.run_until_parked();
    }
    settle(cx, window, "the tags and the reaction", |window| {
        in_row(window, tagged, &chip).is_some()
    });
    shot(cx, window, "tags-coloured");
    cx.update_window(window, |_, window, cx| {
        let at = in_row(window, tagged, &chip).unwrap().bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    // `me` owns the community, so beside each other reactor is the way to remove theirs.
    let reactor = tr::remove_reactor(&third.name);
    settle(cx, window, "who reacted", |window| shows(window, &reactor));
    shot(cx, window, "reactors-coloured");
    press(cx, window, "escape");
    settle(cx, window, "the reactions closed", |window| {
        !shows(window, &reactor)
    });

    click_label(cx, window, &tr::hide_members());
    settle(cx, window, "the member list hidden", |window| {
        !shows(window, &shown_apart) && shows(window, &tr::show_members())
    });
    shot(cx, window, "members-hidden");
    click_label(cx, window, &tr::show_members());
    settle(cx, window, "the member list shown again", |window| {
        shows(window, &shown_apart)
    });
    tagged
}

/// Below the large breakpoint the member list is a drawer the members button opens; below the
/// medium one a community's index is its channel list, and a channel shows alone, with the way
/// back to the list. `newest` is the channel's newest message.
fn member_list_narrower(cx: &mut HeadlessAppContext, io: &Io, cast: &Cast, newest: MessageId) {
    let Cast { origin, me, .. } = cast;
    let composer = tr::message_placeholder("general");
    let shown_apart = tr::role_group("Helpers", 2.);

    let medium = sign_in_at(cx, io, origin, &me.name, size(px(900.), px(720.)));
    settle(cx, medium, "the channel on a medium window", |window| {
        shows(window, &composer) && !shows(window, &shown_apart)
    });
    click_label(cx, medium, &tr::show_members());
    settle(cx, medium, "the member drawer", |window| {
        shows(window, &shown_apart) && shows(window, &tr::hide_members())
    });
    shot(cx, medium, "members-drawer");
    press(cx, medium, "escape");
    settle(cx, medium, "the member drawer closed", |window| {
        !shows(window, &shown_apart)
    });

    let narrow = sign_in_at(cx, io, origin, &me.name, size(px(600.), px(720.)));
    settle(cx, narrow, "the community's index", |window| {
        !shows(window, &composer) && shows(window, "general")
    });
    shot(cx, narrow, "one-pane-index");
    click_label(cx, narrow, "general");
    settle(cx, narrow, "the channel alone", |window| {
        shows(window, &tr::back_to_channels()) && row_of(window, newest).is_some()
    });
    shot(cx, narrow, "one-pane-channel");
    click_label(cx, narrow, &tr::back_to_channels());
    settle(cx, narrow, "back at the index", |window| {
        !shows(window, &composer) && shows(window, "general")
    });
}
