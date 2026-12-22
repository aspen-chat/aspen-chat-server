pub mod font_files;
mod worker;

pub use worker::{decode_picture, unpack_font, work_at};

use crate::MAX_ANSWER_BYTES;
use aspen_client_core::net::stream::{Connected, Connector, Incoming, Outgoing};
use aspen_client_core::net::{
    Enough, FileBody, FilePut, MediaRead, MediaReader, Request, Response, Runtime, Transport,
    Unanswered,
};
use aspen_client_core::signed_out::{PROFILE_ELEMENT_ID, served_profile};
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
    BinaryType, CloseEvent, MessageEvent, RequestCredentials, RequestInit, RequestMode,
    RequestRedirect, WebSocket,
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

    /// What earns this device its credential: a search across workers.
    pub fn solver(&self) -> Rc<dyn aspen_client_core::net::PuzzleSolver> {
        Rc::new(worker::WorkerSolver(self.clone()))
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

impl Io {
    /// The address the page was opened at, as the browser holds it now (`location.href`).
    pub fn page_address(&self) -> Option<String> {
        window().ok()?.location().href().ok()
    }

    /// The deployment's profile as the page was served with it.
    pub fn page_profile(&self) -> Option<aspen_client_api::DeploymentProfile> {
        let window = window().ok()?;
        let element = window.document()?.get_element_by_id(PROFILE_ELEMENT_ID)?;
        served_profile(&element.text_content()?, &window.location().origin().ok()?)
    }

    /// Changes the address the page shows, and that a reload or a bookmark opens, to `path` on
    /// the page's own origin, without loading it or adding to the tab's history.
    pub fn replace_page_address(&self, path: &str) {
        let replaced = window().and_then(|window| {
            window
                .history()
                .and_then(|history| history.replace_state_with_url(&JsValue::NULL, "", Some(path)))
                .map_err(said)
        });
        if let Err(error) = replaced {
            log::error!("replacing the page's address: {error}");
        }
    }

    /// Changes the address the page shows as [`Self::replace_page_address`] does, as an entry of
    /// the tab's history after the one it is at, which the browser's Back returns to.
    pub fn add_page_address(&self, path: &str) {
        let added = window().and_then(|window| {
            window
                .history()
                .and_then(|history| history.push_state_with_url(&JsValue::NULL, "", Some(path)))
                .map_err(said)
        });
        if let Err(error) = added {
            log::error!("adding to the page's history: {error}");
        }
    }

    /// Sends this tab to `url`, leaving the app, as an identity provider's sign-in needs.
    pub fn leave_page_for(&self, url: &str) {
        let left = window().and_then(|window| window.location().assign(url).map_err(said));
        if let Err(error) = left {
            log::error!("leaving the page: {error}");
        }
    }

    /// The tab's own storage (`sessionStorage`), which keeps what only this tab may take back;
    /// `None` where the browser keeps none.
    pub fn tab_storage(&self) -> Option<Rc<dyn aspen_client_core::net::TabStorage>> {
        match window().ok()?.session_storage() {
            Ok(Some(storage)) => Some(Rc::new(LocalStorage(storage))),
            Ok(None) => None,
            Err(error) => {
                log::error!("sessionStorage: {}", said(error));
                None
            }
        }
    }

    /// The browser's passkey authenticators, where the browser has WebAuthn.
    pub fn authenticator(&self) -> Option<Rc<dyn aspen_client_core::net::Authenticator>> {
        let window = window().ok()?;
        let has_webauthn = Reflect::has(&window, &"PublicKeyCredential".into()).unwrap_or(false);
        let hostname = window.location().hostname().ok()?;
        has_webauthn.then(|| {
            Rc::new(PageAuthenticator { hostname }) as Rc<dyn aspen_client_core::net::Authenticator>
        })
    }
}

/// The browser's own authenticators, reached through `navigator.credentials` (the TypeScript
/// client's `runInPage`).
struct PageAuthenticator {
    hostname: String,
}

type Credential = serde_json::Map<String, serde_json::Value>;

impl aspen_client_core::net::Authenticator for PageAuthenticator {
    fn hostname(&self) -> String {
        self.hostname.clone()
    }

    fn run(
        &self,
        purpose: aspen_client_api::PasskeyPurpose,
        public_key: serde_json::Value,
    ) -> LocalBoxFuture<'static, Result<Option<Credential>, String>> {
        webauthn(purpose, public_key).boxed_local()
    }
}

