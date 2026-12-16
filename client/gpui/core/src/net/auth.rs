//! The ways into an account besides a password, and what comes before one: creating it,
//! resetting a forgotten password, verifying again, signing in from another device, passkey
//! ceremonies handed to the system browser, and identity providers. The TypeScript client's
//! `AspenClient` methods of the same names, step for step; each that signs in stores the session
//! it gets ([`Client::adopt`]).

use super::handoff::{
    Authenticator, HandoffOutcome, Loopback, OpenBrowser, handoff_page_url, pkce_pair, rp_id_fits,
};
use super::{Client, Error, Session, securely_reached};
use aspen_client_api::{
    AccountOffer, DeviceLink, DeviceLinkAccount, DeviceLinkClaim, DeviceLinkClaimRequest,
    DeviceLinkEntryRequest, DeviceLinkKind, DeviceLinkProgress, DeviceLinkRequest, DeviceLinkScan,
    IdentityProviderAccountRequest, IdentityProviderClaim, IdentityProviderClaimRequest,
    IdentityProviderClaimVariant0, IdentityProviderFlowRequest, IdentityProviderPurpose,
    LinkedIdentity, LoginResponse, Passkey, PasskeyCeremonyOutcome, PasskeyCeremonyRequest,
    PasskeyClaimRequest, PasskeyHandoff, PasskeyPurpose, PasswordResetCodeRequest,
    PasswordResetCompletionRequest, PasswordResetRequest, ReauthenticateRequest,
    ReauthenticationMethod, SecondFactorMethod, UserCreateRequest, operations,
};
use aspen_wire::{IdentityProviderId, UserId};
use icu_normalizer::ComposingNormalizerBorrowed;

/// What a sign-in code this device took is, as the server said.
#[derive(Debug, Clone)]
pub struct DeviceLinkTaken {
    pub id: String,
    pub scan: DeviceLinkScan,
    /// What to claim a sign-in with, when this device is signed out and the code offers one.
    pub verifier: Option<String>,
}

/// Where claiming a sign-in code stands.
#[derive(Debug, Clone)]
pub enum DeviceLinkClaimed {
    /// Signed in, and the session stored.
    SignedIn,
    /// The other device took the code, and confirms this one by the name it gave.
    Scanned {
        device_name: String,
    },
    /// A signed-in device typed this one's code: its person confirms the account first, then
    /// claims again naming it.
    ConfirmAccount(DeviceLinkAccount),
    Waiting,
}

/// How a passkey ceremony ended.
#[derive(Debug, Clone)]
pub enum PasskeyOutcome {
    /// Signed in, and the session stored.
    SignedIn,
    PasskeyAdded {
        passkey: Passkey,
        /// The account's first recovery codes, when this passkey turned two-factor sign-in on.
        recovery_codes: Option<Vec<String>>,
    },
    Reauthenticated,
}

/// An account an identity provider's sign-in may make, kept until it is made or given up.
#[derive(Debug, Clone)]
pub struct PendingAccount {
    pub flow: String,
    pub verifier: String,
}

/// How claiming an identity provider's flow ended.
#[derive(Debug, Clone)]
pub enum ProviderOutcome {
    /// Signed in, and the session stored.
    SignedIn,
    /// The account signs in with a second factor too.
    SecondFactorRequired {
        ticket: String,
        methods: Vec<SecondFactorMethod>,
    },
    /// No account here is linked to who the provider signed in: one may be made.
    AccountRequired {
        offer: AccountOffer,
        account: PendingAccount,
    },
    Linked(LinkedIdentity),
    Reauthenticated,
}

/// What a new account is made with besides its name and password.
#[derive(Debug, Clone, Default)]
pub struct NewAccount {
    pub invite_code: Option<String>,
    pub email: Option<String>,
    /// Whether `email` receives the deployment's newsletter.
    pub newsletter: Option<bool>,
}

/// A name composed (NFC), as the server requires a new name to be, whatever the keyboard sent.
fn composed(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(name)
        .into_owned()
}

