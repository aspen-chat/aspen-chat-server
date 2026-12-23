//! Drives the message box's emoji and scheduling headlessly against a running deployment, saving
//! each state as a PNG and checking what the deployment holds after each send:
//! `cargo run -p aspen_gpui --example composer2 -- http://127.0.0.1:18760 <directory>`.
//! Colon completion of a unicode and a custom emoji, the emoji keyboard, scheduling for a time
//! offered outright and for one typed into the date field, the strip and the list of what is
//! scheduled, taking one back into the box, giving one another time, sending one now, deleting
//! one, and the picker in a popover, as reactions open it. The window is a member who does not
//! own the community; the owner adds the custom emoji. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::composer::schedule::{
    ScheduleBounds, TimeProblem, local_date_time, moment_of,
};
use aspen_client_core::emoji::data;
use aspen_client_core::i18n::{self, DateFieldPiece, tr};
use aspen_client_core::net::{Client, MemoryStorage, Runtime as _, Spawn, limits_of};
use aspen_client_core::sync::{Status, Sync};
use aspen_client_io::Io;
use aspen_gpui::emoji_picker::{self, PickedEmoji};
use aspen_gpui::theme::ActiveTokens as _;
use aspen_wire::held::ScheduledMessage;
use chrono::{Duration as Days, NaiveTime, Timelike};
use futures::executor::block_on;
use gpui_kit::component::button::Button;
use gpui_kit::test::{TestQueryExt, TestWindowExt as _};
use gpui_kit::*;
use image::{ImageFormat, Rgb, RgbImage};
use std::cell::RefCell;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    BoxOf, Screen, box_value, click, click_box, click_channel, click_label, input, linger,
    listed_channel, press, save, settle, shows_box, sign_in, sign_in_at, type_into,
};

