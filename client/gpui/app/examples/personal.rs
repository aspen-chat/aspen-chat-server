//! Drives the personal pages headlessly against a running deployment: the activity feed's tabs,
//! marking read from it, its filters, saved messages and their mark, a channel's pins, a
//! thread's starter heading its replies, message search, a person's menu, a dialog asking
//! before it loses what was typed, and the settings search, checking what the deployment holds
//! after each change and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example personal -- http://127.0.0.1:19740 <directory>`.
//! Registers two accounts who share a community, so the deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::ActivityView;
use aspen_client_api::operations;
use aspen_client_api::operations::{
    CreateMessageAnswer, ReadActivityQuery, ReadSavedMessagesQuery, ReplyInThreadAnswer,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_wire::{MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{
    BoxOf, Screen, click, click_at, is_message_box, linger, no_close_only_buttons, press, save,
    show_section, shows_box, sign_in, type_into,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and names every labelled element, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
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
            panic!("the screen never showed {what}; its labels are {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs the app, real time passing, until the deployment holds what `holds` looks for.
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

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Whether `element` lies inside the element whose id is the name `id`.
fn within(element: &ElementSnapshot, id: &str) -> bool {
    element
        .path()
        .iter()
        .any(|on| matches!(on, ElementId::Name(name) if name.as_ref() == id))
}

fn found(
    window: &Window,
    label: &str,
    keep: impl Fn(&ElementSnapshot) -> bool,
) -> Vec<ElementSnapshot> {
    window
        .elements()
        .into_iter()
        .filter(|element| element.label().is_some_and(|said| ends_as(said, label)))
        .filter(|element| keep(element))
        .collect()
}

/// Whether `said` is `label`, or ends with it after what tells it from others of its label.
fn ends_as(said: &str, label: &str) -> bool {
    said.strip_suffix(label)
        .is_some_and(|before| before.is_empty() || before.ends_with(' '))
}

/// Clicks the one element labelled `label` that `keep` keeps, where others share the label.
fn click_where(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    keep: impl Fn(&ElementSnapshot) -> bool,
) {
    cx.update_window(window, |_, window, cx| {
        let mut found = found(window, label, keep);
        assert_eq!(found.len(), 1, "{} elements labelled {label}", found.len());
        click(window, &found.pop().unwrap(), cx);
    })
    .unwrap();
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether `message` carries the reader's saved mark inside the element whose id is `scope`.
fn marked_within(window: &Window, message: MessageId, scope: &str) -> bool {
    let mark = ElementId::Name(format!("saved-{}", message.0).into());
    window
        .elements()
        .iter()
        .any(|element| element.path().last() == Some(&mark) && within(element, scope))
}

/// What a tab's count of entries must be.
type Entries = fn(usize) -> bool;

/// How many entries of the page offer to go to what they show.
fn goes(window: &Window) -> usize {
    let jump = tr::pins::jump();
    window
        .elements()
        .iter()
        .filter(|element| element.label().is_some_and(|said| ends_as(said, &jump)))
        .count()
}

/// How many messages `client` has saved, as the deployment holds them.
fn saves(client: &Client) -> usize {
    block_on(client.call(operations::read_saved_messages(
        &ReadSavedMessagesQuery::default(),
    )))
    .expect("reading the saved messages")
    .data
    .len()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let (me, pal) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let seeded = support::seed_community(&io, &origin, &me, &pal);
    let mine = support::signed_in(&io, &origin, &me);
    let theirs = support::signed_in(&io, &origin, &pal);
    let my_id: UserId = mine.session().expect("signed in").user_id;
    // The reader's own message with a custom emoji, which its search result names, posted before
    // the read position is set, since posting moves it.
    let emoji = support::custom_emoji(
        &mine,
        &io,
        seeded.community,
        "aspen",
        support::picture(32, 32, image::ImageFormat::Png, [40, 160, 90]),
    );
    let with_emoji = format!("The release is out <:{}>", emoji.0);
    match block_on(mine.call(operations::create_message(
        &seeded.channel,
        &request(json!({ "content": with_emoji })),
    )))
    .expect("posting the message with an emoji")
    {
        CreateMessageAnswer::Status201(_) => {}
        CreateMessageAnswer::Status202(_) => panic!("the message with an emoji was held"),
    }
    // The reader has read the seeded conversation; what follows is news to them.
    block_on(mine.call(operations::put_read_state(
        &seeded.channel,
        &request(json!({ "lastRead": seeded.newest })),
    )))
    .expect("reading general");
    // A thread the reader starts, which they follow, and their friend answers.
    let reply = |client: &Client, content: &str| match block_on(client.call(
        operations::reply_in_thread(&seeded.newest, &request(json!({ "content": content }))),
    ))
    .expect("replying in the thread")
    {
        ReplyInThreadAnswer::Status201(message) => message,
        ReplyInThreadAnswer::Status202(_) => panic!("the reply was held"),
    };
    let started = reply(&mine, "Starting a thread about the release");
    let thread = started.channel_id;
    reply(&theirs, "A reply in the thread, from the other side");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me);
    settle(&mut cx, window, "general", |window| {
        shows_box(window, "general")
    });
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    click_where(&mut cx, window, &tr::activity::open(), |element| {
        within(element, "rail")
    });
    settle(&mut cx, window, "the feed", |window| {
        shows(window, &tr::activity::tab_mentions())
    });
    // Once the feed is shown rather than the channel, which would read it on sight.
    let mention: MessageId = support::post(
        &io,
        &origin,
        &pal,
        &seeded.channel,
        &format!("Hey <@{}>, the release notes need your eyes", my_id.0),
    );
    for saved in [seeded.newest, mention] {
        block_on(mine.call(operations::save_message(&saved))).expect("saving");
    }
    for pinned in [seeded.newest, mention] {
        block_on(mine.call(operations::pin_message(&pinned))).expect("pinning");
    }

    activity(&mut cx, window, &mine, &seeded, mention, thread, &directory);
    saved(&mut cx, window, &mine, [seeded.newest, mention], &directory);
    pins(&mut cx, window, &mine, &seeded, mention, &directory);
    saved_marks_at_the_end(&mut cx, window, &io, &mine, &seeded, &directory);
    thread_head(&mut cx, window, &seeded, &directory);
    let their_id = theirs.session().expect("signed in").user_id;
    search(&mut cx, window, &mine, their_id, mention, &directory);
    person_menu(&mut cx, window, &pal, &directory);
    unsaved(&mut cx, window, &directory);
    settings_search(&mut cx, window, &directory);
    community_settings_search(&mut cx, window, &directory);
    one_pane_filters(&mut cx, window, &seeded, &directory);
}

/// On one pane, where the rail runs above the feed, the activity page opens with its filters
/// folded away, as `ActivityFilters.tsx` opens them; beside the feed they open unfolded, as
/// `activity` found them.
fn one_pane_filters(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    seeded: &support::Seeded,
    directory: &Path,
) {
    // Away from the personal pages, so the activity page opens afresh.
    support::drive::open_app_link(
        cx,
        window,
        &format!(
            "aspen://app/communities/{}/channels/{}",
            seeded.community.0, seeded.channel.0
        ),
    );
    settle(cx, window, "general", |window| shows_box(window, "general"));
    cx.simulate_window_resize(window, size(px(600.), px(720.)));
    settle(cx, window, "the pane alone", |window| {
        shows(window, &tr::back_to_channels())
    });
    // Back to the channels, where the rail shows on one pane.
    click_where(cx, window, &tr::back_to_channels(), |_| true);
    settle(cx, window, "the rail", |window| {
        !found(window, &tr::activity::open(), |element| {
            within(element, "rail")
        })
        .is_empty()
    });
    click_where(cx, window, &tr::activity::open(), |element| {
        within(element, "rail")
    });
    let toggle = |window: &Window| {
        window
            .try_find("activity-filters-toggle")
            .and_then(|toggle| toggle.expanded())
    };
    settle(cx, window, "the filters' toggle", |window| {
        toggle(window).is_some()
    });
    save(cx, window, directory, "activity-one-pane");
    cx.update_window(window, |_, window, _| {
        assert_eq!(toggle(window), Some(false), "the filters open on one pane");
    })
    .unwrap();
    cx.simulate_window_resize(window, support::drive::WINDOW);
}

/// The activity feed: each tab, Mark all read, and the filters.
fn activity(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mine: &Client,
    seeded: &support::Seeded,
    mention: MessageId,
    thread: aspen_wire::ChannelId,
    directory: &Path,
) {
    // The channel's entry, with its count, and the thread's.
    settle(cx, window, "the Unread tab's entries", |window| {
        shows(window, &tr::activity::mark_all_read())
            && shows(window, &tr::activity::unread_count(1))
            && goes(window) == 2
    });
    save(cx, window, directory, "activity-unread");

    // Mentions holds the mention; Threads the thread's entry; All a page of what the other
    // said, the thread's replies folded into one entry; DMs nothing.
    let tabs: [(String, &str, Entries); 4] = [
        (tr::activity::tab_mentions(), "activity-mentions", |goes| {
            goes == 1
        }),
        (tr::activity::tab_threads(), "activity-threads", |goes| {
            goes == 1
        }),
        (tr::activity::tab_dms(), "activity-dms", |goes| goes == 0),
        (tr::activity::tab_all(), "activity-all", |goes| goes > 2),
    ];
    for (tab, file, entries) in tabs {
        click_where(cx, window, &tab, |_| true);
        settle(cx, window, &tab, |window| {
            !shows(window, &tr::activity::mark_all_read())
                && entries(goes(window))
                && (goes(window) > 0 || shows(window, &tr::activity::none_dms()))
        });
        save(cx, window, directory, file);
        // The mention, which the reader saved, carries its mark in the feed as in its channel.
        if tab == tr::activity::tab_mentions() {
            settle(cx, window, "the mention's saved mark", |window| {
                marked_within(window, mention, "activity-list")
            });
        }
    }

    // On All, the filters leave the community out: nothing of it shows, and the DMs have
    // nothing.
    let community_name = block_on(mine.call(operations::get_channel(&seeded.channel)))
        .ok()
        .and_then(|channel| channel.community)
        .and_then(|community| {
            block_on(mine.call(operations::get_community(&community, &Default::default()))).ok()
        })
        .map(|community| community.data.name)
        .expect("the community's name");
    click_where(cx, window, &community_name, |element| {
        within(element, "activity-filters")
    });
    settle(cx, window, "the feed with the community hidden", |window| {
        shows(window, &tr::activity::none())
    });
    save(cx, window, directory, "activity-filtered");
    click_where(cx, window, &community_name, |element| {
        within(element, "activity-filters")
    });
    settle(cx, window, "the feed with the community shown", |window| {
        goes(window) > 2
    });

    // Mark all read, from the Unread tab, moves the channel's and the thread's positions.
    click_where(cx, window, &tr::activity::tab_unread(), |_| true);
    settle(cx, window, "Mark all read", |window| {
        shows(window, &tr::activity::mark_all_read())
    });
    click_where(cx, window, &tr::activity::mark_all_read(), |_| true);
    until_held(
        cx,
        window,
        "general read to the mention",
        || {
            block_on(mine.call(operations::get_read_state(&seeded.channel)))
                .expect("reading general's position")
                .last_read
        },
        |read| *read >= mention,
    );
    until_held(
        cx,
        window,
        "the thread read",
        || {
            block_on(mine.call(operations::read_activity(&ReadActivityQuery {
                filter_view: Some(ActivityView::Threads),
                filter_unread: Some(true),
                ..Default::default()
            })))
            .expect("reading the unread replies")
            .data
            .iter()
            .any(|reply| reply.channel_id == thread)
        },
        |unread| !unread,
    );
    settle(cx, window, "nothing unread", |window| {
        shows(window, &tr::activity::none_unread())
    });
    save(cx, window, directory, "activity-read");
}

/// Saved messages: both saves listed, each with its saved mark, and one removed.
fn saved(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mine: &Client,
    marked: [MessageId; 2],
    directory: &Path,
) {
    click_where(cx, window, &tr::saved::open(), |element| {
        within(element, "personal-rail")
    });
    // Each carries its saved mark, as it does in its channel.
    settle(cx, window, "two saved messages, each marked", |window| {
        window.find_all_by_label(&tr::saved::remove()).len() == 2
            && marked
                .iter()
                .all(|message| marked_within(window, *message, "saved-list"))
    });
    save(cx, window, directory, "saved");
    cx.update_window(window, |_, window, cx| {
        let first = window.find_all_by_label(&tr::saved::remove()).remove(0);
        click(window, &first, cx);
    })
    .unwrap();
    until_held(cx, window, "one save", || saves(mine), |count| *count == 1);
    settle(cx, window, "one saved message", |window| {
        window.find_all_by_label(&tr::saved::remove()).len() == 1
    });
    save(cx, window, directory, "saved-removed");
}

/// How many messages of `channel` are pinned, as the deployment holds them.
fn pinned(client: &Client, channel: &aspen_wire::ChannelId) -> usize {
    block_on(client.call(operations::list_channel_pins(channel)))
        .expect("reading the pins")
        .data
        .len()
}

/// The remaining save leads to its channel, where it carries the saved mark; the channel's pins
/// list both pins, the saved one marked, one is unpinned from the list, and going to the other
/// closes it.
fn pins(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mine: &Client,
    seeded: &support::Seeded,
    mention: MessageId,
    directory: &Path,
) {
    let kept = block_on(mine.call(operations::read_saved_messages(
        &ReadSavedMessagesQuery::default(),
    )))
    .expect("reading the saved messages")
    .data;
    let [kept] = kept.as_slice() else {
        panic!("one save is left, not {}", kept.len());
    };
    let mark = format!("saved-{}", kept.id.0);
    click_where(cx, window, &tr::pins::jump(), |_| true);
    settle(cx, window, "general with its saved mark", |window| {
        shows_box(window, "general") && bounds_of(window, &mark).is_some()
    });
    save(cx, window, directory, "saved-mark");

    click_where(cx, window, &tr::pins::show(), |_| true);
    let in_list = |element: &ElementSnapshot| within(element, "pins-list");
    // The pin still saved carries the saved mark there; the other, no longer saved, does not.
    let unsaved = [seeded.newest, mention]
        .into_iter()
        .find(|pinned| *pinned != kept.id)
        .expect("a pin no longer saved");
    settle(cx, window, "two pins, the saved one marked", |window| {
        found(window, &tr::pins::unpin(), in_list).len() == 2
            && found(window, &tr::pins::jump(), in_list).len() == 2
            && marked_within(window, kept.id, "pins-list")
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            !marked_within(window, unsaved, "pins-list"),
            "the pin no longer saved is marked saved"
        );
    })
    .unwrap();
    save(cx, window, directory, "pins");
    cx.update_window(window, |_, window, cx| {
        let first = found(window, &tr::pins::unpin(), in_list).remove(0);
        click(window, &first, cx);
    })
    .unwrap();
    until_held(
        cx,
        window,
        "one pin",
        || pinned(mine, &seeded.channel),
        |count| *count == 1,
    );
    settle(cx, window, "one pin", |window| {
        found(window, &tr::pins::unpin(), in_list).len() == 1
    });
    save(cx, window, directory, "pins-unpinned");
    click_where(cx, window, &tr::pins::jump(), in_list);
    settle(cx, window, "the pins closed", |window| {
        found(window, &tr::pins::jump(), in_list).is_empty()
    });
}

/// Bounds of the element whose own id is the name `id`, while one is drawn.
fn bounds_of(window: &Window, id: &str) -> Option<Bounds<Pixels>> {
    let id = ElementId::Name(id.to_owned().into());
    window
        .elements()
        .into_iter()
        .find(|element| element.path().last() == Some(&id))
        .map(|element| element.bounds())
}

/// The saved mark follows the end of what each message ends with (`MessageBody`'s tail), not its
/// header or the room beside a grouped message: after the last word of a message that ends with
/// text, headed or grouped, and beside the top of a picture a message ends with.
fn saved_marks_at_the_end(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    mine: &Client,
    seeded: &support::Seeded,
    directory: &Path,
) {
    let post = |content: serde_json::Value| match block_on(mine.call(operations::create_message(
        &seeded.channel,
        &request(content),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    };
    let headed = post(json!({ "content": "Marked where my words end" }));
    let grouped = post(json!({ "content": "And again, grouped under it" }));
    let picture = support::upload(
        mine,
        io,
        support::picture(96, 64, image::ImageFormat::Png, [200, 120, 40]),
        "marked.png",
        "image/png",
        json!({ "width": 96, "height": 64 }),
    );
    let pictured = post(json!({ "content": "With a picture last", "attachments": [picture] }));
    for message in [headed, grouped, pictured] {
        block_on(mine.call(operations::save_message(&message))).expect("saving");
    }
    let marks = [headed, grouped, pictured].map(|message| format!("saved-{}", message.0));
    // The pin left the view on an older message; the wheel takes it down to the new ones.
    let all_drawn =
        |window: &mut Window| marks.iter().all(|mark| bounds_of(window, mark).is_some());
    let started = Instant::now();
    while !cx
        .update_window(window, |_, window, _| all_drawn(window))
        .unwrap()
    {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the marks never showed"
        );
        cx.update_window(window, |_, window, cx| {
            window.scroll(
                SharedString::from("messages"),
                ScrollDelta::Pixels(point(px(0.), px(-400.))),
                cx,
            )
        })
        .unwrap();
        linger(cx, window, Duration::from_millis(100));
    }
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "saved-marks-at-the-end");
    cx.update_window(window, |_, window, _| {
        let rem = window.rem_size();
        let column = rem * 4.;
        for message in [headed, grouped] {
            let row = bounds_of(window, &format!("message-{message}")).expect("the row");
            let mark = bounds_of(window, &format!("saved-{}", message.0)).expect("the mark");
            assert!(
                mark.left() > row.left() + column + rem * 4.
                    && mark.center().y > row.top()
                    && mark.center().y < row.bottom(),
                "{message}'s mark {mark:?} is not after its words in {row:?}"
            );
        }
        // Under the header's line, on the line of the words.
        let row = bounds_of(window, &format!("message-{headed}")).expect("the row");
        let mark = bounds_of(window, &format!("saved-{}", headed.0)).expect("the mark");
        assert!(
            mark.center().y > row.center().y,
            "the headed message's mark {mark:?} is on its header's line in {row:?}"
        );
        let row = bounds_of(window, &format!("message-{pictured}")).expect("the row");
        let mark = bounds_of(window, &format!("saved-{}", pictured.0)).expect("the mark");
        assert!(
            mark.left() > row.left() + column + px(96.) && mark.center().y > row.top() + rem * 1.5,
            "the pictured message's mark {mark:?} is not beside its picture in {row:?}"
        );
    })
    .unwrap();
}

/// The thread's panel heads its replies with its starter, in the same scrolling list.
fn thread_head(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    seeded: &support::Seeded,
    directory: &Path,
) {
    let starter = format!("author-name-{}", seeded.newest.0);
    cx.update_window(window, |_, window, cx| {
        let summary = window
            .elements()
            .into_iter()
            .find(|element| {
                element
                    .label()
                    .is_some_and(|label| label.starts_with(&tr::threads::replies(2)))
            })
            .expect("the thread's summary");
        // On its count: the message beneath, if the pointer was over it, has its actions over the
        // rest of the line.
        let bounds = summary.bounds();
        click_at(
            window,
            point(bounds.left() + px(24.), bounds.center().y),
            cx,
        );
    })
    .unwrap();
    settle(
        cx,
        window,
        "the starter heading the thread's replies",
        |window| {
            window.elements().iter().any(|element| {
                within(element, &starter)
                    && within(element, "thread-panel")
                    && within(element, "messages")
            })
        },
    );
    save(cx, window, directory, "thread-head");
}

/// Whether `element` is a message the search found.
fn is_result(element: &ElementSnapshot) -> bool {
    matches!(element.path().last(), Some(ElementId::Name(name)) if name.starts_with("result-") && !name.starts_with("result-item-"))
}

/// How many results the search shows.
fn results(window: &Window) -> usize {
    window
        .elements()
        .iter()
        .filter(|element| is_result(element))
        .count()
}

/// Search, from general's header: by words, its results naming custom emoji, and by whom they
/// tag, one by someone blocked while it is shown saying none of its words, going to what it found.
fn search(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mine: &Client,
    their_id: UserId,
    mention: MessageId,
    directory: &Path,
) {
    click_where(cx, window, &tr::search::open(), |_| true);
    settle(cx, window, "the search", |window| {
        shows(window, &tr::search::text())
    });
    type_into(cx, window, &tr::search::text(), "release");
    press(cx, window, "enter");
    settle(cx, window, "what mentions the release", |window| {
        results(window) >= 3
    });
    save(cx, window, directory, "search");
    // A result reads its custom emoji by name, as every line of a message shown elsewhere does.
    cx.update_window(window, |_, window, _| {
        let texts: Vec<String> = gpui_kit::base::test_support::texts(window)
            .iter()
            .map(|text| text.text().to_owned())
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text == "The release is out :aspen:"),
            "no result names the emoji: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.contains("<:")),
            "a result shows an emoji's reference: {texts:?}"
        );
    })
    .unwrap();
    // Words and Tagging me together: only the mention.
    click_where(cx, window, &tr::search::tagging_me(), |_| true);
    click_where(cx, window, &tr::search::submit(), |_| true);
    settle(cx, window, "the one mention", |window| results(window) == 1);
    save(cx, window, directory, "search-tagging-me");
    let telling = |window: &Window| {
        let drawn = gpui_kit::base::test_support::texts(window)
            .iter()
            .filter(|text| text.text().contains("need your eyes"))
            .count();
        let named = window.elements().iter().any(|element| {
            is_result(element)
                && element
                    .label()
                    .is_some_and(|label| label.contains("need your eyes"))
        });
        (drawn > 0, named)
    };
    cx.update_window(window, |_, window, _| {
        assert_eq!(telling(window), (true, true), "the result says its words")
    })
    .unwrap();
    block_on(mine.call(operations::block_user(&their_id))).expect("blocking");
    settle(cx, window, "the result saying it is blocked", |window| {
        telling(window) == (false, false)
            && window.elements().iter().any(|element| {
                is_result(element)
                    && element
                        .label()
                        .is_some_and(|label| label.contains(&tr::blocking::blocked_messages(1)))
            })
    });
    save(cx, window, directory, "search-blocked");
    block_on(mine.call(operations::unblock_user(&their_id))).expect("unblocking");
    settle(cx, window, "the result saying its words again", |window| {
        telling(window) == (true, true)
    });
    cx.update_window(window, |_, window, cx| {
        let result = window
            .elements()
            .into_iter()
            .find(is_result)
            .expect("the result");
        click(window, &result, cx);
    })
    .unwrap();
    let flashed = format!("message-message-id-{}", mention.0);
    settle(cx, window, "the search closed on the mention", |window| {
        results(window) == 0
            && window
                .elements()
                .iter()
                .any(|element| within(element, &flashed))
    });
    save(cx, window, directory, "search-went");
}

/// Right-clicks `pal`'s name on their newest message shown, and waits for their menu.
fn open_person_menu(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pal: &str) {
    let name = tr::profile::show(pal);
    settle(cx, window, "their name in the messages", |window| {
        !found(window, &name, |element| within(element, "messages")).is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        let at = found(window, &name, |element| within(element, "messages"))
            .last()
            .expect("their name")
            .bounds()
            .center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    settle(cx, window, "their menu", |window| {
        shows(window, &tr::user_menu::copy_username())
    });
}

/// A person's menu, opened on their name in a message: what it offers someone else, Copy
/// username, and Mention, which writes their tag in the channel's box.
fn person_menu(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pal: &str, directory: &Path) {
    open_person_menu(cx, window, pal);
    for offered in [
        tr::user_menu::profile(),
        tr::profile::message(),
        tr::user_menu::mention(),
        tr::blocking::block(),
        tr::reports::report_profile(),
    ] {
        cx.update_window(window, |_, window, _| {
            let shown = window
                .find_all_by_label(&offered)
                .iter()
                .any(|found| !is_message_box(found));
            assert!(shown, "their menu offers no {offered}");
        })
        .unwrap();
    }
    save(cx, window, directory, "person-menu");
    click_where(cx, window, &tr::user_menu::copy_username(), |_| true);
    let copied = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert!(copied.contains(pal), "Copy username copied {copied:?}");

    open_person_menu(cx, window, pal);
    click_where(cx, window, &tr::user_menu::mention(), |_| true);
    let written = Screen {
        of: BoxOf::Channel("general"),
    }
    .value(cx, window);
    assert!(
        written.ends_with(&format!("@{pal} ")),
        "Mention wrote {written:?}"
    );
    save(cx, window, directory, "person-mention");
}

/// A dialog that saves asks before closing on what was typed and not saved: Escape asks, with
/// no button that only closes the question; closing the question by Escape keeps the dialog and
/// what was typed, and Discard closes both. Nothing typed closes at once.
fn unsaved(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    let open_editor = |cx: &mut HeadlessAppContext| {
        click_where(cx, window, &tr::profile::edit(), |_| true);
        settle(cx, window, "the profile editor", |window| {
            shows(window, &tr::profile::display_name())
        });
    };
    let closed = |window: &mut Window| !shows(window, &tr::profile::display_name());
    open_editor(cx);
    press(cx, window, "escape");
    settle(cx, window, "the untouched editor closed", closed);

    open_editor(cx);
    type_into(cx, window, &tr::profile::display_name(), "Not saved");
    press(cx, window, "escape");
    settle(cx, window, "the question", |window| {
        shows(window, &tr::unsaved::discard())
    });
    save(cx, window, directory, "unsaved-asks");
    no_close_only_buttons(cx, window);
    press(cx, window, "escape");
    settle(cx, window, "the editor kept", |window| {
        !shows(window, &tr::unsaved::discard())
    });
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        let typed = window
            .find_by_label(&tr::profile::display_name())
            .value()
            .unwrap_or_default()
            .to_owned();
        assert!(typed.ends_with("Not saved"), "the editor holds {typed:?}");
    })
    .unwrap();
    press(cx, window, "escape");
    settle(cx, window, "the question again", |window| {
        shows(window, &tr::unsaved::discard())
    });
    click_where(cx, window, &tr::unsaved::discard(), |_| true);
    settle(cx, window, "the editor discarded", |window| {
        closed(window) && !shows(window, &tr::unsaved::discard())
    });
    save(cx, window, directory, "unsaved-discarded");
}

/// Whether the element labelled `label` lies within what the scroller with the id `scroller`
/// shows.
fn scrolled_into_view(window: &mut Window, scroller: &str, label: &str) -> bool {
    let shown = named(window, scroller).map(|element| element.bounds());
    let at = window
        .try_find_by_label(label)
        .map(|element| element.bounds());
    shown
        .zip(at)
        .is_some_and(|(shown, at)| shown.contains(&at.center()))
}

/// The element whose id is the name `id`, if it is drawn.
fn named(window: &mut Window, id: &str) -> Option<ElementSnapshot> {
    window.elements().into_iter().find(
        |element| matches!(element.path().last(), Some(ElementId::Name(name)) if name.as_ref() == id),
    )
}

/// The settings search on one pane: a query nothing matches says so, and picking what one finds
/// shows its section and scrolls the setting, below the fold, into view.
fn settings_search(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    click_where(cx, window, &tr::settings::title(), |_| true);
    settle(cx, window, "settings", |window| {
        shows(window, &tr::sign_out())
    });
    // One pane, in a window short enough that the setting looked for lies below its section's
    // fold.
    cx.simulate_window_resize(window, size(px(600.), px(560.)));
    show_section(cx, window, Section::Appearance);
    let sought = tr::settings::name_colors();
    let below = cx
        .update_window(window, |_, window, _| {
            !scrolled_into_view(window, "settings", &sought)
        })
        .unwrap();
    assert!(
        below,
        "the setting looked for is in view before the search scrolls to it"
    );
    // Back to the list, which the search stands over.
    cx.update_window(window, |_, window, cx| {
        let back = window.find("settings-back");
        click(window, &back, cx);
    })
    .unwrap();

    type_into(cx, window, &tr::setting_search::label(), "zzqx");
    settle(cx, window, "that nothing matched", |window| {
        shows(window, &tr::setting_search::none())
    });
    save(cx, window, directory, "settings-search-none");
    for _ in 0.."zzqx".len() {
        press(cx, window, "backspace");
    }
    let going = "setting-go-user.appearance.nameColors";
    type_into(cx, window, &tr::setting_search::label(), &sought);
    settle(cx, window, "the setting found", |window| {
        named(window, going).is_some()
    });
    save(cx, window, directory, "settings-search-found");
    // With motion, the outline holds for a second and then fades, as the TypeScript client's does.
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
    cx.update_window(window, |_, window, cx| {
        let row = named(window, going).expect("the setting found");
        click(window, &row, cx);
    })
    .unwrap();
    // The scroll glides there on the executor's clock, which stands still here unless moved, so
    // it is moved with real time, though never by so much at once that a slow frame would carry
    // the outline past its second unseen.
    const LONGEST_STEP: Duration = Duration::from_millis(50);
    let picked = Instant::now();
    let mut moved = picked;
    // When the outline was first drawn, which is when its second begins, on the executor's clock.
    let mut outlined = None;
    loop {
        let now = Instant::now();
        cx.advance_clock((now - moved).min(LONGEST_STEP));
        moved = now;
        cx.run_until_parked();
        let (drawn, there) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let drawn = window.try_find("setting-outline").is_some();
                (
                    drawn,
                    scrolled_into_view(window, "settings", &sought) && drawn,
                )
            })
            .unwrap();
        if drawn && outlined.is_none() {
            outlined = Some(cx.background_executor().now());
        }
        if there {
            break;
        }
        assert!(
            picked.elapsed() < Duration::from_secs(20),
            "the setting was never scrolled into view and outlined"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    save(cx, window, directory, "settings-search-revealed");
    // The outline goes on the executor's clock, which stands still here unless moved, so it is
    // moved with real time, by which the fade is drawn; not with the time the screens took to
    // save, which would carry it past the fade in one step.
    let outlined = outlined.expect("the outline drawn");
    let shown = |cx: &HeadlessAppContext| cx.background_executor().now() - outlined;
    let mut fading = false;
    moved = Instant::now();
    loop {
        let now = Instant::now();
        cx.advance_clock((now - moved).min(LONGEST_STEP));
        moved = now;
        cx.run_until_parked();
        let gone = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("setting-outline").is_none()
            })
            .unwrap();
        if gone {
            break;
        }
        if !fading && shown(cx) >= Duration::from_millis(1100) {
            save(cx, window, directory, "settings-search-fading");
            fading = true;
            moved = Instant::now();
        }
        assert!(
            shown(cx) < Duration::from_secs(10),
            "the outline never went"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        shown(cx) >= Duration::from_secs(1),
        "the outline went before its second was up"
    );
    assert!(fading, "the outline went before it faded");
    cx.update(|cx| aspen_gpui::motion::hold_still(true, cx));
    press(cx, window, "escape");
    settle(cx, window, "settings closed", |window| {
        !shows(window, &tr::sign_out())
    });
    cx.simulate_window_resize(window, support::drive::WINDOW);
}

