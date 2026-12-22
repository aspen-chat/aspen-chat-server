use crate::MAX_ANSWER_BYTES;
use aspen_client_core::net::stream::{Connected, Connector, Incoming, Outgoing};
use aspen_client_core::net::{
    Enough, FileBody, FilePut, MediaRead, MediaReader, Request, Response, Runtime, Transport,
    Unanswered,
};
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use futures::{FutureExt, SinkExt, StreamExt};
use rustls_platform_verifier::BuilderVerifierExt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The largest frame the event stream takes. Its frames are events, a few kilobytes each.
const MAX_FRAME_BYTES: usize = 4 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long an answer may stall between reads before the request fails as unanswered.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How much of a file is read and handed to the connection at a time as it is uploaded, and so
/// how finely its progress is told.
const UPLOAD_CHUNK_BYTES: usize = 256 << 10;

/// HTTP, WebSockets, timers, and the clock, on a tokio runtime of two threads. Cloning gives
/// another handle to the same runtime.
#[derive(Clone)]
pub struct Io {
    pub(crate) runtime: Arc<tokio::runtime::Runtime>,
    pub(crate) http: reqwest::Client,
    tls: Arc<rustls::ClientConfig>,
    /// Told of each request as it is sent (`Io::watched`).
    watcher: Option<Arc<RequestWatcher>>,
    /// Asked of each file read from storage whether it waits (`Io::holding_media`).
    media_gate: Option<Arc<MediaGate>>,
    /// Asked of each request whether it waits (`Io::holding_requests`).
    request_gate: Option<Arc<RequestGate>>,
}

/// What a driver is told of each request the app sends ([`Io::watched`]).
type RequestWatcher = dyn Fn(&Request) + Send + Sync;

/// What a driver answers of each file the app reads from storage ([`Io::holding_media`]).
type MediaGate = dyn Fn(&str) -> Option<oneshot::Receiver<()>> + Send + Sync;

/// What a driver answers of each request the app sends ([`Io::holding_requests`]).
type RequestGate = dyn Fn(&Request) -> Option<oneshot::Receiver<()>> + Send + Sync;

impl Io {
    /// A moment as this device's clock shows it, in the time zone it is set to then.
    pub fn local_time(&self, at_ms: i64) -> aspen_client_core::i18n::LocalTime {
        use chrono::{Offset, TimeZone};
        let offset_seconds = chrono::Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map_or(0, |local| local.offset().fix().local_minus_utc());
        aspen_client_core::i18n::LocalTime {
            at_ms,
            offset_seconds,
        }
    }

    /// What earns this device its credential: a thread of its own, off the UI's.
    pub fn solver(&self) -> std::rc::Rc<dyn aspen_client_core::net::PuzzleSolver> {
        std::rc::Rc::new(aspen_client_core::net::ThreadSolver)
    }

    pub fn new() -> Result<Io, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("aspen-io")
            .enable_all()
            .build()
            .map_err(|error| format!("could not start the I/O runtime: {error}"))?;
        #[cfg(target_os = "android")]
        android_verifier()?;
        let http = http_client(reqwest::Client::builder())?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .and_then(|builder| builder.with_platform_verifier())
            .map_err(|error| format!("could not set up TLS: {error}"))?
            .with_no_client_auth();
        Ok(Io {
            runtime: Arc::new(runtime),
            http,
            tls: Arc::new(tls),
            watcher: None,
            media_gate: None,
            request_gate: None,
        })
    }

    /// This handle, telling `watcher` of each request sent through it before it goes, for a
    /// driver to check what the app asks of a deployment. Other handles to the runtime are not
    /// watched.
    pub fn watched(self, watcher: impl Fn(&Request) + Send + Sync + 'static) -> Io {
        Io {
            watcher: Some(Arc::new(watcher)),
            ..self
        }
    }

    /// This handle, asking `gate` of each file read from storage through it (`MediaReader`)
    /// whether the read waits, for a driver to see what stands in for a file meanwhile: a read
    /// `gate` answers with a receiver begins once the receiver is answered or dropped.
    pub fn holding_media(
        self,
        gate: impl Fn(&str) -> Option<oneshot::Receiver<()>> + Send + Sync + 'static,
    ) -> Io {
        Io {
            media_gate: Some(Arc::new(gate)),
            ..self
        }
    }

    /// This handle, asking `gate` of each request sent through it (`Transport::send`) whether it
    /// waits, for a driver to see what stands in for an answer meanwhile: a request `gate`
    /// answers with a receiver is sent once the receiver is answered or dropped.
    pub fn holding_requests(
        self,
        gate: impl Fn(&Request) -> Option<oneshot::Receiver<()>> + Send + Sync + 'static,
    ) -> Io {
        Io {
            request_gate: Some(Arc::new(gate)),
            ..self
        }
    }

    /// Runs `work` on the runtime; the future answers once it has, and dropping it stops the work.
    pub(crate) fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> impl Future<Output = Option<T>> + 'static {
        let task = AbortOnDrop(self.runtime.spawn(work));
        async move {
            let mut task = task;
            (&mut task.0).await.ok()
        }
    }
}

