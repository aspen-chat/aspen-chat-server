//! The session's uploads (`uploads.ts`'s tests): reserving, sending the bytes, confirming,
//! failing and trying again, changes before and after the reservation, discarding, and a
//! message sent while its files are on their way.

use super::*;
use crate::net::{FileBody, Method};
use crate::sync::{FailureCause, LocalFile, PictureSize, UploadState};
use aspen_client_api::AttachmentUpdateRequest;
use std::collections::HashSet;
use std::sync::Arc;

const ATTACHMENT: &str = "abababab-abab-7bab-8bab-000000000001";
const UPLOAD_URL: &str = "https://storage.example.org/staging/1?signature=x";
const ATTACHMENTS: &str = "/api/v1/attachments";

fn attachment_id() -> AttachmentId {
    serde_json::from_value(json!(ATTACHMENT)).unwrap()
}

fn attachment_path(rest: &str) -> String {
    format!("/api/v1/attachments/{ATTACHMENT}{rest}")
}

fn handle() -> Value {
    json!({
        "id": ATTACHMENT, "uploadUrl": UPLOAD_URL, "expiresAt": "2027-01-15T09:00:00Z",
        "contentType": "image/png",
    })
}

fn picture() -> LocalFile {
    LocalFile {
        name: "picture.png".into(),
        mime_type: "image/png".into(),
        byte_size: 8,
        body: FileBody::Bytes(Arc::from(&b"\x89PNG1234"[..])),
    }
}

/// How the deployment and its storage answer an upload, each step by its status.
#[derive(Clone, Copy)]
struct Storage {
    reserve: u16,
    put: u16,
    confirm: u16,
}

const ANSWERING: Storage = Storage {
    reserve: 201,
    put: 200,
    confirm: 200,
};

