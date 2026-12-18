//! The files the next message carries (`Composer.tsx`'s pending files): attached by the Attach a
//! file button, pasted, or dropped on the conversation, each shown in a tray above the box with
//! its picture, name, and how far it has uploaded, to be removed, marked a spoiler, or described.
//!
//! Each file is the session's upload (`Sync::add_upload`) as soon as it is attached, and the
//! box follows it: ready once its record arrives, failed (and let go, since the box sends none
//! again) when it fails. A message may be sent before its files have arrived: those still on
//! their way are named by the attachments the deployment reserved for them and handed over to
//! the session, which sees them through with no box holding them, and taken back should the
//! message be refused. A box that goes lets go of the uploads it still holds; the draft keeps
//! the files that arrived.
//!
//! A picture shows from its own bytes on this device (`Media::hold_local`) until it leaves the
//! tray, or from the deployment's copy for a draft's files.

use super::Composer;
use super::describe::Describe;
use crate::dialogs::Enter;
use crate::gallery::Gallery;
use crate::icons::{Icon, Weight};
use crate::media::{Fit, Media, Seen};
use crate::motion::Appear;
use aspen_client_api::AttachmentUpdateRequest;
use aspen_client_core::composer::transferred::{carried_name, names_only};
use aspen_client_core::i18n::tr;
use aspen_client_core::media::{Picture, describable, is_image_type, picture_src};
use aspen_client_core::net::{FileBody, Runtime as _};
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::{LocalFile, PictureSize, UploadKey, UploadState};
use aspen_wire::AttachmentId;
use aspen_wire::message_enum::Attachment;
use aspen_wire::permissions::Permissions;
use futures::future::{self, FutureExt as _, LocalBoxFuture};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme, Icon as Glyph, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The type a paste too long for a message is attached as. Its charset is named, so whoever
/// opens it reads text in any script as written (`PASTED_TEXT_TYPE`).
const PASTED_TEXT_TYPE: &str = "text/plain;charset=utf-8";

/// The side of a file's picture in the tray (`h-14 w-14`).
const THUMBNAIL: Rems = rems(3.5);

/// A file the next message carries.
pub(super) struct Pending {
    /// Names it in the tray, for as long as it is there.
    id: u64,
    name: String,
    mime_type: String,
    /// What it shows, in the caller's words, and whether it is a spoiler, as the caller last
    /// chose; the deployment is given them as soon as it can be.
    description: String,
    spoiler: bool,
    /// Where its picture is read from: its bytes on this device, or the deployment's copy.
    thumbnail: Option<Thumbnail>,
    state: State,
    /// Follows its upload, for as long as it is in the tray.
    _following: Vec<Task<()>>,
}

struct Thumbnail {
    src: String,
    /// Whether `src` is held by `Media::hold_local`, to be let go with the file.
    local: bool,
}

enum State {
    /// Its picture is being measured, before its upload begins.
    Starting,
    Uploading {
        upload: UploadKey,
        /// The attachment the deployment reserved for it, once it has.
        attachment: Option<AttachmentId>,
    },
    Ready(Attachment),
    /// Why it could not be uploaded; it is no longer an upload.
    Failed(String),
}

impl Pending {
    /// A file of the draft, which arrived before the box last went.
    fn arrived(id: u64, attachment: Attachment, loopback: bool) -> Pending {
        Pending {
            id,
            name: attachment.file_name.clone(),
            mime_type: attachment.mime_type.clone(),
            description: attachment.description.clone().unwrap_or_default(),
            spoiler: attachment.spoiler,
            thumbnail: picture_src(&attachment, false, loopback)
                .map(|src| Thumbnail { src, local: false }),
            state: State::Ready(attachment),
            _following: Vec::new(),
        }
    }

    fn upload(&self) -> Option<UploadKey> {
        match self.state {
            State::Uploading { upload, .. } => Some(upload),
            State::Starting | State::Ready(_) | State::Failed(_) => None,
        }
    }
}

/// A change to a file in the tray.
#[derive(Clone)]
pub(super) enum Change {
    Description(String),
    Spoiler(bool),
}

