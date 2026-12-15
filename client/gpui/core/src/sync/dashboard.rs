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
    self as ops, GetDatabaseLatencyQuery, GetGrowthQuery, ReadFileTransferLogQuery,
};
use aspen_client_api::{
    DatabaseLatency, FileOfferEntry, Fleet, Growth, JobsOverview, ProblemCode, VoiceServer,
    VoiceServerCreateRequest, VoiceServerUpdateRequest,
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
}
