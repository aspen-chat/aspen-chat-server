use super::device::{
    DEVICE_HEADER, DeviceCredentialStore, MAX_PUZZLE_BITS, PUZZLE_TIME_LIMIT, PuzzleRefusal,
    PuzzleSolver, RENEWAL_HEADER,
};
use super::{
    API_PREFIX, ClockOffsetStore, Error, Method, Problem, Request, Response, Runtime, ServerClock,
    Session, SessionStore, Transport, UnrecordedSession, securely_reached, server_delay,
};
use crate::i18n;
use aspen_client_api::{
    AuthMethods, Call, DeploymentProfile, DeviceChallenge, DeviceCredential,
    DeviceCredentialRequest, LoginRequest, LoginResult, LogoutRequest, ProblemCode,
    SecondFactorMethod, SecondFactorRequest, TokenRefreshRequest, TokenRefreshResponse,
    TypedSecondFactor, operations,
};
use aspen_wire::IconId;
use aspen_wire::limits::{LIMITS, Limits};
use base64::Engine;
use futures::FutureExt;
use futures::future::{Either, LocalBoxFuture, Shared};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// A read the deployment refuses for going too fast is tried once more after the `Retry-After`
/// it gives, if that is at most this long; a longer wait, or a refused write, is the caller's.
pub const RATE_LIMIT_RETRY_MAX: Duration = Duration::from_secs(5);

/// How long before it expires a session token is refreshed rather than presented.
const REFRESH_LEEWAY_MS: i64 = 60_000;

pub type SessionListener = Rc<dyn Fn(Option<&Session>)>;

/// A call of a plugin's route as a plugin's view asks for it ([`Client::plugin_route`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRouteCall {
    /// As HTTP spells it, in upper case.
    pub method: String,
    /// Below the plugin's `routes/`, its segments not yet encoded.
    pub path: String,
    /// Written as the page wrote it, already encoded, without its `?`.
    pub query: Option<String>,
    pub body: Option<String>,
    /// The body's media type; JSON when a body has none.
    pub content_type: Option<String>,
}

/// A plugin's answer to a call of its route, as it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginAnswer {
    pub status: u16,
    pub content_type: Option<String>,
    /// Read as UTF-8, with anything that is not replaced.
    pub body: String,
}

impl PluginAnswer {
    /// A call this client will not send.
    fn refused() -> PluginAnswer {
        PluginAnswer {
            status: 400,
            content_type: None,
            body: String::new(),
        }
    }
}

/// What a [`Client`] is built from.
pub struct ClientOptions {
    /// The deployment's origin, `https://chat.example.org`.
    pub base_url: String,
    /// Whether plain `http:` may reach this machine's own addresses, as a development build
    /// allows (`securely_reached`).
    pub loopback_plain_text: bool,
    pub transport: Rc<dyn Transport>,
    pub runtime: Rc<dyn Runtime>,
    /// Where the session is kept. The client gives a kept session only to the deployment it
    /// records having issued it ([`Session::is_from`]), and forgets one issued by any other.
    pub sessions: Box<dyn SessionStore>,
    /// What becomes of a kept session that records no deployment; one adopted records
    /// `base_url`'s.
    pub unrecorded_session: UnrecordedSession,
    pub devices: Box<dyn DeviceCredentialStore>,
    /// Without one the deployment's clock starts each run from the device's own.
    pub clock: Option<Box<dyn ClockOffsetStore>>,
    pub solver: Rc<dyn PuzzleSolver>,
}

/// How a password sign-in ended.
#[derive(Debug, Clone, PartialEq)]
pub enum LoginOutcome {
    /// Signed in, and the session stored.
    SignedIn(Session),
    /// The account signs in with a second factor too: finish with
    /// [`Client::complete_second_factor`] or a passkey, presenting `ticket`.
    SecondFactorRequired {
        ticket: String,
        methods: Vec<SecondFactorMethod>,
    },
}

/// Everything a shell needs to talk to one deployment: requests that carry the session token
/// and refresh it, or a device credential when signed out, and the session's life around them.
/// The TypeScript client's `AspenClient`, which this follows step for step. Cloning gives
/// another handle to the same client.
#[derive(Clone)]
pub struct Client(Rc<Inner>);