fn storage(answers: Rc<Cell<Storage>>) -> impl Fn(&Request) -> Option<Response> {
    move |request| {
        let answers = answers.get();
        if request.url.starts_with("https://storage.example.org/") {
            return Some(Response {
                status: answers.put,
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        let at = path(request);
        if at == ATTACHMENTS && request.method == Method::Post {
            return Some(match answers.reserve {
                201 => json(201, handle()),
                status => json(
                    status,
                    json!({
                        "code": "validation", "status": status, "title": "refused",
                        "detail": "The file is too large.",
                    }),
                ),
            });
        }
        if at == attachment_path("/renew") {
            return Some(json(200, handle()));
        }
        if at == attachment_path("/confirm") {
            return Some(match answers.confirm {
                200 => json(200, record_json("attachment", json!({ "id": ATTACHMENT }))),
                status => problem(status, "internal"),
            });
        }
        if at == attachment_path("") && request.method == Method::Patch {
            return Some(json(
                200,
                record_json("attachment", json!({ "id": ATTACHMENT, "spoiler": true })),
            ));
        }
        if at == attachment_path("") && request.method == Method::Delete {
            return Some(Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        None
    }
}

fn body_json(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or(b"null")).unwrap()
}

#[test]
fn an_upload_is_reserved_sent_and_confirmed_and_then_leaves() {
    let mut h = live(storage(Rc::new(Cell::new(ANSWERING))), vec![]);
    let key = h.sync.add_upload(
        picture(),
        Some(PictureSize {
            width: 640,
            height: 480,
        }),
    );
    assert!(matches!(
        h.sync.upload(key).unwrap().state,
        UploadState::Uploading { .. }
    ));
    h.run();
    let reserved = h.requests(ATTACHMENTS);
    assert_eq!(
        body_json(&reserved[0]),
        json!({
            "fileName": "picture.png", "mimeType": "image/png", "byteSize": 8,
            "width": 640, "height": 480,
        })
    );
    let put = h
        .script
        .sent
        .borrow()
        .iter()
        .find(|request| request.url == UPLOAD_URL)
        .cloned()
        .expect("the bytes went to storage");
    assert_eq!(put.method, Method::Put);
    assert_eq!(put.body.as_deref(), Some(&b"\x89PNG1234"[..]));
    assert_eq!(
        put.headers,
        vec![("content-type".to_owned(), "image/png".to_owned())]
    );
    // Sent with none of the client's headers: the URL is signed for the upload.
    assert!(!put.headers.iter().any(|(name, _)| name == "authorization"));
    assert_eq!(h.asked(&attachment_path("/confirm")), 1);
    // Arrived, it is the store's, and no longer an upload.
    assert!(h.sync.upload(key).is_none());
    assert!(h.sync.uploads().is_empty());
    assert!(h.sync.store().attachment(attachment_id()).is_some());
}

#[test]
fn whoever_waits_for_an_upload_is_given_its_record_once_it_arrives() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(answers.clone()), vec![]);
    let key = h.sync.add_upload(picture(), None);
    let settled = h.sync.upload_settled(key);
    h.run();
    // A failure is no end: it is waited for through a retry.
    assert!(matches!(
        h.sync.upload(key).unwrap().state,
        UploadState::Failed { .. }
    ));
    answers.set(ANSWERING);
    h.sync.retry_upload(key);
    h.run();
    let record = h.pool.run_until(settled).expect("the record, once arrived");
    assert_eq!(record.id, attachment_id());

    // One discarded, or never begun, settles with nothing.
    let mut h = live(storage(Rc::new(Cell::new(ANSWERING))), vec![]);
    let key = h.sync.add_upload(picture(), None);
    let settled = h.sync.upload_settled(key);
    h.sync.discard_upload(key);
    assert!(h.pool.run_until(settled).is_none());
    assert!(h.pool.run_until(h.sync.upload_settled(key)).is_none());
}

#[test]
fn how_far_an_upload_has_come_is_told_as_it_goes() {
    /// Each state the upload was in when the views were told it changed.
    struct Watching {
        sync: RefCell<Option<Sync>>,
        seen: RefCell<Vec<Option<UploadState>>>,
    }
    impl SyncListener for Watching {
        fn changed(&self, topics: &[Topic]) {
            if topics.contains(&Topic::Uploads)
                && let Some(sync) = self.sync.borrow().as_ref()
            {
                let state = sync.uploads().first().map(|upload| upload.state.clone());
                self.seen.borrow_mut().push(state);
            }
        }
        fn status(&self, _: Status) {}
        fn arrived(&self, _: &Message, _: bool) {}
    }
    let mut h = live(storage(Rc::new(Cell::new(ANSWERING))), vec![]);
    let watching = Rc::new(Watching {
        sync: RefCell::new(Some(h.sync.clone())),
        seen: RefCell::default(),
    });
    h.sync.listen(Rc::clone(&watching) as Rc<dyn SyncListener>);
    h.sync.add_upload(picture(), None);
    h.run();
    let seen = watching.seen.borrow().clone();
    // Reserved, then half sent, then all of it, then gone.
    assert_eq!(
        seen,
        vec![
            Some(UploadState::Uploading { sent: 0.0 }),
            Some(UploadState::Uploading { sent: 0.5 }),
            Some(UploadState::Uploading { sent: 1.0 }),
            None,
        ]
    );
    watching.sync.borrow_mut().take();
}

#[test]
fn a_change_asked_for_before_the_reservation_is_given_once_reserved() {
    let mut h = live(storage(Rc::new(Cell::new(ANSWERING))), vec![]);
    let key = h.sync.add_upload(picture(), None);
    let changed = h.pool.run_until(h.sync.change_upload(
        key,
        AttachmentUpdateRequest {
            description: Some(Some("A heron".into())),
            spoiler: None,
        },
    ));
    assert!(changed.is_ok());
    // Not reserved when asked: nothing went yet.
    assert_eq!(h.asked(&attachment_path("")), 0);
    let changed = h.pool.run_until(h.sync.change_upload(
        key,
        AttachmentUpdateRequest {
            description: None,
            spoiler: Some(true),
        },
    ));
    assert!(changed.is_ok());
    assert_eq!(h.asked(&attachment_path("")), 0);
    h.run();
    let patched = h.requests(&attachment_path(""));
    assert_eq!(patched.len(), 1, "both changes go together");
    assert_eq!(
        body_json(&patched[0]),
        json!({ "description": "A heron", "spoiler": true })
    );
    // Given before the bytes are confirmed, so a message sent meanwhile carries it.
    let paths = h.script.paths();
    let patched_at = paths
        .iter()
        .position(|at| *at == attachment_path(""))
        .unwrap();
    let confirmed_at = paths
        .iter()
        .position(|at| *at == attachment_path("/confirm"))
        .unwrap();
    assert!(patched_at < confirmed_at);
}

#[test]
fn a_change_after_the_reservation_is_given_at_once() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(Rc::clone(&answers)), vec![]);
    let key = h.sync.add_upload(picture(), None);
    h.run();
    assert_eq!(
        h.sync.upload(key).unwrap().attachment,
        Some(attachment_id())
    );
    let changed = h.pool.run_until(h.sync.change_upload(
        key,
        AttachmentUpdateRequest {
            description: None,
            spoiler: Some(true),
        },
    ));
    assert!(changed.is_ok());
    let patched = h.requests(&attachment_path(""));
    assert_eq!(body_json(&patched[0]), json!({ "spoiler": true }));
    // The answer is not kept: the store holds a record only once its file has arrived.
    assert!(h.sync.store().attachment(attachment_id()).is_none());
}

