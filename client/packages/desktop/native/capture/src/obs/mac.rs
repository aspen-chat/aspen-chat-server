//! What macOS's application capture needs beside libobs: the applications it can be pointed at,
//! the display one of them is on, and its process's exit.
//!
//! OBS's `screen_capture` source captures an application (its `type` 2) through
//! ScreenCaptureKit, picture and sound from one stream, within one display, which its settings
//! must name (`display`, a `CGDirectDisplayID`, which the source keeps as the display's UUID);
//! without one it captures nothing. So the helper names the display that holds the
//! application's largest window as the capture starts. ScreenCaptureKit lists what can be
//! captured only for an app granted the Screen & System Audio Recording permission (System
//! Settings, Privacy & Security), which macOS asks of Aspen, the helper's responsible process.

use crate::{CaptureTarget, Result};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{SCDisplay, SCRunningApplication, SCShareableContent, SCWindow};
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::Duration;

/// How long ScreenCaptureKit may take to list what can be captured.
const TIMEOUT: Duration = Duration::from_secs(10);
/// `kCGNormalWindowLevel`: an application's own windows, as opposed to the menu bar, the Dock,
/// overlays, and the desktop.
const NORMAL_WINDOW_LAYER: isize = 0;
/// The smallest window, in points each way, that makes an application worth offering: smaller
/// ones are status items and helpers' placeholders, never something to share.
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
    format!("{text} ({PERMISSION})")
}

const PERMISSION: &str = "sharing a game or an application needs the Screen & System Audio Recording permission, granted to Aspen in System Settings, Privacy & Security";

/// Why applications are not listed while the Screen Recording permission is not given.
pub(super) fn needs_permission() -> String {
    let mut reason = PERMISSION.to_owned();
    reason[..1].make_ascii_uppercase();
    reason + "."
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// Whether this process's app may record the screen, asking nobody (macOS 10.15 and later).
    fn CGPreflightScreenCaptureAccess() -> bool;
}

/// Whether the Screen Recording permission is given, which ScreenCaptureKit needs; asks nobody,
/// so no prompt is raised.
pub(super) fn may_record_screen() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// An application window as this module reads it.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    bundle: String,
    name: String,
    pid: i32,
    frame: CGRect,
}

/// A window worth sharing: an application's own (on its normal layer), of a size someone could
/// mean. Windows off screen count: a game shown fullscreen in a Space of its own is off screen
/// while the sharer looks at Aspen to choose it, and so is a minimised window.
fn read_window(window: &SCWindow) -> Option<Window> {
    unsafe {
        if window.windowLayer() != NORMAL_WINDOW_LAYER {
            return None;
        }
        let frame = window.frame();
        if frame.size.width < MIN_WINDOW_POINTS || frame.size.height < MIN_WINDOW_POINTS {
            return None;
        }
        let application = window.owningApplication()?;
        Some(Window {
            bundle: application.bundleIdentifier().to_string(),
            name: application.applicationName().to_string(),
            pid: application.processID(),
            frame,
        })
    }
}

fn windows_of(content: &SCShareableContent) -> Vec<Window> {
    unsafe { content.windows() }
        .iter()
        .filter_map(|window| read_window(&window))
        .collect()
}

/// The applications to offer, one per bundle id (the value `screen_capture`'s `application`
/// setting takes), leaving out the processes `own_pids` names. Ordered by name as Unicode
/// lowercases it, then by bundle id, so the order is the same on every listing.
fn applications_of(windows: &[Window], own_pids: &[i32]) -> Vec<CaptureTarget> {
    let mut by_bundle: BTreeMap<&str, &str> = BTreeMap::new();
    for window in windows {
        if window.bundle.is_empty() || own_pids.contains(&window.pid) {
            continue;
        }
        by_bundle.entry(&window.bundle).or_insert(&window.name);
    }
    let mut targets: Vec<CaptureTarget> = by_bundle
        .into_iter()
        .map(|(bundle, name)| CaptureTarget {
            name: if name.is_empty() { bundle } else { name }.to_string(),
            value: bundle.to_string(),
        })
        .collect();
    targets.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.value.cmp(&b.value))
    });
    targets
}

/// The process ids that are Aspen's own: the helper's and the shell's that started it, whose
/// windows are Aspen's.
fn own_pids() -> Vec<i32> {
    [std::process::id(), std::os::unix::process::parent_id()]
        .into_iter()
        .filter_map(|pid| i32::try_from(pid).ok())
        .collect()
}

/// The applications with a window that can be shared, as `screen_capture` names them.
pub(super) fn applications() -> Result<Vec<CaptureTarget>> {
    let content = shareable_content()?;
    Ok(applications_of(&windows_of(&content), &own_pids()))
}

/// Where an application is as its capture starts: the display its largest window is on, and its
/// process when exactly one runs under its bundle id; with its name, for what the helper logs.
#[derive(Debug, PartialEq)]
pub(super) struct Placement {
    pub display: u32,
    pub pid: Option<i32>,
    pub name: String,
}

/// A display as this module reads it.
#[derive(Clone, Debug, PartialEq)]
struct Display {
    id: u32,
    frame: CGRect,
}

fn read_display(display: &SCDisplay) -> Display {
    unsafe {
        Display {
            id: display.displayID(),
            frame: display.frame(),
        }
    }
}

fn area(rect: &CGRect) -> f64 {
    rect.size.width.max(0.0) * rect.size.height.max(0.0)
}

fn overlap(a: &CGRect, b: &CGRect) -> f64 {
    let width =
        (a.origin.x + a.size.width).min(b.origin.x + b.size.width) - a.origin.x.max(b.origin.x);
    let height =
        (a.origin.y + a.size.height).min(b.origin.y + b.size.height) - a.origin.y.max(b.origin.y);
    width.max(0.0) * height.max(0.0)
}

