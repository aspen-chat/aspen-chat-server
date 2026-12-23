//! Game and window capture for the Aspen desktop shell.
//!
//! On Windows and macOS the capture is libobs's (`obs`): on Windows its game hook reaches games
//! that ordinary display capture cannot, and on macOS its application capture follows every
//! window of the game, picture and sound together. Both are encoded and sent straight to the
//! voice server over a WebRTC connection of the helper's own (`rtp`), whose offers the shell's
//! main process passes in and whose answers it passes back; the media never passes through the
//! shell or the browser.
//!
//! On Linux the picture comes from the browser's own screen share instead, since only the
//! process owning the requesting window can raise the desktop portal that picks what to show,
//! and the helper captures only the sound (`startAudio`): one application's streams from the
//! PipeWire graph (`pipewire_audio`), encoded as Opus with libopus (`app_audio`). That build
//! links no libobs; the `libobs` feature adds the picture path for developing it.
//!
//! It is a process of its own rather than a Node addon because x264's aligned allocations
//! trip the allocator every Electron process runs on, and because a crash in native capture
//! code should cost the capture, not the app.
//!
//! The protocol: stdin carries one JSON request per line (`Request`), the pipe the helper was
//! started with as its stdout one JSON reply per line (`Reply`), and nothing else: `reply_pipe`
//! takes it for the replies and points the process's stdout at stderr, where whatever a library
//! prints goes. Every request with an `id` is answered, one that cannot be read with `failed`.
//! One capture runs at a time.
//!
//! On Windows it is a GUI-subsystem program, so starting it opens no console window. The C
//! runtime takes up the standard handles the shell starts it with whatever the subsystem, so the
//! pipes work the same.

#![allow(clippy::missing_safety_doc)]
#![windows_subsystem = "windows"]

#[cfg(target_os = "linux")]
mod app_audio;
#[cfg(obs)]
mod obs;
#[cfg(target_os = "linux")]
mod pipewire_audio;
mod rtp;

use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::sync::Mutex;

type Result<T> = std::result::Result<T, String>;

/// One thing a capture source can be pointed at, as the source's own window list names it.
#[derive(Serialize)]
pub struct CaptureTarget {
    pub name: String,
    /// The value the source's window setting takes to capture it.
    pub value: String,
}

