//! Drives DMs, pictures in them, threads, reactions, and blocking headlessly against a running
//! deployment, checking what the deployment holds after each change and saving a PNG of each
//! state:
//! `cargo run -p aspen_gpui --example dms -- http://127.0.0.1:19100 <directory>`.
//! Registers four accounts who share a community, and a dozen more who start enough group DMs
//! with one of them to fill more than a page, so the deployment must allow registration without
//! an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::{
    CreateMessageAnswer, GetMessageQuery, ListBlocksQuery, ListDmsQuery, ListReactorsQuery,
    ReplyInThreadAnswer,
};
use aspen_client_core::emoji::data;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::Client;
use aspen_client_core::sync::DM_PAGE;
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::{Channel, Message};
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{
    BoxOf, click, linger, no_close_only_buttons, save, shows_box, sign_in, type_into, type_into_box,
};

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

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let names: [String; 4] = std::array::from_fn(|_| support::register(&io, &origin));
    let seeded = support::seed_community(&io, &origin, &names[0], &names[1]);
    // One session each for every check, so the drive stays within the deployment's limit of
    // sign-ins.
    let [me, pal, third, fourth] = names.map(|name| Person::new(&io, &origin, name));
    let community = block_on(me.client.call(operations::get_channel(&seeded.channel)))
        .expect("reading general")
        .community
        .expect("general is a community's");
    let invite = block_on(
        me.client
            .call(operations::create_invite(&community, &request(json!({})))),
    )
    .expect("inviting");
    for joining in [&third, &fourth] {
        block_on(joining.client.call(operations::join_community(
            &community,
            &request(json!({ "inviteCode": invite.code })),
        )))
        .expect("joining");
    }

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    let people = [&me, &pal, &third, &fourth];
    direct_messages(&mut cx, window, &io, &me, &pal, &directory);
    group_messages(&mut cx, window, &people, &directory);
    reactions(&mut cx, window, &me, &pal, seeded.newest, &directory);
    threads(
        &mut cx,
        window,
        &me,
        seeded.channel,
        seeded.newest,
        &directory,
    );
    thread_announced(&mut cx, window, &pal, seeded.channel, &directory);
    blocking(&mut cx, window, &me, &pal, &directory);
    older_dms_on_sight(&mut cx, &io, &origin, &community, &invite.code, &directory);
}

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// The caller's DMs as the deployment holds them.
fn dms(person: &Person) -> Vec<Channel> {
    block_on(
        person
            .client
            .call(operations::list_dms(&ListDmsQuery::default())),
    )
    .expect("listing the DMs")
    .data
}

/// Whether `element` lies inside the element whose id is the name `id`.
fn within(element: &ElementSnapshot, id: &str) -> bool {
    element
        .path()
        .iter()
        .any(|on| matches!(on, ElementId::Name(name) if name.as_ref() == id))
}

/// Clicks the one element labelled `label` that `keep` keeps, where others share the label.
fn click_where(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    keep: impl Fn(&ElementSnapshot) -> bool,
) {
    cx.update_window(window, |_, window, cx| {
        let mut found: Vec<_> = window
            .find_all_by_label(label)
            .into_iter()
            .filter(|element| keep(element))
            .collect();
        assert_eq!(found.len(), 1, "{} elements labelled {label}", found.len());
        click(window, &found.pop().unwrap(), cx);
    })
    .unwrap();
}

fn click_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    click_where(cx, window, label, |_| true);
}

/// Puts the pointer over the element labelled `label`, inside a message's row, so that message's
/// actions show. The seeded conversation's last message is not the channel's newest: those who
/// joined after it are announced below it.
fn hover_on(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let over = window.find_by_label(label).bounds().center();
        window.pointer_move(over, None, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        shows(window, &tr::more_message_actions())
    });
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether something labelled `label` takes presses: shown, and not busy with what it last asked
/// the deployment, whose event can show the change before the answer arrives.
fn takes_presses(window: &Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|found| !found.busy())
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// The rail's entry for the DMs, named "Direct messages" and then what is unread in them.
fn dms_entry(window: &Window) -> ElementSnapshot {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .find(|link| {
            link.label()
                .is_some_and(|label| label.starts_with(&tr::dms::label()))
        })
        .expect("the rail's DMs entry")
}

