use crate::MAX_ANSWER_BYTES;
use aspen_client_core::net::stream::{Connected, Connector, Incoming, Outgoing};
use aspen_client_core::net::{
    Enough, FileBody, FilePut, MediaRead, MediaReader, Request, Response, Runtime, Transport,
    Unanswered,
};
use aspen_client_core::sync::LocalFile;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use futures::{FutureExt, Stream};
use js_sys::{Reflect, Uint8Array};
use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    BinaryType, CloseEvent, MessageEvent, RequestCredentials, RequestInit, RequestMode, WebSocket,
};

/// The browser's I/O. Holds nothing: each request and socket is the browser's own. Not `Copy`,
/// so the code that holds one reads the same as it does for the native `Io`.
#[derive(Debug, Clone)]
pub struct Io;

impl Io {
    /// A moment as the browser's clock shows it, in the time zone it is set to then.
    pub fn local_time(&self, at_ms: i64) -> aspen_client_core::i18n::LocalTime {
        // `getTimezoneOffset` is UTC less local time, in minutes.
        let behind =
            js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at_ms as f64)).get_timezone_offset();
        aspen_client_core::i18n::LocalTime {
            at_ms,
            offset_seconds: (-behind * 60.0) as i32,
        }
    }

    /// Always succeeds; the signature is the native `Io`'s, whose runtime may fail to start.
    pub fn new() -> Result<Io, String> {
        Ok(Io)
    }

    /// What earns this device its credential: a search in slices on the page's one thread,
    /// yielding between them so the page keeps drawing.
    pub fn solver(&self) -> Rc<dyn aspen_client_core::net::PuzzleSolver> {
        Rc::new(aspen_client_core::net::SlicedSolver(Rc::new(self.clone())))
    }

    /// The page's `localStorage`, which keeps sessions too, and the page's origin.
    pub fn profile(&self) -> Result<crate::Profile, String> {
        let window = window()?;
        let origin = window.location().origin().map_err(said)?;
        let storage = match window.local_storage() {
            Ok(Some(storage)) => Some(storage),
            Ok(None) => None,
            Err(error) => {
                log::error!("localStorage: {}", said(error));
                None
            }
        };
        let storage: Rc<dyn aspen_client_core::net::Storage> = match storage {
            Some(storage) => Rc::new(LocalStorage(storage)),
            None => {
                log::error!("this page has no localStorage; nothing is remembered past it");
                Rc::new(aspen_client_core::net::MemoryStorage::default())
            }
        };
        Ok(crate::Profile {
            storage,
            vault: None,
            page_origin: Some(origin),
        })
    }
}

/// The page's `localStorage`. A refusal to keep something (storage full, blocked) is logged and
/// costs only the remembering.
struct LocalStorage(web_sys::Storage);

impl aspen_client_core::net::Storage for LocalStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get_item(key).unwrap_or_else(|error| {
            log::error!("localStorage {key}: {}", said(error));
            None
        })
    }

    fn set(&self, key: &str, value: &str) {
        if let Err(error) = self.0.set_item(key, value) {
            log::error!("localStorage {key}: {}", said(error));
        }
    }

    fn remove(&self, key: &str) {
        if let Err(error) = self.0.remove_item(key) {
            log::error!("localStorage {key}: {}", said(error));
        }
    }
}

fn window() -> Result<web_sys::Window, String> {
    web_sys::window().ok_or_else(|| "this page has no window".into())
}

/// What a JavaScript failure says, for logs.
fn said(value: JsValue) -> String {
    value
        .dyn_ref::<js_sys::Error>()
        .map(|error| String::from(error.message()))
        .or_else(|| value.as_string())
        .unwrap_or_else(|| format!("{value:?}"))
}

impl Transport for Io {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>> {
        async move { fetch(request).await.map_err(|cause| Unanswered { cause }) }.boxed_local()
    }

    fn put_file(&self, put: FilePut) -> LocalBoxFuture<'static, Result<u16, Unanswered>> {
        async move { put_file(put).await.map_err(|cause| Unanswered { cause }) }.boxed_local()
    }
}

