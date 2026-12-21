//! What a finger does to a conversation on a touch screen.

use super::{CHANNEL, Files, ME, Open, STARTER, covering, deployment, id, message, open, open_on};
use crate::back;
use crate::conversation::row_id;
use crate::files;
use crate::hold::testing::felt;
use crate::layout::testing::TouchOnly;
use crate::media::Media;
use crate::soft_keyboard;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Method, Request, Response};
use aspen_client_core::testing::{json, path};
use aspen_client_io::Io;
use aspen_wire::MessageId;
use gpui_kit::base::TextSelection;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Bounds, InputEvent as _, Pixels, Point, TestAppContext, TouchEvent, TouchId,
    TouchPhase, VisualTestContext, point, px, size,
};
use serde_json::Value;
use std::rc::Rc;
use std::time::Duration;

impl Open {
    /// A finger's touch at `at`, `after` milliseconds from the one before it.
    fn touch(&self, phase: TouchPhase, at: Point<Pixels>, after: u64, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_millis(after));
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| {
            let event = TouchEvent {
                id: TouchId(1),
                phase,
                position: at,
                predicted_position: None,
                force: None,
            };
            window.dispatch_event(event.to_platform_input(), cx);
        })
        .unwrap();
        self.settle(cx);
        self.draw(cx);
        self.draw(cx);
    }

    /// Puts a finger down at `at` and holds it there for longer than a long press takes.
    fn hold(&self, at: Point<Pixels>, cx: &mut TestAppContext) {
        self.touch(TouchPhase::Started, at, 0, cx);
        cx.executor().advance_clock(Duration::from_millis(600));
        self.settle(cx);
        self.draw(cx);
        self.draw(cx);
    }

    /// Where the element of id `id` is.
    fn bounds(&self, id: &'static str, cx: &mut TestAppContext) -> Bounds<Pixels> {
        self.draw(cx);
        cx.update_window(self.window, |_, window, _| window.find(id).bounds())
            .unwrap()
    }

    fn tap(&self, at: Point<Pixels>, cx: &mut TestAppContext) {
        self.touch(TouchPhase::Started, at, 0, cx);
        self.touch(TouchPhase::Ended, at, 50, cx);
    }

    /// Where the message's text is, or near enough: the middle of its row.
    fn row(&self, message: &str, cx: &mut TestAppContext) -> Bounds<Pixels> {
        self.draw(cx);
        cx.update_window(self.window, |_, window, _| {
            window.find(row_id(id::<MessageId>(message))).bounds()
        })
        .unwrap()
    }

    /// Where the one thing named `label` is.
    fn labelled(&self, label: &str, cx: &mut TestAppContext) -> Bounds<Pixels> {
        let found = self.all_labelled(label, cx);
        assert_eq!(found.len(), 1, "{label} is named {} times", found.len());
        found[0]
    }

    fn all_labelled(&self, label: &str, cx: &mut TestAppContext) -> Vec<Bounds<Pixels>> {
        self.draw(cx);
        cx.update_window(self.window, |_, window, _| {
            window
                .find_all_by_label(label)
                .iter()
                .map(|found| found.bounds())
                .collect()
        })
        .unwrap()
    }

    /// The text of each message sent or edited, in order.
    fn written(&self) -> Vec<String> {
        let sent = self.script.sent.borrow();
        let bodies = sent.iter().filter_map(|request| request.body.as_ref());
        bodies
            .filter_map(|body| serde_json::from_slice::<Value>(body).ok())
            .filter_map(|body| Some(body["content"].as_str()?.to_owned()))
            .collect()
    }

    fn is_open(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    }
}

/// Where the reader's most used emoji are read.
const FREQUENT: &str = "/api/v1/users/@me/frequent-emoji";

/// [`deployment`], whose community is the reader's own, so they may do anything in it, whose
/// message has one reaction, and which deletes what it is told to.
fn owned(request: &Request) -> Response {
    if request.method == Method::Delete {
        return json(204, Value::Null);
    }
    let mut response = deployment(request);
    if path(request) == "/api/v1/users/@me/communities" {
        let mut read: Value = serde_json::from_slice(&response.body).unwrap();
        read["data"][0]["owner"] = ME.into();
        response = json(200, read);
    }
    if path(request) == format!("/api/v1/channels/{CHANNEL}/messages") {
        let mut read: Value = serde_json::from_slice(&response.body).unwrap();
        read["included"]["reactions"] = serde_json::json!([{
            "messageId": STARTER, "emoji": "\u{1f44d}", "count": 1, "me": true, "users": [ME],
        }]);
        response = json(200, read);
    }
    response
}

