//! Sounds through Web Audio (`speakers.ts`, `soundActivity.ts`): a context for each speaker played to, woken for its
//! first sound and closed once nothing has played there for `KEEP_AWAKE`. Where the context can be
//! sent to a chosen device itself (Chromium), it is; where only an element can (Firefox), an
//! element plays the context's stream there; Safari can do neither, and plays every sound through
//! the system's default, as a device that is gone does everywhere. A sound starts
//! `WAKE` after the context wakes, so a speaker that slept does not drop its start; one whose
//! context does not start within `START_LIMIT` is not heard; and one that has not ended
//! `END_GRACE` past its length counts as ended. At most `MAX_PLAYING_PER_SOUND` of one sound
//! play at once. A looped sound plays until it is stopped. Whoever must wait until none play is
//! told ([`ended`]).

use super::{Sound, samples};
use crate::web_devices::speaker_of;
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_core::sounds::{END_GRACE, KEEP_AWAKE, MAX_PLAYING_PER_SOUND, START_LIMIT, WAKE};
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::App;
use js_sys::Reflect;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioBuffer, AudioContext, AudioContextOptions, AudioContextState, AudioNode,
    AudioScheduledSourceNode, HtmlAudioElement, HtmlMediaElement,
};

const RATE: f32 = super::RATE as f32;

/// The longest [`ended`] waits: past every sound the app plays once.
const ENDED_LIMIT: Duration = Duration::from_secs(5);

/// One device's output, while it is open.
struct Speaker {
    /// The id of its device, empty for the system's default.
    device: String,
    context: AudioContext,
    /// What sounds connect to: the context's own destination, or the stream `element` plays.
    input: AudioNode,
    /// Where only an element can choose the device.
    element: Option<Element>,
    /// The context's time before which nothing starts, as the device wakes.
    awake_at: Cell<f64>,
    /// Sounds started on it and not yet ended.
    playing: Cell<usize>,
    /// The timer that closes it once idle.
    sleep: Cell<Option<i32>>,
    buffers: RefCell<HashMap<Sound, AudioBuffer>>,
}

/// The element playing a context's output through the device chosen for it.
struct Element {
    element: HtmlAudioElement,
    /// Settles once the device is chosen, or refused, when the default plays instead.
    routed: js_sys::Promise,
}

thread_local! {
    /// The speakers open, by device.
    static SPEAKERS: RefCell<HashMap<String, Rc<Speaker>>> = RefCell::new(HashMap::new());
    /// How many of each sound play now, or are about to.
    static PLACES: RefCell<HashMap<Sound, usize>> = RefCell::new(HashMap::new());
    /// Told once none play.
    static WAITING: RefCell<Vec<oneshot::Sender<()>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn play(sound: Sound, output: &DeviceChoice, _: &mut App) {
    start(sound, output);
}

/// Plays `sound` once through `output`, or the system's default where that cannot be chosen or
/// is gone.
pub(crate) fn start(sound: Sound, output: &DeviceChoice) {
    // Once it ends by itself nothing stops it.
    let _ = begin(sound, output, false);
}

/// Plays `sound` through `output` over and over until what this answers is stopped; `None` when
/// as many of it play as may.
pub(crate) fn start_loop(sound: Sound, output: &DeviceChoice) -> Option<Looping> {
    begin(sound, output, true).map(Looping)
}

/// A sound playing until it is stopped.
pub(crate) struct Looping(Rc<Cell<Progress>>);

impl Looping {
    pub(crate) fn stop(self) {
        if let Progress::Playing(stop) = self.0.replace(Progress::Stopped) {
            stop();
        }
    }
}

/// How far a sound has come, as whoever may stop it sees it.
#[derive(Default)]
enum Progress {
    /// Its speaker is still waking.
    #[default]
    Starting,
    Playing(Box<dyn FnOnce()>),
    Stopped,
}

fn begin(sound: Sound, output: &DeviceChoice, looped: bool) -> Option<Rc<Cell<Progress>>> {
    let place = Place::take(sound)?;
    let progress = Rc::new(Cell::new(Progress::Starting));
    let (output, told) = (output.clone(), progress.clone());
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = sounded(sound, &output, looped, place, &told).await {
            log::warn!("the {sound:?} sound was not heard: {error:?}");
        }
    });
    Some(progress)
}

/// Settles once no sound plays or is about to, or after [`ENDED_LIMIT`].
pub(crate) fn ended() -> LocalBoxFuture<'static, ()> {
    if PLACES.with_borrow(|places| places.values().all(|playing| *playing == 0)) {
        return Box::pin(async {});
    }
    let (tell, told) = oneshot::channel();
    WAITING.with_borrow_mut(|waiting| waiting.push(tell));
    Box::pin(async move {
        let (late, limit) = oneshot::channel::<()>();
        let timer = after(
            ENDED_LIMIT,
            Box::new(move || {
                let _ = late.send(());
            }),
        );
        futures::select! {
            _ = told.fuse() => {}
            _ = limit.fuse() => {}
        }
        forget(timer);
    })
}