/// Runs a ceremony with `navigator.credentials`: the deployment's options with their base64url
/// fields as the bytes WebAuthn takes (`creationOptions`, `requestOptions`), and the credential
/// it gives as the JSON the deployment reads (`encodeCredential`).
async fn webauthn(
    purpose: aspen_client_api::PasskeyPurpose,
    public_key: serde_json::Value,
) -> Result<Option<Credential>, String> {
    use aspen_client_api::PasskeyPurpose;
    let register = match purpose {
        PasskeyPurpose::Register => true,
        PasskeyPurpose::SignIn | PasskeyPurpose::Reauthenticate => false,
        PasskeyPurpose::Unrecognized => {
            return Err(
                "the deployment asked for a passkey ceremony this app does not know".into(),
            );
        }
    };
    let options = js_sys::JSON::parse(&public_key.to_string()).map_err(said)?;
    if !options.is_object() {
        return Err("the deployment's passkey options carry no publicKey".into());
    }
    as_bytes(&options, "challenge")?;
    if register {
        as_bytes(&property(&options, "user")?, "id")?;
    }
    for list in ["excludeCredentials", "allowCredentials"] {
        let descriptors = property(&options, list)?;
        if let Some(descriptors) = descriptors.dyn_ref::<js_sys::Array>() {
            for descriptor in descriptors.iter() {
                as_bytes(&descriptor, "id")?;
            }
        }
    }
    let request = js_sys::Object::new();
    Reflect::set(&request, &"publicKey".into(), &options).map_err(said)?;
    let credentials = window()?.navigator().credentials();
    let asked = if register {
        credentials.create_with_options(request.unchecked_ref())
    } else {
        credentials.get_with_options(request.unchecked_ref())
    }
    .map_err(said)?;
    let credential = match JsFuture::from(asked).await {
        Ok(credential) => credential,
        Err(refusal) => {
            let name = property(&refusal, "name")
                .ok()
                .and_then(|name| name.as_string())
                .unwrap_or_default();
            // The browser reports a dismissed prompt, a timeout, and "no credential here" alike.
            if name == "NotAllowedError" {
                return Ok(None);
            }
            return Err(format!("{name}: {}", said(refusal)));
        }
    };
    if credential.is_null() || credential.is_undefined() {
        return Ok(None);
    }
    encode_credential(&credential).map(Some)
}

/// `object[key]`.
fn property(object: &JsValue, key: &str) -> Result<JsValue, String> {
    Reflect::get(object, &key.into()).map_err(said)
}

/// Replaces `object[key]`, a base64url string, with its bytes; leaves anything else.
fn as_bytes(object: &JsValue, key: &str) -> Result<(), String> {
    use base64::Engine as _;
    let Some(text) = property(object, key)?.as_string() else {
        return Ok(());
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|error| format!("{key} is not base64url: {error}"))?;
    Reflect::set(object, &key.into(), &Uint8Array::from(bytes.as_slice()))
        .map(|_| ())
        .map_err(said)
}

/// An `ArrayBuffer` property as base64url.
fn base64url_of(object: &JsValue, key: &str) -> Result<serde_json::Value, String> {
    use base64::Engine as _;
    let buffer = property(object, key)?;
    let bytes = Uint8Array::new(&buffer).to_vec();
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(bytes)
        .into())
}

/// Calls the method `name` of `object` with no arguments.
fn call(object: &JsValue, name: &str) -> Result<JsValue, String> {
    let method: js_sys::Function = property(object, name)?
        .dyn_into()
        .map_err(|_| format!("{name} is not a function"))?;
    method.call0(object).map_err(said)
}

/// What a JavaScript value is as JSON.
fn json_of(value: &JsValue) -> Result<serde_json::Value, String> {
    let text = js_sys::JSON::stringify(value)
        .map_err(said)?
        .as_string()
        .unwrap_or_else(|| "null".to_owned());
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// A credential the browser gave, as the JSON the deployment reads (`encodeCredential`).
fn encode_credential(credential: &JsValue) -> Result<Credential, String> {
    let response = property(credential, "response")?;
    let mut encoded_response = Credential::new();
    encoded_response.insert(
        "clientDataJSON".into(),
        base64url_of(&response, "clientDataJSON")?,
    );
    if Reflect::has(&response, &"attestationObject".into()).unwrap_or(false) {
        encoded_response.insert(
            "attestationObject".into(),
            base64url_of(&response, "attestationObject")?,
        );
        encoded_response.insert(
            "transports".into(),
            json_of(&call(&response, "getTransports")?)?,
        );
    } else {
        encoded_response.insert(
            "authenticatorData".into(),
            base64url_of(&response, "authenticatorData")?,
        );
        encoded_response.insert("signature".into(), base64url_of(&response, "signature")?);
        if !property(&response, "userHandle")?.is_null() {
            encoded_response.insert("userHandle".into(), base64url_of(&response, "userHandle")?);
        }
    }
    let mut encoded = Credential::new();
    encoded.insert("id".into(), json_of(&property(credential, "id")?)?);
    encoded.insert("rawId".into(), base64url_of(credential, "rawId")?);
    encoded.insert("type".into(), json_of(&property(credential, "type")?)?);
    encoded.insert(
        "clientExtensionResults".into(),
        json_of(&call(credential, "getClientExtensionResults")?)?,
    );
    encoded.insert("response".into(), encoded_response.into());
    Ok(encoded)
}

/// The page's `localStorage`, or the tab's `sessionStorage`. A refusal to keep something (storage full, blocked) is logged and
/// costs only the remembering.
struct LocalStorage(web_sys::Storage);

impl aspen_client_core::net::Storage for LocalStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get_item(key).unwrap_or_else(|error| {
            log::error!("page storage {key}: {}", said(error));
            None
        })
    }

    fn set(&self, key: &str, value: &str) {
        if let Err(error) = self.0.set_item(key, value) {
            log::error!("page storage {key}: {}", said(error));
        }
    }

    fn remove(&self, key: &str) {
        if let Err(error) = self.0.remove_item(key) {
            log::error!("page storage {key}: {}", said(error));
        }
    }
}