/// The display that shows most of `bundle`'s largest window, and the one process running under
/// that bundle id, if only one does.
fn placement_of(
    windows: &[Window],
    displays: &[Display],
    pids: &[i32],
    bundle: &str,
) -> Result<Placement> {
    let largest = windows
        .iter()
        .filter(|window| window.bundle == bundle)
        .max_by(|a, b| area(&a.frame).total_cmp(&area(&b.frame)))
        .ok_or_else(|| format!("{bundle} has no window to share; open it, then share it again"))?;
    let display = displays
        .iter()
        .map(|display| (display, overlap(&display.frame, &largest.frame)))
        .filter(|(_, shown)| *shown > 0.0)
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(display, _)| display.id)
        .ok_or_else(|| format!("{}'s window is on no display", largest.name))?;
    let pid = match pids {
        [only] => Some(*only),
        _ => None,
    };
    Ok(Placement {
        display,
        pid,
        name: largest.name.clone(),
    })
}

/// Where the application `bundle` is right now.
pub(super) fn place(bundle: &str) -> Result<Placement> {
    let content = shareable_content()?;
    let displays: Vec<Display> = unsafe { content.displays() }
        .iter()
        .map(|display| read_display(&display))
        .collect();
    let mut pids: Vec<i32> = unsafe { content.applications() }
        .iter()
        .filter(|application: &Retained<SCRunningApplication>| unsafe {
            application.bundleIdentifier().to_string() == bundle
        })
        .map(|application| unsafe { application.processID() })
        .collect();
    pids.sort_unstable();
    pids.dedup();
    placement_of(&windows_of(&content), &displays, &pids, bundle)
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

    fn window(bundle: &str, name: &str, pid: i32, frame: CGRect) -> Window {
        Window {
            bundle: bundle.into(),
            name: name.into(),
            pid,
            frame,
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
    fn applications_are_listed_once_each_by_name_leaving_out_aspen() {
        let windows = [
            window(
                "com.riotgames.league",
                "League of Legends",
                40,
                rect(0.0, 0.0, 1920.0, 1080.0),
            ),
            window(
                "com.apple.Safari",
                "Safari",
                30,
                rect(0.0, 0.0, 800.0, 600.0),
            ),
            window(
                "com.apple.Safari",
                "Safari",
                30,
                rect(10.0, 10.0, 800.0, 600.0),
            ),
            window(
                "com.aspen-chat.client",
                "Aspen",
                7,
                rect(0.0, 0.0, 800.0, 600.0),
            ),
            window("", "Nameless bundle", 50, rect(0.0, 0.0, 800.0, 600.0)),
            window("org.example.untitled", "", 60, rect(0.0, 0.0, 800.0, 600.0)),
            window("org.example.ätna", "ätna", 61, rect(0.0, 0.0, 800.0, 600.0)),
        ];
        let listed = applications_of(&windows, &[7, 8]);
        let names: Vec<_> = listed
            .iter()
            .map(|t| (t.name.as_str(), t.value.as_str()))
            .collect();
        // By code point once lowercased, the same in every language, so "ätna" follows the
        // names written in ASCII.
        assert_eq!(
            names,
            [
                ("League of Legends", "com.riotgames.league"),
                ("org.example.untitled", "org.example.untitled"),
                ("Safari", "com.apple.Safari"),
                ("ätna", "org.example.ätna"),
            ]
        );
    }

    #[test]
    fn the_display_is_the_one_showing_most_of_the_largest_window() {
        let displays = [
            Display {
                id: 1,
                frame: rect(0.0, 0.0, 1920.0, 1080.0),
            },
            Display {
                id: 2,
                frame: rect(1920.0, 0.0, 2560.0, 1440.0),
            },
        ];
        let windows = [
            window(
                "com.riotgames.league",
                "League",
                40,
                rect(100.0, 100.0, 400.0, 300.0),
            ),
            window(
                "com.riotgames.league",
                "League",
                40,
                rect(1800.0, 0.0, 2000.0, 1200.0),
            ),
            window(
                "com.apple.Safari",
                "Safari",
                30,
                rect(0.0, 0.0, 3000.0, 1000.0),
            ),
        ];
        assert_eq!(
            placement_of(&windows, &displays, &[40], "com.riotgames.league"),
            Ok(Placement {
                display: 2,
                pid: Some(40),
                name: "League".into(),
            })
        );
    }

    #[test]
    fn several_processes_under_one_bundle_id_are_not_watched() {
        let displays = [Display {
            id: 1,
            frame: rect(0.0, 0.0, 1920.0, 1080.0),
        }];
        let windows = [window(
            "org.example.app",
            "App",
            40,
            rect(0.0, 0.0, 800.0, 600.0),
        )];
        assert_eq!(
            placement_of(&windows, &displays, &[40, 41], "org.example.app").map(|p| p.pid),
            Ok(None)
        );
        assert_eq!(
            placement_of(&windows, &displays, &[], "org.example.app").map(|p| p.pid),
            Ok(None)
        );
    }

    #[test]
    fn an_application_without_a_window_or_off_every_display_is_refused() {
        let displays = [Display {
            id: 1,
            frame: rect(0.0, 0.0, 1920.0, 1080.0),
        }];
        let windows = [window(
            "org.example.app",
            "App",
            40,
            rect(-5000.0, 0.0, 800.0, 600.0),
        )];
        assert!(placement_of(&windows, &displays, &[40], "org.example.other").is_err());
        assert!(placement_of(&windows, &displays, &[40], "org.example.app").is_err());
    }
}