/// Hands the platform verifier the app's context, through which it asks Android's own trust
/// store (and its user-added and pinned authorities) about each certificate. Its Kotlin half is
/// the `rustls-platform-verifier-android` package the APK carries. Without this every TLS
/// handshake fails, so it runs before either client is made.
#[cfg(target_os = "android")]
fn android_verifier() -> Result<(), String> {
    let context = ndk_context::android_context();
    // SAFETY: `ndk-context` holds the process's JavaVM and the activity's context, which the
    // activity's glue set before calling `android_main` and keeps for the process's life.
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) };
    vm.attach_current_thread(|env| {
        // SAFETY: as above; the context is a global reference the glue owns, which the verifier
        // takes a global reference of its own to.
        let context = unsafe { jni::objects::JObject::from_raw(env, context.context().cast()) };
        rustls_platform_verifier::android::init_with_env(env, context)
    })
    .map_err(|error: jni::errors::Error| format!("could not set up TLS: {error}"))
}

impl Io {
    /// The app's data directory, its storage, and its saved sign-ins under the system's keyring.
    #[cfg(not(target_os = "android"))]
    pub fn profile(&self) -> Result<crate::Profile, String> {
        self.profile_in(&crate::native_profile::data_dir()?)
    }

    /// The storage and saved sign-ins kept in `dir`, the saved sign-ins under the system's keyring.
    /// On Android `dir` is the one the activity names (`internal_data_path`), which no path from
    /// the environment gives.
    pub fn profile_in(&self, dir: &std::path::Path) -> Result<crate::Profile, String> {
        use crate::native_profile::{FileStorage, FileVault, SystemKeyring};
        Ok(crate::Profile {
            storage: std::rc::Rc::new(FileStorage::open(dir)),
            vault: Some(std::rc::Rc::new(FileVault::new(
                self.clone(),
                dir,
                SystemKeyring::new(),
            ))),
            page_origin: None,
        })
    }

    /// Runs `work` on the runtime's threads for blocking work (the keyring, files); the future
    /// answers once it has, or `None` if it panicked.
    pub(crate) fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = Option<T>> + 'static {
        let task = self.runtime.spawn_blocking(work);
        async move { task.await.ok() }
    }
}

pub(crate) struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Transport for Io {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>> {
        if let Some(watcher) = &self.watcher {
            watcher(&request);
        }
        let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
            .expect("an HTTP method's name is a method");
        let held = self.request_gate.as_ref().and_then(|gate| gate(&request));
        let sending = exchange(
            self.http.clone(),
            method,
            request.url,
            request.headers,
            request.body,
        );
        let sending = self.run(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            sending.await
        });
        async move {
            sending.await.unwrap_or_else(|| {
                Err(Unanswered {
                    cause: "the request's task ended".into(),
                })
            })
        }
        .boxed_local()
    }

    fn put_file(&self, put: FilePut) -> LocalBoxFuture<'static, Result<u16, Unanswered>> {
        let FilePut {
            url,
            content_type,
            body,
            byte_size,
            mut progress,
        } = put;
        let http = self.http.clone();
        let (counted, mut sent) = mpsc::unbounded::<u64>();
        let sending = self.run(async move {
            let mut total = 0u64;
            let pieces = file_chunks(body).inspect(move |piece| {
                if let Ok(piece) = piece {
                    total += piece.len() as u64;
                    let _ = counted.unbounded_send(total);
                }
            });
            let response = http
                .put(&url)
                .header(reqwest::header::CONTENT_TYPE, content_type)
                // Storage takes a signed upload whole, its length declared, not in chunks.
                .header(reqwest::header::CONTENT_LENGTH, byte_size)
                .body(reqwest::Body::wrap_stream(pieces))
                .send()
                .await
                .map_err(|error| Unanswered {
                    cause: error.to_string(),
                })?;
            Ok(response.status().as_u16())
        });
        async move {
            let mut sending = Box::pin(sending);
            let done = loop {
                match futures::future::select(sent.next(), sending).await {
                    futures::future::Either::Left((Some(total), rest)) => {
                        progress(total);
                        sending = rest;
                    }
                    // Every piece has been read; what is left is storage's answer.
                    futures::future::Either::Left((None, rest)) => break rest.await,
                    futures::future::Either::Right((done, _)) => break done,
                }
            };
            done.unwrap_or_else(|| {
                Err(Unanswered {
                    cause: "the upload's task ended".into(),
                })
            })
        }
        .boxed_local()
    }
}