struct Inner {
    base_url: String,
    /// The origin of `base_url`, which every session this client keeps records.
    origin: String,
    loopback_plain_text: bool,
    transport: Rc<dyn Transport>,
    runtime: Rc<dyn Runtime>,
    sessions: Box<dyn SessionStore>,
    devices: Box<dyn DeviceCredentialStore>,
    solver: Rc<dyn PuzzleSolver>,
    clock: ServerClock,
    /// The session as last read from or written to `sessions`.
    session: RefCell<Option<Session>>,
    listeners: RefCell<Vec<(u64, SessionListener)>>,
    next_listener: Cell<u64>,
    /// The refresh in flight, shared so that requests refused together refresh once.
    refreshing: RefCell<Option<Shared<LocalBoxFuture<'static, bool>>>>,
    /// The device credential being earned, shared so that requests refused together solve one
    /// puzzle.
    earning: RefCell<Option<Shared<LocalBoxFuture<'static, Earning>>>>,
    /// The deployment's limits as its profile last gave them.
    limits: Cell<Option<Limits>>,
    profile: SharedRead<DeploymentProfile>,
    methods: SharedRead<AuthMethods>,
    /// Where the deployment's icons are, as its profile last gave it ([`Client::icon_url`]).
    icon_url_template: RefCell<Option<String>>,
}

/// A read of the deployment that callers at once share, sending one request, and its latest
/// answer, kept with when the device asked for it ([`Client::recent_deployment_profile`]).
struct SharedRead<T> {
    in_flight: RefCell<Option<InFlight<T>>>,
    answered: RefCell<Option<(i64, T)>>,
}

type InFlight<T> = Shared<LocalBoxFuture<'static, Result<T, Error>>>;

impl<T> Default for SharedRead<T> {
    fn default() -> Self {
        SharedRead {
            in_flight: RefCell::default(),
            answered: RefCell::default(),
        }
    }
}

/// How earning a device credential ended. `Failed` holds the answer to the step that failed,
/// which callers are given in place of the refusal that sent them to earn one: it says what went
/// wrong (the deployment busy, too many asked of it), where the refusal only says a credential
/// was needed.
#[derive(Clone)]
enum Earning {
    Earned,
    Refused(PuzzleRefusal),
    Failed(Response),
    Error(Error),
}

/// Unregisters a session listener when dropped.
#[must_use = "the listener is unregistered when this is dropped"]
pub struct Subscription {
    client: Weak<Inner>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(inner) = self.client.upgrade() {
            inner
                .listeners
                .borrow_mut()
                .retain(|(id, _)| *id != self.id);
        }
    }
}

impl Client {
    /// Refuses a deployment not reached over HTTPS (`securely_reached`), naming the address.
    pub fn new(options: ClientOptions) -> Result<Client, String> {
        let parsed = url::Url::parse(&options.base_url).map_err(|_| options.base_url.clone())?;
        if !securely_reached(&parsed, options.loopback_plain_text) {
            return Err(options.base_url);
        }
        let origin = parsed.origin().ascii_serialization();
        let session = kept_session(&*options.sessions, &origin, options.unrecorded_session);
        Ok(Client(Rc::new(Inner {
            base_url: options.base_url.trim_end_matches('/').to_owned(),
            origin,
            loopback_plain_text: options.loopback_plain_text,
            transport: options.transport,
            runtime: options.runtime,
            sessions: options.sessions,
            devices: options.devices,
            solver: options.solver,
            clock: ServerClock::new(options.clock),
            session: RefCell::new(session),
            listeners: RefCell::default(),
            next_listener: Cell::new(0),
            refreshing: RefCell::default(),
            earning: RefCell::default(),
            limits: Cell::default(),
            profile: SharedRead::default(),
            methods: SharedRead::default(),
            icon_url_template: RefCell::default(),
        })))
    }

    pub fn base_url(&self) -> &str {
        &self.0.base_url
    }

    /// Whether plain `http:` may reach this machine's own addresses (`securely_reached`): a
    /// development build's choice, which every address the deployment sends is checked by too.
    pub fn loopback_plain_text(&self) -> bool {
        self.0.loopback_plain_text
    }

    /// This deployment's clock, which every time it stamped is judged against.
    pub fn clock(&self) -> &ServerClock {
        &self.0.clock
    }

    /// The deployment's time now, in milliseconds since the epoch.
    pub fn server_now_ms(&self) -> i64 {
        self.0.clock.at(self.0.runtime.now_ms())
    }

    pub fn session(&self) -> Option<Session> {
        self.0.session.borrow().clone()
    }

    /// Calls `listener` with the session each time it changes, until the subscription drops.
    pub fn subscribe(&self, listener: SessionListener) -> Subscription {
        let id = self.0.next_listener.get();
        self.0.next_listener.set(id + 1);
        self.0.listeners.borrow_mut().push((id, listener));
        Subscription {
            client: Rc::downgrade(&self.0),
            id,
        }
    }

