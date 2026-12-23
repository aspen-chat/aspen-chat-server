//! Signing in abroad from a home: the home's list of the user's other deployments, the assertions
//! it signs for them, and a session at another deployment made from one, as the TypeScript
//! client's `AspenClient` does (`issueAssertion`, `signInWithAssertion`, `foreignDeployments`,
//! `forgetForeignDeployment`).

use super::{Client, Error, Session};
use aspen_client_api::{
    AssertionRequest, FederatedSignInRequest, ForeignDeployment, Issued, operations,
};

impl Client {
    /// Signs an assertion that the signed-in user is who they are, for them to sign in at
    /// `audience`, another deployment, with [`Client::sign_in_with_assertion`] there. Refused
    /// (`federationRefused`) when this deployment does not let its users go there. With
    /// `only_while_used`, which only a deployment supporting
    /// [`ASSERTION_ONLY_WHILE_USED`](aspen_wire::federation::ASSERTION_ONLY_WHILE_USED) heeds,
    /// it signs only while it lists `audience` as one the user uses, refusing with
    /// `deploymentLeft` once they left it; without, it lists `audience` from now on.
    pub async fn issue_assertion(
        &self,
        audience: &str,
        only_while_used: bool,
    ) -> Result<Issued, Error> {
        self.call(operations::issue_assertion(&AssertionRequest {
            audience: audience.to_owned(),
            only_while_used: only_while_used.then_some(true),
        }))
        .await
    }

    /// Signs in a user of another deployment with an assertion their home signed for this one,
    /// and stores the session. `invite_code` is a registration invite, which a first arrival
    /// needs where this deployment asks one of accounts from elsewhere.
    pub async fn sign_in_with_assertion(
        &self,
        assertion: String,
        invite_code: Option<String>,
    ) -> Result<Session, Error> {
        let issued = self
            .call(operations::federated_sign_in(
                &Default::default(),
                &FederatedSignInRequest {
                    assertion,
                    invite_code,
                },
            ))
            .await?;
        Ok(self.adopt(Session::issued(issued)))
    }

    /// The other deployments the signed-in user has signed in to from here, most recent first.
    pub async fn foreign_deployments(&self) -> Result<Vec<ForeignDeployment>, Error> {
        Ok(self
            .call(operations::list_foreign_deployments())
            .await?
            .data)
    }

    /// Stops the signed-in user's devices signing in at `domain`.
    pub async fn forget_foreign_deployment(&self, domain: &str) -> Result<(), Error> {
        self.call(operations::forget_foreign_deployment(&domain.to_owned()))
            .await
    }
}