impl Client {
    /// Creates an account. Registration does not sign in; callers follow it with
    /// [`Client::login`].
    pub async fn register(
        &self,
        name: &str,
        password: &str,
        account: NewAccount,
    ) -> Result<(), Error> {
        let NewAccount {
            invite_code,
            email,
            newsletter,
        } = account;
        self.call(operations::create_user(
            &Default::default(),
            &UserCreateRequest {
                name: composed(name),
                password: password.to_owned(),
                invite_code,
                email,
                newsletter,
                icon: None,
                display_name: None,
                pronouns: None,
                bio: None,
                status: None,
            },
        ))
        .await
        .map(drop)
    }

    /// Begins resetting a forgotten password: the reset's id and the account's verified address,
    /// masked.
    pub async fn start_password_reset(
        &self,
        username: &str,
    ) -> Result<aspen_client_api::PasswordReset, Error> {
        self.call(operations::start_password_reset(
            &Default::default(),
            &PasswordResetRequest {
                username: username.to_owned(),
            },
        ))
        .await
    }

    /// Mails the reset's code when `address` is the account's whole address, answering the
    /// same whether or not it is.
    pub async fn send_password_reset_code(&self, reset: &str, address: &str) -> Result<(), Error> {
        self.call(operations::send_password_reset_code(
            &reset.to_owned(),
            &Default::default(),
            &PasswordResetCodeRequest {
                address: address.to_owned(),
            },
        ))
        .await
    }

    /// Sets a new password with the code mailed for the reset; every sign-in of the account ends.
    pub async fn complete_password_reset(
        &self,
        reset: &str,
        code: &str,
        new_password: &str,
    ) -> Result<(), Error> {
        self.call(operations::complete_password_reset(
            &reset.to_owned(),
            &Default::default(),
            &PasswordResetCompletionRequest {
                code: code.to_owned(),
                new_password: new_password.to_owned(),
            },
        ))
        .await
    }

    /// Proves again who the user is, so the session may change security settings for a while.
    pub async fn reauthenticate(
        &self,
        method: ReauthenticationMethod,
        secret: &str,
    ) -> Result<(), Error> {
        self.call(operations::reauthenticate(&ReauthenticateRequest {
            method,
            secret: secret.to_owned(),
        }))
        .await
        .map(drop)
    }

    /// Starts a sign-in code with a user code beside it. Signed in, it offers this account;
    /// signed out, it asks for a sign-in, naming this device `device_name`, and the verifier is
    /// what to claim it with.
    pub async fn start_device_link(
        &self,
        device_name: &str,
    ) -> Result<(DeviceLink, Option<String>), Error> {
        if self.session().is_some() {
            let link = self
                .call(operations::start_device_link(
                    &Default::default(),
                    &DeviceLinkRequest {
                        with_code: Some(true),
                        ..Default::default()
                    },
                ))
                .await?;
            return Ok((link, None));
        }
        let (verifier, challenge) = pkce_pair();
        let link = self
            .call(operations::start_device_link(
                &Default::default(),
                &DeviceLinkRequest {
                    code_challenge: Some(challenge),
                    device_name: Some(device_name.parse().map_err(|_| Error::Malformed {
                        operation: "startDeviceLink",
                        cause: "the device's name is too long".into(),
                    })?),
                    with_code: Some(true),
                },
            ))
            .await?;
        Ok((link, Some(verifier)))
    }

    /// Takes a scanned sign-in code. Signed in, it grants a device asking for a sign-in
    /// (confirmed with [`Client::approve_device_link`]); signed out, it asks to be signed in,
    /// naming this device `device_name`.
    pub async fn scan_device_link(
        &self,
        id: &str,
        device_name: &str,
    ) -> Result<DeviceLinkTaken, Error> {
        let (verifier, body) = if self.session().is_some() {
            (None, DeviceLinkRequest::default())
        } else {
            let (verifier, challenge) = pkce_pair();
            (
                Some(verifier),
                DeviceLinkRequest {
                    code_challenge: Some(challenge),
                    device_name: device_name.parse().ok(),
                    with_code: None,
                },
            )
        };
        let scan = self
            .call(operations::scan_device_link(
                &id.to_owned(),
                &Default::default(),
                &body,
            ))
            .await?;
        Ok(DeviceLinkTaken {
            id: id.to_owned(),
            scan,
            verifier,
        })
    }

