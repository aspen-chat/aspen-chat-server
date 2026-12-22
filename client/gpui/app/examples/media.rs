//! Drives the players of the sounds and videos messages carry headlessly against a running
//! deployment, saving each state as a PNG: sounds at rest, one described, others with longer
//! names, each player as wide as its name needs from 24rem up to the message's width, one of
//! unknown length, one covered as a spoiler, and one that cannot be played; a sound playing, muted,
//! scrubbed by the keyboard, and played to its end; right to left, its replay arrow turned; and
//! a video by its poster, then playing in the poster's room; a video 64 pixels wide, whose controls
//! its room holds, playing on over the whole window and back; and on macOS an H.264 video, which
//! VideoToolbox decodes, playing in place to its end rather than opening in the browser.
//! `cargo run -p aspen_gpui --example media -- http://127.0.0.1:19060 <directory>`.
//! Registers an account to sign in with, so the deployment must allow registration without an
//! invite. The app's speaker is a tone's factory (`support::drive::app`), which measures what the
//! players play rather than playing it, so the drive proves sound is heard without a sound card.
//! The video is made with `ffmpeg`, and left out where it is not on `PATH`. A development build
//! only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::UserPreferencesPatch;
use aspen_client_api::operations::{self, CreateMessageAnswer};
use aspen_client_core::i18n::{MIRRORED, tr};
use aspen_client_core::net::Client;
use aspen_client_core::preferences::{AccountValue, LANGUAGE, PreferenceStore};
use aspen_client_io::Io;
use aspen_wire::{AttachmentId, ChannelId};
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use support::drive::{
    click, click_box, click_label, double_click_at, linger, save, settle, shows_box,
};
use support::upload;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../../media/tests/fixtures/", $name)).to_vec()
    };
}

/// The loudest tenth of a second the players' speaker has played since the drive last looked,
/// as a root mean square from 0 to 1 in thousandths.
static LOUDEST: AtomicU64 = AtomicU64::new(0);

