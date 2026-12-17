//! Drives sharing a game as the Linux desktop shares one, headlessly against a running
//! deployment and its voice server, with the real capture helper and a PipeWire of the driver's
//! own, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example capture -- <origin> <directory> <aspen-capture> <work>`.
//! `<aspen-capture>` is the helper built from `client/packages/desktop/native/capture`, and
//! `<work>` a directory the driver's PipeWire keeps its socket and logs in.
//!
//! The driver starts a PipeWire daemon of its own, with no device and no session manager, and
//! names it to the process (`PIPEWIRE_RUNTIME_DIR`), so the helper the app starts lists and
//! captures only what plays there: `pw-play` playing a tone as "Driver Game". It does for the
//! helper's capture stream the one thing a desktop's session manager does for it, giving it its
//! ports (`configure_captures`). The app's calls
//! speak a tone and share the pattern (`CallAudio`, `CallScreen`), on a D-Bus session bus of the
//! driver's own with no display named, so nothing of the desktop the driver runs on is opened.
//!
//! Two accounts share a voice channel; the second is in its call from an engine of its own. The
//! app joins, and its share control is a menu of the screen or a game once the helper has
//! listed. A game opens the dialog, whose audio picker preselects the one application playing,
//! falls to no audio while two play, keeps a pick while its application plays, and follows
//! the list as it changes. Its button shares the picture with the game's sound beside it,
//! which the other hears once it watches the share, with the app's voice turned down at its end.
//! Stopping from the call bar stops both; and a second share ends whole when the helper is
//! killed. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[path = "../../webrtc/tests/support/private_bus.rs"]
mod private_bus;

use aspen_client_core::game_capture::AUDIO_REFRESH;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, CameraChoice, PlayedLevel, ScreenChoice};
use aspen_gpui::calls::capture::{CallCapture, Helper};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::live::{CallAudio, CallCamera, CallScreen};
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::drive::{
    click_label, click_menu_item, click_within, linger, menu_item, press, save, settle, settle_on,
    shows_within, sign_in,
};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState};
use voice_protocol::signal::{MediaSource, WatchedVideo};

/// A played level at or above this is a tone heard; silence measures 0.
const HEARD: f64 = 0.05;
/// How long what was already on its way is let play before the other side is listened to.
const DRAIN: Duration = Duration::from_millis(1500);
/// How many frames of the share the other side must receive: a second of the pattern's.
const FRAMES: usize = 30;

const GAME: &str = "Driver Game";
const MUSIC: &str = "Driver Music";

/// The daemon: protocol, clients' nodes and links, and a driver for nodes no device drives.
/// `module-access` gives each client its permissions, without which none is answered.
const PIPEWIRE_CONF: &str = r#"
context.properties = {
    support.dbus = false
    core.daemon = true
    core.name = pipewire-0
    default.clock.rate = 48000
}
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-access }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-link-factory }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
]
context.objects = [
    { factory = spa-node-factory
        args = {
            factory.name    = support.node.driver
            node.name       = Dummy-Driver
            node.group      = pipewire.dummy
            priority.driver = 20000
        }
    }
]
"#;

/// A PipeWire daemon of the driver's own and the players playing into it, each stopped when
/// this is dropped.
struct Rig {
    work: PathBuf,
    run: PathBuf,
    daemon: Child,
    players: Vec<(&'static str, Child)>,
    /// Set to end the stand-in for a session manager (`configure_captures`).
    done: Arc<AtomicBool>,
    manager: Option<std::thread::JoinHandle<()>>,
}

impl Rig {
    /// Starts the daemon in `work` and names it this process's PipeWire.
    ///
    /// # Safety
    ///
    /// Sets the environment, so it must be called before any thread that reads it starts.
    unsafe fn start(work: &Path) -> Rig {
        let run = work.join("run");
        let _ = std::fs::remove_dir_all(&run);
        std::fs::create_dir_all(&run).unwrap();
        let conf = work.join("pipewire.conf");
        std::fs::write(&conf, PIPEWIRE_CONF).unwrap();
        write_tone(&work.join("tone.wav"));
        // SAFETY: the caller calls this before any other thread starts.
        unsafe { std::env::set_var("PIPEWIRE_RUNTIME_DIR", &run) };
        let log = std::fs::File::create(work.join("pipewire.log")).unwrap();
        let daemon = Command::new("pipewire")
            .arg("-c")
            .arg(&conf)
            .env("XDG_RUNTIME_DIR", &run)
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("pipewire starts");
        let socket = run.join("pipewire-0");
        for _ in 0..250 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(socket.exists(), "the driver's PipeWire made no socket");
        let done = Arc::new(AtomicBool::new(false));
        let manager = std::thread::spawn({
            let (run, done) = (run.clone(), done.clone());
            move || configure_captures(&run, &done)
        });
        Rig {
            work: work.to_owned(),
            run,
            daemon,
            players: Vec::new(),
            done,
            manager: Some(manager),
        }
    }

