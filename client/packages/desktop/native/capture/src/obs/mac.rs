//! What macOS's window capture needs beside libobs: the windows it can be pointed at, whose
//! each one is, and its process's exit.
//!
//! OBS's `screen_capture` source captures one window (its `type` 1) through ScreenCaptureKit,
//! picture and sound from one stream: the window alone, wherever it is (another display, a
//! fullscreen Space of its own, behind other windows), at its own size as it resizes, with the
//! sound of the application owning it. Its application mode (`type` 2) is not used: it shows
//! the whole display with only the application's windows drawn on it, and draws none of a game
//! shown fullscreen in a Space of its own. ScreenCaptureKit lists what can be captured only for
//! an app granted the Screen & System Audio Recording permission (System Settings, Privacy &
//! Security), which macOS asks of the helper's responsible process: Aspen when it is opened
//! from Finder, the Dock, or `open`, but the terminal when Aspen is run from one directly.

use crate::{CaptureTarget, Result};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{SCShareableContent, SCWindow};
use std::sync::mpsc;
use std::time::Duration;

/// How long ScreenCaptureKit may take to list what can be captured.
const TIMEOUT: Duration = Duration::from_secs(10);
/// `kCGNormalWindowLevel`: an application's own windows, as opposed to the menu bar, the Dock,
/// overlays, and the desktop.
const NORMAL_WINDOW_LAYER: isize = 0;
/// The smallest window, in points each way, worth offering: smaller ones are status items and
/// helpers' placeholders, never something to share.
const MIN_WINDOW_POINTS: f64 = 64.0;

/// What ScreenCaptureKit says can be captured right now, or why it will not say.
fn shareable_content() -> Result<Retained<SCShareableContent>> {
    let (send, receive) = mpsc::channel::<Result<Retained<SCShareableContent>>>();
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let outcome = match unsafe { Retained::retain(content) } {
                Some(content) => Ok(content),
                None => Err(describe(error)),
            };
            let _ = send.send(outcome);
        },
    );
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    receive
        .recv_timeout(TIMEOUT)
        .map_err(|_| "ScreenCaptureKit did not answer".to_string())?
}

/// What an error of ScreenCaptureKit says, with the permission named, which is its usual cause.
fn describe(error: *mut NSError) -> String {
    let text = unsafe { Retained::retain(error) }
        .map(|error| error.localizedDescription().to_string())
        .unwrap_or_else(|| "ScreenCaptureKit gave no reason".to_string());
    format!(
        "{text} (sharing a game or an application needs the Screen & System Audio Recording permission, granted to Aspen in System Settings, Privacy & Security)"
    )
}

/// A window as this module reads it.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    id: u32,
    application: String,
    title: String,
    pid: i32,
    frame: CGRect,
    on_screen: bool,
}

/// A window of an application's own (on its normal layer), of a size someone could mean.
fn read_window(window: &SCWindow) -> Option<Window> {
    unsafe {
        if window.windowLayer() != NORMAL_WINDOW_LAYER {
            return None;
        }
        let application = window.owningApplication()?;
        Some(Window {
            id: window.windowID(),
            application: application.applicationName().to_string(),
            title: window.title().map(|t| t.to_string()).unwrap_or_default(),
            pid: application.processID(),
            frame: window.frame(),
            on_screen: window.isOnScreen(),
        })
    }
}

fn windows_of(content: &SCShareableContent) -> Vec<Window> {
    unsafe { content.windows() }
        .iter()
        .filter_map(|window| read_window(&window))
        .collect()
}

/// Whether a window is worth offering. One off screen counts when it has a title: a game shown
/// fullscreen in a Space of its own is off screen while the sharer looks at Aspen to choose it,
/// and so is a minimised window; untitled windows off screen are applications' hidden helpers.
fn offered(window: &Window, own_pids: &[i32]) -> bool {
    window.frame.size.width >= MIN_WINDOW_POINTS
        && window.frame.size.height >= MIN_WINDOW_POINTS
        && !own_pids.contains(&window.pid)
        && (window.on_screen || !window.title.is_empty())
}

