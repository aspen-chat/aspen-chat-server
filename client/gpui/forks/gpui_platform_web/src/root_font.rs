//! Aspen fork: the text size the browser's reader chose, which a page follows through its root
//! font size: 16 CSS pixels unless they chose another, or the page sets one.

use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// The root font size browsers start from, in CSS pixels.
const DEFAULT_PIXELS: f32 = 16.;

/// The factors text is drawn at, as GPUI's Linux platform bounds the desktop's.
const FACTORS: std::ops::RangeInclusive<f32> = 0.5..=3.;

pub(crate) type Changed = Rc<RefCell<Option<Box<dyn FnMut()>>>>;

/// Watches the root font size through an unseen element one root em high, since a browser tells a
/// page of a change only by laying it out again.
pub(crate) struct RootFont {
    window: web_sys::Window,
    changed: Changed,
    element: web_sys::HtmlElement,
    observer: web_sys::ResizeObserver,
    _observed: Closure<dyn FnMut()>,
}

impl RootFont {
    pub(crate) fn watch(window: &web_sys::Window) -> Result<Self, JsValue> {
        let document = window.document().ok_or("the window has no document")?;
        let body = document.body().ok_or("the document has no body")?;
        let element: web_sys::HtmlElement = document.create_element("div")?.unchecked_into();
        let style = element.style();
        for (property, value) in [
            ("position", "fixed"),
            ("top", "0"),
            ("left", "0"),
            ("width", "1px"),
            ("height", "1rem"),
            ("visibility", "hidden"),
            ("pointer-events", "none"),
        ] {
            style.set_property(property, value)?;
        }
        element.set_attribute("aria-hidden", "true")?;
        body.append_child(&element)?;
        let changed = Changed::default();
        let observed = Closure::<dyn FnMut()>::new({
            let changed = changed.clone();
            move || {
                // Put back after the call, which may set another.
                let callback = changed.borrow_mut().take();
                if let Some(mut callback) = callback {
                    callback();
                    changed.borrow_mut().get_or_insert(callback);
                }
            }
        });
        let observer = web_sys::ResizeObserver::new(observed.as_ref().unchecked_ref())?;
        observer.observe(&element);
        Ok(Self {
            window: window.clone(),
            changed,
            element,
            observer,
            _observed: observed,
        })
    }

    pub(crate) fn on_change(&self, callback: Box<dyn FnMut()>) {
        *self.changed.borrow_mut() = Some(callback);
    }

    /// How many times the default the root font size is.
    pub(crate) fn factor(&self) -> f32 {
        let size = || {
            let root = self.window.document()?.document_element()?;
            let style = self.window.get_computed_style(&root).ok()??;
            style.get_property_value("font-size").ok()
        };
        size().as_deref().and_then(factor_of).unwrap_or(1.)
    }
}

impl Drop for RootFont {
    fn drop(&mut self) {
        self.observer.disconnect();
        self.element.remove();
    }
}

/// The factor of a computed `font-size`, which is always in pixels.
fn factor_of(size: &str) -> Option<f32> {
    let pixels: f32 = size.strip_suffix("px")?.parse().ok()?;
    let factor = pixels / DEFAULT_PIXELS;
    (factor.is_finite() && factor > 0.)
        .then(|| factor.clamp(*FACTORS.start(), *FACTORS.end()))
}
