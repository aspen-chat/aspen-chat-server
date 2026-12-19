//! Aspen fork: the window's accessibility tree, kept as elements over the canvas (`accesskit_dom`),
//! and the document's focus, which follows the app's among them.
//!
//! Everything the keyboard reaches lies in one container: the elements, and the fields an IME types
//! through ([`crate::ime_mirror`]). A field is focused only while the app's focus is a text field,
//! for which it then stands; otherwise the focused control's own element is, so a screen reader
//! says what it is. Keys bubble from either to the container, whose listeners hand them to GPUI, so
//! the app hears them the same way wherever the focus is.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use accesskit_dom::{Conduit, Host, Mirror, Receiver};
use gpui::{A11yCallbacks, accesskit};
use wasm_bindgen::JsCast;

use crate::ime_mirror::ImeMirror;
use crate::window::WebWindowInner;

pub(crate) struct Accessibility {
    container: web_sys::HtmlElement,
    mirror: RefCell<Option<Mirror>>,
    /// Whether the app's focus takes typing that the tree has no text field for, so nothing but
    /// this says the keyboard types.
    untold: Cell<bool>,
    /// How the canvas is shown, once it is.
    shown: Cell<Option<Shown>>,
}

/// CSS pixels to each of the canvas's, and how large it is in them.
#[derive(Clone, Copy)]
struct Shown {
    scale: f64,
    width: f64,
    height: f64,
}

impl Accessibility {
    pub(crate) fn new(
        document: &web_sys::Document,
        body: &web_sys::HtmlElement,
    ) -> anyhow::Result<Self> {
        let container: web_sys::HtmlElement = document
            .create_element("div")
            .map_err(|error| anyhow::anyhow!("Failed to create a container: {error:?}"))?
            .unchecked_into();
        body.append_child(&container)
            .map_err(|error| anyhow::anyhow!("Failed to append a container: {error:?}"))?;
        Ok(Self {
            container,
            mirror: RefCell::new(None),
            untold: Cell::new(false),
            shown: Cell::new(None),
        })
    }

    pub(crate) fn container(&self) -> &web_sys::HtmlElement {
        &self.container
    }

    /// The canvas is shown `width` by `height` CSS pixels, and drawn `drawn_width` pixels wide:
    /// more than the screen's own for each when the browser's zoom is.
    pub(crate) fn resize(&self, width: f64, height: f64, drawn_width: u32) {
        if drawn_width == 0 {
            return;
        }
        let shown = Shown {
            scale: width / f64::from(drawn_width),
            width,
            height,
        };
        self.shown.set(Some(shown));
        if let Some(mirror) = &*self.mirror.borrow() {
            mirror.resize(shown.scale, shown.width, shown.height);
        }
    }

    pub(crate) fn remove(&self) {
        self.mirror.borrow_mut().take();
        self.container.remove();
    }
}

impl WebWindowInner {
    /// Builds the tree from the window's first frame on: a browser does not say whether anything
    /// reads the page, so there is no later moment to begin at.
    pub(crate) fn keep_accessible(self: &Rc<Self>, callbacks: A11yCallbacks) {
        let Some(tree) = (callbacks.activation)() else {
            return;
        };
        let host = Rc::new(Reader {
            window: Rc::downgrade(self),
            action: callbacks.action,
        });
        match Mirror::new(self.accessibility.container.clone(), tree, host) {
            Ok(mirror) => {
                if let Some(shown) = self.accessibility.shown.get() {
                    mirror.resize(shown.scale, shown.width, shown.height);
                }
                *self.accessibility.mirror.borrow_mut() = Some(mirror);
            }
            Err(error) => {
                log::error!("a screen reader finds nothing here: {error:?}");
                (callbacks.deactivation)();
            }
        }
    }

    pub(crate) fn update_accessibility(self: &Rc<Self>, update: accesskit::TreeUpdate) {
        let kind = match &*self.accessibility.mirror.borrow() {
            Some(mirror) => mirror.update(update),
            None => return,
        };
        if let Some(kind) = kind {
            self.accessibility.untold.set(false);
            let moved = self.stand_in(kind);
            // What the field holds changes with no key of the app's when a message is sent or
            // another field is tabbed to, and is read from the element. A touch keyboard's own
            // edits are the element's already, and each write to it restarts that keyboard.
            if moved || !self.touch_input {
                ImeMirror::schedule_sync(self);
            }
        }
        self.settle_focus();
        if kind.is_none() && !self.accessibility.untold.get() {
            self.ime_mirror.hide();
        }
    }

    /// The app's focus takes typing, or no longer does. The frame's tree came before, and has
    /// moved the document's focus to the field wherever it has one for it.
    pub(crate) fn set_typing(&self, typing: bool) {
        self.accessibility
            .untold
            .set(typing && self.ime_mirror.is_hidden());
        self.settle_focus();
    }

    /// Whether the field typed through stands for another than it did.
    fn stand_in(&self, kind: Conduit) -> bool {
        let element = self.ime_mirror.type_as(kind);
        match &*self.accessibility.mirror.borrow() {
            Some(mirror) => mirror.stand_in(kind, &element, !self.touch_input),
            None => false,
        }
    }

    /// Puts the document's focus where the app's is, unless it is in something else of the page: a
    /// frame, or a file picker's field.
    pub(crate) fn settle_focus(&self) {
        let active = self
            .browser_window
            .document()
            .and_then(|document| document.active_element());
        if active.is_none_or(|active| {
            active.tag_name() == "BODY"
                || active == **self.canvas
                || self.accessibility.container.contains(Some(&active))
        }) {
            self.take_focus();
        }
    }

    /// Takes the document's focus for the app, from whatever has it.
    pub(crate) fn take_focus(&self) {
        // The borrow ends before anything is focused, which the mirror's own listener hears.
        let receiver = self
            .accessibility
            .mirror
            .borrow()
            .as_ref()
            .map_or(Receiver::Conduit, Mirror::receiver);
        let untold = self.accessibility.untold.get();
        let element = match receiver {
            Receiver::AsIs => return,
            Receiver::Element(element) if !untold => element,
            Receiver::Page if !untold => self.accessibility.container.clone(),
            Receiver::Conduit | Receiver::Element(_) | Receiver::Page => {
                if !self.ime_mirror.is_focused() {
                    self.ime_mirror.focus();
                }
                return;
            }
        };
        let focused = self
            .browser_window
            .document()
            .and_then(|document| document.active_element())
            .is_some_and(|active| active == *element);
        if !focused {
            let options = web_sys::FocusOptions::new();
            options.set_prevent_scroll(true);
            if let Err(error) = element.focus_with_options(&options) {
                log::warn!("a screen reader is not told what is focused: {error:?}");
            }
        }
    }
}

/// What a screen reader asks of the window through the elements.
struct Reader {
    window: Weak<WebWindowInner>,
    action: Box<dyn Fn(accesskit::ActionRequest) + Send>,
}

impl Host for Reader {
    fn act(&self, request: accesskit::ActionRequest) {
        (self.action)(request);
    }

    fn type_into(&self, kind: Conduit) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window.stand_in(kind);
        window.ime_mirror.set_read_only(false);
        if window.touch_input {
            window.show_virtual_keyboard();
        } else {
            window.ime_mirror.focus();
        }
    }
}
