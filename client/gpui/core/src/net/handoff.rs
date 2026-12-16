//! Handing a passkey ceremony or an identity provider's sign-in to the system browser, and what
//! comes back: the TypeScript client's `PasskeyHandoff` (`packages/protocol/src/passkeys.ts`) and
//! the desktop app's loopback listener (`passkeyHandoff.ts`). The browser is sent to the server's
//! `/auth/passkey` page, or to the provider, and returns to an address of this device's
//! ([`Loopback`]) naming what it finished, with a one-time code that is claimed together with a
//! PKCE verifier which never leaves the app (`pkce_pair`).

use base64::Engine;
use futures::future::LocalBoxFuture;
use sha2::{Digest, Sha256};

/// The path every return address of a hand-off has, as the desktop app's listener answers it.
pub const RETURN_PATH: &str = "/passkey";

/// How long the browser has to come back before the hand-off counts as abandoned.
pub const HANDOFF_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// A PKCE pair (RFC 7636, `S256`): the verifier the app keeps, and the challenge the server is
/// given, `BASE64URL(SHA256(verifier))`. The verifier is 32 random bytes from the system, as the
/// TypeScript client's `pkcePair` draws them.
pub fn pkce_pair() -> (String, String) {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).expect("the system gives random bytes");
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret);
    let challenge = pkce_challenge(&verifier);
    (verifier, challenge)
}

/// The `S256` challenge of `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The address of the server's hand-off page for one ceremony.
pub fn handoff_page_url(base_url: &str, ceremony: &str) -> String {
    let ceremony: String =
        percent_encoding::utf8_percent_encode(ceremony, crate::safe_url::URI_COMPONENT).collect();
    format!("{base_url}/auth/passkey#ceremony={ceremony}")
}

/// Whether a passkey's relying party `rp_id` may be used by a page at `hostname`: the host itself
/// or a domain it is under, as a browser holds a page to it. The TypeScript client's `rpIdFits`.
pub fn rp_id_fits(rp_id: &str, hostname: &str) -> bool {
    !rp_id.is_empty()
        && (hostname == rp_id
            || hostname
                .strip_suffix(rp_id)
                .is_some_and(|under| under.ends_with('.')))
}

/// How the browser came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffOutcome {
    Done,
    Cancelled,
}

/// What the browser brought back to a return address: the ceremony or flow it finished, how, and
/// the code to claim it with when done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffReturn {
    pub ceremony: String,
    pub outcome: HandoffOutcome,
    pub code: Option<String>,
}

/// Reads a return from the browser, `url` being what it asked of the return address. An identity
/// provider's flow comes back with its `flow` and `code` alone, read as a finished ceremony named
/// by the flow; a passkey page's with `ceremony`, `outcome`, and, when done, `code`. `None` for
/// anything else, which is refused. The TypeScript client's `parseHandoffReturn`.
pub fn parse_handoff_return(url: &url::Url) -> Option<HandoffReturn> {
    if url.path() != RETURN_PATH {
        return None;
    }
    let value = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let ceremony = value("ceremony");
    if let (Some(flow), Some(code), None) = (value("flow"), value("code"), &ceremony) {
        return Some(HandoffReturn {
            ceremony: flow,
            outcome: HandoffOutcome::Done,
            code: Some(code),
        });
    }
    let outcome = match value("outcome")?.as_str() {
        "done" => HandoffOutcome::Done,
        "cancelled" => HandoffOutcome::Cancelled,
        _ => return None,
    };
    Some(HandoffReturn {
        ceremony: ceremony?,
        outcome,
        code: value("code"),
    })
}

/// Where the browser returns to: a one-shot listener on this device's loopback interface
/// (RFC 8252 §7.3), as the desktop app's.
pub trait Loopback {
    /// Starts listening, on a port of the system's choosing.
    fn listen(&self) -> LocalBoxFuture<'static, Result<Box<dyn Listening>, String>>;
}

/// A return address being listened on.
pub trait Listening {
    /// The address to give the server: `http://127.0.0.1:{port}/passkey`.
    fn return_to(&self) -> String;

    /// Waits for the browser to return naming `expected`, the ceremony or flow it was sent to,
    /// answering every other request not found, so a page or process that finds the port cannot
    /// settle the hand-off first. The tab that returns is sent to `done_page` with how it ended
    /// (`{done_page}#finished={outcome}`, the server's passkey page). `None` when nothing
    /// returned within [`HANDOFF_TIMEOUT`]. Dropping the future stops listening.
    fn wait(
        self: Box<Self>,
        expected: String,
        done_page: String,
    ) -> LocalBoxFuture<'static, Option<HandoffReturn>>;
}

/// Opens a page in the system browser, never the app's own.
pub type OpenBrowser = std::rc::Rc<dyn Fn(&str)>;

/// The authenticators of the browser a page runs in, for a page served under the relying party
/// that runs ceremonies itself (the TypeScript client's `runInPage`), as the web build is.
pub trait Authenticator {
    /// The host the page is served at, which a relying party must be or be a parent of
    /// ([`rp_id_fits`]) for the page to run its ceremonies.
    fn hostname(&self) -> String;

