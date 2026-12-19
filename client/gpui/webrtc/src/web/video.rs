//! A track's picture, played by a `<video>` of its own, which the app's renderer reads each frame
//! from (`gpui`'s `LiveImage`). It is in no document: the app draws what it shows.

use super::{WebRtc, quietly, said};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use voice_client::peer_connection::TrackId;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlVideoElement, MediaStream, MediaStreamTrack};

#[wasm_bindgen]
extern "C" {
    /// The part of `HtmlVideoElement` `web-sys` does not name.
    #[wasm_bindgen(extends = HtmlVideoElement)]
    type Player;

    #[wasm_bindgen(method, catch, js_name = requestVideoFrameCallback)]
    fn request_frame(this: &Player, told: &js_sys::Function) -> Result<u32, JsValue>;

    #[wasm_bindgen(method, catch, js_name = cancelVideoFrameCallback)]
    fn cancel_frame(this: &Player, request: u32) -> Result<(), JsValue>;

    /// What the browser says of a frame it presents.
    type Presented;

    #[wasm_bindgen(method, getter)]
    fn width(this: &Presented) -> u32;

    #[wasm_bindgen(method, getter)]
    fn height(this: &Presented) -> u32;
}

/// Called with a frame's time, and what the browser says of it.
type Told = Closure<dyn FnMut(JsValue, Presented)>;

/// A `<video>`'s frames, told of as the browser presents them until this is dropped.
pub struct Frames(Rc<Following>);

struct Following {
    video: Player,
    /// The request for the next frame, the only one outstanding.
    request: Cell<Option<u32>>,
    told: RefCell<Option<Told>>,
}

impl Following {
    fn ask(&self) {
        if let Some(told) = &*self.told.borrow() {
            match self.video.request_frame(told.as_ref().unchecked_ref()) {
                Ok(request) => self.request.set(Some(request)),
                Err(error) => log::error!("a video's frames cannot be followed: {}", said(&error)),
            }
        }
    }
}

impl Frames {
    /// Tells `arrived` the size of each frame of `video` as the browser presents it, before the
    /// page draws its own. Frames come no faster than the page draws, and none while it is hidden.
    pub fn follow(video: HtmlVideoElement, arrived: impl Fn(u32, u32) + 'static) -> Frames {
        let following = Rc::new(Following {
            video: video.unchecked_into(),
            request: Cell::new(None),
            told: RefCell::new(None),
        });
        let heard = Rc::downgrade(&following);
        *following.told.borrow_mut() = Some(Closure::new(move |_: JsValue, frame: Presented| {
            if let Some(following) = heard.upgrade() {
                following.ask();
            }
            arrived(frame.width(), frame.height());
        }));
        following.ask();
        Frames(following)
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Some(request) = self.0.request.take() {
            let _ = self.0.video.cancel_frame(request);
        }
        self.0.told.take();
    }
}

/// A track watched until this is dropped.
pub struct VideoWatch(Frames);

impl VideoWatch {
    /// What shows the track.
    pub fn video(&self) -> &HtmlVideoElement {
        &self.0.0.video
    }
}

impl Drop for VideoWatch {
    fn drop(&mut self) {
        self.video().set_src_object(None);
    }
}

impl WebRtc {
    /// Plays `track`, one this page sends or receives, and tells `arrived` of its frames as
    /// [`Frames::follow`] does. `None` where there is no such track.
    pub fn watch(
        &self,
        track: &TrackId,
        arrived: impl Fn(u32, u32) + 'static,
    ) -> Option<VideoWatch> {
        let track = self.0.track(track)?;
        match play(&track, arrived) {
            Ok(watch) => Some(watch),
            Err(error) => {
                log::error!("a video cannot be shown: {}", said(&error));
                None
            }
        }
    }
}

fn play(
    track: &MediaStreamTrack,
    arrived: impl Fn(u32, u32) + 'static,
) -> Result<VideoWatch, JsValue> {
    let video: HtmlVideoElement = web_sys::window()
        .and_then(|window| window.document())
        .ok_or("this page has no document")?
        .create_element("video")?
        .unchecked_into();
    video.set_muted(true);
    video.set_autoplay(true);
    // Else an iPhone shows it full screen of its own.
    video.set_attribute("playsinline", "")?;
    video.set_src_object(Some(&MediaStream::new_with_tracks(&js_sys::Array::of1(
        track,
    ))?));
    let frames = Frames::follow(video.clone(), arrived);
    quietly(video.play());
    Ok(VideoWatch(frames))
}
