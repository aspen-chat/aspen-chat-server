//! Files on their way to the deployment for messages (`AttachmentUploads`, `uploads.ts`). An
//! upload belongs to the session, not to the message box that began it: a message may be sent
//! while its files are still uploading (`awaitUploads`), and the uploads then go on with no box
//! holding them, the deployment posting the message as the last is confirmed.
//!
//! Each upload is reserved (`POST /attachments`, a picture's size with it), its bytes sent
//! straight to storage at the URL the reservation signed ([`crate::net::Transport::put_file`]),
//! and confirmed. Once reserved its attachment's id is known, which a message may name before
//! the bytes have arrived. Once confirmed its record is the store's and the upload leaves, so
//! the store holding an attachment's record means it has arrived, and an upload still listed is
//! on its way or failed. One that fails stays, with why, until it is sent again (`retry_upload`,
//! which asks for another URL for the same attachment) or discarded.
//!
//! What an upload shows and whether it is a spoiler reach the deployment as soon as it is
//! reserved, so a message sent meanwhile carries them. The views hear of every change through
//! [`Topic::Uploads`].
//!
//! The uploads a sent message waits for are noted in the install's storage, per account
//! ([`NOTED_KEY`], the TypeScript client's list), and the next session's start finds those it is
//! not sending (`restore_uploads`): the run sending them ended, so they show failed,
//! [`FailureCause::Interrupted`], with nothing to send again, until the deployment's held
//! messages say their message is gone (`retain_uploads`).

use super::{Abort, Sync};
use crate::net::Storage;
use crate::net::{Error, FileBody, FilePut, failure_text};
use crate::store::Topic;
use aspen_client_api::operations as ops;
use aspen_client_api::{
    AttachmentUpdateRequest, AttachmentUploadHandle, AttachmentUploadInitRequest,
    AttachmentUploadRenewRequest, ProblemCode,
};
use aspen_wire::UserId;
use aspen_wire::message_enum::Attachment;
use aspen_wire::{AttachmentId, HeldMessageId};
use futures::channel::oneshot;
use futures::future::{AbortHandle, Abortable};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// The most characters of a file's name a reservation carries
/// (`app::attachment::MAX_FILE_NAME_CHARS`); a longer name is shortened before its extension.
pub const MAX_FILE_NAME_CHARS: usize = 255;

/// Names an upload on this device, before the deployment has given it an id and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UploadKey(u64);

/// A file chosen to be sent: its name, its type as the system names it, and its bytes.
#[derive(Debug, Clone)]
pub struct LocalFile {
    pub name: String,
    pub mime_type: String,
    pub byte_size: u64,
    pub body: FileBody,
}

/// A picture's size in pixels as it shows, turned as its own orientation says, declared when it
/// is reserved so readers can make room for it before it loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureSize {
    pub width: u32,
    pub height: u32,
}

/// Why an upload failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureCause {
    /// The deployment would not take it, and said why.
    Refused,
    /// The bytes did not get to storage, or the deployment did not answer.
    Unreachable,
    /// What was sending it went away before it arrived.
    Interrupted,
}

/// How an upload stands.
#[derive(Debug, Clone, PartialEq)]
pub enum UploadState {
    /// `sent` is how much of the file has reached storage, 0 to 1.
    Uploading { sent: f32 },
    Failed {
        cause: FailureCause,
        /// The deployment's own words for a refusal, in the reader's language; `None` otherwise,
        /// which the app words itself.
        reason: Option<String>,
        /// Whether `retry_upload` can send it again: its bytes are still held.
        retriable: bool,
    },
}

/// A file on its way to the deployment, or one that failed to get there.
#[derive(Debug, Clone)]
pub struct Upload {
    pub key: UploadKey,
    pub name: String,
    pub mime_type: String,
    pub byte_size: u64,
    /// The attachment it was reserved as, once the deployment has answered.
    pub attachment: Option<AttachmentId>,
    /// The bytes, while they are held here: for showing a picture before it has arrived, and
    /// for sending it again.
    pub body: Option<FileBody>,
    /// Whether a sent message waits for it, with no message box holding it.
    pub detached: bool,
    pub state: UploadState,
}

