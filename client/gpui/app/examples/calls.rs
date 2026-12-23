//! Drives calls headlessly against a running deployment and its voice server, saving a PNG of each
//! state: `cargo run -p aspen_gpui --example calls -- http://127.0.0.1:19540 <directory>`. Two
//! accounts share a community with a voice channel. The second joins its call first from a call
//! engine of its own, speaking a tone; the first, in the app, sees them listed under the channel
//! and speaking, joins by pressing the channel, and the two must hear each other's tones (each
//! side's played level, measured rather than played), see each other, mute and deafen, and set the
//! other's volume and mute them for themself, from a right click on their row or the dots on their
//! row and tile. Then video: the other sends a camera, whose picture the app draws in their tile
//! and makes full screen and back; the app turns its camera on, which shows in its own tile and
//! whose frames the other counts as they arrive, its arrow lists a camera plugged in while it is
//! open, and choosing another camera there keeps the other receiving on the same video without the
//! camera ever stopping (its track replaced, with no new offer); and the app shares a screen from
//! the channel's header, which shows above the tiles and whose frames the other counts too, makes
//! it full screen by a double click and by F and back the same ways, and stops it from the call
//! bar; then shares again through the app's own picker, which it first declines by Escape. The
//! microphone's arrow and Settings offer the devices and volumes. The other leaves, which the app
//! must play the call's leaving sound for (`voice_client::sounds`). On Linux a third account then
//! joins from an engine offering H.264 alone, so its camera reaches the app as H.264, which the
//! app must decode through OpenH264 and draw in its tile: the system's package where this machine
//! has one at a path the app looks in, else Cisco's build where `ASPEN_OPENH264` names a copy.
//! Then the first leaves. The app's calls speak a tone (`CallAudio`), send a pattern as their
//! camera (`CallCamera`) and screen (`CallScreen`), list screens and windows of the driver's own in
//! their picker (`CallSources`), and list cameras of the driver's own (`CallDevices`), so the
//! machine's microphone, cameras, and screen are never opened. The deployment must allow
//! registration without an invite. A development build only, since the address is plain HTTP at
//! this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_client_webrtc::Device;
use aspen_client_webrtc::{Audio, CameraChoice, PlayedLevel, ScreenChoice, VideoWatch};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::live::{
    CallAudio, CallCamera, CallDevices, CallScreen, CallSources, Devices,
};
use aspen_gpui::calls::source_picker;
use aspen_gpui::settings::Section;
use aspen_wire::ChannelId;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::drive::{
    chosen, click_label, click_within, double_click, in_scope, linger, lists, open_channel, press,
    save, settle, settle_on, show_section, shows_within, sign_in, sign_in_at, within,
};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};
use voice_protocol::signal::{MediaSource, WatchedVideo};

/// A played level at or above this is the other side's tone; silence measures 0.
const HEARD: f64 = 0.05;
/// The most a silenced side may play.
const QUIET: f64 = 0.01;
/// How long a side silenced at its sender is let play what was already on its way, and what the
/// receiver's loss concealment makes of the gap, before it is listened to.
const DRAIN: Duration = Duration::from_millis(1000);
/// How long a silenced side is listened to.
const SILENCE: Duration = Duration::from_millis(1500);

/// How many frames of a video the far side must receive, a second's worth of the pattern's 30 a
/// second.
const FRAMES: usize = 30;

/// A window too narrow for the channel list beside a channel (`medium_screen`), so one pane
/// shows at a time.
const NARROW: Size<Pixels> = size(px(600.), px(720.));

/// The loudest a side has played.
#[derive(Default)]
struct Loudest(Mutex<f64>);

impl Loudest {
    fn sink(self: &Arc<Self>) -> PlayedLevel {
        let loudest = Arc::clone(self);
        Arc::new(move |level| {
            let mut held = loudest.0.lock().unwrap();
            *held = held.max(level);
        })
    }

    fn get(&self) -> f64 {
        *self.0.lock().unwrap()
    }

    fn reset(&self) {
        *self.0.lock().unwrap() = 0.;
    }
}

/// The second account's engine's latest snapshot, and, while `watching_camera` is set, whether
/// any snapshot since showed the app's user sending no camera.
#[derive(Default)]
struct Latest(Mutex<CallState>, CameraGap);

#[derive(Default)]
struct CameraGap {
    watching_camera: AtomicBool,
    camera_stopped: AtomicBool,
}

