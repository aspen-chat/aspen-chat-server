//! The shell page each view's main frame holds, served by the helper itself at
//! [`SHELL_ORIGIN`], and what that page asks of the helper.
//!
//! The shell is a page holding one iframe, which shows the view's page with the attributes
//! `aspen_browser_protocol::frames` gives it, as the TypeScript client's iframes have them. For a
//! plugin's view, its script (`shell.js`, over `BRIDGE_SCRIPT`) is the frame's side of the bridge,
//! and it reaches the app through requests to the shell's own origin. Those are answered only
//! for the view's main frame, which only ever holds the shell; a request from the page in the
//! iframe, or from anything else, to the shell's origin is refused.

use crate::outbox;
use crate::views::Shared;
use aspen_browser_protocol::{BRIDGE_SCRIPT, Event, Page, SHELL_ORIGIN, ViewId};
use cef::rc::Rc as _;
use cef::{
    Browser, Callback, CefString, CefStringMultimap, Frame, ImplFrame, ImplPostData,
    ImplPostDataElement, ImplRequest, ImplResourceHandler, ImplResourceRequestHandler,
    ImplResponse, Request, ResourceHandler, ResourceReadCallback, ResourceRequestHandler, Response,
    ReturnValue, WrapResourceHandler, WrapResourceRequestHandler,
};
use serde::Serialize;
use std::os::raw::c_int;
use std::sync::{Arc, Mutex};

/// The shell's script, which makes the iframe and joins a plugin view's bridge to the helper.
const SHELL_SCRIPT: &str = include_str!("shell.js");

/// The most bytes one message a page posts may hold; the app refuses anything larger anyway.
const MAX_POSTED: usize = 1 << 20;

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
        ("GET", path) if path == format!("/view/{}", shared.view) => Answer::page(&shared.page),
        ("GET", "/bridge.js") => Answer::script(BRIDGE_SCRIPT),
        ("GET", "/shell.js") => Answer::script(SHELL_SCRIPT),
        ("GET", "/context") if plugin_view => {
            let context = shared
                .context
                .lock()
                .ok()
                .and_then(|context| context.clone());
            Answer::json(context.unwrap_or_else(|| "null".into()))
        }
        ("POST", "/bridge") if plugin_view => match posted(request) {
            Some(message) => {
                outbox::send(Event::Bridge {
                    view: shared.view,
                    message,
                });
                Answer::done()
            }
            None => Answer::refused(),
        },
        ("POST", "/left") if plugin_view => {
            outbox::send(Event::Left { view: shared.view });
            Answer::done()
        }
        _ => Answer::refused(),
    }
}

/// The text `request` carries, if it is text and no longer than [`MAX_POSTED`].
fn posted(request: &mut Request) -> Option<String> {
    let data = request.post_data()?;
    let mut elements = Vec::new();
    data.elements(Some(&mut elements));
    let mut bytes = Vec::new();
    for element in elements.into_iter().flatten() {
        let count = element.bytes_count();
        if bytes.len() + count > MAX_POSTED {
            return None;
        }
        let start = bytes.len();
        bytes.resize(start + count, 0);
        let read = element.bytes(count, bytes[start..].as_mut_ptr());
        bytes.truncate(start + read);
    }
    String::from_utf8(bytes).ok()
}

/// What the shell page's script reads to make its iframe.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FrameConfig<'a> {
    kind: &'static str,
    src: &'a str,
    title: &'a str,
    sandbox: &'a str,
    allow: Option<&'a str>,
    referrer_policy: &'a str,
}

/// The shell page for `page`.
fn shell_page(page: &Page) -> String {
    let frame = page.frame();
    let (kind, src, title) = match page {
        Page::Player { src, title } => ("player", src, title),
        Page::PluginView { src, title } => ("pluginView", src, title),
    };
    let config = FrameConfig {
        kind,
        src,
        title,
        sandbox: &frame.sandbox,
        allow: frame.allow.as_deref(),
        referrer_policy: &frame.referrer_policy,
    };
    // JSON in a script element ends at the first `</script>`, which no `<` written as an escape
    // can begin; JSON has `<` only inside its strings, where the escape means the same.
    let config = serde_json::to_string(&config)
        .expect("the frame's config is JSON")
        .replace('<', "\\u003c");
    format!(
        "<!doctype html>\
         <html><head><meta charset=\"utf-8\">\
         <style>html,body{{margin:0;width:100%;height:100%;overflow:hidden;background:transparent}}\
         iframe{{display:block;border:0;width:100%;height:100%}}</style>\
         <script type=\"application/json\" id=\"aspen-frame\">{config}</script>\
         <script src=\"/bridge.js\"></script><script src=\"/shell.js\"></script>\
         </head><body></body></html>"
    )
}

/// A whole answer, read out to CEF a piece at a time.
struct Answer {
    status: c_int,
    mime_type: &'static str,
    headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
    read: usize,
}

impl Answer {
    fn new(status: c_int, mime_type: &'static str, body: Vec<u8>) -> Answer {
        Answer {
            status,
            mime_type,
            headers: vec![
                ("Cache-Control", "no-store"),
                ("X-Content-Type-Options", "nosniff"),
            ],
            body,
            read: 0,
        }
    }

    fn page(page: &Page) -> Answer {
        let mut answer = Answer::new(200, "text/html", shell_page(page).into_bytes());
        answer.headers.push((
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; \
             connect-src 'self'; frame-src https: http: data:",
        ));
        answer
    }

    fn script(script: &str) -> Answer {
        Answer::new(200, "text/javascript", script.as_bytes().to_vec())
    }

    fn json(json: String) -> Answer {
        Answer::new(200, "application/json", json.into_bytes())
    }

    fn done() -> Answer {
        Answer::new(204, "text/plain", Vec::new())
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
                for (name, value) in &answer.headers {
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

    #[test]
    fn a_page_cannot_close_the_config_early() {
        let page = Page::Player {
            src: "https://example.com/?a=</script><script>alert(1)</script>".into(),
            title: "</script>".into(),
        };
        let html = shell_page(&page);
        assert_eq!(html.matches("</script>").count(), 3, "{html}");
        let start = html.find(r#"id="aspen-frame">"#).unwrap() + r#"id="aspen-frame">"#.len();
        let end = start + html[start..].find("</script>").unwrap();
        let config: serde_json::Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(
            config["src"],
            "https://example.com/?a=</script><script>alert(1)</script>"
        );
        assert_eq!(config["kind"], "player");
        assert_eq!(config["sandbox"], page.frame().sandbox.as_str());
    }
}
