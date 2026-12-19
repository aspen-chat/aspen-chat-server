//! The engine's HTTP and WebSockets as the browser's `fetch` and `WebSocket`, and the files a
//! transfer reads and writes as the browser's own objects, held by references of the app's making:
//! a `File` the user picked, read a slice at a time, and a place the user chose for one to arrive.
//!
//! The page's one thread holds all of it while the engine's traits ask for `Send`, which
//! `SendWrapper` answers.

use crate::SaveFailure;
use crate::web::{self, Io, said, window};
use aspen_client_core::net;
use aspen_client_core::net::stream::{Connected, Incoming, Outgoing};
use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::AbortHandle;
use js_sys::{Reflect, Uint8Array};
use send_wrapper::SendWrapper;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use voice_client::files::{FileError, FileSink, FileSource, Files};
use voice_client::transport::{
    Http, HttpRequest, HttpResponse, Received, Socket, SocketFactory, TransportError,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{FileSystemFileHandle, FileSystemWritableFileStream, RequestRedirect};

/// The engine's HTTP and WebSockets.
pub struct CallNetwork;

impl CallNetwork {
    /// Always succeeds; the signature is the native one's, whose HTTP client may not be made.
    pub fn new(_: &Io) -> Result<Arc<CallNetwork>, String> {
        Ok(Arc::new(CallNetwork))
    }
}

#[async_trait]
impl Http for CallNetwork {
    async fn request(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let HttpRequest {
            method,
            url,
            headers,
            body,
        } = request;
        let method = match method.as_str() {
            "GET" => net::Method::Get,
            "POST" => net::Method::Post,
            _ => return Err(TransportError(format!("the engine sends no {method}"))),
        };
        let request = net::Request {
            method,
            url,
            headers,
            body: body.map(String::into_bytes),
        };
        // The engine sends every request where it means to, so one pointed elsewhere fails.
        let answer = SendWrapper::new(web::fetch(request, RequestRedirect::Error))
            .await
            .map_err(TransportError)?;
        Ok(HttpResponse {
            status: answer.status,
            headers: answer.headers,
            body: String::from_utf8_lossy(&answer.body).into_owned(),
        })
    }
}

#[async_trait]
impl SocketFactory for CallNetwork {
    async fn connect(
        &self,
        url: String,
        bearer: Option<String>,
    ) -> Result<Arc<dyn Socket>, TransportError> {
        if bearer.is_some() {
            return Err(TransportError(
                "a browser's WebSocket sends no Authorization".into(),
            ));
        }
        let Connected { outgoing, incoming } = SendWrapper::new(web::open(url))
            .await
            .map_err(TransportError)?;
        let (incoming, closing) = futures::stream::abortable(incoming);
        Ok(Arc::new(CallSocket(SendWrapper::new(Held {
            outgoing,
            incoming: futures::lock::Mutex::new(incoming.boxed_local()),
            closing,
            closed: Cell::new(false),
        }))))
    }
}

struct CallSocket(SendWrapper<Held>);

struct Held {
    outgoing: Rc<dyn Outgoing>,
    incoming: futures::lock::Mutex<futures::stream::LocalBoxStream<'static, Incoming>>,
    /// Ends a `receive` waiting when `close` is called, so it answers `Closed` without waiting for
    /// the server's own close.
    closing: AbortHandle,
    closed: Cell<bool>,
}

impl Held {
    async fn receive(&self) -> Received {
        match self.incoming.lock().await.next().await {
            Some(Incoming::Text(text)) if !self.closed.get() => Received::Text(text),
            Some(Incoming::Text(_) | Incoming::Closed { .. }) | None => {
                self.closed.set(true);
                Received::Closed
            }
        }
    }
}

#[async_trait]
impl Socket for CallSocket {
    async fn send_text(&self, text: String) -> Result<(), TransportError> {
        if self.0.closed.get() || !self.0.outgoing.send(text) {
            return Err(TransportError("the socket is closed".into()));
        }
        Ok(())
    }

    async fn receive(&self) -> Received {
        SendWrapper::new(self.0.receive()).await
    }

    fn close(&self) {
        if !self.0.closed.replace(true) {
            self.0.outgoing.close();
            self.0.closing.abort();
        }
    }
}

/// A file the user picked to offer, by the reference the engine opens it with.
#[derive(Clone, Debug)]
pub struct OfferedFile {
    pub reference: String,
    pub name: String,
    pub size: u64,
}

/// Where a file being received goes.
enum Place {
    /// The place the user chose in the browser's own dialog, written as the file arrives.
    Chosen(FileSystemFileHandle),
    /// None, in a browser with no such dialog.
    Held(SendWrapper<Rc<RefCell<Arrival>>>),
}

/// Where the user would have a file received.
pub struct CallPlace {
    /// What the engine writes it by.
    pub reference: String,
    /// The file itself, in a browser with no dialog to choose a place in (Firefox, Safari).
    pub held: Option<HeldFile>,
}

/// A file received that the browser holds until the user saves it, for as long as this is held.
pub struct HeldFile {
    name: String,
    arrival: Rc<RefCell<Arrival>>,
}

/// How much of a held file has arrived.
enum Arrival {
    /// Its bytes in order so far, in the browser's memory rather than the app's.
    Arriving(js_sys::Array),
    Arrived(web_sys::Blob),
    GivenUp,
}

impl HeldFile {
    /// Downloads the file, under the name it was to be saved as; asked for within a press, since
    /// browsers refuse a page downloads nobody asked it for.
    pub fn save(&self) -> Result<(), SaveFailure> {
        match &*self.arrival.borrow() {
            Arrival::Arrived(blob) => web::download(blob, &self.name),
            Arrival::Arriving(_) | Arrival::GivenUp => {
                Err(SaveFailure::Unwritten("the file has not arrived".into()))
            }
        }
    }
}

/// What each reference means: a picked file's until the engine releases it, and a place's until it
/// is opened.
#[derive(Default)]
struct Referred {
    files: HashMap<String, web_sys::File>,
    places: HashMap<String, Place>,
    made: u64,
}

thread_local! {
    static REFERRED: RefCell<Referred> = RefCell::default();
}

impl Referred {
    fn reference(&mut self) -> String {
        self.made += 1;
        self.made.to_string()
    }
}

impl Io {
    /// Asks the user for a file to offer in a call, through the browser's own picker; `None` when
    /// they close it without a choice. None of it is read yet: a transfer reads it as it sends it.
    pub async fn pick_call_file(&self) -> Result<Option<OfferedFile>, String> {
        let Some(file) = web::choose_files(false).await?.into_iter().next() else {
            return Ok(None);
        };
        Ok(Some(REFERRED.with_borrow_mut(|referred| {
            let reference = referred.reference();
            let offered = OfferedFile {
                reference: reference.clone(),
                name: file.name(),
                size: file.size() as u64,
            };
            referred.files.insert(reference, file);
            offered
        })))
    }

    /// Whether the browser has a dialog to choose a received file's place in, as Chromium does.
    pub fn can_choose_call_place(&self) -> bool {
        save_picker().is_some()
    }

    /// Asks the user where a file received as `name` goes; `None` when they close the dialog. In
    /// a browser without one nothing is asked, and the file is held. Asked within a press, which
    /// the dialog needs.
    pub async fn choose_call_place(&self, name: String) -> Result<Option<CallPlace>, String> {
        let (place, held) = match save_picker() {
            None => {
                let arrival = Rc::new(RefCell::new(Arrival::Arriving(js_sys::Array::new())));
                let held = HeldFile {
                    name,
                    arrival: Rc::clone(&arrival),
                };
                (Place::Held(SendWrapper::new(arrival)), Some(held))
            }
            Some(picker) => {
                let options = js_sys::Object::new();
                Reflect::set(&options, &"suggestedName".into(), &name.into()).map_err(said)?;
                let asked = picker.call1(&window()?.into(), &options).map_err(said)?;
                match JsFuture::from(js_sys::Promise::from(asked)).await {
                    Ok(handle) => (Place::Chosen(handle.unchecked_into()), None),
                    Err(error) if closed_by_the_user(&error) => return Ok(None),
                    Err(error) => return Err(said(error)),
                }
            }
        };
        Ok(Some(REFERRED.with_borrow_mut(|referred| {
            let reference = referred.reference();
            referred.places.insert(reference.clone(), place);
            CallPlace { reference, held }
        })))
    }
}

fn save_picker() -> Option<js_sys::Function> {
    Reflect::get(&window().ok()?.into(), &"showSaveFilePicker".into())
        .ok()?
        .dyn_into()
        .ok()
}

fn closed_by_the_user(error: &JsValue) -> bool {
    error
        .dyn_ref::<web_sys::DomException>()
        .is_some_and(|error| error.name() == "AbortError")
}

/// Files by the references [`Io::pick_call_file`] and [`Io::choose_call_place`] gave.
pub struct CallFiles;

impl CallFiles {
    pub fn new(_: &Io) -> Arc<CallFiles> {
        Arc::new(CallFiles)
    }
}

fn file_error(error: JsValue) -> FileError {
    FileError(said(error))
}

/// `promise` settled, as a future a trait's `Send` method can wait on.
async fn settled(promise: Result<js_sys::Promise, JsValue>) -> Result<JsValue, FileError> {
    SendWrapper::new(JsFuture::from(promise.map_err(file_error)?))
        .await
        .map_err(file_error)
}

#[async_trait]
impl Files for CallFiles {
    async fn open(&self, reference: String) -> Result<Arc<dyn FileSource>, FileError> {
        let file = REFERRED
            .with_borrow(|referred| referred.files.get(&reference).cloned())
            .ok_or_else(|| FileError("the file is no longer held".into()))?;
        Ok(Arc::new(PickedSource(SendWrapper::new(Reading {
            file,
            read: Cell::new(0.),
            closed: Cell::new(false),
        }))))
    }

    fn release(&self, reference: String) {
        REFERRED.with_borrow_mut(|referred| referred.files.remove(&reference));
    }

    async fn create_sink(&self, destination: String) -> Result<Arc<dyn FileSink>, FileError> {
        let place = REFERRED
            .with_borrow_mut(|referred| referred.places.remove(&destination))
            .ok_or_else(|| FileError("the place is no longer held".into()))?;
        Ok(match place {
            Place::Chosen(handle) => {
                let stream = settled(Ok(handle.create_writable())).await?;
                Arc::new(ChosenSink(SendWrapper::new(RefCell::new(Some(
                    stream.unchecked_into(),
                )))))
            }
            Place::Held(arrival) => Arc::new(HeldSink(arrival)),
        })
    }
}

struct PickedSource(SendWrapper<Reading>);

struct Reading {
    file: web_sys::File,
    /// How many of its bytes have been read, as JavaScript counts them.
    read: Cell<f64>,
    closed: Cell<bool>,
}

#[async_trait]
impl FileSource for PickedSource {
    fn size(&self) -> u64 {
        self.0.file.size() as u64
    }

    async fn read(&self, max_bytes: u64) -> Result<Vec<u8>, FileError> {
        if self.0.closed.get() {
            return Err(FileError("the file is closed".into()));
        }
        let start = self.0.read.get();
        let end = (start + max_bytes as f64).min(self.0.file.size());
        let slice = self
            .0
            .file
            .slice_with_f64_and_f64(start, end)
            .map_err(file_error)?;
        let bytes = Uint8Array::new(&settled(Ok(slice.array_buffer())).await?).to_vec();
        self.0.read.set(end);
        Ok(bytes)
    }

    fn close(&self) {
        self.0.closed.set(true);
    }
}

/// A file being received into the place the user chose; `None` once finished or discarded.
struct ChosenSink(SendWrapper<RefCell<Option<FileSystemWritableFileStream>>>);

#[async_trait]
impl FileSink for ChosenSink {
    async fn write(&self, data: Vec<u8>) -> Result<(), FileError> {
        let stream = self.0.borrow().clone();
        let stream = stream.ok_or_else(|| FileError("the file is closed".into()))?;
        // The stream reads what it is given after `write` returns, so it is given a copy of its
        // own rather than a view of the app's memory.
        settled(stream.write_with_js_u8_array(&Uint8Array::from(data.as_slice()))).await?;
        Ok(())
    }

    async fn finish(&self) -> Result<(), FileError> {
        let stream = self.0.borrow_mut().take();
        let stream = stream.ok_or_else(|| FileError("the file is closed".into()))?;
        settled(Ok(stream.close())).await?;
        Ok(())
    }

    /// Leaves the place as it was: the browser writes it only as the stream closes.
    async fn discard(&self) {
        let stream = self.0.borrow_mut().take();
        if let Some(stream) = stream
            && let Err(error) = settled(Ok(stream.abort())).await
        {
            log::warn!("could not give up a partly received file: {error}");
        }
    }
}

/// A file being received where the browser has no dialog for its place, into what [`HeldFile`]
/// saves.
struct HeldSink(SendWrapper<Rc<RefCell<Arrival>>>);

#[async_trait]
impl FileSink for HeldSink {
    async fn write(&self, data: Vec<u8>) -> Result<(), FileError> {
        match &*self.0.borrow() {
            Arrival::Arriving(parts) => {
                parts.push(&Uint8Array::from(data.as_slice()));
                Ok(())
            }
            Arrival::Arrived(_) | Arrival::GivenUp => Err(FileError("the file is closed".into())),
        }
    }

    async fn finish(&self) -> Result<(), FileError> {
        let Arrival::Arriving(parts) = self.0.replace(Arrival::GivenUp) else {
            return Err(FileError("the file is closed".into()));
        };
        let options = web_sys::BlobPropertyBag::new();
        // No type of its own, so the browser saves it under its name and opens nothing.
        options.set_type("application/octet-stream");
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
            .map_err(file_error)?;
        self.0.replace(Arrival::Arrived(blob));
        Ok(())
    }

    async fn discard(&self) {
        self.0.replace(Arrival::GivenUp);
    }
}