impl CallObserver for Latest {
    fn state_changed(&self, state: &CallState) {
        if self.1.watching_camera.load(Ordering::Relaxed)
            && !state.participants.first().is_some_and(|app_user| {
                app_user
                    .sources
                    .iter()
                    .any(|sent| sent.source == MediaSource::Camera)
            })
        {
            self.1.camera_stopped.store(true, Ordering::Relaxed);
        }
        *self.0.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

/// Has the second account's engine watch the app user's `source` and counts its frames as they
/// arrive, once the voice server has given it a section for them. The frames are counted while
/// the watch is held.
fn count_frames(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    engine: &CallEngine,
    state: &Latest,
    source: MediaSource,
) -> (Option<VideoWatch>, Arc<AtomicUsize>) {
    let user = state.0.lock().unwrap().participants[0].user;
    engine
        .engine()
        .set_watched(vec![WatchedVideo { user, source }]);
    let mut track = None;
    settle(cx, window, |_| {
        track = state
            .0
            .lock()
            .unwrap()
            .videos
            .iter()
            .find(|video| video.user == user && video.source == source)
            .map(|video| video.track.clone());
        track.is_some()
    });
    let frames = Arc::new(AtomicUsize::new(0));
    let counted = frames.clone();
    let watch = engine.webrtc().watch(
        &track.unwrap(),
        false,
        None,
        Box::new(move |_| {
            counted.fetch_add(1, Ordering::Relaxed);
        }),
    );
    assert!(watch.is_some(), "the received track is not held");
    (watch, frames)
}

/// Checks `name`'s camera tile, the pattern's 1920×1080 drawn whole at its own shape: four avatar
/// tiles and their gaps wide (836), or the row's width where that is narrower, and no taller than
/// 70% of the window, with `name` under the picture rather than over it.
fn camera_tile_shaped(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    cx.update_window(window, |_, window, _| {
        let row = window.find("voice-tiles").bounds();
        let picture = in_scope(window, "voice-tiles", &tr::voice::users_camera(name))
            .expect("the camera's picture")
            .bounds();
        let tile = window
            .find_all_by_label(name)
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::ListItem) && within(element, "voice-tiles")
            })
            .expect("the camera's tile")
            .bounds();
        let wide = px(836.)
            .min(row.size.width)
            .min(window.viewport_size().height * 0.7 * 16. / 9.);
        // Inside the picture's 2-pixel border.
        let inner = wide - px(4.);
        assert!(
            (picture.size.width - inner).abs() <= px(1.)
                && (picture.size.height - (wide * 9. / 16. - px(4.))).abs() <= px(1.),
            "the camera is drawn {:?} in a row {:?} wide, not {inner:?} at 16:9",
            picture.size,
            row.size.width
        );
        assert!(
            tile.bottom() > picture.bottom() + px(8.),
            "the name is not under the picture: the tile ends at {:?}, the picture at {:?}",
            tile.bottom(),
            picture.bottom()
        );
    })
    .unwrap();
}

/// Checks that while `name` speaks, their camera tile wears a ring as the TypeScript client's does
/// (`ring-4 ring-offset-2`): 4 pixels wide, 2 outside the picture's frame, so around and not over
/// the picture, drawn in the online colour.
fn camera_ringed(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    let speaking = tr::voice::speaking(name);
    settle(cx, window, |window| {
        in_scope(window, "voice-tiles", &tr::voice::users_camera(name))
            .is_some_and(|picture| picture.description() == Some(speaking.as_str()))
    });
    // The ring fades in (`transition-shadow`).
    linger(cx, window, Duration::from_millis(500));
    let (picture, ring, scale, online) = cx
        .update_window(window, |_, window, cx| {
            let picture = in_scope(window, "voice-tiles", &tr::voice::users_camera(name))
                .expect("the camera's picture");
            let Some(ElementId::Name(id)) = picture.path().last() else {
                panic!("the camera's picture has no name of its own");
            };
            let user = id
                .strip_prefix("voice-camera-")
                .expect("the camera's picture is voice-camera-{user}");
            let ring = window.find(format!("voice-camera-ring-{user}")).bounds();
            (
                picture.bounds(),
                ring,
                window.scale_factor(),
                aspen_gpui::calls::participants::speaking_color(cx),
            )
        })
        .unwrap();
    // The picture is inside its frame's 2-pixel border; the ring 2 pixels outside the frame.
    let outside = px(2. + 2. + 4.);
    for (side, ring, picture) in [
        ("left", ring.left(), picture.left() - outside),
        ("top", ring.top(), picture.top() - outside),
        ("right", ring.right(), picture.right() + outside),
        ("bottom", ring.bottom(), picture.bottom() + outside),
    ] {
        assert!(
            (ring - picture).abs() <= px(0.5),
            "the speaking ring's {side} is at {ring:?}, not {picture:?}, 2 outside the frame"
        );
    }
    let shot = cx.capture_screenshot(window).unwrap();
    let online = [online.r, online.g, online.b].map(|c| c * 255.);
    // Halfway down the ring's left band, 2 pixels into its 4.
    let (x, y) = (
        (f32::from(ring.left() + px(2.)) * scale) as u32,
        (f32::from(ring.center().y) * scale) as u32,
    );
    let pixel = shot.get_pixel(x, y).0;
    assert!(
        (0..3).all(|c| (f32::from(pixel[c]) - online[c]).abs() <= 24.),
        "the speaking ring is drawn {pixel:?} outside the camera, not the online colour {online:?}"
    );
}

