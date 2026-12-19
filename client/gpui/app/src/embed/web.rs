//! A page shown in the web build: an iframe of the app's own page, which lies under the canvas and
//! shows through it where the view is drawn (`gpui_platform_web`'s `native_views`), so the browser
//! draws it, scrolls it, and gives it the pointer and the keyboard itself.
//!
//! The iframe has the attributes every client gives it ([`Page::frame`]), which are what holds the
//! page to its sandbox, under the Content-Security-Policy the deployment serves the app with. A
//! plugin's view speaks over the port `bridge.js` hands its first load and no other way: the app
//! listens to nothing posted to its own window, where any frame may post.

use super::{EmbedEvent, Face, NoticeAction, Page, Port, notice, unavailable};
use crate::theme::{Look, Scheme};
use aspen_client_core::i18n::tr;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::web::native_view;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// `embed_shell/src/bridge.js`, which the page runs before the app (`web/start.js`).
    #[wasm_bindgen(catch, js_name = aspenBridge)]
    fn aspen_bridge(frame: &web_sys::HtmlIFrameElement, host: &JsValue) -> Result<Bridge, JsValue>;

    type Bridge;
    #[wasm_bindgen(method)]
    fn post(this: &Bridge, message: &JsValue);
}

thread_local! {
    /// How many frames have been made, by which each is named in the document.
    static FRAMES: Cell<u64> = const { Cell::new(0) };
}

/// The host of the app's own page.
pub(super) fn host() -> String {
    web_sys::window()
        .and_then(|window| window.location().hostname().ok())
        .unwrap_or_default()
}

enum State {
    /// The frame is made when the view is first drawn, in the window it is drawn in.
    Opening,
    Showing(Shown),
    /// The browser refused to make the frame.
    Unavailable,
    /// A plugin's view went to another page; see `EmbedEvent::Left`.
    Left,
}

struct Shown {
    frame: web_sys::HtmlIFrameElement,
    view: NativeView,
    port: Port,
    joined: Option<Joined>,
}

/// The app's side of a plugin view's bridge.
struct Joined {
    bridge: Bridge,
    _heard: Task<()>,
    _context: Closure<dyn Fn() -> JsValue>,
    _send: Closure<dyn Fn(JsValue)>,
    _left: Closure<dyn Fn()>,
}

/// What a plugin's view is told of when it first loads.
#[derive(Default)]
struct Told {
    context: Option<serde_json::Value>,
    faces: Vec<Face>,
}

/// What `bridge.js` calls the app with.
enum Heard {
    Message(serde_json::Value),
    Left,
}

/// A page the app shows inside itself: a provider's player in a video card, a plugin's view of a
/// channel, or a mail.
pub struct BrowserView {
    page: Page,
    outside: Option<String>,
    /// What a plugin's view says on leaving, from the plugin channel, which names the plugin.
    left: Option<SharedString>,
    /// Read by the bridge, which calls from outside the app.
    told: Rc<RefCell<Told>>,
    state: State,
}

impl EventEmitter<EmbedEvent> for BrowserView {}

impl BrowserView {
    pub fn new(
        page: Page,
        outside: Option<String>,
        left: Option<SharedString>,
        context: Option<serde_json::Value>,
        _: &mut Context<Self>,
    ) -> BrowserView {
        BrowserView {
            page,
            outside,
            left,
            told: Rc::new(RefCell::new(Told {
                context,
                faces: Vec::new(),
            })),
            state: State::Opening,
        }
    }

    /// For a plugin's view: posts `message` to the page over its port, while it has one.
    pub fn post(&self, message: &serde_json::Value) {
        if let State::Showing(Shown {
            joined: Some(joined),
            ..
        }) = &self.state
        {
            match given(message, "theme", &self.told.borrow().faces) {
                Ok(message) => joined.bridge.post(&message),
                Err(error) => log::error!("a view is not told something: {error:?}"),
            }
        }
    }

