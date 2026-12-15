//! The rest of the Administration Dashboard's calls, as the TypeScript client's `AdminApi` makes
//! them: its figures (growth, the fleet, the database's latency, the jobs preview), the voice
//! servers, the record of file transfers, the deployment's profile, documents, and policies,
//! registration invites, the newsletter, federation, and identity providers. Like the calls in
//! `admin.rs`, each answers the deployment's reading of the moment, which the dashboard holds
//! while it shows it; the people a read names are asked for, so they are drawn by name.

use super::Sync;
use super::admin::CursorPage;
use crate::admin::{GrowthRange, LatencyRange};
use crate::net::Error;
use aspen_client_api::operations::{
    self as ops, GetDatabaseLatencyQuery, GetDocumentHeaders, GetGrowthQuery,
    ReadFileTransferLogQuery,
};
use aspen_client_api::{
    DatabaseLatency, DeploymentProfile, DeploymentProfileUpdateRequest, DeploymentSettings,
    DeploymentSettingsUpdateRequest, DocumentKind, FileOfferEntry, Fleet, Growth, JobsOverview,
    ProblemCode, PublishDocumentRequest, PublishedDocument, RegistrationInvite,
    RegistrationInviteRequest, VoiceServer, VoiceServerCreateRequest, VoiceServerUpdateRequest,
};
use aspen_wire::{UserId, VoiceServerId};

impl Sync {
    /// How many users and communities the deployment has had over `range`, a point a day, a week,
    /// or a month of UTC's calendar. Takes View dashboard.
    pub async fn admin_growth(&self, range: GrowthRange) -> Result<Growth, Error> {
        let query = GetGrowthQuery {
            range: range.wire().to_owned(),
        };
        self.0.client.call(ops::get_growth(&query)).await
    }

    /// The deployment's servers and their health: API servers that reported in the last half
    /// minute, voice servers, and NATS's memory. Takes View dashboard.
    pub async fn admin_fleet(&self) -> Result<Fleet, Error> {
        self.0.client.call(ops::get_fleet()).await
    }

