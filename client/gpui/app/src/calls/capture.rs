//! The capture helper `aspen-capture` (`client/packages/desktop/native/capture`), the Electron
//! shell's own, driven here over the same line protocol (`gameCapture.ts` in the shell's main
//! process drives it there): a process of its own, so a crash in native capture costs the
//! capture and not the app, spawned on first use from beside the app's executable, or
//! `ASPEN_CAPTURE` names it. The app links nothing of it, nor of libobs.
//!
//! Each request is one JSON line on its input, and the helper answers each that carries an `id`
//! with one line on its output (`game_capture::Reply`); a line there that is no reply is logged
//! and passed over. Its error output, its own lines and its libraries', goes to the app's log
//! under [`LOG_TARGET`]. Only what its last listing offered may be started
//! (`game_capture::Offered`), and one capture runs at a time, owned by the [`Capture`] that
//! started it: only that owner answers the capture connection's later offers or stops it, it
//! stops when the owner is dropped, and it is told when the capture ends without being asked
//! to, by an `ended` line or by the helper exiting. Closing its input ends the helper, which
//! happens when the app exits.
//!
//! A capture is a picture (`start`: libobs's capture of a window or an application, or in a
//! development build the test clip, with its sound when asked), which the helper captures on
//! macOS, and on Linux in a build with its `libobs` feature; or one application's sound alone
//! (`startAudio`, from PipeWire on Linux), beside a picture the app shares itself. On macOS the
//! helper ships in the app's bundle with OBS's modules in its `Contents/PlugIns`, which every
//! request names.

use aspen_client_core::game_capture::{CaptureChoice, Catalogue, Offered, Reply};
use futures::channel::oneshot;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use voice_client::outside::{CaptureOffer, OutsideSender};

/// The log target the helper's own lines, and its end, are logged under, which the desktop
/// app's log file names as their source.
pub const LOG_TARGET: &str = "capture";

/// The environment variable naming the helper to run in place of the one beside the app.
const HELPER_VARIABLE: &str = "ASPEN_CAPTURE";

/// The environment variable naming a clip a development build offers as a test pattern.
const TEST_MEDIA_VARIABLE: &str = "ASPEN_TEST_MEDIA";

/// Told that the capture it owns ended without being asked to.
pub type Ended = Arc<dyn Fn() + Send + Sync>;

/// The app's one helper, shared by every account's calls, as the shell's main process has one.
#[derive(Clone)]
pub struct Helper(Arc<Shared>);

struct Shared {
    /// The helper's executable; `None` where there is none, and then nothing is offered.
    path: Option<PathBuf>,
    /// What it is started with.
    args: Vec<PathBuf>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    /// Counts the helpers started, so what a helper that has exited says is not taken for its
    /// successor's.
    generation: u64,
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<Result<Reply, String>>>,
    offered: Offered,
    /// The capture running, or being started, and who owns it.
    owner: Option<Owner>,
}

struct Running {
    requests: Sender<String>,
    generation: u64,
}

struct Owner {
    token: u64,
    ended: Ended,
}

/// The app's helper, as [`helper`] finds it; a driver sets one of its own.
#[derive(Clone)]
pub struct CallCapture(pub Helper);

impl gpui_kit::Global for CallCapture {}

/// The app's helper: the one `CallCapture` holds, which is the installed one from first use.
pub fn helper(cx: &mut gpui_kit::App) -> Helper {
    if let Some(CallCapture(helper)) = cx.try_global::<CallCapture>() {
        return helper.clone();
    }
    let helper = Helper::installed();
    cx.set_global(CallCapture(helper.clone()));
    helper
}

impl Helper {
    /// The helper this install has: `ASPEN_CAPTURE`, or `aspen-capture` beside the app's
    /// executable; one that is not there is no helper.
    pub fn installed() -> Helper {
        Helper::at(Helper::installed_path())
    }