/// Opens the DMs from the rail.
fn open_dms(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        let entry = dms_entry(window);
        click(window, &entry, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        dms_entry(window).selected() == Some(true) && shows(window, &tr::dms::new_message())
    });
}

/// Chooses `names` in the open people picker by searching for each, then confirms with
/// `confirm`, returning once the picker has closed.
fn pick_people(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    people: &[&Person],
    confirm: &str,
    directory: &Path,
    screen: &str,
) {
    for person in people {
        let choice = format!("{} (@{})", person.name, person.name);
        let search = tr::dms::search();
        cx.update_window(window, |_, window, cx| {
            let input = window.find_by_label(&search);
            click(window, &input, cx);
            window.press("secondary-a", cx);
            window.press("backspace", cx);
            window.input(&person.name, cx);
        })
        .unwrap();
        settle(cx, window, |window| shows(window, &choice));
        click_label(cx, window, &choice);
        settle(cx, window, |window| {
            window.find_by_label(&choice).checked() == Some(true)
        });
    }
    save(cx, window, directory, screen);
    // "Message" in English also labels the message box of a DM open behind the picker.
    click_where(cx, window, confirm, |found| {
        found.role() == Some(Role::Button)
    });
    settle(cx, window, |window| !shows(window, &tr::dms::search()));
}

/// Starting a DM from the DMs' "New message", sending in it, and the other person's answer
/// and picture arriving.
fn direct_messages(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    me: &Person,
    pal: &Person,
    directory: &Path,
) {
    open_dms(cx, window);
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "dms-empty");

    click_label(cx, window, &tr::dms::new_message());
    settle(cx, window, |window| shows(window, &tr::dms::search()));
    save(cx, window, directory, "picker");
    pick_people(
        cx,
        window,
        &[pal],
        &tr::dms::start(),
        directory,
        "picker-chosen",
    );
    let dm_box = BoxOf::Dm(&pal.name);
    settle(cx, window, |window| shows_box(window, dm_box));
    let dm = until_held(
        cx,
        window,
        "a DM with the other person",
        || dms(me),
        |held| {
            held.iter()
                .any(|dm| dm.ty == ChannelType::Dm && dm.recipients.contains(&pal.id))
        },
    )
    .into_iter()
    .find(|dm| dm.ty == ChannelType::Dm && dm.recipients.contains(&pal.id))
    .unwrap()
    .id;

    type_into_box(cx, window, dm_box, "Hello from the DMs");
    press(cx, window, "enter");
    until_held(
        cx,
        window,
        "the DM's message",
        || support::newest_messages(&pal.client, dm, 1),
        |newest| {
            newest
                .first()
                .is_some_and(|m| m.content == "Hello from the DMs")
        },
    );
    let answer = block_on(pal.client.call(operations::create_message(
        &dm,
        &request(json!({ "content": "Hello back" })),
    )))
    .expect("answering");
    assert!(matches!(answer, CreateMessageAnswer::Status201(_)));
    // The other person's picture is drawn as its message is announced, which may be before the
    // deployment has committed the message and so let the reader read the file.
    let view = support::upload(
        &pal.client,
        io,
        support::picture(800, 500, ImageFormat::Png, [60, 140, 200]),
        "view.png",
        "image/png",
        json!({ "width": 800, "height": 500, "description": "A view across the bay" }),
    );
    support::wait_for_previews(&pal.client, &[view]);
    // Sent beside the app rather than blocking it, which would hold the app's events back until
    // the deployment answered, after the commit.
    let sent = Rc::new(RefCell::new(None));
    let sending = (pal.client.clone(), sent.clone());
    let send = operations::create_message(
        &dm,
        &request(json!({ "content": "", "attachments": [view] })),
    );
    cx.update(|cx| {
        cx.foreground_executor()
            .spawn(async move {
                let answer = sending.0.call(send).await;
                *sending.1.borrow_mut() = Some(answer);
            })
            .detach()
    });
    settle(cx, window, |window| shows(window, "A view across the bay"));
    settle(cx, window, |_| sent.borrow().is_some());
    let sent = sent.take().unwrap().expect("sending a picture");
    assert!(matches!(sent, CreateMessageAnswer::Status201(_)));
    linger(cx, window, Duration::from_secs(1));
    // The row is the DM's, the one open, which shows the other person's card rather than
    // going where the reader is.
    let shows_card = tr::profile::show(&pal.name);
    let row = |window: &Window| {
        window.find_all_by_role(Role::Link).into_iter().find(|row| {
            row.label()
                .is_some_and(|label| label.starts_with(&shows_card))
        })
    };
    cx.update_window(window, |_, window, _| {
        let row = row(window).expect("the DM's row offers the other person's card");
        assert_eq!(row.selected(), Some(true));
    })
    .unwrap();
    save(cx, window, directory, "dm");
    cx.update_window(window, |_, window, cx| {
        let row = row(window).unwrap();
        support::drive::click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        shows(window, &tr::profile::card_label(&pal.name))
    });
    save(cx, window, directory, "dm-row-card");
    press(cx, window, "escape");
    settle(cx, window, |window| {
        !shows(window, &tr::profile::card_label(&pal.name)) && shows_box(window, dm_box)
    });
}