/// A tenth of a second's level the tone fixtures reach, well over the silence between sounds.
const HEARD: f64 = 0.05;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let me = support::signed_in(&io, &origin, &name);
    let channel = community(&me);

    let mut cx = support::drive::app();
    // What the players play is measured, each tenth of a second, through the cues it is mixed
    // into.
    cx.update(|cx| {
        cx.set_global(aspen_gpui::calls::live::CallAudio(
            aspen_client_webrtc::Audio::Tone {
                hz: 440.,
                played: Arc::new(|_| {}),
                cues: Arc::new(|level| {
                    LOUDEST.fetch_max((level * 1000.) as u64, Ordering::Relaxed);
                }),
            },
        ));
    });
    let window = support::drive::sign_in(&mut cx, &io, &origin, &name);
    until(&mut cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });

    // Sounds at rest: each its own player, read only for its length.
    let tone = upload(
        &me,
        &io,
        fixture!("tone.opus"),
        "tone.opus",
        "audio/ogg",
        json!({}),
    );
    let described = upload(
        &me,
        &io,
        fixture!("tone.mp3"),
        "tone.mp3",
        "audio/mpeg",
        json!({ "description": "A steady tone" }),
    );
    let long = upload(
        &me,
        &io,
        fixture!("tone.wav"),
        "a-recording-whose-name-runs-on-well-past-the-room-a-player-is-given-in-a-message.wav",
        "audio/wav",
        json!({}),
    );
    let middling = upload(
        &me,
        &io,
        fixture!("tone.wav"),
        "a-tone-heard-at-the-start-of-the-day.wav",
        "audio/wav",
        json!({}),
    );
    let longer = upload(
        &me,
        &io,
        fixture!("tone.wav"),
        "another-recording-whose-name-runs-on-further-still-past-the-room-a-player-is-given-in-any-message.wav",
        "audio/wav",
        json!({}),
    );
    post(
        &me,
        channel,
        "Five sounds",
        &[tone, described, middling, long, longer],
    );
    shows(&mut cx, window, &tr::audio::play("tone.opus"));
    shows(&mut cx, window, &tr::audio::play("A steady tone"));
    // The length is read before anything plays.
    until(&mut cx, window, "tone.opus's length", |window| {
        position(window, "tone.opus").value() == Some(&tr::audio::position("0:00", "0:02"))
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "sounds");
    widths(&mut cx, window);

    // Playing: heard through the speaker, the control turned to pause.
    LOUDEST.store(0, Ordering::Relaxed);
    click_label(&mut cx, window, &tr::audio::play("tone.opus"));
    shows(&mut cx, window, &tr::audio::pause("tone.opus"));
    until(&mut cx, window, "tone.opus heard", |_| {
        LOUDEST.load(Ordering::Relaxed) as f64 / 1000. > HEARD
    });
    linger(&mut cx, window, Duration::from_millis(700));
    save(&mut cx, window, &directory, "sound-playing");
    // Played to its end: the control replays it, and the position stays at the end.
    shows(&mut cx, window, &tr::audio::replay("tone.opus"));
    until(&mut cx, window, "tone.opus at its end", |window| {
        position(window, "tone.opus").value() == Some(&tr::audio::position("0:02", "0:02"))
    });
    save(&mut cx, window, &directory, "sound-ended");

    // Muted, the speaker hears nothing of it; unmuted at its level, it is heard again.
    // The sound is two seconds long, so nothing is saved while it plays.
    click_label(&mut cx, window, &tr::audio::mute_title("tone.opus"));
    shows(&mut cx, window, &tr::audio::unmute_title("tone.opus"));
    save(&mut cx, window, &directory, "sound-muted");
    click_label(&mut cx, window, &tr::audio::replay("tone.opus"));
    shows(&mut cx, window, &tr::audio::pause("tone.opus"));
    linger(&mut cx, window, Duration::from_millis(200));
    LOUDEST.store(0, Ordering::Relaxed);
    linger(&mut cx, window, Duration::from_millis(500));
    let muted = LOUDEST.load(Ordering::Relaxed) as f64 / 1000.;
    assert!(muted < HEARD / 5., "a muted player was heard at {muted}");
    click_label(&mut cx, window, &tr::audio::unmute_title("tone.opus"));
    LOUDEST.store(0, Ordering::Relaxed);
    until(&mut cx, window, "tone.opus heard again", |_| {
        LOUDEST.load(Ordering::Relaxed) as f64 / 1000. > HEARD
    });
    shows(&mut cx, window, &tr::audio::replay("tone.opus"));

    // The position by the keyboard: a tenth of a second a step in a sound under ten seconds,
    // the player moved there at once.
    cx.update_window(window, |_, window, cx| {
        let slider = position(window, "tone.opus");
        click(window, &slider, cx);
    })
    .unwrap();
    linger(&mut cx, window, Duration::from_millis(200));
    cx.update_window(window, |_, window, cx| window.press("home", cx))
        .unwrap();
    until(&mut cx, window, "tone.opus back at its start", |window| {
        position(window, "tone.opus").value() == Some(&tr::audio::position("0:00", "0:02"))
    });
    for _ in 0..10 {
        cx.update_window(window, |_, window, cx| window.press("right", cx))
            .unwrap();
    }
    until(&mut cx, window, "tone.opus a second in", |window| {
        position(window, "tone.opus").value() == Some(&tr::audio::position("0:01", "0:02"))
    });
    save(&mut cx, window, &directory, "sound-scrubbed");

    // A sound of unknown length cannot be scrubbed until it has played to its end; a covered
    // one is heard only as its cover; one that cannot be played is a file to save.
    let unknown = upload(
        &me,
        &io,
        fixture!("unknown-length.webm"),
        "unknown-length.webm",
        "audio/webm",
        json!({}),
    );
    let secret = upload(
        &me,
        &io,
        fixture!("tone.flac"),
        "secret.flac",
        "audio/flac",
        json!({ "spoiler": true }),
    );
    let broken = upload(
        &me,
        &io,
        b"not a sound at all".to_vec(),
        "broken.mp3",
        "audio/mpeg",
        json!({}),
    );
    post(&me, channel, "Odd sounds", &[unknown, secret, broken]);
    shows(&mut cx, window, &tr::audio::play("unknown-length.webm"));
    shows(&mut cx, window, &tr::reveal_spoiler_card());
    until(&mut cx, window, "broken.mp3 as a file", |window| {
        window.try_find_by_label("broken.mp3").is_some()
            && window
                .try_find_by_label(&tr::audio::play("broken.mp3"))
                .is_none()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            position(window, "unknown-length.webm").disabled(),
            Some(true),
            "a sound of unknown length is scrubbed"
        );
        assert!(
            window
                .try_find_by_label(&tr::audio::play("secret.flac"))
                .is_none(),
            "a covered sound is heard"
        );
    })
    .unwrap();
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "sounds-odd");
    click_label(&mut cx, window, &tr::audio::play("unknown-length.webm"));
    shows(&mut cx, window, &tr::audio::replay("unknown-length.webm"));
    until(
        &mut cx,
        window,
        "unknown-length.webm scrubbed once ended",
        |window| position(window, "unknown-length.webm").disabled() != Some(true),
    );
    click_label(&mut cx, window, &tr::reveal_spoiler_card());
    shows(&mut cx, window, &tr::audio::play("secret.flac"));
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "sounds-odd-revealed");

    // A video by its poster, then playing in the poster's room.
    if let Some(video) = video("640x360", 3) {
        let clip = upload(&me, &io, video, "clip.webm", "video/webm", json!({}));
        support::wait_for_previews(&me, &[clip]);
        post(&me, channel, "A clip", &[clip]);
        shows(&mut cx, window, &tr::play_video("clip.webm"));
        linger(&mut cx, window, Duration::from_secs(1));
        save(&mut cx, window, &directory, "video-poster");
        click_label(&mut cx, window, &tr::play_video("clip.webm"));
        shows(&mut cx, window, &tr::audio::pause("clip.webm"));
        linger(&mut cx, window, Duration::from_millis(800));
        save(&mut cx, window, &directory, "video-playing");
        shows(&mut cx, window, &tr::audio::replay("clip.webm"));
        save(&mut cx, window, &directory, "video-ended");
    }
    if let Some(video) = video("128x640", 30) {
        let clip = upload(&me, &io, video, "tall.webm", "video/webm", json!({}));
        support::wait_for_previews(&me, &[clip]);
        // More than the list shows at once, its foot in view.
        post(&me, channel, &"A tall clip\n".repeat(40), &[clip]);
        shows(&mut cx, window, &tr::play_video("tall.webm"));
        linger(&mut cx, window, Duration::from_secs(1));
        over_the_window(&mut cx, window, &directory);
    }

    #[cfg(target_os = "macos")]
    {
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../media/tests/fixtures/sync-h264.mp4"
        );
        let bytes = std::fs::read(fixture).expect("the media crate's H.264 fixture");
        let clip = upload(&me, &io, bytes, "sync-h264.mp4", "video/mp4", json!({}));
        support::wait_for_previews(&me, &[clip]);
        post(&me, channel, "An H.264 clip", &[clip]);
        shows(&mut cx, window, &tr::play_video("sync-h264.mp4"));
        click_label(&mut cx, window, &tr::play_video("sync-h264.mp4"));
        shows(&mut cx, window, &tr::audio::pause("sync-h264.mp4"));
        linger(&mut cx, window, Duration::from_millis(800));
        save(&mut cx, window, &directory, "h264-playing");
        shows(&mut cx, window, &tr::audio::replay("sync-h264.mp4"));
        save(&mut cx, window, &directory, "h264-ended");
    }

    // Right to left: the players mirrored, the replay arrow turning the other way, clockwise, as
    // it turns counter-clockwise left to right. A sound posted last, so that it is in view.
    let last = upload(
        &me,
        &io,
        fixture!("tone.opus"),
        "last.opus",
        "audio/ogg",
        json!({}),
    );
    post(&me, channel, "One more", &[last]);
    shows(&mut cx, window, &tr::audio::play("last.opus"));
    click_label(&mut cx, window, &tr::audio::play("last.opus"));
    shows(&mut cx, window, &tr::audio::replay("last.opus"));
    away(&mut cx, window);
    let turning = ink(&mut cx, window, &tr::audio::replay("last.opus"));
    right_to_left(&mut cx, window, &me);
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "sounds-rtl");
    let turned = ink(&mut cx, window, &tr::audio::replay("last.opus"));
    let unlike = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    // The arrow is no mirror of itself, so that turning it shows.
    assert!(
        unlike(&turning, &mirror(&turning)) >= 16,
        "the replay arrow reads alike both ways"
    );
    assert!(
        unlike(&turned, &mirror(&turning)) * 3 < unlike(&turned, &turning),
        "right to left, the replay arrow turns as it does left to right"
    );
}