    /// Where OBS's modules are, for the requests to name, where the app bundle has them.
    fn plugins(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let plugins = bundled_plugins(self.0.path.as_deref()?)?;
            Some(plugins.to_string_lossy().into_owned())
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn installed_path() -> Option<PathBuf> {
        std::env::var_os(HELPER_VARIABLE)
            .map(PathBuf::from)
            .or_else(|| {
                let app = std::env::current_exe().ok()?;
                Some(app.with_file_name(format!("aspen-capture{}", std::env::consts::EXE_SUFFIX)))
            })
            .filter(|path| path.is_file())
    }

    /// The helper at `path`, or none.
    pub fn at(path: Option<PathBuf>) -> Helper {
        Helper(Arc::new(Shared {
            path,
            args: Vec::new(),
            state: Mutex::new(State::default()),
        }))
    }

    /// A stand-in helper, a script `shell` runs: run rather than executed, as a file just
    /// written can still be open in a process another test forked, which refuses its execution.
    #[cfg(test)]
    fn script(shell: PathBuf, script: PathBuf) -> Helper {
        Helper(Arc::new(Shared {
            path: Some(shell),
            args: vec![script],
            state: Mutex::new(State::default()),
        }))
    }

    /// Whether there is a helper to ask; without one the app offers the screen alone.
    pub fn available(&self) -> bool {
        self.0.path.is_some()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What the helper can capture now, which is then all it may be asked to start. A `quiet`
    /// listing asks the system for no permission it has not given (macOS's Screen Recording,
    /// whose prompt listing applications would raise), so it can be made with nobody asking to
    /// share: a kind it cannot list says why (`CaptureKind::unavailable`).
    pub async fn kinds(&self, quiet: bool) -> Result<Catalogue, String> {
        let mut request = serde_json::json!({ "type": "kinds", "quiet": quiet });
        if let Some(plugins) = self.plugins() {
            request["pluginDir"] = plugins.into();
        }
        let listed = self.request(request)?.await?;
        let Reply::Kinds {
            kinds,
            application_audio,
            pictures,
            ..
        } = listed
        else {
            return Err(format!(
                "the capture helper answered a listing with {listed:?}"
            ));
        };
        let catalogue = Catalogue::of(kinds, application_audio, pictures, test_media());
        self.state().offered = Offered::of(&catalogue);
        Ok(catalogue)
    }

    /// Starts `asked`, sent on the capture connection `offer` opens; answers with the
    /// connection's answer. The capture is `token`'s from the moment it is asked for, so a stop
    /// that comes before the answer stops it too.
    async fn start_capture(
        &self,
        token: u64,
        ended: Ended,
        asked: &Asked,
        offer: &str,
    ) -> Result<String, String> {
        let request = {
            let mut state = self.state();
            asked.offered(&state.offered)?;
            state.owner = Some(Owner { token, ended });
            drop(state);
            self.request(asked.request(offer, self.plugins()))
        };
        let started = match request {
            Ok(reply) => reply.await,
            Err(error) => Err(error),
        };
        if started.is_err() {
            let mut state = self.state();
            if state
                .owner
                .as_ref()
                .is_some_and(|owner| owner.token == token)
            {
                state.owner = None;
            }
        }
        answer_of(started?)
    }

    /// Answers a later offer of the running capture's connection, which only its owner may.
    async fn answer(&self, token: u64, offer: &str) -> Result<String, String> {
        if !self.owns(token) {
            return Err("no capture of this call is running".to_owned());
        }
        answer_of(
            self.request(serde_json::json!({ "type": "answer", "offer": offer }))?
                .await?,
        )
    }

    fn owns(&self, token: u64) -> bool {
        self.state()
            .owner
            .as_ref()
            .is_some_and(|owner| owner.token == token)
    }

    /// Stops `token`'s capture and its connection; nothing when it owns none.
    fn stop(&self, token: u64) {
        let mut state = self.state();
        if !state
            .owner
            .as_ref()
            .is_some_and(|owner| owner.token == token)
        {
            return;
        }
        state.owner = None;
        let id = state.next_id;
        state.next_id += 1;
        if let Some(running) = &state.running {
            // Its reply says only that it stopped, which nobody waits on.
            let _ = running
                .requests
                .send(serde_json::json!({ "type": "stop", "id": id }).to_string());
        }
    }

    /// Sends `request` with an id of its own, starting the helper if it is not running; the
    /// reply to it, or its failure in the helper's words.
    fn request(
        &self,
        mut request: serde_json::Value,
    ) -> Result<impl Future<Output = Result<Reply, String>> + use<>, String> {
        let mut state = self.state();
        if state.running.is_none() {
            self.start(&mut state)?;
        }
        let Some(running) = &state.running else {
            return Err("the capture helper is not running".to_owned());
        };
        let requests = running.requests.clone();
        let id = state.next_id;
        state.next_id += 1;
        request["id"] = id.into();
        let (sender, reply) = oneshot::channel();
        state.pending.insert(id, sender);
        drop(state);
        let _ = requests.send(request.to_string());
        Ok(async move {
            match reply.await {
                Ok(Ok(Reply::Failed { reason, .. })) => Err(reason),
                Ok(reply) => reply,
                Err(oneshot::Canceled) => Err("the capture helper exited".to_owned()),
            }
        })
    }

    fn start(&self, state: &mut State) -> Result<(), String> {
        let Some(path) = &self.0.path else {
            return Err("game capture is not available in this build".to_owned());
        };
        let mut child = std::process::Command::new(path)
            .args(&self.0.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("the capture helper would not start: {error}"))?;
        let input = child.stdin.take().expect("its input is piped");
        let output = child.stdout.take().expect("its output is piped");
        let errors = child.stderr.take().expect("its errors are piped");
        state.generation += 1;
        let generation = state.generation;
        let (requests, queued) = std::sync::mpsc::channel();
        state.running = Some(Running {
            requests,
            generation,
        });
        let spawned = std::thread::Builder::new()
            .name("capture-errors".into())
            .spawn(move || {
                for line in BufReader::new(errors).lines() {
                    match line {
                        Ok(line) if line.trim().is_empty() => {}
                        Ok(line) => log::info!(target: LOG_TARGET, "{line}"),
                        Err(_) => break,
                    }
                }
            })
            .and_then(|_| {
                std::thread::Builder::new()
                    .name("capture-requests".into())
                    .spawn(move || write_requests(input, queued))
            })
            .and_then(|_| {
                let helper = self.clone();
                std::thread::Builder::new()
                    .name("capture-replies".into())
                    .spawn(move || helper.read_replies(output, child, generation))
            });
        if let Err(error) = spawned {
            state.running = None;
            return Err(format!("the capture helper could not be heard: {error}"));
        }
        Ok(())
    }

    fn read_replies(&self, output: ChildStdout, mut child: Child, generation: u64) {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else {
                break;
            };
            match Reply::parse(&line) {
                Some(reply) => self.heard(reply),
                None => log::warn!(
                    target: LOG_TARGET,
                    "the capture helper wrote a line that is not a reply: {line}"
                ),
            }
        }
        let status = match child.wait() {
            Ok(status) => status.to_string(),
            Err(error) => format!("could not be waited for: {error}"),
        };
        log::info!(target: LOG_TARGET, "ended ({status})");
        let mut state = self.state();
        if state
            .running
            .as_ref()
            .is_none_or(|running| running.generation != generation)
        {
            return;
        }
        state.running = None;
        state.offered = Offered::default();
        for (_, pending) in state.pending.drain() {
            let _ = pending.send(Err(format!("the capture helper exited ({status})")));
        }
        let owner = state.owner.take();
        drop(state);
        if let Some(owner) = owner {
            (owner.ended)();
        }
    }

    fn heard(&self, reply: Reply) {
        let id = match &reply {
            Reply::Ended { reason } => {
                log::info!(target: LOG_TARGET, "the capture ended: {reason}");
                let owner = self.state().owner.take();
                if let Some(owner) = owner {
                    (owner.ended)();
                }
                return;
            }
            Reply::Kinds { id, .. } | Reply::Done { id, .. } | Reply::Failed { id, .. } => *id,
        };
        if let Reply::Done {
            encoder: Some(encoder),
            ..
        } = &reply
        {
            log::info!(target: LOG_TARGET, "the capture encodes with {encoder}");
        }
        if let Some(pending) = self.state().pending.remove(&id) {
            let _ = pending.send(Ok(reply));
        }
    }
}

/// The capture connection's answer a reply carries, which a start and an `answer` must.
fn answer_of(reply: Reply) -> Result<String, String> {
    match reply {
        Reply::Done {
            answer: Some(answer),
            ..
        } => Ok(answer),
        Reply::Done { answer: None, .. }
        | Reply::Kinds { .. }
        | Reply::Failed { .. }
        | Reply::Ended { .. } => Err(format!(
            "the capture helper answered an offer with {reply:?} and no answer"
        )),
    }
}

/// Writes each request queued to the helper's input, a line each, until the queue's last
/// sender is dropped or the helper stops reading.
fn write_requests(input: std::process::ChildStdin, queued: Receiver<String>) {
    let mut input = std::io::BufWriter::new(input);
    for request in queued {
        if writeln!(input, "{request}")
            .and_then(|()| input.flush())
            .is_err()
        {
            break;
        }
    }
}

/// The clip a development build offers as a test pattern, `ASPEN_TEST_MEDIA`; a release build
/// offers none.
fn test_media() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var(TEST_MEDIA_VARIABLE).ok()
    } else {
        None
    }
}

