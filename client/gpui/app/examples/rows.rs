//! Drives the rows of the message list a person's blocks and roles shape, and the member list,
//! headlessly against a running deployment: messages by someone blocked collapsing into runs as
//! the block arrives from another device, the groups they break, moving past a closed run by
//! keyboard, reading marking a run's newest read, a link into a run opening it, Hide closing it,
//! and a blocked thread starter collapsed at the head of its thread; then the member list
//! beside the channel, its groups, its colours and those of tags and reactors, its drawer on a
//! smaller window, and the one-pane layout of a narrow one; then how a message's text and files
//! are drawn: code highlighted in a fence and in a text file, a table's short rows, a link drawn
//! as a chip offering its address by right click and long press, and a covered file's ID copied
//! over its cover; a grouped message's time under the pointer, after its words, beside a
//! poll level with the card or dropped below the message's actions, beside a code block or under
//! one too wide for it, and under a table; and a strong run and a table's head drawn at 700.
//! Saves a screen of each state:
//! `cargo run -p aspen_gpui --example rows -- http://127.0.0.1:20420 <directory>`. The deployment
//! must allow registration without an invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::UserPreferencesPatch;
use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::{MIRRORED, tr};
use aspen_client_core::preferences::{AccountValue, DEVELOPER_MODE, LANGUAGE, PreferenceStore};
use aspen_client_io::Io;
use aspen_wire::{AttachmentId, ChannelId, CommunityId, MessageId};
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use support::admin::Person;
use support::drive::{
    click, click_box, click_channel, click_label, click_summary, linger, listed_channel,
    message_box, press, save, shows_box, sign_in, sign_in_at, within,
};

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
    send(author, channel, json!({ "content": content }))
}