const HOUR_MS: i64 = 60 * 60 * 1000;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let community = block_on(owner.call(operations::get_channel(&seeded.channel)))
        .expect("reading the channel")
        .community
        .expect("the channel is a community's");
    let newest = |count| support::newest_messages(&owner, seeded.channel, count);
    let scheduled = || scheduled_in(&member, seeded.channel);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    let screen = Screen {
        of: BoxOf::Channel("general"),
    };
    let emoji = support::custom_emoji(&owner, &io, community, "aspen", picture());
    let custom = format!("<:{}>", emoji.0);

    // A colon and a name's start offer the emoji named so; Enter writes the first's glyph.
    click_box(&mut cx, window, "general");
    input(&mut cx, window, ":grinning");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::emoji::suggestions())
            .is_some()
    });
    save(&mut cx, window, &directory, "emoji-suggestions");
    press(&mut cx, window, "enter");
    assert_eq!(screen.value(&mut cx, window), "😀 ");
    input(&mut cx, window, "hello");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, "😀 hello");

    // The community's own emoji are offered too, and one picked is sent as its reference.
    input(&mut cx, window, ":aspe");
    settle(&mut cx, window, |window| {
        let offered = format!(":aspen:, {}", tr::emoji::custom_detail());
        window.try_find_by_label(&offered).is_some()
    });
    save(&mut cx, window, &directory, "custom-emoji-suggestion");
    press(&mut cx, window, "enter");
    assert_eq!(screen.value(&mut cx, window), ":aspen: ");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, custom);

    // The smiley docks the keyboard below the box; it stays for several picks, each going in
    // at the caret, and Escape in the box puts it away.
    click_label(&mut cx, window, &tr::emoji::insert());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::emoji::keyboard()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "emoji-keyboard");
    search_ringed_in_accent(&mut cx, window, "at rest");
    assert_eq!(
        frequently_used(&mut cx, window),
        None,
        "nothing is picked yet, so no section of the emoji picked most"
    );
    click_label(&mut cx, window, ":aspen:");
    settle(&mut cx, window, |window| {
        box_value(window, "general") == ":aspen:"
    });
    assert_eq!(
        frequently_used(&mut cx, window),
        Some(vec![":aspen:".to_owned()])
    );
    let rocket = data::name_of("🚀", i18n::shown().emoji).expect("the rocket has a name");
    type_into(&mut cx, window, &tr::emoji_search(), "rocket");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(rocket).is_some()
    });
    save(&mut cx, window, &directory, "emoji-keyboard-search");
    search_ringed_in_accent(&mut cx, window, "focused");
    click_label(&mut cx, window, rocket);
    settle(&mut cx, window, |window| {
        box_value(window, "general") == ":aspen:🚀"
    });
    assert!(
        keyboard_open(&mut cx, window),
        "the keyboard stays for another pick"
    );
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::emoji::keyboard()).is_none()
    });
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, format!("{custom}🚀"));

    // Opened again, the keyboard begins with what was picked, the most recent first of those
    // picked as often.
    click_label(&mut cx, window, &tr::emoji::insert());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::emoji::keyboard()).is_some()
    });
    assert_eq!(
        frequently_used(&mut cx, window),
        Some(vec![rocket.to_owned(), ":aspen:".to_owned()])
    );
    save(&mut cx, window, &directory, "emoji-keyboard-frequent");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::emoji::keyboard()).is_none()
    });

    // The clock chooses a time; the bar says it, Send reads Schedule, and Enter schedules.
    let before = io.now_ms();
    click_label(&mut cx, window, &tr::scheduled::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    save(&mut cx, window, &directory, "schedule-dialog");
    click_button(&mut cx, window, &tr::scheduled::set_time());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::cancel()).is_some()
    });
    assert!(has_button(&mut cx, window, &tr::scheduled::schedule()));
    click_box(&mut cx, window, "general");
    input(&mut cx, window, "later on");
    save(&mut cx, window, &directory, "schedule-bar");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::cancel()).is_none()
    });
    let held = scheduled();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].content, "later on");
    let at = held[0].send_at.timestamp_millis();
    assert!(
        (before + HOUR_MS - 60_000..=io.now_ms() + HOUR_MS).contains(&at),
        "scheduled for an hour on"
    );
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::count(1)).is_some()
    });

    // Another time is typed into the date field, segment by segment in the app's language.
    let offset = {
        let io = io.clone();
        move |at| io.local_time(at).offset_seconds
    };
    let target = (local_date_time(io.now_ms(), &offset).date() + Days::days(2))
        .and_time(NaiveTime::from_hms_opt(16, 45, 0).unwrap());
    let target_ms = moment_of(target, &offset);

    // A time past the deployment's furthest is refused in the dialog, and nothing is scheduled.
    let limits =
        limits_of(&block_on(member.deployment_profile()).expect("the deployment's profile"));
    let bounds = ScheduleBounds::from(&limits);
    let too_far = (local_date_time(io.now_ms(), &offset).date()
        + Days::seconds(i64::from(bounds.max_ahead_seconds))
        + Days::days(2))
    .and_time(NaiveTime::from_hms_opt(16, 45, 0).unwrap());
    click_label(&mut cx, window, &tr::scheduled::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    click_label(&mut cx, window, &tr::scheduled::custom());
    settle(&mut cx, window, |window| {
        window
            .find_all_by_label(&tr::scheduled::custom_label())
            .len()
            > 1
    });
    for key in typed_keys(too_far) {
        press(&mut cx, window, &key);
    }
    click_button(&mut cx, window, &tr::scheduled::set_time());
    let refusal = TimeProblem::TooFar(bounds).describe();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&refusal).is_some()
    });
    save(&mut cx, window, &directory, "schedule-too-far");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_none()
    });
    assert!(
        !has_button(&mut cx, window, &tr::scheduled::schedule()),
        "a refused time leaves the box sending now"
    );
    assert_eq!(scheduled().len(), 1, "a refused time schedules nothing");

    click_label(&mut cx, window, &tr::scheduled::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    click_label(&mut cx, window, &tr::scheduled::custom());
    settle(&mut cx, window, |window| {
        window
            .find_all_by_label(&tr::scheduled::custom_label())
            .len()
            > 1
    });
    for key in typed_keys(target) {
        press(&mut cx, window, &key);
    }
    save(&mut cx, window, &directory, "schedule-custom");
    click_button(&mut cx, window, &tr::scheduled::set_time());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::cancel()).is_some()
    });
    click_box(&mut cx, window, "general");
    input(&mut cx, window, "two days on");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    let held = scheduled();
    assert_eq!(held.len(), 2);
    assert_eq!(held[1].content, "two days on");
    assert_eq!(held[1].send_at.timestamp_millis(), target_ms);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::count(2)).is_some()
    });
    save(&mut cx, window, &directory, "scheduled-strip");

    // The strip opens the list, soonest first; Change time is a second step of it.
    click_label(&mut cx, window, &tr::scheduled::count(2));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::scheduled::list_label())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "scheduled-list");
    click_nth_button(&mut cx, window, &tr::scheduled::change_time(), 1);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    save(&mut cx, window, &directory, "scheduled-change-time");
    // Back, beside the step's heading, returns to the list without changing anything.
    click_label(&mut cx, window, &tr::back());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::scheduled::list_label())
            .is_some()
    });
    click_nth_button(&mut cx, window, &tr::scheduled::change_time(), 1);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    let tomorrow = window_labels(&mut cx, window)
        .into_iter()
        .find(|label| label.starts_with(&tr::scheduled::tomorrow()))
        .expect("tomorrow morning is offered");
    click_label(&mut cx, window, &tomorrow);
    click_button(&mut cx, window, &tr::scheduled::change_time());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::scheduled::list_label())
            .is_some()
    });
    let morning = local_date_time(scheduled()[1].send_at.timestamp_millis(), &offset);
    assert_eq!(
        (morning.hour(), morning.minute()),
        (9, 0),
        "given tomorrow morning"
    );

    // Edit takes the soonest back into the box, its text and time, and deletes it there.
    click_nth_button(&mut cx, window, &tr::scheduled::edit(), 0);
    settle(&mut cx, window, |window| {
        box_value(window, "general") == "later on"
    });
    assert!(
        has_button(&mut cx, window, &tr::scheduled::schedule()),
        "its time came back with it"
    );
    save(&mut cx, window, &directory, "scheduled-taken-back");
    settle(&mut cx, window, |_| scheduled().len() == 1);
    // Sent at once instead, once the bar lets the time go.
    click_label(&mut cx, window, &tr::scheduled::cancel());
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, "later on");

    // Send now posts the other; then one more is scheduled and deleted from the list.
    click_label(&mut cx, window, &tr::scheduled::count(1));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::scheduled::list_label())
            .is_some()
    });
    click_button(&mut cx, window, &tr::scheduled::send_now());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::none()).is_some()
    });
    settle(&mut cx, window, |_| newest(1)[0].content == "two days on");
    press(&mut cx, window, "escape");
    click_label(&mut cx, window, &tr::scheduled::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    click_button(&mut cx, window, &tr::scheduled::set_time());
    click_box(&mut cx, window, "general");
    input(&mut cx, window, "never mind");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    click_label(&mut cx, window, &tr::scheduled::count(1));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::scheduled::list_label())
            .is_some()
    });
    click_button(&mut cx, window, &tr::scheduled::delete());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::none()).is_some()
    });
    // The deployment publishes the cancellation before it commits, so the list can empty before
    // a read of the deployment sees the row gone.
    support::drive::settle_on(&mut cx, window, "the deployment letting it go", |_| {
        scheduled().is_empty()
    });
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::count(1)).is_none()
    });

    // On a narrow window the box's tools fold into its + menu, Schedule among them.
    let narrow = sign_in_at(
        &mut cx,
        &io,
        &origin,
        &member_name,
        size(px(700.), px(720.)),
    );
    // A window this narrow opens on the community's channels, one pane at a time.
    settle(&mut cx, narrow, |window| {
        listed_channel(window, "general").is_some()
    });
    click_channel(&mut cx, narrow, "general");
    settle(&mut cx, narrow, |window| {
        window.try_find_by_label(&tr::composer_more()).is_some()
    });
    click_label(&mut cx, narrow, &tr::composer_more());
    settle(&mut cx, narrow, |window| {
        window.try_find_by_label(&tr::scheduled::open()).is_some()
    });
    save(&mut cx, narrow, &directory, "narrow-menu");
    click_label(&mut cx, narrow, &tr::scheduled::open());
    settle(&mut cx, narrow, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    press(&mut cx, narrow, "escape");
    settle(&mut cx, narrow, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_none()
    });

    // The picker in a popover by a control, as reactions open it: a pick is handed on and
    // closes it.
    let executor = cx.foreground_executor().clone();
    let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
    let sync = Sync::new(
        member.clone(),
        Rc::new(io.clone()),
        Rc::new(io.clone()),
        spawn,
        Rc::new(MemoryStorage::default()),
    )
    .expect("the deployment has an event stream");
    sync.start();
    settle(&mut cx, window, |_| sync.status() == Status::Live);
    let picked = Rc::new(RefCell::new(None));
    let host = cx
        .open_window(size(px(600.), px(560.)), |window, cx| {
            aspen_gpui::fonts::fall_back(window, cx);
            let host = cx.new(|_| PopoverHost {
                sync: sync.clone(),
                community,
                picked: picked.clone(),
            });
            cx.new(|cx| base::Root::new(host, window, cx))
        })
        .unwrap()
        .into();
    settle(&mut cx, host, |window| {
        window.try_find_by_label(&tr::add_reaction()).is_some()
    });
    click_label(&mut cx, host, &tr::add_reaction());
    settle(&mut cx, host, |window| {
        window.try_find_by_label(":aspen:").is_some()
    });
    linger(&mut cx, host, Duration::from_millis(300));
    save(&mut cx, host, &directory, "emoji-popover");
    click_label(&mut cx, host, ":aspen:");
    settle(&mut cx, host, |window| {
        window.try_find_by_label(":aspen:").is_none()
    });
    assert_eq!(*picked.borrow(), Some(PickedEmoji::Custom(emoji)));
    println!("every check passed");
}

