//! How a passkey ceremony or an identity provider's sign-in reaches the browser on this build.
//! Natively both are handed to the system browser, never a browser of the app's own, which
//! returns to a loopback listener (`core::net`'s `run_passkey_handoff` and
//! `run_provider_handoff`). The web build's page is a browser already: it runs a ceremony against
//! the browser's own authenticators where it is served under the deployment's relying party
//! (`run_passkey_in_page`), and sends its own tab to a provider, which the deployment sends back
//! to the page's `/sign-in/provider` ([`crate::provider_return`]). The TypeScript client's
//! `passkeyTransport` and `providerHandoff`.

use aspen_client_api::{AuthMethods, DeploymentProfile, IdentityProviderPurpose};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    Client, Error, OpenBrowser, PasskeyOutcome, PasskeyRequest, ProviderOutcome,
};
use aspen_client_io::Io;
use aspen_wire::IdentityProviderId;
use gpui_kit::{App, AsyncApp, Global};
use std::rc::Rc;

/// Where pages are opened instead of the system browser, which a driver sets to follow a
/// hand-off itself.
pub struct BrowserStandIn(pub Rc<dyn Fn(&str)>);

impl Global for BrowserStandIn {}

/// How a passkey ceremony reaches an authenticator on this build (`PasskeyTransport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passkeys {
    /// Handed to the deployment's `/auth/passkey` page in the system browser, which returns to
    /// a loopback listener.
    Handoff,
    /// Run in this page, which is served under the deployment's relying party.
    InPage,
}

impl Passkeys {
    /// How this build reaches passkeys on a deployment whose ways to sign in are `methods`;
    /// `None` where it cannot, or the deployment offers none, so that nothing passkey-related is
    /// offered. A page served anywhere but under the relying party cannot, as a browser holds a
    /// page to its own domain.
    pub fn of(io: &Io, methods: &AuthMethods) -> Option<Passkeys> {
        let rp_id = &methods.passkeys.as_ref()?.rp_id;
        if loopback(io).is_some() {
            return Some(Passkeys::Handoff);
        }
        in_page(io, rp_id).map(|_| Passkeys::InPage)
    }

    /// What the passkey button says while the ceremony waits.
    pub fn waiting(self) -> String {
        match self {
            Passkeys::Handoff => tr::passkey_waiting_browser(),
            Passkeys::InPage => tr::passkey_waiting(),
        }
    }
}

/// Runs a passkey ceremony as `passkeys` says: `Ok(None)` when the person backed out.
pub async fn run_passkey(
    passkeys: Passkeys,
    client: &Client,
    io: &Io,
    request: PasskeyRequest,
    open: OpenBrowser,
) -> Result<Option<PasskeyOutcome>, Error> {
    match passkeys {
        Passkeys::Handoff => match loopback(io) {
            Some(loopback) => client.run_passkey_handoff(request, loopback, open).await,
            None => Ok(None),
        },
        Passkeys::InPage => match authenticator(io) {
            Some(authenticator) => client.run_passkey_in_page(request, &*authenticator).await,
            None => Ok(None),
        },
    }
}

/// Whether this build runs identity providers' flows: natively through the system browser, and
/// on the web in its own tab, which needs the tab's storage to keep the flow's verifier in.
pub fn runs_providers(io: &Io) -> bool {
    loopback(io).is_some() || tab_storage_present(io)
}

/// A provider's flow to run: which provider, its name for what the screens say of it, and why.
#[derive(Clone, Debug)]
pub struct ProviderFlow {
    pub provider: IdentityProviderId,
    pub provider_name: String,
    pub purpose: IdentityProviderPurpose,
}

/// Runs `flow`. Natively it goes through the system browser and ends with what it did
/// (`Ok(None)` when the person backed out). On the web the tab goes to the provider, keeping
/// the flow for the return page, which lands on `return_path` (the page's path to come back to);
/// the future then never ends, since the page is leaving.
pub async fn run_provider(
    client: &Client,
    io: &Io,
    flow: ProviderFlow,
    return_path: String,
    open: OpenBrowser,
) -> Result<Option<ProviderOutcome>, Error> {
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = return_path;
        client
            .run_provider_handoff(flow.provider, flow.purpose, io, open)
            .await
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = open;
        leave_for_provider(client, io, flow, return_path).await?;
        std::future::pending().await
    }
}

/// What a provider's button says while its flow runs: natively the system browser is waited
/// for, and on the web this tab is on its way to the provider.
pub fn provider_waiting(provider_name: &str) -> String {
    if cfg!(target_family = "wasm") {
        tr::identity_providers::going_to(provider_name)
    } else {
        tr::passkey_waiting_browser()
    }
}

/// Opens a page in the system browser, or where a driver stands in for it.
pub fn browser(cx: &App) -> OpenBrowser {
    let app: AsyncApp = cx.to_async();
    Rc::new(move |page: &str| {
        app.update(|cx| match cx.try_global::<BrowserStandIn>() {
            Some(BrowserStandIn(open)) => open.clone()(page),
            None => cx.open_url(page),
        })
    })
}