    /// Asks the browser for a credential with the ceremony's `publicKey` options as the
    /// deployment gave them (every binary field in base64url): `navigator.credentials.create`
    /// to register, `get` otherwise. The credential as the JSON the deployment reads;
    /// `Ok(None)` when the person dismissed the prompt or it lapsed, which a browser does not
    /// tell apart from there being no passkey for the page; `Err` with what the browser said
    /// for any other refusal.
    fn run(
        &self,
        purpose: aspen_client_api::PasskeyPurpose,
        public_key: serde_json::Value,
    ) -> LocalBoxFuture<'static, Result<Option<serde_json::Map<String, serde_json::Value>>, String>>;
}

/// An identity provider's flow a web build's tab sent itself to, kept in the tab's storage
/// until the browser comes back to `/sign-in/provider` (the TypeScript client's `StartedFlow`,
/// in its shape and under its key): the verifier never leaves the tab, and the page the person
/// was on is where they land.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedFlow {
    pub verifier: String,
    pub purpose: aspen_client_api::IdentityProviderPurpose,
    pub provider_name: String,
    /// The path, query, and fragment the tab was at when the flow started.
    pub return_path: String,
    /// Milliseconds since the epoch, by the device's clock, for dropping flows long abandoned.
    pub started_at: i64,
}

/// Where a started flow is kept, by its id after it (`FLOW_KEY`).
pub const FLOW_KEY: &str = "aspen.identityProviderFlow.";

/// How long a started flow is worth keeping: the server keeps a flow ten minutes, and its
/// outcome five more for the claim (`FLOW_KEPT_MS`).
pub const FLOW_KEPT_MS: i64 = 15 * 60 * 1000;

/// A tab's own storage (`sessionStorage`), which also lists what it holds.
pub trait TabStorage: super::Storage {
    fn keys(&self) -> Vec<String>;
}

/// Keeps `flow`, started with the id `id`, for the return page, dropping any this tab
/// abandoned at their provider long enough ago that the server has forgotten them too
/// (`keepFlow`). `false` when the storage would not keep it, so the flow could not be claimed on
/// return.
pub fn keep_flow(storage: &dyn TabStorage, id: &str, flow: &StartedFlow) -> bool {
    for key in storage.keys() {
        if !key.starts_with(FLOW_KEY) {
            continue;
        }
        let kept = storage
            .get(&key)
            .and_then(|text| serde_json::from_str::<StartedFlow>(&text).ok());
        if kept.is_none_or(|kept| flow.started_at - kept.started_at > FLOW_KEPT_MS) {
            storage.remove(&key);
        }
    }
    let key = format!("{FLOW_KEY}{id}");
    let text = serde_json::to_string(flow).expect("a flow is written as JSON");
    storage.set(&key, &text);
    storage.get(&key).as_deref() == Some(text.as_str())
}

/// Takes the flow this tab started with the id `id`, once (`takeFlow`): `None` when it started
/// elsewhere, was taken already, or is unreadable.
pub fn take_flow(storage: &dyn super::Storage, id: &str) -> Option<StartedFlow> {
    let key = format!("{FLOW_KEY}{id}");
    let text = storage.get(&key);
    storage.remove(&key);
    serde_json::from_str(&text?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_rfc_7636s() {
        // RFC 7636 Appendix B.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (verifier, challenge) = pkce_pair();
        assert_eq!(verifier.len(), 43);
        assert_eq!(pkce_challenge(&verifier), challenge);
        assert_ne!(pkce_pair().0, verifier);
    }

    #[test]
    fn a_relying_party_fits_its_host_and_hosts_under_it() {
        assert!(rp_id_fits("chat.example.org", "chat.example.org"));
        assert!(rp_id_fits("example.org", "chat.example.org"));
        assert!(!rp_id_fits("example.org", "badexample.org"));
        assert!(!rp_id_fits("chat.example.org", "example.org"));
        assert!(!rp_id_fits("", "example.org"));
    }

    #[test]
    fn returns_are_read_as_the_typescript_client_reads_them() {
        let read = |text: &str| parse_handoff_return(&url::Url::parse(text).unwrap());
        assert_eq!(
            read("http://127.0.0.1:4000/passkey?ceremony=c1&outcome=done&code=x"),
            Some(HandoffReturn {
                ceremony: "c1".into(),
                outcome: HandoffOutcome::Done,
                code: Some("x".into()),
            })
        );
        assert_eq!(
            read("http://127.0.0.1:4000/passkey?ceremony=c1&outcome=cancelled"),
            Some(HandoffReturn {
                ceremony: "c1".into(),
                outcome: HandoffOutcome::Cancelled,
                code: None,
            })
        );
        assert_eq!(
            read("http://127.0.0.1:4000/passkey?flow=f1&code=y"),
            Some(HandoffReturn {
                ceremony: "f1".into(),
                outcome: HandoffOutcome::Done,
                code: Some("y".into()),
            })
        );
        assert_eq!(
            read("http://127.0.0.1:4000/passkey?ceremony=c1&outcome=maybe"),
            None
        );
        assert_eq!(
            read("http://127.0.0.1:4000/other?ceremony=c1&outcome=done"),
            None
        );
        assert_eq!(read("http://127.0.0.1:4000/passkey?outcome=done"), None);
    }

    #[test]
    fn the_page_names_its_ceremony_in_the_fragment() {
        assert_eq!(
            handoff_page_url("https://chat.example.org", "a b"),
            "https://chat.example.org/auth/passkey#ceremony=a%20b"
        );
    }
}