    /// Sends `call` as the signed-in user, or as this device when signed out, and reads its
    /// answer.
    pub async fn call<T>(&self, call: Call<T>) -> Result<T, Error> {
        let request = self.0.request(&call);
        let response = self.0.authenticated(request, call.asks_device).await?;
        answer(&call, response)
    }

    /// Sends a file's bytes to the URL storage signed for them ([`Transport::put_file`]),
    /// answering storage's status. A URL not reached over HTTPS (`securely_reached`) is not
    /// followed, and goes unanswered.
    pub async fn put_file(&self, put: super::FilePut) -> Result<u16, super::Unanswered> {
        let secure = url::Url::parse(&put.url)
            .is_ok_and(|url| securely_reached(&url, self.0.loopback_plain_text));
        if !secure {
            return Err(super::Unanswered {
                cause: format!("{} is not reached securely", put.url),
            });
        }
        self.0.transport.put_file(put).await
    }

    /// Signs in with a password. An account with two-factor sign-in on is not signed in yet:
    /// the outcome carries the ticket to finish with.
    pub async fn login(&self, username: &str, password: &str) -> Result<LoginOutcome, Error> {
        let result = self
            .call(operations::login(
                &Default::default(),
                &LoginRequest {
                    username: username.to_owned(),
                    password: password.to_owned(),
                },
            ))
            .await?;
        Ok(match result {
            LoginResult::SignedIn(response) => {
                LoginOutcome::SignedIn(self.adopt(Session::issued(response)))
            }
            LoginResult::SecondFactorRequired(challenge) => LoginOutcome::SecondFactorRequired {
                ticket: challenge.ticket,
                methods: challenge.methods,
            },
            LoginResult::Unrecognized => {
                return Err(Error::Unrecognized { operation: "login" });
            }
        })
    }

    /// Finishes a password sign-in with an authenticator code or a recovery code.
    pub async fn complete_second_factor(
        &self,
        ticket: &str,
        method: TypedSecondFactor,
        code: &str,
    ) -> Result<Session, Error> {
        let signed_in = self
            .call(operations::login_second_factor(
                &Default::default(),
                &SecondFactorRequest {
                    ticket: ticket.to_owned(),
                    method,
                    code: code.to_owned(),
                },
            ))
            .await?;
        Ok(self.adopt(Session::issued(signed_in)))
    }

    /// Stores the credentials of a completed sign-in, however it was made, and answers them as
    /// kept.
    pub fn adopt(&self, session: Session) -> Session {
        let session = self.0.recorded(session);
        self.0.set_session(Some(session.clone()));
        session
    }

    /// How the deployment presents itself, with the limits on what its requests may carry,
    /// which are kept ([`Client::known_limits`]). Needs no session, nor a device credential, so
    /// it never waits on a device puzzle. Callers while a read is in flight share it.
    pub async fn deployment_profile(&self) -> Result<DeploymentProfile, Error> {
        let profile = self
            .shared_read(|inner| &inner.profile, operations::get_deployment_profile)
            .await?;
        self.hold_profile(&profile);
        Ok(profile)
    }

    /// Holds what the rest of the client takes from `profile`: its limits and its icons' place.
    fn hold_profile(&self, profile: &DeploymentProfile) {
        self.0.limits.set(Some(limits_of(profile)));
        self.0
            .icon_url_template
            .replace(profile.icon_url_template.clone());
    }

    /// The deployment's profile as last answered when it was asked for less than `age` ago, or
    /// else as [`Client::deployment_profile`] reads it. Nothing tells of a change to it, so an
    /// answer is as current as its age.
    pub async fn recent_deployment_profile(
        &self,
        age: Duration,
    ) -> Result<DeploymentProfile, Error> {
        match self.recent(|inner| &inner.profile, age) {
            Some(profile) => {
                self.hold_profile(&profile);
                Ok(profile)
            }
            None => self.deployment_profile().await,
        }
    }

    /// How the deployment lets people sign in and register (`GET /auth/methods`): its identity
    /// providers, whether it takes passkeys, and whether registering takes an invite. Callers
    /// while a read is in flight share it.
    pub async fn auth_methods(&self) -> Result<AuthMethods, Error> {
        self.shared_read(
            |inner| &inner.methods,
            || operations::auth_methods(&Default::default()),
        )
        .await
    }

    /// The ways to sign in as last answered when they were asked for less than `age` ago, or
    /// else as [`Client::auth_methods`] reads them. Nothing tells of a change to them, so an
    /// answer is as current as its age.
    pub async fn recent_auth_methods(&self, age: Duration) -> Result<AuthMethods, Error> {
        match self.recent(|inner| &inner.methods, age) {
            Some(methods) => Ok(methods),
            None => self.auth_methods().await,
        }
    }