/// The capture source this platform uses for games, and what it can be pointed at.
#[derive(Serialize)]
pub struct CaptureKind {
    /// The libobs source id, such as `game_capture`.
    pub kind: String,
    /// The setting that names the window, when `targets` is how one is chosen.
    pub property: String,
    pub targets: Vec<CaptureTarget>,
    /// The audio source that captures the window's application, when this platform has one.
    pub audio: Option<AudioKind>,
    /// Why `targets` could not be listed, when they could not: on macOS, the Screen Recording
    /// permission, which a quiet listing does not ask for and ScreenCaptureKit needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// An audio source and how it is pointed at an application: through `property`, which takes
/// the same value as the video source's window setting, when `targets` is absent; otherwise
/// by one of `targets`, chosen on its own, because the platform names applications playing
/// sound in a vocabulary of its own (Linux, where a PipeWire node is not a window).
#[derive(Serialize)]
pub struct AudioKind {
    pub kind: String,
    pub property: String,
    pub targets: Option<Vec<AudioTarget>>,
}

/// An application playing sound: its name (empty when it gave none), its process id, and the
/// settings that make the audio source capture it.
#[derive(Serialize, Debug, PartialEq)]
pub struct AudioTarget {
    pub name: String,
    pub pid: Option<u32>,
    pub settings: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartOptions {
    /// The libobs source id to create.
    pub kind: String,
    /// The source's settings as a JSON object, in the source's own vocabulary.
    #[serde(default)]
    pub settings: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
    /// Where OBS's plugins are, when not the build-time default.
    #[serde(default)]
    pub plugin_dir: Option<String>,
    /// Where OBS's data (`libobs/` effects, `obs-plugins/`) is, when not the build-time default.
    #[serde(default)]
    pub data_dir: Option<String>,
    /// The voice server's first offer of the capture connection, which the capture answers.
    pub offer: String,
    /// The application's audio: the source that captures it, when this platform has one for
    /// the target, sent as Opus on the same connection.
    #[serde(default)]
    pub audio: Option<AudioOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOptions {
    /// The audio source id: a libobs source such as `wasapi_process_output_capture`, empty for
    /// the sound the picture's own source makes (macOS's `screen_capture`, a media file), or on
    /// Linux `APPLICATION_AUDIO`.
    pub kind: String,
    /// Its settings as a JSON object.
    #[serde(default)]
    pub settings: Option<String>,
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
}

/// A capture of sound alone, for where the picture comes from elsewhere: on Linux the browser's
/// own screen share, since only the process owning the requesting window can raise the desktop
/// portal that picks what to show.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioStart {
    pub audio: AudioOptions,
    /// The voice server's first offer of the capture connection, which the capture answers.
    pub offer: String,
    #[serde(default)]
    pub plugin_dir: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
}

/// The audio source that captures one application chosen on its own, rather than the
/// application behind a captured window: the PipeWire capture on Linux, named as the catalogue
/// and `startAudio` name it.
#[cfg(target_os = "linux")]
const APPLICATION_AUDIO: Option<&str> = Some("aspen_pipewire_app_audio");
#[cfg(not(target_os = "linux"))]
const APPLICATION_AUDIO: Option<&str> = None;

/// The applications playing sound right now; `None` when they cannot be listed (no PipeWire
/// socket), which leaves the platform without application audio.
#[cfg(target_os = "linux")]
fn playing_applications() -> Option<Vec<AudioTarget>> {
    match pipewire_audio::playing_applications() {
        Ok(targets) => Some(targets),
        Err(error) => {
            eprintln!("aspen-capture: application audio unavailable: {error}");
            None
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn playing_applications() -> Option<Vec<AudioTarget>> {
    None
}

/// What this platform can capture right now: the game capture kinds with the windows each can
/// be pointed at, and the applications whose sound can be captured on its own.
struct Catalogue {
    kinds: Vec<CaptureKind>,
    application_audio: Option<AudioKind>,
}

fn catalogue(
    plugin_dir: Option<&String>,
    data_dir: Option<&String>,
    quiet: bool,
) -> Result<Catalogue> {
    #[cfg(obs)]
    let kinds = obs::capture_kinds(plugin_dir, data_dir, quiet)?;
    #[cfg(not(obs))]
    let kinds = {
        let _ = (plugin_dir, data_dir, quiet);
        Vec::new()
    };
    let application_audio = APPLICATION_AUDIO.and_then(|kind| {
        playing_applications().map(|targets| AudioKind {
            kind: kind.to_string(),
            property: String::new(),
            targets: Some(targets),
        })
    });
    Ok(Catalogue {
        kinds,
        application_audio,
    })
}

/// Starts capturing a picture, with the application's sound when asked; answers with the id of
/// the libobs encoder the picture goes through.
fn start_capture(options: StartOptions) -> Result<&'static str> {
    #[cfg(obs)]
    {
        obs::start_capture(options)
    }
    #[cfg(not(obs))]
    {
        let _ = options;
        Err("this build captures only sound; the picture is the browser's screen share".into())
    }
}

/// Starts capturing one application's sound alone.
fn start_audio_capture(options: AudioStart) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if Some(options.audio.kind.as_str()) != APPLICATION_AUDIO {
            return Err(format!(
                "this platform has no audio source of kind {}",
                options.audio.kind
            ));
        }
        eprintln!(
            "aspen-capture: capturing one application's sound from PipeWire ({}); the picture is \
             the browser's own screen share",
            options.audio.settings.as_deref().unwrap_or("no settings")
        );
        app_audio::start(&options.audio)
    }
    #[cfg(not(target_os = "linux"))]
    {
        obs::start_audio_capture(options)
    }
}

/// Stops the capture, if one runs, and its connection. Safe to call at any time.
fn stop_capture() {
    #[cfg(target_os = "linux")]
    app_audio::stop();
    #[cfg(obs)]
    obs::stop_capture();
    rtp::close();
}

/// Answers the capture connection's first offer and starts the capture with `start`, which
/// sends on that connection; answers with the connection's answer and what `start` gave.
fn answer_and_start<T>(offer: &str, start: impl FnOnce() -> Result<T>) -> Result<(String, T)> {
    let answer = rtp::connect(offer)?;
    match start() {
        Ok(started) => Ok((answer, started)),
        Err(reason) => {
            rtp::close();
            Err(reason)
        }
    }
}

/// Stops any capture and whatever must be shut down at the end of the process.
fn shutdown() {
    stop_capture();
    #[cfg(obs)]
    obs::shutdown();
}

// ---------------------------------------------------------------------------------------------
// The process

/// `rename_all` names the variants' tags and `rename_all_fields` their fields, both as the
/// shell writes them (`pluginDir`).
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Request {
    Kinds {
        id: u64,
        #[serde(default)]
        plugin_dir: Option<String>,
        #[serde(default)]
        data_dir: Option<String>,
        /// Lists without asking the person for a permission the system has not given (macOS's
        /// Screen Recording, whose prompt ScreenCaptureKit raises), for a listing nobody asked
        /// for, such as the one a call makes as it is joined; a kind it cannot list then says
        /// why. Absent, the listing asks, as a person asking to share a game expects.
        #[serde(default)]
        quiet: bool,
    },
    Start {
        id: u64,
        options: Box<StartOptions>,
    },
    /// A capture of the application's sound alone, the picture coming from elsewhere.
    StartAudio {
        id: u64,
        options: Box<AudioStart>,
    },
    /// A later offer of the running capture's connection.
    Answer {
        id: u64,
        offer: String,
    },
    Stop {
        id: u64,
    },
    Shutdown,
}

#[derive(Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Reply {
    Kinds {
        id: u64,
        kinds: Vec<CaptureKind>,
        application_audio: Option<AudioKind>,
        /// Whether this helper can capture a picture at all (a build with libobs).
        pictures: bool,
    },
    Done {
        id: u64,
        /// The libobs encoder a started picture goes through (`obs_nvenc_h264_tex`, `obs_x264`,
        /// and the rest of `obs::capture::VIDEO_ENCODERS`); absent on every other reply.
        #[serde(skip_serializing_if = "Option::is_none")]
        encoder: Option<&'static str>,
        /// The capture connection's answer to the offer a start or an `answer` carried;
        /// absent on every other reply.
        #[serde(skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    Failed {
        id: u64,
        reason: String,
    },
    /// The running capture ended on its own (`end_on_its_own`), answering no request.
    #[cfg(obs)]
    Ended {
        reason: String,
    },
}

/// What is read of a request that is not a `Request`: the id its failure is answered to.
#[derive(Deserialize)]
struct Addressed {
    id: u64,
}

/// The reply to a line that is not a `Request`: `failed`, to the id it carries; none when it
/// carries none, since nothing waits for an answer to it.
fn unreadable(line: &str, error: &serde_json::Error) -> Option<Reply> {
    let Addressed { id } = serde_json::from_str(line).ok()?;
    Some(Reply::Failed {
        id,
        reason: format!("the capture helper could not read the request: {error}"),
    })
}

unsafe extern "C" {
    #[cfg_attr(windows, link_name = "_dup2")]
    fn dup2(from: std::ffi::c_int, to: std::ffi::c_int) -> std::ffi::c_int;
}

/// The pipe the replies are written to: a duplicate of the stdout the process was started
/// with, after which stdout itself is pointed at stderr. libobs's default log handler, its
/// modules, and any other library print to the C runtime's stdout, and a line of theirs among
/// the replies is one the shell cannot read.
fn reply_pipe() -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    let replies = {
        use std::os::fd::AsFd;
        std::io::stdout().as_fd().try_clone_to_owned()?
    };
    #[cfg(windows)]
    let replies = {
        use std::os::windows::io::AsHandle;
        std::io::stdout().as_handle().try_clone_to_owned()?
    };
    // The C runtime on Windows ends the process when handed a descriptor that is not open, so
    // stderr is only used there when the process has one.
    #[cfg(windows)]
    let has_stderr = {
        use std::os::windows::io::AsRawHandle;
        !std::io::stderr().as_raw_handle().is_null()
    };
    #[cfg(not(windows))]
    let has_stderr = true;
    if !has_stderr || unsafe { dup2(2, 1) } == -1 {
        eprintln!("aspen-capture: stdout could not be pointed at stderr");
    }
    Ok(replies.into())
}