/// `builder` with the timeouts every request of the app's has, built.
pub(crate) fn http_client(builder: reqwest::ClientBuilder) -> Result<reqwest::Client, String> {
    builder
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
        .map_err(|error| format!("could not make the HTTP client: {error}"))
}

/// Sends one request on `http` and reads its answer whole, failing past [`MAX_ANSWER_BYTES`].
pub(crate) async fn exchange(
    http: reqwest::Client,
    method: reqwest::Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
) -> Result<Response, Unanswered> {
    let mut builder = http.request(method, &url);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    if let Some(body) = body {
        builder = builder.body(body);
    }
    let unanswered = |error: reqwest::Error| Unanswered {
        cause: error.to_string(),
    };
    let mut response = builder.send().await.map_err(unanswered)?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unanswered)? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(Unanswered {
                cause: format!("the answer is longer than {MAX_ANSWER_BYTES} bytes"),
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// A file's bytes as pieces to send, read from disk as they are asked for.
fn file_chunks(
    body: FileBody,
) -> futures::stream::BoxStream<'static, Result<Vec<u8>, std::io::Error>> {
    match body {
        FileBody::Bytes(bytes) => {
            let pieces: Vec<Result<Vec<u8>, std::io::Error>> = bytes
                .chunks(UPLOAD_CHUNK_BYTES)
                .map(|piece| Ok(piece.to_vec()))
                .collect();
            futures::stream::iter(pieces).boxed()
        }
        FileBody::Path(path) => futures::stream::unfold(
            (None::<tokio::fs::File>, Some(path)),
            |(file, path)| async move {
                use tokio::io::AsyncReadExt;
                let mut file = match (file, path) {
                    (Some(file), _) => file,
                    (None, Some(path)) => match tokio::fs::File::open(&path).await {
                        Ok(file) => file,
                        Err(error) => return Some((Err(error), (None, None))),
                    },
                    (None, None) => return None,
                };
                let mut piece = vec![0; UPLOAD_CHUNK_BYTES];
                match file.read(&mut piece).await {
                    Ok(0) => None,
                    Ok(read) => {
                        piece.truncate(read);
                        Some((Ok(piece), (Some(file), None)))
                    }
                    Err(error) => Some((Err(error), (None, None))),
                }
            },
        )
        .boxed(),
    }
}

impl Io {
    /// Writes `bytes`, a file this app made, to `path`.
    pub fn save_bytes(
        &self,
        path: std::path::PathBuf,
        bytes: Vec<u8>,
    ) -> LocalBoxFuture<'static, Result<(), crate::SaveFailure>> {
        let unwritten = |error: std::io::Error| crate::SaveFailure::Unwritten(error.to_string());
        let saving =
            self.run(async move { tokio::fs::write(&path, bytes).await.map_err(unwritten) });
        async move {
            saving.await.unwrap_or_else(|| {
                Err(unwritten(std::io::Error::from(
                    std::io::ErrorKind::Interrupted,
                )))
            })
        }
        .boxed_local()
    }
}