    /// For a plugin's view: posts `message` over `port`, if that is still the page's port.
    pub fn reply(&self, port: Port, message: &serde_json::Value) {
        if let State::Showing(shown) = &self.state
            && shown.port == port
        {
            self.post(message);
        }
    }

    /// For a plugin's view: what its next `hello` says.
    pub fn set_context(&mut self, context: serde_json::Value) {
        self.told.borrow_mut().context = Some(context);
    }

    /// For a plugin's view: the person's own faces drawn now, which the theme of its next `hello`
    /// and of each theme posted after names.
    pub fn set_faces(&mut self, faces: Vec<Face>) {
        self.told.borrow_mut().faces = faces;
    }

    /// Puts the page in a new frame of `window`.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<Shown, JsValue> {
        let number = FRAMES.replace(FRAMES.get() + 1);
        let document = web_sys::window()
            .and_then(|window| window.document())
            .ok_or("there is no document")?;
        let frame: web_sys::HtmlIFrameElement = document.create_element("iframe")?.unchecked_into();
        let attributes = self.page.frame();
        frame.set_id(&format!("embed-{number}"));
        frame.set_title(self.page.title());
        frame.set_attribute("sandbox", &attributes.sandbox)?;
        if let Some(allow) = &attributes.allow {
            frame.set_attribute("allow", allow)?;
        }
        frame.set_attribute("referrerpolicy", &attributes.referrer_policy)?;
        // What listens is in place before the frame begins to load.
        let joined = match &self.page {
            Page::PluginView { .. } => Some(self.join(&frame, cx)?),
            Page::Player { .. } | Page::Mail { .. } => None,
        };
        match &self.page {
            Page::Player { src, .. } | Page::PluginView { src, .. } => frame.set_src(src),
            Page::Mail { html, .. } => frame.set_srcdoc(&aspen_embed_shell::mail_document(html)),
        }
        let view = native_view(&frame, window, cx)
            .map_err(|error| JsValue::from_str(&format!("{error:#}")))?;
        Ok(Shown {
            frame,
            view,
            port: Port(number),
            joined,
        })
    }

    fn join(
        &self,
        frame: &web_sys::HtmlIFrameElement,
        cx: &mut Context<Self>,
    ) -> Result<Joined, JsValue> {
        let (tell, mut heard) = mpsc::unbounded();
        let told = self.told.clone();
        let context = Closure::<dyn Fn() -> JsValue>::new(move || {
            let told = told.borrow();
            let context = told.context.as_ref();
            context
                .and_then(|context| given(context, "theme", &told.faces).ok())
                .unwrap_or(JsValue::NULL)
        });
        let said = tell.clone();
        let send = Closure::<dyn Fn(JsValue)>::new(move |message: JsValue| {
            // What has no JSON (a function, something holding itself) is no message.
            let read = js_sys::JSON::stringify(&message)
                .ok()
                .and_then(|text| text.as_string())
                .and_then(|text| serde_json::from_str(&text).ok());
            if let Some(message) = read {
                let _ = said.unbounded_send(Heard::Message(message));
            }
        });
        let left = Closure::<dyn Fn()>::new(move || {
            let _ = tell.unbounded_send(Heard::Left);
        });
        let host = js_sys::Object::new();
        for (name, called) in [
            ("context", context.as_ref()),
            ("send", send.as_ref()),
            ("left", left.as_ref()),
        ] {
            js_sys::Reflect::set(&host, &name.into(), called)?;
        }
        let bridge = aspen_bridge(frame, &host)?;
        let heard = cx.spawn(async move |this, cx| {
            while let Some(heard) = heard.next().await {
                if this.update(cx, |this, cx| this.heard(heard, cx)).is_err() {
                    break;
                }
            }
        });
        Ok(Joined {
            bridge,
            _heard: heard,
            _context: context,
            _send: send,
            _left: left,
        })
    }

    fn heard(&mut self, heard: Heard, cx: &mut Context<Self>) {
        let State::Showing(shown) = &self.state else {
            return;
        };
        match heard {
            Heard::Message(message) => cx.emit(EmbedEvent::Message {
                port: shown.port,
                message,
            }),
            Heard::Left => {
                self.state = State::Left;
                cx.emit(EmbedEvent::Left);
                cx.notify();
            }
        }
    }

    /// How round the corners are that the page is drawn to, which are those of the border drawn
    /// around it: a video card's upper two, and all a mail's.
    fn corners(&self, window: &Window) -> Corners<Pixels> {
        let inside = rems(0.375).to_pixels(window.rem_size()) - px(1.);
        match self.page {
            Page::Player { .. } => Corners {
                top_left: inside,
                top_right: inside,
                ..Corners::default()
            },
            Page::PluginView { .. } => Corners::default(),
            Page::Mail { .. } => Corners::all(inside),
        }
    }

    fn shown(&self, shown: &Shown, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let background = match self.page {
            Page::Player { .. } => theme.muted,
            Page::PluginView { .. } => theme.background,
            Page::Mail { .. } => white(),
        };
        shown.view.set_background(background, cx);
        shown.view.set_corner_radii(self.corners(window), cx);
        // A page that says nothing of its own scheme is drawn on white under another scheme than
        // the one the page around it has.
        let scheme = match cx.global::<Look>().scheme {
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        };
        shown
            .frame
            .style()
            .set_property("color-scheme", scheme)
            .ok();
        let focus = shown.view.focus_handle(cx).tab_stop(true);
        div()
            .id("browser-view")
            .test_support()
            .size_full()
            .track_focus(&focus)
            .role(Role::Iframe)
            .aria_label(SharedString::from(self.page.title().to_owned()))
            .accessibility_id(shown.frame.id())
            // A press beside a frame takes the keyboard from it, whatever it lands on.
            .on_mouse_down_out(move |_, window, cx| {
                if focus.is_focused(window) {
                    window.blur(cx);
                }
            })
            .child(shown.view.surface())
            .into_any_element()
    }
}