/// Starting a group, adding someone to it, and leaving it, here and on another device while it
/// is shown here.
fn group_messages(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    people: &[&Person; 4],
    directory: &Path,
) {
    let [me, pal, third, fourth] = *people;
    click_label(cx, window, &tr::dms::new_message());
    settle(cx, window, |window| shows(window, &tr::dms::search()));
    pick_people(
        cx,
        window,
        &[pal, third],
        &tr::dms::start(),
        directory,
        "group-chosen",
    );
    let is_group = |dm: &Channel| {
        dm.ty == ChannelType::GroupDm
            && dm.recipients.contains(&pal.id)
            && dm.recipients.contains(&third.id)
    };
    let group = until_held(
        cx,
        window,
        "the group",
        || dms(me),
        |held| held.iter().any(is_group),
    )
    .into_iter()
    .find(is_group)
    .unwrap();
    let title = |group: &Channel| {
        group
            .recipients
            .iter()
            .filter(|id| **id != me.id)
            .map(|id| {
                people
                    .iter()
                    .find(|person| person.id == *id)
                    .expect("one of the drive's people")
                    .name
                    .as_str()
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let titled = title(&group);
    settle(cx, window, |window| shows_box(window, BoxOf::Dm(&titled)));
    save(cx, window, directory, "group");

    click_label(cx, window, &tr::dms::add_people());
    settle(cx, window, |window| shows(window, &tr::dms::search()));
    // Those already in the group are not offered.
    cx.update_window(window, |_, window, _| {
        let offered = format!("{} (@{})", pal.name, pal.name);
        assert!(!shows(window, &offered), "a member of the group is offered");
    })
    .unwrap();
    pick_people(cx, window, &[fourth], &tr::dms::add(), directory, "adding");
    let group = until_held(
        cx,
        window,
        "the fourth person in the group",
        || block_on(me.client.call(operations::get_channel(&group.id))).expect("reading the group"),
        |held| held.recipients.contains(&fourth.id),
    );
    let titled = title(&group);
    let dm_box = BoxOf::Dm(&titled);
    settle(cx, window, |window| shows_box(window, dm_box));
    save(cx, window, directory, "group-added");

    click_label(cx, window, &tr::dms::leave());
    settle(cx, window, |window| {
        shows(window, &tr::dms::leave_heading())
    });
    no_close_only_buttons(cx, window);
    save(cx, window, directory, "leaving");
    click_where(cx, window, &tr::dms::leave(), |button| {
        !within(button, "dm-leave")
    });
    until_held(
        cx,
        window,
        "the group without the caller",
        || {
            block_on(pal.client.call(operations::get_channel(&group.id)))
                .expect("reading the group")
        },
        |held| !held.recipients.contains(&me.id),
    );
    assert!(dms(me).iter().all(|dm| dm.id != group.id));
    // Left here, the DMs show with none open, not a note that it is gone.
    settle(cx, window, |window| !shows_box(window, dm_box));
    save(cx, window, directory, "group-left");
    cx.update_window(window, |_, window, _| {
        assert!(
            !shows(window, &tr::dms::not_found()),
            "a group left here closes rather than saying it is gone"
        );
    })
    .unwrap();

    // Left on another device while it is shown here, a group says in its place that it is
    // gone, and its box goes.
    let elsewhere = block_on(me.client.call(operations::open_dm(&request(json!({
        "recipients": [pal.id, fourth.id],
    })))))
    .expect("starting a group");
    let titled = title(&elsewhere);
    let dm_box = BoxOf::Dm(&titled);
    support::drive::open_app_link(cx, window, &format!("aspen://app/dms/{}", elsewhere.id.0));
    settle(cx, window, |window| shows_box(window, dm_box));
    block_on(me.client.call(operations::leave_dm(&elsewhere.id))).expect("leaving elsewhere");
    settle(cx, window, |window| {
        shows(window, &tr::dms::not_found()) && !shows_box(window, dm_box)
    });
    save(cx, window, directory, "group-gone");
}

/// Who reacted to `message` with `emoji`, as the deployment holds it.
fn reactors(reader: &Person, message: MessageId, emoji: &str) -> Vec<UserId> {
    block_on(reader.client.call(operations::list_reactors(
        &message,
        &emoji.to_owned(),
        &ListReactorsQuery::default(),
    )))
    .expect("listing who reacted")
    .data
    .into_iter()
    .map(|user| user.id)
    .collect()
}

/// A chip, the quick reactions of the message's menu, the emoji picker, and the list of
/// who reacted, from which the owner takes someone's reaction away.
fn reactions(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    newest: MessageId,
    directory: &Path,
) {
    open_general(cx, window);
    // A chip adds the reader's reaction to the others'.
    click_label(cx, window, &tr::react_with("🚀"));
    settle(cx, window, |window| {
        shows(window, &tr::you_reacted_with("🚀"))
    });
    until_held(
        cx,
        window,
        "the caller's rocket",
        || reactors(me, newest, "🚀"),
        |held| held.contains(&me.id),
    );
    save(cx, window, directory, "reacted");

    // The menu offers the quick reactions first: the reader's frequent emoji, then the defaults.
    hover_on(cx, window, &tr::you_reacted_with("🚀"));
    click_label(cx, window, &tr::more_message_actions());
    settle(cx, window, |window| shows(window, &tr::quick_reactions()));
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "quick-reactions");
    click_where(cx, window, &tr::react_with("😄"), |button| {
        within(button, "quick-reactions")
    });
    until_held(
        cx,
        window,
        "the caller's grin",
        || reactors(me, newest, "😄"),
        |held| held.contains(&me.id),
    );
    settle(cx, window, |window| {
        shows(window, &tr::you_reacted_with("😄"))
    });

    // The chip that adds a reaction opens the emoji picker, its search taking the keyboard;
    // what is picked is added and the picker closes.
    click_where(cx, window, &tr::add_reaction(), |button| {
        within(button, "reactions")
    });
    settle(cx, window, |window| shows(window, &tr::emoji_search()));
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "reaction-picker");
    let heart = data::name_of("❤\u{fe0f}", i18n::shown().emoji).expect("the heart has a name");
    type_into(cx, window, &tr::emoji_search(), "red heart");
    settle(cx, window, |window| shows(window, heart));
    save(cx, window, directory, "reaction-picker-search");
    click_label(cx, window, heart);
    settle(cx, window, |window| !shows(window, &tr::emoji_search()));
    until_held(
        cx,
        window,
        "the caller's heart",
        || reactors(me, newest, "❤\u{fe0f}"),
        |held| held.contains(&me.id),
    );

    // Everyone who reacted, by emoji; the owner may take another's reaction away.
    hover_on(cx, window, &tr::you_reacted_with("🚀"));
    click_label(cx, window, &tr::more_message_actions());
    // The menu's item, not the button the message's row shows beside it.
    let item = |element: &ElementSnapshot| element.role() == Some(Role::MenuItem);
    settle(cx, window, |window| {
        window
            .find_all_by_label(&tr::view_reactions())
            .iter()
            .any(item)
    });
    click_where(cx, window, &tr::view_reactions(), item);
    let remove = tr::remove_reactor(&pal.name);
    settle(cx, window, |window| shows(window, &remove));
    save(cx, window, directory, "reactors");
    click_label(cx, window, &remove);
    until_held(
        cx,
        window,
        "the other person's reaction taken away",
        || reactors(me, newest, "👍"),
        |held| !held.contains(&pal.id) && held.contains(&me.id),
    );
    settle(cx, window, |window| !shows(window, &remove));
    save(cx, window, directory, "reactor-removed");
    press(cx, window, "escape");
    linger(cx, window, Duration::from_millis(300));
}

/// Back to the seeded community's general channel.
fn open_general(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let open = cx
        .update_window(window, |_, window, _| shows_box(window, "general"))
        .unwrap();
    if open {
        return;
    }
    cx.update_window(window, |_, window, cx| {
        let community = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| {
                row.label()
                    .is_some_and(|label| label.starts_with("Screens "))
            })
            .expect("the seeded community on the rail");
        click(window, &community, cx);
    })
    .unwrap();
    settle(cx, window, |window| shows_box(window, "general"));
}