fn send(author: &Person, channel: ChannelId, message: serde_json::Value) -> MessageId {
    match block_on(
        author
            .client
            .call(operations::create_message(&channel, &request(message))),
    )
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

/// The message whose row has focus itself, not a control inside it.
fn focused_row(window: &Window) -> Option<MessageId> {
    window
        .elements()
        .into_iter()
        .filter(|element| element.focused_itself() == Some(true))
        .find_map(|element| row_message(element.path().last()?))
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

/// Whether `message`'s row heads a group: it shows its author's picture, which one continuing a
/// group does not.
fn headed(window: &Window, message: MessageId) -> bool {
    drawn(window, &format!("author-picture-{}", message.0))
}

/// The element labelled `label` inside the row of `message`.
fn in_row(window: &Window, message: MessageId, label: &str) -> Option<ElementSnapshot> {
    let row = row_id(message);
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| element.path().contains(&row))
}

/// What the line over `message`, a reply, is named.
fn reply_line(window: &Window, message: MessageId) -> Option<String> {
    let row = row_id(message);
    window
        .elements()
        .into_iter()
        .find(|element| {
            element.path().contains(&row)
                && element.path().last() == Some(&ElementId::Name("reply-original".into()))
        })?
        .label()
        .map(str::to_owned)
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
        &Default::default(),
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
    rendering(&mut cx, &io, window, &cast);
    let wide = continuation_times(&mut cx, &io, &cast);
    tables_and_code(&mut cx, &io, wide, &cast);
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

    settle(cx, window, "the channel", |window| {
        shows_box(window, "general") && row_of(window, p3).is_some()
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

    // The rows are one stop of the Tab key, the newest row in view: the run standing for p3. Up
    // passes the closed run of two as one row.
    click_box(cx, window, "general");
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
    // The run's own control is reached from the run, as a message's are from the message.
    press(cx, window, "tab");
    settle(cx, window, "Tab reaching the run's control", |window| {
        window.elements().into_iter().any(|element| {
            element.try_focused().ok().flatten() == Some(true)
                && element.label() == Some(&tr::blocking::show())
        })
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
    // What it finds, and what a reply to one of them answers, say it is blocked and none of it.
    let answer = send(
        third,
        channel,
        json!({ "content": "An answer to them", "replyTo": p1 }),
    );
    let quoted = tr::heard::quoting(&pal.name, &one);
    settle(cx, window, "the link's chip, and the reply", |window| {
        chip(window).is_some()
            && row_of(window, link)
                .and_then(|row| row.label().map(|name| name.contains(&quoted)))
                .unwrap_or_default()
            && reply_line(window, answer).is_some_and(|line| line.contains(&one))
    });
    cx.update_window(window, |_, window, _| {
        let telling: Vec<String> = window
            .elements()
            .iter()
            .filter_map(|element| element.label().map(str::to_owned))
            .filter(|label| label.contains("The first blocked message"))
            .collect();
        assert_eq!(telling, Vec::<String>::new(), "their words are nowhere");
    })
    .unwrap();
    shot(cx, window, "quoted-while-blocked");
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
        click_summary(window, &summary, cx);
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
/// colour on their names, on tags of `me` and of the role in text, on the reactors, on the name
/// a reply's line shows, and on the name over a message waiting to be sent; the members button
/// hiding the pane and showing it again. Returns the channel's newest message.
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
        // Closed by the pointer, it leaves the message box with focus, not a row of the list.
        shows(window, &online)
            && !shows(window, &tr::threads::close())
            && focused_row(window).is_none()
            && message_box(window, "general")
                .is_some_and(|field| field.try_focused().ok().flatten() == Some(true))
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
    for _ in 0..40 {
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                // Drawn is not enough: a row is drawn while only its top is in view.
                let foot = window
                    .find(SharedString::from("messages"))
                    .bounds()
                    .bottom();
                if in_row(window, tagged, &chip).is_some_and(|chip| chip.bounds().bottom() <= foot)
                {
                    return true;
                }
                let above = general_box(window).top_center() - point(px(0.), px(80.));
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
    own_chip_drawn(cx, window, tagged, &chip);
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

    let tagged = names_coloured_above_and_unsent(cx, window, cast, tagged);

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

/// The reader's own reaction chip is outlined darker, in the chips' neutral colours, and its
/// emoji drawn half again as large as its count (`Reactions.tsx`, `EmojiKey`).
fn own_chip_drawn(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
    chip: &str,
) {
    cx.update_window(window, |_, window, cx| {
        let bounds = in_row(window, message, chip).unwrap().bounds();
        let factor = window.scale_factor();
        let outline = window
            .painted_quads()
            .into_iter()
            .find(|quad| {
                let drawn = quad.bounds;
                (drawn.origin.x.0 / factor - f32::from(bounds.origin.x)).abs() < 0.5
                    && (drawn.size.width.0 / factor - f32::from(bounds.size.width)).abs() < 0.5
                    && quad.border_widths.top.0 > 0.
            })
            .expect("the chip is outlined");
        assert_eq!(
            outline.border_color,
            Hsla::from(aspen_gpui::theme::ActiveTokens::tokens(&*cx).ink_faint),
            "the reader's own chip is outlined in the darker neutral"
        );
        let height = |id: &str| {
            let id = ElementId::NamedInteger(id.to_owned().into(), 0);
            window
                .elements()
                .into_iter()
                .find(|element| {
                    element.path().last() == Some(&id) && element.path().contains(&row_id(message))
                })
                .unwrap_or_else(|| panic!("the chip draws its {id:?}"))
                .bounds()
                .size
                .height
        };
        let (emoji, count) = (height("reaction-emoji"), height("reaction-count"));
        // The emoji is set solid, and the count, of 14 pixels, in a line of 20.
        assert!(
            (emoji - count * (1.5 * 14. / 20.)).abs() < px(0.5),
            "the emoji is half again as large as its count: {emoji:?} beside a line of {count:?}"
        );
    })
    .unwrap();
}

/// `me` replies to `tagged`, `third`'s, and sends a message while its file is on its way: the
/// reply's line names `third` in the colour of their role, and the unsent message, waiting under
/// the newest, names `me` in theirs (`ReplyLine`, `PendingMessages`). The unsent message is taken
/// back after; returns the reply, the channel's newest.
fn names_coloured_above_and_unsent(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    cast: &Cast,
    tagged: MessageId,
) -> MessageId {
    let Cast { me, channel, .. } = cast;
    let reply = match block_on(me.client.call(operations::create_message(
        channel,
        &request(json!({ "content": "Glad to help", "replyTo": tagged })),
    )))
    .expect("replying")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the reply was held"),
    };
    // Sent while its file is still on its way, the message waits under the newest, unsent.
    let reserved = block_on(me.client.call(operations::init_attachment_upload(&request(
        json!({ "byteSize": 1024, "fileName": "notes.bin", "mimeType": "application/octet-stream" }),
    ))))
    .expect("reserving a file");
    let held = match block_on(me.client.call(operations::create_message(
        channel,
        &request(json!({
            "content": "Notes to follow", "attachments": [reserved.id],
            "mayHold": true, "awaitUploads": true,
        })),
    )))
    .expect("sending while the file uploads")
    {
        CreateMessageAnswer::Status202(held) => held.id,
        CreateMessageAnswer::Status201(_) => panic!("a message awaiting its file was posted"),
    };
    let named = |window: &Window, id: &str, within: Option<MessageId>| {
        let id = ElementId::Name(id.into());
        window
            .elements()
            .into_iter()
            .find(|element| {
                element.path().last() == Some(&id)
                    && within.is_none_or(|message| element.path().contains(&row_id(message)))
            })
            .map(|element| element.bounds())
    };
    settle(cx, window, "the reply and the unsent message", |window| {
        named(window, "reply-author", Some(reply)).is_some()
            && named(window, "unsent-author", None).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    shot(cx, window, "names-coloured-reply-and-unsent");
    let (above, unsent) = cx
        .update_window(window, |_, window, _| {
            (
                named(window, "reply-author", Some(reply)).unwrap(),
                named(window, "unsent-author", None).unwrap(),
            )
        })
        .unwrap();
    for (what, bounds) in [("the reply's line", above), ("the unsent message", unsent)] {
        assert!(
            drawn_in_hue(cx, window, bounds, 120.),
            "{what} does not name its person in their role's colour"
        );
    }
    block_on(me.client.call(operations::cancel_held_message(&held)))
        .expect("taking the unsent message back");
    reply
}

/// Whether some of what is drawn within `bounds` is in a colour of `hue` degrees, as a name in
/// its role's colour is, and not the neutral ink of text around it.
fn drawn_in_hue(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    bounds: Bounds<Pixels>,
    hue: f32,
) -> bool {
    let image = cx.capture_screenshot(window).unwrap();
    let width = cx
        .update_window(window, |_, window, _| window.viewport_size().width)
        .unwrap();
    let scale = image.width() as f32 / f32::from(width);
    let at = |pixels: Pixels| (f32::from(pixels) * scale) as u32;
    let (left, top) = (at(bounds.left()), at(bounds.top()));
    let (right, bottom) = (
        at(bounds.right()).min(image.width()),
        at(bounds.bottom()).min(image.height()),
    );
    (top..bottom).any(|y| {
        (left..right).any(|x| {
            let [r, g, b, _] = image
                .get_pixel(x, y)
                .0
                .map(|channel| f32::from(channel) / 255.);
            let (high, low) = (r.max(g).max(b), r.min(g).min(b));
            let chroma = high - low;
            if high == 0. || chroma / high < 0.35 {
                return false;
            }
            let sector = if high == r {
                ((g - b) / chroma).rem_euclid(6.)
            } else if high == g {
                (b - r) / chroma + 2.
            } else {
                (r - g) / chroma + 4.
            };
            (sector * 60. - hue).abs() < 30.
        })
    })
}

/// Below the large breakpoint the member list is a drawer the members button opens; below the
/// medium one a community's index is its channel list, and a channel shows alone, with the way
/// back to the list. `newest` is the channel's newest message.
fn member_list_narrower(cx: &mut HeadlessAppContext, io: &Io, cast: &Cast, newest: MessageId) {
    let Cast { origin, me, .. } = cast;
    let shown_apart = tr::role_group("Helpers", 2.);

    let medium = sign_in_at(cx, io, origin, &me.name, size(px(900.), px(720.)));
    settle(cx, medium, "the channel on a medium window", |window| {
        shows_box(window, "general") && !shows(window, &shown_apart)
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
        !shows_box(window, "general") && listed_channel(window, "general").is_some()
    });
    shot(cx, narrow, "one-pane-index");
    click_channel(cx, narrow, "general");
    settle(cx, narrow, "the channel alone", |window| {
        shows(window, &tr::back_to_channels()) && row_of(window, newest).is_some()
    });
    shot(cx, narrow, "one-pane-channel");
    click_label(cx, narrow, &tr::back_to_channels());
    settle(cx, narrow, "back at the index", |window| {
        !shows_box(window, "general") && listed_channel(window, "general").is_some()
    });
}

/// Posts `content` with the files `attachments` as `author`.
fn post_files(
    author: &Person,
    channel: ChannelId,
    content: &str,
    attachments: &[AttachmentId],
) -> MessageId {
    match block_on(author.client.call(operations::create_message(
        &channel,
        &request(json!({ "content": content, "attachments": attachments })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

/// The chip menu's ground over the first line of text in `message`'s row.
fn chip_ground(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    let row = row_id(message);
    let ground = ElementId::NamedInteger("chip-menu".into(), 0);
    window
        .elements()
        .into_iter()
        .find(|element| element.path().contains(&row) && element.path().last() == Some(&ground))
}

/// A message by `third` whose text leads with a link to the channel, drawn as a chip, over a
/// fence of Rust and a table whose rows are shorter than its header; then a Rust file covered as
/// a spoiler. With the ID wizard on, the file's ID is copied over its cover; the chip's menu
/// opens by right click and by long press, and copies the link.
fn rendering(cx: &mut HeadlessAppContext, io: &Io, window: AnyWindowHandle, cast: &Cast) {
    let Cast {
        origin,
        me,
        third,
        community,
        channel,
        ..
    } = cast;
    block_on(me.client.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[AccountValue::new(
            &DEVELOPER_MODE,
            &true,
        )])),
    )))
    .expect("turning developer mode on");
    let place = format!(
        "{origin}/communities/{}/channels/{}",
        community.0, channel.0
    );
    let written = post(
        third,
        *channel,
        &format!(
            "{place} is where the code goes\n\n```rust\nfn main() {{\n    let greeting = \"hello\";\n    \
             println!(\"{{greeting}}, world\"); // said once\n}}\n```\n\n| Name | Role | Since |\n\
             | --- | --- | --- |\n| Ada | Helper |\n| Grace |\n| Edsger | Reviewer | 1972 |"
        ),
    );
    let code = support::upload(
        &third.client,
        io,
        b"use std::fmt;\n\n/// A greeting.\nstruct Hello(u32);\n\nfn main() {\n    let n = 42;\n    \
          println!(\"{n}\");\n}\n"
            .to_vec(),
        "main.rs",
        "text/x-rust",
        json!({ "spoiler": true }),
    );
    let filed = post_files(third, *channel, "the code, covered", &[code]);
    let copy_id = tr::bots::copy_id(tr::bots::id_of::attachment());
    settle(
        cx,
        window,
        "the code, the table, and the covered file",
        |window| {
            row_of(window, written).is_some()
                && in_row(window, filed, &copy_id).is_some()
                && in_row(window, filed, &tr::reveal_spoiler_card()).is_some()
        },
    );
    linger(cx, window, Duration::from_millis(500));
    shot(cx, window, "code-and-table");

    click_in_row(cx, window, filed, &copy_id);
    let copied = tr::bots::copied_id(tr::bots::id_of::attachment());
    settle(cx, window, "the ID copied over the cover", |window| {
        in_row(window, filed, &copied).is_some()
            && in_row(window, filed, &tr::reveal_spoiler_card()).is_some()
    });
    let held = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(held, Some(code.0.to_string()), "the file's ID was copied");

    // The chip's line is scrolled back into view, below the channel's header.
    for _ in 0..40 {
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                if chip_ground(window, written)
                    .is_some_and(|ground| ground.bounds().top() > px(120.))
                {
                    return true;
                }
                let above = general_box(window).top_center() - point(px(0.), px(80.));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: above,
                        delta: ScrollDelta::Pixels(point(px(0.), px(60.))),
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
    // A right click on the chip offers its address, not the message's actions.
    let on_chip = cx
        .update_window(window, |_, window, _| {
            let ground = chip_ground(window, written).expect("the chip's line");
            let bounds = ground.bounds();
            point(bounds.left() + px(12.), bounds.top() + px(10.))
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(on_chip, None, cx);
        window.pointer_down(on_chip, MouseButton::Right, cx);
        window.pointer_up(on_chip, MouseButton::Right, cx);
    })
    .unwrap();
    let copy_link = tr::self_links::copy_link();
    settle(cx, window, "the chip's menu", |window| {
        let message_menu = tr::message_actions_label();
        shows(window, &copy_link)
            && shows(window, &tr::self_links::open_original())
            && !window.elements().iter().any(|element| {
                element.role() == Some(Role::Menu) && element.label() == Some(&message_menu)
            })
    });
    shot(cx, window, "chip-menu");
    click_label(cx, window, &copy_link);
    settle(cx, window, "the chip's menu closed on copying", |window| {
        !shows(window, &copy_link)
    });
    shot(cx, window, "chip-link-copied");
    let held = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(held, Some(place.clone()), "the chip's address was copied");

    // A finger held on the chip opens the same menu, ahead of its tooltip and the text's
    // selection. The finger is where the pointer is, as a touch moves it before it is held.
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(on_chip, None, cx);
        window.render_frame(cx);
    })
    .unwrap();
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::LongPress(LongPressEvent {
                    phase,
                    start_position: on_chip,
                    position: on_chip,
                }),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    }
    settle(cx, window, "the chip's menu by a long press", |window| {
        shows(window, &copy_link)
    });
    shot(cx, window, "chip-menu-long-press");
    press(cx, window, "escape");
    settle(cx, window, "the chip's menu closed", |window| {
        !shows(window, &copy_link)
    });
}

/// A message continuing its author's group shows its time after what it ends with while the
/// pointer is over it: after the last word of its text, and beside a poll level with the card's
/// top, or, where that would reach under the message's actions, just below their bottom edge, or
/// under the card where the line has no room beside it. Its room is kept, unseen, while the
/// pointer is elsewhere, so the pointer coming moves nothing: neither the row nor the one above.
/// Returns the widest window it opens, where `third` is signed in.
fn continuation_times(cx: &mut HeadlessAppContext, io: &Io, cast: &Cast) -> AnyWindowHandle {
    let Cast {
        origin,
        me,
        third,
        channel,
        ..
    } = cast;
    post(me, *channel, "The head of a group of times.");
    let words = post(me, *channel, "Grouped words.");
    let polled = match block_on(me.client.call(operations::create_poll(
        channel,
        &request(json!({
            "question": "Which time?",
            "options": [{ "label": "Now" }, { "label": "Later" }],
            "multipleChoice": false,
            "allowWriteIns": false,
            "anonymous": false,
            "durationSeconds": 3600,
        })),
    )))
    .expect("opening a poll")
    {
        operations::CreatePollAnswer::Status201(poll) => poll.message_id,
        operations::CreatePollAnswer::Status202(_) => panic!("the poll was held"),
    };

    // Seen by `third`, whom the app has not signed in yet: `me` has signed in as often as the
    // deployment lets one name in ten minutes. Wide enough that the card and its time end well
    // before the actions.
    let wide = sign_in_at(cx, io, origin, &third.name, size(px(1600.), px(900.)));
    settle(cx, wide, "the grouped words and the poll", |window| {
        row_of(window, words).is_some() && poll_card(window, polled).is_some()
    });
    let away = point(px(200.), px(600.));
    cx.update_window(wide, |_, window, cx| window.pointer_move(away, None, cx))
        .unwrap();
    settle(cx, wide, "no row under the pointer", |window| {
        !actions_of(window, words) && !time_shown(window, polled)
    });
    let unseen = cx
        .update_window(wide, |_, window, _| {
            time_of(window, polled).map(|time| time.bounds())
        })
        .unwrap();
    assert!(
        unseen.is_some_and(|time| time.size.width > px(0.)),
        "the poll's time keeps its room unseen: {unseen:?}"
    );
    shot(cx, wide, "time-not-shown");
    let still = cx.capture_screenshot(wide).unwrap();
    let (row, scale) = cx
        .update_window(wide, |_, window, _| {
            (
                row_of(window, words).unwrap().bounds(),
                window.scale_factor(),
            )
        })
        .unwrap();
    hover(cx, wide, words);
    settle(cx, wide, "the grouped words' actions", |window| {
        actions_of(window, words)
    });
    linger(cx, wide, Duration::from_millis(300));
    let pointed = cx.capture_screenshot(wide).unwrap();
    let bar = cx
        .update_window(wide, |_, window, _| {
            actions(window, words).unwrap().bounds()
        })
        .unwrap();
    // The row holds nothing but the words, so whatever the pointer draws in it short of the
    // actions (and of the scroll bar over the end of the rows) is the time.
    let short_of_bar = |x: f32, _: f32| px(x) < bar.left();
    let ends_at = ink(&still, row, scale, short_of_bar)
        .map(|(x, _)| x)
        .max_by(f32::total_cmp)
        .expect("the grouped words are drawn");
    let appeared: Vec<_> = ink(&pointed, row, scale, |x, y| {
        short_of_bar(x, y) && differs(&still, &pointed, x, y, scale)
    })
    .collect();
    shot(cx, wide, "time-after-text");
    assert!(
        !appeared.is_empty(),
        "the time appeared in the grouped words' row"
    );
    let elsewhere: Vec<_> = appeared
        .iter()
        .filter(|(x, _)| *x <= ends_at)
        .take(8)
        .collect();
    assert!(
        elsewhere.is_empty(),
        "the time follows the words, ending at {ends_at} in {row:?}, and nothing else in the row \
         changed, but {elsewhere:?} did"
    );

    hover(cx, wide, polled);
    settle(cx, wide, "the poll's time", |window| {
        time_shown(window, polled) && actions_of(window, polled)
    });
    linger(cx, wide, Duration::from_millis(300));
    let (time, card, bar) = cx
        .update_window(wide, |_, window, cx| {
            window.render_frame(cx);
            (
                time_of(window, polled).unwrap().bounds(),
                poll_card(window, polled).unwrap().bounds(),
                actions(window, polled).unwrap().bounds(),
            )
        })
        .unwrap();
    shot(cx, wide, "time-beside-poll");
    assert!(time.left() >= card.right(), "the time is beside the card");
    assert!(
        time.right() <= bar.left(),
        "on a wide window the time ends before the actions"
    );
    assert!(
        (time.top() - card.top()).abs() <= px(6.),
        "the time is level with the card's top: {time:?} beside {card:?}"
    );

    // On a window narrower by as much as brings the actions 20 pixels over the time, which
    // stays where it is beside the card (the panes either side of the list keep their widths),
    // the time drops below them.
    let narrower = bar.left() - time.left() - px(20.);
    let narrow = sign_in_at(
        cx,
        io,
        origin,
        &third.name,
        size(px(1600.) - narrower, px(900.)),
    );
    settle(cx, narrow, "the poll on a narrower window", |window| {
        poll_card(window, polled).is_some()
    });
    let still = rows_still(cx, narrow, polled, words, away);
    hover(cx, narrow, polled);
    settle(cx, narrow, "the poll's time under its actions", |window| {
        time_shown(window, polled) && actions_of(window, polled)
    });
    linger(cx, narrow, Duration::from_millis(300));
    assert_unmoved(cx, narrow, polled, words, still);
    let (time, card, bar) = cx
        .update_window(narrow, |_, window, cx| {
            window.render_frame(cx);
            (
                time_of(window, polled).unwrap().bounds(),
                poll_card(window, polled).unwrap().bounds(),
                actions(window, polled).unwrap().bounds(),
            )
        })
        .unwrap();
    shot(cx, narrow, "time-below-actions");
    assert!(time.left() >= card.right(), "the time is beside the card");
    assert!(
        time.right() > bar.left() && time.left() < bar.right(),
        "the time reaches under the actions, which this step needs: {time:?}, {bar:?}"
    );
    assert!(
        time.top() >= bar.bottom() + px(2.) - px(0.5),
        "the time starts just below the actions: {time:?} under {bar:?}"
    );

    // On a window narrower again, by as much as leaves the card's line short of the card itself,
    // the time has no room beside it and is drawn under it.
    let narrowest = sign_in_at(
        cx,
        io,
        origin,
        &third.name,
        size(
            px(1600.) - narrower - (bar.right() - card.right()) - px(4.),
            px(900.),
        ),
    );
    settle(
        cx,
        narrowest,
        "the poll on the narrowest window",
        |window| poll_card(window, polled).is_some(),
    );
    let still = rows_still(cx, narrowest, polled, words, away);
    hover(cx, narrowest, polled);
    settle(cx, narrowest, "the poll's time under the card", |window| {
        time_shown(window, polled) && actions_of(window, polled)
    });
    linger(cx, narrowest, Duration::from_millis(300));
    let (time, card) = cx
        .update_window(narrowest, |_, window, cx| {
            window.render_frame(cx);
            (
                time_of(window, polled).unwrap().bounds(),
                poll_card(window, polled).unwrap().bounds(),
            )
        })
        .unwrap();
    shot(cx, narrowest, "time-under-card");
    assert!(
        time.top() >= card.bottom(),
        "the time has no room beside the card, so it is under it: {time:?}, {card:?}"
    );
    assert_unmoved(cx, narrowest, polled, words, still);

    // After a code block or a table, the time sits beside it where the two fit on the line and
    // goes under it where they do not, as `.message-after-row` wraps, the block as wide as what
    // it holds until the line is too narrow for it.
    // A group of their own after `third`'s word, short enough to stay one group within its
    // share of the list.
    post(third, *channel, "Blocks next.");
    post(me, *channel, "The head of a group of blocks.");
    let short = post(me, *channel, "```\nshort\n```");
    let table = post(me, *channel, "| a | b |\n| - | - |\n| 1 | 2 |");
    let long = post(
        me,
        *channel,
        &format!(
            "```\n{}\n```",
            "a line far wider than the window ".repeat(4)
        ),
    );
    settle(cx, wide, "the code blocks and the table", |window| {
        [short, long, table]
            .iter()
            .all(|&message| after_row(window, message).is_some())
    });
    let placed = cx
        .update_window(wide, |_, window, cx| {
            window.render_frame(cx);
            [short, long, table].map(|message| {
                let (block, time) = after_row(window, message).unwrap();
                (
                    block.bounds(),
                    time.bounds(),
                    row_of(window, message).unwrap().bounds(),
                )
            })
        })
        .unwrap();
    shot(cx, wide, "time-after-blocks");
    for (what, (block, time, row)) in [("short code", placed[0]), ("short table", placed[2])] {
        assert!(
            block.size.width < row.size.width / 2.,
            "the {what} is as wide as what it holds: {block:?} in {row:?}"
        );
        assert!(
            time.left() >= block.right(),
            "the time is beside the {what}: {time:?} after {block:?}"
        );
        assert!(
            (time.bottom() - block.bottom()).abs() <= px(1.),
            "the time is level with the {what}'s foot: {time:?} beside {block:?}"
        );
    }
    let (block, time, _) = placed[1];
    assert!(
        time.top() >= block.bottom(),
        "the time goes under the long code, too wide for it beside: {time:?} under {block:?}"
    );
    assert!(
        (time.left() - block.left()).abs() <= px(1.),
        "the time starts where the long code does: {time:?} under {block:?}"
    );
    wide
}

/// A table whose head names its columns' alignment, with inline code, a link, CJK, and Hebrew in
/// its cells, is as wide as what its columns hold, each column as wide as its widest cell, the
/// head's cells centred and the rest aligned as written; a table whose text is wider than the
/// message fills the line, its text wrapping in its cells and its columns still lined up; and a
/// code block whose lines are longer than the message scrolls sideways rather than wrapping,
/// reached by Tab only then (a short one is passed over), and scrolled by the arrow keys, Home and
/// End, and a touch pad's sideways swipe, which an upright swipe over it does not do; a text
/// file's line wider than its card scrolls it too. Then the tables and the code right to left, in
/// the mirrored pseudo-locale, written from another device.
fn tables_and_code(cx: &mut HeadlessAppContext, io: &Io, window: AnyWindowHandle, cast: &Cast) {
    let Cast {
        me, third, channel, ..
    } = cast;
    post(third, *channel, "Tables and code next.");
    check_weights(cx, window, me, *channel);
    let aligned = post(
        me,
        *channel,
        "Aligned as written:\n\n\
         | Name | Left | Centre | Right | 名前 | שם |\n\
         | --- | :-- | :-: | --: | --- | --- |\n\
         | `inline code` | a | b | 7 | 東京 | ירושלים |\n\
         | [a link](https://example.com/) | several words here | centred text | 1,234 | 大阪市 | תל אביב |\n\
         | short |",
    );
    let sentence = "Every column narrows by the same share of its slack, and its text wraps where the line runs out";
    let wide_table = post(
        me,
        *channel,
        &format!(
            "Wider than the line:\n\n| English | 日本語 | עברית |\n| --- | --- | --- |\n\
             | {sentence}. | {cjk} | {hebrew} |\n| {sentence}, again. | 短い | קצר |",
            cjk = "表は行が尽きるところで折り返し、各列はその余裕の同じ割合だけ狭くなります。表は行が尽きるところで折り返します。",
            hebrew = "כל עמודה מצטמצמת באותו חלק מהמרווח שלה, והטקסט שלה נשבר במקום שבו השורה נגמרת, שוב ושוב",
        ),
    );
    let long_line = format!(
        "let long = \"{}\"; // 一行がとても長いコードは横にスクロールする",
        "a line of code far wider than the message ".repeat(3)
    );
    let long_code = post(
        me,
        *channel,
        &format!("```rust\nfn main() {{\n    {long_line}\n}}\n```\n\nText after the code."),
    );
    let short_code = post(me, *channel, "```\nshort code\n```");
    settle(cx, window, "the tables and the code", |window| {
        [aligned, wide_table, long_code, short_code]
            .iter()
            .all(|&message| row_of(window, message).is_some())
            && cell_of(window, aligned, 2, 5).is_some()
            && code_of(window, long_code).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    check_tables(cx, window, aligned, wide_table, false);
    shot(cx, window, "tables");
    check_code(cx, window, long_code, short_code, false);
    select_code(cx, window, long_code, &long_line);
    text_file_scrolls(cx, io, window, cast);

    // Right to left: the tables start at the line's right, their columns from the right, and
    // the code still scrolls.
    block_on(third.client.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[AccountValue::new(
            &LANGUAGE,
            &MIRRORED.to_owned(),
        )])),
    )))
    .expect("writing the language");
    settle(cx, window, "the layout turned right to left", |_| true);
    let started = std::time::Instant::now();
    while !cx.update(|cx| LayoutDirection::global(cx).is_rtl()) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the layout never turned right to left"
        );
        linger(cx, window, Duration::from_millis(50));
    }
    settle(cx, window, "the tables right to left", |window| {
        cell_of(window, aligned, 2, 5).is_some() && code_of(window, long_code).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    check_tables(cx, window, aligned, wide_table, true);
    shot(cx, window, "tables-rtl");
    check_code(cx, window, long_code, short_code, true);
}

/// The words [`check_weights`] weighs: long enough that a weight's difference in width is several
/// pixels, short enough that three columns of them fit the line unwrapped.
const WEIGHED: &str = "Weighed by width";

/// Checks that a strong run and a table's head are drawn at 700, as a browser draws `strong` in a
/// paragraph and a `th` (the TypeScript client's stylesheet sets neither), not at a heading's 600.
/// `message` is a table whose columns hold [`WEIGHED`] strong, plain, and as the head, each
/// beside a shorter cell; a column is as wide as what it holds, so the plain one shows what a
/// cell adds to its text, and the others how wide their text is set, which its weight decides.
/// The table is deleted once weighed, leaving the list as the steps after this expect it.
fn check_weights(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    channel: ChannelId,
) {
    let message = post(
        me,
        channel,
        &format!("| x | y | {WEIGHED} |\n| --- | --- | --- |\n| **{WEIGHED}** | {WEIGHED} | z |"),
    );
    settle(cx, window, "the weighed table", |window| {
        cell_of(window, message, 1, 1).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (table, line) = (
            table_of(window, message).expect("the weighed table"),
            line_of(window, message).expect("the text the table is in"),
        );
        assert!(
            table.size.width < line.size.width - px(1.),
            "the weighed table fits its line, so no column is narrowed: {table:?} in {line:?}"
        );
        let width = |row, column| {
            cell_of(window, message, row, column)
                .expect("the weighed table's cell")
                .bounds()
                .size
                .width
        };
        let (strong, plain, head) = (width(1, 0), width(1, 1), width(0, 2));
        let set = |weight: FontWeight| {
            let mut font = aspen_gpui::fonts::text(cx);
            font.weight = weight;
            let run = TextRun {
                len: WEIGHED.len(),
                font,
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
                spacing: RunSpacing::default(),
            };
            window
                .text_system()
                .shape_line(WEIGHED.into(), window.rem_size(), &[run], None)
                .width
        };
        let (semibold, bold) = (set(FontWeight::SEMIBOLD), set(FontWeight::BOLD));
        assert!(
            bold - semibold > px(2.),
            "700 sets the words wider than 600 does: {bold:?}, {semibold:?}"
        );
        let frame = plain - set(FontWeight::NORMAL);
        for (what, drawn) in [("a strong run", strong), ("a table's head", head)] {
            let text = drawn - frame;
            assert!(
                (text - bold).abs() <= px(1.),
                "{what} is drawn at 700: {text:?} across, where 700 is {bold:?} and 600 \
                 {semibold:?}"
            );
        }
    })
    .unwrap();
    shot(cx, window, "weights");
    block_on(me.client.call(operations::delete_message(&message))).expect("deleting the table");
    settle(cx, window, "the weighed table gone", |window| {
        row_of(window, message).is_none()
    });
}

/// Checks the tables `tables_and_code` posts: `aligned`, narrower than the line, and `wide`,
/// filling it.
fn check_tables(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    aligned: MessageId,
    wide: MessageId,
    right_to_left: bool,
) {
    let image = cx.capture_screenshot(window).unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let scale = image.width() as f32 / f32::from(window.viewport_size().width);
        for (message, filling) in [(aligned, false), (wide, true)] {
            let line = line_of(window, message).expect("the text the table is in");
            let table = table_of(window, message).expect("the table");
            let start = |bounds: Bounds<Pixels>| {
                if right_to_left {
                    bounds.right()
                } else {
                    bounds.left()
                }
            };
            assert!(
                (start(table) - start(line)).abs() <= px(1.),
                "the table starts where the line does: {table:?} in {line:?}"
            );
            if filling {
                assert!(
                    (table.size.width - line.size.width).abs() <= px(1.),
                    "a table wider than its line fills it: {table:?} in {line:?}"
                );
            }
            // Every row's cells line up with the head's, and sit in reading order.
            let rows = if filling { 3 } else { 4 };
            let heads: Vec<Bounds<Pixels>> = (0..)
                .map_while(|column| cell_of(window, message, 0, column))
                .map(|cell| cell.bounds())
                .collect();
            if !filling {
                // Its columns hold their text alone, and the table no more than its columns and
                // its border.
                let (first, last) = (heads[0], heads[heads.len() - 1]);
                let columns = (last.right() - first.left()).max(first.right() - last.left());
                assert!(
                    table.size.width < line.size.width - px(100.)
                        && (table.size.width - columns).abs() <= px(2.),
                    "the table is as wide as its columns hold: {table:?} in {line:?}, columns \
                     {heads:?}"
                );
            }
            for pair in heads.windows(2) {
                let (first, next) = (pair[0], pair[1]);
                if right_to_left {
                    assert!(next.right() <= first.left() + px(1.), "{heads:?}");
                } else {
                    assert!(next.left() >= first.right() - px(1.), "{heads:?}");
                }
            }
            for row in 1..rows {
                for (column, head) in heads.iter().enumerate() {
                    let Some(cell) = cell_of(window, message, row, column) else {
                        break;
                    };
                    let cell = cell.bounds();
                    assert_eq!(
                        (cell.left(), cell.right()),
                        (head.left(), head.right()),
                        "row {row}'s cell {column} lines up with its head"
                    );
                }
            }
            if filling {
                let tall = cell_of(window, message, 1, 0).unwrap().bounds();
                assert!(
                    tall.size.height > heads[0].size.height * 2.,
                    "the long text wraps in its cell: {tall:?} under {:?}",
                    heads[0]
                );
                for column in 1..3 {
                    let beside = cell_of(window, message, 1, column).unwrap().bounds();
                    assert_eq!(
                        beside.size.height, tall.size.height,
                        "a row's cells are as tall as its tallest"
                    );
                }
            }
        }
        // The short row ends where its cell does.
        assert!(
            cell_of(window, aligned, 3, 1).is_none(),
            "nothing is drawn past a short row"
        );
        // Each cell's text is where its column puts it: the head's centred, and the rest as
        // the alignment row writes, or at the reading direction's start.
        let placed = |row: usize, column: usize| {
            let cell = cell_of(window, aligned, row, column).unwrap().bounds();
            let inner = Bounds::from_corners(
                cell.origin + point(px(3.), px(3.)),
                cell.bottom_right() - point(px(3.), px(3.)),
            );
            let xs: Vec<f32> = ink(&image, inner, scale, |_, _| true)
                .map(|(x, _)| x)
                .collect();
            let left = xs.iter().copied().fold(f32::MAX, f32::min);
            let right = xs.iter().copied().fold(f32::MIN, f32::max);
            assert!(left <= right, "row {row}'s cell {column} draws its text");
            (
                left - f32::from(cell.left()),
                f32::from(cell.right()) - right,
            )
        };
        let centred = |(before, after): (f32, f32)| (before - after).abs() <= 3.;
        let at_left = |(before, after): (f32, f32)| before < 12. && after > 12.;
        let at_right = |(before, after): (f32, f32)| after < 12. && before > 12.;
        assert!(
            centred(placed(0, 0)),
            "a head's cell is centred: {:?}",
            placed(0, 0)
        );
        assert!(
            at_left(placed(1, 1)),
            "a column aligned left: {:?}",
            placed(1, 1)
        );
        assert!(
            centred(placed(1, 2)),
            "a column centred: {:?}",
            placed(1, 2)
        );
        assert!(
            at_right(placed(1, 3)),
            "a column aligned right: {:?}",
            placed(1, 3)
        );
        // With no alignment written, a cell starts at the reading direction's start, but for
        // text that reads right to left, which is set right as a paragraph of it is.
        let at_start = if right_to_left { at_right } else { at_left };
        assert!(
            at_start(placed(1, 4)),
            "CJK at the start: {:?}",
            placed(1, 4)
        );
        assert!(
            at_right(placed(1, 5)),
            "Hebrew at the right: {:?}",
            placed(1, 5)
        );
    })
    .unwrap();
}

/// Checks the code blocks `tables_and_code` posts: `long`, whose lines are wider than the
/// message, and `short`, which fits.
fn check_code(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    long: MessageId,
    short: MessageId,
    right_to_left: bool,
) {
    let (block, line, text) = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (
                code_of(window, long).unwrap().bounds(),
                line_of(window, long).unwrap(),
                code_text_of(window, long).unwrap().bounds(),
            )
        })
        .unwrap();
    assert!(
        (block.size.width - line.size.width).abs() <= px(1.),
        "the code block is as wide as the line: {block:?} over {line:?}"
    );
    assert!(
        text.size.width > block.size.width + px(100.),
        "the code's lines do not wrap: {text:?} in {block:?}"
    );
    assert!(
        text.size.height < px(80.),
        "three lines of code stay three lines: {text:?}"
    );
    // The first line, short, starts at the block's left, where the scroll starts.
    let image = cx.capture_screenshot(window).unwrap();
    let scale = image.width() as f32
        / f32::from(
            cx.update_window(window, |_, window, _| window.viewport_size().width)
                .unwrap(),
        );
    let first = Bounds::from_corners(
        point(block.left() + px(3.), text.top()),
        point(block.left() + px(120.), text.top() + text.size.height / 3.),
    );
    assert!(
        ink(&image, first, scale, |_, _| true).count() > 20,
        "the first line shows at the block's left: {first:?}"
    );
    // Reached by Tab from its message, as the short block never is.
    click_box(cx, window, "general");
    let row = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| focused_row(window))
            .unwrap()
    };
    for (message, stops) in [(short, false), (long, true)] {
        let mut presses = 0;
        while row(cx).is_none() {
            press(cx, window, "shift-tab");
            settle(cx, window, "a key's effect", |_| true);
            presses += 1;
            assert!(presses < 20, "Shift+Tab never reached a row");
        }
        let mut presses = 0;
        press(cx, window, "end");
        settle(cx, window, "a key's effect", |_| true);
        while row(cx) != Some(message) {
            press(cx, window, "up");
            settle(cx, window, "a key's effect", |_| true);
            presses += 1;
            assert!(presses < 60, "Up never reached the message with the block");
        }
        let mut presses = 0;
        let reached = loop {
            press(cx, window, "tab");
            settle(cx, window, "a key's effect", |_| true);
            let (on_code, within) = cx
                .update_window(window, |_, window, _| {
                    let code = code_of(window, message).expect("the message's block is drawn");
                    let within = window.elements().into_iter().any(|element| {
                        element.try_focused().ok().flatten() == Some(true)
                            && element
                                .path()
                                .iter()
                                .any(|id| row_message(id) == Some(message))
                    });
                    (code.try_focused().ok().flatten() == Some(true), within)
                })
                .unwrap();
            if on_code || !within {
                break on_code;
            }
            presses += 1;
            assert!(presses < 20, "Tab never left the message with the block");
        };
        assert_eq!(
            reached, stops,
            "a code block is a Tab stop only where it does not fit"
        );
    }
    shot(
        cx,
        window,
        if right_to_left {
            "code-focused-rtl"
        } else {
            "code-focused"
        },
    );
    let left_of_text = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            code_text_of(window, long).unwrap().bounds().left()
        })
        .unwrap()
    };
    let start = left_of_text(cx);
    press(cx, window, "right");
    settle(cx, window, "Right scrolling the code", |_| true);
    let moved = start - left_of_text(cx);
    assert_eq!(moved, px(48.), "Right scrolls the code a step");
    press(cx, window, "end");
    settle(cx, window, "End scrolling the code", |_| true);
    let (block, text) = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (
                code_of(window, long).unwrap().bounds(),
                code_text_of(window, long).unwrap().bounds(),
            )
        })
        .unwrap();
    shot(
        cx,
        window,
        if right_to_left {
            "code-end-rtl"
        } else {
            "code-end"
        },
    );
    // The far end sits flush inside the block's padding (12 pixels, inside a rule of 1), as a
    // browser scrolls a `pre` to its end.
    let inner = block.right() - px(13.);
    assert!(
        (text.right() - inner).abs() <= px(0.5),
        "End shows the lines' far end inside the block's padding: {text:?} in {block:?}"
    );
    press(cx, window, "home");
    settle(cx, window, "Home scrolling the code back", |_| true);
    assert_eq!(left_of_text(cx), start, "Home scrolls back to the start");

    // A touch pad's sideways swipe over the block scrolls it, and the list not at all; an
    // upright swipe over it scrolls the list, not the block.
    let row_top = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            row_of(window, long).unwrap().bounds().top()
        })
        .unwrap()
    };
    let top = row_top(cx);
    swipe(cx, window, long, point(px(-90.), px(0.)));
    assert_eq!(
        start - left_of_text(cx),
        px(90.),
        "the swipe scrolls the code"
    );
    assert_eq!(
        row_top(cx),
        top,
        "a sideways swipe leaves the list where it is"
    );
    swipe(cx, window, long, point(px(0.), px(40.)));
    assert_eq!(
        start - left_of_text(cx),
        px(90.),
        "an upright swipe leaves the code"
    );
    assert_ne!(row_top(cx), top, "an upright swipe scrolls the list");
    shot(
        cx,
        window,
        if right_to_left {
            "code-swiped-rtl"
        } else {
            "code-swiped"
        },
    );
    // Back to the newest, as the next step expects.
    swipe(cx, window, long, point(px(0.), px(-4000.)));
    press(cx, window, "home");
}

