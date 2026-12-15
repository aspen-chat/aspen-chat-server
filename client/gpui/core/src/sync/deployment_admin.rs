//! The dashboard's calls for the newsletter, federation, and identity providers, as the
//! TypeScript client's `AdminApi` makes them. Each answers the deployment's reading of the
//! moment, which the dashboard holds while it shows it; none of these records reach the store.

use super::Sync;
use super::admin::DirectoryQuery;
use crate::admin::OffsetPage;
use crate::net::Error;
use aspen_client_api::operations::{self as ops, ListDeploymentsQuery};
use aspen_client_api::{
    AcceptKeyRequest, ContactResult, FederatedDeployment, FederatedDeploymentCreateRequest,
    FederatedDeploymentUpdateRequest, FederationOverview, FederationUpdateRequest,
    IdentityProvider, IdentityProviderCreateRequest, IdentityProviderList,
    IdentityProviderUpdateRequest, NewsletterPost, NewsletterPostCreateRequest,
    NewsletterPostUpdateRequest,
};
use aspen_wire::federation::FederationList;
use aspen_wire::{IdentityProviderId, NewsletterPostId};

impl Sync {
    /// Every newsletter post, the newest first. Takes Send newsletters.
    pub async fn newsletter_posts(&self) -> Result<Vec<NewsletterPost>, Error> {
        Ok(self.0.client.call(ops::list_newsletter_posts()).await?.data)
    }

    /// One newsletter post as it now is. Takes Send newsletters.
    pub async fn newsletter_post(&self, post: NewsletterPostId) -> Result<NewsletterPost, Error> {
        self.0.client.call(ops::get_newsletter_post(&post)).await
    }

    /// Writes a newsletter draft. Takes Send newsletters.
    pub async fn create_newsletter_post(
        &self,
        request: &NewsletterPostCreateRequest,
    ) -> Result<NewsletterPost, Error> {
        self.0
            .client
            .call(ops::create_newsletter_post(request))
            .await
    }

    /// Changes a newsletter draft's subject or body. Takes Send newsletters.
    pub async fn update_newsletter_post(
        &self,
        post: NewsletterPostId,
        request: &NewsletterPostUpdateRequest,
    ) -> Result<NewsletterPost, Error> {
        self.0
            .client
            .call(ops::update_newsletter_post(&post, request))
            .await
    }

    /// Deletes a newsletter draft. Takes Send newsletters.
    pub async fn delete_newsletter_post(&self, post: NewsletterPostId) -> Result<(), Error> {
        self.0.client.call(ops::delete_newsletter_post(&post)).await
    }

    /// Mails a post to the caller alone, at their verified address. Takes Send newsletters.
    pub async fn test_newsletter_post(&self, post: NewsletterPostId) -> Result<(), Error> {
        self.0.client.call(ops::test_newsletter_post(&post)).await
    }

    /// Sends a post to every subscriber, once; it is fixed from then on. Takes Send newsletters.
    pub async fn send_newsletter_post(
        &self,
        post: NewsletterPostId,
    ) -> Result<NewsletterPost, Error> {
        self.0.client.call(ops::send_newsletter_post(&post)).await
    }

    /// This deployment's part in federation: its domain, key, gates, and the lists in force.
    /// Takes Manage federation.
    pub async fn federation(&self) -> Result<FederationOverview, Error> {
        self.0.client.call(ops::get_federation()).await
    }

    /// Changes the gates, for every server at once; the answer is the federation as it now is.
    /// Takes Manage federation.
    pub async fn update_federation(
        &self,
        change: &FederationUpdateRequest,
    ) -> Result<FederationOverview, Error> {
        self.0.client.call(ops::update_federation(change)).await
    }

    /// A page of the other deployments this one knows, alphabetically, searched by domain.
    /// The query's order is unused: the deployment has one.
    pub async fn federated_deployments(
        &self,
        query: &DirectoryQuery,
    ) -> Result<OffsetPage<FederatedDeployment>, Error> {
        let name = query.name.trim();
        let asked = ListDeploymentsQuery {
            filter_name: (!name.is_empty()).then(|| name.to_owned()),
            offset: (query.offset > 0).then_some(query.offset),
            limit: Some(query.size + 1),
        };
        let page = self.0.client.call(ops::list_deployments(&asked)).await?;
        Ok(OffsetPage::of(page.data, query.size))
    }