/// How a window is named in the list: its application's name and its title, so that the
/// windows of several processes calling themselves the same (a game's launcher, client, and
/// game) are told apart.
fn label(window: &Window) -> String {
    match (window.application.is_empty(), window.title.is_empty()) {
        (false, false) => format!("{} — {}", window.application, window.title),
        (false, true) => window.application.clone(),
        (true, false) => window.title.clone(),
        (true, true) => format!("#{}", window.id),
    }
}

/// The windows to offer, each named by its `CGWindowID` (the value `screen_capture`'s `window`
/// setting takes), leaving out the processes `own_pids` names. Ordered by application name, then
/// title, as Unicode lowercases them, then by id, so the order is the same on every listing.
fn targets_of(windows: &[Window], own_pids: &[i32]) -> Vec<CaptureTarget> {
    let mut offered: Vec<&Window> = windows
        .iter()
        .filter(|window| offered(window, own_pids))
        .collect();
    offered.sort_by(|a, b| {
        (a.application.to_lowercase(), a.title.to_lowercase(), a.id).cmp(&(
            b.application.to_lowercase(),
            b.title.to_lowercase(),
            b.id,
        ))
    });
    offered
        .into_iter()
        .map(|window| CaptureTarget {
            name: label(window),
            value: window.id.to_string(),
        })
        .collect()
}

/// The process ids that are Aspen's own: the helper's and the shell's that started it, whose
/// windows are Aspen's.
fn own_pids() -> Vec<i32> {
    [std::process::id(), std::os::unix::process::parent_id()]
        .into_iter()
        .filter_map(|pid| i32::try_from(pid).ok())
        .collect()
}

/// The windows that can be shared, as `screen_capture` names them.
pub(super) fn windows() -> Result<Vec<CaptureTarget>> {
    let content = shareable_content()?;
    Ok(targets_of(&windows_of(&content), &own_pids()))
}

/// Whose a window is as its capture starts: the process owning it, and how it is named, for
/// what the helper logs.
#[derive(Debug, PartialEq)]
pub(super) struct Owner {
    pub pid: i32,
    pub name: String,
}

fn owner_in(windows: &[Window], id: u32) -> Result<Owner> {
    windows
        .iter()
        .find(|window| window.id == id)
        .map(|window| Owner {
            pid: window.pid,
            name: label(window),
        })
        .ok_or_else(|| "the window chosen has closed; choose it again".to_string())
}

/// Whose window `id` is right now.
pub(super) fn owner_of(id: u32) -> Result<Owner> {
    let content = shareable_content()?;
    owner_in(&windows_of(&content), id)
}

/// How long the exit watcher waits before looking up to see whether its capture still runs.
const EXIT_POLL: Duration = Duration::from_millis(250);

/// Ends capture `serial` on its own once process `pid` exits (`crate::end_on_its_own`). The
/// process is watched through a kqueue, which reports the exit of the process it was registered
/// for and never of a later one given the same id. A process that has already gone ends the
/// capture at once.
pub(super) fn end_with_process(serial: u64, pid: i32, name: String) {
    let watched = name.clone();
    let spawned = std::thread::Builder::new()
        .name("aspen-exit-watch".into())
        .spawn(move || {
            let reason = match wait_for_exit(pid, || super::running_serial() == Some(serial)) {
                Ok(true) => format!("{watched} quit"),
                Ok(false) => return,
                Err(reason) => {
                    eprintln!(
                        "aspen-capture: {reason}; the capture of {watched} will not end on its own"
                    );
                    return;
                }
            };
            crate::end_on_its_own(serial, reason);
        });
    if let Err(error) = spawned {
        eprintln!("aspen-capture: no thread to watch {name}'s process: {error}");
    }
}