/// A conversation on a touch screen of a device that reduces motion, so that what opens is in its
/// place at once.
fn touched(cx: &mut TestAppContext) -> (TouchOnly, Open) {
    let touch = TouchOnly::new();
    cx.update(|cx| cx.set_reduce_motion(true));
    (touch, open_on(owned, None, false, cx))
}

#[gpui_kit::test]
fn holding_a_message_opens_its_actions(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    let at = open.row(STARTER, cx).center();
    let before = felt();

    open.touch(TouchPhase::Started, at, 0, cx);
    assert_eq!(
        open.asked(FREQUENT),
        1,
        "its quick reactions are read as the press begins"
    );
    assert!(!open.is_open(cx));
    cx.executor().advance_clock(Duration::from_millis(600));
    open.settle(cx);
    assert!(open.is_open(cx), "it opens while the finger is down");
    assert_eq!(felt(), before + 1);

    // Wherever the finger lifts, over one of the sheet's rows too, it presses nothing.
    let copy = open.labelled(&tr::copy_message_text(), cx).center();
    open.touch(TouchPhase::Ended, copy, 100, cx);
    assert!(open.is_open(cx));
    assert!(cx.read_from_clipboard().is_none());

    // What the message offers its author, each by name, and above them the quick reactions.
    let quick = open.labelled(&tr::quick_reactions(), cx);
    let mut above = quick.bottom();
    for label in [
        tr::threads::reply_in_thread(),
        tr::saved::save(),
        tr::edit_message(),
        tr::copy_message_text(),
        tr::reports::copy_link(),
        tr::delete_message(),
    ] {
        let row = open.labelled(&label, cx);
        assert!(row.top() >= above, "{label} is out of its order");
        above = row.bottom();
    }

    open.tap(copy, cx);
    assert!(!open.is_open(cx), "a choice puts the sheet away");
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    assert_eq!(copied.as_deref(), Some("what starts it"));
}