    /// The read of `of` in flight, or else one of `call` begun now, whose answer `of` keeps.
    fn shared_read<T: Clone + 'static>(
        &self,
        of: fn(&Inner) -> &SharedRead<T>,
        call: impl FnOnce() -> Call<T>,
    ) -> InFlight<T> {
        if let Some(read) = of(&self.0).in_flight.borrow().clone() {
            return read;
        }
        let client = self.clone();
        let call = call();
        let asked_at = self.0.runtime.now_ms();
        let read = async move {
            let answer = client.call(call).await;
            let kept = of(&client.0);
            kept.in_flight.borrow_mut().take();
            if let Ok(answer) = &answer {
                *kept.answered.borrow_mut() = Some((asked_at, answer.clone()));
            }
            answer
        }
        .boxed_local()
        .shared();
        *of(&self.0).in_flight.borrow_mut() = Some(read.clone());
        read
    }

    /// The answer `of` keeps when it was asked for less than `age` ago, by the device's clock.
    fn recent<T: Clone>(&self, of: fn(&Inner) -> &SharedRead<T>, age: Duration) -> Option<T> {
        let now = self.0.runtime.now_ms();
        let age = i64::try_from(age.as_millis()).unwrap_or(i64::MAX);
        of(&self.0)
            .answered
            .borrow()
            .as_ref()
            .filter(|(asked_at, _)| now.saturating_sub(*asked_at) < age)
            .map(|(_, answer)| answer.clone())
    }

    /// The deployment's limits as its profile last gave them ([`limits_of`]); `None` before any
    /// read of it has answered. Each deployment holds its own, as its version has them.
    pub fn known_limits(&self) -> Option<Limits> {
        self.0.limits.get()
    }

    /// Where the picture of the icon `icon` names is, by the template the deployment's profile
    /// last gave (`iconUrlTemplate`), so a record naming it is shown with no read of the icon.
    /// `None` before any read of the profile has answered, and from a deployment whose profile
    /// predates the template, where icons are not shown.
    pub fn icon_url(&self, icon: IconId) -> Option<String> {
        let template = self.0.icon_url_template.borrow();
        Some(expand_icon_url(template.as_deref()?, icon))
    }

    /// Revokes the refresh token on the deployment and forgets the session here. The session is
    /// forgotten even when the deployment cannot be reached, so no one is left stuck signed in.
    pub async fn logout(&self) {
        let Some(session) = self.session() else {
            return;
        };
        let revoked = self
            .call(operations::logout(&LogoutRequest {
                refresh_token: session.refresh_token,
            }))
            .await;
        if let Err(error) = revoked {
            log::warn!(
                "signing out of {} left the session: {error}",
                self.0.base_url
            );
        }
        self.0.set_session(None);
    }

    /// Forgets the session here without telling the deployment, as when another deployment's
    /// session is abandoned and its server may be unreachable.
    pub fn forget_session(&self) {
        self.0.set_session(None);
    }

    /// Exchanges the refresh token for a new session token. `false` when there is no session,
    /// when the deployment could not refresh it for now, or when it refused the refresh token,
    /// which also forgets the session: its user must sign in again.
    pub async fn refresh_session(&self) -> bool {
        self.0.refresh().await
    }

    /// The session token to present out of band, as in the event stream's `identify` frame,
    /// refreshed first when it is about to expire, or whatever its expiry when `force_refresh`
    /// is set because the last was just refused. `None` when there is no usable session.
    pub async fn fresh_session_token(&self, force_refresh: bool) -> Option<String> {
        let session = self.session()?;
        if force_refresh || self.0.expires_soon(&session) {
            self.0.refresh().await;
        }
        self.session().map(|session| session.session_token)
    }

    /// Calls a plugin's route as the signed-in user, for a plugin's view (`spec/plugins.md`,
    /// Views). Plugins' routes are each plugin's own, outside the OpenAPI document, so the URL is
    /// built here, each segment of the path encoded; a route under `aspen/` is the server's alone
    /// to call, and answers not found. The answer is the plugin's, handed back as it came: its
    /// `401` does not refresh the session, its `403` flags nothing, and its `429` is not waited
    /// out. A path holding `.` or `..`, which would reach beyond the plugin's routes once
    /// resolved, or a method a route is never called with, is answered `400` without being sent.
    /// The TypeScript client's `pluginRoute`.
    pub async fn plugin_route(
        &self,
        plugin: &str,
        call: PluginRouteCall,
    ) -> Result<PluginAnswer, Error> {
        let segments: Vec<&str> = call
            .path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        let Ok(method) = call.method.parse::<Method>() else {
            return Ok(PluginAnswer::refused());
        };
        if segments
            .iter()
            .any(|segment| *segment == "." || *segment == "..")
        {
            return Ok(PluginAnswer::refused());
        }
        let path: Vec<String> = segments
            .iter()
            .map(|segment| aspen_client_api::percent_encode(segment))
            .collect();
        let mut url = format!(
            "{}{API_PREFIX}/plugins/{}/routes/{}",
            self.0.base_url,
            aspen_client_api::percent_encode(plugin),
            path.join("/"),
        );
        if let Some(query) = call.query.filter(|query| !query.is_empty()) {
            url.push('?');
            url.push_str(&query);
        }
        let mut headers = Vec::new();
        if call.body.is_some() {
            let content_type = call
                .content_type
                .unwrap_or_else(|| "application/json".to_owned());
            headers.push(("content-type".to_owned(), content_type));
        }
        let response = self
            .plugin_send(Request {
                method,
                url,
                headers,
                body: call.body.map(String::into_bytes),
            })
            .await?;
        Ok(PluginAnswer {
            status: response.status,
            content_type: response.header("content-type").map(str::to_owned),
            body: String::from_utf8_lossy(&response.body).into_owned(),
        })
    }

    /// Presses `button` of `message`'s card, which calls the card's plugin as the signed-in user,
    /// and answers the status the plugin chose. The answer is the plugin's, so it is sent as a
    /// plugin's route is ([`Client::plugin_route`]): its `401` refreshes no session, its `403`
    /// flags nothing, and its `429` is not waited out. The TypeScript client's
    /// `pressCardButton`.
    pub async fn press_card_button(
        &self,
        message: aspen_wire::MessageId,
        button: &str,
    ) -> Result<u16, Error> {
        let call = operations::press_card_button(&message, &button.to_owned());
        Ok(self.plugin_send(self.0.request(&call)).await?.status)
    }

    /// Sends a request whose answer is a plugin's, as the signed-in user, with none of the
    /// handling the API's own answers get: a session about to expire is refreshed first, and
    /// whatever comes back is the caller's.
    async fn plugin_send(&self, request: Request) -> Result<Response, Error> {
        let mut session = self.session();
        if session
            .as_ref()
            .is_some_and(|session| self.0.expires_soon(session))
        {
            self.0.refresh().await;
            session = self.session();
        }
        let request = match &session {
            Some(session) => bearer(request, session),
            None => request,
        };
        self.0.send(request).await
    }

    /// Records that the account now has a second factor, lifting the deployment's requirement
    /// that it add one. The app calls it once the user has seen the recovery codes that came
    /// with the first factor, since lifting the requirement takes the enrollment screen, and
    /// anything it shows, away.
    pub fn mark_enrolled(&self) {
        self.0
            .update_session(|session| session.two_factor_enrollment_required = false);
    }

    /// Records that the account's email address is verified, or that it no longer has one to
    /// verify, lifting the verification screen.
    pub fn mark_email_verified(&self) {
        self.0
            .update_session(|session| session.email_verification_required = false);
    }

    /// Flags the session as owing a second factor the deployment requires, as a refused request
    /// or the event stream's close says, so the app shows the enrollment screen.
    pub fn notice_enrollment_required(&self) {
        self.0
            .update_session(|session| session.two_factor_enrollment_required = true);
    }

    /// Flags the session as owing the verified email address the deployment requires, as a
    /// refused request or the event stream's close says, so the app shows the verification
    /// screen.
    pub fn notice_verification_required(&self) {
        self.0
            .update_session(|session| session.email_verification_required = true);
    }
}