/// Takes the pointer to the window's corner, away from any button, whose ground it lights.
fn away(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(point(px(2.), px(2.)), None, cx)
    })
    .unwrap();
    linger(cx, window, Duration::from_millis(300));
}

/// The cells a side of the grid [`ink`] reads a button by.
const GRID: usize = 16;

/// Which cells of a grid over the middle of the button labelled `label` are ink, drawn unlike its
/// ground (the colour most of the grid is), row by row.
fn ink(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> Vec<bool> {
    let (bounds, factor) = cx
        .update_window(window, |_, window, _| {
            (window.find_by_label(label).bounds(), window.scale_factor())
        })
        .unwrap();
    let image = cx.capture_screenshot(window).unwrap();
    let at = |share: f32, from: Pixels, across: Pixels| {
        (f32::from(from + across * (0.2 + 0.6 * share)) * factor) as u32
    };
    let cells = (0..GRID).map(|cell| (cell as f32 + 0.5) / GRID as f32);
    let drawn: Vec<[u8; 3]> = cells
        .clone()
        .flat_map(|y| cells.clone().map(move |x| (x, y)))
        .map(|(x, y)| {
            let [r, g, b, _] = image
                .get_pixel(
                    at(x, bounds.origin.x, bounds.size.width),
                    at(y, bounds.origin.y, bounds.size.height),
                )
                .0;
            [r, g, b]
        })
        .collect();
    let mut counts = std::collections::HashMap::new();
    for colour in &drawn {
        *counts.entry(*colour).or_insert(0) += 1;
    }
    let ground = counts
        .into_iter()
        .max_by_key(|(colour, count)| (*count, *colour))
        .unwrap()
        .0;
    drawn
        .iter()
        .map(|colour| {
            colour
                .iter()
                .zip(ground)
                .map(|(a, b)| a.abs_diff(b) as u32)
                .sum::<u32>()
                > 90
        })
        .collect()
}

/// What [`ink`] read, turned left for right.
fn mirror(ink: &[bool]) -> Vec<bool> {
    (0..ink.len())
        .map(|at| ink[at - at % GRID + (GRID - 1 - at % GRID)])
        .collect()
}

/// A sound player as wide as its name needs, from 24rem, up to the message's width: in a column
/// wide enough for each name, then in one too narrow for the longer two, whose names give way to
/// the controls beside them.
fn widths(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let names = [
        "tone.opus",
        "a-tone-heard-at-the-start-of-the-day.wav",
        "a-recording-whose-name-runs-on-well-past-the-room-a-player-is-given-in-a-message.wav",
        "another-recording-whose-name-runs-on-further-still-past-the-room-a-player-is-given-in-any-message.wav",
    ];
    let measured = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            (
                names.map(|name| {
                    support::drive::find_with_role(window, name, Role::Group)
                        .bounds()
                        .size
                        .width
                }),
                window.rem_size(),
            )
        })
        .unwrap()
    };
    cx.simulate_window_resize(window, size(px(1800.), px(720.)));
    linger(cx, window, Duration::from_millis(500));
    let ([short, middling, long, longer], rem) = measured(cx);
    assert!(
        (short - rem * 24.).abs() < px(1.),
        "a short name's player is {short} wide, not 24rem"
    );
    assert!(
        short < middling && middling < long && long < longer,
        "players {short}, {middling}, {long}, and {longer} wide do not grow with their names"
    );
    cx.simulate_window_resize(window, support::drive::WINDOW);
    linger(cx, window, Duration::from_millis(500));
    let (narrow, _) = measured(cx);
    assert!(
        (narrow[0] - short).abs() < px(1.),
        "{} wide in a narrower column",
        narrow[0]
    );
    assert!(
        (narrow[2] - narrow[3]).abs() < px(1.) && narrow[3] < longer,
        "the longer two are {} and {} wide, not the message's width",
        narrow[2],
        narrow[3]
    );
    cx.update_window(window, |_, window, _| {
        for name in names {
            let player = support::drive::find_with_role(window, name, Role::Group).bounds();
            for control in [tr::audio::mute_title(name), tr::audio::volume(name)] {
                let right = window.find_by_label(&control).bounds().right();
                assert!(
                    right <= player.right() + px(0.5),
                    "{control} lies outside its player"
                );
            }
        }
    })
    .unwrap();
}

