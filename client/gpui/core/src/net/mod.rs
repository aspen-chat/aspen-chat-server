//! The client's side of one deployment's REST API: what carries a request ([`Transport`]), what
//! waits and reads the clock ([`Runtime`]), the session and device credential a request presents,
//! the deployment's clock, and the [`Client`] that puts them together, as the TypeScript client's
//! `AspenClient` does.
//!
//! Everything here runs on one thread, the UI's: futures are not `Send`, and state is shared
//! through `Rc`. A shell gives the I/O: a native shell sends requests on a runtime of its own
//! and hands each answer back, and the web build sends them with the browser's `fetch`.

mod auth;
pub mod cache_control;
mod client;
mod clock;
mod device;
mod federation;
mod handoff;
mod problem;
mod security;
mod session;
mod storage;
pub mod stream;
mod vault;

pub use auth::{
    DeviceLinkClaimed, DeviceLinkTaken, NewAccount, PasskeyOutcome, PasskeyRequest, PendingAccount,
    ProviderOutcome, options_fit, takes,
};
pub use client::{
    Client, ClientOptions, LoginOutcome, PluginAnswer, PluginRouteCall, RATE_LIMIT_RETRY_MAX,
    SessionListener, Subscription, limits_of,
};
pub use clock::{CLOCK_OFFSET_MAX_MS, ClockOffsetStore, MemoryClockOffsetStore, ServerClock};
#[cfg(not(target_family = "wasm"))]
pub use device::ThreadSolver;
pub use device::{
    DEVICE_HEADER, DeviceCredentialStore, MAX_PUZZLE_BITS, MemoryDeviceCredentialStore,
    PUZZLE_TIME_LIMIT, PuzzleRefusal, PuzzleSolver, RENEWAL_HEADER, SlicedSolver, puzzle_ranges,
    puzzle_thread_count,
};
pub use handoff::{
    Authenticator, FLOW_KEPT_MS, FLOW_KEY, HANDOFF_TIMEOUT, HandoffOutcome, HandoffReturn,
    Listening, Loopback, OpenBrowser, RETURN_PATH, StartedFlow, TabStorage, handoff_page_url,
    keep_flow, parse_handoff_return, pkce_challenge, pkce_pair, rp_id_fits, take_flow,
};
pub use problem::{Code, Error, Problem, failure_text};
pub use security::{has_password, linked_identities, me, offered_providers};
pub use session::{MemorySessionStore, Session, SessionStore, UnrecordedSession};
pub use storage::{
    MemoryStorage, SERVER_URL_KEY, Storage, StorageClockOffsetStore, StorageDeviceCredentialStore,
    StorageSessionStore,
};
pub use vault::{SESSION_KEY, SessionVault, Spawn, VaultBackend, VaultOpening, VaultRead};

pub use aspen_client_api::Method;
use futures::future::LocalBoxFuture;
use std::time::Duration;

/// Path prefix of every REST route and the event stream; the server's `api::API_PREFIX`.
pub const API_PREFIX: &str = "/api/v1";

/// One HTTP request, whole.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    /// Absolute, query included.
    pub url: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    /// Sets `name` (lower case) to `value`, replacing any value it had.
    pub fn set_header(&mut self, name: &str, value: String) {
        self.headers.retain(|(held, _)| held != name);
        self.headers.push((name.to_owned(), value));
    }
}

/// One HTTP answer, its body read whole.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// The first value of the header `name`, matched without regard to case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(held, _)| held.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// How long `Retry-After` asks to wait, when it asks for a wait. The server gives seconds.
    pub fn retry_after(&self) -> Option<Duration> {
        let seconds: f64 = self.header("retry-after")?.trim().parse().ok()?;
        (seconds.is_finite() && seconds > 0.0).then(|| Duration::from_secs_f64(seconds))
    }
}

/// Why a request got no answer at all: the network, the name, TLS, or the server failed before
/// any HTTP response arrived. An answer, however unwelcome, is never this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    /// What the transport said, for logs.
    pub cause: String,
}

/// Sends requests. A native shell's sends each on a runtime of its own and hands the answer back
/// to the UI thread; the web build's uses `fetch`.
pub trait Transport {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>>;

    /// Sends a file's bytes to storage: a `PUT` of `put.body` to `put.url` as `put.content_type`,
    /// with no credentials and none of the client's headers, since the URL is signed for this one
    /// upload. Calls `put.progress` on this thread with how many bytes have gone as they go, and
    /// answers storage's status. Dropping the future stops the sending.
    fn put_file(&self, put: FilePut) -> LocalBoxFuture<'static, Result<u16, Unanswered>>;
}

/// Where a file to upload is read from.
#[derive(Clone)]
pub enum FileBody {
    /// Held in memory: a picture pasted, text attached as a file, a file a browser handed over.
    Bytes(std::sync::Arc<[u8]>),
    /// A file on this device's disk, read as it is sent, so a large one is never held whole.
    #[cfg(not(target_family = "wasm"))]
    Path(std::path::PathBuf),
}

impl std::fmt::Debug for FileBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileBody::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
            #[cfg(not(target_family = "wasm"))]
            FileBody::Path(path) => write!(f, "Path({})", path.display()),
        }
    }
}