/// An upload under way; dropping it stops the upload.
struct Uploading {
    request: web_sys::XmlHttpRequest,
    /// The handlers the request calls, kept as long as it may call them.
    _handlers: Vec<Closure<dyn FnMut(web_sys::ProgressEvent)>>,
}

impl Drop for Uploading {
    fn drop(&mut self) {
        if self.request.ready_state() != web_sys::XmlHttpRequest::DONE {
            let _ = self.request.abort();
        }
    }
}

/// `PUT`s a file with `XMLHttpRequest`, which, unlike `fetch`, says how much of a request's body
/// has gone. It carries no credentials: the URL is signed for the upload.
async fn put_file(put: FilePut) -> Result<u16, String> {
    let FilePut {
        url,
        content_type,
        body,
        byte_size: _,
        progress,
    } = put;
    let FileBody::Bytes(bytes) = body;
    let request = web_sys::XmlHttpRequest::new().map_err(said)?;
    request.open("PUT", &url).map_err(said)?;
    request
        .set_request_header("content-type", &content_type)
        .map_err(said)?;
    let (ended, ending) = oneshot::channel::<Result<(), String>>();
    let ended = Rc::new(RefCell::new(Some(ended)));
    let end = move |result: Result<(), String>| {
        let ended = ended.clone();
        move |_: web_sys::ProgressEvent| {
            if let Some(ended) = ended.borrow_mut().take() {
                let _ = ended.send(result.clone());
            }
        }
    };
    let progress = Rc::new(RefCell::new(progress));
    let on_progress =
        Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(move |event: web_sys::ProgressEvent| {
            (progress.borrow_mut())(event.loaded() as u64);
        });
    let on_load = Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(end(Ok(())));
    let on_error = Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(end(Err(
        "the upload could not reach storage".to_owned(),
    )));
    let upload = request.upload().map_err(said)?;
    upload.set_onprogress(Some(on_progress.as_ref().unchecked_ref()));
    request.set_onload(Some(on_load.as_ref().unchecked_ref()));
    request.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    request.set_onabort(Some(on_error.as_ref().unchecked_ref()));
    let uploading = Uploading {
        request,
        _handlers: vec![on_progress, on_load, on_error],
    };
    let body = Uint8Array::from(&bytes[..]);
    uploading
        .request
        .send_with_opt_buffer_source(Some(&body))
        .map_err(said)?;
    ending
        .await
        .map_err(|_| "the upload was dropped".to_owned())??;
    uploading.request.status().map_err(said)
}

async fn fetch(request: Request) -> Result<Response, String> {
    let init = RequestInit::new();
    init.set_method(request.method.as_str());
    // A deployment is reached by its bearer token alone; the page's cookies are not the client's.
    init.set_credentials(RequestCredentials::Omit);
    let headers = web_sys::Headers::new().map_err(said)?;
    for (name, value) in &request.headers {
        headers.append(name, value).map_err(said)?;
    }
    init.set_headers(&headers);
    if let Some(body) = &request.body {
        init.set_body(&Uint8Array::from(body.as_slice()));
    }
    let outgoing = web_sys::Request::new_with_str_and_init(&request.url, &init).map_err(said)?;
    let answered = JsFuture::from(window()?.fetch_with_request(&outgoing))
        .await
        .map_err(said)?;
    let answer: web_sys::Response = answered.dyn_into().map_err(said)?;
    let mut headers = Vec::new();
    let entries = js_sys::try_iter(&answer.headers())
        .map_err(said)?
        .ok_or("the answer's headers are not iterable")?;
    for entry in entries {
        let pair: js_sys::Array = entry.map_err(said)?.dyn_into().map_err(said)?;
        if let (Some(name), Some(value)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
            headers.push((name, value));
        }
    }
    Ok(Response {
        status: answer.status(),
        headers,
        body: read_body(&answer).await?,
    })
}