/// Checks that while `name` speaks their tile rings their avatar, 4 pixels wide and 2 from it
/// (`TileAvatar`'s `ring-4 ring-offset-2`), and not the whole tile.
fn speaking_tile_ringed(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    settle(cx, window, |window| {
        in_scope(window, "voice-tiles", &tr::voice::speaking(name)).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let ring = in_scope(window, "voice-tiles", &tr::voice::speaking(name))
            .expect("the speaking ring")
            .bounds();
        let tile = window
            .find_all_by_label(name)
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::ListItem) && within(element, "voice-tiles")
            })
            .expect("the speaker's tile")
            .bounds();
        // A large avatar is 48 pixels across.
        let ringed = px(48. + 2. * (4. + 2.));
        assert!(
            (ring.size.width - ringed).abs() <= px(0.5)
                && (ring.size.height - ringed).abs() <= px(0.5),
            "the speaking ring is {:?}, not {ringed:?} about the avatar",
            ring.size
        );
        assert!(
            ring.size.width < tile.size.width && ring.size.height < tile.size.height,
            "the ring {ring:?} is not within the tile {tile:?}"
        );
    })
    .unwrap();
}

/// Where one pane shows at a time, the channel list holding the call bar is not beside the call,
/// so the bar shows under the call from the moment the channel is pressed, and the call screen
/// leaves Leave Call to it: `name` joins Lounge in a window of their own too narrow for both.
fn one_pane(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    channel: ChannelId,
    screens: &Path,
) {
    let narrow = sign_in_at(cx, io, origin, name, NARROW);
    settle_on(
        cx,
        narrow,
        "the channel list or the way back to it",
        |window| {
            lists(window, channel) || window.try_find_by_label(&tr::back_to_channels()).is_some()
        },
    );
    let at_a_channel = cx
        .update_window(narrow, |_, window, _| !lists(window, channel))
        .unwrap();
    if at_a_channel {
        click_label(cx, narrow, &tr::back_to_channels());
    }
    open_channel(cx, narrow, channel);
    settle_on(cx, narrow, "the call bar under the call", |window| {
        in_scope(window, "main", &tr::voice::call_bar_label()).is_some()
    });
    shows(cx, narrow, &tr::voice::connected());
    cx.update_window(narrow, |_, window, _| {
        assert!(
            window
                .try_find_by_label(&tr::voice::leave_call_button())
                .is_none(),
            "the call screen offers Leave Call beside the call bar's"
        );
    })
    .unwrap();
    save(cx, narrow, screens, "11-one-pane");
    click_label(cx, narrow, &tr::voice::leave());
    gone(cx, narrow, &tr::voice::call_bar_label());
}

/// A camera the drivers' device list holds (`CallDevices`): the pattern stands in for each.
fn camera(index: u16, name: &str) -> Device {
    Device {
        index,
        name: name.to_owned(),
        id: format!("pattern-{index}"),
    }
}

/// Presses `name` in the sidebar's list of who is in the call, at the middle of their name, and
/// checks their card opens at the end of their row, centred on it
/// (`support::drive::assert_beside`), as `ProfilePopover`'s `placement="end"` does; pressing the
/// name again closes the card rather than opening it again. It is left open.
fn card_beside_row(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    let label = tr::profile::show(name);
    let card = tr::profile::card_label(name);
    let press_name = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            let person = window.within(SIDEBAR).find_by_label(&label);
            let path = person.path();
            let row = window
                .elements()
                .into_iter()
                .find(|element| element.path() == &path[..path.len() - 1])
                .expect("the person's row")
                .bounds();
            let at = person.bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
            row
        })
        .unwrap()
    };
    press_name(cx);
    shows(cx, window, &card);
    press_name(cx);
    settle_on(cx, window, "the card closing on a second press", |window| {
        window.try_find_by_label(&card).is_none()
    });
    linger(cx, window, Duration::from_millis(500));
    assert!(
        cx.update_window(window, |_, window, _| window
            .try_find_by_label(&card)
            .is_none())
            .unwrap(),
        "the second press opened the card again"
    );
    let row = press_name(cx);
    shows(cx, window, &card);
    cx.update_window(window, |_, window, cx| {
        support::drive::assert_beside(window, row, support::drive::Beside::End, cx);
    })
    .unwrap();
}