struct Entry {
    upload: Upload,
    size: Option<PictureSize>,
    /// Changes asked for before the attachment was reserved, given to the deployment once it is.
    changes: Option<AttachmentUpdateRequest>,
    /// Those waiting for the attachment's id: answered with it once reserved, and with `None`
    /// when reserving fails or the upload is discarded first.
    reserved: Vec<oneshot::Sender<Option<AttachmentId>>>,
    /// Those waiting for the attachment's record, answered once it has arrived; dropped
    /// unanswered when the upload is discarded or the session stops.
    settled: Vec<oneshot::Sender<Attachment>>,
    /// Which try is under way, so a try that a retry or a discard replaced writes nothing.
    attempt: u64,
    /// The try under way, which ends when this is dropped.
    task: Option<Abort>,
}

/// The session's uploads, held by the [`Sync`].
#[derive(Default)]
pub(super) struct Uploads {
    entries: IndexMap<UploadKey, Entry>,
    next_key: u64,
    attempts: u64,
    /// Held messages this device cancelled itself, whose files whoever asked keeps or lets go;
    /// `heldMessageCancelled` for any other means another device cancelled it.
    cancelling: HashSet<HeldMessageId>,
    /// What was last noted of this account's uploads in storage, so a change that leaves the
    /// list as it was (an upload's progress) writes nothing.
    noted: Option<Vec<Noted>>,
}

/// Where the install notes the uploads sent messages wait for, every account's in one list
/// (`STORAGE_KEY` in `uploads.ts`).
pub const NOTED_KEY: &str = "aspen.uploads.detached";

/// What storage keeps of an upload a sent message waits for (`Noted` in `uploads.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Noted {
    /// The account it is for, so one signed in here later is not shown another's.
    user_id: UserId,
    attachment_id: AttachmentId,
    name: String,
    mime_type: String,
    byte_size: u64,
}

/// What `storage` notes under [`NOTED_KEY`], each entry as written; nothing when what is there
/// is not a list.
fn noted_in(storage: &dyn Storage) -> Vec<Value> {
    storage
        .get(NOTED_KEY)
        .and_then(|kept| serde_json::from_str::<Vec<Value>>(&kept).ok())
        .unwrap_or_default()
}

/// `name` within [`MAX_FILE_NAME_CHARS`]: its stem shortened, its extension kept where the
/// extension alone leaves room.
pub fn fitted_file_name(name: &str) -> String {
    if name.chars().count() <= MAX_FILE_NAME_CHARS {
        return name.to_owned();
    }
    let extension = name
        .rfind('.')
        .filter(|&dot| dot > 0)
        .map(|dot| &name[dot..])
        .filter(|extension| extension.chars().count() < MAX_FILE_NAME_CHARS / 2)
        .unwrap_or("");
    let stem: String = name[..name.len() - extension.len()]
        .chars()
        .take(MAX_FILE_NAME_CHARS - extension.chars().count())
        .collect();
    format!("{stem}{extension}")
}

/// Why a try failed, as its state says it: the deployment's own words when it refused (a
/// problem of its own, not a failure of the server itself), and nothing otherwise.
fn failure_of(error: &Error, server: &str) -> (FailureCause, Option<String>) {
    match error {
        Error::Problem(problem)
            if problem.status >= 400 && !problem.code.is(ProblemCode::Internal) =>
        {
            (FailureCause::Refused, Some(failure_text(error, server)))
        }
        Error::Problem(_)
        | Error::Status(_)
        | Error::Unreachable { .. }
        | Error::PuzzleRefused { .. }
        | Error::Malformed { .. }
        | Error::Unrecognized { .. }
        | Error::Browser(_) => (FailureCause::Unreachable, None),
    }
}

impl Sync {
    /// Every upload under way or failed, in the order begun.
    pub fn uploads(&self) -> Vec<Upload> {
        self.0
            .uploads
            .borrow()
            .entries
            .values()
            .map(|entry| entry.upload.clone())
            .collect()
    }

