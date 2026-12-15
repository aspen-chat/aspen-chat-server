//! What the call engine (`voice_client`) is given of the platform besides WebRTC: its HTTP and
//! WebSockets (`voice_client::transport`) on the same runtime, TLS, and timeouts as the app's
//! own, the session it acts as, asked of the account's `Client` on the UI thread, and the files
//! a transfer reads and writes. The engine calls these from a thread of its own, so each is
//! `Send` and hands its work to the runtime or the UI thread rather than doing it in place.

use crate::native::{AbortOnDrop, Io, OpenSocket, exchange, http_client};
use aspen_client_core::net::Client;
use aspen_client_core::net::stream::Incoming;
use async_trait::async_trait;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use futures::{FutureExt, StreamExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use voice_client::api::Credentials;
use voice_client::files::{FileError, FileSink, FileSource, Files};
use voice_client::transport::{
    Http, HttpRequest, HttpResponse, Received, Socket, SocketFactory, TransportError,
};

/// The engine's HTTP and WebSockets.
pub struct CallNetwork {
    io: Io,
    /// Follows no redirect, as `Http` requires: the engine sends every request where it means
    /// to, and a voice server's health is its own answer, not one it points elsewhere for.
    http: reqwest::Client,
}

impl CallNetwork {
    pub fn new(io: &Io) -> Result<Arc<CallNetwork>, String> {
        Ok(Arc::new(CallNetwork {
            io: io.clone(),
            http: http_client(
                reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()),
            )?,
        }))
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
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| TransportError(format!("{method} is not an HTTP method")))?;
        let answer = self
            .io
            .run(exchange(
                self.http.clone(),
                method,
                url,
                headers,
                body.map(String::into_bytes),
            ))
            .await
            .ok_or_else(|| TransportError("the request's task ended".into()))?
            .map_err(|unanswered| TransportError(unanswered.cause))?;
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
        let mut request = url
            .into_client_request()
            .map_err(|error| TransportError(error.to_string()))?;
        if let Some(bearer) = bearer {
            let value = HeaderValue::from_str(&format!("Bearer {bearer}"))
                .map_err(|_| TransportError("the session token is not a header's value".into()))?;
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let OpenSocket {
            frames,
            incoming,
            arrived,
            task,
        } = self.io.open_socket(request).await.map_err(TransportError)?;
        Ok(Arc::new(CallSocket {
            frames,
            incoming: futures::lock::Mutex::new(incoming),
            arrived,
            closed: AtomicBool::new(false),
            _task: task,
        }))
    }
}

struct CallSocket {
    frames: mpsc::UnboundedSender<Message>,
    incoming: futures::lock::Mutex<mpsc::UnboundedReceiver<Incoming>>,
    /// Wakes a `receive` waiting when `close` is called, so it answers `Closed` without waiting
    /// for the server's own close.
    arrived: mpsc::UnboundedSender<Incoming>,
    closed: AtomicBool,
    _task: AbortOnDrop<()>,
}

#[async_trait]
impl Socket for CallSocket {
    async fn send_text(&self, text: String) -> Result<(), TransportError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(TransportError("the socket is closed".into()));
        }
        self.frames
            .unbounded_send(Message::text(text))
            .map_err(|_| TransportError("the socket is closed".into()))
    }

    async fn receive(&self) -> Received {
        let mut incoming = self.incoming.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Received::Closed;
        }
        match incoming.next().await {
            Some(Incoming::Text(text)) if !self.closed.load(Ordering::Acquire) => {
                Received::Text(text)
            }
            Some(Incoming::Text(_) | Incoming::Closed { .. }) | None => {
                self.closed.store(true, Ordering::Release);
                Received::Closed
            }
        }
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.frames.unbounded_send(Message::Close(None));
            let _ = self.arrived.unbounded_send(Incoming::Closed {
                code: 1000,
                reason: String::new(),
            });
        }
    }
}

/// The session a call acts as, asked of the account's `Client`, which lives on the UI thread.
pub struct CallCredentials {
    asks: mpsc::UnboundedSender<Ask>,
}

struct Ask {
    /// The token the API server refused, when it did.
    rejected: Option<String>,
    answer: oneshot::Sender<Option<String>>,
}

impl CallCredentials {
    /// The credentials, and the work that answers them, which the caller runs on the thread
    /// `client` lives on; it ends once the credentials are dropped.
    pub fn new(client: Client) -> (Arc<CallCredentials>, LocalBoxFuture<'static, ()>) {
        let (asks, mut asked) = mpsc::unbounded::<Ask>();
        let answering = async move {
            while let Some(Ask { rejected, answer }) = asked.next().await {
                let held = client.session().map(|session| session.session_token);
                // A token other than the one refused has been refreshed since it was sent.
                let force_refresh = rejected.is_some() && held == rejected;
                let token = client.fresh_session_token(force_refresh).await;
                let _ = answer.send(token);
            }
        }
        .boxed_local();
        (Arc::new(CallCredentials { asks }), answering)
    }

