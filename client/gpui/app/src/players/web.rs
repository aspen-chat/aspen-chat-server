//! The web's player: an `<audio>` or `<video>` element in no document, which the browser fetches,
//! decodes, and plays as it does the TypeScript client's, while the app draws its controls and a
//! video's picture (`gpui::LiveImage`).
//!
//! Until a sound is played the browser is asked for its metadata alone. A video is asked for
//! across origins (`crossorigin`), since a page may read the pixels only of one whose storage lets
//! any origin read it, as the app's pictures need of it too; a sound is not, as nothing reads it.

use super::{Opening, State, Status, Wake};
use crate::sounds::route;
use crate::web_devices::speaker_of;
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_webrtc::Frames;
use gpui_kit::*;
use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{HtmlAudioElement, HtmlMediaElement, HtmlVideoElement};

/// What an element tells of that changes how its player is drawn. Its position is read as the
/// window is drawn, which it is four times a second while anything plays (`super::TICK`).
const TOLD: [&str; 7] = [
    "loadedmetadata",
    "durationchange",
    "play",
    "pause",
    "seeked",
    "ended",
    "error",
];

/// One sound or video being played.
pub struct File {
    element: HtmlMediaElement,
    start: Rc<Cell<Start>>,
    heard: Closure<dyn FnMut()>,
    /// A video's picture, and what tells it of each frame.
    picture: Option<(LiveImage, Frames)>,
}

/// Whether the element is at the speaker the reader chose, before which it does not play: its
/// start would be heard from another.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Ready,
    /// The speaker is still being set, and whether the reader has asked for it to play.
    Routing {
        play: bool,
    },
}

impl File {
    pub fn open(opening: &Opening, gain: f32, wake: Wake, cx: &mut App) -> Result<File, String> {
        let file = Self::made(opening, wake, cx).map_err(|error| format!("{error:?}"))?;
        file.set_gain(gain);
        Ok(file)
    }

    fn made(opening: &Opening, wake: Wake, _: &mut App) -> Result<File, JsValue> {
        let (element, picture): (HtmlMediaElement, _) = if opening.room.is_some() {
            let video: HtmlVideoElement = web_sys::window()
                .and_then(|window| window.document())
                .ok_or("this page has no document")?
                .create_element("video")?
                .unchecked_into();
            video.set_cross_origin(Some("anonymous"));
            // Else an iPhone plays it full screen of its own.
            video.set_attribute("playsinline", "")?;
            let picture = LiveImage::new(video.clone(), false);
            let frames = Frames::follow(video.clone(), {
                let (picture, wake) = (picture.clone(), wake.clone());
                move |width, height| {
                    if picture.frame_arrived(width, height) {
                        wake.wake();
                    }
                }
            });
            (video.into(), Some((picture, frames)))
        } else {
            let audio = HtmlAudioElement::new()?;
            audio.set_preload("metadata");
            (audio.into(), None)
        };
        let heard = Closure::new(move || wake.wake());
        for event in TOLD {
            element.add_event_listener_with_callback(event, heard.as_ref().unchecked_ref())?;
        }
        element.set_src(&opening.url);
        let start = Rc::new(Cell::new(Start::Ready));
        if crate::sounds::can_choose_speaker() && opening.output != DeviceChoice::Default {
            start.set(Start::Routing { play: false });
            let (element, start, output) = (element.clone(), start.clone(), opening.output.clone());
            spawn_local(async move {
                if let Some(device) = speaker_of(&output).await
                    && let Err(error) = route(&element, &device).await
                {
                    log::warn!("the speaker chosen refused a player: {error:?}");
                }
                if start.replace(Start::Ready) == (Start::Routing { play: true }) {
                    play(&element);
                }
            });
        }
        Ok(File {
            element,
            start,
            heard,
            picture,
        })
    }

    pub fn play(&self) {
        match self.start.get() {
            Start::Ready => play(&self.element),
            Start::Routing { play: _ } => self.start.set(Start::Routing { play: true }),
        }
    }

    pub fn pause(&self) {
        if let Start::Routing { play: _ } = self.start.get() {
            self.start.set(Start::Routing { play: false });
        }
        let _ = self.element.pause();
    }

    pub fn seek(&self, seconds: f64) {
        self.element.set_current_time(seconds);
    }

    /// Muted at nothing, which iOS heeds though it keeps every element at full volume.
    pub fn set_gain(&self, gain: f32) {
        self.element.set_volume(f64::from(gain));
        self.element.set_muted(gain == 0.);
    }

    pub fn state(&self) -> State {
        let element = &self.element;
        // A recording streamed as it was made has no length until its end is found.
        let duration = Some(element.duration()).filter(|duration| duration.is_finite());
        let at = element.current_time();
        if element.ended() {
            // The last time told may come short of the end.
            let end = duration.unwrap_or(at);
            return State {
                status: Status::Ended,
                position: end,
                duration: Some(end),
            };
        }
        State {
            status: if element.error().is_some() {
                Status::Failed
            } else if element.paused() {
                Status::Paused
            } else {
                Status::Playing
            },
            position: at,
            duration,
        }
    }

    pub fn picture(&mut self, _: (u32, u32)) -> Picture {
        let picture = self.picture.as_ref().map(|(picture, _)| picture);
        Picture(
            picture
                .filter(|picture| picture.size() != Size::default())
                .cloned(),
        )
    }

    pub fn close(self, _: &mut App) {}
}

impl Drop for File {
    /// Stops it, and has the browser let go of what it fetched, which it otherwise does once it
    /// collects the element.
    fn drop(&mut self) {
        let heard = self.heard.as_ref().unchecked_ref();
        for event in TOLD {
            let _ = self
                .element
                .remove_event_listener_with_callback(event, heard);
        }
        // One whose speaker is still being set is not played once it is.
        self.start.set(Start::Ready);
        let _ = self.element.pause();
        let _ = self.element.remove_attribute("src");
        self.element.load();
    }
}

/// Plays `element`; a refusal (a page nobody has pressed, a file that is gone) leaves it paused, as
/// its control shows.
fn play(element: &HtmlMediaElement) {
    if let Ok(playing) = element.play() {
        spawn_local(async move {
            if let Err(error) = JsFuture::from(playing).await {
                log::debug!("a file did not play: {error:?}");
            }
        });
    }
}

/// A video's picture, each frame of which the window presents without being drawn again.
pub struct Picture(Option<LiveImage>);

impl Picture {
    /// The picture fitted to the whole of its parent; `None` before its first frame.
    pub fn draw(self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        self.0.map(|picture| {
            surface(picture)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        })
    }
}

/// Whether the page can set how loud a player is. iOS keeps every element at full volume, leaving
/// it to the device's buttons, and reads back 1 whatever was set; muting still works there.
pub fn sets_volume() -> bool {
    thread_local! {
        static SETS: OnceCell<bool> = const { OnceCell::new() };
    }
    SETS.with(|sets| {
        *sets.get_or_init(|| {
            HtmlAudioElement::new().is_ok_and(|probe| {
                probe.set_volume(0.5);
                probe.volume() == 0.5
            })
        })
    })
}