/// The reply pipe, shared by the request loop and whatever ends a capture on its own
/// (`end_on_its_own`); each reply is written whole under its lock, so no two interleave.
static REPLIES: Mutex<Option<std::io::BufWriter<std::fs::File>>> = Mutex::new(None);

/// Writes one reply as a line; false when the shell no longer reads them.
fn send(reply: &Reply) -> bool {
    let json = serde_json::to_string(reply).expect("reply serialises");
    let mut replies = REPLIES.lock().expect("reply pipe lock");
    let Some(out) = replies.as_mut() else {
        return false;
    };
    writeln!(out, "{json}").and_then(|()| out.flush()).is_ok()
}

/// Held while a request is handled, and while a capture is ended on its own, so the capture an
/// ending checks is the one it stops, never one a request started meanwhile.
static CONTROL: Mutex<()> = Mutex::new(());

/// Ends the capture `serial` on its own, for `reason`, if it is still the one running, and tells
/// the shell, so the page stops its share; no request asked for this, and none is answered.
#[cfg(obs)]
pub fn end_on_its_own(serial: u64, reason: String) {
    let control = CONTROL.lock().expect("control lock");
    if obs::running_serial() != Some(serial) {
        return;
    }
    stop_capture();
    drop(control);
    eprintln!("aspen-capture: the capture ended: {reason}");
    send(&Reply::Ended { reason });
}

