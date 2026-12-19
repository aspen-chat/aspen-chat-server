//! Drives the context menus headlessly against a running deployment, as a community's owner,
//! checking what each leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example menus -- http://127.0.0.1:20500 <directory>`.
//! A tag in a message opens its person's menu and card; a press beside either only closes it, and a
//! right click beside the card opens the next menu; a link offers Open link and Copy link
//! address; selected text, Shift, and the message box keep the menu that is theirs; a menu near
//! the window's end turns to the side with room; the Roles submenu stays open for several
//! changes; the channel menu offers Channel mana in its order; and a DM's menu is joined to its
//! person's. Registers two accounts, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, CommunityId, RoleId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{click, linger, newest_text, save, sign_in};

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
            panic!("the screen never showed {what}; it shows {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

fn wait_for(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| shows(window, label));
}

/// Waits for the one element labelled `label`, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    wait_for(cx, window, label);
    cx.update_window(window, |_, window, cx| {
        let element = window.find_by_label(label);
        click(window, &element, cx);
    })
    .unwrap();
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// Closes every menu open, and waits until none is drawn.
fn close_menus(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for _ in 0..3 {
        press(cx, window, "escape");
    }
    settle(cx, window, "every menu closed", |window| {
        window.find_all_by_role(Role::Menu).is_empty()
    });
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

    fn post(&self, channel: ChannelId, content: &str) {
        match block_on(self.client.call(operations::create_message(
            &channel,
            &request(json!({ "content": content })),
        )))
        .expect("posting")
        {
            CreateMessageAnswer::Status201(_) => {}
            CreateMessageAnswer::Status202(_) => panic!("the message was held"),
        }
    }

    /// The roles `self` holds in `community`, besides everyone's.
    fn roles_in(&self, community: CommunityId) -> Vec<RoleId> {
        block_on(self.client.call(operations::get_community_member(
            &community,
            &self.id.0.to_string(),
        )))
        .expect("reading the membership")
        .roles
    }
}

/// Waits for a message just posted to be drawn: its text is not in the accessibility tree,
/// which names a message by its author and time.
fn arrives(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    linger(cx, window, Duration::from_millis(1500));
}

/// Presses `button` at `at`, a frame drawn between each step: text takes a press only over what
/// the last frame drew.
fn press_at(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    at: Point<Pixels>,
    button: MouseButton,
) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.render_frame(cx);
        window.pointer_down(at, button, cx);
        window.render_frame(cx);
        window.pointer_up(at, button, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The menus drawn, outermost first.
fn menus(window: &Window) -> Vec<ElementSnapshot> {
    window.find_all_by_role(Role::Menu)
}

/// The items of the menus drawn, top to bottom, by their names.
fn item_names(window: &Window) -> Vec<String> {
    let mut items: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|element| {
            matches!(
                element.role(),
                Some(Role::MenuItem | Role::MenuItemCheckBox | Role::MenuItemRadio)
            )
        })
        .collect();
    items.sort_by(|a, b| {
        a.bounds()
            .origin
            .y
            .partial_cmp(&b.bounds().origin.y)
            .unwrap()
    });
    items
        .iter()
        .filter_map(|item| item.label().map(str::to_owned))
        .collect()
}

/// Whether an open menu offers an item named `name`; the message's hover bar has items of the
/// same names.
fn offers(window: &Window, name: &str) -> bool {
    item_names(window).iter().any(|item| item == name)
}

/// Where the first item whose name starts with `name` stands among `names`.
fn place_of(names: &[String], name: &str) -> usize {
    names
        .iter()
        .position(|item| item.starts_with(name))
        .unwrap_or_else(|| panic!("no item {name} in {names:?}"))
}

/// The one row of a list (the rail or the channel list) whose name is `name`, said as it is or
/// followed by its marks.
fn row(window: &Window, name: &str) -> Option<ElementSnapshot> {
    let marked = format!("{name}, ");
    window.find_all_by_role(Role::Link).into_iter().find(|row| {
        row.label()
            .is_some_and(|label| label == name || label.starts_with(&marked))
    })
}

