//! Passkeys (WebAuthn).
//!
//! A passkey signs its user in on its own, counting as both factors, and also serves as the
//! second factor after a password. Every exchange with an authenticator is a ceremony: `start`
//! makes the options the browser passes to `navigator.credentials`, keeps the verifier's state
//! in Valkey under an unguessable id for `CEREMONY_LIFETIME_SECONDS`, and `complete` checks what
//! the authenticator returned. Keeping the state in Valkey rather than in process lets any API
//! server finish a ceremony another one started.
//!
//! A browser offers a passkey only to pages under the relying party's domain, and the desktop
//! and mobile apps are not such pages. They hand the ceremony to the system browser instead:
//! `start` is given a `Handoff` naming where to return and the SHA-256 of a secret only the app
//! knows (PKCE, RFC 7636). The page this server serves at `/auth/passkey` completes the
//! ceremony, which only checks the credential; the browser returns to the app with a one-time
//! return code added to the return address, and the app `claim`s the outcome with its secret
//! and that code, and only then does the ceremony take effect. Both are needed because the
//! page's link can be sent to someone else: whoever starts a ceremony knows the secret, but the
//! return code reaches only the return address, which is on the device whose browser ran the
//! ceremony (a loopback port or the `aspen:` scheme), so a ceremony started by one person and
//! run by another is never claimed. Adding a passkey and re-verifying act on the sign-in that
//! started them, and are completed (in the page that runs them) or claimed (after a handoff) by
//! that sign-in alone.

use crate::CHACHA_RNG;
use crate::aspen_config::AspenConfig;
use crate::context::GlobalServerContext;
use crate::email::outbox::Factor;
use crate::ephemeral_token;
use crate::login::{self, Session};
use crate::t;
use crate::two_factor::{self, Caller, PasskeySummary};
use crate::{EventScope, PasskeyId, UserId, publish_event};
use aspen_schema::{passkey, user};
use aspen_wire::message_enum::server_event::ServerEvent;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use webauthn_rs::prelude::{
    AuthenticationResult, DiscoverableAuthentication, DiscoverableKey, Passkey,
    PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
    Url, Webauthn, WebauthnBuilder,
};

/// The most passkeys one account may hold.
pub const MAX_PASSKEYS: i64 = 50;

const CEREMONY_PREFIX: &str = "auth:ceremony";
/// Long enough to find a security key or a phone.
const CEREMONY_LIFETIME_SECONDS: i64 = 5 * 60;
/// How long a finished handoff waits for the app to claim it.
const CLAIM_LIFETIME_SECONDS: i64 = 2 * 60;
/// The longest passkey name kept.
pub const MAX_NAME_CHARS: usize = 64;

/// The package of the official Android app.
pub const OFFICIAL_ANDROID_PACKAGE: &str = "com.aspen_chat.client";

/// The SHA-256 fingerprints of the certificates the official Android app's releases are signed
/// with, which every deployment names in its `assetlinks.json`. None is listed: no release key
/// exists yet, and every debug build is signed with its builder's own key, which an operator
/// names in `[auth] android_apps`.
pub const OFFICIAL_ANDROID_FINGERPRINTS: &[&str] = &[];

/// An Android app that may use this deployment's passkeys itself, through Credential Manager,
/// rather than handing ceremonies to the system browser. Written `<package>=<fingerprint>`, the
/// fingerprint being the SHA-256 of the app's signing certificate in hex, with or without
/// colons, as `keytool -list -v` and `apksigner verify --print-certs` print it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidApp {
    pub package: String,
    pub fingerprint: [u8; 32],
}

impl AndroidApp {
    /// The origin Android's Credential Manager writes into `clientDataJSON` for this app
    /// (`android:apk-key-hash:` and the fingerprint in base64url), which ceremonies accept.
    pub fn origin(&self) -> String {
        format!(
            "android:apk-key-hash:{}",
            BASE64_URL_SAFE_NO_PAD.encode(self.fingerprint)
        )
    }