/// Reads the body a chunk at a time, so an answer past `MAX_ANSWER_BYTES` is refused before the
/// whole of it is held.
async fn read_body(answer: &web_sys::Response) -> Result<Vec<u8>, String> {
    let Some(stream) = answer.body() else {
        return Ok(Vec::new());
    };
    let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    let mut body = Vec::new();
    loop {
        let read = JsFuture::from(reader.read()).await.map_err(said)?;
        let done = Reflect::get(&read, &"done".into()).map_err(said)?;
        if done.as_bool() == Some(true) {
            return Ok(body);
        }
        let chunk: Uint8Array = Reflect::get(&read, &"value".into())
            .map_err(said)?
            .dyn_into()
            .map_err(said)?;
        if body.len() + chunk.length() as usize > MAX_ANSWER_BYTES {
            let _ = reader.cancel();
            return Err(format!(
                "the answer is longer than {MAX_ANSWER_BYTES} bytes"
            ));
        }
        let start = body.len();
        body.resize(start + chunk.length() as usize, 0);
        chunk.copy_to(&mut body[start..]);
    }
}

impl Io {
    /// Saves the file at `url` from a deployment's storage under `name`, as the browser saves a
    /// download: read whole, without credentials, then handed over as a download of its own
    /// (a link to storage's address would be opened rather than saved, since it is another
    /// origin's).
    pub fn save_media(
        &self,
        url: String,
        name: String,
    ) -> LocalBoxFuture<'static, Result<(), crate::SaveFailure>> {
        async move { save_media(&url, &name).await }.boxed_local()
    }
}

impl Io {
    /// Saves `bytes`, a file this app made, of the media type `mime`, as the browser saves a
    /// download named `name`.
    pub fn save_bytes(
        &self,
        name: String,
        bytes: Vec<u8>,
        mime: &'static str,
    ) -> LocalBoxFuture<'static, Result<(), crate::SaveFailure>> {
        let saved = (|| {
            let unwritten = |value: JsValue| crate::SaveFailure::Unwritten(said(value));
            let parts = js_sys::Array::of1(&Uint8Array::from(bytes.as_slice()));
            let options = web_sys::BlobPropertyBag::new();
            options.set_type(mime);
            let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
                .map_err(unwritten)?;
            download(&blob, &name)
        })();
        futures::future::ready(saved).boxed_local()
    }
}

impl Io {
    /// Asks the reader for files to send, through the browser's own picker (an
    /// `<input type="file" multiple>`), and reads each whole: the web build holds a file's bytes
    /// in memory while it uploads. Nothing when the picker is closed without a choice.
    pub fn pick_files(&self) -> LocalBoxFuture<'static, Result<Vec<LocalFile>, String>> {
        async move { pick_files().await }.boxed_local()
    }
}

async fn pick_files() -> Result<Vec<LocalFile>, String> {
    let document = window()?
        .document()
        .ok_or_else(|| "this page has no document".to_owned())?;
    let input: web_sys::HtmlInputElement = document
        .create_element("input")
        .map_err(said)?
        .unchecked_into();
    input.set_type("file");
    input.set_multiple(true);
    let (chosen, choosing) = oneshot::channel::<bool>();
    let chosen = Rc::new(RefCell::new(Some(chosen)));
    let answer = move |picked: bool| {
        let chosen = chosen.clone();
        move |_: web_sys::Event| {
            if let Some(chosen) = chosen.borrow_mut().take() {
                let _ = chosen.send(picked);
            }
        }
    };
    let on_change = Closure::<dyn FnMut(web_sys::Event)>::new(answer(true));
    let on_cancel = Closure::<dyn FnMut(web_sys::Event)>::new(answer(false));
    input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
    input
        .add_event_listener_with_callback("cancel", on_cancel.as_ref().unchecked_ref())
        .map_err(said)?;
    input.click();
    // A browser that never says the picker was closed leaves this waiting, holding nothing but
    // the input.
    let picked = choosing.await.unwrap_or(false);
    drop((on_change, on_cancel));
    let Some(files) = input.files().filter(|_| picked) else {
        return Ok(Vec::new());
    };
    let mut read = Vec::new();
    for at in 0..files.length() {
        let Some(file) = files.get(at) else {
            continue;
        };
        let buffer = JsFuture::from(file.array_buffer()).await.map_err(said)?;
        let bytes = Uint8Array::new(&buffer).to_vec();
        read.push(LocalFile {
            name: file.name(),
            mime_type: file.type_(),
            byte_size: bytes.len() as u64,
            body: FileBody::Bytes(bytes.into()),
        });
    }
    Ok(read)
}