/// A view holding only a control that opens the picker in a popover.
struct PopoverHost {
    sync: Sync,
    community: aspen_wire::CommunityId,
    picked: Rc<RefCell<Option<PickedEmoji>>>,
}

impl Render for PopoverHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picked = self.picked.clone();
        div().size_full().p_8().child(emoji_picker::popover(
            "add-reaction",
            Button::new("add-reaction").label(tr::add_reaction()),
            tr::add_reaction(),
            self.sync.clone(),
            Some(self.community),
            Rc::new(move |emoji, _, _| *picked.borrow_mut() = Some(emoji)),
        ))
    }
}

/// The caller's scheduled messages in `channel`, soonest first, as the deployment holds them.
fn scheduled_in(member: &Client, channel: aspen_wire::ChannelId) -> Vec<ScheduledMessage> {
    let mut held: Vec<ScheduledMessage> =
        block_on(member.call(operations::list_scheduled_messages()))
            .expect("reading what is scheduled")
            .data
            .into_iter()
            .filter(|scheduled| scheduled.channel_id == channel)
            .collect();
    held.sort_by_key(|scheduled| scheduled.send_at);
    held
}

/// The keys that type `at` into the date field, in the order the app's language lays it out.
fn typed_keys(at: chrono::NaiveDateTime) -> Vec<String> {
    use chrono::Datelike;
    let layout = i18n::date_field_layout();
    let mut keys = Vec::new();
    for piece in &layout.pieces {
        let digits = match piece {
            DateFieldPiece::Year => format!("{:04}", at.year()),
            DateFieldPiece::Month => format!("{:02}", at.month()),
            DateFieldPiece::Day => format!("{:02}", at.day()),
            DateFieldPiece::Hour if layout.day_periods.is_some() => {
                format!("{:02}", (at.hour() + 11) % 12 + 1)
            }
            DateFieldPiece::Hour => format!("{:02}", at.hour()),
            DateFieldPiece::Minute => format!("{:02}", at.minute()),
            DateFieldPiece::DayPeriod => {
                let periods = layout.day_periods.as_ref().expect("a twelve-hour clock");
                let period = &periods[usize::from(at.hour() >= 12)];
                period
                    .chars()
                    .next()
                    .expect("a named half of the day")
                    .to_lowercase()
                    .to_string()
            }
            DateFieldPiece::Literal(_) => String::new(),
        };
        keys.extend(digits.chars().map(String::from));
    }
    keys
}