    /// The fingerprint as Digital Asset Links write it: upper-case hex pairs joined by colons.
    pub fn fingerprint_hex(&self) -> String {
        self.fingerprint
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

impl std::str::FromStr for AndroidApp {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (package, fingerprint) = text
            .split_once('=')
            .ok_or("is not <package>=<SHA-256 fingerprint>")?;
        let package = package.trim();
        // Android's rule: two or more segments, each a letter followed by letters, digits, and
        // underscores.
        let segments: Vec<&str> = package.split('.').collect();
        let valid_segment = |segment: &&str| {
            segment
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if segments.len() < 2 || !segments.iter().all(valid_segment) {
            return Err(format!("{package:?} is not an Android package name"));
        }
        let hex: String = fingerprint.trim().chars().filter(|c| *c != ':').collect();
        let fingerprint = data_encoding::HEXLOWER_PERMISSIVE
            .decode(hex.as_bytes())
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or("the fingerprint is not a SHA-256 digest in hex")?;
        Ok(Self {
            package: package.to_string(),
            fingerprint,
        })
    }
}

impl<'de> Deserialize<'de> for AndroidApp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Every Android app that may use this deployment's passkeys: the official app's releases and
/// those `[auth] android_apps` names, each once. None where passkeys cannot work.
pub fn android_apps(config: &AspenConfig) -> Vec<AndroidApp> {
    if config.auth.rp_id.is_none() {
        return Vec::new();
    }
    let mut apps: Vec<AndroidApp> = OFFICIAL_ANDROID_FINGERPRINTS
        .iter()
        .map(|fingerprint| {
            format!("{OFFICIAL_ANDROID_PACKAGE}={fingerprint}")
                .parse()
                .expect("the official fingerprints are SHA-256 digests in hex")
        })
        .collect();
    for app in &config.auth.android_apps {
        if !apps.contains(app) {
            apps.push(app.clone());
        }
    }
    apps
}

/// The WebAuthn user handle of `user`'s passkeys: the account's id, its 16 bytes in base64url,
/// as registration gives it (`start_passkey_registration`). Password managers know an
/// account's passkeys by it, so the Signals API names the account by it too.
pub fn user_handle(user: UserId) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(user.0.as_bytes())
}

/// The relying party, called `name` in passkey prompts, or `None` where passkeys cannot work
/// (`AuthConfig::rp_id`). Its origins are `public_url`, where every page that runs a ceremony
/// is (the web client's and the handoff page the apps open), and those of the Android apps
/// that run ceremonies themselves (`android_apps`).
pub fn relying_party(config: &AspenConfig, name: &str) -> crate::Result<Option<Webauthn>> {
    let Some(rp_id) = &config.auth.rp_id else {
        return Ok(None);
    };
    let not_a_url = |what: &str, e: url::ParseError| {
        crate::Error::Config(config::ConfigError::Message(format!(
            "{what} is not a URL: {e}"
        )))
    };
    let origin = Url::parse(&config.public_url)
        .map_err(|e| not_a_url(&format!("public_url {}", config.public_url), e))?;
    let mut builder = WebauthnBuilder::new(rp_id, &origin)?.rp_name(name);
    for app in android_apps(config) {
        let origin = app.origin();
        // An opaque URL, which webauthn-rs accepts only when `clientDataJSON` names it exactly.
        builder =
            builder.append_allowed_origin(&Url::parse(&origin).map_err(|e| not_a_url(&origin, e))?);
    }
    Ok(Some(builder.build()?))
}

/// The relying party for a ceremony, called what the deployment is called now. Building one
/// only parses `public_url`, which the server checked as it started.
fn relying_party_of(state: &GlobalServerContext) -> crate::Result<Webauthn> {
    relying_party(&state.config, state.settings().name())?.ok_or(crate::Error::PasskeysUnavailable)
}

/// What a ceremony is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Purpose {
    /// Sign in with a passkey, on its own or as the second factor of a password sign-in.
    SignIn,
    /// Add a passkey to the caller's account.
    Register,
    /// Prove again who the caller is, before a change to security settings.
    Reauthenticate,
}

/// Where the system browser returns once the ceremony is done, and the PKCE challenge the app
/// will answer when it claims the outcome.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Handoff {
    /// `BASE64URL(SHA256(code_verifier))`, as in RFC 7636's `S256` method.
    pub code_challenge: String,
    pub return_to: String,
}

pub struct StartRequest {
    pub purpose: Purpose,
    /// For `SignIn` as a second factor: the ticket `login::try_password` issued. The passkey must
    /// then be the ticket's user's.
    pub ticket: Option<String>,
    /// For `Register`: what to call the passkey.
    pub name: Option<String>,
    pub handoff: Option<Handoff>,
}