/// Waits until process `pid` exits (true) or `wanted` stops holding (false), which it asks every
/// `EXIT_POLL`.
fn wait_for_exit(pid: i32, wanted: impl Fn() -> bool) -> Result<bool> {
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(format!("no kqueue: {}", std::io::Error::last_os_error()));
    }
    let close = CloseOnDrop(queue);
    let watch = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let registered = unsafe {
        libc::kevent(
            close.0,
            &watch,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if registered < 0 {
        let error = std::io::Error::last_os_error();
        // The process exited before it could be watched.
        return if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(true)
        } else {
            Err(format!("process {pid} cannot be watched: {error}"))
        };
    }
    let timeout = libc::timespec {
        tv_sec: 0,
        tv_nsec: EXIT_POLL.as_nanos() as libc::c_long,
    };
    loop {
        if !wanted() {
            return Ok(false);
        }
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        let fired = unsafe { libc::kevent(close.0, std::ptr::null(), 0, &mut event, 1, &timeout) };
        if fired < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("waiting on process {pid} failed: {error}"));
        }
        if fired > 0 && event.fflags & libc::NOTE_EXIT != 0 {
            return Ok(true);
        }
    }
}

struct CloseOnDrop(libc::c_int);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        }
    }

    fn window(id: u32, application: &str, title: &str, pid: i32, on_screen: bool) -> Window {
        Window {
            id,
            application: application.into(),
            title: title.into(),
            pid,
            frame: rect(0.0, 0.0, 800.0, 600.0),
            on_screen,
        }
    }

    #[test]
    fn a_process_is_waited_on_until_it_exits() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("0.3")
            .spawn()
            .expect("sleep");
        let pid = i32::try_from(child.id()).unwrap();
        assert_eq!(wait_for_exit(pid, || true), Ok(true));
        child.wait().unwrap();
        // Reaped: no process has the id any longer, which counts as having exited.
        assert_eq!(wait_for_exit(pid, || true), Ok(true));
        let mut running = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("sleep");
        let pid = i32::try_from(running.id()).unwrap();
        assert_eq!(wait_for_exit(pid, || false), Ok(false));
        running.kill().unwrap();
        running.wait().unwrap();
    }

    #[test]
    fn windows_are_listed_by_application_and_title_leaving_out_aspen_and_hidden_helpers() {
        let small = Window {
            frame: rect(0.0, 0.0, 63.0, 600.0),
            ..window(9, "Tiny", "Status", 90, true)
        };
        let windows = [
            window(
                5,
                "League of Legends",
                "League of Legends (TM) Client",
                41,
                false,
            ),
            window(4, "League of Legends", "League of Legends", 40, true),
            window(3, "League of Legends", "", 42, false),
            window(8, "safari", "Inbox", 30, true),
            window(7, "Safari", "Apple", 30, true),
            window(6, "Aspen", "Aspen", 7, true),
            window(10, "", "Nameless", 50, true),
            window(11, "Untitled", "", 60, true),
            window(12, "", "", 61, true),
            window(13, "ätna", "Main", 62, true),
            small,
        ];
        let listed = targets_of(&windows, &[7, 8]);
        let names: Vec<_> = listed
            .iter()
            .map(|t| (t.name.as_str(), t.value.as_str()))
            .collect();
        // By code point once lowercased, the same in every language, so "ätna" follows the
        // names written in ASCII. An untitled window off screen is left out; one on screen, or
        // a titled one off screen (a game fullscreen in a Space of its own), is offered.
        assert_eq!(
            names,
            [
                ("#12", "12"),
                ("Nameless", "10"),
                ("League of Legends — League of Legends", "4"),
                ("League of Legends — League of Legends (TM) Client", "5"),
                ("Safari — Apple", "7"),
                ("safari — Inbox", "8"),
                ("Untitled", "11"),
                ("ätna — Main", "13"),
            ]
        );
    }

    #[test]
    fn a_window_is_found_by_its_id_alone() {
        let windows = [
            window(4, "League of Legends", "League of Legends", 40, true),
            window(
                5,
                "League of Legends",
                "League of Legends (TM) Client",
                41,
                false,
            ),
        ];
        assert_eq!(
            owner_in(&windows, 5),
            Ok(Owner {
                pid: 41,
                name: "League of Legends — League of Legends (TM) Client".into(),
            })
        );
        assert!(owner_in(&windows, 6).is_err());
    }
}