/// Whether the emoji keyboard is open.
fn keyboard_open(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(&tr::emoji::keyboard()).is_some()
    })
    .unwrap()
}

/// The names of the emoji in the first row of the picker's section of those picked most
/// (`emoji-picker-react`'s Frequently Used), in order; `None` while it has none.
fn frequently_used(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Vec<String>> {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        // The picker capitalizes each word of the heading the data gives.
        let heading = data::names(i18n::shown().emoji).frequent.to_lowercase();
        let row = window
            .find_all_by_role(Role::Group)
            .into_iter()
            .find(|group| {
                group
                    .label()
                    .is_some_and(|label| label.to_lowercase() == heading)
            })?
            .bounds();
        let mut emoji: Vec<_> = window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .filter(|option| row.contains(&option.bounds().center()))
            .collect();
        emoji.sort_by(|a, b| {
            let (a, b) = (a.bounds().left(), b.bounds().left());
            a.partial_cmp(&b).expect("a place on the window")
        });
        Some(
            emoji
                .iter()
                .map(|option| option.label().unwrap_or_default().to_owned())
                .collect(),
        )
    })
    .unwrap()
}

/// The emoji search field's border is drawn in the accent, not the line other fields wear, as the
/// TypeScript client's `--epr-search-border-color` draws it at rest and focused alike. Read from
/// the column through the middle of its top edge, a few pixels either side of where it lies.
fn search_ringed_in_accent(cx: &mut HeadlessAppContext, window: AnyWindowHandle, state: &str) {
    let (frame, scale, accent, line) = cx
        .update_window(window, |_, window, cx| {
            let tokens = cx.tokens();
            (
                window.find(emoji_picker::SEARCH_ID).bounds(),
                window.scale_factor(),
                tokens.accent,
                tokens.line,
            )
        })
        .unwrap();
    let shot = cx.capture_screenshot(window).unwrap();
    let channels = |color: Rgba| [color.r, color.g, color.b].map(|c| c * 255.);
    let distance = |pixel: &image::Rgba<u8>, to: [f32; 3]| {
        (0..3)
            .map(|c| (f32::from(pixel.0[c]) - to[c]).abs())
            .fold(0., f32::max)
    };
    let (accent, line) = (channels(accent), channels(line));
    let x = (f32::from(frame.center().x) * scale) as u32;
    let edge = (f32::from(frame.top()) * scale).round() as i64;
    let nearest = (edge - 2..=edge + 2)
        .filter_map(|y| u32::try_from(y).ok())
        .map(|y| shot.get_pixel(x, y))
        .min_by(|a, b| distance(a, accent).total_cmp(&distance(b, accent)))
        .expect("the field's top edge is on the window");
    assert!(
        distance(nearest, accent) <= 24. && distance(nearest, accent) < distance(nearest, line),
        "the emoji search field's border {state} is {:?}, not the accent {accent:?}",
        nearest.0
    );
}

/// Whether a button named `label` is drawn.
fn has_button(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|found| found.role() == Some(Role::Button))
    })
    .unwrap()
}

fn click_button(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    click_nth_button(cx, window, label, 0);
}

/// Clicks the `nth` button named `label`, in the order they are drawn, once there is one.
fn click_nth_button(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, nth: usize) {
    settle(cx, window, |window| {
        window
            .find_all_by_label(label)
            .iter()
            .filter(|found| found.role() == Some(Role::Button))
            .count()
            > nth
    });
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_label(label)
            .into_iter()
            .filter(|found| found.role() == Some(Role::Button))
            .nth(nth)
            .unwrap();
        click(window, &button, cx);
    })
    .unwrap();
}

/// Every accessible label drawn.
fn window_labels(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Vec<String> {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        window
            .elements()
            .iter()
            .filter_map(|element| element.label().map(str::to_owned))
            .collect()
    })
    .unwrap()
}

/// A small picture for the custom emoji.
fn picture() -> Vec<u8> {
    let image = RgbImage::from_fn(64, 64, |x, y| Rgb([30 + x as u8, 160, 60 + y as u8]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}