    /// Takes a sign-in code by typing the user code another device shows, `code` as
    /// [`crate::device_link::normalize_user_code`] reads it.
    pub async fn enter_device_link_code(
        &self,
        code: &str,
        device_name: &str,
    ) -> Result<DeviceLinkTaken, Error> {
        let (verifier, body) = if self.session().is_some() {
            (
                None,
                DeviceLinkEntryRequest {
                    code: code.to_owned(),
                    code_challenge: None,
                    device_name: None,
                },
            )
        } else {
            let (verifier, challenge) = pkce_pair();
            (
                Some(verifier),
                DeviceLinkEntryRequest {
                    code: code.to_owned(),
                    code_challenge: Some(challenge),
                    device_name: device_name.parse().ok(),
                },
            )
        };
        let entry = self
            .call(operations::enter_device_link_code(
                &Default::default(),
                &body,
            ))
            .await?;
        Ok(DeviceLinkTaken {
            id: entry.id,
            scan: DeviceLinkScan {
                device_name: entry.device_name,
                display_name: entry.display_name,
                kind: entry.kind,
                user_name: entry.user_name,
            },
            verifier,
        })
    }

    /// Where a sign-in code this signed-in device shows stands.
    pub async fn device_link_progress(&self, id: &str) -> Result<DeviceLinkProgress, Error> {
        self.call(operations::get_device_link(&id.to_owned())).await
    }

    /// Confirms the device a sign-in code is for, signing it in to this account.
    pub async fn approve_device_link(&self, id: &str) -> Result<(), Error> {
        self.call(operations::approve_device_link(&id.to_owned()))
            .await
            .map(drop)
    }

    /// Ends a sign-in code before it signs anyone in.
    pub async fn cancel_device_link(&self, id: &str) -> Result<(), Error> {
        self.call(operations::cancel_device_link(
            &id.to_owned(),
            &Default::default(),
        ))
        .await
        .map(drop)
    }

    /// Asks for the sign-in a code promises this device, with the verifier it was started or
    /// scanned with; once the other device confirms, the session is stored. `account` is the
    /// account this device's person confirmed after [`DeviceLinkClaimed::ConfirmAccount`].
    pub async fn claim_device_link(
        &self,
        id: &str,
        verifier: &str,
        account: Option<UserId>,
    ) -> Result<DeviceLinkClaimed, Error> {
        let claimed = self
            .call(operations::claim_device_link(
                &id.to_owned(),
                &Default::default(),
                &DeviceLinkClaimRequest {
                    account,
                    code_verifier: verifier.to_owned(),
                },
            ))
            .await?;
        Ok(match claimed {
            DeviceLinkClaim::Variant0 { status: _ } => DeviceLinkClaimed::Waiting,
            DeviceLinkClaim::Variant1 {
                device_name,
                status: _,
            } => DeviceLinkClaimed::Scanned { device_name },
            DeviceLinkClaim::Variant2 {
                display_name,
                icon,
                status: _,
                user_id,
                user_name,
            } => DeviceLinkClaimed::ConfirmAccount(DeviceLinkAccount {
                display_name,
                icon,
                user_id,
                user_name,
            }),
            DeviceLinkClaim::Variant3 {
                refresh_token,
                session_token,
                session_token_expires,
                status: _,
                two_factor_enrollment_required,
                user_id,
            } => {
                self.adopt(Session::issued(
                    user_id,
                    refresh_token,
                    session_token,
                    session_token_expires,
                    two_factor_enrollment_required,
                ));
                DeviceLinkClaimed::SignedIn
            }
        })
    }