#[test]
fn storage_refusing_fails_the_upload_and_a_retry_renews_the_same_attachment() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(Rc::clone(&answers)), vec![]);
    let key = h.sync.add_upload(picture(), None);
    h.run();
    let failed = h.sync.upload(key).unwrap();
    assert_eq!(
        failed.state,
        UploadState::Failed {
            cause: FailureCause::Unreachable,
            reason: None,
            retriable: true,
        }
    );
    assert_eq!(h.asked(&attachment_path("/confirm")), 0);
    answers.set(ANSWERING);
    h.sync.retry_upload(key);
    h.run();
    // Another URL for the same attachment, so a message already naming it needs no change.
    assert_eq!(h.asked(ATTACHMENTS), 1);
    assert_eq!(
        body_json(&h.requests(&attachment_path("/renew"))[0]),
        json!({ "byteSize": 8 })
    );
    assert!(h.sync.upload(key).is_none());
    assert!(h.sync.store().attachment(attachment_id()).is_some());
}

#[test]
fn a_refused_reservation_fails_in_the_deployments_words_and_is_reserved_anew() {
    let answers = Rc::new(Cell::new(Storage {
        reserve: 400,
        ..ANSWERING
    }));
    let mut h = live(storage(Rc::clone(&answers)), vec![]);
    let key = h.sync.add_upload(picture(), None);
    let reserved = h.pool.run_until(h.sync.upload_reserved(key));
    assert_eq!(reserved, None);
    assert_eq!(
        h.sync.upload(key).unwrap().state,
        UploadState::Failed {
            cause: FailureCause::Refused,
            reason: Some("The file is too large.".into()),
            retriable: true,
        }
    );
    answers.set(ANSWERING);
    h.sync.retry_upload(key);
    let reserved = h.pool.run_until(h.sync.upload_reserved(key));
    assert_eq!(reserved, Some(attachment_id()));
    h.run();
    assert_eq!(h.asked(ATTACHMENTS), 2);
    assert_eq!(h.asked(&attachment_path("/renew")), 0);
}

#[test]
fn a_confirmation_the_server_fails_is_unreachable_not_refused() {
    let answers = Rc::new(Cell::new(Storage {
        confirm: 500,
        ..ANSWERING
    }));
    let mut h = live(storage(answers), vec![]);
    let key = h.sync.add_upload(picture(), None);
    h.run();
    assert!(matches!(
        h.sync.upload(key).unwrap().state,
        UploadState::Failed {
            cause: FailureCause::Unreachable,
            ..
        }
    ));
}

#[test]
fn discarding_stops_the_upload_and_deletes_what_was_reserved() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(answers), vec![]);
    let key = h.sync.add_upload(picture(), None);
    h.run();
    h.sync.discard_upload(key);
    h.run();
    assert!(h.sync.upload(key).is_none());
    let deleted = h.requests(&attachment_path(""));
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].method, Method::Delete);

    // One discarded before it began sends nothing at all.
    let mut h = live(storage(Rc::new(Cell::new(ANSWERING))), vec![]);
    let key = h.sync.add_upload(picture(), None);
    let waiting = h.sync.upload_reserved(key);
    h.sync.discard_upload(key);
    h.run();
    assert_eq!(h.pool.run_until(waiting), None);
    assert_eq!(h.asked(ATTACHMENTS), 0);
}

