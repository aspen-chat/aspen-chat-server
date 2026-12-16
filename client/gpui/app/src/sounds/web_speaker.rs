//! Sounds through Web Audio (`speakers.ts`): one context, to the system's default speaker, woken
//! for the first sound and closed once nothing has played for `KEEP_AWAKE`. A sound starts
//! `WAKE` after the context wakes, so a speaker that slept does not drop its start; one whose
//! context does not start within `START_LIMIT` is not heard; and one that has not ended
//! `END_GRACE` past its length counts as ended. At most `MAX_PLAYING_PER_SOUND` of one sound
//! play at once.

use super::{Sound, samples};
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_core::sounds::{END_GRACE, KEEP_AWAKE, MAX_PLAYING_PER_SOUND, START_LIMIT, WAKE};
use futures::FutureExt as _;
use gpui_kit::App;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioBuffer, AudioContext, AudioContextState, AudioScheduledSourceNode};

const RATE: f32 = super::RATE as f32;

/// The context sounds play through, while one is open.
struct Speaker {
    context: AudioContext,
    /// The context's time before which nothing starts, as the device wakes.
    awake_at: Cell<f64>,
    /// Sounds started on it and not yet ended.
    playing: Cell<usize>,
    /// The timer that closes it once idle.
    sleep: Cell<Option<i32>>,
    buffers: RefCell<HashMap<Sound, AudioBuffer>>,
}

thread_local! {
    static SPEAKER: RefCell<Option<Rc<Speaker>>> = const { RefCell::new(None) };
    static PLACES: RefCell<HashMap<Sound, usize>> = RefCell::new(HashMap::new());
}

/// The device is the system's default: a browser's choice of speaker for a context is not
/// read here.
pub fn play(sound: Sound, _: &DeviceChoice, _: &mut App) {
    let Some(place) = Place::take(sound) else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = start(sound, place).await {
            log::warn!("the {sound:?} sound was not heard: {error:?}");
        }
    });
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

/// Starts `sound` on the speaker once it is awake, holding `place` and a count on the speaker
/// until it ends.
async fn start(sound: Sound, place: Place) -> Result<(), JsValue> {
    let speaker = wake().await?;
    let started = (|| {
        let buffer = speaker.buffer(sound)?;
        let source = speaker.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&speaker.context.destination())?;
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
                SPEAKER.with_borrow_mut(|held| {
                    if held.as_ref().is_some_and(|held| Rc::ptr_eq(held, &speaker)) {
                        *held = None;
                    }
                });
                let _ = speaker.context.close();
            }),
        );
        self.sleep.set(timer);
    }
}

/// The speaker, open and running, with one more sound counted on it.
async fn wake() -> Result<Rc<Speaker>, JsValue> {
    let held = SPEAKER.with_borrow(Clone::clone);
    let speaker = match held.filter(|held| held.context.state() != AudioContextState::Closed) {
        Some(speaker) => speaker,
        None => {
            let context = AudioContext::new()?;
            let speaker = Rc::new(Speaker {
                awake_at: Cell::new(context.current_time()),
                context,
                playing: Cell::new(0),
                sleep: Cell::new(None),
                buffers: RefCell::new(HashMap::new()),
            });
            SPEAKER.with_borrow_mut(|held| *held = Some(speaker.clone()));
            speaker
        }
    };
    if let Some(timer) = speaker.sleep.take()
        && let Some(window) = web_sys::window()
    {
        window.clear_timeout_with_handle(timer);
    }
    speaker.playing.set(speaker.playing.get() + 1);
    if speaker.context.state() != AudioContextState::Running {
        let resumed = match speaker.context.resume() {
            Ok(resuming) => within_start_limit(resuming).await,
            Err(error) => Err(error),
        };
        if let Err(error) = resumed {
            speaker.ended();
            return Err(error);
        }
        let woken = speaker.context.current_time() + WAKE.as_secs_f64();
        speaker.awake_at.set(speaker.awake_at.get().max(woken));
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