impl aspen_client_core::net::TabStorage for LocalStorage {
    fn keys(&self) -> Vec<String> {
        let length = self.0.length().unwrap_or(0);
        (0..length)
            .filter_map(|at| self.0.key(at).ok().flatten())
            .collect()
    }
}

pub(crate) fn window() -> Result<web_sys::Window, String> {
    web_sys::window().ok_or_else(|| "this page has no window".into())
}

/// What a JavaScript failure says, for logs.
pub(crate) fn said(value: JsValue) -> String {
    value
        .dyn_ref::<js_sys::Error>()
        .map(|error| String::from(error.message()))
        .or_else(|| value.as_string())
        .unwrap_or_else(|| format!("{value:?}"))
}

impl Transport for Io {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>> {
        async move {
            fetch(request, RequestRedirect::Follow)
                .await
                .map_err(|cause| Unanswered { cause })
        }
        .boxed_local()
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

/// Sends `request` as the browser's `fetch`, doing as `redirect` says where the answer points
/// elsewhere.
pub(crate) async fn fetch(request: Request, redirect: RequestRedirect) -> Result<Response, String> {
    let init = RequestInit::new();
    init.set_redirect(redirect);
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

/// The file this page's own origin serves at `path`.
pub async fn own_file(path: &str) -> Result<Vec<u8>, String> {
    let answer: web_sys::Response = JsFuture::from(window()?.fetch_with_str(path))
        .await
        .map_err(said)?
        .dyn_into()
        .map_err(said)?;
    if !answer.ok() {
        return Err(format!("the server answered {}", answer.status()));
    }
    read_body(&answer).await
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
    let mut read = Vec::new();
    for file in choose_files(true).await? {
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

/// Asks the reader for files, or one, through the browser's own picker; none when it is closed
/// without a choice. Asked within a press, which the picker needs.
pub(crate) async fn choose_files(several: bool) -> Result<Vec<web_sys::File>, String> {
    let document = window()?
        .document()
        .ok_or_else(|| "this page has no document".to_owned())?;
    let input: web_sys::HtmlInputElement = document
        .create_element("input")
        .map_err(said)?
        .unchecked_into();
    input.set_type("file");
    input.set_multiple(several);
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
    Ok((0..files.length()).filter_map(|at| files.get(at)).collect())
}

async fn save_media(url: &str, name: &str) -> Result<(), crate::SaveFailure> {
    download(&read_blob(url).await?, name)
}

/// Reads the file at `url` from storage, which lets any origin read what it serves, without
/// credentials.
async fn read_blob(url: &str) -> Result<web_sys::Blob, crate::SaveFailure> {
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
    JsFuture::from(answer.blob().map_err(unwritten)?)
        .await
        .map_err(|_| SaveFailure::Unreadable)?
        .dyn_into()
        .map_err(unwritten)
}

/// Hands `blob` to the browser as a download named `name`.
pub(crate) fn download(blob: &web_sys::Blob, name: &str) -> Result<(), crate::SaveFailure> {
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
    // The download reads the object after `click` returns, so it is let go of a while later.
    wasm_bindgen_futures::spawn_local(async move {
        Io.sleep(RELEASE_DOWNLOAD_AFTER).await;
        let _ = web_sys::Url::revoke_object_url(&address);
    });
    Ok(())
}

impl Io {
    /// Whether pictures can be put on the clipboard here: on a secure page with the Clipboard
    /// API.
    pub fn can_copy_pictures(&self) -> bool {
        let Ok(window) = window() else {
            return false;
        };
        let has = |target: &JsValue, name: &str| {
            Reflect::get(target, &name.into())
                .is_ok_and(|held| !held.is_undefined() && !held.is_null())
        };
        window.is_secure_context()
            && has(&window, "ClipboardItem")
            && Reflect::get(&window.navigator(), &"clipboard".into())
                .is_ok_and(|clipboard| clipboard.is_object() && has(&clipboard, "write"))
    }

    /// Puts the picture at `url` on the clipboard as a PNG, the one picture type every clipboard
    /// takes. The write is made by the time this returns, with a promise of the picture, since
    /// Safari takes one only in the press that asked for it.
    pub fn copy_picture(
        &self,
        url: String,
    ) -> LocalBoxFuture<'static, Result<(), crate::SaveFailure>> {
        use crate::SaveFailure;
        let unwritten = |value: JsValue| SaveFailure::Unwritten(said(value));
        // What went wrong before there was a picture to write, which the clipboard's own
        // rejection does not say.
        let failed = Rc::new(RefCell::new(None));
        let png = wasm_bindgen_futures::future_to_promise({
            let failed = failed.clone();
            async move {
                let png = match read_blob(&url).await {
                    Ok(picture) => as_png(picture).await.map_err(unwritten),
                    Err(failure) => Err(failure),
                };
                png.map(JsValue::from).map_err(|failure| {
                    *failed.borrow_mut() = Some(failure);
                    JsValue::from_str("the picture could not be read")
                })
            }
        });
        let writing = (|| {
            let types = js_sys::Object::new();
            Reflect::set(&types, &"image/png".into(), &png)?;
            let item = web_sys::ClipboardItem::new_with_record_from_str_to_blob_promise(&types)?;
            let clipboard = window()?.navigator().clipboard();
            Ok::<_, JsValue>(clipboard.write(&js_sys::Array::of1(&item)))
        })();
        async move {
            let written = match writing {
                Ok(writing) => JsFuture::from(writing).await,
                Err(error) => Err(error),
            };
            written
                .map(drop)
                .map_err(|error| failed.take().unwrap_or_else(|| unwritten(error)))
        }
        .boxed_local()
    }
}

/// How long what a download reads is kept (`saveFile.ts`).
const RELEASE_DOWNLOAD_AFTER: Duration = Duration::from_secs(60);

/// `picture` as a PNG, decoded and encoded by the browser.
async fn as_png(picture: web_sys::Blob) -> Result<web_sys::Blob, JsValue> {
    if picture.type_() == "image/png" {
        return Ok(picture);
    }
    let window = window()?;
    let bitmap: web_sys::ImageBitmap =
        JsFuture::from(window.create_image_bitmap_with_blob(&picture)?)
            .await?
            .unchecked_into();
    let canvas: web_sys::HtmlCanvasElement = window
        .document()
        .ok_or("this page has no document")?
        .create_element("canvas")?
        .unchecked_into();
    canvas.set_width(bitmap.width());
    canvas.set_height(bitmap.height());
    let context: web_sys::CanvasRenderingContext2d = canvas
        .get_context("2d")?
        .ok_or("the browser gives no canvas to draw the picture on")?
        .unchecked_into();
    context.draw_image_with_image_bitmap(&bitmap, 0., 0.)?;
    bitmap.close();
    let (made, making) = oneshot::channel();
    let made = Closure::once_into_js(move |png: Option<web_sys::Blob>| {
        let _ = made.send(png);
    });
    canvas.to_blob(made.unchecked_ref())?;
    making
        .await
        .ok()
        .flatten()
        .ok_or_else(|| "the picture could not be drawn".into())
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
    let cache_control = answer.headers().get("cache-control").ok().flatten();
    let mut read = MediaRead {
        status: answer.status(),
        content_type,
        cache_control,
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
        OPEN.with_borrow_mut(|open| open.retain(|each| *each != self.socket));
        end(&self.socket);
    }
}

thread_local! {
    /// Each socket not yet dropped, for [`hang_up`].
    static OPEN: RefCell<Vec<WebSocket>> = const { RefCell::new(Vec::new()) };
}

/// Closes every socket still open, and has none of them call the app again. For the end of a page
/// whose app panicked: nothing is dropped then, so a socket would keep its reader online.
pub fn hang_up() {
    for socket in OPEN.take() {
        end(&socket);
    }
}

fn end(socket: &WebSocket) {
    socket.set_onopen(None);
    socket.set_onmessage(None);
    socket.set_onclose(None);
    let _ = socket.close();
}

pub(crate) async fn open(url: String) -> Result<Connected, String> {
    let socket = WebSocket::new(&url).map_err(said)?;
    OPEN.with_borrow_mut(|open| open.push(socket.clone()));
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
                // Every socket's frames are text, the event stream's and a voice server's alike.
                None => log::warn!("a socket was sent a frame that is not text"),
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