/// Starting a thread from a message, replying in it, sending a reply to the channel too,
/// following and unfollowing it, and closing it.
fn threads(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    general: ChannelId,
    starter: MessageId,
    directory: &Path,
) {
    open_general(cx, window);
    hover_on(cx, window, &tr::you_reacted_with("🚀"));
    click_where(cx, window, &tr::threads::reply_in_thread(), |button| {
        within(button, "message-actions")
    });
    settle(cx, window, |window| {
        shows_box(window, BoxOf::Thread) && shows(window, &tr::threads::close())
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "thread-new");

    type_into_box(cx, window, BoxOf::Thread, "The first reply");
    press(cx, window, "enter");
    let read_starter = || {
        block_on(me.client.call(operations::get_message(
            &starter,
            &GetMessageQuery::default(),
        )))
        .expect("reading the starter")
        .data
    };
    let thread = until_held(cx, window, "the thread", read_starter, |held| {
        held.thread.is_some()
    })
    .thread
    .unwrap();
    let first = until_held(
        cx,
        window,
        "the first reply",
        || support::newest_messages(&me.client, thread, 1),
        |newest| {
            newest
                .first()
                .is_some_and(|m| m.content == "The first reply")
        },
    )[0]
    .id;
    // The panel shows the thread now, its reply drawn, and the starter its summary. It opens the
    // thread as the thread is announced, which may be before the deployment has committed it.
    settle(cx, window, |window| {
        shows(window, &tr::threads::unfollow())
            && history_drawn(window, first)
            && window.find_all_by_role(Role::Link).iter().any(|link| {
                link.label()
                    .is_some_and(|label| label.starts_with(&tr::threads::replies(1)))
            })
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "thread");

    // A reply sent to the channel too is echoed there.
    let echo = tr::threads::echo_to_parent("#general");
    click_label(cx, window, &echo);
    settle(cx, window, |window| {
        window.find_by_label(&echo).checked() == Some(true)
    });
    type_into_box(cx, window, BoxOf::Thread, "Echoed to general");
    press(cx, window, "enter");
    let reply = until_held(
        cx,
        window,
        "the reply in the thread",
        || support::newest_messages(&me.client, thread, 1),
        |newest| {
            newest
                .first()
                .is_some_and(|m| m.content == "Echoed to general")
        },
    )[0]
    .id;
    until_held(
        cx,
        window,
        "the echo in general",
        || support::newest_messages(&me.client, general, 1),
        |newest| newest.first().is_some_and(|m| m.echo_of == Some(reply)),
    );
    // The echo shows the reply's text, and the way back to its thread.
    settle(cx, window, |window| {
        shows(window, &tr::threads::view_thread())
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "thread-echoed");

    // Taking part follows the thread; the bell lets it go and takes it back.
    let follows = || {
        block_on(me.client.call(operations::read_follows()))
            .expect("reading the follows")
            .data
            .into_iter()
            .map(|follow| follow.thread)
            .collect::<Vec<_>>()
    };
    assert!(follows().contains(&thread), "replying follows the thread");
    settle(cx, window, |window| shows(window, &tr::threads::unfollow()));
    click_label(cx, window, &tr::threads::unfollow());
    until_held(cx, window, "the thread unfollowed", follows, |held| {
        !held.contains(&thread)
    });
    settle(cx, window, |window| {
        takes_presses(window, &tr::threads::follow())
    });
    save(cx, window, directory, "thread-unfollowed");
    click_label(cx, window, &tr::threads::follow());
    until_held(cx, window, "the thread followed", follows, |held| {
        held.contains(&thread)
    });
    settle(cx, window, |window| shows(window, &tr::threads::unfollow()));

    click_label(cx, window, &tr::threads::close());
    settle(cx, window, |window| !shows_box(window, BoxOf::Thread));
    save(cx, window, directory, "thread-closed");
}

/// Whether `message`'s row is drawn, with no skeleton standing in for any history.
fn history_drawn(window: &Window, message: MessageId) -> bool {
    let row = ElementId::Name(format!("message-{message}").into());
    window
        .elements()
        .iter()
        .any(|element| element.path().last() == Some(&row))
        && !window
            .find_all_by_role(Role::Status)
            .iter()
            .any(|status| within(status, "history-loading"))
}

/// A thread `pal` starts in `channel` with one reply, returning the reply.
fn start_thread(pal: &Person, channel: ChannelId) -> Message {
    let starter = block_on(pal.client.call(operations::create_message(
        &channel,
        &request(json!({ "content": "Start a thread here" })),
    )))
    .expect("posting the starter");
    let CreateMessageAnswer::Status201(starter) = starter else {
        panic!("the starter was held");
    };
    let reply = block_on(pal.client.call(operations::reply_in_thread(
        &starter.id,
        &request(json!({ "content": "The thread's first reply" })),
    )))
    .expect("replying in a thread");
    let ReplyInThreadAnswer::Status201(reply) = reply else {
        panic!("the reply was held");
    };
    reply
}

/// Presses the summary of `reply`'s thread once it counts the reply, and draws the next frame
/// before the executor runs again to take in any answer, returning whether a skeleton stands in
/// for the thread's replies (`HistorySkeleton`) and whether the reply is drawn.
fn open_thread(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    reply: &Message,
) -> (bool, bool) {
    let summary = format!("thread-summary-{}", reply.channel_id.0);
    let replied = tr::threads::replies(1);
    let link = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|link| within(link, &summary))
            .filter(|link| {
                link.label()
                    .is_some_and(|label| label.starts_with(&replied))
            })
    };
    settle(cx, window, |window| link(window).is_some());
    cx.update_window(window, |_, window, cx| {
        let link = link(window).unwrap();
        click(window, &link, cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(shows_box(window, BoxOf::Thread), "the thread's panel opens");
        let reading = window
            .find_all_by_role(Role::Status)
            .into_iter()
            .any(|status| {
                within(&status, "history-loading") && status.label() == Some(tr::loading().as_str())
            });
        (reading, history_drawn(window, reply.id))
    })
    .unwrap()
}

/// A thread another starts while the reader watches, opened from its starter's summary. The
/// store holds its replies from its announcement on (`RecordStore::hold_unreplied_thread`), so it
/// opens with its reply drawn and no skeleton standing in, read from nothing.
fn thread_announced(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    general: ChannelId,
    directory: &Path,
) {
    open_general(cx, window);
    let reply = start_thread(pal, general);
    let (reading, drawn) = open_thread(cx, window, &reply);
    assert!(
        !reading && drawn,
        "a thread announced while watched opens with its reply"
    );
    save(cx, window, directory, "thread-held");
    click_label(cx, window, &tr::threads::close());
    settle(cx, window, |window| !shows_box(window, BoxOf::Thread));
}

/// Someone in more DMs than a page holds: the list's end, scrolled into view, reads the next
/// page without being pressed (`OlderDms`), and the list then holds them all.
fn older_dms_on_sight(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    community: &CommunityId,
    invite: &str,
    directory: &Path,
) {
    let crowded = Person::new(io, origin, support::register(io, origin));
    // Each makes as many groups as the deployment lets one person make at once.
    const EACH: usize = 10;
    let wanted = DM_PAGE as usize + 1;
    let makers: Vec<Person> = (0..wanted.div_ceil(EACH))
        .map(|_| Person::new(io, origin, support::register(io, origin)))
        .collect();
    for joining in std::iter::once(&crowded).chain(&makers) {
        block_on(joining.client.call(operations::join_community(
            community,
            &request(json!({ "inviteCode": invite })),
        )))
        .expect("joining");
    }
    for made in 0..wanted {
        let (maker, other) = (
            &makers[made / EACH],
            &makers[(made / EACH + 1) % makers.len()],
        );
        block_on(maker.client.call(operations::open_dm(&request(json!({
            "recipients": [crowded.id, other.id],
        })))))
        .expect("starting a group");
    }
    let window = sign_in(cx, io, origin, &crowded.name);
    settle(cx, window, |window| shows_box(window, "general"));
    open_dms(cx, window);
    let rows = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .filter(|row| within(row, "dm-rows"))
            .count()
    };
    let older = tr::dms::older();
    // The first page, and any DM read beside it, until the list's end is in view.
    settle(cx, window, |window| {
        rows(window) >= DM_PAGE as usize && !window.find_all_by_label(&older).is_empty()
    });
    save(cx, window, directory, "dms-first-page");
    support::drive::reveal_in(cx, window, &older, |window| window.try_find("dms"));
    settle(cx, window, |window| {
        rows(window) == wanted && window.find_all_by_label(&older).is_empty()
    });
    save(cx, window, directory, "dms-every-page");
}

/// Blocking the other person from their DM's menu, the DM's box then saying so, and unblocking
/// them from there.
fn blocking(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    directory: &Path,
) {
    let blocks = || {
        block_on(
            me.client
                .call(operations::list_blocks(&ListBlocksQuery::default())),
        )
        .expect("reading the blocks")
        .data
        .into_iter()
        .map(|block| block.user)
        .collect::<Vec<_>>()
    };
    open_dms(cx, window);
    let dm_box = BoxOf::Dm(&pal.name);
    cx.update_window(window, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| {
                row.label()
                    .is_some_and(|label| label.starts_with(&pal.name))
            })
            .expect("the DM's row");
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, |window| shows_box(window, dm_box));
    click_label(cx, window, &tr::mute::options(&pal.name));
    settle(cx, window, |window| shows(window, &tr::blocking::block()));
    save(cx, window, directory, "dm-menu");
    click_label(cx, window, &tr::blocking::block());
    settle(cx, window, |window| {
        shows(window, &tr::blocking::block_title(&pal.name))
    });
    no_close_only_buttons(cx, window);
    save(cx, window, directory, "blocking");
    click_label(cx, window, &tr::blocking::block());
    until_held(cx, window, "the block", blocks, |held| {
        held.contains(&pal.id)
    });
    // The question closes once the deployment answers, which can be after its event shows the
    // block; until then it stands over Unblock.
    settle(cx, window, |window| {
        shows(window, &tr::blocking::unblock())
            && !shows_box(window, dm_box)
            && !shows(window, &tr::blocking::block_title(&pal.name))
    });
    save(cx, window, directory, "blocked");

    click_label(cx, window, &tr::blocking::unblock());
    until_held(cx, window, "the block lifted", blocks, |held| {
        !held.contains(&pal.id)
    });
    settle(cx, window, |window| shows_box(window, dm_box));
    save(cx, window, directory, "unblocked");
}