async fn save_media(url: &str, name: &str) -> Result<(), crate::SaveFailure> {
    use crate::SaveFailure;
    let unwritten = |value: JsValue| SaveFailure::Unwritten(said(value));
    let init = RequestInit::new();
    init.set_method("GET");
    init.set_mode(RequestMode::Cors);
    init.set_credentials(RequestCredentials::Omit);
    let outgoing =
        web_sys::Request::new_with_str_and_init(url, &init).map_err(|_| SaveFailure::Unreadable)?;
    let window = window().map_err(SaveFailure::Unwritten)?;
    let answer: web_sys::Response = JsFuture::from(window.fetch_with_request(&outgoing))
        .await
        .map_err(|_| SaveFailure::Unreadable)?
        .dyn_into()
        .map_err(unwritten)?;
    if !answer.ok() {
        return Err(SaveFailure::Refused(answer.status()));
    }
    let blob: web_sys::Blob = JsFuture::from(answer.blob().map_err(unwritten)?)
        .await
        .map_err(|_| SaveFailure::Unreadable)?
        .dyn_into()
        .map_err(unwritten)?;
    download(&blob, name)
}

/// Hands `blob` to the browser as a download named `name`.
fn download(blob: &web_sys::Blob, name: &str) -> Result<(), crate::SaveFailure> {
    use crate::SaveFailure;
    let unwritten = |value: JsValue| SaveFailure::Unwritten(said(value));
    let document = window()
        .map_err(SaveFailure::Unwritten)?
        .document()
        .ok_or_else(|| SaveFailure::Unwritten("this page has no document".into()))?;
    let address = web_sys::Url::create_object_url_with_blob(blob).map_err(unwritten)?;
    let anchor: web_sys::HtmlAnchorElement = document
        .create_element("a")
        .map_err(unwritten)?
        .unchecked_into();
    anchor.set_href(&address);
    anchor.set_download(name);
    anchor.click();
    let _ = web_sys::Url::revoke_object_url(&address);
    Ok(())
}

impl MediaReader for Io {
    fn read_media(
        &self,
        url: String,
        max_bytes: usize,
        enough: Enough,
    ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
        async move {
            read_media(&url, max_bytes, enough)
                .await
                .map_err(|cause| Unanswered { cause })
        }
        .boxed_local()
    }
}

/// Reads a file from a deployment's storage as `MediaReader::read_media` says: across origins,
/// without credentials, which storage answers by letting any origin read what it serves.
async fn read_media(url: &str, max_bytes: usize, mut enough: Enough) -> Result<MediaRead, String> {
    let init = RequestInit::new();
    init.set_method("GET");
    init.set_mode(RequestMode::Cors);
    init.set_credentials(RequestCredentials::Omit);
    let outgoing = web_sys::Request::new_with_str_and_init(url, &init).map_err(said)?;
    let answered = JsFuture::from(window()?.fetch_with_request(&outgoing))
        .await
        .map_err(said)?;
    let answer: web_sys::Response = answered.dyn_into().map_err(said)?;
    let content_type = answer.headers().get("content-type").ok().flatten();
    let mut read = MediaRead {
        status: answer.status(),
        content_type,
        body: Vec::new(),
        complete: true,
    };
    let Some(stream) = answer.body().filter(|_| answer.ok()) else {
        return Ok(read);
    };
    let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    loop {
        let piece = JsFuture::from(reader.read()).await.map_err(said)?;
        let done = Reflect::get(&piece, &"done".into()).map_err(said)?;
        if done.as_bool() == Some(true) {
            return Ok(read);
        }
        let chunk: Uint8Array = Reflect::get(&piece, &"value".into())
            .map_err(said)?
            .dyn_into()
            .map_err(said)?;
        let room = max_bytes - read.body.len();
        let taken = (chunk.length() as usize).min(room);
        let start = read.body.len();
        read.body.resize(start + taken, 0);
        chunk
            .subarray(0, taken as u32)
            .copy_to(&mut read.body[start..]);
        if read.body.len() >= max_bytes || enough(&read.body) {
            // The rest of the answer is not wanted.
            let _ = reader.cancel();
            read.complete = false;
            return Ok(read);
        }
    }
}

