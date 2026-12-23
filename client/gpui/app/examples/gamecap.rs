//! Drives sharing a picture the capture helper captures, headlessly against a running deployment
//! and its voice server, with the real helper built with libobs, saving a PNG of each state:
//! `cargo run -p aspen_gpui --features automation --example gamecap -- <origin> <directory>
//! <aspen-capture> <clip>`.
//! `<aspen-capture>` is the helper built from `client/packages/desktop/native/capture` with its
//! `libobs` feature, and `<clip>` a video the driver names as `ASPEN_TEST_MEDIA`, so the game
//! dialog of this development build offers it as the test pattern. libobs draws through a
//! display, so the driver starts one of its own, a virtual `kwin_wayland` with no output, in a
//! runtime directory of its own under `<directory>` (`XDG_RUNTIME_DIR`), on a D-Bus session bus
//! of its own, so nothing of the desktop it runs on (its display, bus, or PipeWire) is reached.
//!
//! The clip is the one the sync check needs: grey, a white flash on the first three frames of
//! each second, and a 1 kHz beep of 50 ms at the start of each second (`ffmpeg`'s `lavfi`
//! sources make one; see Checks in `client/AGENTS.md`).
//!
//! Two accounts share a voice channel; the second is in its call from an engine of its own, which
//! decodes H.264 through the app's OpenH264. The app joins and opens the game dialog, whose test
//! pattern row shares the clip at once: the helper captures it with libobs and sends its picture
//! and sound on a connection of its own, which the other receives as the app's screen and its
//! sound, and the app shows the share as its own screen, watched from the voice server. The other
//! measures when each flash is shown and each beep played. Until it has a sender report of both
//! the picture and the sound it cannot place one against the other, so it requires both within
//! 2 s of the picture's first packet (read from its statistics), and from then on every beep to
//! reach it at most 45 ms before its flash and at most 125 ms after, printing each offset, those
//! before both reports unjudged.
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

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the gamecap example drives the Linux helper's libobs, under a display of its own");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{private_bus, support};
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::MemoryStorage;
    use aspen_client_io::Io;
    use aspen_client_media::openh264::RELEASE;
    use aspen_client_webrtc::{
        Audio, CameraChoice, H264Library, ScreenChoice, VideoCodecs, VideoFrame, WebRtc,
    };
    use aspen_gpui::calls::capture::{CallCapture, Helper};
    use aspen_gpui::calls::engine::{self, CallEngine};
    use aspen_gpui::calls::live::{CallAudio, CallCamera, CallScreen};
    use aspen_gpui::h264::{self as app_h264, Setup};
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::*;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use support::drive::{
        click_channel, click_label, click_menu_item, click_within, linger, listed_channel, save,
        settle, settle_on, shows_within, sign_in,
    };
    use voice_client::peer_connection::{
        Configuration, PeerConnection, PeerConnectionError, PeerConnectionFactory,
        PeerConnectionKind, PeerConnectionObserver, StatsOf,
    };
    use voice_client::sounds::SoundCue;
    use voice_client::state::{CallObserver, CallState};
    use voice_protocol::signal::{MediaSource, WatchedVideo};

    /// How long the other measures the share for: eight of the clip's flashes and beeps.
    const MEASURED: Duration = Duration::from_secs(20);
    /// How many flashes after the first sender reports must each be matched by a beep for the
    /// measure to stand.
    const PAIRS: usize = 5;
    /// The latest the other may have a sender report of both the picture and the sound after the
    /// picture's first packet: until it has both, it cannot place one against the other.
    const REPORTED_WITHIN: Duration = Duration::from_secs(2);
    /// How often the other's statistics are read for the first packets and reports.
    const SAMPLED: Duration = Duration::from_millis(50);
    /// The furthest apart a flash and a beep are taken to be the same second's.
    const PAIRED: Duration = Duration::from_millis(500);
    /// The most the sound may lead the picture, and trail it, in milliseconds (the owner's bounds,
    /// ITU-R BT.1359's detectability thresholds).
    const AHEAD_MS: f64 = 45.;
    const BEHIND_MS: f64 = 125.;
    /// A flash is the picture's middle brighter than this, after a frame darker than `GREY_LUMA`.
    const FLASH_LUMA: f64 = 200.;
    const GREY_LUMA: f64 = 170.;
    /// A beep is a hundredth played at least this loud after at least `QUIET_FOR` below `QUIET`.
    const BEEP: f64 = 0.05;
    const QUIET: f64 = 0.02;
    const QUIET_FOR: Duration = Duration::from_millis(200);
    /// The own screen's picture is drawn once its middle is brighter than black by this much.
    const DRAWN: u8 = 48;

    /// The nested compositor's socket, in the driver's own runtime directory.
    const SOCKET: &str = "gamecap";

    /// A virtual `kwin_wayland` of the driver's own, which libobs draws through; stopped when
    /// dropped.
    struct Display(Child);

    impl Display {
        /// Makes `run` this process's runtime directory, starts the compositor there, and names
        /// it this process's display.
        ///
        /// # Safety
        ///
        /// Sets the environment, so it must be called before any thread that reads it starts.
        unsafe fn start(run: &Path) -> Display {
            std::fs::create_dir_all(run).unwrap();
            std::fs::set_permissions(run, std::fs::Permissions::from_mode(0o700)).unwrap();
            let _ = std::fs::remove_file(run.join(SOCKET));
            // SAFETY: the caller calls this before any other thread starts.
            unsafe {
                std::env::set_var("XDG_RUNTIME_DIR", run);
                std::env::remove_var("PIPEWIRE_RUNTIME_DIR");
            }
            let log = std::fs::File::create(run.join("kwin.log")).unwrap();
            let child = Command::new("kwin_wayland")
                .args(["--virtual", "--no-lockscreen", "--no-global-shortcuts"])
                .args(["--socket", SOCKET, "--width", "1280", "--height", "800"])
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .expect("kwin_wayland starts");
            let started = Instant::now();
            while !run.join(SOCKET).exists() {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "kwin_wayland made no socket; see {}",
                    run.join("kwin.log").display()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            // SAFETY: as above.
            unsafe { std::env::set_var("WAYLAND_DISPLAY", SOCKET) };
            Display(child)
        }
    }

    impl Drop for Display {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The `capture` lines the app logged, which say which encoder the helper chose.
    fn capture_lines() -> &'static Mutex<Vec<String>> {
        static LINES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        LINES.get_or_init(Mutex::default)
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

    /// What the other was shown and played, each with when it reached the sink.
    #[derive(Default)]
    struct Received {
        /// The mean luma of the middle of each frame, with the frame's own time to be shown, in
        /// microseconds of WebRTC's clock.
        frames: Mutex<Vec<(Instant, i64, f64)>>,
        /// Each hundredth of a second played, as its root mean square.
        played: Mutex<Vec<(Instant, f64)>>,
    }

    impl Received {
        fn frame(&self, frame: VideoFrame<'_>) {
            let at = Instant::now();
            let luma = middle_luma(&frame);
            self.frames
                .lock()
                .unwrap()
                .push((at, frame.timestamp_us, luma));
        }

        fn clear(&self) {
            self.frames.lock().unwrap().clear();
            self.played.lock().unwrap().clear();
        }
    }

    /// The other's WebRTC, keeping each call connection it makes so the driver can read its
    /// statistics.
    struct Kept {
        webrtc: Arc<WebRtc>,
        calls: Mutex<Vec<Arc<dyn PeerConnection>>>,
    }

    #[async_trait::async_trait]
    impl PeerConnectionFactory for Kept {
        async fn create(
            &self,
            kind: PeerConnectionKind,
            configuration: Configuration,
            observer: Arc<dyn PeerConnectionObserver>,
        ) -> Result<Arc<dyn PeerConnection>, PeerConnectionError> {
            let made = self.webrtc.create(kind, configuration, observer).await?;
            if kind == PeerConnectionKind::Call {
                self.calls.lock().unwrap().push(made.clone());
            }
            Ok(made)
        }
    }

    /// When the other's statistics first showed each received track's first packet and the first
    /// sender report of its stream, by the track's id.
    #[derive(Default)]
    struct Sampled(Mutex<HashMap<String, Firsts>>);

    #[derive(Clone, Copy, Default, Debug)]
    struct Firsts {
        packet: Option<Instant>,
        report: Option<Instant>,
    }

    impl Sampled {
        /// Reads the statistics of each of `kept`'s connections every `SAMPLED` until `stop`.
        fn run(
            self: Arc<Self>,
            kept: Arc<Kept>,
            stop: Arc<AtomicBool>,
        ) -> std::thread::JoinHandle<()> {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let calls = kept.calls.lock().unwrap().clone();
                    for call in calls {
                        if let Ok(json) =
                            futures::executor::block_on(call.stats(StatsOf::Connection))
                        {
                            self.read(&json, Instant::now());
                        }
                    }
                    std::thread::sleep(SAMPLED);
                }
            })
        }

        /// Notes what one statistics report, as libwebrtc writes it, shows first: an
        /// `inbound-rtp` with packets, and the `remote-outbound-rtp` naming it with a report.
        fn read(&self, json: &str, at: Instant) {
            let report: serde_json::Value =
                serde_json::from_str(json).expect("statistics are JSON");
            let entries: Vec<&serde_json::Value> = match &report {
                serde_json::Value::Array(entries) => entries.iter().collect(),
                serde_json::Value::Object(entries) => entries.values().collect(),
                other => panic!("statistics are a list or a map: {other}"),
            };
            let of_type = |kind: &'static str| {
                entries
                    .iter()
                    .copied()
                    .filter(move |entry| entry["type"].as_str() == Some(kind))
            };
            let reported: HashMap<&str, u64> = of_type("remote-outbound-rtp")
                .filter_map(|entry| {
                    Some((entry["localId"].as_str()?, entry["reportsSent"].as_u64()?))
                })
                .collect();
            let mut sampled = self.0.lock().unwrap();
            for inbound in of_type("inbound-rtp") {
                let (Some(id), Some(track)) =
                    (inbound["id"].as_str(), inbound["trackIdentifier"].as_str())
                else {
                    continue;
                };
                let firsts = sampled.entry(track.to_owned()).or_default();
                if inbound["packetsReceived"].as_u64().unwrap_or(0) > 0 {
                    firsts.packet.get_or_insert(at);
                }
                if reported.get(id).is_some_and(|&sent| sent > 0) {
                    firsts.report.get_or_insert(at);
                }
            }
        }

        fn of(&self, track: &str) -> Firsts {
            self.0
                .lock()
                .unwrap()
                .get(track)
                .copied()
                .unwrap_or_default()
        }
    }

    /// The mean BT.601 luma of an 8 by 8 grid over the middle half of `frame`.
    fn middle_luma(frame: &VideoFrame<'_>) -> f64 {
        let (width, height) = (frame.width as usize, frame.height as usize);
        let mut sum = 0.;
        for row in 0..8 {
            for column in 0..8 {
                let x = width / 4 + column * width / 16;
                let y = height / 4 + row * height / 16;
                let at = (y * width + x) * 4;
                let [b, g, r] = [0, 1, 2].map(|c| f64::from(frame.bgra[at + c]));
                sum += 0.299 * r + 0.587 * g + 0.114 * b;
            }
        }
        sum / 64.
    }

    /// When each flash began: a frame brighter than `FLASH_LUMA` after one darker than
    /// `GREY_LUMA`.
    fn flashes(frames: &[(Instant, i64, f64)]) -> Vec<Instant> {
        let mut onsets = Vec::new();
        let mut dark = false;
        for &(at, _, luma) in frames {
            if luma < GREY_LUMA {
                dark = true;
            } else if luma > FLASH_LUMA && dark {
                onsets.push(at);
                dark = false;
            }
        }
        onsets
    }

    /// When each beep began: a hundredth at least `BEEP` loud after `QUIET_FOR` below `QUIET`.
    fn beeps(played: &[(Instant, f64)]) -> Vec<Instant> {
        let mut onsets = Vec::new();
        let mut quiet_since: Option<Instant> = None;
        for &(at, level) in played {
            if level < QUIET {
                quiet_since.get_or_insert(at);
            } else if level >= BEEP {
                if quiet_since.is_some_and(|since| at.duration_since(since) >= QUIET_FOR) {
                    onsets.push(at);
                }
                quiet_since = None;
            }
        }
        onsets
    }

    /// How far each flash's beep came after it, in milliseconds (negative where the sound led),
    /// for each flash with a beep within `PAIRED`, with the flash.
    fn offsets(flashes: &[Instant], beeps: &[Instant]) -> Vec<(Instant, f64)> {
        let signed = |beep: Instant, flash: Instant| {
            if beep >= flash {
                beep.duration_since(flash).as_secs_f64() * 1000.
            } else {
                -(flash.duration_since(beep).as_secs_f64() * 1000.)
            }
        };
        flashes
            .iter()
            .filter_map(|&flash| {
                beeps
                    .iter()
                    .map(|&beep| signed(beep, flash))
                    .filter(|offset| offset.abs() <= PAIRED.as_secs_f64() * 1000.)
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .map(|offset| (flash, offset))
            })
            .collect()
    }

    fn median(values: &[f64]) -> f64 {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted[sorted.len() / 2]
    }

    /// How far, at most, each frame reached the sink from its own time to be shown, against the
    /// first frame's, in milliseconds: near zero where WebRTC hands each frame on when it is to be
    /// shown, which is what makes the time a frame arrives the time it is seen.
    fn render_drift(frames: &[(Instant, i64, f64)]) -> f64 {
        let Some(&(first_at, first_us, _)) = frames.first() else {
            return 0.;
        };
        frames
            .iter()
            .map(|&(at, us, _)| {
                let arrived = at.duration_since(first_at).as_secs_f64() * 1000.;
                let shown = (us - first_us) as f64 / 1000.;
                (arrived - shown).abs()
            })
            .fold(0., f64::max)
    }

    /// The capture helpers this process has started and that still run, by pid.
    fn helpers() -> Vec<u32> {
        let mut found = Vec::new();
        for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
            let children =
                std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
            for pid in children.split_whitespace() {
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                if comm.trim() == "aspen-capture" {
                    found.push(pid.parse().unwrap());
                }
            }
        }
        found
    }

    /// Looks for OpenH264 as the app does on this machine, and fails where there is none: both
    /// sides decode the helper's H.264.
    fn install_h264(cx: &mut HeadlessAppContext, io: &Io, screens: &Path) {
        let setup = Setup {
            system_root: PathBuf::from("/"),
            dir: screens.join("openh264"),
            release: RELEASE.map(|release| (release.url.to_owned(), release.compressed_bytes)),
        };
        let io = io.clone();
        cx.update(|cx| {
            app_h264::install(setup, io, Rc::new(MemoryStorage::default()), cx);
            assert!(
                app_h264::library(cx).get().is_some(),
                "no OpenH264 here: install the system's package"
            );
        });
    }

    /// Opens the game dialog from the share menu, saving it as `saved` where given, and presses
    /// its test pattern's row, which shares the clip at once; returns once the share started and
    /// the dialog closed.
    fn share_test_pattern(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        saved: Option<(&Path, &str)>,
    ) {
        click_within(cx, window, "voice-share", &tr::voice::share_menu());
        click_menu_item(cx, window, &tr::voice::share_game());
        let pattern = tr::voice::share_game_test_pattern();
        settle_on(cx, window, "the dialog's test pattern", |window| {
            window.try_find_by_label(&pattern).is_some()
        });
        if let Some((screens, name)) = saved {
            save(cx, window, screens, name);
        }
        click_label(cx, window, &pattern);
        settle_on(cx, window, "the test pattern's share", |window| {
            window.try_find_by_label(&pattern).is_none()
        });
        shows_within(cx, window, "voice-share", &tr::voice::stop_sharing());
    }

    /// Waits until the middle of the app's own screen, as the app draws it, is no longer black.
    fn own_screen_drawn(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        let started = Instant::now();
        loop {
            linger(cx, window, Duration::from_millis(250));
            let found = cx
                .update_window(window, |_, window, _| {
                    window
                        .try_find_by_label(&tr::voice::your_screen())
                        .map(|tile| (tile.bounds(), window.scale_factor()))
                })
                .unwrap();
            if let Some((bounds, scale)) = found {
                let shot = cx.capture_screenshot(window).unwrap();
                let (x, y) = (
                    (f32::from(bounds.center().x) * scale) as u32,
                    (f32::from(bounds.center().y) * scale) as u32,
                );
                let [r, g, b, _] = shot.get_pixel(x, y).0;
                if r.max(g).max(b) >= DRAWN {
                    println!("the app draws its own screen: {r},{g},{b} at its middle");
                    return;
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the app's own screen was never drawn"
            );
        }
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let origin = args.next().expect("the deployment's origin");
        let screens = PathBuf::from(args.next().expect("a directory for the screens"));
        let helper = PathBuf::from(args.next().expect("the capture helper, built with libobs"));
        let clip = std::path::absolute(args.next().expect("the sync clip")).unwrap();
        assert!(
            helper.is_file(),
            "no capture helper at {}",
            helper.display()
        );
        assert!(clip.is_file(), "no clip at {}", clip.display());
        std::fs::create_dir_all(&screens).unwrap();
        // SAFETY: first, before the driver starts any thread; the bus first, which forgets the
        // desktop's display, then the driver's own, on that bus.
        let _bus = unsafe { private_bus::Bus::start_as_session() };
        // SAFETY: as above.
        let display = unsafe { Display::start(&screens.join("run")) };
        // SAFETY: before the driver starts any thread.
        unsafe { std::env::set_var("ASPEN_TEST_MEDIA", &clip) };
        env_logger::Builder::from_env(
            env_logger::Env::default().default_filter_or("warn,capture=info"),
        )
        .format(|out, record| {
            use std::io::Write as _;
            let line = record.args().to_string();
            if record.target() == "capture" {
                capture_lines().lock().unwrap().push(line.clone());
            }
            writeln!(out, "[{} {}] {line}", record.level(), record.target())
        })
        .init();

        let io = Io::new().unwrap();
        let (first, second) = (
            support::register(&io, &origin),
            support::register(&io, &origin),
        );
        let channel = support::voice_community(&io, &origin, &first, &second);

        let mut cx = support::drive::app();
        install_h264(&mut cx, &io, &screens);
        cx.update(|cx| {
            cx.set_global(CallAudio(Audio::Tone {
                hz: 440.,
                played: Arc::new(|_| {}),
                cues: Arc::new(|_| {}),
            }));
            cx.set_global(CallCamera(CameraChoice::Pattern));
            cx.set_global(CallScreen(ScreenChoice::Pattern));
            cx.set_global(CallCapture(Helper::at(Some(helper.clone()))));
        });
        let window = sign_in(&mut cx, &io, &origin, &first);
        settle(&mut cx, window, |window| {
            listed_channel(window, "Lounge").is_some()
        });

        let received = Arc::new(Received::default());
        let library = cx.update(|cx| app_h264::library(cx).get());
        let webrtc = WebRtc::new(
            Audio::Tone {
                hz: 660.,
                played: Arc::new({
                    let received = received.clone();
                    move |level| {
                        received
                            .played
                            .lock()
                            .unwrap()
                            .push((Instant::now(), level));
                    }
                }),
                cues: Arc::new(|_| {}),
            },
            engine::speaker(),
            VideoCodecs::All(H264Library::new(library)),
        )
        .expect("the second account's WebRTC");
        let other = support::signed_in(&io, &origin, &second);
        let other_state = Arc::new(Latest::default());
        let kept = Arc::new(Kept {
            webrtc: webrtc.clone(),
            calls: Mutex::default(),
        });
        let (other_engine, answering) =
            CallEngine::start_observed(&io, &other, webrtc, kept.clone(), other_state.clone())
                .expect("the second account's call engine starts");
        let sampled = Arc::new(Sampled::default());
        let stop_sampling = Arc::new(AtomicBool::new(false));
        let sampler = sampled.clone().run(kept, stop_sampling.clone());
        cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
        other_engine.join(channel);

        click_channel(&mut cx, window, "Lounge");
        settle(&mut cx, window, |window| {
            window.try_find_by_label(&tr::voice::connected()).is_some()
        });
        shows_within(&mut cx, window, "voice-share", &tr::voice::share_menu());

        // The dialog offers the clip as the test pattern; its row shares it at once.
        share_test_pattern(&mut cx, window, Some((&screens, "01-game-dialog")));
        let encoder = capture_lines()
            .lock()
            .unwrap()
            .iter()
            .find_map(|line| {
                line.strip_prefix("the capture encodes with ")
                    .map(str::to_owned)
            })
            .expect("the app logs the helper's encoder");
        println!("the helper encodes with {encoder}");

        settle_on(&mut cx, window, "the other seeing the picture", |_| {
            other_state.sends(MediaSource::Screen)
        });
        settle_on(&mut cx, window, "the other seeing the sound", |_| {
            other_state.sends(MediaSource::ScreenAudio)
        });
        let app_user = other_state.0.lock().unwrap().participants[0].user;
        // The other turns the app's voice down, so what it plays is the share's sound alone.
        other_engine
            .engine()
            .set_user_volume(app_user, MediaSource::Microphone, 0.);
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
        let track = track.unwrap();
        let mut sound = None;
        settle_on(&mut cx, window, "the share's sound at the other", |_| {
            sound = other_state
                .0
                .lock()
                .unwrap()
                .share_audio
                .iter()
                .find(|audio| audio.user == app_user)
                .map(|audio| audio.track.clone());
            sound.is_some()
        });
        let sound = sound.unwrap();
        let _watch = other_engine.webrtc().watch(
            &track,
            false,
            None,
            Box::new({
                let received = received.clone();
                move |frame| received.frame(frame)
            }),
        );
        settle_on(
            &mut cx,
            window,
            "the share's first frame at the other",
            |_| !received.frames.lock().unwrap().is_empty(),
        );
        // What was on its way before the other watched, and the voice turned down, goes first.
        linger(&mut cx, window, Duration::from_secs(1));
        received.clear();
        let measured_from = Instant::now();
        linger(&mut cx, window, MEASURED);

        let frames = received.frames.lock().unwrap().clone();
        let played = received.played.lock().unwrap().clone();
        let (flashes, beeps) = (flashes(&frames), beeps(&played));
        let seconds = |onsets: &[Instant]| {
            onsets
                .iter()
                .map(|onset| format!("{:.3}", onset.duration_since(measured_from).as_secs_f64()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!("flashes at {} s", seconds(&flashes));
        println!("beeps at {} s", seconds(&beeps));
        let offsets = offsets(&flashes, &beeps);
        println!(
            "the other was shown {} frames ({} flashes) and played {} hundredths ({} beeps); \
             frames reached it within {:.1} ms of their time to be shown",
            frames.len(),
            flashes.len(),
            played.len(),
            beeps.len(),
            render_drift(&frames)
        );
        stop_sampling.store(true, Ordering::Relaxed);
        sampler.join().unwrap();
        let (picture, sound) = (sampled.of(&track.0), sampled.of(&sound.0));
        let first_packet = picture
            .packet
            .expect("the other's statistics count the picture's packets");
        let (Some(picture_reported), Some(sound_reported)) = (picture.report, sound.report) else {
            panic!(
                "the other never had a sender report of both: picture {picture:?}, sound {sound:?}"
            );
        };
        let reported = picture_reported.max(sound_reported);
        let millis = |from: Instant, to: Instant| {
            if to >= from {
                to.duration_since(from).as_secs_f64() * 1000.
            } else {
                -(from.duration_since(to).as_secs_f64() * 1000.)
            }
        };
        println!(
            "the other had the picture's first packet, then the picture's first sender report \
             {:+.0} ms after it and the sound's {:+.0} ms after it (read every {} ms)",
            millis(first_packet, picture_reported),
            millis(first_packet, sound_reported),
            SAMPLED.as_millis()
        );
        assert!(
            reported.saturating_duration_since(first_packet) <= REPORTED_WITHIN,
            "the other had both sender reports {:.0} ms after the picture's first packet, past \
             {} ms",
            millis(first_packet, reported),
            REPORTED_WITHIN.as_millis()
        );
        let mut judged = Vec::new();
        for (flash, offset) in &offsets {
            let at = flash.duration_since(measured_from).as_secs_f64();
            if *flash < reported {
                println!(
                    "sound after picture: {offset:+.1} ms, the flash at {at:.3} s, before both \
                     sender reports (not judged)"
                );
            } else {
                println!("sound after picture: {offset:+.1} ms, the flash at {at:.3} s");
                judged.push(*offset);
            }
        }
        assert!(
            judged.len() >= PAIRS,
            "only {} of {} flashes after both sender reports were matched by a beep",
            judged.len(),
            flashes.len()
        );
        println!(
            "sound after picture, median of {}: {:+.1} ms",
            judged.len(),
            median(&judged)
        );
        for offset in &judged {
            assert!(
                (-AHEAD_MS..=BEHIND_MS).contains(offset),
                "a beep reached the other {offset:+.1} ms after its flash, outside -{AHEAD_MS} to \
                 +{BEHIND_MS}"
            );
        }

        // The app shows the share as its own screen, watched from the voice server.
        own_screen_drawn(&mut cx, window);
        save(&mut cx, window, &screens, "02-sharing-the-test-pattern");

        // Stopping from the call bar stops the picture and the sound.
        click_within(&mut cx, window, "call-bar", &tr::voice::stop_sharing());
        settle_on(&mut cx, window, "the share stopping whole", |_| {
            !other_state.sends(MediaSource::Screen) && !other_state.sends(MediaSource::ScreenAudio)
        });
        shows_within(&mut cx, window, "voice-share", &tr::voice::share_menu());
        settle_on(&mut cx, window, "the own screen going", |window| {
            window
                .try_find_by_label(&tr::voice::your_screen())
                .is_none()
        });
        save(&mut cx, window, &screens, "03-stopped");

        // A helper that dies ends the share it was sending, whole.
        share_test_pattern(&mut cx, window, None);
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
        save(&mut cx, window, &screens, "04-ended-with-the-helper");

        click_label(&mut cx, window, &tr::voice::leave());
        settle(&mut cx, window, |window| {
            window
                .try_find_by_label(&tr::voice::call_bar_label())
                .is_none()
        });
        other_engine.leave();
        drop(display);
        println!("gamecap driver passed");
    }
}