/// Presses `button` on the row named `name`, once it is there.
fn press_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    name: &str,
    button: MouseButton,
) {
    settle(cx, window, &format!("the row {name}"), |window| {
        row(window, name).is_some()
    });
    let at = cx
        .update_window(window, |_, window, _| {
            row(window, name).unwrap().bounds().center()
        })
        .unwrap();
    press_at(cx, window, at, button);
}

fn clipboard(cx: &mut HeadlessAppContext) -> Option<String> {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn until_copied(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    holds: impl Fn(&str) -> bool,
) {
    let started = Instant::now();
    loop {
        if clipboard(cx).is_some_and(|copied| holds(&copied)) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the clipboard holds {:?}",
            clipboard(cx)
        );
        linger(cx, window, Duration::from_millis(50));
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let me = Person::new(&io, &origin, support::register(&io, &origin));
    let pal = Person::new(&io, &origin, support::register(&io, &origin));
    let seeded = support::seed_community(&io, &origin, &me.name, &pal.name);
    let general = seeded.channel;
    let community = block_on(me.client.call(operations::get_channel(&general)))
        .expect("reading the channel")
        .community
        .expect("a community's channel");
    let random = block_on(
        me.client
            .call(operations::list_community_channels(&community)),
    )
    .expect("listing its channels")
    .data
    .into_iter()
    .find(|channel| channel.name == "random")
    .expect("the seeded community's second channel")
    .id;
    let helpers = block_on(me.client.call(operations::create_role(
        &community,
        &request(json!({ "name": "Helpers", "permissions": [] })),
    )))
    .expect("making a role")
    .id;
    let dm = block_on(pal.client.call(operations::open_dm(&request(
        json!({ "recipients": [me.id] }),
    ))))
    .expect("opening a DM")
    .id;
    pal.post(dm, "Is the release check still on?");

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let general_box = "general";
    settle(&mut cx, window, "general's message box", |window| {
        support::drive::shows_box(window, general_box)
    });

    tags(&mut cx, window, &me, &pal, general, general_box, &directory);
    links(&mut cx, window, &pal, general, general_box, &directory);
    menus_left_to_others(&mut cx, window, &pal, general, general_box, &directory);
    roles_submenu(&mut cx, window, &pal, community, helpers, &directory);
    channel_menu(&mut cx, window, &me, random, &directory);
    dm_menu(&mut cx, window, &pal, &directory);
}

/// A tag in a message opens its person's menu on a right click and their card on a click.
fn tags(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    general: ChannelId,
    general_box: &str,
    directory: &Path,
) {
    // Short enough that the grouped message's time, laid out unseen after it, fits on its line
    // whatever the hour, so its line is the one `newest_text` aims at.
    pal.post(general, &format!("<@{}> can you look?", me.id.0));
    arrives(cx, window);
    let at = cx
        .update_window(window, |_, window, _| {
            newest_text(window, general_box, px(8.))
        })
        .unwrap();
    press_at(cx, window, at, MouseButton::Right);
    wait_for(cx, window, &tr::user_menu::profile());
    save(cx, window, directory, "tag-menu");
    cx.update_window(window, |_, window, _| {
        assert!(
            shows(window, &tr::user_menu::label(&me.name)),
            "the menu is not {}'s",
            me.name
        );
        assert!(
            !offers(window, &tr::replies::reply()),
            "the message's menu opened over the tag: {:?}",
            item_names(window)
        );
    })
    .unwrap();
    // A press beside the menu closes it, and opens nothing of what it lands on.
    press_row(cx, window, "random", MouseButton::Left);
    settle(cx, window, "the menu closed", |window| {
        menus(window).is_empty()
    });
    stays_at(cx, window, general_box);

    press_at(cx, window, at, MouseButton::Left);
    settle(cx, window, "the tagged person's card", |window| {
        window
            .find_all_by_label(&me.name)
            .iter()
            .any(|element| support::drive::within(element, "card-name"))
    });
    save(cx, window, directory, "tag-card");
    // The card hangs from the point, as `ProfilePopover` does.
    cx.update_window(window, |_, window, cx| {
        support::drive::assert_beside(
            window,
            Bounds::new(at, Size::default()),
            support::drive::Beside::Below,
            cx,
        );
    })
    .unwrap();
    // A right click beside the card opens the menu of what it lands on, over the card, and a press
    // beside each closes it alone.
    press_row(cx, window, "random", MouseButton::Right);
    settle(cx, window, "the channel's menu", |window| {
        menus(window).len() == 1
    });
    save(cx, window, directory, "card-and-menu");
    let card = |window: &Window| {
        window
            .elements()
            .iter()
            .any(|element| support::drive::within(element, "card-name"))
    };
    press_row(cx, window, "random", MouseButton::Left);
    settle(cx, window, "the menu closed over the card", |window| {
        menus(window).is_empty() && card(window)
    });
    press_row(cx, window, "random", MouseButton::Left);
    settle(cx, window, "the card closed", |window| !card(window));
    stays_at(cx, window, general_box);
}

/// Checks that the channel whose message box is `channel_box` is still the one shown, after time
/// enough for another to open.
fn stays_at(cx: &mut HeadlessAppContext, window: AnyWindowHandle, channel_box: &str) {
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        assert!(
            support::drive::shows_box(window, channel_box),
            "the press that closed what was open went on to what was beneath"
        );
    })
    .unwrap();
}

