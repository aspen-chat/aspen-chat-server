//! Sounds through Web Audio (`speakers.ts`): a context for each speaker played to, woken for its
//! first sound and closed once nothing has played there for `KEEP_AWAKE`. Where the context can be
//! sent to a chosen device itself (Chromium), it is; where only an element can (Firefox), an
//! element plays the context's stream there; Safari can do neither, and plays every sound through
//! the system's default, as a device that is gone does everywhere. A sound starts
//! `WAKE` after the context wakes, so a speaker that slept does not drop its start; one whose
//! context does not start within `START_LIMIT` is not heard; and one that has not ended
//! `END_GRACE` past its length counts as ended. At most `MAX_PLAYING_PER_SOUND` of one sound
//! play at once.

use super::web_speakers;
use super::{Sound, samples};
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_core::sounds::{END_GRACE, KEEP_AWAKE, MAX_PLAYING_PER_SOUND, START_LIMIT, WAKE};
use futures::FutureExt as _;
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
    AudioScheduledSourceNode, HtmlAudioElement,
};

const RATE: f32 = super::RATE as f32;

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
    static PLACES: RefCell<HashMap<Sound, usize>> = RefCell::new(HashMap::new());
}

/// Plays `sound` through `output`, or the system's default where that cannot be chosen or is
/// gone.
pub fn play(sound: Sound, output: &DeviceChoice, _: &mut App) {
    let Some(place) = Place::take(sound) else {
        return;
    };
    let output = output.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = start(sound, &output, place).await {
            log::warn!("the {sound:?} sound was not heard: {error:?}");
        }
    });
}

/// Whether sounds can be sent to a chosen speaker: not in Safari.
pub(super) fn can_choose_device() -> bool {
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

/// The id of the device `output` means now, empty for the system's default.
async fn device_of(output: &DeviceChoice) -> Result<String, JsValue> {
    match output {
        DeviceChoice::Default => Ok(String::new()),
        DeviceChoice::Named { .. } if !can_choose_device() => Ok(String::new()),
        DeviceChoice::Named { .. } => {
            Ok(web_speakers::resolve(output, &web_speakers::listed().await?).unwrap_or_default())
        }
    }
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
        PLACES.with_borrow_mut(|places| {
            if let Some(playing) = places.get_mut(&self.0) {
                *playing = playing.saturating_sub(1);
            }
        });
    }
}

/// Starts `sound` on the speaker `output` means once it is awake, holding `place` and a count on
/// the speaker until it ends.
async fn start(sound: Sound, output: &DeviceChoice, place: Place) -> Result<(), JsValue> {
    let speaker = wake(device_of(output).await?).await?;
    let started = (|| {
        let buffer = speaker.buffer(sound)?;
        let source = speaker.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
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
    let overdue = (start_at - speaker.context.current_time()).max(0.) + length;
    after(
        Duration::from_secs_f64(overdue) + END_GRACE,
        Box::new(end.clone()),
    );
    if let Err(error) = scheduled.start_with_when(start_at) {
        end();
        return Err(error);
    }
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
            let set: js_sys::Function =
                Reflect::get(&element, &"setSinkId".into())?.unchecked_into();
            let routed = set.call1(&element, &device.as_str().into())?;
            let element = Element {
                element,
                routed: routed.unchecked_into(),
            };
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
    if let Some(timer) = speaker.sleep.take()
        && let Some(window) = web_sys::window()
    {
        window.clear_timeout_with_handle(timer);
    }
    speaker.playing.set(speaker.playing.get() + 1);
    if let Err(error) = speaker.run().await {
        speaker.ended();
        return Err(error);
    }
    Ok(speaker)
}

/// `promise`, or a failure once [`START_LIMIT`] passes without it settling.
async fn within_start_limit(promise: js_sys::Promise) -> Result<(), JsValue> {
    let (told, limit) = futures::channel::oneshot::channel::<()>();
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
    if let (Some(timer), Some(window)) = (timer, web_sys::window()) {
        window.clear_timeout_with_handle(timer);
    }
    answer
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
