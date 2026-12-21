//! A screen for a check's portal (`fake_portal.rs`) to have the user pick: GStreamer's test
//! picture, given by a PipeWire of the check's own (`private_pipewire.rs`). Needs GStreamer and its
//! PipeWire plugin installed.

use super::private_pipewire::{PipeWire, command, until};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const NAME: &str = "aspen-screen";

/// The picture and the PipeWire that gives it, stopped when dropped.
pub struct TestScreen {
    source: Child,
    pipewire: PipeWire,
    work: PathBuf,
    /// The picture's node, as a portal names what was picked.
    pub node: u32,
}

impl TestScreen {
    /// Starts both, keeping PipeWire's files in `work`.
    pub fn start(work: &Path) -> Self {
        let pipewire = PipeWire::start(work);
        let source = command(work, "gst-launch-1.0")
            .args(["-q", "videotestsrc", "is-live=true", "!"])
            .arg("video/x-raw,format=BGRx,width=640,height=360,framerate=30/1")
            .args(["!", "pipewiresink", "mode=provide"])
            .arg(format!("stream-properties=props,node.name={NAME}"))
            .stdout(Stdio::null())
            .spawn()
            .expect("gst-launch-1.0 starts");
        let mut screen = Self {
            source,
            pipewire,
            work: work.to_owned(),
            node: 0,
        };
        until("the picture's node is there", || {
            let node = screen.port("-Io").and_then(|_| screen.find_node());
            screen.node = node.unwrap_or_default();
            node.is_some()
        });
        screen
    }

    /// Where the PipeWire that gives the picture listens.
    pub fn socket(&self) -> PathBuf {
        self.pipewire.socket()
    }

    /// Gives the picture to whoever asked for it, as a desktop's session manager does.
    pub fn show(&self) {
        until("something asks for the picture", || {
            let (Some(from), Some(to)) = (self.port("-Io"), self.port("-Ii")) else {
                return false;
            };
            command(&self.work, "pw-link")
                .args([from, to])
                .status()
                .is_ok_and(|status| status.success())
        });
    }

    /// The id of the only port `pw-link` lists of `kind`.
    fn port(&self, kind: &str) -> Option<String> {
        let listed = output(command(&self.work, "pw-link").arg(kind));
        Some(listed.split_whitespace().next()?.to_owned())
    }

    fn find_node(&self) -> Option<u32> {
        let listed = output(command(&self.work, "pw-cli").args(["info", NAME]));
        let id = listed
            .lines()
            .find_map(|line| line.trim().strip_prefix("id: "))?;
        id.parse().ok()
    }
}

impl Drop for TestScreen {
    fn drop(&mut self) {
        let _ = self.source.kill();
        let _ = self.source.wait();
    }
}

fn output(command: &mut Command) -> String {
    let output = command.output().expect("PipeWire's tools run");
    String::from_utf8_lossy(&output.stdout).into_owned()
}