/// Whether sounds, and calls, can be sent to a chosen speaker: not in Safari.
pub(crate) fn can_choose_speaker() -> bool {
    context_chooses_device() || element_chooses_device()
}

fn context_chooses_device() -> bool {
    sets_sink("AudioContext")
}

fn element_chooses_device() -> bool {
    sets_sink("HTMLMediaElement")
}

/// Whether the browser's `interface` has `setSinkId`, which `web-sys` does not name as stable.
fn sets_sink(interface: &str) -> bool {
    let sets = || {
        let class = Reflect::get(&js_sys::global(), &interface.into()).ok()?;
        let prototype = Reflect::get(&class, &"prototype".into()).ok()?;
        Reflect::has(&prototype, &"setSinkId".into()).ok()
    };
    sets().unwrap_or(false)
}

/// Has `element` play through `device`, in a browser where an element can (`element_chooses_device`),
/// which what this answers settles on.
fn set_sink(element: &HtmlMediaElement, device: &str) -> Result<js_sys::Promise, JsValue> {
    let set: js_sys::Function = Reflect::get(element, &"setSinkId".into())?.dyn_into()?;
    Ok(set.call1(element, &device.into())?.unchecked_into())
}

/// Moves `element`, a media player's, to `device`.
pub(crate) async fn route(element: &HtmlMediaElement, device: &str) -> Result<(), JsValue> {
    JsFuture::from(set_sink(element, device)?).await?;
    Ok(())
}

/// One of a sound's [`MAX_PLAYING_PER_SOUND`] places, given back when dropped.
struct Place(Sound);