    /// Adds a deployment to the directory, not yet contacted, with `note` kept on it when it
    /// holds anything but space. A note the deployment would refuse as too long is refused
    /// here as malformed.
    pub async fn add_federated_deployment(
        &self,
        domain: &str,
        note: &str,
    ) -> Result<FederatedDeployment, Error> {
        let note = note.trim();
        let note = if note.is_empty() {
            None
        } else {
            Some(note.parse().map_err(|_| Error::Malformed {
                operation: "addDeployment",
                cause: "the note is too long".into(),
            })?)
        };
        let request = FederatedDeploymentCreateRequest {
            domain: domain.trim().to_owned(),
            note,
        };
        self.0.client.call(ops::add_deployment(&request)).await
    }

    /// Reads a deployment's document now, pinning or checking its key. Takes Manage federation.
    pub async fn contact_federated_deployment(&self, domain: &str) -> Result<ContactResult, Error> {
        self.0
            .client
            .call(ops::contact_deployment(&domain.to_owned()))
            .await
    }

    /// Changes the note kept on a deployment, or clears it with `None`. Takes Manage federation.
    pub async fn set_federated_deployment_note(
        &self,
        domain: &str,
        note: Option<String>,
    ) -> Result<FederatedDeployment, Error> {
        let request = FederatedDeploymentUpdateRequest { note: Some(note) };
        self.0
            .client
            .call(ops::update_deployment(&domain.to_owned(), &request))
            .await
    }

    /// Forgets a deployment: its pinned key and the lists it is on. Takes Manage federation.
    pub async fn remove_federated_deployment(&self, domain: &str) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_deployment(&domain.to_owned()))
            .await
    }

    /// Accepts the key a deployment offers in place of its pinned one: exactly `public_key`, so
    /// a key offered since the dialog opened is not accepted unseen. Takes Manage federation.
    pub async fn accept_federated_deployment_key(
        &self,
        domain: &str,
        public_key: String,
    ) -> Result<FederatedDeployment, Error> {
        self.0
            .client
            .call(ops::accept_key(
                &domain.to_owned(),
                &AcceptKeyRequest { public_key },
            ))
            .await
    }

    /// Puts a deployment on a list, or takes it off. Takes Manage federation.
    pub async fn set_federation_listed(
        &self,
        domain: &str,
        list: FederationList,
        listed: bool,
    ) -> Result<(), Error> {
        let domain = domain.to_owned();
        if listed {
            self.0.client.call(ops::add_to_list(&domain, &list)).await?;
            Ok(())
        } else {
            self.0
                .client
                .call(ops::remove_from_list(&domain, &list))
                .await
        }
    }

    /// The deployment's identity providers, with the addresses to register at each. Takes
    /// Manage identity providers.
    pub async fn identity_providers(&self) -> Result<IdentityProviderList, Error> {
        self.0.client.call(ops::list_providers()).await
    }

    /// Adds a provider, once the deployment has read its discovery document. Takes Manage
    /// identity providers.
    pub async fn add_identity_provider(
        &self,
        request: &IdentityProviderCreateRequest,
    ) -> Result<IdentityProvider, Error> {
        self.0.client.call(ops::create_provider(request)).await
    }

    /// Changes a provider's name, secret, or choices. Takes Manage identity providers.
    pub async fn update_identity_provider(
        &self,
        provider: IdentityProviderId,
        patch: &IdentityProviderUpdateRequest,
    ) -> Result<IdentityProvider, Error> {
        self.0
            .client
            .call(ops::update_provider(&provider, patch))
            .await
    }

    /// Removes a provider: it offers sign-in no more, and its links go in the background.
    /// Takes Manage identity providers.
    pub async fn remove_identity_provider(
        &self,
        provider: IdentityProviderId,
    ) -> Result<(), Error> {
        self.0.client.call(ops::remove_provider(&provider)).await
    }
}