impl Change {
    fn request(&self) -> AttachmentUpdateRequest {
        match self {
            Change::Description(description) => AttachmentUpdateRequest {
                description: Some((!description.is_empty()).then(|| description.clone())),
                spoiler: None,
            },
            Change::Spoiler(spoiler) => AttachmentUpdateRequest {
                description: None,
                spoiler: Some(*spoiler),
            },
        }
    }
}

/// What a message names of the box's files, in the order they were attached.
pub(super) enum Named {
    Arrived(AttachmentId),
    /// Still on its way: named once the deployment has reserved it, which the future tells
    /// (`None` where reserving it failed).
    Uploading(UploadKey, LocalBoxFuture<'static, Option<AttachmentId>>),
}

impl Composer {
    /// The draft's files, which arrived before the box last went, as the tray holds them.
    pub(super) fn files_of_draft(&mut self, attachments: Vec<Attachment>) {
        let loopback = self.sync.client().loopback_plain_text();
        for attachment in attachments {
            let id = self.next_file_id();
            self.files.push(Pending::arrived(id, attachment, loopback));
        }
    }

    /// The files of a message taken back into the box, in the order it named them: those that
    /// arrived (`arrived`) as they are, and those still on their way from this device as the
    /// box's uploads again, followed from where they have come, so no byte is sent twice. Every
    /// one is here, or the message could not have been taken back (`taken_back`'s caller checks).
    pub(super) fn files_taken_back(
        &mut self,
        named: &[AttachmentId],
        arrived: Vec<Attachment>,
        cx: &mut Context<Self>,
    ) {
        let loopback = self.sync.client().loopback_plain_text();
        let mut handed_back = Vec::new();
        for attachment in named {
            let id = self.next_file_id();
            if let Some(record) = arrived.iter().find(|record| record.id == *attachment) {
                self.files
                    .push(Pending::arrived(id, record.clone(), loopback));
                continue;
            }
            let Some(upload) = self.sync.upload_of(*attachment) else {
                continue;
            };
            let thumbnail = upload
                .body
                .as_ref()
                .filter(|_| is_image_type(&upload.mime_type))
                .map(|body| Thumbnail {
                    src: Media::global(cx).hold_local(body.clone()),
                    local: true,
                });
            self.files.push(Pending {
                id,
                name: file_name_shown(&upload.name),
                mime_type: upload.mime_type.clone(),
                description: String::new(),
                spoiler: false,
                thumbnail,
                state: State::Uploading {
                    upload: upload.key,
                    attachment: Some(*attachment),
                },
                _following: Vec::new(),
            });
            handed_back.push(upload.key);
            self.follow(id, upload.key, cx);
        }
        self.take_over(&handed_back, cx);
    }

    fn next_file_id(&mut self) -> u64 {
        self.next_file += 1;
        self.next_file
    }

    /// Whether the caller may attach files here.
    pub(super) fn may_attach(&self, store: &RecordStore) -> bool {
        store
            .channel_access(self.channel)
            .contains(Permissions::ATTACH_FILES)
    }

    /// Whether the box holds a file a message would carry: one arrived or on its way.
    pub(super) fn has_files_to_send(&self) -> bool {
        self.files
            .iter()
            .any(|file| !matches!(file.state, State::Failed(_)))
    }

    /// Whether a file's picture is still being measured, before its upload begins.
    pub(super) fn files_starting(&self) -> bool {
        self.files
            .iter()
            .any(|file| matches!(file.state, State::Starting))
    }

    /// The arrived files, which the draft keeps.
    pub(super) fn arrived_files(&self) -> Vec<Attachment> {
        self.files
            .iter()
            .filter_map(|file| match &file.state {
                State::Ready(attachment) => Some(attachment.clone()),
                State::Starting | State::Uploading { .. } | State::Failed(_) => None,
            })
            .collect()
    }