/// Right-clicks the element labelled `label` in the sidebar.
fn right_click_in_sidebar(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let center = window
            .within(SIDEBAR)
            .find_by_label(label)
            .bounds()
            .center();
        window.pointer_move(center, None, cx);
        window.pointer_down(center, MouseButton::Right, cx);
        window.pointer_up(center, MouseButton::Right, cx);
    })
    .unwrap();
}

/// The app's own picker, which a system without one of its own opens (macOS 12 and 13), forced
/// with sources of the driver's (`CallSources`) so nothing is captured: it lists the screens,
/// named by their place, and the window, by its name; Escape closes it and shares nothing, with
/// no failure shown; and a tile shares that source, here the pattern.
fn own_picker(cx: &mut HeadlessAppContext, window: AnyWindowHandle, screens: &Path) {
    cx.update(|cx| {
        cx.remove_global::<CallScreen>();
        cx.set_global(CallSources(source_picker::fake_sources()));
    });
    let window_name = "Notes — Shopping list";
    click_within(cx, window, "voice-share", &tr::voice::share_screen());
    shows(cx, window, &tr::voice::pick_source_heading());
    shows(cx, window, &tr::voice::pick_screen_number("1".to_owned()));
    shows(cx, window, &tr::voice::pick_screen_number("2".to_owned()));
    shows(cx, window, window_name);
    for place in ["voice-share", "call-bar"] {
        shows_within(cx, window, place, &tr::voice::choosing_share());
    }
    save(cx, window, screens, "09-source-picker");

    press(cx, window, "escape");
    gone(cx, window, &tr::voice::pick_source_heading());
    linger(cx, window, Duration::from_millis(300));
    shows_within(cx, window, "voice-share", &tr::voice::share_screen());
    gone(cx, window, &tr::voice::share_failed());
    gone(cx, window, &tr::voice::share_unsupported());

    click_within(cx, window, "voice-share", &tr::voice::share_screen());
    shows(cx, window, window_name);
    click_label(cx, window, window_name);
    gone(cx, window, &tr::voice::pick_source_heading());
    shows_within(cx, window, "voice-share", &tr::voice::stop_sharing());
    shows(cx, window, &tr::voice::your_screen());
    click_within(cx, window, "call-bar", &tr::voice::stop_sharing());
    shows_within(cx, window, "voice-share", &tr::voice::share_screen());
    gone(cx, window, &tr::voice::your_screen());
    cx.update(|cx| {
        cx.remove_global::<CallSources>();
        cx.set_global(CallScreen(ScreenChoice::Pattern));
    });
    println!("the app's own picker lists, declines, and shares");
}

fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, label, |window| {
        window.try_find_by_label(label).is_some()
    });
}

fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.try_find_by_label(label).is_none()
    });
}

/// The sidebar, where the people in a call are listed under its channel. A person's name and
/// marks show on the call's screen too, and their name in the conversation's join notices.
const SIDEBAR: &str = "sidebar";

fn sidebar_shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.within(SIDEBAR).try_find_by_label(label).is_some()
    });
}