/// The session `sessions` keeps for the deployment at `origin`, if it is that deployment's. One
/// issued by another is forgotten, and one that records none is forgotten or recorded as
/// `origin`'s, as `unrecorded` says. The TypeScript client's `AspenClient.#kept`.
fn kept_session(
    sessions: &dyn SessionStore,
    origin: &str,
    unrecorded: UnrecordedSession,
) -> Option<Session> {
    let kept = sessions.load()?;
    if !kept.is_from(origin, unrecorded) {
        sessions.clear();
        return None;
    }
    if kept.server.is_some() {
        return Some(kept);
    }
    let recorded = Session {
        server: Some(origin.to_owned()),
        ..kept
    };
    sessions.save(&recorded);
    Some(recorded)
}

/// `call`'s answer as its success type, or the failure it is.
fn answer<T>(call: &Call<T>, response: Response) -> Result<T, Error> {
    if response.is_success() {
        (call.decode)(response.status, &response.body).map_err(|error| Error::Malformed {
            operation: call.operation,
            cause: error.to_string(),
        })
    } else {
        Err(
            Problem::read(&response.body).map_or(Error::Status(response.status), |problem| {
                Error::Problem(Problem {
                    retry_after: response.retry_after(),
                    ..problem
                })
            }),
        )
    }
}