/// A drag across the long code block's second line, from its start to the start of the line under
/// it, selects the line whole, past the block's edge, where the rest of it is out of sight, and
/// copying gives it: `line`, the indentation before it trimmed as the copy trims what it copies.
fn select_code(cx: &mut HeadlessAppContext, window: AnyWindowHandle, long: MessageId, line: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
    let (block, text) = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (
                code_of(window, long).expect("the long code block").bounds(),
                code_text_of(window, long).expect("its code").bounds(),
            )
        })
        .unwrap();
    assert!(
        text.right() > block.right() + px(100.),
        "the line runs out of sight past the block's edge: {text:?} in {block:?}"
    );
    // Three lines, the second the long one.
    let row = text.size.height / 3.;
    let from = point(text.left() + px(1.), text.top() + row * 1.5);
    let to = point(text.left() + px(1.), text.top() + row * 2.5);
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window, "the code selected", |_| true);
    shot(cx, window, "code-selected");
    press(cx, window, "ctrl-c");
    let copied = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|copied| copied.text());
    assert_eq!(
        copied.as_deref(),
        Some(line),
        "copying the selection gives the code's line whole"
    );
    // Let go of the selection, as the next step expects none.
    click_box(cx, window, "general");
}

/// A text file whose line is wider than its card scrolls the card sideways: End, once the card
/// is focused, moves what it shows.
fn text_file_scrolls(cx: &mut HeadlessAppContext, io: &Io, window: AnyWindowHandle, cast: &Cast) {
    let Cast { me, channel, .. } = cast;
    let file = support::upload(
        &me.client,
        io,
        format!(
            "{}\n",
            "a text file's line far wider than its card ".repeat(8)
        )
        .into_bytes(),
        "wide.txt",
        "text/plain",
        json!({}),
    );
    let filed = post_files(me, *channel, "a wide text file", &[file]);
    let label = tr::text_attachment_label("wide.txt");
    settle(cx, window, "the wide text file's lines", |window| {
        in_row(window, filed, &label).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    click_in_row(cx, window, filed, &label);
    settle(cx, window, "the card focused", |window| {
        in_row(window, filed, &label)
            .is_some_and(|card| card.try_focused().ok().flatten() == Some(true))
    });
    let card = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            in_row(window, filed, &label).unwrap().bounds()
        })
        .unwrap();
    let before = cx.capture_screenshot(window).unwrap();
    press(cx, window, "end");
    settle(cx, window, "End's effect", |_| true);
    let after = cx.capture_screenshot(window).unwrap();
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();
    let moved = ink(&before, card, scale, |_, _| true)
        .filter(|(x, y)| differs(&before, &after, *x, *y, scale))
        .count();
    shot(cx, window, "text-file-scrolled");
    assert!(
        moved > 50,
        "End scrolls the text file's card: {moved} points changed"
    );
}