fn sidebar_gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.within(SIDEBAR).try_find_by_label(label).is_none()
    });
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    std::fs::create_dir_all(&screens).unwrap();
    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let channel = support::voice_community(&io, &origin, &first, &second);

    let mut cx = support::drive::app();
    #[cfg(target_os = "linux")]
    h264::install(&mut cx, &io, &screens);
    let listed = Arc::new(Mutex::new(Devices {
        cameras: vec![camera(0, "Pattern one"), camera(1, "Pattern two")],
        ..Devices::default()
    }));
    let app_heard = Arc::new(Loudest::default());
    let app_cues = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: app_heard.sink(),
            cues: app_cues.sink(),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
        cx.set_global(CallScreen(ScreenChoice::Pattern));
        cx.set_global(CallDevices(listed.clone()));
    });
    let window = sign_in(&mut cx, &io, &origin, &first);
    settle_on(&mut cx, window, "Lounge's row", |window| {
        lists(window, channel)
    });
    save(&mut cx, window, &screens, "01-voice-channel");

    // The second account joins first, from an engine of its own, speaking a tone.
    let other = support::signed_in(&io, &origin, &second);
    let other_heard = Arc::new(Loudest::default());
    let other_state = Arc::new(Latest::default());
    let (other_engine, answering) = CallEngine::start(
        &io,
        &other,
        Audio::Tone {
            hz: 660.,
            played: other_heard.sink(),
            cues: Arc::new(|_| {}),
        },
        other_state.clone(),
    )
    .expect("the second account's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
    other_engine.join(channel);
    sidebar_shows(&mut cx, window, &tr::profile::show(&second));
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&second));
    save(&mut cx, window, &screens, "02-someone-speaking");

    // Pressing the channel joins its call and shows its screen.
    open_channel(&mut cx, window, channel);
    shows(&mut cx, window, &tr::voice::connected());
    // Connecting plays the call's joining sound.
    settle(&mut cx, window, |_| app_cues.get() >= HEARD);
    println!("the app played its joining at {:.3}", app_cues.get());
    shows(&mut cx, window, &tr::voice::leave_call_button());
    settle(&mut cx, window, |_| {
        app_heard.get() >= HEARD && other_heard.get() >= HEARD
    });
    println!(
        "the app played the other's tone at {:.3}, the other played the app's at {:.3}",
        app_heard.get(),
        other_heard.get()
    );
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&first));
    speaking_tile_ringed(&mut cx, window, &second);
    {
        let seen = other_state.0.lock().unwrap();
        assert_eq!(seen.status, CallStatus::Connected);
        assert_eq!(seen.participants.len(), 1, "the other sees the app's user");
    }
    save(&mut cx, window, &screens, "03-in-the-call");

    // A person's card opens beside their whole row, wherever on it they were pressed.
    card_beside_row(&mut cx, window, &second);
    save(&mut cx, window, &screens, "03-profile-card");
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::profile::card_label(&second));

    // The microphone's arrow offers its choice and how loud it is sent, as Settings does.
    click_label(&mut cx, window, &tr::voice::microphone_options());
    shows(&mut cx, window, &tr::voice::input_volume());
    shows(&mut cx, window, &tr::settings::system_default());
    save(&mut cx, window, &screens, "04-microphone-options");
    click_label(&mut cx, window, &tr::settings::system_default());
    gone(&mut cx, window, &tr::voice::input_volume());
    click_label(&mut cx, window, &tr::settings::title());
    show_section(&mut cx, window, Section::Audio);
    let speaker = tr::settings::speaker();
    chosen(&mut cx, window, &speaker, &tr::settings::system_default());
    shows(&mut cx, window, &tr::voice::output_volume());
    save(&mut cx, window, &screens, "04-audio-settings");
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::voice::output_volume());

    // Muting shows at once, and the server's word reaches the list.
    click_label(&mut cx, window, &tr::voice::mute());
    shows(&mut cx, window, &tr::voice::unmute());
    sidebar_shows(&mut cx, window, &tr::voice::muted_mark());
    settle(&mut cx, window, |_| {
        other_state.0.lock().unwrap().participants[0].muted
    });
    linger(&mut cx, window, DRAIN);
    other_heard.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        other_heard.get() < QUIET,
        "the app's user is heard at {:.3} muted",
        other_heard.get()
    );
    click_label(&mut cx, window, &tr::voice::deafen());
    shows(&mut cx, window, &tr::voice::undeafen());
    sidebar_shows(&mut cx, window, &tr::voice::deafened_mark());
    save(&mut cx, window, &screens, "05-muted-and-deafened");
    click_label(&mut cx, window, &tr::voice::undeafen());
    shows(&mut cx, window, &tr::voice::deafen());
    click_label(&mut cx, window, &tr::voice::unmute());
    shows(&mut cx, window, &tr::voice::mute());
    sidebar_gone(&mut cx, window, &tr::voice::muted_mark());
    // Each still speaks to the server while hearing the other.
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&first));
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&second));

    // The other's menu: their volume, and muting them for this user alone.
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(&second));
    shows(&mut cx, window, &tr::voice::mute_for_me());
    save(&mut cx, window, &screens, "06-participant-menu");
    click_label(&mut cx, window, &tr::voice::mute_for_me());
    sidebar_shows(&mut cx, window, &tr::voice::muted_for_you_mark());
    save(&mut cx, window, &screens, "07-muted-for-me");
    // Muted for this user, the other plays at nothing here, and again once unmuted.
    app_heard.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        app_heard.get() < QUIET,
        "the other still plays at {:.3} muted for this user",
        app_heard.get()
    );
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(&second));
    click_label(&mut cx, window, &tr::voice::unmute_for_me());
    sidebar_gone(&mut cx, window, &tr::voice::muted_for_you_mark());
    // The same menu opens from the dots on the other's sidebar row and on their tile; the user
    // has none of their own.
    let actions = tr::voice::participant_actions(&second);
    for scope in [SIDEBAR, "voice-tiles"] {
        click_within(&mut cx, window, scope, &actions);
        shows(&mut cx, window, &tr::voice::mute_for_me());
        press(&mut cx, window, "escape");
        gone(&mut cx, window, &tr::voice::mute_for_me());
    }
    assert!(
        cx.update_window(window, |_, window, _| window
            .try_find_by_label(&tr::voice::participant_actions(&first))
            .is_none())
            .unwrap(),
        "the user's own row and tile have no dots"
    );
    settle(&mut cx, window, |_| app_heard.get() >= HEARD);

    // The other's camera shows in their tile, in place of their avatar.
    other_engine
        .start_camera(&CameraChoice::Pattern, false)
        .expect("the pattern opens");
    shows(&mut cx, window, &tr::voice::users_camera(&second));
    camera_ringed(&mut cx, window, &second);
    save(&mut cx, window, &screens, "07-their-camera");
    // Their tile's button makes the picture full screen, which Escape, F, and the button in its
    // corner each leave.
    for leave in [Some("escape"), Some("f"), None] {
        click_label(&mut cx, window, &tr::voice::full_screen());
        shows(&mut cx, window, &tr::voice::exit_full_screen());
        if leave.is_none() {
            save(&mut cx, window, &screens, "07-full-screen");
        }
        match leave {
            Some(key) => press(&mut cx, window, key),
            None => click_label(&mut cx, window, &tr::voice::exit_full_screen()),
        }
        gone(&mut cx, window, &tr::voice::exit_full_screen());
    }
    // The app's camera and screen, each counted at the other while its watch is held, within
    // this block.
    {
        // The app's camera shows in its own tile, and reaches the other.
        click_label(&mut cx, window, &tr::voice::camera_on());
        shows(&mut cx, window, &tr::voice::camera_off());
        shows(&mut cx, window, &tr::voice::users_camera(&first));
        camera_tile_shaped(&mut cx, window, &first);
        let (_camera_watch, camera_frames) = count_frames(
            &mut cx,
            window,
            &other_engine,
            &other_state,
            MediaSource::Camera,
        );
        settle(&mut cx, window, |_| {
            camera_frames.load(Ordering::Relaxed) >= FRAMES
        });
        println!(
            "the other received {} frames of the app's camera",
            camera_frames.load(Ordering::Relaxed)
        );
        save(&mut cx, window, &screens, "08-cameras");

        // The camera's arrow lists the cameras, and one plugged in while it is open joins the
        // list there.
        click_label(&mut cx, window, &tr::voice::camera_options());
        shows(&mut cx, window, "Pattern two");
        listed
            .lock()
            .unwrap()
            .cameras
            .push(camera(2, "Pattern three"));
        // The devices are read again on the executor's clock, which stands still here.
        for _ in 0..5 {
            cx.advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
        shows(&mut cx, window, "Pattern three");
        save(&mut cx, window, &screens, "08-camera-plugged-in");

        // Choosing another camera while it is sent replaces its track on the same sender, with
        // no new offer: the other keeps receiving it on the video it already watches, and never
        // sees the camera stop.
        other_state.1.watching_camera.store(true, Ordering::Relaxed);
        click_label(&mut cx, window, "Pattern two");
        camera_frames.store(0, Ordering::Relaxed);
        settle_on(&mut cx, window, "the swapped camera's frames", |_| {
            camera_frames.load(Ordering::Relaxed) >= FRAMES
        });
        other_state
            .1
            .watching_camera
            .store(false, Ordering::Relaxed);
        assert!(
            !other_state.1.camera_stopped.load(Ordering::Relaxed),
            "the other saw the app's camera stop as it moved to another"
        );
        shows(&mut cx, window, &tr::voice::camera_off());
        println!(
            "the other received {} frames of the camera chosen anew",
            camera_frames.load(Ordering::Relaxed)
        );

        // A screen shared from the voice channel's header shows above the tiles, and reaches
        // the other; the call bar's control and the header's both say so.
        click_within(&mut cx, window, "voice-share", &tr::voice::share_screen());
        shows_within(&mut cx, window, "voice-share", &tr::voice::stop_sharing());
        shows_within(&mut cx, window, "call-bar", &tr::voice::stop_sharing());
        shows(&mut cx, window, &tr::voice::your_screen());
        let (_screen_watch, screen_frames) = count_frames(
            &mut cx,
            window,
            &other_engine,
            &other_state,
            MediaSource::Screen,
        );
        settle(&mut cx, window, |_| {
            screen_frames.load(Ordering::Relaxed) >= FRAMES
        });
        println!(
            "the other received {} frames of the app's screen",
            screen_frames.load(Ordering::Relaxed)
        );
        save(&mut cx, window, &screens, "09-sharing");

        // The large screen goes full screen by a double click, which leaves it too, and by F,
        // which the double click's focus on the picture lets reach the voice screen.
        cx.update_window(window, |_, window, cx| {
            let picture = in_scope(window, "voice-screens", &tr::voice::your_screen())
                .expect("the large screen");
            double_click(window, &picture, cx);
        })
        .unwrap();
        shows(&mut cx, window, &tr::voice::exit_full_screen());
        cx.update_window(window, |_, window, cx| {
            let overlay = in_scope(window, "call-full-screen", &tr::voice::your_screen())
                .expect("the full screen picture");
            double_click(window, &overlay, cx);
        })
        .unwrap();
        gone(&mut cx, window, &tr::voice::exit_full_screen());
        press(&mut cx, window, "f");
        shows(&mut cx, window, &tr::voice::exit_full_screen());
        press(&mut cx, window, "f");
        gone(&mut cx, window, &tr::voice::exit_full_screen());
    }

    // Stopping each takes its picture away, here and at the other.
    click_within(&mut cx, window, "call-bar", &tr::voice::stop_sharing());
    shows_within(&mut cx, window, "voice-share", &tr::voice::share_screen());
    shows_within(&mut cx, window, "call-bar", &tr::voice::share_screen());
    gone(&mut cx, window, &tr::voice::your_screen());
    own_picker(&mut cx, window, &screens);
    click_label(&mut cx, window, &tr::voice::camera_off());
    shows(&mut cx, window, &tr::voice::camera_on());
    gone(&mut cx, window, &tr::voice::users_camera(&first));
    other_engine.stop_camera();
    gone(&mut cx, window, &tr::voice::users_camera(&second));
    settle(&mut cx, window, |_| {
        other_state.0.lock().unwrap().participants[0]
            .sources
            .iter()
            .all(|sent| sent.source == MediaSource::Microphone)
    });

    // The other leaving plays the call's leaving sound here.
    app_cues.reset();
    other_engine.leave();
    sidebar_gone(&mut cx, window, &tr::profile::show(&second));
    settle(&mut cx, window, |_| app_cues.get() >= HEARD);
    println!("the app played the other leaving at {:.3}", app_cues.get());
    drop(other_engine);

    #[cfg(target_os = "linux")]
    h264::camera_drawn(&mut cx, window, &io, &origin, &first, channel, &screens);

    // Leaving takes the call bar away and the user out of the list, and its sound is played
    // after the call's own playout has stopped.
    app_cues.reset();
    click_label(&mut cx, window, &tr::voice::leave());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    settle(&mut cx, window, |_| app_cues.get() >= HEARD);
    println!("the app played its leaving at {:.3}", app_cues.get());
    sidebar_gone(&mut cx, window, &tr::profile::show(&first));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &screens, "10-left");

    #[cfg(target_os = "linux")]
    h264::notice_without_library(&mut cx, window, &io, &origin, &first, channel, &screens);

    one_pane(&mut cx, &io, &origin, &first, channel, &screens);
    println!("calls driver passed");
}