/// Whether `response` is a Problem with `code`.
fn is_problem(response: &Response, code: ProblemCode) -> bool {
    Problem::read(&response.body).is_some_and(|problem| problem.code.is(code))
}

impl Inner {
    fn request<T>(&self, call: &Call<T>) -> Request {
        let mut url = format!("{}{}", self.base_url, call.path);
        for (index, (name, value)) in call.query.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            url.push_str(&aspen_client_api::percent_encode(value));
        }
        let mut headers: Vec<(String, String)> = call
            .headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        let body = call.body.as_ref().map(|body| {
            headers.push(("content-type".into(), "application/json".into()));
            serde_json::to_vec(body).expect("a JSON value serializes")
        });
        Request {
            method: call.method,
            url,
            headers,
            body,
        }
    }

    /// Sends `request` as it is, but for the languages the app shows, which every request names
    /// so the deployment writes its prose in them.
    async fn send(&self, mut request: Request) -> Result<Response, Error> {
        let languages = i18n::shown().languages;
        if !languages.is_empty() {
            request.set_header("accept-language", languages.join(", "));
        }
        self.transport
            .send(request)
            .await
            .map_err(|unanswered| Error::Unreachable {
                server: self.base_url.clone(),
                cause: unanswered.cause,
            })
    }

    /// A read refused for going too fast is sent once more after a short `Retry-After`, spread
    /// as every wait the server asks for is ([`server_delay`]), so the readers it turned away
    /// together do not all return at one moment. `asks_device` is [`Call::asks_device`].
    async fn authenticated(
        self: &Rc<Self>,
        request: Request,
        asks_device: bool,
    ) -> Result<Response, Error> {
        let response = self.with_session(request.clone(), asks_device).await?;
        if response.status != 429 || request.method != Method::Get {
            return Ok(response);
        }
        match response.retry_after() {
            Some(wait) if wait <= RATE_LIMIT_RETRY_MAX => {
                self.runtime
                    .sleep(server_delay(wait, self.runtime.random()))
                    .await;
                self.with_session(request, asks_device).await
            }
            _ => Ok(response),
        }
    }

    /// Sends `request` with the session token, refreshed first when it is about to expire, and
    /// again after a refresh when it is refused; without a session, as this device.
    async fn with_session(
        self: &Rc<Self>,
        request: Request,
        asks_device: bool,
    ) -> Result<Response, Error> {
        let mut session = self.session.borrow().clone();
        if session
            .as_ref()
            .is_some_and(|session| self.expires_soon(session))
        {
            self.refresh().await;
            session = self.session.borrow().clone();
        }
        let Some(session) = session else {
            return self.anonymous(request, asks_device).await;
        };
        let response = self.send(bearer(request.clone(), &session)).await?;
        if response.status == 403 {
            self.notice_requirement(&response);
        }
        if response.status != 401 {
            return Ok(response);
        }
        // Heard late, the refusal may be of a token another request has refreshed since.
        let refreshed = self.session.borrow().as_ref().is_some_and(|held| {
            held.refresh_token == session.refresh_token
                && held.session_token != session.session_token
        });
        if !refreshed && !self.refresh().await {
            return Ok(response);
        }
        let Some(fresh) = self.session.borrow().clone() else {
            return Ok(response);
        };
        self.send(bearer(request, &fresh)).await
    }

    /// A deployment that has started requiring a second factor answers every request of an
    /// account without one this way, and one requiring a verified email address every request of
    /// an account whose address is not. Flagging the session lets the app show the screen that
    /// meets the requirement instead of failing everywhere.
    fn notice_requirement(&self, response: &Response) {
        if is_problem(response, ProblemCode::TwoFactorEnrollmentRequired) {
            self.update_session(|session| session.two_factor_enrollment_required = true);
        }
        if is_problem(response, ProblemCode::EmailVerificationRequired) {
            self.update_session(|session| session.email_verification_required = true);
        }
    }

    /// A request without a session, which presents this device's credential. One whose operation
    /// `asks_device` ([`Call::asks_device`]) earns a credential first when the device holds none,
    /// rather than be refused for lacking one, though a deployment whose operator exempts the
    /// operation would not have asked for it. Refused for lacking one, a request earns one and is
    /// sent once more. Heard late, the refusal may be of what the device held before another
    /// request earned one, which is then tried before another puzzle.
    async fn anonymous(
        self: &Rc<Self>,
        request: Request,
        asks_device: bool,
    ) -> Result<Response, Error> {
        let refused = |response: &Response| {
            response.status == 401 && is_problem(response, ProblemCode::DeviceCredentialRequired)
        };
        if asks_device
            && self.devices.load().is_none()
            && let Some(answer) = self.earn_or_answer().await
        {
            return answer;
        }
        let presented = self.devices.load();
        let mut response = self.as_device(request.clone()).await?;
        if refused(&response)
            && self
                .devices
                .load()
                .is_some_and(|held| Some(held) != presented)
        {
            response = self.as_device(request.clone()).await?;
        }
        if !refused(&response) {
            return Ok(response);
        }
        match self.earn_or_answer().await {
            None => self.as_device(request).await,
            Some(answer) => answer,
        }
    }

    /// Earns this device a credential: `None` once it holds one, or else what a request that
    /// needed it answers.
    async fn earn_or_answer(self: &Rc<Self>) -> Option<Result<Response, Error>> {
        match self.earn().await {
            Earning::Earned => None,
            Earning::Refused(refusal) => Some(Err(Error::PuzzleRefused {
                server: self.base_url.clone(),
                refusal,
            })),
            Earning::Failed(response) => Some(Ok(response)),
            Earning::Error(error) => Some(Err(error)),
        }
    }

    async fn as_device(&self, mut request: Request) -> Result<Response, Error> {
        if let Some(credential) = self.devices.load() {
            request.set_header(DEVICE_HEADER, credential);
        }
        let response = self.send(request).await?;
        if let Some(renewed) = response
            .header(RENEWAL_HEADER)
            .filter(|value| !value.is_empty())
        {
            self.devices.save(renewed);
        }
        Ok(response)
    }

    fn earn(self: &Rc<Self>) -> Shared<LocalBoxFuture<'static, Earning>> {
        if let Some(earning) = self.earning.borrow().clone() {
            return earning;
        }
        let inner = Rc::clone(self);
        let earning = async move {
            let earned = inner.earn_uncached().await;
            inner.earning.borrow_mut().take();
            earned
        }
        .boxed_local()
        .shared();
        *self.earning.borrow_mut() = Some(earning.clone());
        earning
    }

    /// Asks for a challenge, solves it, and redeems the solution. A challenge that expired while
    /// a slow device solved it is asked for once more.
    async fn earn_uncached(&self) -> Earning {
        let mut last = None;
        for _ in 0..2 {
            let asked = operations::challenge();
            let response = match self.send(self.request(&asked)).await {
                Ok(response) => response,
                Err(error) => return Earning::Error(error),
            };
            if !response.is_success() {
                return Earning::Failed(response);
            }
            let DeviceChallenge {
                challenge,
                difficulty,
                expires_at: _,
            } = match answer(&asked, response) {
                Ok(challenge) => challenge,
                Err(error) => return Earning::Error(error),
            };
            let bits = match u8::try_from(difficulty) {
                Ok(bits) if bits <= MAX_PUZZLE_BITS => bits,
                _ => {
                    return Earning::Refused(PuzzleRefusal::TooHard {
                        bits: i64::from(difficulty),
                    });
                }
            };
            let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&challenge)
            else {
                return Earning::Error(Error::Malformed {
                    operation: asked.operation,
                    cause: "the challenge is not base64url".into(),
                });
            };
            let Some(nonce) = self.solve_in_time(bytes, bits).await else {
                return Earning::Refused(PuzzleRefusal::TooSlow);
            };
            let redeem = operations::redeem(&DeviceCredentialRequest {
                challenge,
                nonce: i64::try_from(nonce).unwrap_or(i64::MAX),
            });
            let response = match self.send(self.request(&redeem)).await {
                Ok(response) => response,
                Err(error) => return Earning::Error(error),
            };
            if response.is_success() {
                return match answer(&redeem, response) {
                    Ok(DeviceCredential {
                        credential,
                        expires_at: _,
                    }) => {
                        self.devices.save(&credential);
                        Earning::Earned
                    }
                    Err(error) => Earning::Error(error),
                };
            }
            if !is_problem(&response, ProblemCode::DeviceChallengeInvalid) {
                return Earning::Failed(response);
            }
            last = Some(response);
        }
        Earning::Failed(last.expect("the loop answers or keeps the last refusal"))
    }

    /// The solver's nonce, or `None` when [`PUZZLE_TIME_LIMIT`] passes first, which stops it.
    async fn solve_in_time(&self, challenge: Vec<u8>, bits: u8) -> Option<u64> {
        let solving = self.solver.solve(challenge, bits);
        let limit = self.runtime.sleep(PUZZLE_TIME_LIMIT);
        match futures::future::select(solving, limit).await {
            Either::Left((nonce, _)) => nonce,
            Either::Right(((), _)) => None,
        }
    }

    fn expires_soon(&self, session: &Session) -> bool {
        session.expires_soon(REFRESH_LEEWAY_MS, self.clock.at(self.runtime.now_ms()))
    }

    fn refresh(self: &Rc<Self>) -> Shared<LocalBoxFuture<'static, bool>> {
        if let Some(refreshing) = self.refreshing.borrow().clone() {
            return refreshing;
        }
        let inner = Rc::clone(self);
        let refreshing = async move {
            let refreshed = inner.refresh_uncached().await;
            inner.refreshing.borrow_mut().take();
            refreshed
        }
        .boxed_local()
        .shared();
        *self.refreshing.borrow_mut() = Some(refreshing.clone());
        refreshing
    }

    /// Sent as it is, not through `with_session`, which would refresh again. Refused for going
    /// too fast, it is sent once more after the deployment's `Retry-After`, spread, when that is
    /// at most [`RATE_LIMIT_RETRY_MAX`].
    async fn refresh_uncached(&self) -> bool {
        let Some(session) = self.session.borrow().clone() else {
            return false;
        };
        let call = operations::token_refresh(&TokenRefreshRequest {
            refresh_token: session.refresh_token.clone(),
        });
        let mut response = self.send(self.request(&call)).await;
        if let Ok(refused) = &response
            && refused.status == 429
            && let Some(wait) = refused
                .retry_after()
                .filter(|wait| *wait <= RATE_LIMIT_RETRY_MAX)
        {
            self.runtime
                .sleep(server_delay(wait, self.runtime.random()))
                .await;
            response = self.send(self.request(&call)).await;
        }
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                log::warn!("refreshing the session failed: {error}");
                return false;
            }
        };
        if response.status == 401 {
            self.set_session(None);
            return false;
        }
        match answer(&call, response) {
            Ok(TokenRefreshResponse {
                session_token,
                session_token_expires,
            }) => {
                // Only if it is still the session refreshed: one signed out or replaced while the
                // refresh was in flight stays as it now is.
                self.update_session(|held| {
                    if held.refresh_token == session.refresh_token {
                        held.session_token = session_token;
                        held.session_token_expires = session_token_expires.to_rfc3339();
                    }
                });
                true
            }
            // The deployment's trouble, for now: the session is kept, and the request that
            // needed it answers with its own failure.
            Err(error) => {
                log::warn!("refreshing the session failed: {error}");
                false
            }
        }
    }

    /// Changes the session in place, when there is one, telling listeners when it changed.
    fn update_session(&self, change: impl FnOnce(&mut Session)) {
        let Some(mut session) = self.session.borrow().clone() else {
            return;
        };
        let before = session.clone();
        change(&mut session);
        if session != before {
            self.set_session(Some(session));
        }
    }

    /// `session` as this client keeps it: recording this deployment as its issuer.
    fn recorded(&self, session: Session) -> Session {
        Session {
            server: Some(self.origin.clone()),
            ..session
        }
    }

    /// Keeps `session`, recording this deployment as its issuer, and tells those listening.
    fn set_session(&self, session: Option<Session>) {
        let session = session.map(|session| self.recorded(session));
        match &session {
            Some(session) => self.sessions.save(session),
            None => self.sessions.clear(),
        }
        self.session.replace(session.clone());
        // Copied out first: a listener may subscribe or unsubscribe.
        let listeners: Vec<SessionListener> = self
            .listeners
            .borrow()
            .iter()
            .map(|(_, listener)| Rc::clone(listener))
            .collect();
        for listener in listeners {
            listener(session.as_ref());
        }
    }
}

fn bearer(mut request: Request, session: &Session) -> Request {
    request.set_header("authorization", format!("Bearer {}", session.session_token));
    request
}

/// `template`, an RFC 6570 URI template whose one variable is `id`, expanded with `icon`'s id,
/// which needs no encoding.
fn expand_icon_url(template: &str, icon: IconId) -> String {
    template.replace(ICON_URL_ID, &icon.0.to_string())
}

/// The expression of `iconUrlTemplate`'s one variable.
const ICON_URL_ID: &str = "{id}";

/// The limits `profile`'s deployment holds requests to. One whose profile predates `limits` is
/// taken to hold this build's own ([`LIMITS`]); a request past one of its real limits is refused
/// with the deployment's own Problem, as a request past a stated limit would be.
pub fn limits_of(profile: &DeploymentProfile) -> Limits {
    profile.limits.unwrap_or(LIMITS)
}