impl Io {
    /// Reads the file at `url`, from outside any deployment (Cisco's OpenH264), whole and up to
    /// `most` bytes, telling `progress` on the UI thread of the bytes read so far and the length
    /// the answer declares, as they arrive.
    pub fn download(
        &self,
        url: String,
        most: usize,
        mut progress: impl FnMut(u64, Option<u64>) + 'static,
    ) -> LocalBoxFuture<'static, Result<Vec<u8>, crate::DownloadFailure>> {
        use crate::DownloadFailure;
        let http = self.http.clone();
        let (counted, mut read) = mpsc::unbounded::<(u64, Option<u64>)>();
        let reading = self.run(async move {
            let unanswered = |error: reqwest::Error| DownloadFailure::Unanswered(error.to_string());
            let mut response = http.get(&url).send().await.map_err(unanswered)?;
            if !response.status().is_success() {
                return Err(DownloadFailure::Refused(response.status().as_u16()));
            }
            let length = response.content_length();
            if length.is_some_and(|length| length > most as u64) {
                return Err(DownloadFailure::TooLong);
            }
            let mut body = Vec::with_capacity(length.map_or(0, |length| length as usize));
            while let Some(chunk) = response.chunk().await.map_err(unanswered)? {
                if body.len() + chunk.len() > most {
                    return Err(DownloadFailure::TooLong);
                }
                body.extend_from_slice(&chunk);
                let _ = counted.unbounded_send((body.len() as u64, length));
            }
            Ok(body)
        });
        async move {
            let mut reading = Box::pin(reading);
            let done = loop {
                match futures::future::select(read.next(), reading).await {
                    futures::future::Either::Left((Some((got, length)), rest)) => {
                        progress(got, length);
                        reading = rest;
                    }
                    futures::future::Either::Left((None, rest)) => break rest.await,
                    futures::future::Either::Right((done, _)) => break done,
                }
            };
            done.unwrap_or_else(|| {
                Err(DownloadFailure::Unanswered(
                    "the download's task ended".into(),
                ))
            })
        }
        .boxed_local()
    }
}

impl Io {
    /// Saves the file at `url` from a deployment's storage to `path`, read without credentials
    /// and written as it arrives, so a file of any size is never held whole. What was written of
    /// a file that fails partway is removed.
    pub fn save_media(
        &self,
        url: String,
        path: std::path::PathBuf,
    ) -> LocalBoxFuture<'static, Result<(), crate::SaveFailure>> {
        use crate::SaveFailure;
        use tokio::io::AsyncWriteExt;
        let http = self.http.clone();
        let saving = self.run(async move {
            let mut response = http
                .get(&url)
                .send()
                .await
                .map_err(|_| SaveFailure::Unreadable)?;
            if !response.status().is_success() {
                return Err(SaveFailure::Refused(response.status().as_u16()));
            }
            let unwritten = |error: std::io::Error| SaveFailure::Unwritten(error.to_string());
            let mut file = tokio::fs::File::create(&path).await.map_err(unwritten)?;
            let written = async {
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| SaveFailure::Unreadable)?
                {
                    file.write_all(&chunk).await.map_err(unwritten)?;
                }
                file.flush().await.map_err(unwritten)
            }
            .await;
            if written.is_err() {
                drop(file);
                let _ = tokio::fs::remove_file(&path).await;
            }
            written
        });
        async move { saving.await.unwrap_or(Err(crate::SaveFailure::Unreadable)) }.boxed_local()
    }
}

impl MediaReader for Io {
    fn read_media(
        &self,
        url: String,
        max_bytes: usize,
        mut enough: Enough,
    ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
        let http = self.http.clone();
        let held = self.media_gate.as_ref().and_then(|gate| gate(&url));
        let reading = self.run(async move {
            if let Some(held) = held {
                // Answered or dropped, the read goes on either way.
                let _ = held.await;
            }
            let unanswered = |error: reqwest::Error| Unanswered {
                cause: error.to_string(),
            };
            let mut response = http.get(&url).send().await.map_err(unanswered)?;
            let status = response.status().as_u16();
            let header = |name| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value: &reqwest::header::HeaderValue| value.to_str().ok())
                    .map(str::to_owned)
            };
            let content_type = header(reqwest::header::CONTENT_TYPE);
            let cache_control = header(reqwest::header::CACHE_CONTROL);
            let mut body = Vec::new();
            let mut complete = true;
            if response.status().is_success() {
                // Dropping the response when the read stops closes the rest of the answer.
                while let Some(chunk) = response.chunk().await.map_err(unanswered)? {
                    let room = max_bytes - body.len();
                    body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    if body.len() >= max_bytes || enough(&body) {
                        complete = false;
                        break;
                    }
                }
            }
            Ok(MediaRead {
                status,
                content_type,
                cache_control,
                body,
                complete,
            })
        });
        async move {
            reading.await.unwrap_or_else(|| {
                Err(Unanswered {
                    cause: "the read's task ended".into(),
                })
            })
        }
        .boxed_local()
    }
}

impl Runtime for Io {
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        // Made within the runtime, whose timer it needs.
        self.run(async move { tokio::time::sleep(duration).await })
            .map(|_| ())
            .boxed_local()
    }

    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    }

    fn random(&self) -> f64 {
        fastrand::f64()
    }
}