#[test]
fn a_message_names_files_on_their_way_and_waits_for_them() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let messages = format!("/api/v1/channels/{CHANNEL}/messages");
    let respond = storage(Rc::clone(&answers));
    let mut h = live(
        move |request| {
            if path(request) == messages && request.method == Method::Post {
                return Some(json(
                    202,
                    record_json(
                        "heldMessage",
                        json!({ "attachments": [ATTACHMENT], "waiting": "uploads" }),
                    ),
                ));
            }
            respond(request)
        },
        vec![],
    );
    let key = h.sync.add_upload(picture(), None);
    let reserved = h.pool.run_until(h.sync.upload_reserved(key)).unwrap();
    h.sync.detach_uploads(&[key]);
    let sent = h.pool.run_until(h.sync.send_message(
        channel_id(),
        "with a picture".into(),
        vec![reserved],
        None,
    ));
    assert!(matches!(sent, Ok(Sent::Held(_))));
    let posted = h.requests(&format!("/api/v1/channels/{CHANNEL}/messages"));
    let body = body_json(posted.last().unwrap());
    assert_eq!(body["attachments"], json!([ATTACHMENT]));
    assert_eq!(body["awaitUploads"], json!(true));
    assert!(h.sync.upload(key).unwrap().detached);

    // A file already here is named without waiting for anything.
    answers.set(ANSWERING);
    h.sync.retry_upload(key);
    h.run();
    assert!(h.sync.upload(key).is_none());
    drop(
        h.pool.run_until(
            h.sync
                .send_message(channel_id(), "again".into(), vec![reserved], None),
        ),
    );
    let posted = h.requests(&format!("/api/v1/channels/{CHANNEL}/messages"));
    assert_eq!(
        body_json(posted.last().unwrap())["awaitUploads"],
        Value::Null
    );
}

#[test]
fn uploads_no_message_waits_for_are_let_go_and_the_rest_kept() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(answers), vec![]);
    let sent = h.sync.add_upload(picture(), None);
    h.run();
    let boxed = h.sync.add_upload(picture(), None);
    h.run();
    h.sync.detach_uploads(&[sent]);
    // Kept while a held message names it.
    h.sync.retain_uploads(&HashSet::from([attachment_id()]));
    assert!(h.sync.upload(sent).is_some());
    h.sync.retain_uploads(&HashSet::new());
    assert!(h.sync.upload(sent).is_none());
    // One still in a message box is the box's to keep or let go.
    assert!(h.sync.upload(boxed).is_some());
    // Let go, not deleted: the message it was for decided its file's fate.
    assert_eq!(h.requests(&attachment_path("")).len(), 0);
}

#[test]
fn a_message_cancelled_on_another_device_lets_its_uploads_go_but_not_one_cancelled_here() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let held = "4e4e4e4e-4e4e-74e4-84e4-000000000001";
    let elsewhere = "4e4e4e4e-4e4e-74e4-84e4-000000000002";
    let respond = storage(answers);
    let cancel = format!("/api/v1/users/@me/held-messages/{held}");
    let mut h = live(
        move |request| {
            if path(request) == cancel {
                return Some(Response {
                    status: 204,
                    headers: Vec::new(),
                    body: Vec::new(),
                });
            }
            respond(request)
        },
        vec![],
    );
    let key = h.sync.add_upload(picture(), None);
    h.run();
    h.sync.detach_uploads(&[key]);
    let held_record = |id: &str| {
        serde_json::from_value::<HeldMessage>(record_json(
            "heldMessage",
            json!({ "id": id, "attachments": [ATTACHMENT], "waiting": "uploads" }),
        ))
        .unwrap()
    };
    let cancelled = |id: &str| {
        serde_json::from_value(
            json!({ "serverEvent": "heldMessageCancelled", "held": id, "channel": CHANNEL }),
        )
        .unwrap()
    };
    h.sync
        .write(|store| store.put_held_message(held_record(held)));
    let held_id: HeldMessageId = serde_json::from_value(json!(held)).unwrap();

    // Cancelled here: whoever asked keeps or lets go of its files.
    assert!(h.pool.run_until(h.sync.cancel_held(held_id)).is_ok());
    h.sync.apply(cancelled(held));
    h.run();
    assert!(h.sync.upload(key).is_some());

    // Cancelled from another device: nothing waits for them now.
    h.sync
        .write(|store| store.put_held_message(held_record(elsewhere)));
    h.sync.apply(cancelled(elsewhere));
    h.run();
    assert!(h.sync.upload(key).is_none());
    assert_eq!(h.requests(&attachment_path("")).len(), 1);
}