/// `value` as a page is given it, with `faces` named in the theme it holds under `theme`, each
/// with its file as the bytes a page registers it from.
fn given(value: &serde_json::Value, theme: &str, faces: &[Face]) -> Result<JsValue, JsValue> {
    let given = js_sys::JSON::parse(&value.to_string())?;
    let theme = js_sys::Reflect::get(&given, &theme.into())?;
    if !theme.is_object() {
        return Ok(given);
    }
    let fonts = js_sys::Reflect::get(&theme, &"fonts".into())?;
    if fonts.is_object() {
        let named = js_sys::Array::new();
        for face in faces {
            let data = js_sys::Uint8Array::from(&*face.file()).buffer();
            let entry = js_sys::Object::new();
            for (name, value) in [
                ("family", JsValue::from_str(&face.family)),
                ("weight", JsValue::from_str(&face.weight)),
                ("style", JsValue::from_str(&face.style)),
                ("data", data.into()),
            ] {
                js_sys::Reflect::set(&entry, &name.into(), &value)?;
            }
            named.push(&entry);
        }
        js_sys::Reflect::set(&fonts, &"faces".into(), &named)?;
    }
    Ok(given)
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let State::Opening = self.state {
            self.state = match self.open(window, cx) {
                Ok(shown) => State::Showing(shown),
                Err(error) => {
                    log::error!("a page cannot be shown: {error:?}");
                    State::Unavailable
                }
            };
        }
        match &self.state {
            State::Showing(shown) => self.shown(shown, window, cx),
            State::Opening | State::Unavailable => unavailable(self.outside.clone(), cx),
            State::Left => {
                let entity = cx.entity().downgrade();
                let left = self.left.as_ref().map(ToString::to_string);
                notice(
                    left.unwrap_or_else(tr::embed::crashed),
                    Some(NoticeAction::new(
                        tr::plugins::reload_view(),
                        move |_, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.state = State::Opening;
                                cx.notify();
                            });
                        },
                    )),
                    cx,
                )
            }
        }
    }
}
