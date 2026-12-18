//! What the browser tells the page of the system it runs on: the events of one of its objects as
//! a stream, and its settings as media queries ask for them.

use futures::Stream;
use futures::channel::mpsc;
use std::pin::Pin;
use std::task::{Context, Poll};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

/// Each event `name` of `target`, listened for until this is dropped. What an event carries is
/// not kept: whoever listens reads what changed.
pub(crate) struct Events {
    target: web_sys::EventTarget,
    name: &'static str,
    listener: Closure<dyn FnMut()>,
    told: mpsc::UnboundedReceiver<()>,
}

impl Events {
    pub(crate) fn of(target: &web_sys::EventTarget, name: &'static str) -> Events {
        let (tell, told) = mpsc::unbounded();
        let listener = Closure::<dyn FnMut()>::new(move || {
            let _ = tell.unbounded_send(());
        });
        if let Err(error) =
            target.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
        {
            log::warn!("listening for {name}: {error:?}");
        }
        Events {
            target: target.clone(),
            name,
            listener,
            told,
        }
    }
}

impl Stream for Events {
    type Item = ();

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<()>> {
        Pin::new(&mut self.told).poll_next(cx)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        let _ = self
            .target
            .remove_event_listener_with_callback(self.name, self.listener.as_ref().unchecked_ref());
    }
}

/// A question of the system's settings or the device, as a media query asks it.
pub(crate) struct MediaQuery(web_sys::MediaQueryList);

impl MediaQuery {
    /// `None` outside a window, or for a query the browser cannot read.
    pub(crate) fn new(query: &str) -> Option<MediaQuery> {
        web_sys::window()?
            .match_media(query)
            .ok()
            .flatten()
            .map(MediaQuery)
    }

    /// Whether it holds now, which the browser keeps current.
    pub(crate) fn matches(&self) -> bool {
        self.0.matches()
    }

    pub(crate) fn changes(&self) -> Events {
        Events::of(&self.0, "change")
    }
}