/// A touch pad's swipe by `delta` over `message`'s code block, as one gesture.
fn swipe(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
    delta: Point<Pixels>,
) {
    let at = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            code_of(window, message).unwrap().bounds().center()
        })
        .unwrap();
    for (phase, delta) in [
        (TouchPhase::Started, point(px(0.), px(0.))),
        (TouchPhase::Moved, delta),
        (TouchPhase::Ended, point(px(0.), px(0.))),
    ] {
        cx.update_window(window, |_, window, cx| {
            window.pointer_move(at, None, cx);
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(delta),
                    modifiers: Modifiers::default(),
                    touch_phase: phase,
                    source: ScrollSource::Pointer,
                }),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    }
    settle(cx, window, "the swipe's effect", |_| true);
}

/// The element of `message`'s row whose path ends with `suffix`.
fn in_message(
    window: &Window,
    message: MessageId,
    suffix: &[ElementId],
) -> Option<ElementSnapshot> {
    let row = row_id(message);
    window
        .elements()
        .into_iter()
        .find(|element| element.path().contains(&row) && element.path().ends_with(suffix))
}

/// The cell at `row` and `column` of `message`'s first table.
fn cell_of(
    window: &Window,
    message: MessageId,
    row: usize,
    column: usize,
) -> Option<ElementSnapshot> {
    in_message(
        window,
        message,
        &[("table-row", row).into(), ("table-cell", column).into()],
    )
}