/// Where OBS's modules are, named in every request: the app bundle's `Contents/PlugIns` beside
/// the helper's `Contents/MacOS`, as the Electron shell's `bundledMacPlugins` finds them. A helper
/// run from elsewhere (`ASPEN_CAPTURE`, a development build) finds its own, which its build names.
#[cfg(target_os = "macos")]
fn bundled_plugins(helper: &std::path::Path) -> Option<PathBuf> {
    let plugins = helper.parent()?.parent()?.join("PlugIns");
    plugins
        .join("mac-capture.plugin")
        .is_dir()
        .then_some(plugins)
}

/// What a [`Capture`] asks the helper to start.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// A picture: `choice`, with its own sound when `with_audio` and it has one.
    Picture {
        choice: CaptureChoice,
        with_audio: bool,
    },
    /// One application's sound alone: the sound kind `kind` with the listed application's
    /// `settings`.
    Sound {
        kind: String,
        settings: serde_json::Value,
    },
}

impl Asked {
    /// Whether the last listing offered it, with the reason when it did not.
    fn offered(&self, offered: &Offered) -> Result<(), String> {
        let (yes, kind) = match self {
            Asked::Picture { choice, with_audio } => {
                let start = choice.start(*with_audio);
                let audio = start
                    .get("audio")
                    .and_then(|audio| audio["kind"].as_str().map(str::to_owned));
                (
                    offered.start(&choice.kind, start["settings"].as_str(), audio.as_deref()),
                    &choice.kind,
                )
            }
            Asked::Sound { kind, .. } => (offered.audio(kind), kind),
        };
        if yes {
            Ok(())
        } else {
            Err(format!("capture of a kind not offered ({kind})"))
        }
    }