#[gpui_kit::test]
fn a_tap_on_a_message_opens_nothing(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    open.tap(open.row(STARTER, cx).center(), cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    open.draw(cx);
    assert!(!open.is_open(cx));
}

#[gpui_kit::test]
fn a_finger_that_moves_on_holds_nothing(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    let at = open.row(STARTER, cx).center();
    let before = felt();
    open.touch(TouchPhase::Started, at, 0, cx);
    let moved = at + point(px(0.), px(30.));
    open.touch(TouchPhase::Moved, moved, 100, cx);
    open.touch(TouchPhase::Ended, moved, 800, cx);
    assert!(!open.is_open(cx));
    assert_eq!(felt(), before);
}

#[gpui_kit::test]
fn holding_a_reaction_shows_who_reacted(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    let chip = open
        .labelled(&tr::you_reacted_with("\u{1f44d}"), cx)
        .center();
    open.hold(chip, cx);
    open.touch(TouchPhase::Ended, chip, 0, cx);
    assert!(open.is_open(cx));
    assert!(
        open.all_labelled(&tr::copy_message_text(), cx).is_empty(),
        "the message's actions opened as well"
    );

    // The lift left the reader's reaction alone, which a tap takes back.
    let taken_back = || {
        let mut paths = open.script.paths().into_iter();
        paths.any(|sent| sent.contains("/reactions/") && sent.ends_with("/@me"))
    };
    assert!(!taken_back());
    cx.update_window(open.window, |_, window, cx| window.close_dialog(cx))
        .unwrap();
    open.settle(cx);
    open.draw(cx);
    open.tap(chip, cx);
    assert!(taken_back());
}

/// What opens something of its own opens it once the sheet is away, so one layer is open at a
/// time and Back leaves it for the conversation.
#[gpui_kit::test]
fn deleting_is_asked_about_in_the_sheets_place(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    open.hold(open.row(STARTER, cx).center(), cx);
    let delete = open.labelled(&tr::delete_message(), cx).center();
    open.touch(TouchPhase::Ended, delete, 0, cx);
    open.tap(delete, cx);
    assert!(open.is_open(cx));
    assert!(
        open.all_labelled(&tr::copy_message_text(), cx).is_empty(),
        "the sheet is gone"
    );
    cx.update_window(open.window, |_, window, cx| window.close_dialog(cx))
        .unwrap();
    open.settle(cx);
    assert!(!open.is_open(cx), "nothing was open beneath it");
}

#[gpui_kit::test]
fn the_actions_of_a_message_that_goes_are_put_away(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    open.hold(open.row(STARTER, cx).center(), cx);
    assert!(open.is_open(cx));
    let sync = open.sync.clone();
    cx.foreground_executor()
        .spawn(async move { sync.delete_message(id(STARTER)).await.unwrap() })
        .detach();
    open.settle(cx);
    open.draw(cx);
    open.settle(cx);
    assert!(!open.is_open(cx));
}

/// Text under a finger is held for its message's actions, Copy text among them, never to be
/// selected, while a mouse selects it and its row draws its actions.
#[gpui_kit::test]
fn a_finger_selects_no_text(cx: &mut TestAppContext) {
    for touch_only in [true, false] {
        let _touch = touch_only.then(TouchOnly::new);
        let open = open(None, false, cx);
        let row = open.row(STARTER, cx);
        let selectable = cx
            .update_window(open.window, |_, window, cx| {
                window.pointer_move(row.center(), None, cx);
                (0..row.size.height.as_f32() as usize).any(|down| {
                    let at = row.origin + point(px(90.), px(down as f32));
                    TextSelection::is_selectable_at(at, window, cx)
                })
            })
            .unwrap();
        assert_eq!(selectable, !touch_only);
        assert_eq!(
            open.all_labelled(&tr::more_message_actions(), cx)
                .is_empty(),
            touch_only
        );
    }
}

/// The files of [`covering`]'s message, which nothing covers, under a few words.
fn carrying(request: &Request) -> Response {
    let response = covering(request);
    if path(request) != format!("/api/v1/channels/{CHANNEL}/messages") {
        return owned(request);
    }
    let mut read: Value = serde_json::from_slice(&response.body).unwrap();
    for file in read["included"]["attachments"].as_array_mut().unwrap() {
        file["spoiler"] = false.into();
    }
    read["data"][0]["content"] = "look at these".into();
    read["data"][0]["linkPreviews"] = serde_json::json!([]);
    json(200, read)
}

/// A finger held on a file or a picture has a menu of its own rather than the message's sheet,
/// beneath what it is on, or above it where there is no room beneath, and the way on to the
/// sheet last in it.
#[gpui_kit::test]
fn holding_an_attachment_opens_its_own_menu(cx: &mut TestAppContext) {
    let _touch = TouchOnly::new();
    cx.update(|cx| cx.set_reduce_motion(true));
    let io = Io::new().unwrap();
    cx.update(|cx| Media::install_reading(&io, Rc::new(Files), cx));
    let open = open_on(carrying, None, false, cx);
    VisualTestContext::from_window(open.window, cx).simulate_accessibility_activation();
    open.draw(cx);
    let items = |open: &Open, cx: &mut TestAppContext| -> Vec<String> {
        let heard = open.heard(cx).into_iter();
        let items = heard.filter(|node| node["role"] == "MenuItem");
        items
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect()
    };
    let of_file = [
        tr::context_menu::open_original(),
        tr::context_menu::save_file(),
        tr::context_menu::copy_file_address(),
        tr::context_menu::remove_attachment(),
        tr::picture_menu::more(),
    ];
    let of_picture = [
        tr::context_menu::view_image(),
        tr::context_menu::download_image(),
        tr::context_menu::remove_attachment(),
        tr::picture_menu::more(),
    ];
    let copies = files::can_copy_pictures(&io).then(tr::context_menu::copy_picture);
    let of_picture: Vec<String> = of_picture[..2]
        .iter()
        .cloned()
        .chain(copies)
        .chain(of_picture[2..].iter().cloned())
        .collect();
    let (mut beneath, mut above) = (0, 0);
    let height = cx
        .update_window(open.window, |_, window, _| window.viewport_size().height)
        .unwrap();
    for held in [
        "picture-0",
        "attachment-abababab-abab-7bab-8bab-000000000001",
        "attachment-abababab-abab-7bab-8bab-000000000002",
        "attachment-abababab-abab-7bab-8bab-000000000003",
        "attachment-abababab-abab-7bab-8bab-000000000004",
    ] {
        let (on, before) = (open.bounds(held, cx), felt());
        open.hold(on.center(), cx);
        assert!(!open.is_open(cx), "{held} opened the message's sheet");
        assert_eq!(felt(), before + 1);
        let expected = if held.starts_with("picture") {
            &of_picture[..]
        } else {
            &of_file
        };
        assert_eq!(items(&open, cx), expected, "of {held}");

        let menu = open.bounds("popup-menu", cx);
        if menu.top() > on.center().y {
            assert_eq!(menu.top(), on.bottom() + px(8.));
            beneath += 1;
        } else {
            assert_eq!(menu.bottom(), on.top() - px(8.));
            assert!(on.bottom() + px(8.) + menu.size.height > height, "{held}");
            above += 1;
        }
        let middle = on.center().x.max(menu.size.width / 2. + px(8.));
        assert!(
            (menu.center().x - middle).abs() < px(1.),
            "{menu:?} of {on:?}"
        );

        let last = point(menu.center().x, menu.bottom() - px(16.));
        // The lift presses nothing, though the menu is beneath the finger.
        open.touch(TouchPhase::Ended, last, 0, cx);
        assert_eq!(items(&open, cx), expected);
        open.tap(last, cx);
        assert!(items(&open, cx).is_empty());
        assert!(open.is_open(cx), "More options opens the message's sheet");
        cx.update_window(open.window, |_, window, cx| window.close_dialog(cx))
            .unwrap();
        open.settle(cx);
    }
    assert!(
        beneath > 0 && above > 0,
        "{beneath} beneath and {above} above"
    );
}

/// The picker of a touch screen is a sheet, opened in the place of the one before it: whole rows
/// of emoji in the middle of its width, its search left alone, pulled down to put away but where
/// its emoji scroll up.
#[gpui_kit::test]
fn a_reaction_is_picked_in_a_sheet(cx: &mut TestAppContext) {
    let (_touch, open) = touched(cx);
    let window = size(px(390.), px(800.));
    VisualTestContext::from_window(open.window, cx).simulate_resize(window);
    open.settle(cx);
    let pick = |cx: &mut TestAppContext| {
        open.hold(open.row(STARTER, cx).center(), cx);
        let quick = open.labelled(&tr::quick_reactions(), cx);
        let add = open.all_labelled(&tr::add_reaction(), cx);
        let add = add
            .iter()
            .find(|add| quick.intersects(add))
            .unwrap()
            .center();
        open.touch(TouchPhase::Ended, add, 0, cx);
        open.tap(add, cx);
        open.draw(cx);
        open.bounds("emoji-picker", cx)
    };
    let picker = pick(cx);
    assert!(
        open.all_labelled(&tr::copy_message_text(), cx).is_empty(),
        "it opened over the message's sheet"
    );
    assert_eq!(
        picker.size,
        size(px(360.), px(440.)),
        "nine whole emoji across"
    );
    assert_eq!(picker.center().x, window.width / 2.);
    let focused = cx
        .update_window(open.window, |_, window, cx| {
            window.focused_input(cx).is_some()
        })
        .unwrap();
    assert!(!focused, "its search took the keyboard");

    // Pulled by its emoji where they can scroll up, it scrolls them, and otherwise goes.
    let from = picker.center();
    let drag = |by: f32, cx: &mut TestAppContext| {
        open.touch(TouchPhase::Started, from, 1000, cx);
        for step in 1..=10u8 {
            let at = from + point(px(0.), px(by * f32::from(step) / 10.));
            open.touch(TouchPhase::Moved, at, 50, cx);
        }
        open.touch(TouchPhase::Ended, from + point(px(0.), px(by)), 500, cx);
    };
    drag(-200., cx);
    drag(100., cx);
    assert_eq!(
        open.bounds("emoji-picker", cx),
        picker,
        "its emoji scrolled"
    );
    // How far the first pull's throw took it depends on the machine.
    for _ in 0..30 {
        if open.is_open(cx) {
            drag(300., cx);
            open.settle(cx);
        }
    }
    assert!(
        !open.is_open(cx),
        "a pull past the first emoji puts it away"
    );

    pick(cx);
    let grinning = open.labelled("grinning face", cx).center();
    open.tap(grinning, cx);
    open.settle(cx);
    assert!(!open.is_open(cx), "a pick closes it");
    let mut paths = open.script.paths().into_iter();
    assert!(paths.any(|sent| sent.contains("/reactions/") && sent.ends_with("/@me")));
}

/// [`owned`], which takes a message's text: a new one's, or the one it has edited.
fn writing(request: &Request) -> Response {
    let written = || {
        let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
        body["content"].as_str().unwrap().to_owned()
    };
    let sent = path(request);
    match request.method {
        Method::Post if sent == format!("/api/v1/channels/{CHANNEL}/messages") => {
            json(201, message(SENT, CHANNEL, &written(), None))
        }
        Method::Patch if sent == format!("/api/v1/messages/{STARTER}") => {
            json(200, message(STARTER, CHANNEL, &written(), None))
        }
        Method::Get | Method::Post | Method::Put | Method::Patch | Method::Delete => owned(request),
    }
}

const SENT: &str = "01900000-0000-7000-8000-0000000000aa";

/// Enter writes a line where a finger is the pointer, since a phone's keyboard has no easy
/// Shift+Enter, and only the button sends or saves; elsewhere Enter does as the button.
#[gpui_kit::test]
fn enter_writes_a_line_on_a_touch_screen(cx: &mut TestAppContext) {
    for touch_only in [true, false] {
        let _touch = touch_only.then(TouchOnly::new);
        let open = open_on(writing, None, false, cx);
        open.draw(cx);
        let type_lines = |cx: &mut TestAppContext| {
            let mut keys = VisualTestContext::from_window(open.window, cx);
            keys.simulate_input("one");
            keys.simulate_keystrokes("enter");
            keys.simulate_input("two");
            open.settle(cx);
            open.draw(cx);
        };
        let press = |label: String, cx: &mut TestAppContext| {
            let at = open.labelled(&label, cx).center();
            open.tap(at, cx);
            open.settle(cx);
        };

        open.with(cx, |shown, window, cx| {
            let composer = shown.channel.read(cx).composer.clone();
            composer.update(cx, |composer, cx| composer.focus(window, cx));
        });
        type_lines(cx);
        if touch_only {
            assert_eq!(open.written(), [""; 0]);
            press(tr::send(), cx);
            assert_eq!(open.written(), ["one\ntwo"]);
        } else {
            assert_eq!(open.written(), ["one"]);
        }

        open.with(cx, |shown, window, cx| {
            shown.channel.update(cx, |channel, cx| {
                channel.start_editing(id(STARTER), window, cx)
            })
        });
        open.draw(cx);
        let before = open.written().len();
        type_lines(cx);
        if touch_only {
            assert_eq!(open.written().len(), before);
            press(tr::save(), cx);
            assert_eq!(open.written()[before..], ["what starts itone\ntwo"]);
        } else {
            assert_eq!(open.written()[before..], ["what starts itone"]);
        }
    }
}

/// The back gesture puts away what is over a conversation, or beneath its box, one thing at a time.
#[gpui_kit::test]
fn the_back_gesture_puts_away_what_is_open(cx: &mut TestAppContext) {
    let _touch = TouchOnly::new();
    cx.update(|cx| cx.set_reduce_motion(true));
    let io = Io::new().unwrap();
    cx.update(|cx| {
        Media::install_reading(&io, Rc::new(Files), cx);
        soft_keyboard::install(Rc::new(MemoryStorage::default()), cx);
    });
    let open = open_on(carrying, None, false, cx);
    let back = |cx: &mut TestAppContext| {
        open.draw(cx);
        let claimed = cx
            .update_window(open.window, |_, window, cx| back::gone_back(window, cx))
            .unwrap();
        open.settle(cx);
        open.draw(cx);
        claimed
    };
    let drawn = |id: &'static str, cx: &mut TestAppContext| {
        open.draw(cx);
        cx.update_window(open.window, |_, window, _| window.try_find(id).is_some())
            .unwrap()
    };
    assert!(!back(cx), "with nothing open it is the platform's");

    let smiley = open.labelled(&tr::emoji::insert(), cx).center();
    open.tap(smiley, cx);
    assert!(drawn("emoji-keyboard", cx));
    let picture = open.bounds("picture-0", cx).center();
    open.tap(picture, cx);
    assert!(drawn("gallery", cx));
    assert!(back(cx));
    assert!(!drawn("gallery", cx));
    assert!(drawn("emoji-keyboard", cx), "the gallery was over it");
    assert!(back(cx));
    assert!(!drawn("emoji-keyboard", cx));

    let picture = open.bounds("picture-0", cx).center();
    open.hold(picture, cx);
    open.touch(TouchPhase::Ended, picture, 0, cx);
    assert!(drawn("popup-menu", cx));
    assert!(back(cx));
    assert!(!drawn("popup-menu", cx));

    open.with(cx, |shown, window, cx| {
        let composer = shown.channel.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.focus(window, cx));
    });
    VisualTestContext::from_window(open.window, cx).simulate_input(":grin");
    open.settle(cx);
    assert!(drawn("emoji-suggestions", cx));
    assert!(back(cx));
    assert!(!drawn("emoji-suggestions", cx));
    assert!(!back(cx));
}