/// A link that opens elsewhere offers Open link and Copy link address in the message's menu.
fn links(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    general: ChannelId,
    general_box: &str,
    directory: &Path,
) {
    // Short enough that the grouped message's time, laid out unseen after it, fits on its line
    // whatever the hour, so its line is the one `newest_text` aims at.
    let address = "https://example.com/menus";
    pal.post(general, &format!("{address} has the list"));
    arrives(cx, window);
    let at = cx
        .update_window(window, |_, window, _| {
            newest_text(window, general_box, px(20.))
        })
        .unwrap();
    press_at(cx, window, at, MouseButton::Right);
    wait_for(cx, window, &tr::context_menu::copy_link_address());
    let names = cx
        .update_window(window, |_, window, _| item_names(window))
        .unwrap();
    assert!(
        place_of(&names, &tr::context_menu::open_link())
            < place_of(&names, &tr::context_menu::copy_link_address())
            && place_of(&names, &tr::context_menu::copy_link_address())
                < place_of(&names, &tr::replies::reply()),
        "the link's items are not between the reactions and the message's actions: {names:?}"
    );
    save(cx, window, directory, "link-menu");
    press_label(cx, window, &tr::context_menu::copy_link_address());
    until_copied(cx, window, |copied| copied == address);
    // The toast saying so drops in over the top of the channel's messages, in their middle.
    settle(cx, window, "the copied address's toast", |window| {
        !window.find_all_by_role(Role::Alert).is_empty()
    });
    save(cx, window, directory, "copied-toast");
    cx.update_window(window, |_, window, _| {
        let messages = window.find("messages").bounds();
        let toast = window.find_all_by_role(Role::Alert)[0].bounds();
        assert!(
            messages.contains(&toast.origin)
                && toast.top() - messages.top() <= px(24.)
                && (toast.center().x - messages.center().x).abs() <= px(2.),
            "the toast {toast:?} is not at the top of the messages {messages:?}"
        );
    })
    .unwrap();

    // Elsewhere in the message, no link item is offered.
    let beside = cx
        .update_window(window, |_, window, _| {
            newest_text(window, general_box, px(260.))
        })
        .unwrap();
    press_at(cx, window, beside, MouseButton::Right);
    settle(cx, window, "the message's menu", |window| {
        offers(window, &tr::replies::reply())
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            !offers(window, &tr::context_menu::open_link()),
            "Open link is offered away from the link"
        );
    })
    .unwrap();
    close_menus(cx, window);
}