    pub fn upload(&self, key: UploadKey) -> Option<Upload> {
        self.0
            .uploads
            .borrow()
            .entries
            .get(&key)
            .map(|entry| entry.upload.clone())
    }

    /// The upload reserved as `attachment`, while it is under way or failed.
    pub fn upload_of(&self, attachment: AttachmentId) -> Option<Upload> {
        self.0
            .uploads
            .borrow()
            .entries
            .values()
            .find(|entry| entry.upload.attachment == Some(attachment))
            .map(|entry| entry.upload.clone())
    }

    /// Whether an upload a sent message waits for is still on its way.
    pub fn uploads_sending(&self) -> bool {
        self.0.uploads.borrow().entries.values().any(|entry| {
            entry.upload.detached && matches!(entry.upload.state, UploadState::Uploading { .. })
        })
    }

    /// Begins uploading `file`: reserves an attachment, sends the bytes, and confirms. `size` is
    /// a picture's, which readers use to make room for it before it loads.
    pub fn add_upload(&self, file: LocalFile, size: Option<PictureSize>) -> UploadKey {
        let key = {
            let mut uploads = self.0.uploads.borrow_mut();
            uploads.next_key += 1;
            let key = UploadKey(uploads.next_key);
            uploads.entries.insert(
                key,
                Entry {
                    upload: Upload {
                        key,
                        name: fitted_file_name(&file.name),
                        mime_type: if file.mime_type.is_empty() {
                            "application/octet-stream".to_owned()
                        } else {
                            file.mime_type
                        },
                        byte_size: file.byte_size,
                        attachment: None,
                        body: Some(file.body),
                        detached: false,
                        state: UploadState::Uploading { sent: 0.0 },
                    },
                    size,
                    changes: None,
                    reserved: Vec::new(),
                    settled: Vec::new(),
                    attempt: 0,
                    task: None,
                },
            );
            key
        };
        self.run_upload(key);
        key
    }