    /// The request that starts it, answering `offer`, with OBS's modules at `plugins` where
    /// the app names them.
    fn request(&self, offer: &str, plugins: Option<String>) -> serde_json::Value {
        match self {
            Asked::Picture { choice, with_audio } => {
                let mut options = choice.start(*with_audio);
                options.insert("offer".to_owned(), offer.into());
                if let Some(plugins) = plugins {
                    options.insert("pluginDir".to_owned(), plugins.into());
                }
                serde_json::json!({ "type": "start", "options": options })
            }
            Asked::Sound { kind, settings } => serde_json::json!({
                "type": "startAudio",
                "options": {
                    "audio": { "kind": kind, "settings": settings.to_string() },
                    "offer": offer,
                },
            }),
        }
    }
}

/// A capture for a share, sent by the helper on the capture connection: the call engine's
/// sender outside the platform's WebRTC (`voice_client::outside`), as the shell's
/// `gameCaptureShare` and `applicationAudioShare` are the web engine's. The first offer starts
/// the capture (`start` or `startAudio`), each later one is answered by it, and stopping, or
/// dropping this, ends it.
pub struct Capture {
    helper: Helper,
    token: u64,
    asked: Asked,
    ended: Ended,
    /// Told whether the first offer was answered, once.
    started: Mutex<Option<oneshot::Sender<Result<(), String>>>>,
    /// Whether the first offer has been asked for.
    first_asked: Mutex<bool>,
}

impl Capture {
    /// A sender of `asked`. `started` hears whether the first offer was answered, with the
    /// helper's reason when it was not, and is dropped unanswered when the sender stops first;
    /// `ended` is told when the capture ends without being asked to.
    pub fn new(
        helper: Helper,
        asked: Asked,
        started: oneshot::Sender<Result<(), String>>,
        ended: Ended,
    ) -> Capture {
        static TOKENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Capture {
            helper,
            token: TOKENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            asked,
            ended,
            started: Mutex::new(Some(started)),
            first_asked: Mutex::new(false),
        }
    }

    fn tell_started(&self, result: Result<(), String>) {
        let told = self
            .started
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(told) = told {
            let _ = told.send(result);
        }
    }
}

#[async_trait::async_trait]
impl OutsideSender for Capture {
    async fn answer(&self, offer: CaptureOffer) -> Result<String, String> {
        let first = !std::mem::replace(
            &mut *self
                .first_asked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            true,
        );
        if !first {
            return self.helper.answer(self.token, &offer.sdp).await;
        }
        let answered = self
            .helper
            .start_capture(self.token, self.ended.clone(), &self.asked, &offer.sdp)
            .await;
        self.tell_started(answered.as_ref().map(|_| ()).map_err(Clone::clone));
        answered
    }

    fn stop(&self) {
        self.started
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.helper.stop(self.token);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.helper.stop(self.token);
    }
}

#[cfg(test)]
mod tests;