/// Selected text, Shift, and the message box keep their own menus; a menu near the window's end
/// turns to the side with room.
fn menus_left_to_others(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    general: ChannelId,
    general_box: &str,
    directory: &Path,
) {
    let words = "Select these words to copy them";
    pal.post(general, words);
    arrives(cx, window);
    let (from, to) = cx
        .update_window(window, |_, window, _| {
            (
                newest_text(window, general_box, px(1.)),
                newest_text(window, general_box, px(90.)),
            )
        })
        .unwrap();

    // The message's menu opens upward from a point near the window's end, with room above.
    press_at(cx, window, to, MouseButton::Right);
    settle(cx, window, "the message's menu", |window| {
        offers(window, &tr::replies::reply())
    });
    let menu = cx
        .update_window(window, |_, window, _| menus(window)[0].bounds())
        .unwrap();
    assert!(
        menu.bottom() <= to.y + px(1.) && menu.origin.x >= to.x - px(1.),
        "the menu {menu:?} does not hang above the point {to:?}"
    );
    save(cx, window, directory, "message-menu-turned");
    close_menus(cx, window);

    // Over selected text, the menu is the one that copies it.
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
    linger(cx, window, Duration::from_millis(200));
    let middle = point((from.x + to.x) / 2., from.y);
    press_at(cx, window, middle, MouseButton::Right);
    if cfg!(target_os = "macos") {
        // There the menu that copies is AppKit's own (`NativeMenu`), which a window drawn off
        // screen has no view to show; what is held here is that the message's menu does not
        // open in its place.
        linger(cx, window, Duration::from_millis(400));
        cx.update_window(window, |_, window, _| {
            assert!(
                menus(window).is_empty(),
                "a menu of the app's opened over selected text"
            );
        })
        .unwrap();
    } else {
        let copy = "Copy";
        wait_for(cx, window, copy);
        cx.update_window(window, |_, window, _| {
            assert!(
                !offers(window, &tr::replies::reply()),
                "the message's menu opened over selected text"
            );
        })
        .unwrap();
        save(cx, window, directory, "selection-menu");
        press_label(cx, window, copy);
        until_copied(cx, window, |copied| {
            !copied.is_empty() && words.starts_with(copied)
        });
    }
    // A click elsewhere in the text ends the selection.
    press_at(cx, window, to, MouseButton::Left);

    // With Shift held, no menu of the app's.
    cx.update_window(window, |_, window, cx| {
        window.change_modifiers(
            Modifiers {
                shift: true,
                ..Default::default()
            },
            cx,
        )
    })
    .unwrap();
    press_at(cx, window, to, MouseButton::Right);
    linger(cx, window, Duration::from_millis(400));
    cx.update_window(window, |_, window, cx| {
        assert!(menus(window).is_empty(), "Shift opened a menu");
        window.change_modifiers(Modifiers::default(), cx);
    })
    .unwrap();

    // The message box keeps its own menu, cut, copy, and paste, never the conversation's.
    let field = cx
        .update_window(window, |_, window, _| {
            support::drive::message_box(window, general_box)
                .expect("general's message box")
                .bounds()
                .center()
        })
        .unwrap();
    press_at(cx, window, field, MouseButton::Right);
    if cfg!(target_os = "macos") {
        // AppKit's menu again, as over selected text.
        linger(cx, window, Duration::from_millis(400));
        cx.update_window(window, |_, window, _| {
            assert!(
                menus(window).is_empty(),
                "a menu of the app's opened over the message box"
            );
        })
        .unwrap();
        return;
    }
    wait_for(cx, window, "Paste");
    cx.update_window(window, |_, window, _| {
        assert!(
            !offers(window, &tr::replies::reply()),
            "a message's menu opened over the message box"
        );
    })
    .unwrap();
    save(cx, window, directory, "message-box-menu");
    press(cx, window, "escape");
    linger(cx, window, Duration::from_millis(200));
}

