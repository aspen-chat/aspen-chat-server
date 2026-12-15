//! The caller's own profile and nickname, the icons they upload for it, and reading one member
//! whom the community's sample leaves out, for a profile card.

use super::Sync;
use crate::net::{Error, FileBody, FilePut};
use aspen_client_api::Icon;
use aspen_client_api::operations as ops;
use aspen_client_api::{IconUploadInitRequest, ProblemCode, UserCommunityUpdateRequest};
use aspen_wire::message_enum::User;
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::{CommunityId, UserId};
use std::sync::Arc;

impl Sync {
    /// Changes the caller's own profile as a merge patch: any of the picture, display name,
    /// pronouns, bio, and status, `None` within clearing one. The store follows the user's
    /// update event, which the deployment publishes before it answers; the answer is the record
    /// as written.
    pub async fn update_profile(&self, patch: &UserUpdateRequest) -> Result<User, Error> {
        let me = String::from("@me");
        self.0.client.call(ops::update_user(&me, patch)).await
    }

    /// Sets the caller's nickname in a community, or clears it with `None`. Setting one takes
    /// Change nickname; clearing one's own takes nothing. The store follows the membership's
    /// update event.
    pub async fn set_nickname(
        &self,
        community: CommunityId,
        nickname: Option<String>,
    ) -> Result<(), Error> {
        let request = UserCommunityUpdateRequest {
            nickname: Some(nickname),
            ..Default::default()
        };
        self.0
            .client
            .call(ops::update_membership(&community, &request))
            .await?;
        Ok(())
    }

    /// Uploads a picture as an icon in the deployment's two phases (reserving it, sending the
    /// bytes straight to storage, and confirming it) and keeps its record, which the caller then
    /// names on their profile or a community.
    pub async fn upload_icon(&self, bytes: Vec<u8>, mime_type: &str) -> Result<Icon, Error> {
        let byte_size = bytes.len() as u64;
        let handle = self
            .0
            .client
            .call(ops::init_icon_upload(&IconUploadInitRequest {
                mime_type: mime_type.to_owned(),
                byte_size: i64::try_from(byte_size).unwrap_or(i64::MAX),
            }))
            .await?;
        let status = self
            .0
            .client
            .put_file(FilePut {
                url: handle.upload_url,
                // The type the URL is signed for: a deployment that does not say signs for the
                // type declared.
                content_type: handle.content_type.unwrap_or_else(|| mime_type.to_owned()),
                body: FileBody::Bytes(Arc::from(bytes)),
                byte_size,
                progress: Box::new(|_| {}),
            })
            .await
            .map_err(|unanswered| Error::Unreachable {
                server: self.0.client.base_url().to_owned(),
                cause: unanswered.cause,
            })?;
        if !(200..300).contains(&status) {
            return Err(Error::Status(status));
        }
        let icon = self
            .0
            .client
            .call(ops::confirm_icon_upload(&handle.id))
            .await?;
        self.write(|store| store.put_icon(icon.clone()));
        Ok(icon)
    }

    /// Reads one member's roles and nickname in a community, for someone outside its member
    /// sample, and answers whether they are a member at all.
    pub async fn load_member(&self, community: CommunityId, user: UserId) -> Result<bool, Error> {
        let since = self.0.runtime.now_ms();
        match self
            .0
            .client
            .call(ops::get_community_member(&community, &user.0.to_string()))
            .await
        {
            Ok(membership) => {
                self.write(|store| store.note_memberships(vec![membership], Some(since)));
                Ok(true)
            }
            Err(error) if error.is(ProblemCode::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }
}