    /// What a message sent now names of the box's files: those arrived, and those on their way.
    /// A file that failed is left out.
    ///
    /// An upload leaves the session as it arrives, a moment before this box hears of it, and the
    /// session knows no attachment of one that left. So one reserved is named by what the box
    /// noted, and one not yet reserved is asked about here, while the session still has it, rather
    /// than by whoever reads the answer.
    pub(super) fn files_named(&self) -> Vec<Named> {
        self.files
            .iter()
            .filter_map(|file| match &file.state {
                State::Ready(attachment) => Some(Named::Arrived(attachment.id)),
                State::Uploading { upload, attachment } => Some(Named::Uploading(
                    *upload,
                    match *attachment {
                        Some(reserved) => future::ready(Some(reserved)).boxed_local(),
                        None => self.sync.upload_reserved(*upload).boxed_local(),
                    },
                )),
                State::Starting | State::Failed(_) => None,
            })
            .collect()
    }

    /// The changes to the arrived files the deployment has not been given: one made just as a
    /// file's upload ended, or one whose saving failed. They are given before the message that
    /// carries the files (`saveFileChanges`).
    pub(super) fn unsaved_file_changes(&self) -> Vec<(AttachmentId, AttachmentUpdateRequest)> {
        self.files
            .iter()
            .filter_map(|file| {
                let State::Ready(record) = &file.state else {
                    return None;
                };
                let described = file.description != record.description.clone().unwrap_or_default();
                let spoiled = file.spoiler != record.spoiler;
                (described || spoiled).then(|| {
                    (
                        record.id,
                        AttachmentUpdateRequest {
                            description: described.then(|| {
                                (!file.description.is_empty()).then(|| file.description.clone())
                            }),
                            spoiler: spoiled.then_some(file.spoiler),
                        },
                    )
                })
            })
            .collect()
    }