    async fn ask(&self, rejected: Option<String>) -> Option<String> {
        let (answer, answered) = oneshot::channel();
        self.asks.unbounded_send(Ask { rejected, answer }).ok()?;
        answered.await.ok().flatten()
    }
}

#[async_trait]
impl Credentials for CallCredentials {
    async fn session_token(&self) -> Option<String> {
        self.ask(None).await
    }

    async fn renewed_session_token(&self, rejected: String) -> Option<String> {
        self.ask(Some(rejected)).await
    }
}

/// Files by their paths: a picked file's reference is the path the system's file picker gave,
/// and a destination's the path the save dialog gave.
pub struct PathFiles {
    io: Io,
}

impl PathFiles {
    pub fn new(io: &Io) -> Arc<PathFiles> {
        Arc::new(PathFiles { io: io.clone() })
    }
}

fn file_error(error: std::io::Error) -> FileError {
    FileError(error.to_string())
}

#[async_trait]
impl Files for PathFiles {
    async fn open(&self, reference: String) -> Result<Arc<dyn FileSource>, FileError> {
        let (file, size) = self
            .io
            .blocking(move || {
                let file = std::fs::File::open(&reference)?;
                let size = file.metadata()?.len();
                Ok((file, size))
            })
            .await
            .ok_or_else(|| FileError("opening the file stopped".into()))?
            .map_err(file_error)?;
        Ok(Arc::new(PathSource {
            io: self.io.clone(),
            file: Arc::new(Mutex::new(Some(file))),
            size,
        }))
    }

    fn release(&self, _reference: String) {}

    async fn create_sink(&self, destination: String) -> Result<Arc<dyn FileSink>, FileError> {
        let path = std::path::PathBuf::from(destination);
        let opened = path.clone();
        let file = self
            .io
            .blocking(move || std::fs::File::create(&opened))
            .await
            .ok_or_else(|| FileError("creating the file stopped".into()))?
            .map_err(file_error)?;
        Ok(Arc::new(PathSink {
            io: self.io.clone(),
            path,
            file: Arc::new(Mutex::new(Some(file))),
        }))
    }
}

struct PathSource {
    io: Io,
    /// `None` once closed.
    file: Arc<Mutex<Option<std::fs::File>>>,
    size: u64,
}

#[async_trait]
impl FileSource for PathSource {
    fn size(&self) -> u64 {
        self.size
    }

    async fn read(&self, max_bytes: u64) -> Result<Vec<u8>, FileError> {
        use std::io::Read;
        let file = Arc::clone(&self.file);
        self.io
            .blocking(move || {
                let mut file = file.lock().expect("file lock");
                let Some(file) = file.as_mut() else {
                    return Err(FileError("the file is closed".into()));
                };
                let mut chunk = Vec::new();
                file.take(max_bytes)
                    .read_to_end(&mut chunk)
                    .map_err(file_error)?;
                Ok(chunk)
            })
            .await
            .ok_or_else(|| FileError("reading the file stopped".into()))?
    }

    fn close(&self) {
        self.file.lock().expect("file lock").take();
    }
}

struct PathSink {
    io: Io,
    path: std::path::PathBuf,
    /// `None` once finished or discarded.
    file: Arc<Mutex<Option<std::fs::File>>>,
}

#[async_trait]
impl FileSink for PathSink {
    async fn write(&self, data: Vec<u8>) -> Result<(), FileError> {
        use std::io::Write;
        let file = Arc::clone(&self.file);
        self.io
            .blocking(move || {
                let mut file = file.lock().expect("file lock");
                let Some(file) = file.as_mut() else {
                    return Err(FileError("the file is closed".into()));
                };
                file.write_all(&data).map_err(file_error)
            })
            .await
            .ok_or_else(|| FileError("writing the file stopped".into()))?
    }

    async fn finish(&self) -> Result<(), FileError> {
        let file = Arc::clone(&self.file);
        self.io
            .blocking(move || match file.lock().expect("file lock").take() {
                Some(file) => file.sync_all().map_err(file_error),
                None => Err(FileError("the file is closed".into())),
            })
            .await
            .ok_or_else(|| FileError("finishing the file stopped".into()))?
    }

    async fn discard(&self) {
        let file = Arc::clone(&self.file);
        let path = self.path.clone();
        self.io
            .blocking(move || {
                if file.lock().expect("file lock").take().is_some()
                    && let Err(error) = std::fs::remove_file(&path)
                {
                    log::warn!("could not remove a partly received file: {error}");
                }
            })
            .await;
    }
}