    /// Plays the tone as the application `name`: driven by the daemon's own driver since
    /// nothing links it to a device, and with its ports made as it starts, which a session
    /// manager would otherwise make.
    fn play(&mut self, name: &'static str) {
        let log = std::fs::File::create(self.work.join(format!("{name}.log"))).unwrap();
        let player = Command::new("pw-play")
            .arg("-P")
            .arg(format!(
                "{{ application.name = \"{name}\" node.always-process = true \
                 adapter.auto-port-config = {{ mode = dsp monitor = false position = preserve }} }}"
            ))
            .arg(self.work.join("tone.wav"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("pw-play starts");
        self.players.push((name, player));
    }

    fn stop(&mut self, name: &str) {
        let at = self
            .players
            .iter()
            .position(|(playing, _)| *playing == name)
            .expect("a player of that name");
        let (_, mut player) = self.players.remove(at);
        let _ = player.kill();
        let _ = player.wait();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(manager) = self.manager.take() {
            let _ = manager.join();
        }
        for (_, player) in &mut self.players {
            let _ = player.kill();
            let _ = player.wait();
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// The node name of the helper's capture stream (`pipewire_audio.rs`).
const CAPTURE_NODE: &str = "aspen-game-audio";

/// What a session manager does for the helper's capture stream on a desktop, which the driver's
/// PipeWire has none of: gives it input ports, stereo, for the helper to link the game to.
const CAPTURE_PORTS: &str = r#"{ "direction": "Input", "mode": "dsp", "monitor": false, "format": { "mediaType": "audio", "mediaSubtype": "raw", "format": "F32P", "rate": 48000, "channels": 2, "position": [ "FL", "FR" ] } }"#;

/// Stands in for a session manager until `done`: each capture stream of the helper's that
/// appears in the graph is given its ports (`CAPTURE_PORTS`).
fn configure_captures(run: &Path, done: &AtomicBool) {
    let mut configured = std::collections::HashSet::new();
    while !done.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        let Ok(dump) = Command::new("pw-dump")
            .env("PIPEWIRE_RUNTIME_DIR", run)
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        let Ok(objects) = serde_json::from_slice::<Vec<serde_json::Value>>(&dump.stdout) else {
            continue;
        };
        for object in objects {
            let props = &object["info"]["props"];
            // Ids are used again once freed; a serial is never.
            if props["node.name"].as_str() != Some(CAPTURE_NODE)
                || !configured.insert(props["object.serial"].as_u64())
            {
                continue;
            }
            let id = object["id"].as_u64().unwrap_or_default();
            let set = Command::new("pw-cli")
                .args(["set-param", &id.to_string(), "PortConfig", CAPTURE_PORTS])
                .env("PIPEWIRE_RUNTIME_DIR", run)
                .stdout(Stdio::null())
                .status();
            assert!(
                set.is_ok_and(|status| status.success()),
                "the helper's capture stream {id} took no ports"
            );
        }
    }
}

/// Two minutes of a 1 kHz tone at half scale, 48 kHz stereo, 16-bit.
fn write_tone(path: &Path) {
    const RATE: u32 = 48_000;
    let frames = RATE * 120;
    let data = frames * 4;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for frame in 0..frames {
        let phase = std::f64::consts::TAU * 1000. * f64::from(frame) / f64::from(RATE);
        let sample = (phase.sin() * 0.5 * f64::from(i16::MAX)) as i16;
        wav.extend_from_slice(&sample.to_le_bytes());
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}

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

/// The second account's engine's latest snapshot.
#[derive(Default)]
struct Latest(Mutex<CallState>);

impl CallObserver for Latest {
    fn state_changed(&self, state: &CallState) {
        *self.0.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

impl Latest {
    /// Whether the app's user, as the other sees them, sends `source`.
    fn sends(&self, source: MediaSource) -> bool {
        self.0
            .lock()
            .unwrap()
            .participants
            .first()
            .is_some_and(|app_user| app_user.sources.iter().any(|sent| sent.source == source))
    }
}

/// The capture helpers this process has started and that still run, by pid.
fn helpers() -> Vec<u32> {
    let mut found = Vec::new();
    for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let children = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
        for pid in children.split_whitespace() {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim() == "aspen-capture" {
                found.push(pid.parse().unwrap());
            }
        }
    }
    found
}

/// Lets the dialog list the applications again a few times: its timer runs on the executor's
/// clock, which stands still here unless moved, and the helper answers in real time.
fn relist(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for _ in 0..4 {
        cx.advance_clock(AUDIO_REFRESH);
        linger(cx, window, Duration::from_millis(250));
    }
}

/// Opens the dialog's audio picker, reads which applications it lists and which is checked,
/// and closes it again.
fn picker(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> (Vec<String>, Option<String>) {
    let none = tr::voice::share_game_audio_none();
    click_label(cx, window, &tr::voice::share_game_audio_label());
    settle_on(cx, window, "the audio picker", |window| {
        menu_item(window, &none).is_some()
    });
    let read = cx
        .update_window(window, |_, window, _| {
            let mut listed = Vec::new();
            let mut checked = None;
            for name in [none.as_str(), GAME, MUSIC] {
                if let Some(item) = menu_item(window, name) {
                    listed.push(name.to_owned());
                    if item.checked() == Some(true) {
                        checked = Some(name.to_owned());
                    }
                }
            }
            (listed, checked)
        })
        .unwrap();
    press(cx, window, "escape");
    settle(cx, window, |window| menu_item(window, &none).is_none());
    read
}

/// Opens the game dialog from the share menu.
fn open_game_dialog(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    click_within(cx, window, "voice-share", &tr::voice::share_menu());
    click_menu_item(cx, window, &tr::voice::share_game());
    settle_on(cx, window, "the game dialog's picker", |window| {
        window
            .try_find_by_label(&tr::voice::share_game_audio_label())
            .is_some()
    });
}

/// Presses the dialog's button and waits for the share to start and the dialog to close.
fn share_game(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    click_label(cx, window, &tr::voice::share_game_choose_window());
    settle_on(cx, window, "the game's share", |window| {
        window
            .try_find_by_label(&tr::voice::share_game_choose_window())
            .is_none()
    });
    shows_within(cx, window, "voice-share", &tr::voice::stop_sharing());
}

fn main() {
    // SAFETY: first, before the driver starts any thread.
    let _bus = unsafe { private_bus::Bus::start_as_session() };
    // The helper's own lines, among the rest, as `RUST_LOG` lets them through.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,capture=info"),
    )
    .init();
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    let helper = PathBuf::from(args.next().expect("the capture helper"));
    let work = PathBuf::from(args.next().expect("a directory for the driver's PipeWire"));
    assert!(
        helper.is_file(),
        "no capture helper at {}",
        helper.display()
    );
    std::fs::create_dir_all(&screens).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    // SAFETY: before the driver starts any thread.
    let mut rig = unsafe { Rig::start(&work) };
    rig.play(GAME);

    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let channel = support::voice_community(&io, &origin, &first, &second);

    let mut cx = support::drive::app();
    let app_heard = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: app_heard.sink(),
            cues: Arc::new(|_| {}),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
        cx.set_global(CallScreen(ScreenChoice::Pattern));
        cx.set_global(CallCapture(Helper::at(Some(helper.clone()))));
    });
    let window = sign_in(&mut cx, &io, &origin, &first);
    settle(&mut cx, window, |window| {
        window.try_find_by_label("Lounge").is_some()
    });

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

    click_label(&mut cx, window, "Lounge");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::voice::connected()).is_some()
    });

    // Once the helper has listed what it can capture, sharing is a menu: the screen, or a game.
    shows_within(&mut cx, window, "voice-share", &tr::voice::share_menu());
    shows_within(&mut cx, window, "call-bar", &tr::voice::share_menu());
    save(&mut cx, window, &screens, "01-share-menu-offered");
    click_within(&mut cx, window, "voice-share", &tr::voice::share_menu());
    settle(&mut cx, window, |window| {
        menu_item(window, &tr::voice::share_your_screen()).is_some()
            && menu_item(window, &tr::voice::share_game()).is_some()
    });
    save(&mut cx, window, &screens, "02-share-menu");
    press(&mut cx, window, "escape");

    // The dialog lists what plays, preselecting the one application playing.
    open_game_dialog(&mut cx, window);
    let none = tr::voice::share_game_audio_none();
    let (listed, checked) = picker(&mut cx, window);
    assert_eq!(listed, [none.clone(), GAME.to_owned()]);
    assert_eq!(checked.as_deref(), Some(GAME), "the only one playing");
    save(&mut cx, window, &screens, "03-game-dialog");

    // Two playing, neither picked: no audio, until the user picks.
    rig.play(MUSIC);
    relist(&mut cx, window);
    let (listed, checked) = picker(&mut cx, window);
    assert_eq!(listed, [none.clone(), GAME.to_owned(), MUSIC.to_owned()]);
    assert_eq!(checked.as_deref(), Some(none.as_str()), "two play");
    click_label(&mut cx, window, &tr::voice::share_game_audio_label());
    click_menu_item(&mut cx, window, MUSIC);
    // A pick that stops playing falls to no audio, rather than to another application.
    rig.stop(MUSIC);
    relist(&mut cx, window);
    let (listed, checked) = picker(&mut cx, window);
    assert_eq!(listed, [none.clone(), GAME.to_owned()]);
    assert_eq!(checked.as_deref(), Some(none.as_str()), "the pick went");
    // A pick stands while its application plays.
    click_label(&mut cx, window, &tr::voice::share_game_audio_label());
    click_menu_item(&mut cx, window, GAME);
    rig.play(MUSIC);
    relist(&mut cx, window);
    let (_, checked) = picker(&mut cx, window);
    assert_eq!(checked.as_deref(), Some(GAME), "the pick stands");
    rig.stop(MUSIC);
    save(&mut cx, window, &screens, "04-game-picked");

    // The share: the pattern for the picture, the game's tone beside it from the helper.
    share_game(&mut cx, window);
    settle_on(&mut cx, window, "the other seeing the picture", |_| {
        other_state.sends(MediaSource::Screen)
    });
    settle_on(&mut cx, window, "the other seeing the sound", |_| {
        other_state.sends(MediaSource::ScreenAudio)
    });
    let app_user = other_state.0.lock().unwrap().participants[0].user;
    // The other turns the app's voice down, so what it hears is the share's sound.
    other_engine
        .engine()
        .set_user_volume(app_user, MediaSource::Microphone, 0.);
    linger(&mut cx, window, DRAIN);
    other_heard.reset();
    other_engine.engine().set_watched(vec![WatchedVideo {
        user: app_user,
        source: MediaSource::Screen,
    }]);
    let mut track = None;
    settle_on(&mut cx, window, "the share's video at the other", |_| {
        track = other_state
            .0
            .lock()
            .unwrap()
            .videos
            .iter()
            .find(|video| video.user == app_user && video.source == MediaSource::Screen)
            .map(|video| video.track.clone());
        track.is_some()
    });
    let frames = Arc::new(AtomicUsize::new(0));
    let counted = frames.clone();
    let _watch = other_engine.webrtc().watch(
        &track.unwrap(),
        false,
        None,
        Box::new(move |_| {
            counted.fetch_add(1, Ordering::Relaxed);
        }),
    );
    settle_on(
        &mut cx,
        window,
        "the share's picture and sound at the other",
        |_| frames.load(Ordering::Relaxed) >= FRAMES && other_heard.get() >= HEARD,
    );
    println!(
        "the other received {} frames of the share and played its sound at {:.3}",
        frames.load(Ordering::Relaxed),
        other_heard.get()
    );
    save(&mut cx, window, &screens, "05-sharing-a-game");

    // Stopping from the call bar stops the picture and the sound.
    click_within(&mut cx, window, "call-bar", &tr::voice::stop_sharing());
    settle_on(&mut cx, window, "the share stopping whole", |_| {
        !other_state.sends(MediaSource::Screen) && !other_state.sends(MediaSource::ScreenAudio)
    });
    shows_within(&mut cx, window, "voice-share", &tr::voice::share_menu());
    save(&mut cx, window, &screens, "06-stopped");

    // A helper that dies ends the share it was sending the sound of, whole.
    open_game_dialog(&mut cx, window);
    share_game(&mut cx, window);
    settle_on(&mut cx, window, "the second share at the other", |_| {
        other_state.sends(MediaSource::Screen) && other_state.sends(MediaSource::ScreenAudio)
    });
    let running = helpers();
    assert_eq!(running.len(), 1, "one helper runs: {running:?}");
    let killed = Command::new("kill")
        .arg("-KILL")
        .arg(running[0].to_string())
        .status()
        .unwrap();
    assert!(killed.success());
    settle_on(&mut cx, window, "the share ending with its helper", |_| {
        !other_state.sends(MediaSource::Screen) && !other_state.sends(MediaSource::ScreenAudio)
    });
    shows_within(&mut cx, window, "voice-share", &tr::voice::share_menu());
    save(&mut cx, window, &screens, "07-ended-with-the-helper");

    click_label(&mut cx, window, &tr::voice::leave());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::voice::call_bar_label())
            .is_none()
    });
    other_engine.leave();
    drop(rig);
    println!("capture driver passed");
}