fn main() {
    match reply_pipe() {
        Ok(replies) => {
            *REPLIES.lock().expect("reply pipe lock") = Some(std::io::BufWriter::new(replies));
        }
        Err(error) => {
            eprintln!("aspen-capture: no pipe to reply on: {error}");
            return;
        }
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("aspen-capture: unreadable request: {error}");
                match unreadable(&line, &error) {
                    Some(reply) if !send(&reply) => break,
                    _ => continue,
                }
            }
        };
        let control = CONTROL.lock().expect("control lock");
        let reply = match request {
            Request::Kinds {
                id,
                plugin_dir,
                data_dir,
                quiet,
            } => match catalogue(plugin_dir.as_ref(), data_dir.as_ref(), quiet) {
                Ok(catalogue) => Reply::Kinds {
                    id,
                    kinds: catalogue.kinds,
                    application_audio: catalogue.application_audio,
                    pictures: cfg!(obs),
                },
                Err(reason) => Reply::Failed { id, reason },
            },
            Request::Start { id, options } => {
                stop_capture();
                let offer = options.offer.clone();
                match answer_and_start(&offer, || start_capture(*options)) {
                    Ok((answer, encoder)) => Reply::Done {
                        id,
                        encoder: Some(encoder),
                        answer: Some(answer),
                    },
                    Err(reason) => Reply::Failed { id, reason },
                }
            }
            Request::StartAudio { id, options } => {
                stop_capture();
                let offer = options.offer.clone();
                match answer_and_start(&offer, || start_audio_capture(*options)) {
                    Ok((answer, ())) => Reply::Done {
                        id,
                        encoder: None,
                        answer: Some(answer),
                    },
                    Err(reason) => Reply::Failed { id, reason },
                }
            }
            Request::Answer { id, offer } => match rtp::renegotiate(&offer) {
                Ok(answer) => Reply::Done {
                    id,
                    encoder: None,
                    answer: Some(answer),
                },
                Err(reason) => Reply::Failed { id, reason },
            },
            Request::Stop { id } => {
                stop_capture();
                Reply::Done {
                    id,
                    encoder: None,
                    answer: None,
                }
            }
            Request::Shutdown => break,
        };
        drop(control);
        if !send(&reply) {
            break;
        }
    }
    // stdin closed or a shutdown asked for: end the capture and whatever it needed.
    shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_cannot_be_read_is_answered_to_its_id() {
        let line =
            r#"{"type":"start","id":7,"options":{"kind":"game_capture","width":-1,"offer":""}}"#;
        let error = serde_json::from_str::<Request>(line)
            .err()
            .expect("unreadable");
        let reply = unreadable(line, &error).expect("answered");
        let reply = serde_json::to_value(&reply).unwrap();
        assert_eq!(reply["type"], "failed");
        assert_eq!(reply["id"], 7);
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .starts_with("the capture helper could not read the request: ")
        );
        let unknown = r#"{"type":"pause","id":8}"#;
        let error = serde_json::from_str::<Request>(unknown)
            .err()
            .expect("unreadable");
        assert_eq!(
            serde_json::to_value(unreadable(unknown, &error).unwrap()).unwrap()["id"],
            8
        );
    }

    #[test]
    fn a_listing_reads_the_directories_as_the_shell_names_them() {
        let line =
            r#"{"type":"kinds","id":3,"pluginDir":"C:/obs/plugins","dataDir":"C:/obs/data"}"#;
        let Ok(Request::Kinds {
            id,
            plugin_dir,
            data_dir,
            quiet,
        }) = serde_json::from_str::<Request>(line)
        else {
            panic!("a listing");
        };
        assert_eq!(id, 3);
        assert_eq!(plugin_dir.as_deref(), Some("C:/obs/plugins"));
        assert_eq!(data_dir.as_deref(), Some("C:/obs/data"));
        assert!(
            !quiet,
            "a listing that does not say may ask for a permission"
        );
        let Ok(Request::Kinds { quiet, .. }) =
            serde_json::from_str::<Request>(r#"{"type":"kinds","id":4,"quiet":true}"#)
        else {
            panic!("a quiet listing");
        };
        assert!(quiet);
    }

    #[test]
    fn a_kind_says_why_it_lists_nothing_only_when_it_cannot() {
        let kind = |unavailable: Option<&str>| {
            serde_json::to_value(CaptureKind {
                kind: "screen_capture".to_owned(),
                property: "application".to_owned(),
                targets: Vec::new(),
                audio: None,
                unavailable: unavailable.map(str::to_owned),
            })
            .unwrap()
        };
        assert!(kind(None).get("unavailable").is_none());
        assert_eq!(kind(Some("no permission"))["unavailable"], "no permission");
    }

    #[test]
    fn a_listing_names_its_fields_as_the_shell_reads_them() {
        let reply = Reply::Kinds {
            id: 4,
            kinds: Vec::new(),
            application_audio: None,
            pictures: true,
        };
        let reply = serde_json::to_value(&reply).unwrap();
        assert_eq!(reply["type"], "kinds");
        assert!(
            reply
                .get("applicationAudio")
                .is_some_and(|audio| audio.is_null())
        );
        assert_eq!(reply["pictures"], true);
    }

    #[test]
    fn a_line_without_an_id_is_answered_to_no_one() {
        for line in ["not json", r#"{"type":"start"}"#, r#"{"id":"seven"}"#] {
            let error = serde_json::from_str::<Request>(line)
                .err()
                .expect("unreadable");
            assert!(unreadable(line, &error).is_none(), "{line}");
        }
    }
}