/// What the browser returns to on this build; `None` where there is none.
fn loopback(io: &Io) -> Option<&dyn aspen_client_core::net::Loopback> {
    #[cfg(not(target_family = "wasm"))]
    return Some(io);
    #[cfg(target_family = "wasm")]
    {
        let _ = io;
        None
    }
}

/// The page's own authenticators, where the page may run ceremonies for `rp_id`.
fn in_page(io: &Io, rp_id: &str) -> Option<Rc<dyn aspen_client_core::net::Authenticator>> {
    authenticator(io).filter(|authenticator| {
        aspen_client_core::net::rp_id_fits(rp_id, &authenticator.hostname())
    })
}

fn authenticator(io: &Io) -> Option<Rc<dyn aspen_client_core::net::Authenticator>> {
    #[cfg(target_family = "wasm")]
    return io.authenticator();
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        None
    }
}

fn tab_storage_present(io: &Io) -> bool {
    #[cfg(target_family = "wasm")]
    return io.tab_storage().is_some();
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        false
    }
}

/// Starts `flow` and sends this tab to the provider, keeping the flow in the tab's storage for
/// the return page.
#[cfg(target_family = "wasm")]
async fn leave_for_provider(
    client: &Client,
    io: &Io,
    flow: ProviderFlow,
    return_path: String,
) -> Result<(), Error> {
    use aspen_client_core::net::{StartedFlow, keep_flow};
    let storage = io.tab_storage();
    let (started, verifier) = client
        .start_provider_flow(flow.provider, flow.purpose)
        .await?;
    let kept = storage.is_some_and(|storage| {
        keep_flow(
            &*storage,
            &started.id,
            &StartedFlow {
                verifier,
                purpose: flow.purpose,
                provider_name: flow.provider_name,
                return_path,
                started_at: aspen_client_core::net::Runtime::now_ms(io),
            },
        )
    });
    if !kept {
        return Err(Error::Browser(tr::identity_providers::no_storage()));
    }
    io.leave_page_for(&started.authorize_url);
    Ok(())
}

/// The page's path, query, and fragment, which a flow started now comes back to: on the web
/// build, where the page's address follows what it shows; empty elsewhere, where nothing leaves.
pub fn here(io: &Io) -> String {
    #[cfg(target_family = "wasm")]
    {
        io.page_address()
            .and_then(|address| url::Url::parse(&address).ok())
            .map(|address| {
                let mut here = address.path().to_owned();
                if let Some(query) = address.query() {
                    here = format!("{here}?{query}");
                }
                if let Some(fragment) = address.fragment() {
                    here = format!("{here}#{fragment}");
                }
                here
            })
            .unwrap_or_else(|| "/".to_owned())
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        String::new()
    }
}

/// The address of the page the app runs in; `None` off the web.
pub fn page_address(io: &Io) -> Option<String> {
    #[cfg(target_family = "wasm")]
    return io.page_address();
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        None
    }
}

/// The deployment's profile as the page the app runs in was served with it; `None` off the web.
pub fn page_profile(io: &Io) -> Option<DeploymentProfile> {
    #[cfg(target_family = "wasm")]
    return io.page_profile();
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        None
    }
}

/// Puts `path` in the page's address bar in place of what is there, adding nothing to its
/// history; nothing off the web.
pub fn replace_page_address(io: &Io, path: &str) {
    #[cfg(target_family = "wasm")]
    io.replace_page_address(path);
    #[cfg(not(target_family = "wasm"))]
    let _ = (io, path);
}

/// Adds `path` to the page's history as the address it is at; nothing off the web.
pub fn add_page_address(io: &Io, path: &str) {
    #[cfg(target_family = "wasm")]
    io.add_page_address(path);
    #[cfg(not(target_family = "wasm"))]
    let _ = (io, path);
}

/// Claims the flow the provider sent this tab back from, with the verifier this tab kept when it
/// left (`claimOnce`), and what the tab kept of it. The fragment holding the spent code is taken
/// off the address at once, and the address set to where the flow was started, which the app
/// opens once signed in. A flow this tab did not start, or started too long ago, is refused
/// with the reason to give.
pub async fn claim_return(
    client: &Client,
    io: &Io,
    returned: &aspen_client_markup::links::ProviderReturn,
) -> Result<(ProviderOutcome, aspen_client_core::net::StartedFlow), Error> {
    #[cfg(target_family = "wasm")]
    let started = io
        .tab_storage()
        .and_then(|storage| aspen_client_core::net::take_flow(&*storage, &returned.flow));
    #[cfg(not(target_family = "wasm"))]
    let started: Option<aspen_client_core::net::StartedFlow> = None;
    let Some(started) = started else {
        replace_page_address(io, aspen_client_markup::links::PROVIDER_RETURN_PATH);
        return Err(Error::Browser(tr::identity_providers::not_started_here()));
    };
    replace_page_address(io, &started.return_path);
    let outcome = client
        .claim_provider_flow(&returned.flow, &started.verifier, &returned.code)
        .await?;
    Ok((outcome, started))
}