/// `message`'s first table.
fn table_of(window: &Window, message: MessageId) -> Option<Bounds<Pixels>> {
    in_message(window, message, &[("table", 0usize).into()]).map(|table| table.bounds())
}

/// `message`'s first code block.
fn code_of(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    in_message(window, message, &[("code", 0usize).into()])
}

/// The code `message`'s first code block holds, as wide as its longest line.
fn code_text_of(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    in_message(
        window,
        message,
        &[("code", 0usize).into(), "code-text".into()],
    )
}

/// `message`'s text, which spans the message's line.
fn line_of(window: &Window, message: MessageId) -> Option<Bounds<Pixels>> {
    in_message(window, message, &["message-body".into()]).map(|body| body.bounds())
}

/// The block a grouped `message` ends with and its time beside or under it, seen or keeping its
/// room (`aspen_gpui::markdown`'s `Block::AfterRow`).
fn after_row(window: &Window, message: MessageId) -> Option<(ElementSnapshot, ElementSnapshot)> {
    let row = row_id(message);
    let found = |id: ElementId| {
        window
            .elements()
            .into_iter()
            .find(|element| element.path().contains(&row) && element.path().last() == Some(&id))
    };
    Some((
        found("after-row-block".into())?,
        found(("after-time", 0usize).into())?,
    ))
}