/// Plays `tall.webm`, 64 pixels wide in its message, there, over the whole window, and there again,
/// never stopping or starting over.
fn over_the_window(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    let title = "tall.webm";
    let plays_on = |cx: &mut HeadlessAppContext, from: u32, what: &str| {
        let mut at = 0;
        until(cx, window, &format!("{what}, playing on"), |window| {
            at = seconds(window, title);
            at > from
        });
        assert!(
            at <= from + 3,
            "it went from {from} s to {at} s as it went {what}"
        );
        cx.update_window(window, |_, window, _| {
            let playing = window.find_all_by_label(&tr::audio::pause(title));
            assert_eq!(playing.len(), 1, "it stopped as it went {what}");
        })
        .unwrap();
        at
    };
    let width = cx
        .update_window(window, |_, window, _| {
            let poster = window.find_by_label(&tr::play_video(title));
            poster.bounds().size.width
        })
        .unwrap();
    assert!(width < px(70.), "the video is {width} wide");
    // The video above, which has ended, has a larger button of the same name.
    let button = |window: &Window| {
        let buttons = window.find_all_by_label(&tr::voice::full_screen());
        let mut narrow = buttons
            .into_iter()
            .filter(|button| button.bounds().size.width < px(28.));
        narrow.next()
    };
    click_label(cx, window, &tr::play_video(title));
    until(cx, window, "its full-screen button", |window| {
        button(window).is_some()
    });
    let at = plays_on(cx, 0, "in its message");
    save(cx, window, directory, "video-narrow");

    cx.update_window(window, |_, window, cx| {
        let button = button(window).unwrap();
        click(window, &button, cx);
    })
    .unwrap();
    shows(cx, window, &tr::voice::exit_full_screen());
    let at = plays_on(cx, at, "over the window");
    save(cx, window, directory, "video-full-screen");
    // Whole, as tall as the window and between bands of black.
    let shown = cx.capture_screenshot(window).expect("the window drawn");
    let (middle, height) = (shown.width() / 2, shown.height());
    let black = |x: u32| shown.get_pixel(x, height / 2).0[..3] == [0, 0, 0];
    let strip = height / 5;
    assert!(
        black(middle - strip * 3 / 4) && black(middle + strip * 3 / 4),
        "the video is not drawn whole"
    );
    assert!(
        (middle - strip / 2..middle + strip / 2).any(|x| !black(x)),
        "the video is not drawn"
    );
    cx.update_window(window, |_, window, _| {
        assert!(window.is_fullscreen(), "the window is not full screen");
        let overlay = window.find("video-full-screen").bounds();
        assert_eq!(overlay.size, window.viewport_size());
        for control in [tr::audio::mute_title(title), tr::audio::volume(title)] {
            assert!(
                !window.find_all_by_label(&control).is_empty(),
                "{control} is not there full screen"
            );
        }
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    until(cx, window, "its full-screen button again", |window| {
        button(window).is_some()
    });
    plays_on(cx, at, "back in its message");
    cx.update_window(window, |_, window, _| {
        assert!(!window.is_fullscreen(), "the window stayed full screen");
        let button = button(window).unwrap();
        assert_eq!(button.focused(), Some(true), "the button lost the keyboard");
    })
    .unwrap();

    // By a double click on the picture, with focus elsewhere: the list stays as it was.
    click_box(cx, window, "general");
    let before = cx
        .update_window(window, |_, window, cx| {
            let before = button(window).unwrap().bounds();
            let picture = before.center() - point(px(0.), px(100.));
            double_click_at(window, picture, cx);
            before
        })
        .unwrap();
    shows(cx, window, &tr::voice::exit_full_screen());
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    until(cx, window, "its full-screen button once more", |window| {
        button(window).is_some()
    });
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        let after = button(window).unwrap().bounds();
        assert_eq!(before, after, "the list moved");
    })
    .unwrap();
    click_label(cx, window, &tr::audio::pause(title));
}