/// The Roles submenu stays open while roles are given and taken, each tick following the
/// deployment.
fn roles_submenu(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    community: CommunityId,
    helpers: RoleId,
    directory: &Path,
) {
    let author = tr::profile::show(&pal.name);
    wait_for(cx, window, &author);
    let at = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_label(&author)
                .into_iter()
                .next_back()
                .expect("a name over the pal's messages")
                .bounds()
                .center()
        })
        .unwrap();
    press_at(cx, window, at, MouseButton::Right);
    press_label(cx, window, &tr::profile::roles());
    wait_for(cx, window, "Helpers");
    save(cx, window, directory, "roles-submenu");
    for holds in [true, false] {
        press_label(cx, window, "Helpers");
        until_held(
            cx,
            window,
            if holds {
                "the role given"
            } else {
                "the role taken"
            },
            || pal.roles_in(community),
            |roles| roles.contains(&helpers) == holds,
        );
        settle(cx, window, "the tick following", |window| {
            window
                .find_all_by_label("Helpers")
                .iter()
                .any(|item| (item.checked() == Some(true)) == holds)
        });
        save(
            cx,
            window,
            directory,
            if holds { "roles-given" } else { "roles-taken" },
        );
    }
    close_menus(cx, window);
}

/// The channel menu offers Channel mana after Who can use this, which sets the channel's own
/// mana.
fn channel_menu(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    random: ChannelId,
    directory: &Path,
) {
    press_row(cx, window, "random", MouseButton::Right);
    wait_for(cx, window, &tr::channel_actions::mana());
    let names = cx
        .update_window(window, |_, window, _| item_names(window))
        .unwrap();
    let order = [
        tr::notifications::menu(),
        tr::reports::copy_link(),
        tr::access::open(),
        tr::channel_actions::mana(),
        tr::channel_actions::rename(),
        tr::channel_actions::delete(),
    ];
    let places: Vec<usize> = order.iter().map(|name| place_of(&names, name)).collect();
    assert!(
        places.is_sorted(),
        "the channel menu's items are out of order: {names:?}"
    );
    assert!(
        names[places[0]].len() > order[0].len(),
        "the Notifications submenu does not name the level in force: {names:?}"
    );
    save(cx, window, directory, "channel-menu");
    press_label(cx, window, &tr::channel_actions::mana());
    wait_for(cx, window, &tr::channel_actions::mana_heading("random"));
    save(cx, window, directory, "channel-mana");
    for (label, value) in [
        (tr::channel_actions::mana_recharge(), "3"),
        (tr::channel_actions::mana_max(), "30"),
    ] {
        cx.update_window(window, |_, window, cx| {
            let input = window.find_by_label(&label);
            click(window, &input, cx);
            window.press("secondary-a", cx);
            window.input(value, cx);
        })
        .unwrap();
    }
    press_label(cx, window, &tr::channel_actions::mana_save());
    until_held(
        cx,
        window,
        "the channel's mana",
        || {
            let channel = block_on(me.client.call(operations::get_channel(&random)))
                .expect("reading the channel");
            (channel.mana_recharge, channel.mana_max)
        },
        |held| *held == (Some(3), Some(30)),
    );
    settle(cx, window, "the dialog closed", |window| {
        !shows(window, &tr::channel_actions::mana_heading("random"))
    });
    save(cx, window, directory, "channel-mana-saved");
}

/// A one-to-one DM's menu is its own items, then its person's.
fn dm_menu(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pal: &Person, directory: &Path) {
    let entry = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|link| {
                link.label()
                    .is_some_and(|label| label.starts_with(&tr::dms::label()))
            })
    };
    settle(cx, window, "the DMs entry", |window| {
        entry(window).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let entry = entry(window).unwrap();
        click(window, &entry, cx);
    })
    .unwrap();
    press_row(cx, window, &pal.name, MouseButton::Right);
    wait_for(cx, window, &tr::user_menu::profile());
    let names = cx
        .update_window(window, |_, window, _| item_names(window))
        .unwrap();
    assert!(
        place_of(&names, &tr::notifications::menu()) < place_of(&names, &tr::user_menu::profile())
            && place_of(&names, &tr::user_menu::profile())
                < place_of(&names, &tr::blocking::block()),
        "the DM's items are not followed by its person's: {names:?}"
    );
    save(cx, window, directory, "dm-menu");
    close_menus(cx, window);
}
