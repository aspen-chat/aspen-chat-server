//! A share through the desktop portal, asked on a D-Bus session bus of this test's own, which no
//! portal serves: the portal's capturer must hear the failure, which it does only while the share's
//! thread drives GLib's main context, and the share must say it ended. The bus has no service
//! directories, so nothing is started on it when asked for (a session bus's stock configuration
//! would start the desktop's portal, which would open its picker on the desktop the test runs on).
//! A process of its own, since the bus is named to GIO by the environment.

#![cfg(webrtc_linked)]

use aspen_client_webrtc::{Audio, ScreenChoice, ShareState, Speaker, WebRtc};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A bus that starts no service: no `servicedir`, no standard ones.
const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// A private session bus, stopped when dropped.
struct Bus(Child, std::path::PathBuf);

impl Bus {
    fn start() -> (Self, String) {
        let config =
            std::env::temp_dir().join(format!("aspen-portal-test-{}.conf", std::process::id()));
        std::fs::write(&config, CONFIG).expect("the bus's configuration is written");
        let mut child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address"])
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon starts");
        let mut address = String::new();
        BufReader::new(child.stdout.take().expect("its address is printed"))
            .read_line(&mut address)
            .expect("its address reads");
        (Self(child, config), address.trim().to_string())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

#[test]
fn a_share_with_no_portal_to_answer_it_ends() {
    let (_bus, address) = Bus::start();
    assert!(address.starts_with("unix:"), "a bus address: {address}");
    // SAFETY: set before WebRTC or GIO start any thread, in this test's own process.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address);
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::remove_var("DISPLAY");
    }
    let webrtc = WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        Speaker {
            wake: Duration::from_millis(150),
            keep_awake: Duration::from_secs(10),
            start_limit: Duration::from_secs(2),
            end_grace: Duration::from_secs(1),
        },
    )
    .expect("WebRTC starts");
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = told.clone();
    let screen = webrtc
        .open_screen(
            ScreenChoice::Portal,
            Box::new(move |state| kept.lock().unwrap().push(state)),
        )
        .expect("a screen track");
    let started = Instant::now();
    while told.lock().unwrap().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "the share told nothing within 15 s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(*told.lock().unwrap(), vec![ShareState::Ended]);
    webrtc.close_track(&screen);
}