/// One file's bytes on their way to storage ([`Transport::put_file`]).
pub struct FilePut {
    pub url: String,
    pub content_type: String,
    pub body: FileBody,
    /// How many bytes `body` holds, which the URL is signed for exactly.
    pub byte_size: u64,
    pub progress: Box<dyn FnMut(u64)>,
}

/// What reading a file a deployment serves gave: as much of its body as was asked for.
#[derive(Debug, Clone)]
pub struct MediaRead {
    pub status: u16,
    /// The `Content-Type` it was served as.
    pub content_type: Option<String>,
    /// The `Cache-Control` it was served with, which says whether it may be kept
    /// ([`cache_control::kept_forever`]).
    pub cache_control: Option<String>,
    pub body: Vec<u8>,
    /// Whether `body` is the whole of it: false when the read stopped at its limit or because
    /// what had come was enough.
    pub complete: bool,
}

impl MediaRead {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Decides, after each piece of a file arrives, whether what has come is enough to stop.
pub type Enough = Box<dyn FnMut(&[u8]) -> bool + Send>;

/// Reads the files a deployment serves from its storage: pictures, the first lines of text
/// files, icons. Given by the shell, as [`Transport`] is.
pub trait MediaReader {
    /// Reads `url` with no credentials and none of the client's headers, as a browser reads a
    /// picture, a piece at a time: at most `max_bytes` of it, stopping sooner once `enough`
    /// holds of what has come, and dropping the rest of the answer either way.
    fn read_media(
        &self,
        url: String,
        max_bytes: usize,
        enough: Enough,
    ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>>;
}

/// Waiting and the device's clock, given by the shell (and by tests, which control both).
pub trait Runtime {
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()>;
    /// The device's clock, in milliseconds since the Unix epoch.
    fn now_ms(&self) -> i64;
    /// A number in `[0, 1)`, for spreading retries.
    fn random(&self) -> f64;
}

/// How long to wait when the server said to wait at least `retry_after`: that, and anywhere up
/// to as long again, so those it turned away together come back spread out. The TypeScript
/// client's `serverDelayMs`.
pub fn server_delay(retry_after: Duration, random: f64) -> Duration {
    retry_after.mul_f64(1.0 + random.clamp(0.0, 1.0))
}

/// How long to wait before trying again after `attempt` failures in a row, the first being `0`:
/// anywhere in a window of `base`, doubling with each attempt up to `cap`. Each wait is spread
/// over its whole window, so clients that failed at one moment (a server restarting, a network
/// coming back) do not all return at one moment, and keep spreading out the longer it lasts.
/// Where the server said how long to wait, wait at least [`server_delay`] of it too.
pub fn backoff(base: Duration, cap: Duration, attempt: u32, random: f64) -> Duration {
    let window = base.saturating_mul(2u32.saturating_pow(attempt)).min(cap);
    window.mul_f64(random.clamp(0.0, 1.0))
}

/// Whether an answer with `status` is a failure that passes, which trying again later may
/// meet with success: `408`, `429`, and `5xx`, as the TypeScript client's sync judges a
/// bootstrap that failed. Any other answer would be the same the next time.
pub fn status_passes(status: u16) -> bool {
    status == 408 || status == 429 || status >= 500
}

/// Whether plain `http:` and `ws:` may reach this machine's own addresses, as a development
/// build allows, whose server runs there. Every other address is reached over `https:` and
/// `wss:` only.
pub fn securely_reached(url: &url::Url, loopback_plain_text: bool) -> bool {
    match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => loopback_plain_text && url.host().is_some_and(is_loopback),
        _ => false,
    }
}

/// Why an address typed for a deployment was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAddressError {
    /// It is no web address.
    Invalid,
    /// It is not reached over HTTPS ([`securely_reached`]).
    Insecure,
}

/// The origin a typed deployment address names, as the client's base URL: `https://` added when
/// no scheme is given, any path dropped. The TypeScript client's `normalizeServerUrl`.
pub fn normalize_server_url(
    input: &str,
    loopback_plain_text: bool,
) -> Result<String, ServerAddressError> {
    let trimmed = input.trim();
    let has_scheme = trimmed.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let written = if has_scheme {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let url = url::Url::parse(&written).map_err(|_| ServerAddressError::Invalid)?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(ServerAddressError::Invalid);
    }
    if !securely_reached(&url, loopback_plain_text) {
        return Err(ServerAddressError::Insecure);
    }
    Ok(url.origin().ascii_serialization())
}

/// The host and port an address names, as people read it: `chat.example.org:8443`, or the
/// address itself when it is no URL. The TypeScript client's `new URL(server).host`.
pub fn host_of(address: &str) -> String {
    url::Url::parse(address)
        .ok()
        .filter(|url| url.has_host())
        .map_or_else(
            || address.to_owned(),
            |url| url[url::Position::BeforeHost..url::Position::AfterPort].to_owned(),
        )
}

fn is_loopback(host: url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(name) => name == "localhost" || name.ends_with(".localhost"),
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
    }
}

#[cfg(test)]
mod tests;