/// How far into the file the player of `title` says it is, in whole seconds.
fn seconds(window: &Window, title: &str) -> u32 {
    let read = position(window, title).value().map(str::to_owned);
    let read = read.expect("the position is read out");
    let elapsed = read.split(' ').next().unwrap();
    let (minutes, seconds) = elapsed.split_once(':').expect("a clock's time");
    minutes.parse::<u32>().unwrap() * 60 + seconds.parse::<u32>().unwrap()
}

/// The position slider of the player of `title`.
fn position(window: &Window, title: &str) -> gpui_kit::test::ElementSnapshot {
    window.find_by_label(&tr::audio::seek(title))
}

/// Writes the mirrored pseudo-locale as the reader's language, and waits for the layout to turn.
fn right_to_left(cx: &mut HeadlessAppContext, window: AnyWindowHandle, me: &Client) {
    block_on(me.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[AccountValue::new(
            &LANGUAGE,
            &MIRRORED.to_owned(),
        )])),
    )))
    .expect("writing the language");
    let started = Instant::now();
    while !cx.update(|cx| LayoutDirection::global(cx).is_rtl()) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the layout never turned right to left"
        );
        linger(cx, window, Duration::from_millis(50));
    }
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Makes a community of the reader's own, returning the text channel it starts with.
fn community(me: &Client) -> ChannelId {
    let name = format!("Media {}", fastrand::u16(..));
    let community = block_on(me.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": name })),
    )))
    .expect("making the community")
    .record;
    support::default_channel(&community)
}

