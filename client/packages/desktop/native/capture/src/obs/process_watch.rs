//! Ending a capture when the program it shows exits: a game quit while its share runs leaves
//! nothing to show, so the share ends on its own (`crate::end_on_its_own`) rather than sending
//! black. The program is known by its process, held open from the start, never by its window,
//! which a game may close and open again (switching to fullscreen) without quitting.

use super::running_serial;
use std::ffi::c_void;
use std::time::Duration;

/// How often the watcher looks up from its wait to see whether its capture still runs.
const POLL: Duration = Duration::from_millis(250);

const SYNCHRONIZE: u32 = 0x0010_0000;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
/// Longer than any title, class, or path these are asked for.
const TEXT: usize = 1024;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(
        callback: unsafe extern "system" fn(*mut c_void, isize) -> i32,
        param: isize,
    ) -> i32;
    fn IsWindowVisible(window: *mut c_void) -> i32;
    fn GetWindowTextW(window: *mut c_void, text: *mut u16, length: i32) -> i32;
    fn GetClassNameW(window: *mut c_void, name: *mut u16, length: i32) -> i32;
    fn GetWindowThreadProcessId(window: *mut c_void, process: *mut u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, process: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(
        process: *mut c_void,
        flags: u32,
        name: *mut u16,
        length: *mut u32,
    ) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

/// The window a capture's `window` setting names, as OBS writes it: `title:class:executable`,
/// each part with `#` written `#22` and `:` written `#3A`.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    title: String,
    class: String,
    executable: String,
}

fn target_of(value: &str) -> Option<Target> {
    let decode = |part: &str| part.replace("#3A", ":").replace("#22", "#");
    let mut parts = value.split(':');
    let (Some(title), Some(class), Some(executable), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some(Target {
        title: decode(title),
        class: decode(class),
        executable: decode(executable),
    })
}

/// A visible top-level window, as it stands now.
struct Window {
    handle: *mut c_void,
    process: u32,
    title: String,
    class: String,
    executable: Option<String>,
}

fn text(read: impl FnOnce(*mut u16, i32) -> i32) -> String {
    let mut buffer = [0u16; TEXT];
    let length = read(buffer.as_mut_ptr(), TEXT as i32).max(0) as usize;
    String::from_utf16_lossy(&buffer[..length.min(TEXT)])
}

/// The file name of `process`'s executable, as OBS names it in a window's setting.
fn executable_of(process: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if handle.is_null() {
            return None;
        }
        let mut buffer = [0u16; TEXT];
        let mut length = TEXT as u32;
        let read = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
        CloseHandle(handle);
        if read == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        std::path::Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }
}