    /// Runs a passkey ceremony end to end in the system browser: starts it with a PKCE
    /// challenge and `loopback`'s return address, opens the server's `/auth/passkey` page with
    /// `open`, waits for the browser to come back naming the ceremony, and claims what it
    /// brought. A `sign_in` ceremony stores its session. `Ok(None)` when the person backed out,
    /// closed the page, or let the hand-off lapse.
    pub async fn run_passkey_handoff(
        &self,
        request: PasskeyRequest,
        loopback: &dyn Loopback,
        open: OpenBrowser,
    ) -> Result<Option<PasskeyOutcome>, Error> {
        let listening = loopback
            .listen()
            .await
            .map_err(|cause| Error::Unreachable {
                server: self.base_url().to_owned(),
                cause: format!("no loopback listener: {cause}"),
            })?;
        let (verifier, challenge) = pkce_pair();
        let PasskeyRequest {
            purpose,
            name,
            ticket,
        } = request;
        let started = self
            .call(operations::start_passkey_ceremony(
                &Default::default(),
                &PasskeyCeremonyRequest {
                    handoff: Some(PasskeyHandoff {
                        code_challenge: challenge,
                        return_to: listening.return_to(),
                    }),
                    name: name.and_then(|name| name.parse().ok()),
                    purpose,
                    ticket,
                },
            ))
            .await?;
        let page = handoff_page_url(self.base_url(), &started.id);
        if !self.reaches_securely(&page) {
            return Err(self.refused_page(&page));
        }
        open(&page);
        let done_page = format!("{}/auth/passkey", self.base_url());
        let Some(returned) = listening.wait(started.id.clone(), done_page).await else {
            return Ok(None);
        };
        let code = match (returned.outcome, returned.code) {
            (HandoffOutcome::Done, Some(code)) if returned.ceremony == started.id => code,
            _ => return Ok(None),
        };
        let claimed = self
            .call(operations::claim_passkey_ceremony(
                &started.id,
                &Default::default(),
                &PasskeyClaimRequest {
                    code: Some(code),
                    code_verifier: verifier,
                },
            ))
            .await?;
        self.passkey_outcome(claimed).map(Some)
    }

    /// Runs a passkey ceremony in this page, against the browser's own authenticators, where the
    /// page is served under the deployment's relying party (the TypeScript client's `inPage`
    /// transport): starts it, asks the browser for the credential, and completes it with what the
    /// browser gave. A `sign_in` ceremony stores its session. `Ok(None)` when the person
    /// dismissed the browser's prompt or let it lapse; [`Error::Browser`] for any other
    /// refusal of the browser's.
    pub async fn run_passkey_in_page(
        &self,
        request: PasskeyRequest,
        authenticator: &dyn Authenticator,
    ) -> Result<Option<PasskeyOutcome>, Error> {
        let PasskeyRequest {
            purpose,
            name,
            ticket,
        } = request;
        let started = self
            .call(operations::start_passkey_ceremony(
                &Default::default(),
                &PasskeyCeremonyRequest {
                    handoff: None,
                    name: name.and_then(|name| name.parse().ok()),
                    purpose,
                    ticket,
                },
            ))
            .await?;
        let public_key = started
            .options
            .get("publicKey")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let Some(credential) = authenticator
            .run(started.purpose, public_key)
            .await
            .map_err(Error::Browser)?
        else {
            return Ok(None);
        };
        let completed = self
            .call(operations::complete_passkey_ceremony(
                &started.id,
                &aspen_client_api::PasskeyCredentialRequest { credential },
            ))
            .await?;
        self.passkey_outcome(completed).map(Some)
    }

    /// Starts an identity provider's flow whose browser comes back to the deployment's own web
    /// client (`/sign-in/provider`), as the web build's tab does: the flow, with the provider's
    /// sign-in to send the tab to, and the PKCE verifier to claim it with
    /// (`startIdentityProviderFlow`). The provider's sign-in is refused unless it is reached
    /// securely.
    pub async fn start_provider_flow(
        &self,
        provider: IdentityProviderId,
        purpose: IdentityProviderPurpose,
    ) -> Result<(aspen_client_api::IdentityProviderFlow, String), Error> {
        let (verifier, challenge) = pkce_pair();
        let flow = self
            .call(operations::start_flow(
                &Default::default(),
                &IdentityProviderFlowRequest {
                    code_challenge: challenge,
                    provider,
                    purpose,
                    return_to: None,
                },
            ))
            .await?;
        if !self.reaches_securely(&flow.authorize_url) {
            return Err(self.refused_page(&flow.authorize_url));
        }
        Ok((flow, verifier))
    }