    /// The attachment id of `key` once reserved; `None` when reserving it failed, or it was
    /// discarded first.
    pub fn upload_reserved(
        &self,
        key: UploadKey,
    ) -> impl std::future::Future<Output = Option<AttachmentId>> + 'static {
        let waiting = {
            let mut uploads = self.0.uploads.borrow_mut();
            match uploads.entries.get_mut(&key) {
                Some(entry) => match (entry.upload.attachment, &entry.upload.state) {
                    (Some(attachment), _) => Err(Some(attachment)),
                    (None, UploadState::Failed { .. }) => Err(None),
                    (None, UploadState::Uploading { .. }) => {
                        let (answer, answered) = oneshot::channel();
                        entry.reserved.push(answer);
                        Ok(answered)
                    }
                },
                None => Err(None),
            }
        };
        async move {
            match waiting {
                Ok(answered) => answered.await.ok().flatten(),
                Err(known) => known,
            }
        }
    }

    /// The attachment's record once `key` has arrived; `None` when it is discarded first, or the
    /// session stops. A failure is not an end: the upload may be sent again.
    pub fn upload_settled(
        &self,
        key: UploadKey,
    ) -> impl std::future::Future<Output = Option<Attachment>> + 'static {
        let waiting = self
            .0
            .uploads
            .borrow_mut()
            .entries
            .get_mut(&key)
            .map(|entry| {
                let (answer, answered) = oneshot::channel();
                entry.settled.push(answer);
                answered
            });
        async move {
            match waiting {
                Some(answered) => answered.await.ok(),
                None => None,
            }
        }
    }

    /// Changes what an upload shows, in its uploader's words, or whether it is a spoiler: given
    /// to the deployment at once when the attachment is reserved, and as soon as it is
    /// otherwise. Fails when the deployment refuses the change.
    pub async fn change_upload(
        &self,
        key: UploadKey,
        change: AttachmentUpdateRequest,
    ) -> Result<(), Error> {
        let reserved = {
            let mut uploads = self.0.uploads.borrow_mut();
            let Some(entry) = uploads.entries.get_mut(&key) else {
                return Ok(());
            };
            match entry.upload.attachment {
                Some(attachment) => attachment,
                None => {
                    let changes = entry.changes.get_or_insert_with(Default::default);
                    merge_change(changes, change);
                    return Ok(());
                }
            }
        };
        self.patch_attachment(reserved, &change).await.map(|_| ())
    }

    /// Changes an attachment not yet sent, which has arrived, and keeps the record as it now is.
    pub async fn update_attachment(
        &self,
        attachment: AttachmentId,
        change: AttachmentUpdateRequest,
    ) -> Result<Attachment, Error> {
        let record = self.patch_attachment(attachment, &change).await?;
        self.write(|store| {
            store.ingest(
                aspen_client_api::Included {
                    attachments: Some(vec![record.clone()]),
                    ..Default::default()
                },
                None,
            )
        });
        Ok(record)
    }

    async fn patch_attachment(
        &self,
        attachment: AttachmentId,
        change: &AttachmentUpdateRequest,
    ) -> Result<Attachment, Error> {
        self.0
            .client
            .call(ops::update_attachment(&attachment, change))
            .await
    }

    /// Sends a failed upload again: one never reserved is reserved now, and one that was is
    /// given another URL for the same attachment, so a message already waiting for it needs no
    /// change.
    pub fn retry_upload(&self, key: UploadKey) {
        {
            let mut uploads = self.0.uploads.borrow_mut();
            let Some(entry) = uploads.entries.get_mut(&key) else {
                return;
            };
            if !matches!(
                entry.upload.state,
                UploadState::Failed {
                    retriable: true,
                    ..
                }
            ) {
                return;
            }
            entry.upload.state = UploadState::Uploading { sent: 0.0 };
        }
        self.uploads_changed();
        self.run_upload(key);
    }

    /// Marks `keys` as uploads a sent message waits for: they go on with no message box holding
    /// them.
    pub fn detach_uploads(&self, keys: &[UploadKey]) {
        self.set_detached(keys, true);
    }

    /// Marks `keys` as a message box's again, a sent message waiting for them no more.
    pub fn attach_uploads(&self, keys: &[UploadKey]) {
        self.set_detached(keys, false);
    }

    fn set_detached(&self, keys: &[UploadKey], detached: bool) {
        {
            let mut uploads = self.0.uploads.borrow_mut();
            for key in keys {
                if let Some(entry) = uploads.entries.get_mut(key) {
                    entry.upload.detached = detached;
                }
            }
        }
        self.uploads_changed();
    }

    /// Stops and forgets an upload, and asks the deployment to delete what it reserved: for a
    /// file taken out of the box, or a message deleted before its files arrived.
    pub fn discard_upload(&self, key: UploadKey) {
        let Some(entry) = self.0.uploads.borrow_mut().entries.shift_remove(&key) else {
            return;
        };
        let reserved = entry.upload.attachment;
        drop(entry);
        self.uploads_changed();
        if let Some(attachment) = reserved {
            let client = self.0.client.clone();
            self.spawn(async move {
                if let Err(error) = client.call(ops::delete_attachment(&attachment)).await {
                    log::info!("deleting an upload let go failed: {error}");
                }
            });
        }
    }

    /// [`Sync::discard_upload`] for each upload reserved as one of `attachments`.
    pub fn discard_attachment_uploads(&self, attachments: &[AttachmentId]) {
        let keys: Vec<UploadKey> = self
            .0
            .uploads
            .borrow()
            .entries
            .values()
            .filter(|entry| {
                entry
                    .upload
                    .attachment
                    .is_some_and(|attachment| attachments.contains(&attachment))
            })
            .map(|entry| entry.upload.key)
            .collect();
        for key in keys {
            self.discard_upload(key);
        }
    }

    /// Notes that this device is cancelling `held`, whose files whoever asked keeps or lets go
    /// (`heldMessageCancelled` then discards nothing), until `cancelled_by_me` is told of it.
    pub(super) fn cancelling(&self, held: HeldMessageId) {
        self.0.uploads.borrow_mut().cancelling.insert(held);
    }

    /// Whether `held` was cancelled by this device, forgetting that it was.
    pub(super) fn cancelled_by_me(&self, held: HeldMessageId) -> bool {
        self.0.uploads.borrow_mut().cancelling.remove(&held)
    }

    /// Lets go of every upload a sent message waited for whose attachment is not among
    /// `waited_for`, the files of the messages the deployment still holds for their uploads:
    /// its message was posted, cancelled, or dropped while this sync was not listening.
    pub(super) fn retain_uploads(&self, waited_for: &HashSet<AttachmentId>) {
        let gone: Vec<UploadKey> = self
            .0
            .uploads
            .borrow()
            .entries
            .values()
            .filter(|entry| {
                entry.upload.detached
                    && entry
                        .upload
                        .attachment
                        .is_some_and(|attachment| !waited_for.contains(&attachment))
            })
            .map(|entry| entry.upload.key)
            .collect();
        if gone.is_empty() {
            return;
        }
        {
            let mut uploads = self.0.uploads.borrow_mut();
            for key in gone {
                uploads.entries.shift_remove(&key);
            }
        }
        self.uploads_changed();
    }

    /// Stops every upload, as the session ends; nothing is deleted, and what is noted of the
    /// uploads sent messages wait for stays, for the next session to find.
    pub(super) fn stop_uploads(&self) {
        let stopped = std::mem::take(&mut *self.0.uploads.borrow_mut());
        if stopped.entries.is_empty() {
            return;
        }
        drop(stopped);
        self.tell_uploads();
    }

    /// Finds the uploads noted for this account that this session is not sending: the run that
    /// sent them ended first. Each shows failed, cut off, with nothing to send again. Call as
    /// the session starts, before the deployment's held messages are read, which let go of
    /// those whose message is gone.
    pub(super) fn restore_uploads(&self) {
        let Some(user) = self.0.client.session().map(|session| session.user_id) else {
            return;
        };
        let storage = self.0.preferences.store.borrow().storage();
        let found: Vec<Noted> = noted_in(&*storage)
            .into_iter()
            .filter_map(|entry| serde_json::from_value::<Noted>(entry).ok())
            .filter(|noted| noted.user_id == user)
            .collect();
        let mut restored = false;
        {
            let mut uploads = self.0.uploads.borrow_mut();
            for noted in found {
                let known = uploads
                    .entries
                    .values()
                    .any(|entry| entry.upload.attachment == Some(noted.attachment_id));
                if known {
                    continue;
                }
                uploads.next_key += 1;
                let key = UploadKey(uploads.next_key);
                uploads.entries.insert(
                    key,
                    Entry {
                        upload: Upload {
                            key,
                            name: noted.name,
                            mime_type: noted.mime_type,
                            byte_size: noted.byte_size,
                            attachment: Some(noted.attachment_id),
                            body: None,
                            detached: true,
                            state: UploadState::Failed {
                                cause: FailureCause::Interrupted,
                                reason: None,
                                retriable: false,
                            },
                        },
                        size: None,
                        changes: None,
                        reserved: Vec::new(),
                        settled: Vec::new(),
                        attempt: 0,
                        task: None,
                    },
                );
                restored = true;
            }
        }
        if restored {
            self.uploads_changed();
        }
    }

    fn uploads_changed(&self) {
        self.note_uploads();
        self.tell_uploads();
    }

    fn tell_uploads(&self) {
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            listener.changed(&[Topic::Uploads]);
        }
    }

    /// Writes down the uploads sent messages wait for, in place of those noted for this account,
    /// when they differ from what was last noted.
    fn note_uploads(&self) {
        let Some(user) = self.0.client.session().map(|session| session.user_id) else {
            return;
        };
        let mine: Vec<Noted> = {
            let mut uploads = self.0.uploads.borrow_mut();
            let mine: Vec<Noted> = uploads
                .entries
                .values()
                .filter(|entry| entry.upload.detached)
                .filter_map(|entry| {
                    Some(Noted {
                        user_id: user,
                        attachment_id: entry.upload.attachment?,
                        name: entry.upload.name.clone(),
                        mime_type: entry.upload.mime_type.clone(),
                        byte_size: entry.upload.byte_size,
                    })
                })
                .collect();
            if uploads.noted.as_ref() == Some(&mine) {
                return;
            }
            uploads.noted = Some(mine.clone());
            mine
        };
        let storage = self.0.preferences.store.borrow().storage();
        let user_value = serde_json::to_value(user).unwrap_or(Value::Null);
        let mut all: Vec<Value> = noted_in(&*storage)
            .into_iter()
            .filter(|entry| entry.get("userId") != Some(&user_value))
            .collect();
        all.extend(
            mine.iter()
                .filter_map(|noted| serde_json::to_value(noted).ok()),
        );
        if all.is_empty() {
            storage.remove(NOTED_KEY);
        } else if let Ok(written) = serde_json::to_string(&all) {
            storage.set(NOTED_KEY, &written);
        }
    }

    /// Runs a try of `key`'s upload, in place of any under way.
    fn run_upload(&self, key: UploadKey) {
        let attempt = {
            let mut uploads = self.0.uploads.borrow_mut();
            uploads.attempts += 1;
            uploads.attempts
        };
        let (handle, registration) = AbortHandle::new_pair();
        {
            let mut uploads = self.0.uploads.borrow_mut();
            let Some(entry) = uploads.entries.get_mut(&key) else {
                return;
            };
            entry.attempt = attempt;
            entry.task = Some(Abort(handle));
        }
        let sync = self.clone();
        self.spawn(async move {
            let _ = Abortable::new(sync.try_upload(key, attempt), registration).await;
        });
    }

    /// Whether `attempt` is still `key`'s try under way.
    fn trying(&self, key: UploadKey, attempt: u64) -> bool {
        self.0
            .uploads
            .borrow()
            .entries
            .get(&key)
            .is_some_and(|entry| entry.attempt == attempt)
    }

    async fn try_upload(self, key: UploadKey, attempt: u64) {
        let outcome = self.reserve_and_send(key, attempt).await;
        if !self.trying(key, attempt) {
            return;
        }
        match outcome {
            Ok(record) => {
                let settled = self
                    .0
                    .uploads
                    .borrow_mut()
                    .entries
                    .shift_remove(&key)
                    .map(|entry| entry.settled)
                    .unwrap_or_default();
                // The record arrives in the store as the upload leaves, so whoever watches sees
                // one or the other, never neither.
                self.write(|store| {
                    store.ingest(
                        aspen_client_api::Included {
                            attachments: Some(vec![record.clone()]),
                            ..Default::default()
                        },
                        None,
                    )
                });
                for waiting in settled {
                    let _ = waiting.send(record.clone());
                }
                self.uploads_changed();
            }
            Err(error) => {
                let (cause, reason) = failure_of(&error, self.0.client.base_url());
                log::info!("an upload failed: {error}");
                {
                    let mut uploads = self.0.uploads.borrow_mut();
                    if let Some(entry) = uploads.entries.get_mut(&key) {
                        entry.upload.state = UploadState::Failed {
                            cause,
                            reason,
                            retriable: entry.upload.body.is_some(),
                        };
                        entry.task = None;
                        for waiting in entry.reserved.drain(..) {
                            let _ = waiting.send(entry.upload.attachment);
                        }
                    }
                }
                self.uploads_changed();
            }
        }
    }

    async fn reserve_and_send(&self, key: UploadKey, attempt: u64) -> Result<Attachment, Error> {
        let (upload, size) = {
            let uploads = self.0.uploads.borrow();
            // Discarded before the try began: what it answers is never read (`trying`).
            let Some(entry) = uploads.entries.get(&key) else {
                return Err(Error::Status(0));
            };
            (entry.upload.clone(), entry.size)
        };
        let handle = match upload.attachment {
            Some(attachment) => {
                self.0
                    .client
                    .call(ops::renew_attachment_upload(
                        &attachment,
                        &AttachmentUploadRenewRequest {
                            byte_size: i64::try_from(upload.byte_size).unwrap_or(i64::MAX),
                        },
                    ))
                    .await?
            }
            None => self.reserve(&upload, size, key, attempt).await?,
        };
        self.send_bytes(key, attempt, &upload, handle).await
    }

    /// Reserves `upload`'s attachment, answers those waiting for its id, and gives the
    /// deployment the changes asked for meanwhile.
    async fn reserve(
        &self,
        upload: &Upload,
        size: Option<PictureSize>,
        key: UploadKey,
        attempt: u64,
    ) -> Result<AttachmentUploadHandle, Error> {
        let request = AttachmentUploadInitRequest {
            byte_size: i64::try_from(upload.byte_size).unwrap_or(i64::MAX),
            description: None,
            file_name: upload
                .name
                .as_str()
                .try_into()
                .expect("a fitted name is within the limit"),
            height: size.and_then(|size| i32::try_from(size.height).ok()),
            mime_type: upload.mime_type.clone(),
            spoiler: None,
            width: size.and_then(|size| i32::try_from(size.width).ok()),
        };
        let handle = self
            .0
            .client
            .call(ops::init_attachment_upload(&request))
            .await?;
        if !self.trying(key, attempt) {
            return Ok(handle);
        }
        let changes = {
            let mut uploads = self.0.uploads.borrow_mut();
            let entry = uploads
                .entries
                .get_mut(&key)
                .expect("the try under way has its entry");
            entry.upload.attachment = Some(handle.id);
            for waiting in entry.reserved.drain(..) {
                let _ = waiting.send(Some(handle.id));
            }
            entry.changes.take()
        };
        self.uploads_changed();
        if let Some(changes) = changes {
            // A change that fails to reach the deployment now is given again as the message is
            // sent.
            if let Err(error) = self.patch_attachment(handle.id, &changes).await {
                log::info!("a change to an upload failed: {error}");
            }
        }
        Ok(handle)
    }

    /// Sends the bytes to the URL `handle` signs, telling how far they have come, and confirms
    /// them.
    async fn send_bytes(
        &self,
        key: UploadKey,
        attempt: u64,
        upload: &Upload,
        handle: AttachmentUploadHandle,
    ) -> Result<Attachment, Error> {
        // Every upload begun here holds its bytes until it leaves.
        let Some(body) = upload.body.clone() else {
            return Err(Error::Status(0));
        };
        let weak = std::rc::Rc::downgrade(&self.0);
        let total = upload.byte_size;
        let progress = Box::new(move |sent: u64| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let sync = Sync(inner);
            {
                let mut uploads = sync.0.uploads.borrow_mut();
                let Some(entry) = uploads.entries.get_mut(&key) else {
                    return;
                };
                if entry.attempt != attempt {
                    return;
                }
                let fraction = if total == 0 {
                    0.0
                } else {
                    (sent as f64 / total as f64).min(1.0) as f32
                };
                entry.upload.state = UploadState::Uploading { sent: fraction };
            }
            sync.uploads_changed();
        });
        let status = self
            .0
            .client
            .put_file(FilePut {
                url: handle.upload_url,
                // The type the URL is signed for: a deployment that does not say signs for the
                // file's own.
                content_type: handle
                    .content_type
                    .unwrap_or_else(|| upload.mime_type.clone()),
                body,
                byte_size: total,
                progress,
            })
            .await
            .map_err(|unanswered| Error::Unreachable {
                server: self.0.client.base_url().to_owned(),
                cause: unanswered.cause,
            })?;
        if !(200..300).contains(&status) {
            return Err(Error::Status(status));
        }
        self.0
            .client
            .call(ops::confirm_attachment_upload(&handle.id))
            .await
    }
}

/// Lays `change` over `onto`, each field it sets replacing what `onto` had.
fn merge_change(onto: &mut AttachmentUpdateRequest, change: AttachmentUpdateRequest) {
    let AttachmentUpdateRequest {
        description,
        spoiler,
    } = change;
    if description.is_some() {
        onto.description = description;
    }
    if spoiler.is_some() {
        onto.spoiler = spoiler;
    }
}