pub struct Started {
    pub id: String,
    /// `{"publicKey": …}` for `navigator.credentials.create` (register) or `.get` (otherwise),
    /// with binary fields in base64url.
    pub options: serde_json::Value,
    pub expires_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
enum Pending {
    SignIn {
        state: DiscoverableAuthentication,
        /// For a second factor: the waiting sign-in, by its key rather than its ticket.
        ticket: Option<login::TicketKey>,
    },
    Register {
        user: UserId,
        /// `login::sign_in_id` of the sign-in that started it, the only one that may finish it
        /// and the one the ceremony acts on. The sign-in's tokens themselves are never kept here.
        starter: String,
        name: String,
        state: PasskeyRegistration,
    },
    Reauthenticate {
        user: UserId,
        /// As for `Register`.
        starter: String,
        state: PasskeyAuthentication,
    },
}

impl Pending {
    fn starter(&self) -> Option<&str> {
        match self {
            Pending::SignIn { .. } => None,
            Pending::Register { starter, .. } | Pending::Reauthenticate { starter, .. } => {
                Some(starter)
            }
        }
    }
}

/// A ceremony whose credential verified, and the effect it is to have. A handed-off ceremony
/// keeps it until it is claimed, so nothing happens for a ceremony that is never claimed.
#[derive(Serialize, Deserialize)]
enum Verified {
    SignedIn {
        user: UserId,
        ticket: Option<login::TicketKey>,
    },
    Registered {
        user: UserId,
        starter: String,
        name: String,
        key: Box<Passkey>,
    },
    Reauthenticated {
        user: UserId,
        starter: String,
    },
}

impl Verified {
    fn starter(&self) -> Option<&str> {
        match self {
            Verified::SignedIn { .. } => None,
            Verified::Registered { starter, .. } | Verified::Reauthenticated { starter, .. } => {
                Some(starter)
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Ceremony {
    purpose: Purpose,
    options: serde_json::Value,
    handoff: Option<Handoff>,
    pending: Option<Pending>,
    outcome: Option<Verified>,
    /// For a completed handoff: the SHA-256 of the return code added to the return address,
    /// which the claim must present.
    return_code: Option<String>,
}

/// A finished ceremony, as its starter receives it.
pub enum CeremonyResult {
    SignedIn(Session),
    PasskeyAdded {
        passkey: PasskeySummary,
        /// Set when this passkey turned two-factor sign-in on.
        recovery_codes: Option<Vec<String>>,
    },
    Reauthenticated {
        verified_until: DateTime<Utc>,
    },
}

pub enum Completion {
    Done(CeremonyResult),
    /// A handed-off ceremony: the page sends the browser here, and the app claims the result.
    HandedOff {
        return_to: String,
    },
}

/// A ceremony as the handoff page needs it.
pub struct Description {
    pub purpose: Purpose,
    pub options: serde_json::Value,
    pub return_to: Option<String>,
}

fn new_ceremony_id() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(CHACHA_RNG.with(|rng| rng.borrow_mut().random::<[u8; 32]>()))
}

fn rejected(e: impl std::fmt::Display) -> crate::Error {
    crate::Error::PasskeyRejected(e.to_string())
}

/// Checks where a handoff may send the browser back to: a loopback address with a port (the
/// desktop app's one-shot listener, RFC 8252 §7.3) or the `aspen:` scheme (the mobile apps).
/// Both reach only the device whose browser ran the ceremony, which the return code relies on.
/// No web page is accepted: the web client runs ceremonies in its own page, and a page that
/// forwarded its query anywhere would hand the code on.
pub fn validate_return_to(return_to: &str) -> crate::Result<Url> {
    let invalid = || crate::Error::Validation(t!("invalidReturnTo"));
    let url = Url::parse(return_to).map_err(|_| invalid())?;
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    let loopback_host = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain == "localhost",
        None => false,
    };
    let loopback = url.scheme() == "http" && url.port().is_some() && loopback_host;
    let app_scheme = url.scheme() == "aspen";
    if loopback || app_scheme {
        Ok(url)
    } else {
        Err(invalid())
    }
}

/// Checks a PKCE `S256` challenge: 32 bytes in base64url.
pub fn validate_code_challenge(challenge: &str) -> crate::Result<()> {
    let decoded = BASE64_URL_SAFE_NO_PAD
        .decode(challenge)
        .map_err(|_| crate::Error::Validation(t!("invalidCodeChallenge")))?;
    if decoded.len() != 32 {
        return Err(crate::Error::Validation(t!("invalidCodeChallenge")));
    }
    Ok(())
}

fn passkey_name(requested: Option<String>) -> crate::Result<String> {
    let name = requested.map(|n| n.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Ok(t!("passkeyDefaultName").into_owned());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(crate::Error::Validation(t!(
            "passkeyNameTooLong",
            max = MAX_NAME_CHARS
        )));
    }
    Ok(name)
}

/// Starts a ceremony. `caller` is the session the request carried, if any; adding a passkey and
/// re-verifying need one, and adding one needs a recent verification too.
pub async fn start(
    state: &GlobalServerContext,
    caller: Option<&Caller>,
    request: StartRequest,
) -> crate::Result<Started> {
    let webauthn = relying_party_of(state)?;
    if let Some(handoff) = &request.handoff {
        validate_return_to(&handoff.return_to)?;
        validate_code_challenge(&handoff.code_challenge)?;
    }
    let mut conn = state.connection_pool.get().await?;
    let (options, pending) = match request.purpose {
        Purpose::SignIn => {
            let ticket = request.ticket.as_deref().map(login::TicketKey::of);
            if let Some(ticket) = &ticket
                && login::ticket_user(state, ticket).await?.is_none()
            {
                return Err(crate::Error::InvalidTicket);
            }
            let (mut challenge, auth_state) = webauthn.start_discoverable_authentication()?;
            // The library asks for conditional mediation (autofill); Aspen shows the passkey
            // prompt when the user presses the button instead.
            challenge.mediation = None;
            (
                serde_json::to_value(&challenge)?,
                Pending::SignIn {
                    state: auth_state,
                    ticket,
                },
            )
        }
        Purpose::Register => {
            let caller = caller.ok_or(crate::Error::Unauthenticated)?;
            caller.ensure_recently_verified(&state.config.auth)?;
            let name = passkey_name(request.name)?;
            let (user_name, display_name): (String, Option<String>) = user::table
                .select((user::name, user::display_name))
                .filter(user::id.eq(caller.user))
                .first(&mut conn)
                .await?;
            let existing: Vec<_> = credentials(&mut conn, caller.user)
                .await?
                .into_iter()
                .map(|(_, key)| key.cred_id().clone())
                .collect();
            if existing.len() as i64 >= MAX_PASSKEYS {
                return Err(crate::Error::Validation(t!(
                    "passkeyLimit",
                    max = MAX_PASSKEYS
                )));
            }
            let (challenge, registration) = webauthn.start_passkey_registration(
                caller.user.0,
                &user_name,
                display_name.as_deref().unwrap_or(&user_name),
                Some(existing),
            )?;
            let mut options = serde_json::to_value(&challenge)?;
            require_discoverable(&mut options);
            (
                options,
                Pending::Register {
                    user: caller.user,
                    starter: caller.sign_in(),
                    name,
                    state: registration,
                },
            )
        }
        Purpose::Reauthenticate => {
            let caller = caller.ok_or(crate::Error::Unauthenticated)?;
            let keys: Vec<Passkey> = credentials(&mut conn, caller.user)
                .await?
                .into_iter()
                .map(|(_, key)| key)
                .collect();
            if keys.is_empty() {
                return Err(crate::Error::Validation(t!("noPasskeys")));
            }
            let (challenge, auth_state) = webauthn.start_passkey_authentication(&keys)?;
            (
                serde_json::to_value(&challenge)?,
                Pending::Reauthenticate {
                    user: caller.user,
                    starter: caller.sign_in(),
                    state: auth_state,
                },
            )
        }
    };
    let id = new_ceremony_id();
    let ceremony = Ceremony {
        purpose: request.purpose,
        options: options.clone(),
        handoff: request.handoff,
        pending: Some(pending),
        outcome: None,
        return_code: None,
    };
    ephemeral_token::put_token(
        state,
        CEREMONY_PREFIX,
        &id,
        &ceremony,
        CEREMONY_LIFETIME_SECONDS,
    )
    .await?;
    Ok(Started {
        id,
        options,
        expires_at: Utc::now() + chrono::Duration::seconds(CEREMONY_LIFETIME_SECONDS),
    })
}

/// Makes the credential discoverable, so it can sign its user in without a username. The
/// library leaves that to the authenticator; Aspen's sign-in depends on it.
fn require_discoverable(options: &mut serde_json::Value) {
    if let Some(selection) = options
        .get_mut("publicKey")
        .and_then(|public_key| public_key.get_mut("authenticatorSelection"))
        .and_then(serde_json::Value::as_object_mut)
    {
        selection.insert("residentKey".into(), "required".into());
        selection.insert("requireResidentKey".into(), true.into());
    }
}

/// The options of a handed-off ceremony still waiting for its authenticator, for the handoff
/// page. A ceremony that was not handed off is run by the page that started it, never by the
/// handoff page, so it reads as unknown here.
pub async fn describe(state: &GlobalServerContext, id: &str) -> crate::Result<Description> {
    let ceremony: Ceremony = ephemeral_token::get_token(state, CEREMONY_PREFIX, id, false)
        .await?
        .filter(|ceremony: &Ceremony| ceremony.pending.is_some())
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    let handoff = ceremony
        .handoff
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    Ok(Description {
        purpose: ceremony.purpose,
        options: ceremony.options,
        return_to: Some(handoff.return_to),
    })
}

/// Refuses anyone but the sign-in that started a ceremony which acts on it.
fn ensure_starter(starter: Option<&str>, caller: Option<&Caller>) -> crate::Result<()> {
    match starter {
        None => Ok(()),
        Some(starter) if caller.is_some_and(|caller| caller.sign_in() == starter) => Ok(()),
        Some(_) => Err(crate::Error::Forbidden(t!("passkeyCeremonyNotYours"))),
    }
}

/// A secret's SHA-256 in base64url: the form a PKCE `S256` challenge takes (RFC 7636), and that
/// return codes are kept and compared in.
pub fn digest(secret: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(secret.as_bytes()))
}

/// Checks what the authenticator returned. A ceremony is completed at most once: it is taken
/// from Valkey before anything is checked. One that was not handed off takes effect at once,
/// for `caller`, who must be the sign-in that started it when it acts on one; a handed-off one
/// waits for its claim.
pub async fn complete(
    state: &GlobalServerContext,
    id: &str,
    caller: Option<&Caller>,
    credential: serde_json::Value,
) -> crate::Result<Completion> {
    let webauthn = relying_party_of(state)?;
    let mut ceremony: Ceremony = ephemeral_token::get_token(state, CEREMONY_PREFIX, id, true)
        .await?
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    let pending = ceremony
        .pending
        .take()
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    if ceremony.handoff.is_none() {
        ensure_starter(pending.starter(), caller)?;
    }
    let mut conn = state.connection_pool.get().await?;
    let verified = match pending {
        Pending::SignIn {
            state: auth_state,
            ticket,
        } => {
            let credential: PublicKeyCredential =
                serde_json::from_value(credential).map_err(rejected)?;
            let (user_uuid, _) = webauthn
                .identify_discoverable_authentication(&credential)
                .map_err(rejected)?;
            let user_id = UserId(user_uuid);
            let stored = credentials(&mut conn, user_id).await?;
            // Told apart before anything else, so that only a credential no account holds is
            // reported unknown, never one of another account's than the ticket's: the client
            // has the browser forget what is reported unknown.
            let raw_id = credential.get_credential_id();
            if !stored
                .iter()
                .any(|(_, key)| AsRef::<[u8]>::as_ref(key.cred_id()) == raw_id)
            {
                return Err(crate::Error::PasskeyUnknown);
            }
            if let Some(ticket) = &ticket
                && login::ticket_user(state, ticket).await? != Some(user_id)
            {
                return Err(crate::Error::PasskeyRejected(
                    "the passkey belongs to another account".to_string(),
                ));
            }
            let keys: Vec<DiscoverableKey> = stored.iter().map(|(_, key)| key.into()).collect();
            let result = webauthn
                .finish_discoverable_authentication(&credential, auth_state, &keys)
                .map_err(rejected)?;
            record_use(&mut conn, stored, &result).await?;
            Verified::SignedIn {
                user: user_id,
                ticket,
            }
        }
        Pending::Register {
            user,
            starter,
            name,
            state: registration,
        } => {
            let credential: RegisterPublicKeyCredential =
                serde_json::from_value(credential).map_err(rejected)?;
            let key = webauthn
                .finish_passkey_registration(&credential, &registration)
                .map_err(rejected)?;
            Verified::Registered {
                user,
                starter,
                name,
                key: Box::new(key),
            }
        }
        Pending::Reauthenticate {
            user,
            starter,
            state: auth_state,
        } => {
            let credential: PublicKeyCredential =
                serde_json::from_value(credential).map_err(rejected)?;
            let result = webauthn
                .finish_passkey_authentication(&credential, &auth_state)
                .map_err(rejected)?;
            let stored = credentials(&mut conn, user).await?;
            record_use(&mut conn, stored, &result).await?;
            Verified::Reauthenticated { user, starter }
        }
    };
    drop(conn);
    match ceremony.handoff.clone() {
        Some(handoff) => {
            let mut return_to = Url::parse(&handoff.return_to)
                .map_err(|_| crate::Error::Validation(t!("invalidReturnTo")))?;
            let return_code = new_ceremony_id();
            return_to
                .query_pairs_mut()
                .append_pair("ceremony", id)
                .append_pair("outcome", "done")
                .append_pair("code", &return_code);
            ceremony.outcome = Some(verified);
            ceremony.return_code = Some(digest(&return_code));
            ephemeral_token::put_token(
                state,
                CEREMONY_PREFIX,
                id,
                &ceremony,
                CLAIM_LIFETIME_SECONDS,
            )
            .await?;
            Ok(Completion::HandedOff {
                return_to: return_to.to_string(),
            })
        }
        None => Ok(Completion::Done(take_effect(state, verified).await?)),
    }
}

/// Takes the outcome of a handed-off ceremony and gives it effect. `code_verifier` must be the
/// secret whose SHA-256 the app gave when it started the ceremony, `return_code` the code the
/// browser brought back to the return address, and `caller` the sign-in that started it when
/// the ceremony acts on one.
pub async fn claim(
    state: &GlobalServerContext,
    id: &str,
    caller: Option<&Caller>,
    code_verifier: &str,
    return_code: Option<&str>,
) -> crate::Result<CeremonyResult> {
    let not_found = || crate::Error::Diesel(diesel::result::Error::NotFound);
    let return_code = return_code.ok_or(crate::Error::Validation(t!("passkeyClaimNeedsCode")))?;
    let ceremony: Ceremony = ephemeral_token::get_token(state, CEREMONY_PREFIX, id, false)
        .await?
        .ok_or_else(not_found)?;
    let (Some(handoff), Some(verified), Some(expected_code)) =
        (&ceremony.handoff, &ceremony.outcome, &ceremony.return_code)
    else {
        return Err(not_found());
    };
    let verifier_matches = digest(code_verifier)
        .as_bytes()
        .ct_eq(handoff.code_challenge.as_bytes());
    let code_matches = digest(return_code)
        .as_bytes()
        .ct_eq(expected_code.as_bytes());
    if !bool::from(verifier_matches & code_matches) {
        return Err(crate::Error::VerificationFailed);
    }
    ensure_starter(verified.starter(), caller)?;
    let taken: Ceremony = ephemeral_token::get_token(state, CEREMONY_PREFIX, id, true)
        .await?
        .ok_or_else(not_found)?;
    take_effect(state, taken.outcome.ok_or_else(not_found)?).await
}

/// Carries out what a verified ceremony was for.
async fn take_effect(
    state: &GlobalServerContext,
    verified: Verified,
) -> crate::Result<CeremonyResult> {
    let mut conn = state.connection_pool.get().await?;
    Ok(match verified {
        Verified::SignedIn { user, ticket } => CeremonyResult::SignedIn(match ticket {
            Some(ticket) => {
                drop(conn);
                login::finish_ticket(state, &ticket, Some(user))
                    .await?
                    .ok_or(crate::Error::InvalidTicket)?
            }
            None => {
                login::issue_session(state, &mut conn, user, login::SignInMethod::Passkey, false)
                    .await?
            }
        }),
        Verified::Registered {
            user: user_id,
            starter,
            name,
            key,
        } => {
            let (passkey, recovery_codes) = conn
                .transaction(|conn| {
                    async move {
                        // The account's row is held so two ceremonies finishing at once cannot
                        // both pass the count.
                        user::table
                            .select(user::id)
                            .filter(user::id.eq(user_id))
                            .for_no_key_update()
                            .first::<UserId>(conn)
                            .await?;
                        let held: i64 = passkey::table
                            .filter(passkey::user.eq(user_id))
                            .count()
                            .get_result(conn)
                            .await?;
                        if held >= MAX_PASSKEYS {
                            return Err(crate::Error::Validation(t!(
                                "passkeyLimit",
                                max = MAX_PASSKEYS
                            )));
                        }
                        let first = !two_factor::methods(conn, user_id).await?.any_factor();
                        let summary = PasskeySummary {
                            id: PasskeyId::new(),
                            credential_id: AsRef::<[u8]>::as_ref(key.cred_id()).to_vec(),
                            name,
                            created_at: Utc::now(),
                            last_used_at: None,
                        };
                        diesel::insert_into(passkey::table)
                            .values((
                                passkey::id.eq(summary.id),
                                passkey::user.eq(user_id),
                                passkey::credential_id.eq(key.cred_id().as_ref()),
                                passkey::credential.eq(serde_json::to_value(&key)?),
                                passkey::name.eq(&summary.name),
                                passkey::created_at.eq(summary.created_at),
                            ))
                            .execute(conn)
                            .await?;
                        let factor = Factor::Passkey {
                            name: summary.name.clone(),
                        };
                        let codes =
                            two_factor::factor_added(state, conn, user_id, &starter, first, factor)
                                .await?;
                        announce(state, conn, user_id).await?;
                        crate::Result::Ok((summary, codes))
                    }
                    .scope_boxed()
                })
                .await?;
            CeremonyResult::PasskeyAdded {
                passkey,
                recovery_codes,
            }
        }
        Verified::Reauthenticated { user, starter } => CeremonyResult::Reauthenticated {
            verified_until: two_factor::mark_verified(
                &mut conn,
                user,
                &starter,
                &state.config.auth,
            )
            .await?,
        },
    })
}

/// A user's stored credentials. A deleted user has none.
async fn credentials(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<Vec<(PasskeyId, Passkey)>> {
    let rows: Vec<(PasskeyId, serde_json::Value)> = passkey::table
        .inner_join(user::table)
        .select((passkey::id, passkey::credential))
        .filter(passkey::user.eq(user_id))
        .filter(user::deleted_at.is_null())
        .load(conn)
        .await?;
    rows.into_iter()
        .map(|(id, credential)| Ok((id, serde_json::from_value(credential)?)))
        .collect()
}

/// Records that the credential `result` names was used, keeping its signature counter current
/// so a cloned authenticator can be told apart from the original.
async fn record_use(
    conn: &mut AsyncPgConnection,
    stored: Vec<(PasskeyId, Passkey)>,
    result: &AuthenticationResult,
) -> crate::Result<()> {
    for (id, mut key) in stored {
        let Some(changed) = key.update_credential(result) else {
            continue;
        };
        let target = passkey::table.filter(passkey::id.eq(id));
        if changed {
            diesel::update(target)
                .set((
                    passkey::last_used_at.eq(diesel::dsl::now),
                    passkey::credential.eq(serde_json::to_value(&key)?),
                ))
                .execute(conn)
                .await?;
        } else {
            diesel::update(target)
                .set(passkey::last_used_at.eq(diesel::dsl::now))
                .execute(conn)
                .await?;
        }
    }
    Ok(())
}

/// The columns a `PasskeySummary` is read from.
type SummaryRow = (
    PasskeyId,
    Vec<u8>,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

fn summary((id, credential_id, name, created_at, last_used_at): SummaryRow) -> PasskeySummary {
    PasskeySummary {
        id,
        credential_id,
        name,
        created_at,
        last_used_at,
    }
}

pub async fn list(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<Vec<PasskeySummary>> {
    let rows: Vec<SummaryRow> = passkey::table
        .select((
            passkey::id,
            passkey::credential_id,
            passkey::name,
            passkey::created_at,
            passkey::last_used_at,
        ))
        .filter(passkey::user.eq(user_id))
        .order(passkey::created_at.asc())
        .load(conn)
        .await?;
    Ok(rows.into_iter().map(summary).collect())
}

/// Renames one of the caller's passkeys, as a merge patch's `name` asks: absent leaves it,
/// `null` or blank gives it the generic name a passkey added without one has.
pub async fn rename(
    state: &GlobalServerContext,
    caller: &Caller,
    id: PasskeyId,
    name: Option<Option<String>>,
) -> crate::Result<PasskeySummary> {
    let columns = (
        passkey::id,
        passkey::credential_id,
        passkey::name,
        passkey::created_at,
        passkey::last_used_at,
    );
    let owned = passkey::table
        .filter(passkey::id.eq(id))
        .filter(passkey::user.eq(caller.user));
    let mut conn = state.connection_pool.get().await?;
    let Some(name) = name else {
        let row = owned
            .select(columns)
            .get_result::<SummaryRow>(&mut conn)
            .await?;
        return Ok(summary(row));
    };
    let name = passkey_name(name)?;
    let user_id = caller.user;
    let row = conn
        .transaction(|conn| {
            async move {
                let row = diesel::update(owned)
                    .set(passkey::name.eq(name))
                    .returning(columns)
                    .get_result::<SummaryRow>(conn)
                    .await?;
                announce(state, conn, user_id).await?;
                crate::Result::Ok(row)
            }
            .scope_boxed()
        })
        .await?;
    Ok(summary(row))
}

/// Tells the user's other devices that their passkeys changed, for whichever shows them to
/// read them again. Published inside the transaction that changes them.
async fn announce(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<()> {
    publish_event(
        state,
        conn,
        EventScope::User(user),
        &ServerEvent::PasskeysChanged { user },
    )
    .await
}

/// Removes one of the caller's passkeys.
pub async fn remove(
    state: &GlobalServerContext,
    caller: &Caller,
    id: PasskeyId,
) -> crate::Result<()> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let user_id = caller.user;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let name: String = diesel::delete(
                passkey::table
                    .filter(passkey::id.eq(id))
                    .filter(passkey::user.eq(user_id)),
            )
            .returning(passkey::name)
            .get_result(conn)
            .await?;
            if !crate::identity_provider::has_way_in(conn, user_id).await? {
                return Err(crate::Error::LastSignInMethod);
            }
            two_factor::factor_removed(state, conn, user_id, Factor::Passkey { name }).await?;
            announce(state, conn, user_id).await
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_to_accepts_loopback_listeners_and_the_app_scheme_alone() {
        for ok in [
            "http://127.0.0.1:53817/passkey",
            "http://[::1]:53817/passkey",
            "http://localhost:53817/",
            "aspen://auth/passkey",
        ] {
            assert!(validate_return_to(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://127.0.0.1/passkey",
            "https://127.0.0.1:53817/passkey",
            "http://evil.example:53817/",
            "https://evil.example/",
            "javascript:alert(1)",
            "http://user@127.0.0.1:53817/",
            "aspen://auth/passkey#x",
            "not a url",
            "https://chat.example.org/login",
            "http://chat.example.org/login",
        ] {
            assert!(validate_return_to(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn code_challenges_are_sha256_digests() {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(b"verifier"));
        assert!(validate_code_challenge(&challenge).is_ok());
        assert!(validate_code_challenge("short").is_err());
        assert!(validate_code_challenge("not base64url!").is_err());
    }

    #[test]
    fn android_apps_are_a_package_and_a_certificate_digest() {
        let hex = ["0a"; 32].join(":");
        let app: AndroidApp = format!(" com.aspen_chat.client = {hex} ").parse().unwrap();
        assert_eq!(app.package, "com.aspen_chat.client");
        assert_eq!(app.fingerprint, [0x0a; 32]);
        assert_eq!(app.fingerprint_hex(), ["0A"; 32].join(":"));
        assert_eq!(
            app.origin(),
            format!(
                "android:apk-key-hash:{}",
                BASE64_URL_SAFE_NO_PAD.encode([0x0a; 32])
            )
        );
        let bare: AndroidApp = format!("a.b={}", "0A".repeat(32)).parse().unwrap();
        assert_eq!(bare.fingerprint, [0x0a; 32]);
        for bad in [
            format!("client={hex}"),
            format!("com.1aspen.client={hex}"),
            format!("com..client={hex}"),
            "com.aspen_chat.client=0A:0B".to_string(),
            "com.aspen_chat.client".to_string(),
            format!("com.aspen_chat.client={}", "zz".repeat(32)),
        ] {
            assert!(bad.parse::<AndroidApp>().is_err(), "{bad}");
        }
        for fingerprint in OFFICIAL_ANDROID_FINGERPRINTS {
            assert!(
                format!("{OFFICIAL_ANDROID_PACKAGE}={fingerprint}")
                    .parse::<AndroidApp>()
                    .is_ok()
            );
        }
    }

    /// The user handle the Signals API names an account by is the one its passkeys hold.
    #[test]
    fn the_user_handle_is_the_one_registration_gives() {
        let origin = Url::parse("https://chat.example.org").unwrap();
        let webauthn = WebauthnBuilder::new("chat.example.org", &origin)
            .unwrap()
            .build()
            .unwrap();
        let user = UserId::new();
        let (challenge, _) = webauthn
            .start_passkey_registration(user.0, "kate", "Kate", None)
            .unwrap();
        let options = serde_json::to_value(&challenge).unwrap();
        assert_eq!(options["publicKey"]["user"]["id"], user_handle(user));
    }

    #[test]
    fn registration_options_require_a_discoverable_credential() {
        let mut options = serde_json::json!({
            "publicKey": {"authenticatorSelection": {"residentKey": "discouraged", "requireResidentKey": false}}
        });
        require_discoverable(&mut options);
        assert_eq!(
            options["publicKey"]["authenticatorSelection"]["residentKey"],
            "required"
        );
        assert_eq!(
            options["publicKey"]["authenticatorSelection"]["requireResidentKey"],
            true
        );
    }
}
