//! The helper as the host of `aspen_embed_shell`'s shell page, which each view's main frame
//! holds: the helper serves the page at [`SHELL_ORIGIN`] itself, and the page's transport
//! (`host.js`) reaches the app through requests to that origin. Those are answered only for the
//! view's main frame, which only ever holds the shell; a request from the page in the iframe, or
//! from anything else, to the shell's origin is refused.

use crate::outbox;
use crate::views::Shared;
use aspen_browser_protocol::{Event, Page, ViewId};
use aspen_embed_shell::{FromShell, MAX_FROM_SHELL_BYTES, SHELL_ORIGIN};
use cef::rc::Rc as _;
use cef::{
    Browser, Callback, CefString, CefStringMultimap, Frame, ImplFrame, ImplPostData,
    ImplPostDataElement, ImplRequest, ImplResourceHandler, ImplResourceRequestHandler,
    ImplResponse, Request, ResourceHandler, ResourceReadCallback, ResourceRequestHandler, Response,
    ReturnValue, WrapResourceHandler, WrapResourceRequestHandler,
};
use std::os::raw::c_int;
use std::sync::{Arc, Mutex};

/// The shell's transport to the helper.
const TRANSPORT: &str = include_str!("host.js");

/// The address of `view`'s shell page.
pub fn url(view: ViewId) -> String {
    format!("{SHELL_ORIGIN}/view/{view}")
}

/// Whether `url` is on the shell's origin, read whole.
pub fn is_shell(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.origin().ascii_serialization() == SHELL_ORIGIN)
}

/// What answers the requests a view's browser makes to the shell's origin.
pub fn requests(shared: Arc<Shared>) -> ResourceRequestHandler {
    ShellRequests::new(shared)
}

cef::wrap_resource_request_handler! {
    struct ShellRequests {
        shared: Arc<Shared>,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            // cef-rs's default would cancel every request.
            ReturnValue::CONTINUE
        }

        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let main = frame.is_some_and(|frame| frame.is_main() != 0);
            let answer = match request {
                Some(request) if main => answer(&self.shared, request),
                _ => Answer::refused(),
            };
            Some(Body::new(Arc::new(Mutex::new(answer))))
        }
    }
}

/// The answer to `request`, made by `shared`'s view's main frame.
fn answer(shared: &Shared, request: &mut Request) -> Answer {
    let url = CefString::from(&request.url()).to_string();
    let Ok(url) = url::Url::parse(&url) else {
        return Answer::refused();
    };
    let method = CefString::from(&request.method()).to_string();
    let plugin_view = matches!(shared.page, Page::PluginView { .. });
    match (method.as_str(), url.path()) {
        ("GET", path) if path == format!("/view/{}", shared.view) => {
            let context = shared.context.lock().ok().and_then(|held| held.clone());
            let faces = shared
                .faces
                .lock()
                .map(|held| held.clone())
                .unwrap_or_default();
            let page = aspen_embed_shell::page(&shared.page, context.as_ref(), &faces, TRANSPORT);
            Answer::new(200, "text/html", page.into_bytes())
        }
        ("POST", "/host") if plugin_view => {
            let event = match posted(request).as_deref().and_then(FromShell::read) {
                Some(FromShell::Bridge { message }) => Event::Bridge {
                    view: shared.view,
                    message: message.to_string(),
                },
                Some(FromShell::Left) => Event::Left { view: shared.view },
                None => return Answer::refused(),
            };
            outbox::send(event);
            Answer::new(204, "text/plain", Vec::new())
        }
        _ => Answer::refused(),
    }
}

/// The text `request` carries, if it is text and no longer than [`MAX_FROM_SHELL_BYTES`].
fn posted(request: &mut Request) -> Option<String> {
    let data = request.post_data()?;
    // CEF fills as many elements as the list already holds.
    let mut elements = vec![None; data.element_count()];
    data.elements(Some(&mut elements));
    let mut bytes = Vec::new();
    for element in elements.into_iter().flatten() {
        let count = element.bytes_count();
        if bytes.len() + count > MAX_FROM_SHELL_BYTES {
            return None;
        }
        let start = bytes.len();
        bytes.resize(start + count, 0);
        let read = element.bytes(count, bytes[start..].as_mut_ptr());
        bytes.truncate(start + read);
    }
    String::from_utf8(bytes).ok()
}

/// The headers of every answer.
const HEADERS: [(&str, &str); 2] = [
    ("Cache-Control", "no-store"),
    ("X-Content-Type-Options", "nosniff"),
];

/// A whole answer, read out to CEF a piece at a time.
struct Answer {
    status: c_int,
    mime_type: &'static str,
    body: Vec<u8>,
    read: usize,
}

impl Answer {
    fn new(status: c_int, mime_type: &'static str, body: Vec<u8>) -> Answer {
        Answer {
            status,
            mime_type,
            body,
            read: 0,
        }
    }

    fn refused() -> Answer {
        Answer::new(404, "text/plain", Vec::new())
    }
}

cef::wrap_resource_handler! {
    struct Body {
        answer: Arc<Mutex<Answer>>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut c_int>,
            _callback: Option<&mut Callback>,
        ) -> c_int {
            if let Some(handle_request) = handle_request {
                *handle_request = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            let Ok(answer) = self.answer.lock() else {
                return;
            };
            if let Some(response) = response {
                response.set_status(answer.status);
                response.set_mime_type(Some(&CefString::from(answer.mime_type)));
                response.set_charset(Some(&CefString::from("utf-8")));
                let mut headers = CefStringMultimap::new();
                for (name, value) in HEADERS {
                    headers.append(name, value);
                }
                response.set_header_map(Some(&mut headers));
            }
            if let Some(length) = response_length {
                *length = answer.body.len() as i64;
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: c_int,
            bytes_read: Option<&mut c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> c_int {
            let (Ok(mut answer), Some(bytes_read)) = (self.answer.lock(), bytes_read) else {
                return 0;
            };
            let left = answer.body.len() - answer.read;
            let count = left.min(usize::try_from(bytes_to_read).unwrap_or(0));
            if count == 0 || data_out.is_null() {
                *bytes_read = 0;
                return 0;
            }
            // SAFETY: CEF hands a buffer of `bytes_to_read` bytes, valid for this call.
            unsafe {
                std::ptr::copy_nonoverlapping(answer.body[answer.read..].as_ptr(), data_out, count);
            }
            answer.read += count;
            *bytes_read = count as c_int;
            1
        }

        fn cancel(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_shells_origin_is_the_shells() {
        assert!(is_shell(&url(7)));
        assert!(is_shell("https://embed.aspen.invalid/bridge"));
        assert!(is_shell("https://EMBED.aspen.invalid:443/x"));
        assert!(!is_shell("https://embed.aspen.invalid.example.com/"));
        assert!(!is_shell("http://embed.aspen.invalid/"));
        assert!(!is_shell("https://embed.aspen.invalid:8443/"));
        assert!(!is_shell("https://user@example.com/@embed.aspen.invalid/"));
        assert!(!is_shell("not a url"));
    }
}