unsafe extern "system" fn collect(window: *mut c_void, param: isize) -> i32 {
    let windows = unsafe { &mut *(param as *mut Vec<Window>) };
    unsafe {
        if IsWindowVisible(window) == 0 {
            return 1;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        windows.push(Window {
            handle: window,
            process,
            title: text(|buffer, length| GetWindowTextW(window, buffer, length)),
            class: text(|buffer, length| GetClassNameW(window, buffer, length)),
            executable: None,
        });
    }
    1
}

/// The windows `target` names: those with its title, class, and executable, or, when no window
/// has the title any longer (a game's changes as it runs), those with its class and executable.
fn windows_of(target: &Target) -> Result<Vec<Window>, String> {
    let mut windows: Vec<Window> = Vec::new();
    if unsafe { EnumWindows(collect, &mut windows as *mut Vec<Window> as isize) } == 0 {
        return Err("the windows could not be listed".into());
    }
    windows.retain(|window| window.class == target.class);
    for window in &mut windows {
        window.executable = executable_of(window.process);
    }
    windows.retain(|window| window.executable.as_deref() == Some(target.executable.as_str()));
    if windows.iter().any(|window| window.title == target.title) {
        windows.retain(|window| window.title == target.title);
    }
    Ok(windows)
}

/// The window the capture `settings` (a source's settings as JSON) name in their `window`, as
/// libobs reads it: an error when none matches, or several of different processes do.
pub(super) fn window_named(settings: &str) -> Result<*mut c_void, String> {
    let target = target_in(settings).ok_or("the capture names no window")?;
    process_of(&target)?;
    windows_of(&target)?
        .first()
        .map(|window| window.handle)
        .ok_or_else(|| format!("no window of {} is open", target.executable))
}

/// The one process whose window the capture `settings` (a source's settings as JSON) name, with
/// its executable's file name.
pub(super) fn process_named(settings: &str) -> Result<(u32, String), String> {
    let target = target_in(settings).ok_or("the capture names no window")?;
    Ok((process_of(&target)?, target.executable))
}

/// The window a source's settings (as JSON) name in their `window`.
fn target_in(settings: &str) -> Option<Target> {
    let settings: serde_json::Value = serde_json::from_str(settings).ok()?;
    target_of(settings.get("window")?.as_str()?)
}

/// The one process whose window `target` names (`windows_of`), only when the windows that
/// match all belong to one process.
fn process_of(target: &Target) -> Result<u32, String> {
    let mut processes: Vec<u32> = windows_of(target)?
        .iter()
        .map(|window| window.process)
        .collect();
    processes.sort_unstable();
    processes.dedup();
    match processes.as_slice() {
        [process] => Ok(*process),
        [] => Err(format!("no window of {} is open", target.executable)),
        _ => Err(format!(
            "{} processes of {} have such a window",
            processes.len(),
            target.executable
        )),
    }
}

/// Ends the capture `serial` once the program whose window `settings` names exits; says so
/// and does nothing when that program cannot be told apart.
pub(super) fn watch_process(serial: u64, settings: Option<String>) {
    let Some(target) = settings.as_deref().and_then(target_in) else {
        eprintln!("aspen-capture: the capture names no window, so it will not end when one closes");
        return;
    };
    let _ = std::thread::Builder::new()
        .name("aspen-process-watch".into())
        .spawn(move || {
            let process = match process_of(&target) {
                Ok(process) => process,
                Err(reason) => {
                    eprintln!(
                        "aspen-capture: the capture will not end when its program exits: {reason}"
                    );
                    return;
                }
            };
            let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, process) };
            if handle.is_null() {
                eprintln!(
                    "aspen-capture: the capture will not end when its program exits: process \
                     {process} could not be opened"
                );
                return;
            }
            eprintln!(
                "aspen-capture: the capture ends when {} (process {process}) exits",
                target.executable
            );
            loop {
                match unsafe { WaitForSingleObject(handle, POLL.as_millis() as u32) } {
                    WAIT_OBJECT_0 => {
                        unsafe { CloseHandle(handle) };
                        crate::end_on_its_own(
                            serial,
                            format!("{} (process {process}) exited", target.executable),
                        );
                        return;
                    }
                    WAIT_TIMEOUT if running_serial() == Some(serial) => {}
                    WAIT_TIMEOUT => {
                        unsafe { CloseHandle(handle) };
                        return;
                    }
                    failed => {
                        unsafe { CloseHandle(handle) };
                        eprintln!(
                            "aspen-capture: waiting on process {process} failed ({failed}); the \
                             capture will not end when it exits"
                        );
                        return;
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_setting_is_read_as_obs_writes_it() {
        assert_eq!(
            target_of(
                "Cyberpunk 2077 (C) 2020 by CD Projekt RED:W2ViewportClass:Cyberpunk2077.exe"
            ),
            Some(Target {
                title: "Cyberpunk 2077 (C) 2020 by CD Projekt RED".into(),
                class: "W2ViewportClass".into(),
                executable: "Cyberpunk2077.exe".into(),
            })
        );
        assert_eq!(
            target_of("#22computer-junk | Time#3A 3#3A00:Chrome_WidgetWin_1:Discord.exe"),
            Some(Target {
                title: "#computer-junk | Time: 3:00".into(),
                class: "Chrome_WidgetWin_1".into(),
                executable: "Discord.exe".into(),
            })
        );
    }

    #[test]
    #[ignore = "reads this machine's windows: run with --ignored on a Windows desktop"]
    fn the_desktop_window_is_found_by_its_process() {
        let target = target_of("Program Manager:Progman:explorer.exe").unwrap();
        let process = process_of(&target).expect("Explorer's desktop window");
        assert_ne!(process, 0);
        let missing = target_of("No such window:AspenNoSuchClass:aspen-none.exe").unwrap();
        assert!(process_of(&missing).is_err());
    }

    #[test]
    fn a_setting_without_three_parts_names_no_window() {
        for value in ["", "title", "title:class", "a:b:c:d"] {
            assert_eq!(target_of(value), None, "{value}");
        }
    }
}
