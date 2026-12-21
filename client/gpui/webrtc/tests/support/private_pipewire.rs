//! A PipeWire of a check's own, with no device and no session manager, so what the check gives and
//! takes through it reaches nothing of the desktop's. Needs `pipewire` and its command-line tools
//! installed. The app's `capture` and `share_portal` drivers run one.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The daemon: protocol, clients' nodes and links, and a driver for nodes no device drives.
/// `module-access` gives each client its permissions, without which none is answered.
const CONFIG: &str = r#"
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

/// The daemon, stopped when dropped.
pub struct PipeWire {
    daemon: Child,
    work: PathBuf,
}

impl PipeWire {
    /// Starts the daemon, keeping its socket, configuration, and log in `work`.
    pub fn start(work: &Path) -> Self {
        let run = run_directory(work);
        let _ = std::fs::remove_dir_all(&run);
        std::fs::create_dir_all(&run).unwrap();
        let config = work.join("pipewire.conf");
        std::fs::write(&config, CONFIG).unwrap();
        let log = File::create(work.join("pipewire.log")).unwrap();
        let daemon = command(work, "pipewire")
            .arg("-c")
            .arg(&config)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("pipewire starts");
        let started = Self {
            daemon,
            work: work.to_owned(),
        };
        until("the check's PipeWire listens", || started.socket().exists());
        started
    }

    pub fn socket(&self) -> PathBuf {
        run_directory(&self.work).join("pipewire-0")
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// `program`, reaching the PipeWire that `PipeWire::start` keeps in `work`, and nothing of the
/// desktop's.
pub fn command(work: &Path, program: &str) -> Command {
    let run = run_directory(work);
    let mut command = Command::new(program);
    command
        .env("XDG_RUNTIME_DIR", &run)
        .env("PIPEWIRE_RUNTIME_DIR", &run)
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::null());
    command
}

/// Waits for `done`, at most 15 seconds, naming `what` it waits for.
pub fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "{what} within 15 s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Where the daemon's socket is.
pub fn run_directory(work: &Path) -> PathBuf {
    work.join("run")
}
