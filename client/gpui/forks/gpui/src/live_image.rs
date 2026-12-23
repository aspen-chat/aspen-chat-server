//! Aspen fork: a picture that changes outside the scene, as a video's does. Its pixels stand in a
//! texture of its own, which the renderer fills again from the page's `<video>` as it presents, so
//! a new frame costs the window neither a layout nor a paint: the scene last drawn is presented
//! again. It is drawn as any picture is, by [`Window::paint_live_image`], so what clips, rounds,
//! fades, and covers a picture does the same to it.
//!
//! [`Window::paint_live_image`]: crate::Window::paint_live_image

use crate::{DevicePixels, PlatformAtlas, Size, size};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync,
};

/// A picture the renderer reads from a `<video>` element; a clone is the same picture. Its texture
/// is let go with the last clone.
#[derive(Clone, Debug)]
pub struct LiveImage(Rc<Held>);

/// A picture a renderer keeps a texture of, for as long as it lasts.
#[doc(hidden)]
#[derive(Debug)]
pub struct WeakLiveImage(Weak<Held>);

struct Held {
    video: web_sys::HtmlVideoElement,
    mirrored: bool,
    size: Cell<Size<DevicePixels>>,
    /// Whether a frame has come that the texture does not have.
    fresh: Cell<bool>,
    /// Whether the scene last presented draws it.
    shown: Cell<bool>,
    place: RefCell<Option<Place>>,
}

/// Where a picture was last painted.
struct Place {
    present: Rc<dyn Fn()>,
    atlas: sync::Weak<dyn PlatformAtlas>,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("size", &self.size.get())
            .field("mirrored", &self.mirrored)
            .finish_non_exhaustive()
    }
}

impl PartialEq for LiveImage {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LiveImage {}

impl LiveImage {
    /// What `video` shows, as a mirror shows it if `mirrored`. Nothing is drawn of it until a
    /// frame is told of ([`Self::frame_arrived`]).
    pub fn new(video: web_sys::HtmlVideoElement, mirrored: bool) -> Self {
        Self(Rc::new(Held {
            video,
            mirrored,
            size: Cell::new(Size::default()),
            fresh: Cell::new(false),
            shown: Cell::new(false),
            place: RefCell::new(None),
        }))
    }

    /// Tells of a new frame, `width` by `height`, which the window that shows the picture presents
    /// in its next one; nothing is drawn for a picture no window shows. Answers whether the
    /// picture's size changed, when what draws it must be painted again to draw it at all.
    pub fn frame_arrived(&self, width: u32, height: u32) -> bool {
        let size = size(DevicePixels(width as i32), DevicePixels(height as i32));
        self.0.fresh.set(true);
        if self.0.size.replace(size) != size {
            return true;
        }
        self.present_later();
        false
    }

    /// Asks the window that shows the picture for a frame that presents it, as for a frame the
    /// renderer has left for later ([`Self::fresh`] stays true); nothing for a picture no window
    /// shows.
    #[doc(hidden)]
    pub fn present_later(&self) {
        if self.0.shown.get()
            && let Some(place) = &*self.0.place.borrow()
        {
            (place.present)();
        }
    }

    /// The size of the newest frame; nothing before the first.
    pub fn size(&self) -> Size<DevicePixels> {
        self.0.size.get()
    }

    pub(crate) fn mirrored(&self) -> bool {
        self.0.mirrored
    }

    /// Notes the window the picture is painted in: how a new frame is presented there, and the
    /// atlas that holds its texture.
    pub(crate) fn painted(
        &self,
        present: impl FnOnce() -> Rc<dyn Fn()>,
        atlas: &sync::Arc<dyn PlatformAtlas>,
    ) {
        let mut place = self.0.place.borrow_mut();
        let here = sync::Arc::downgrade(atlas);
        if place
            .as_ref()
            .is_none_or(|place| !place.atlas.ptr_eq(&here))
        {
            *place = Some(Place {
                present: present(),
                atlas: here,
            });
        }
    }

    #[doc(hidden)]
    pub fn downgrade(&self) -> WeakLiveImage {
        WeakLiveImage(Rc::downgrade(&self.0))
    }

    /// The element to read the newest frame from.
    #[doc(hidden)]
    pub fn video(&self) -> &web_sys::HtmlVideoElement {
        &self.0.video
    }

    /// Whether a frame has come that is not in the picture's texture.
    #[doc(hidden)]
    pub fn fresh(&self) -> bool {
        self.0.fresh.get()
    }

    /// Notes that the newest frame is in the picture's texture.
    #[doc(hidden)]
    pub fn set_drawn(&self) {
        self.0.fresh.set(false);
    }

    /// Whether the scene last presented draws the picture.
    #[doc(hidden)]
    pub fn shown(&self) -> bool {
        self.0.shown.get()
    }

    /// Notes whether the scene being presented draws the picture.
    #[doc(hidden)]
    pub fn set_shown(&self, shown: bool) {
        self.0.shown.set(shown);
    }
}

impl WeakLiveImage {
    pub fn upgrade(&self) -> Option<LiveImage> {
        self.0.upgrade().map(LiveImage)
    }

    pub fn is(&self, image: &LiveImage) -> bool {
        std::ptr::eq(self.0.as_ptr(), Rc::as_ptr(&image.0))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(atlas) = self.place.take().and_then(|place| place.atlas.upgrade()) {
            atlas.sweep_live_images();
        }
    }
}