    /// How long the database has taken over `range`, as every server together saw it; `None`
    /// from a deployment that predates the record, which answers 404. Takes View dashboard.
    pub async fn database_latency(
        &self,
        range: LatencyRange,
    ) -> Result<Option<DatabaseLatency>, Error> {
        let query = GetDatabaseLatencyQuery {
            range: range.wire().to_owned(),
        };
        match self.0.client.call(ops::get_database_latency(&query)).await {
            Ok(latency) => Ok(Some(latency)),
            Err(error) if error.is(ProblemCode::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The background jobs: those running, those waiting by class and then by age, and the
    /// latest given up. Takes View jobs.
    pub async fn admin_jobs(&self) -> Result<JobsOverview, Error> {
        self.0.client.call(ops::read_jobs()).await
    }

    /// A page of the files offered in calls, newest first, of everyone or only those `person`
    /// offered or received. Takes Moderate any community.
    pub async fn file_transfer_log(
        &self,
        cursor: Option<String>,
        person: Option<UserId>,
    ) -> Result<CursorPage<FileOfferEntry>, Error> {
        let query = ReadFileTransferLogQuery {
            cursor,
            filter_user: person,
            limit: None,
        };
        let page = self
            .0
            .client
            .call(ops::read_file_transfer_log(&query))
            .await?;
        for entry in &page.data {
            let receivers = entry.transfers.iter().filter_map(|each| each.receiver);
            for person in entry.sender.into_iter().chain(receivers) {
                self.ensure_user(person);
            }
        }
        Ok(CursorPage {
            data: page.data,
            next_cursor: page.next_cursor,
        })
    }

    /// The registered voice servers. Takes Manage voice servers.
    pub async fn voice_servers(&self) -> Result<Vec<VoiceServer>, Error> {
        Ok(self.0.client.call(ops::list_voice_servers()).await?.data)
    }

    /// Registers a voice server. Takes Manage voice servers.
    pub async fn create_voice_server(
        &self,
        request: &VoiceServerCreateRequest,
    ) -> Result<VoiceServer, Error> {
        self.0.client.call(ops::create_voice_server(request)).await
    }

    /// Changes a voice server's name, address, capacity, or whether calls may start on it.
    /// Takes Manage voice servers.
    pub async fn update_voice_server(
        &self,
        server: VoiceServerId,
        request: &VoiceServerUpdateRequest,
    ) -> Result<VoiceServer, Error> {
        self.0
            .client
            .call(ops::update_voice_server(&server, request))
            .await
    }

    /// Removes a voice server, which ends any call on it. Takes Manage voice servers.
    pub async fn delete_voice_server(&self, server: VoiceServerId) -> Result<(), Error> {
        self.0.client.call(ops::delete_voice_server(&server)).await
    }

    /// Changes how the deployment presents itself, as a merge patch whose `Some(None)` clears a
    /// field; the answer is the profile as written. Takes Manage deployment settings. What the
    /// sign-in screen shows is read afresh each time it opens, so nothing held here follows it.
    pub async fn update_deployment_profile(
        &self,
        patch: &DeploymentProfileUpdateRequest,
    ) -> Result<DeploymentProfile, Error> {
        self.0
            .client
            .call(ops::update_deployment_profile(patch))
            .await
    }

    /// One of the deployment's documents as published, its body `None` while it has none.
    pub async fn deployment_document(
        &self,
        kind: DocumentKind,
    ) -> Result<PublishedDocument, Error> {
        self.0
            .client
            .call(ops::get_document(&kind, &GetDocumentHeaders::default()))
            .await
    }

    /// Publishes one of the deployment's documents in place of the last. Takes Manage deployment
    /// settings.
    pub async fn publish_document(
        &self,
        kind: DocumentKind,
        body: String,
    ) -> Result<PublishedDocument, Error> {
        self.0
            .client
            .call(ops::publish_document(
                &kind,
                &PublishDocumentRequest { body },
            ))
            .await
    }

    /// Withdraws one of the deployment's documents, leaving it without one. Takes Manage
    /// deployment settings.
    pub async fn withdraw_document(&self, kind: DocumentKind) -> Result<(), Error> {
        self.0.client.call(ops::withdraw_document(&kind)).await
    }

    /// Every registration invite, newest first, revoked and used up among them. Takes Manage
    /// registration invites.
    pub async fn registration_invites(&self) -> Result<Vec<RegistrationInvite>, Error> {
        Ok(self
            .0
            .client
            .call(ops::list_registration_invites())
            .await?
            .data)
    }

    /// Makes a registration invite; one naming a community also makes the caller's own invite to
    /// it, which takes Create invites there. Takes Manage registration invites.
    pub async fn create_registration_invite(
        &self,
        request: &RegistrationInviteRequest,
    ) -> Result<RegistrationInvite, Error> {
        self.0
            .client
            .call(ops::create_registration_invite(request))
            .await
    }

    /// Revokes a registration invite, which makes no more accounts. Takes Manage registration
    /// invites.
    pub async fn revoke_registration_invite(&self, code: &str) -> Result<(), Error> {
        self.0
            .client
            .call(ops::revoke_registration_invite(&code.to_owned()))
            .await
    }

    /// Where registration invites' links point: the deployment's web client, as its profile
    /// names it, or the app's own links where it cannot be read.
    pub async fn share_base(&self) -> String {
        let profile = self.0.client.deployment_profile().await;
        crate::invite_links::share_base(profile.ok().map(|profile| profile.web_client_url), None)
    }

    /// The deployment's policies. Takes Manage deployment settings.
    pub async fn deployment_settings(&self) -> Result<DeploymentSettings, Error> {
        self.0.client.call(ops::get_settings()).await
    }

    /// Changes the deployment's policies, for every server at once; the answer is the policies
    /// as written. Takes Manage deployment settings.
    pub async fn update_deployment_settings(
        &self,
        patch: &DeploymentSettingsUpdateRequest,
    ) -> Result<DeploymentSettings, Error> {
        self.0.client.call(ops::update_settings(patch)).await
    }
}