/// H.264 in a call on Linux, through the OpenH264 the app is given.
#[cfg(target_os = "linux")]
mod h264 {
    use super::{
        Latest, click_label, gone, open_channel, settle, shows, sidebar_gone, sidebar_shows,
    };
    use crate::support::{self, drive::save};
    use aspen_client_api::operations;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::MemoryStorage;
    use aspen_client_io::Io;
    use aspen_client_media::openh264::{CISCO_FILE, Found, RELEASE};
    use aspen_client_webrtc::{Audio, CameraChoice, H264Library, VideoCodecs, WebRtc};
    use aspen_gpui::calls::engine::{self, CallEngine};
    use aspen_gpui::h264::{self as app_h264, Setup};
    use aspen_wire::ChannelId;
    use futures::executor::block_on;
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::*;
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use voice_client::state::CallStatus;

    /// Looks for OpenH264 as the app does on this machine, with Cisco's build kept in the drive's
    /// directory where `ASPEN_OPENH264` names a copy, and fails where neither is there.
    pub fn install(cx: &mut HeadlessAppContext, io: &Io, screens: &Path) {
        let dir = screens.join("openh264");
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(copy) = std::env::var_os("ASPEN_OPENH264").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(&copy, dir.join(CISCO_FILE)).expect("copying Cisco's build");
        }
        // Cisco's release is offered, as on an install, so a call without a library offers it;
        // the driver never presses the offer.
        let setup = Setup {
            system_root: PathBuf::from("/"),
            dir,
            release: RELEASE.map(|release| (release.url.to_owned(), release.compressed_bytes)),
        };
        let io = io.clone();
        cx.update(|cx| {
            app_h264::install(setup, io, Rc::new(MemoryStorage::default()), cx);
            assert!(
                app_h264::library(cx).get().is_some(),
                "no OpenH264 here: install the system's package, or name a copy of Cisco's \
                 build with ASPEN_OPENH264"
            );
        });
    }

    /// A new account in `channel`'s community, which `owner` owns, joins its call from an engine
    /// offering H.264 alone, through `library`, and sends its camera once in the call.
    fn h264_camera(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        io: &Io,
        origin: &str,
        owner: &str,
        channel: ChannelId,
        library: Option<Found>,
    ) -> (String, CallEngine) {
        let third = support::register(io, origin);
        let owner_client = support::signed_in(io, origin, owner);
        let community = block_on(owner_client.call(operations::get_channel(&channel)))
            .expect("reading the voice channel")
            .community
            .expect("the voice channel's community");
        let invite = block_on(owner_client.call(operations::create_invite(
            &community,
            &support::request(json!({})),
        )))
        .expect("inviting the third account");
        let client = support::signed_in(io, origin, &third);
        block_on(client.call(operations::join_community(
            &community,
            &Default::default(),
            &support::request(json!({ "inviteCode": invite.code })),
        )))
        .expect("the third account joins");
        let webrtc = WebRtc::new(
            Audio::Tone {
                hz: 880.,
                played: Arc::new(|_| {}),
                cues: Arc::new(|_| {}),
            },
            engine::speaker(),
            VideoCodecs::H264Alone(H264Library::new(library)),
        )
        .expect("the third account's WebRTC");
        let state = Arc::new(Latest::default());
        let (sender, answering) = CallEngine::start_with(io, &client, webrtc, state.clone())
            .expect("the third account's call engine starts");
        cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
        sender.join(channel);
        sidebar_shows(cx, window, &tr::profile::show(&third));
        // A source is asked for only once the engine is in the call.
        settle(cx, window, |_| {
            state.0.lock().unwrap().status == CallStatus::Connected
        });
        sender
            .start_camera(&CameraChoice::Pattern, false)
            .expect("the pattern opens");
        (third, sender)
    }

    /// The camera of someone sending H.264 alone shows in the app's call, which decodes it
    /// through the app's own library (Cisco's build or the system's); then they leave.
    pub fn camera_drawn(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        io: &Io,
        origin: &str,
        owner: &str,
        channel: ChannelId,
        screens: &Path,
    ) {
        let library = cx.update(|cx| app_h264::library(cx).get());
        let (third, sender) = h264_camera(cx, window, io, origin, owner, channel, library);
        // A picture shows in the tile only once a frame has been decoded and drawn.
        shows(cx, window, &tr::voice::users_camera(&third));
        save(cx, window, screens, "10-h264-camera");
        println!("the app drew a camera sent to it as H.264");
        sender.leave();
        sidebar_gone(cx, window, &tr::profile::show(&third));
        gone(cx, window, &tr::voice::users_camera(&third));
        drop(sender);
    }

    /// The app joins the call with no library, as a reader who has not downloaded one, and
    /// someone sends H.264 alone: the voice server sends none of it, and the app says, where
    /// their camera would be, what is missing and offers the download. Then both leave, and the
    /// library comes back.
    pub fn notice_without_library(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        io: &Io,
        origin: &str,
        owner: &str,
        channel: ChannelId,
        screens: &Path,
    ) {
        let library = cx.update(|cx| {
            let library = app_h264::library(cx);
            let found = library.get();
            library.set(None);
            found
        });
        open_channel(cx, window, channel);
        shows(cx, window, &tr::voice::connected());
        let (third, sender) = h264_camera(cx, window, io, origin, owner, channel, library.clone());
        shows(cx, window, &tr::voice::unplayable_camera(&third, "H.264"));
        shows(cx, window, &tr::openh264::accept());
        assert!(
            cx.update_window(window, |_, window, _| window
                .try_find_by_label(&tr::voice::users_camera(&third))
                .is_none())
                .unwrap(),
            "no picture of a camera the call cannot play"
        );
        save(cx, window, screens, "10-h264-notice");
        println!("the app said what it is missing to play a camera sent as H.264");
        sender.leave();
        sidebar_gone(cx, window, &tr::profile::show(&third));
        gone(cx, window, &tr::voice::unplayable_camera(&third, "H.264"));
        drop(sender);
        click_label(cx, window, &tr::voice::leave());
        gone(cx, window, &tr::voice::call_bar_label());
        cx.update(|cx| app_h264::library(cx).set(library));
    }
}