#[test]
fn stopping_the_sync_stops_its_uploads_and_deletes_nothing() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(answers), vec![]);
    h.sync.add_upload(picture(), None);
    h.run();
    h.sync.stop();
    h.run();
    assert!(h.sync.uploads().is_empty());
    assert_eq!(h.requests(&attachment_path("")).len(), 0);
}

#[test]
fn a_name_past_the_limit_is_shortened_before_its_extension() {
    let long = format!("{}.png", "a".repeat(300));
    let fitted = fitted_file_name(&long);
    assert_eq!(fitted.chars().count(), MAX_FILE_NAME_CHARS);
    assert!(fitted.ends_with("a.png"));
    assert_eq!(fitted_file_name("short.txt"), "short.txt");
    // A name with no extension worth keeping is cut where the limit falls.
    let unbroken = "é".repeat(300);
    assert_eq!(
        fitted_file_name(&unbroken).chars().count(),
        MAX_FILE_NAME_CHARS
    );
}

#[test]
fn uploads_a_message_waits_for_are_noted_and_found_cut_off_by_the_next_session() {
    let answers = Rc::new(Cell::new(Storage {
        put: 403,
        ..ANSWERING
    }));
    let mut h = live(storage(answers), vec![]);
    let kept = h.sync.0.preferences.store.borrow().storage();
    let someone_else = json!({
        "userId": "0f0f0f0f-0f0f-70f0-80f0-000000000009", "attachmentId": ATTACHMENT,
        "name": "theirs.png", "mimeType": "image/png", "byteSize": 3,
    });
    kept.set(
        crate::sync::uploads::NOTED_KEY,
        &serde_json::to_string(&json!([someone_else])).unwrap(),
    );
    let noted = || -> Vec<Value> {
        kept.get(crate::sync::uploads::NOTED_KEY)
            .map(|kept| serde_json::from_str(&kept).unwrap())
            .unwrap_or_default()
    };

    // One in a message box is not noted; one a sent message waits for is, beside another
    // account's.
    let key = h.sync.add_upload(picture(), None);
    h.run();
    assert_eq!(noted(), vec![someone_else.clone()]);
    h.sync.detach_uploads(&[key]);
    let mine = json!({
        "userId": ME, "attachmentId": ATTACHMENT, "name": "picture.png",
        "mimeType": "image/png", "byteSize": 8,
    });
    assert_eq!(noted(), vec![someone_else.clone(), mine.clone()]);

    // The run ends: what is noted stays for the next session, which finds it cut off.
    h.sync.stop();
    h.run();
    assert!(h.sync.uploads().is_empty());
    assert_eq!(noted(), vec![someone_else.clone(), mine]);
    h.sync.restore_uploads();
    let found = h.sync.uploads();
    assert_eq!(found.len(), 1, "another account's is not found here");
    assert_eq!(found[0].attachment, Some(attachment_id()));
    assert_eq!(found[0].name, "picture.png");
    assert!(found[0].detached);
    assert!(matches!(
        found[0].state,
        UploadState::Failed {
            cause: FailureCause::Interrupted,
            retriable: false,
            ..
        }
    ));
    // Found once, however often the session starts.
    h.sync.restore_uploads();
    assert_eq!(h.sync.uploads().len(), 1);

    // Its message gone, it is let go, and no longer noted.
    h.sync.retain_uploads(&HashSet::new());
    assert!(h.sync.uploads().is_empty());
    assert_eq!(noted(), vec![someone_else]);
}