/// The sending half of a WebSocket the runtime runs; dropping it ends the connection.
struct Socket {
    frames: mpsc::UnboundedSender<Message>,
    _task: AbortOnDrop<()>,
}

impl Outgoing for Socket {
    fn send(&self, text: String) -> bool {
        self.frames.unbounded_send(Message::text(text)).is_ok()
    }

    fn close(&self) {
        let _ = self.frames.unbounded_send(Message::Close(None));
    }
}

/// A WebSocket the runtime runs: what to send on it, what arrived, and the task running it,
/// which ends the connection when dropped. `arrived` adds to `incoming` as the socket does.
pub(crate) struct OpenSocket {
    pub frames: mpsc::UnboundedSender<Message>,
    pub incoming: mpsc::UnboundedReceiver<Incoming>,
    pub arrived: mpsc::UnboundedSender<Incoming>,
    pub task: AbortOnDrop<()>,
}

impl Io {
    /// Opens the WebSocket `request` asks for, answering once it is open.
    pub(crate) fn open_socket(
        &self,
        request: tokio_tungstenite::tungstenite::handshake::client::Request,
    ) -> impl Future<Output = Result<OpenSocket, String>> + Send + 'static {
        let (arrived, incoming) = mpsc::unbounded::<Incoming>();
        let (frames, mut outgoing) = mpsc::unbounded::<Message>();
        let (opened, opening) = oneshot::channel::<Result<(), String>>();
        let tls = Arc::clone(&self.tls);
        let arrived_here = arrived.clone();
        let task = self.runtime.spawn(async move {
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_FRAME_BYTES))
                .max_frame_size(Some(MAX_FRAME_BYTES));
            let connected = tokio_tungstenite::connect_async_tls_with_config(
                request,
                Some(config),
                true,
                Some(tokio_tungstenite::Connector::Rustls(tls)),
            )
            .await;
            let socket = match connected {
                Ok((socket, _)) => socket,
                Err(error) => {
                    let _ = opened.send(Err(error.to_string()));
                    return;
                }
            };
            if opened.send(Ok(())).is_err() {
                return;
            }
            let (mut write, mut read) = socket.split();
            // A writer whose socket failed waits for the reader, which sees the failure too and
            // ends the connection.
            let writing = async move {
                while let Some(frame) = outgoing.next().await {
                    if write.send(frame).await.is_err() {
                        break;
                    }
                }
                futures::future::pending::<()>().await;
            };
            let reading = async move {
                let closed = loop {
                    match read.next().await {
                        Some(Ok(Message::Text(text))) => {
                            let _ = arrived.unbounded_send(Incoming::Text(text.to_string()));
                        }
                        Some(Ok(Message::Close(frame))) => {
                            break frame.map_or((1005, String::new()), |frame| {
                                (u16::from(frame.code), frame.reason.to_string())
                            });
                        }
                        // Pings are answered by tungstenite; neither the event stream nor a
                        // voice server sends binary frames.
                        Some(Ok(_)) => {}
                        Some(Err(error)) => break (1006, error.to_string()),
                        None => break (1006, String::new()),
                    }
                };
                let (code, reason) = closed;
                let _ = arrived.unbounded_send(Incoming::Closed { code, reason });
            };
            futures::pin_mut!(writing, reading);
            futures::future::select(reading, writing).await;
        });
        let task = AbortOnDrop(task);
        async move {
            match opening.await {
                Ok(Ok(())) => Ok(OpenSocket {
                    frames,
                    incoming,
                    arrived: arrived_here,
                    task,
                }),
                Ok(Err(reason)) => Err(reason),
                Err(_) => Err("the connection's task ended".into()),
            }
        }
    }
}

impl Connector for Io {
    fn connect(&self, url: String) -> LocalBoxFuture<'static, Result<Connected, String>> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let request = match url.into_client_request() {
            Ok(request) => request,
            Err(error) => return futures::future::ready(Err(error.to_string())).boxed_local(),
        };
        let opening = self.open_socket(request);
        async move {
            let OpenSocket {
                frames,
                incoming,
                arrived: _,
                task,
            } = opening.await?;
            Ok(Connected {
                outgoing: std::rc::Rc::new(Socket {
                    frames,
                    _task: task,
                }),
                incoming: incoming.boxed_local(),
            })
        }
        .boxed_local()
    }
}