    fn passkey_outcome(&self, outcome: PasskeyCeremonyOutcome) -> Result<PasskeyOutcome, Error> {
        Ok(match outcome {
            PasskeyCeremonyOutcome::Variant1 {
                outcome: _,
                refresh_token,
                session_token,
                session_token_expires,
                two_factor_enrollment_required,
                user_id,
            } => {
                self.adopt(Session::issued(
                    user_id,
                    refresh_token,
                    session_token,
                    session_token_expires,
                    two_factor_enrollment_required,
                ));
                PasskeyOutcome::SignedIn
            }
            PasskeyCeremonyOutcome::Variant2 {
                outcome: _,
                passkey,
                recovery_codes,
            } => PasskeyOutcome::PasskeyAdded {
                passkey,
                recovery_codes,
            },
            PasskeyCeremonyOutcome::Variant3 {
                outcome: _,
                verified_until: _,
            } => PasskeyOutcome::Reauthenticated,
            // Only a page that completed a handed-off ceremony is answered this, never the app.
            PasskeyCeremonyOutcome::Variant0 { .. } => {
                return Err(Error::Malformed {
                    operation: "claimPasskeyCeremony",
                    cause: "a handed-off outcome reached the app".into(),
                });
            }
        })
    }

    /// Runs an identity provider's flow end to end in the system browser: starts it with a PKCE
    /// challenge and `loopback`'s return address, opens the provider's sign-in with `open`
    /// (refused unless it is reached securely), waits for the browser to come back naming the
    /// flow, and claims what it brought. `Ok(None)` when the person backed out or the hand-off
    /// lapsed.
    pub async fn run_provider_handoff(
        &self,
        provider: IdentityProviderId,
        purpose: IdentityProviderPurpose,
        loopback: &dyn Loopback,
        open: OpenBrowser,
    ) -> Result<Option<ProviderOutcome>, Error> {
        let listening = loopback
            .listen()
            .await
            .map_err(|cause| Error::Unreachable {
                server: self.base_url().to_owned(),
                cause: format!("no loopback listener: {cause}"),
            })?;
        let (verifier, challenge) = pkce_pair();
        let flow = self
            .call(operations::start_flow(
                &Default::default(),
                &IdentityProviderFlowRequest {
                    code_challenge: challenge,
                    provider,
                    purpose,
                    return_to: Some(listening.return_to()),
                },
            ))
            .await?;
        if !self.reaches_securely(&flow.authorize_url) {
            return Err(self.refused_page(&flow.authorize_url));
        }
        open(&flow.authorize_url);
        let done_page = format!("{}/auth/passkey", self.base_url());
        let Some(returned) = listening.wait(flow.id.clone(), done_page).await else {
            return Ok(None);
        };
        let code = match (returned.outcome, returned.code) {
            (HandoffOutcome::Done, Some(code)) if returned.ceremony == flow.id => code,
            _ => return Ok(None),
        };
        self.claim_provider_flow(&flow.id, &verifier, &code)
            .await
            .map(Some)
    }

    /// Claims what the provider said, with the flow's verifier and the code the browser
    /// brought back, storing the session a sign-in made.
    pub async fn claim_provider_flow(
        &self,
        flow: &str,
        verifier: &str,
        code: &str,
    ) -> Result<ProviderOutcome, Error> {
        let claimed = self
            .call(operations::claim_flow(
                &flow.to_owned(),
                &Default::default(),
                &IdentityProviderClaimRequest {
                    code: code.to_owned(),
                    code_verifier: verifier.to_owned(),
                },
            ))
            .await?;
        Ok(match claimed {
            IdentityProviderClaim::Variant0(IdentityProviderClaimVariant0::Variant0 {
                outcome: _,
                refresh_token,
                session_token,
                session_token_expires,
                status: _,
                two_factor_enrollment_required,
                user_id,
            }) => {
                self.adopt(Session::issued(
                    user_id,
                    refresh_token,
                    session_token,
                    session_token_expires,
                    two_factor_enrollment_required,
                ));
                ProviderOutcome::SignedIn
            }
            IdentityProviderClaim::Variant0(IdentityProviderClaimVariant0::Variant1 {
                methods,
                outcome: _,
                status: _,
                ticket,
            }) => ProviderOutcome::SecondFactorRequired { ticket, methods },
            IdentityProviderClaim::Variant1 {
                display_name,
                email,
                email_required,
                invite_required,
                outcome: _,
                provider_name,
                suggested_name,
            } => ProviderOutcome::AccountRequired {
                offer: AccountOffer {
                    display_name,
                    email,
                    email_required,
                    invite_required,
                    provider_name,
                    suggested_name,
                },
                account: PendingAccount {
                    flow: flow.to_owned(),
                    verifier: verifier.to_owned(),
                },
            },
            IdentityProviderClaim::Variant2 {
                identity,
                outcome: _,
            } => ProviderOutcome::Linked(identity),
            IdentityProviderClaim::Variant3 {
                outcome: _,
                verified_until: _,
            } => ProviderOutcome::Reauthenticated,
        })
    }

