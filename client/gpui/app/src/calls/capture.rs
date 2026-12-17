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
//! (`game_capture::Offered`), and one capture runs at a time, owned by the [`Sound`] that started
//! it: only that owner answers the capture connection's later offers or stops it, it stops when
//! the owner is dropped, and it is told when the capture ends without being asked to, by an
//! `ended` line or by the helper exiting. Closing its input ends the helper, which happens
//! when the app exits.
//!
//! On Linux the helper captures one application's sound from PipeWire (`startAudio`) while the
//! picture is the app's own screen share; it captures no picture there (`pictures: false`). The
//! Windows and macOS picture path (`start`, with libobs bundled beside it) is the shell's alone.

use aspen_client_core::game_capture::{Catalogue, Offered, Reply};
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
        let path = std::env::var_os(HELPER_VARIABLE)
            .map(PathBuf::from)
            .or_else(|| {
                let app = std::env::current_exe().ok()?;
                Some(app.with_file_name(format!("aspen-capture{}", std::env::consts::EXE_SUFFIX)))
            })
            .filter(|path| path.is_file());
        Helper::at(path)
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

    /// What the helper can capture now, which is then all it may be asked to start.
    pub async fn kinds(&self) -> Result<Catalogue, String> {
        let listed = self
            .request(serde_json::json!({ "type": "kinds" }))?
            .await?;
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

    /// Captures one application's sound alone, the sound kind `kind` with `settings` (the
    /// listed application's, as JSON), sent on the capture connection `offer` opens; answers
    /// with the connection's answer. The capture is `token`'s from the moment it is asked for,
    /// so a stop that comes before the answer stops it too.
    async fn start_audio(
        &self,
        token: u64,
        ended: Ended,
        kind: &str,
        settings: &str,
        offer: &str,
    ) -> Result<String, String> {
        let asked = {
            let mut state = self.state();
            if !state.offered.audio(kind) {
                return Err(format!("capture of a kind not offered ({kind})"));
            }
            state.owner = Some(Owner { token, ended });
            drop(state);
            self.request(serde_json::json!({
                "type": "startAudio",
                "options": {
                    "audio": { "kind": kind, "settings": settings },
                    "offer": offer,
                },
            }))
        };
        let started = match asked {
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

/// One application's sound for a share, sent by the helper on the capture connection: the
/// call engine's sender outside the platform's WebRTC (`voice_client::outside`), as the shell's
/// `applicationAudioShare` is the web engine's. The first offer starts the capture
/// (`startAudio`), each later one is answered by it, and stopping, or dropping this, ends it.
pub struct Sound {
    helper: Helper,
    token: u64,
    kind: String,
    /// The application's settings as the listing gave them, as JSON.
    settings: String,
    ended: Ended,
    /// Told whether the first offer was answered, once.
    started: Mutex<Option<oneshot::Sender<Result<(), String>>>>,
    /// Whether the first offer has been asked for.
    asked: Mutex<bool>,
}

impl Sound {
    /// A sender of the application `settings` names, of the listed sound kind `kind`. `started`
    /// hears whether the first offer was answered, with the helper's reason when it was not,
    /// and is dropped unanswered when the sender stops first; `ended` is told when the capture
    /// ends without being asked to.
    pub fn new(
        helper: Helper,
        kind: String,
        settings: &serde_json::Value,
        started: oneshot::Sender<Result<(), String>>,
        ended: Ended,
    ) -> Sound {
        static TOKENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Sound {
            helper,
            token: TOKENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            kind,
            settings: settings.to_string(),
            ended,
            started: Mutex::new(Some(started)),
            asked: Mutex::new(false),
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
impl OutsideSender for Sound {
    async fn answer(&self, offer: CaptureOffer) -> Result<String, String> {
        let first = !std::mem::replace(
            &mut *self
                .asked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            true,
        );
        if !first {
            return self.helper.answer(self.token, &offer.sdp).await;
        }
        let answered = self
            .helper
            .start_audio(
                self.token,
                self.ended.clone(),
                &self.kind,
                &self.settings,
                &offer.sdp,
            )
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

impl Drop for Sound {
    fn drop(&mut self) {
        self.helper.stop(self.token);
    }
}

#[cfg(test)]
mod tests;
