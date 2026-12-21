//! A D-Bus session bus of a check's own, which starts no service: no `servicedir`, no standard
//! ones. A session bus's stock configuration would start the desktop's portal when asked for it,
//! which would open its picker on the desktop the check runs on. `webrtc/tests/portal.rs` and the
//! app's `share_portal` driver ask for the portal on it.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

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
pub struct Bus {
    daemon: Child,
    config: std::path::PathBuf,
    /// Where it listens.
    pub address: String,
}

impl Bus {
    pub fn start() -> Self {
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
        let address = address.trim().to_string();
        assert!(address.starts_with("unix:"), "a bus address: {address}");
        Self {
            daemon: child,
            config,
            address,
        }
    }

    /// Starts the bus and names it this process's session bus, with no display to draw on, so
    /// nothing this process asks of D-Bus or a display reaches the desktop it runs on.
    ///
    /// # Safety
    ///
    /// Sets the environment, so it must be called before any thread that reads it starts.
    pub unsafe fn start_as_session() -> Self {
        let bus = Self::start();
        // SAFETY: the caller calls this before any other thread starts.
        unsafe {
            std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::remove_var("DISPLAY");
        }
        bus
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_file(&self.config);
    }
}