    /// Makes the account an [`ProviderOutcome::AccountRequired`] claim offered, linked to the
    /// provider's identity, and stores its session.
    pub async fn create_provider_account(
        &self,
        pending: &PendingAccount,
        name: &str,
        account: NewAccount,
    ) -> Result<(), Error> {
        let NewAccount {
            invite_code,
            email,
            newsletter,
        } = account;
        let made = self
            .call(operations::create_account(
                &pending.flow,
                &Default::default(),
                &IdentityProviderAccountRequest {
                    code_verifier: pending.verifier.clone(),
                    email,
                    invite_code,
                    name: composed(name).parse().map_err(|_| Error::Malformed {
                        operation: "createAccount",
                        cause: "the name is too long".into(),
                    })?,
                    newsletter,
                },
            ))
            .await?;
        let LoginResponse {
            refresh_token,
            session_token,
            session_token_expires,
            two_factor_enrollment_required,
            user_id,
        } = made;
        self.adopt(Session::issued(
            user_id,
            refresh_token,
            session_token,
            session_token_expires,
            two_factor_enrollment_required,
        ));
        Ok(())
    }

    /// Whether `page` is one this client may send the browser to: over HTTPS, or plain HTTP at
    /// this machine's own addresses in a development build.
    fn reaches_securely(&self, page: &str) -> bool {
        url::Url::parse(page).is_ok_and(|url| securely_reached(&url, self.loopback_plain_text()))
    }

    fn refused_page(&self, page: &str) -> Error {
        Error::Unreachable {
            server: self.base_url().to_owned(),
            cause: format!("{page} is not reached securely"),
        }
    }
}

/// A passkey ceremony to run.
#[derive(Debug, Clone)]
pub struct PasskeyRequest {
    pub purpose: PasskeyPurpose,
    /// What a registered passkey is called; the server names it when this is `None`.
    pub name: Option<String>,
    /// A password sign-in's ticket, which a passkey finishes as its second factor.
    pub ticket: Option<String>,
}

impl PasskeyRequest {
    pub fn sign_in() -> PasskeyRequest {
        PasskeyRequest {
            purpose: PasskeyPurpose::SignIn,
            name: None,
            ticket: None,
        }
    }
}

/// Whether a ceremony's `publicKey` options may run in a page at `hostname`: their relying party
/// (`rp.id` to register, `rpId` otherwise) is the host or a domain it is under.
pub fn options_fit(
    purpose: PasskeyPurpose,
    public_key: &serde_json::Value,
    hostname: &str,
) -> bool {
    let named = match purpose {
        PasskeyPurpose::Register => public_key.get("rp").and_then(|rp| rp.get("id")),
        PasskeyPurpose::SignIn | PasskeyPurpose::Reauthenticate | PasskeyPurpose::Unrecognized => {
            public_key.get("rpId")
        }
    };
    named
        .and_then(serde_json::Value::as_str)
        .is_some_and(|rp_id| rp_id_fits(rp_id, hostname))
}

/// Whether a scanned or typed code is one this device can take: a signed-in device takes a
/// device's request for a sign-in, a signed-out one an account offered.
pub fn takes(kind: &DeviceLinkKind, signed_in: bool) -> bool {
    match kind {
        DeviceLinkKind::Request => signed_in,
        DeviceLinkKind::Offer => !signed_in,
        DeviceLinkKind::Unrecognized => false,
    }
}