impl Place {
    fn take(sound: Sound) -> Option<Place> {
        PLACES.with_borrow_mut(|places| {
            let playing = places.entry(sound).or_default();
            (*playing < MAX_PLAYING_PER_SOUND).then(|| {
                *playing += 1;
                Place(sound)
            })
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let silent = PLACES.with_borrow_mut(|places| {
            if let Some(playing) = places.get_mut(&self.0) {
                *playing = playing.saturating_sub(1);
            }
            places.values().all(|playing| *playing == 0)
        });
        if silent {
            for waiting in WAITING.take() {
                let _ = waiting.send(());
            }
        }
    }
}

/// Starts `sound` on the speaker `output` means once it is awake, holding `place` and a count on
/// the speaker until it ends, as `progress` then says how to make it. One stopped before its
/// speaker woke is never started.
async fn sounded(
    sound: Sound,
    output: &DeviceChoice,
    looped: bool,
    place: Place,
    progress: &Cell<Progress>,
) -> Result<(), JsValue> {
    let speaker = wake(speaker_of(output).await.unwrap_or_default()).await?;
    if let Progress::Stopped = progress.take() {
        progress.set(Progress::Stopped);
        speaker.ended();
        return Ok(());
    }
    let started = (|| {
        let buffer = speaker.buffer(sound)?;
        let source = speaker.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.set_loop(looped);
        source.connect_with_audio_node(&speaker.input)?;
        let start_at = speaker.context.current_time().max(speaker.awake_at.get());
        Ok::<_, JsValue>((source, buffer.duration(), start_at))
    })();
    let (source, length, start_at) = match started {
        Ok(started) => started,
        Err(error) => {
            speaker.ended();
            return Err(error);
        }
    };
    let ending = Rc::new(Cell::new(Some((place, speaker.clone()))));
    let end = {
        let ending = ending.clone();
        move || {
            if let Some((place, speaker)) = ending.take() {
                drop(place);
                speaker.ended();
            }
        }
    };
    let scheduled: &AudioScheduledSourceNode = source.as_ref();
    let on_ended = Closure::once_into_js(end.clone());
    scheduled.set_onended(Some(on_ended.unchecked_ref()));
    if !looped {
        let overdue = (start_at - speaker.context.current_time()).max(0.) + length;
        after(
            Duration::from_secs_f64(overdue) + END_GRACE,
            Box::new(end.clone()),
        );
    }
    if let Err(error) = scheduled.start_with_when(start_at) {
        end();
        return Err(error);
    }
    progress.set(Progress::Playing(Box::new(move || {
        let scheduled: &AudioScheduledSourceNode = source.as_ref();
        let _ = scheduled.stop();
        end();
    })));
    Ok(())
}

impl Speaker {
    /// A speaker for `device`, not yet awake.
    fn open(device: String) -> Result<Speaker, JsValue> {
        let context = context_for(&device)?;
        let (input, element): (AudioNode, _) = if device.is_empty() || context_chooses_device() {
            (context.destination().into(), None)
        } else {
            let stream = context.create_media_stream_destination()?;
            let element = HtmlAudioElement::new()?;
            element.set_src_object(Some(&stream.stream()));
            let routed = set_sink(&element, &device)?;
            let element = Element { element, routed };
            (stream.into(), Some(element))
        };
        Ok(Speaker {
            device,
            awake_at: Cell::new(context.current_time()),
            context,
            input,
            element,
            playing: Cell::new(0),
            sleep: Cell::new(None),
            buffers: RefCell::new(HashMap::new()),
        })
    }

    /// Starts the context, and what plays it, where they are not running.
    async fn run(&self) -> Result<(), JsValue> {
        if self.context.state() != AudioContextState::Running {
            within_start_limit(self.context.resume()?).await?;
            let woken = self.context.current_time() + WAKE.as_secs_f64();
            self.awake_at.set(self.awake_at.get().max(woken));
        }
        if let Some(Element { element, routed }) = &self.element
            && element.paused()
        {
            if let Err(error) = JsFuture::from(routed.clone()).await {
                log::warn!("the speaker chosen refused a sound: {error:?}");
            }
            within_start_limit(element.play()?).await?;
            let woken = self.context.current_time() + WAKE.as_secs_f64();
            self.awake_at.set(self.awake_at.get().max(woken));
        }
        Ok(())
    }

    /// `sound` as a buffer of this context, made the first time it plays here.
    fn buffer(&self, sound: Sound) -> Result<AudioBuffer, JsValue> {
        if let Some(buffer) = self.buffers.borrow().get(&sound) {
            return Ok(buffer.clone());
        }
        let samples = samples(sound).map_err(JsValue::from_str)?;
        let floats: Vec<f32> = samples
            .iter()
            .map(|sample| f32::from(*sample) / 32_768.)
            .collect();
        let length = u32::try_from(floats.len()).map_err(|_| "the recording is too long")?;
        let buffer = self.context.create_buffer(1, length, RATE)?;
        buffer.copy_to_channel(&floats, 0)?;
        self.buffers.borrow_mut().insert(sound, buffer.clone());
        Ok(buffer)
    }

    /// One sound on it ended; once none play, it closes after [`KEEP_AWAKE`].
    fn ended(self: &Rc<Self>) {
        self.playing.set(self.playing.get().saturating_sub(1));
        if self.playing.get() > 0 || self.sleep.get().is_some() {
            return;
        }
        let speaker = self.clone();
        let timer = after(
            KEEP_AWAKE,
            Box::new(move || {
                speaker.sleep.set(None);
                if speaker.playing.get() > 0 {
                    return;
                }
                SPEAKERS.with_borrow_mut(|open| {
                    if open
                        .get(&speaker.device)
                        .is_some_and(|held| Rc::ptr_eq(held, &speaker))
                    {
                        open.remove(&speaker.device);
                    }
                });
                if let Some(Element { element, .. }) = &speaker.element {
                    let _ = element.pause();
                }
                let _ = speaker.context.close();
            }),
        );
        self.sleep.set(timer);
    }
}

/// A context playing to `device`, or to the system's default where it cannot be chosen.
fn context_for(device: &str) -> Result<AudioContext, JsValue> {
    if !device.is_empty() && context_chooses_device() {
        let options = AudioContextOptions::new();
        Reflect::set(&options, &"sinkId".into(), &device.into())?;
        // A device gone since it was listed is refused; the default plays instead.
        if let Ok(context) = AudioContext::new_with_context_options(&options) {
            return Ok(context);
        }
    }
    AudioContext::new()
}

/// The speaker for `device`, open and running, with one more sound counted on it.
async fn wake(device: String) -> Result<Rc<Speaker>, JsValue> {
    let held = SPEAKERS.with_borrow(|open| open.get(&device).cloned());
    let speaker = match held.filter(|held| held.context.state() != AudioContextState::Closed) {
        Some(speaker) => speaker,
        None => {
            let speaker = Rc::new(Speaker::open(device)?);
            SPEAKERS.with_borrow_mut(|open| open.insert(speaker.device.clone(), speaker.clone()));
            speaker
        }
    };
    forget(speaker.sleep.take());
    speaker.playing.set(speaker.playing.get() + 1);
    if let Err(error) = speaker.run().await {
        speaker.ended();
        return Err(error);
    }
    Ok(speaker)
}

/// `promise`, or a failure once [`START_LIMIT`] passes without it settling.
async fn within_start_limit(promise: js_sys::Promise) -> Result<(), JsValue> {
    let (told, limit) = oneshot::channel::<()>();
    let timer = after(
        START_LIMIT,
        Box::new(move || {
            let _ = told.send(());
        }),
    );
    let answer = futures::select! {
        settled = JsFuture::from(promise).fuse() => settled.map(drop),
        _ = limit.fuse() => Err(JsValue::from_str("the speaker did not start")),
    };
    forget(timer);
    answer
}

/// Never calls what `timer`, one of [`after`]'s, was set to, if it has not yet.
fn forget(timer: Option<i32>) {
    if let (Some(timer), Some(window)) = (timer, web_sys::window()) {
        window.clear_timeout_with_handle(timer);
    }
}

/// Calls `then` once `delay` passes; the timer's handle, or `None` where there is no window.
fn after(delay: Duration, then: Box<dyn FnOnce()>) -> Option<i32> {
    let window = web_sys::window()?;
    let callback = Closure::once_into_js(then);
    let delay = i32::try_from(delay.as_millis()).unwrap_or(i32::MAX);
    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), delay)
        .ok()
}