/// Community settings' search, as the community's owner: what an owner cannot do (leave) is
/// listed and cannot be picked, and picking Delete scrolls its confirmation into the panel's view.
fn community_settings_search(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    click_where(cx, window, &tr::community_settings::open(), |element| {
        element.role() == Some(Role::Button)
    });
    settle(cx, window, "community settings", |window| {
        shows(window, &tr::setting_search::label())
    });
    type_into(cx, window, &tr::setting_search::label(), "leave");
    let leaving = "setting-go-community.leave";
    settle(cx, window, "leaving found", |window| {
        named(window, leaving).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let row = named(window, leaving).expect("leaving found");
        assert_eq!(row.disabled(), Some(true), "the owner may pick leaving");
    })
    .unwrap();
    save(cx, window, directory, "community-search-unavailable");
    for _ in "leave".chars() {
        press(cx, window, "backspace");
    }
    let confirm = tr::community_settings::delete_confirm_label();
    let below = cx
        .update_window(window, |_, window, _| {
            !scrolled_into_view(window, "community-settings-panel", &confirm)
        })
        .unwrap();
    assert!(below, "deleting is in view before the search scrolls to it");
    type_into(cx, window, &tr::setting_search::label(), "delete");
    let deleting = "setting-go-community.delete";
    settle(cx, window, "deleting found", |window| {
        named(window, deleting).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let row = named(window, deleting).expect("deleting found");
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "deleting scrolled into view", |window| {
        scrolled_into_view(window, "community-settings-panel", &confirm)
    });
    save(cx, window, directory, "community-search-revealed");
    press(cx, window, "escape");
    settle(cx, window, "community settings closed", |window| {
        !shows(window, &tr::setting_search::label())
    });
}