/// Sends `content` with `attachments`, waiting out a message held for its previews.
fn post(me: &Client, channel: ChannelId, content: &str, attachments: &[AttachmentId]) {
    let posted = block_on(me.call(operations::create_message(
        &channel,
        &request(json!({ "content": content, "attachments": attachments })),
    )))
    .expect("posting");
    if let CreateMessageAnswer::Status202(held) = posted {
        panic!("{content:?} was held: {held:?}");
    }
}

/// Where the screens go, and the screen of a drive that is stuck.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app until something labelled `label` is drawn.
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    until(cx, window, &format!("{label:?} drawn"), |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

/// Runs the app until `done` holds, saving the screen and naming what it holds when it does not
/// within half a minute.
fn until(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    let mut held = false;
    settle(cx, window, |window| {
        held = done(window);
        held || started.elapsed() > Duration::from_secs(30)
    });
    if !held {
        save(cx, window, SCREENS.get().unwrap(), "stuck");
        cx.update_window(window, |_, window, _| {
            for element in window.elements() {
                if let Some(label) = element.label() {
                    println!("{:?} {label:?} {:?}", element.role(), element.value());
                }
            }
        })
        .unwrap();
        panic!("waited in vain for {what}");
    }
}

/// `seconds` of a test pattern of `size` with a tone as VP9 and Opus in WebM, where `ffmpeg` is on
/// `PATH`.
fn video(size: &str, seconds: u32) -> Option<Vec<u8>> {
    let made = SCREENS
        .get()
        .unwrap()
        .join(format!("clip-{}.webm", fastrand::u32(..)));
    let status = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-f", "lavfi", "-i"])
        .arg(format!("testsrc=duration={seconds}:size={size}:rate=25"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args(["-c:v", "libvpx-vp9", "-b:v", "500k", "-c:a", "libopus"])
        .args(["-pix_fmt", "yuv420p", "-y"])
        .arg(&made)
        .status()
        .is_ok_and(|status| status.success());
    let video = status.then(|| std::fs::read(&made).ok()).flatten();
    let _ = std::fs::remove_file(&made);
    if video.is_none() {
        println!("no video: ffmpeg made none");
    }
    video
}