impl Runtime for Io {
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        // `setTimeout` takes an `i32` of milliseconds; nothing waits anywhere near that long.
        let milliseconds = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            if let Ok(window) = window() {
                let _ = window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds);
            }
        });
        async move {
            let _ = JsFuture::from(promise).await;
        }
        .boxed_local()
    }

    fn now_ms(&self) -> i64 {
        js_sys::Date::now() as i64
    }

    fn random(&self) -> f64 {
        js_sys::Math::random()
    }
}

impl Connector for Io {
    fn connect(&self, url: String) -> LocalBoxFuture<'static, Result<Connected, String>> {
        async move { open(url).await }.boxed_local()
    }
}

/// An open socket with the handlers it calls, which live as long as it does. Dropped with both
/// halves of the connection, it closes.
struct Socket {
    socket: WebSocket,
    _on_open: Closure<dyn FnMut()>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_close: Closure<dyn FnMut(CloseEvent)>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onclose(None);
        let _ = self.socket.close();
    }
}

async fn open(url: String) -> Result<Connected, String> {
    let socket = WebSocket::new(&url).map_err(said)?;
    socket.set_binary_type(BinaryType::Arraybuffer);
    let (arrived, incoming) = mpsc::unbounded::<Incoming>();
    let (opened, open) = oneshot::channel::<Result<(), String>>();
    let opened = Rc::new(RefCell::new(Some(opened)));

    let on_open = {
        let opened = opened.clone();
        Closure::<dyn FnMut()>::new(move || {
            if let Some(opened) = opened.borrow_mut().take() {
                let _ = opened.send(Ok(()));
            }
        })
    };
    let on_message = {
        let arrived = arrived.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |message: MessageEvent| {
            match message.data().as_string() {
                Some(text) => {
                    let _ = arrived.unbounded_send(Incoming::Text(text));
                }
                // The event stream's frames are text; anything else is no frame of it.
                None => log::warn!("the event stream sent a frame that is not text"),
            }
        })
    };
    let on_close = {
        let opened = opened.clone();
        Closure::<dyn FnMut(CloseEvent)>::new(move |closed: CloseEvent| {
            let reason = closed.reason();
            if let Some(opened) = opened.borrow_mut().take() {
                let _ = opened.send(Err(format!(
                    "the socket closed before it opened ({}{}{reason})",
                    closed.code(),
                    if reason.is_empty() { "" } else { ": " },
                )));
            }
            let _ = arrived.unbounded_send(Incoming::Closed {
                code: closed.code(),
                reason,
            });
        })
    };
    socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    let socket = Rc::new(Socket {
        socket,
        _on_open: on_open,
        _on_message: on_message,
        _on_close: on_close,
    });
    match open.await {
        Ok(Ok(())) => Ok(Connected {
            outgoing: Rc::new(Sender(socket.clone())),
            incoming: Box::pin(Frames {
                frames: incoming,
                _socket: socket,
            }),
        }),
        Ok(Err(cause)) => Err(cause),
        Err(_) => Err("the socket's handlers were dropped".into()),
    }
}

struct Sender(Rc<Socket>);

impl Outgoing for Sender {
    fn send(&self, text: String) -> bool {
        self.0.socket.send_with_str(&text).is_ok()
    }

    fn close(&self) {
        let _ = self.0.socket.close();
    }
}

/// What arrives on a socket, holding the socket open while it is read.
struct Frames {
    frames: mpsc::UnboundedReceiver<Incoming>,
    _socket: Rc<Socket>,
}

impl Stream for Frames {
    type Item = Incoming;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Incoming>> {
        Pin::new(&mut self.frames).poll_next(cx)
    }
}

/// The browser's `User-Agent`, which says which browser and system the page runs in; empty where
/// the page has no window.
pub fn user_agent() -> String {
    web_sys::window()
        .and_then(|window| window.navigator().user_agent().ok())
        .unwrap_or_default()
}