/// Where `message`'s row and `above`'s are drawn with the pointer at `away`, over neither.
fn rows_still(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
    above: MessageId,
    away: Point<Pixels>,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    cx.update_window(window, |_, window, cx| window.pointer_move(away, None, cx))
        .unwrap();
    settle(cx, window, "no row under the pointer", |window| {
        !actions_of(window, message) && !time_shown(window, message)
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (
            row_of(window, message).unwrap().bounds(),
            row_of(window, above).unwrap().bounds(),
        )
    })
    .unwrap()
}

/// Asserts that `message`'s row and `above`'s are drawn where [`rows_still`] found them, now that
/// the pointer is over `message` and its actions and time show.
fn assert_unmoved(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
    above: MessageId,
    still: (Bounds<Pixels>, Bounds<Pixels>),
) {
    let pointed = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (
                row_of(window, message).unwrap().bounds(),
                row_of(window, above).unwrap().bounds(),
            )
        })
        .unwrap();
    assert_eq!(
        pointed, still,
        "the pointer over the row moves neither it nor the row above (row, above)"
    );
}

/// Moves the pointer onto the middle of `message`'s row.
fn hover(cx: &mut HeadlessAppContext, window: AnyWindowHandle, message: MessageId) {
    cx.update_window(window, |_, window, cx| {
        let row = row_of(window, message).expect("the row is drawn").bounds();
        window.pointer_move(row.center(), None, cx);
    })
    .unwrap();
}