    /// Takes all a paste carries that a message can: its files are attached, and its text is
    /// written in where the caller is writing, unless it goes as a file because it would take
    /// the message past its limit, or only names the files. Whether the paste was taken; the
    /// box writes the clipboard's text in itself when it was not.
    pub(super) fn pasted(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = self.io.local_time(self.io.now_ms());
        let mut files = Vec::new();
        let mut carried_names = Vec::new();
        let mut text = String::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::String(string) => text.push_str(string.text()),
                ClipboardEntry::Image(image) => {
                    let mime_type = picture_type(image.format);
                    files.push(LocalFile {
                        name: carried_name("", mime_type, &tr::pasted_image_stem(), at),
                        mime_type: mime_type.to_owned(),
                        byte_size: image.bytes.len() as u64,
                        body: FileBody::Bytes(image.bytes.clone().into()),
                    });
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        if let Some(name) = path.file_name() {
                            carried_names.push(name.to_string_lossy().into_owned());
                        }
                        files.extend(local_file(path));
                    }
                }
            }
        }
        let names: Vec<&str> = carried_names.iter().map(String::as_str).collect();
        if names_only(&text, &names) {
            text.clear();
        }
        let replaced = {
            let input = self.field.input.read(cx);
            let range = input.selected_range();
            input.value()[range].to_owned()
        };
        let as_file = self.attaches_as_file(&text, &replaced);
        if files.is_empty() && !as_file {
            return false;
        }
        if as_file {
            files.push(text_file(std::mem::take(&mut text)));
        }
        if !self.attach_all(files, window, cx) {
            // The box writes the clipboard's text in as ever.
            return false;
        }
        if !text.is_empty() {
            self.write_in(&text, window, cx);
        }
        true
    }

    /// Takes all a drop on the conversation carries, as a paste would be taken.
    pub fn dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<LocalFile> = paths
            .paths()
            .iter()
            .filter_map(|path| local_file(path))
            .collect();
        if !files.is_empty() {
            self.attach_all(files, window, cx);
        }
        self.focus(window, cx);
    }

    /// Whether `text` written over `replaced` would take the message past the deployment's
    /// limit, and so is attached as a file instead, so it can still be sent whole. Where the
    /// caller may not attach files, or the message carries all it may, it is written in and the
    /// length note says it is too long.
    fn attaches_as_file(&self, text: &str, replaced: &str) -> bool {
        let Some(limits) = self.sync.client().known_limits() else {
            return false;
        };
        let length =
            aspen_client_core::composer::message_length(&self.field.encoded(&self.sync.store()));
        !text.is_empty()
            && self.may_attach(&self.sync.store())
            && self.files.len() < limits.message_attachments as usize
            && length - replaced.chars().count().min(length) + text.chars().count()
                > limits.message_chars as usize
    }

    /// Writes `text` in over the box's selection.
    fn write_in(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .input
            .update(cx, |input, cx| input.replace(text.to_owned(), window, cx));
    }

    /// Asks for files to attach: the system's own picker natively, the browser's on the web.
    pub(super) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: None,
            });
            cx.spawn_in(window, async move |composer, cx| {
                let paths = match picked.await {
                    Ok(Ok(Some(paths))) => paths,
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(error)) => {
                        let _ = composer.update(cx, |composer, cx| {
                            composer.error = Some(tr::context_menu::file_failed(error.to_string()));
                            cx.notify();
                        });
                        return;
                    }
                };
                let files: Vec<LocalFile> =
                    paths.iter().filter_map(|path| local_file(path)).collect();
                let _ = composer.update_in(cx, |composer, window, cx| {
                    composer.attach_all(files, window, cx);
                    composer.focus(window, cx);
                });
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            let picking = self.io.pick_files();
            cx.spawn_in(window, async move |composer, cx| {
                let picked = picking.await;
                let _ = composer.update_in(cx, |composer, window, cx| {
                    match picked {
                        Ok(files) => {
                            composer.attach_all(files, window, cx);
                        }
                        Err(error) => {
                            composer.error = Some(tr::context_menu::file_failed(error));
                        }
                    }
                    composer.focus(window, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Attaches `files`, or says why they cannot be: the caller may not attach files here.
    /// Whether they were taken.
    pub(super) fn attach_all(
        &mut self,
        files: Vec<LocalFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.may_attach(&self.sync.store()) {
            self.error = Some(tr::attaching_not_allowed());
            cx.notify();
            return false;
        }
        self.upload(files, window, cx);
        true
    }

    /// Begins uploading `chosen`, as many as the message may still carry; past that, says how
    /// many it may.
    fn upload(&mut self, chosen: Vec<LocalFile>, window: &mut Window, cx: &mut Context<Self>) {
        let most = self
            .sync
            .client()
            .known_limits()
            .map_or(usize::MAX, |limits| limits.message_attachments as usize);
        let room = most.saturating_sub(self.files.len());
        if chosen.len() > room {
            self.error = Some(tr::too_many_attachments(most));
        }
        for file in chosen.into_iter().take(room) {
            let id = self.next_file_id();
            let picture = is_image_type(&file.mime_type);
            let thumbnail = picture.then(|| Thumbnail {
                src: Media::global(cx).hold_local(file.body.clone()),
                local: true,
            });
            let (name, mime_type) = (file_name_shown(&file.name), file.mime_type.clone());
            let measuring = cx.background_executor().spawn({
                let body = file.body.clone();
                async move { picture.then(|| crate::media::measure(&body)).flatten() }
            });
            let starting = cx.spawn_in(window, async move |composer, cx| {
                let size = measuring.await;
                let _ = composer.update_in(cx, |composer, window, cx| {
                    composer.begin(id, file, size, window, cx)
                });
            });
            self.files.push(Pending {
                id,
                name,
                mime_type,
                description: String::new(),
                spoiler: false,
                thumbnail,
                state: State::Starting,
                _following: vec![starting],
            });
        }
        cx.notify();
    }

    /// Begins the upload of the file `id` once its picture is measured, gives it what the caller
    /// chose of it meanwhile, and follows it.
    fn begin(
        &mut self,
        id: u64,
        file: LocalFile,
        size: Option<PictureSize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.files.iter().position(|pending| pending.id == id) else {
            return;
        };
        let upload = self.sync.add_upload(file, size);
        let pending = &mut self.files[at];
        pending.state = State::Uploading {
            upload,
            attachment: None,
        };
        let early = AttachmentUpdateRequest {
            description: (!pending.description.is_empty())
                .then(|| Some(pending.description.clone())),
            spoiler: pending.spoiler.then_some(true),
        };
        if early.description.is_some() || early.spoiler.is_some() {
            // A change that fails to reach the deployment now is given again on sending.
            let sync = self.sync.clone();
            cx.spawn(async move |_, _| {
                if let Err(error) = sync.change_upload(upload, early).await {
                    log::info!("a change to a file being attached failed: {error}");
                }
            })
            .detach();
        }
        self.follow(id, upload, cx);
        // A send asked for while a picture was measured goes once every file has begun.
        if self.send_waiting && !self.files_starting() {
            self.send_waiting = false;
            self.send(window, cx);
        }
        cx.notify();
    }

    /// Follows the upload of the file `id` to its end for the box: its attachment noted once
    /// reserved, and ready once it arrives. Its failures are taken in `uploads_changed`.
    fn follow(&mut self, id: u64, upload: UploadKey, cx: &mut Context<Self>) {
        let reserved = self.sync.upload_reserved(upload);
        let reserving = cx.spawn(async move |composer, cx| {
            let Some(attachment) = reserved.await else {
                return;
            };
            let _ = composer.update(cx, |composer, _| {
                if let Some(State::Uploading {
                    upload: held,
                    attachment: noted,
                }) = composer.file_mut(id).map(|file| &mut file.state)
                    && *held == upload
                {
                    *noted = Some(attachment);
                }
            });
        });
        let settled = self.sync.upload_settled(upload);
        let settling = cx.spawn(async move |composer, cx| {
            let Some(record) = settled.await else {
                return;
            };
            let _ = composer.update(cx, |composer, cx| {
                let Some(file) = composer.file_mut(id) else {
                    return;
                };
                if file.upload() != Some(upload) {
                    return;
                }
                file.state = State::Ready(record);
                composer.note_draft(cx);
                cx.notify();
            });
        });
        if let Some(file) = self.file_mut(id) {
            file._following = vec![reserving, settling];
        }
    }

    fn file_mut(&mut self, id: u64) -> Option<&mut Pending> {
        self.files.iter_mut().find(|file| file.id == id)
    }

    /// Takes in what the session's uploads say: a file of the box's that failed is let go, and
    /// shows why, since the box sends none again. One a sent message waits for is the
    /// session's, not the box's.
    pub(super) fn uploads_changed(&mut self, cx: &mut Context<Self>) {
        for at in 0..self.files.len() {
            let Some(key) = self.files[at].upload() else {
                continue;
            };
            let Some(upload) = self.sync.upload(key) else {
                continue;
            };
            if upload.detached {
                continue;
            }
            if let UploadState::Failed { reason, .. } = upload.state {
                self.sync.discard_upload(key);
                self.files[at].state = State::Failed(reason.unwrap_or_else(tr::upload_unreachable));
                cx.notify();
            }
        }
    }

    /// Hands the uploads a message is sent before the end of over to the session, which sees
    /// them through with no box holding them.
    pub(super) fn hand_over(&self, uploads: &[UploadKey]) {
        self.sync.detach_uploads(uploads);
    }

    /// Takes back the uploads handed over for a message the deployment then refused, each the
    /// box's again as far as it has come since.
    pub(super) fn take_over(&mut self, uploads: &[UploadKey], cx: &mut Context<Self>) {
        self.sync.attach_uploads(uploads);
        self.uploads_changed(cx);
    }

    /// Changes a file as the caller chose, and gives the change to the deployment: at once for
    /// one reserved or arrived, and once it is reserved otherwise. A change the deployment
    /// refuses is said, and given again as the message is sent.
    fn change_file(&mut self, id: u64, change: Change, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let Some(file) = self.file_mut(id) else {
            return;
        };
        match &change {
            Change::Description(description) => file.description.clone_from(description),
            Change::Spoiler(spoiler) => file.spoiler = *spoiler,
        }
        let failed = match &change {
            Change::Description(_) => tr::describe_failed as fn(String) -> String,
            Change::Spoiler(_) => tr::spoiler_failed,
        };
        let request = change.request();
        match &file.state {
            // Given once its upload begins (`begin`).
            State::Starting | State::Failed(_) => {}
            State::Uploading { upload, .. } => {
                let upload = *upload;
                cx.spawn(async move |composer, cx| {
                    if let Err(error) = sync.change_upload(upload, request).await {
                        let _ = composer.update(cx, |composer, cx| {
                            composer.error = Some(failed(crate::failure::failure_text(
                                &error,
                                composer.sync.client().base_url(),
                            )));
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            State::Ready(record) => {
                let attachment = record.id;
                cx.spawn(async move |composer, cx| {
                    let updated = sync.update_attachment(attachment, request).await;
                    let _ = composer.update(cx, |composer, cx| {
                        match updated {
                            Ok(record) => {
                                if let Some(file) = composer.file_mut(id)
                                    && let State::Ready(held) = &mut file.state
                                    && held.id == record.id
                                {
                                    *held = record;
                                }
                                composer.note_draft(cx);
                            }
                            Err(error) => {
                                composer.error = Some(failed(crate::failure::failure_text(
                                    &error,
                                    composer.sync.client().base_url(),
                                )));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// Takes a file out of the tray, letting go of its upload.
    fn remove_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(at) = self.files.iter().position(|file| file.id == id) else {
            return;
        };
        let file = self.files.remove(at);
        if let Some(upload) = file.upload() {
            self.sync.discard_upload(upload);
        }
        release(&file, cx);
        self.note_draft(cx);
        cx.notify();
    }

    /// Empties the tray once its files went with a message: their uploads are the session's.
    pub(super) fn clear_files(&mut self, cx: &mut App) {
        for file in std::mem::take(&mut self.files) {
            release(&file, cx);
        }
    }

    /// Lets go of what the box holds as it goes: the uploads still its own, and the pictures
    /// read from this device. The draft keeps the files that arrived.
    pub(super) fn let_go_of_files(&mut self, cx: &mut App) {
        for file in std::mem::take(&mut self.files) {
            if let Some(upload) = file.upload()
                && self
                    .sync
                    .upload(upload)
                    .is_some_and(|upload| !upload.detached)
            {
                self.sync.discard_upload(upload);
            }
            release(&file, cx);
        }
    }

    /// Whether the tray shows the picture at `url`, which arrived.
    pub(super) fn shows_picture(&self, url: &str) -> bool {
        self.files.iter().any(|file| {
            file.thumbnail
                .as_ref()
                .is_some_and(|thumbnail| thumbnail.src == url)
        })
    }

    /// The box's pictures, shown whole from their own bytes (or the deployment's, for a draft's
    /// files), whether or not they have arrived. The caller's own spoilers are shown to them.
    fn pictures(&self) -> Vec<(u64, Picture)> {
        self.files
            .iter()
            .filter_map(|file| {
                let thumbnail = file.thumbnail.as_ref()?;
                Some((
                    file.id,
                    Picture {
                        src: thumbnail.src.clone(),
                        name: file.name.clone(),
                        attachment: None,
                        width: None,
                        height: None,
                        description: (!file.description.is_empty())
                            .then(|| file.description.clone()),
                        preview: None,
                        shown: None,
                        spoiler: false,
                    },
                ))
            })
            .collect()
    }

    fn view_file(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let pictures = self.pictures();
        let Some(at) = pictures.iter().position(|(file, _)| *file == id) else {
            return;
        };
        let pictures: Rc<Vec<Picture>> = Rc::new(pictures.into_iter().map(|(_, p)| p).collect());
        let on_close = self.this.clone();
        let before = window.focused(cx);
        let gallery = cx.new(|cx| {
            Gallery::new(
                pictures,
                at,
                Default::default(),
                Rc::new(move |window, cx| {
                    let _ = on_close.update(cx, |composer, cx| {
                        composer.gallery = None;
                        cx.notify();
                    });
                    if let Some(before) = &before {
                        window.focus(before, cx);
                    }
                }),
                Rc::new(|_, _, _| {}),
                cx,
            )
        });
        self.gallery = Some(gallery);
        cx.notify();
    }

    fn describe_file(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let max = self
            .sync
            .client()
            .known_limits()
            .map(|limits| limits.attachment_description_chars as usize);
        let composer = self.this.clone();
        let picture = file
            .thumbnail
            .as_ref()
            .map(|thumbnail| thumbnail.src.clone());
        let heading = tr::describe_attachment(&file.name);
        let description = file.description.clone();
        let form = cx.new(|cx| {
            Describe::new(
                description,
                picture,
                max,
                Rc::new(move |description, _, cx| {
                    let _ = composer.update(cx, |composer, cx| {
                        composer.change_file(id, Change::Description(description), cx)
                    });
                }),
                window,
                cx,
            )
        });
        let guarded = form.clone();
        let enter = Enter::submits(&form, Describe::save);
        crate::unsaved::open(&guarded, enter, window, cx, move |dialog, _, _| {
            dialog.title(heading.clone()).child(form.clone())
        });
    }

    /// The tray of files the next message carries, when it carries any.
    pub(super) fn tray(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.files.is_empty() {
            return None;
        }
        let items: Vec<AnyElement> = self
            .files
            .iter()
            .map(|file| self.tray_item(file, cx))
            .collect();
        Some(
            h_flex()
                .id("pending-attachments")
                .role(Role::List)
                .aria_label(tr::pending_attachments_label())
                .flex_wrap()
                .gap_2()
                .children(items)
                .test_support()
                .into_any_element(),
        )
    }

    fn tray_item(&self, file: &Pending, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = file.id;
        let failed = matches!(file.state, State::Failed(_));
        let key = |what: &str| ElementId::Name(format!("{what}-{id}").into());
        let thumbnail = match &file.thumbnail {
            Some(thumbnail) => {
                let media = Media::global(cx);
                let fit = Fit::square(THUMBNAIL);
                let seen = if file.spoiler {
                    media.blurred(&thumbnail.src, fit, cx)
                } else {
                    media.picture(&thumbnail.src, fit, cx)
                };
                let drawn = match seen {
                    Seen::Ready(image) => img(image)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    Seen::Reading | Seen::Failed => div().size_full().into_any_element(),
                };
                Button::new(key("view-attachment"))
                    .text()
                    .flex_none()
                    .rounded(px(4.))
                    .accessibility_label(tr::view_attachment(&file.name))
                    .child(
                        div()
                            .size(THUMBNAIL)
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(theme.muted)
                            .child(drawn),
                    )
                    .on_click(cx.listener(move |composer, _, window, cx| {
                        composer.view_file(id, window, cx)
                    }))
                    .into_any_element()
            }
            None => Glyph::new(Icon::File)
                .text_color(theme.muted_foreground)
                .into_any_element(),
        };
        let progress = match &file.state {
            State::Starting => Some(0.0),
            State::Uploading { upload, .. } => {
                Some(match self.sync.upload(*upload).map(|upload| upload.state) {
                    Some(UploadState::Uploading { sent }) => sent,
                    Some(UploadState::Failed { .. }) | None => 0.0,
                })
            }
            State::Ready(_) | State::Failed(_) => None,
        };
        let status = progress
            .map(|sent| {
                Progress::new(key("upload-progress"))
                    .xsmall()
                    .mt_1()
                    .value(sent * 100.)
                    .accessibility_label(tr::uploading_file(&file.name))
                    .into_any_element()
            })
            .or_else(|| match &file.state {
                State::Failed(reason) => Some(
                    div()
                        .id(key("upload-failed"))
                        .text_xs()
                        .aria_label(format!("{} {reason}", tr::upload_failed()))
                        .tooltip({
                            let reason = reason.clone();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(reason.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(tr::upload_failed())
                        .into_any_element(),
                ),
                State::Starting | State::Uploading { .. } | State::Ready(_) => None,
            });
        let control = |what: &str, glyph: Glyph, label: String| {
            Button::new(key(what))
                .ghost()
                .xsmall()
                .icon(glyph)
                .accessibility_label(label.clone())
                .tooltip(label)
        };
        let described = !file.description.trim().is_empty();
        let describe_label = if described {
            tr::edit_attachment_description(&file.name)
        } else {
            tr::describe_attachment(&file.name)
        };
        let spoiler = file.spoiler;
        let controls = v_flex()
            .items_center()
            .gap_0p5()
            .self_stretch()
            .child(
                control(
                    "remove-attachment",
                    Glyph::new(Icon::X),
                    tr::remove_attachment(&file.name),
                )
                .on_click(cx.listener(move |composer, _, _, cx| composer.remove_file(id, cx))),
            )
            .when(!failed, |controls| {
                controls
                    .child(
                        control(
                            "spoiler-attachment",
                            Glyph::new(Icon::EyeSlash.weight(if spoiler {
                                Weight::Fill
                            } else {
                                Weight::Regular
                            })),
                            tr::mark_spoiler(&file.name),
                        )
                        .toggled(spoiler)
                        .on_click(cx.listener(
                            move |composer, _, _, cx| {
                                composer.change_file(id, Change::Spoiler(!spoiler), cx)
                            },
                        )),
                    )
                    .when(describable(&file.mime_type), |controls| {
                        controls.child(
                            control(
                                "describe-attachment",
                                Glyph::new(Icon::TextAlignLeft.weight(if described {
                                    Weight::Bold
                                } else {
                                    Weight::Regular
                                }))
                                .when(described, |glyph| glyph.text_color(theme.primary)),
                                describe_label,
                            )
                            .on_click(cx.listener(
                                move |composer, _, window, cx| {
                                    composer.describe_file(id, window, cx)
                                },
                            )),
                        )
                    })
            });
        let item = h_flex()
            .id(key("pending-attachment"))
            .role(Role::ListItem)
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(if failed { theme.danger } else { theme.border })
            .when(failed, |item| item.text_color(theme.danger))
            .p_1p5()
            .text_sm()
            .child(thumbnail)
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().max_w(rems(10.)).truncate().child(file.name.clone()))
                    .children(status),
            )
            .child(controls)
            .test_support();
        // A file attached grows into place in the tray (`Composer.tsx`'s `motion-grow`).
        crate::motion::appear(key("pending-attachment-appearing"), Appear::Grow, item, cx)
            .into_any_element()
    }
}

/// Lets go of the picture a file in the tray read from this device.
fn release(file: &Pending, cx: &mut App) {
    if let Some(thumbnail) = file.thumbnail.as_ref().filter(|thumbnail| thumbnail.local) {
        Media::release_local(&thumbnail.src, cx);
    }
}

/// A file's name as the tray shows it: without the characters that change how the rest reads.
fn file_name_shown(name: &str) -> String {
    aspen_client_core::media::plain_file_name(name)
}

/// The media type of picture data on the clipboard.
fn picture_type(format: ImageFormat) -> &'static str {
    match format {
        // GPUI's own name for it is no registered type.
        ImageFormat::Ico => "image/x-icon",
        ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::Webp
        | ImageFormat::Gif
        | ImageFormat::Svg
        | ImageFormat::Bmp
        | ImageFormat::Tiff
        | ImageFormat::Pnm => format.mime_type(),
    }
}

/// A paste too long for a message, as the file it is attached as.
fn text_file(text: String) -> LocalFile {
    let bytes: std::sync::Arc<[u8]> = text.into_bytes().into();
    LocalFile {
        name: tr::pasted_text_file_name(),
        mime_type: PASTED_TEXT_TYPE.to_owned(),
        byte_size: bytes.len() as u64,
        body: FileBody::Bytes(bytes),
    }
}

/// The file at `path` on this device, to be uploaded from where it is: its name, its size, and
/// its type as its extension says. `None` for a folder, or what cannot be read.
#[cfg(not(target_family = "wasm"))]
fn local_file(path: &std::path::Path) -> Option<LocalFile> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(LocalFile {
        name: path.file_name()?.to_string_lossy().into_owned(),
        mime_type: mime_guess::from_path(path)
            .first()
            .map(|mime| mime.essence_str().to_owned())
            .unwrap_or_default(),
        byte_size: metadata.len(),
        body: FileBody::Path(path.to_owned()),
    })
}

/// No file on the web is reached by a path.
#[cfg(target_family = "wasm")]
fn local_file(_: &std::path::Path) -> Option<LocalFile> {
    None
}