/// `message`'s actions, where they are drawn.
fn actions(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    in_row(window, message, &tr::message_actions_label())
}

fn actions_of(window: &Window, message: MessageId) -> bool {
    actions(window, message).is_some()
}

/// Whether the time a grouped `message` shows after a block is seen, not only keeping its room.
fn time_shown(window: &Window, message: MessageId) -> bool {
    time_of(window, message).is_some_and(|time| time.visible())
}

/// The time a grouped `message` shows after a block, seen or keeping its room.
fn time_of(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    let id = ElementId::Name(format!("time-{}", message.0).into());
    window
        .elements()
        .into_iter()
        .find(|element| element.path().last() == Some(&id))
}

/// The card of the poll `message` shows, which asks "Which time?".
fn poll_card(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    in_row(window, message, &tr::poll::label("Which time?"))
}

/// The points of `within`, in the window's pixels, of `image` (drawn at `scale`) that differ from
/// the colour at its top right corner, which is the ground, and that `keep` keeps.
fn ink(
    image: &image::RgbaImage,
    within: Bounds<Pixels>,
    scale: f32,
    keep: impl Fn(f32, f32) -> bool,
) -> impl Iterator<Item = (f32, f32)> {
    let at = |value: Pixels| (f32::from(value) * scale) as u32;
    let (left, top, right, bottom) = (
        at(within.left()),
        at(within.top()),
        at(within.right()).min(image.width()) - 1,
        at(within.bottom()).min(image.height()) - 1,
    );
    let ground = *image.get_pixel(right, top);
    (top..=bottom)
        .flat_map(move |y| (left..=right).map(move |x| (x, y)))
        .filter(move |(x, y)| distance(*image.get_pixel(*x, *y), ground) > 60)
        .map(move |(x, y)| (x as f32 / scale, y as f32 / scale))
        .filter(move |(x, y)| keep(*x, *y))
}

/// Whether the pixel at `x`, `y` (the window's) differs between `before` and `after`.
fn differs(
    before: &image::RgbaImage,
    after: &image::RgbaImage,
    x: f32,
    y: f32,
    scale: f32,
) -> bool {
    let (x, y) = ((x * scale) as u32, (y * scale) as u32);
    distance(*before.get_pixel(x, y), *after.get_pixel(x, y)) > 60
}

fn distance(a: image::Rgba<u8>, b: image::Rgba<u8>) -> u32 {
    a.0.iter()
        .zip(b.0)
        .take(3)
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// Where general's message box is, which must show.
fn general_box(window: &Window) -> Bounds<Pixels> {
    message_box(window, "general")
        .expect("general's message box")
        .bounds()
}
