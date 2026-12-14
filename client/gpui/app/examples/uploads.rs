//! Drives attaching files to a message headlessly against a running deployment, saving each
//! state as a PNG and checking what the deployment holds after each send:
//! `cargo run -p aspen_gpui --example uploads -- http://127.0.0.1:19060 <directory>`.
//! Files are dropped and pasted, since a headless window has no system picker to answer. The
//! window is a member who does not own the community; the owner reads what was sent and takes
//! the member's Attach files away in a second channel. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::AttachmentUploadInitRequest;
use aspen_client_api::operations::{self, CreateMessageAnswer, ListHeldMessagesQuery};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, MediaReader as _};
use aspen_client_io::Io;
use aspen_wire::message_enum::request::MessageCreateRequest;
use aspen_wire::message_enum::{Attachment, Message};
use aspen_wire::permissions::Permission;
use aspen_wire::{AttachmentId, ChannelId};
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt as _, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use support::drive::{click_label, linger, save, settle, sign_in, type_into};

/// Whether the step dropping files straight after typing runs. It fails on GPUI 0.3.0, whose
/// `Window::dispatch_event` leaves the input modality as a key left it through a file drag, so
/// nothing is hovered and the drop lands nowhere; the gpui fork's
/// `PlatformInput::FileDrop(_) => InputModality::Mouse` arm turns it on.
const DROP_AFTER_TYPING: bool = false;

/// The deployment's default limit on a message's characters (`message_chars`).
const MESSAGE_CHARS: usize = 10_000;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let files = directory.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let photo = files.join("photo.png");
    let photo_bytes = png(640, 480);
    std::fs::write(&photo, &photo_bytes).unwrap();
    let notes = files.join("notes.txt");
    let notes_bytes = b"Notes for the release check.\n".to_vec();
    std::fs::write(&notes, &notes_bytes).unwrap();

    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let newest = |count| support::newest_messages(&owner, seeded.channel, count);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    let general = tr::message_placeholder("general");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&general).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    assert!(
        has(&mut cx, window, &tr::attach_file()),
        "a member may attach files, and is offered the button"
    );
    save(&mut cx, window, &directory, "box");

    // Files dragged over the conversation veil it; dropped, each is attached and uploads.
    let over = cx
        .update_window(window, |_, window, _| {
            let composer = window.find_by_label(&general).bounds();
            point(composer.center().x, composer.origin.y - px(200.))
        })
        .unwrap();
    // Stands in for the gpui fork's `PlatformInput::FileDrop(_) => InputModality::Mouse` in
    // `Window::dispatch_event`: GPUI 0.3.0 hovers nothing while the last input was a key (sign-in
    // pressed Enter), and a drag's own events leave that as it is. Taken out once the fork is in.
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(over, None, cx);
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position: over,
                paths: ExternalPaths(vec![photo.clone(), notes.clone()].into()),
            }),
            cx,
        );
    })
    .unwrap();
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "drop-veil");
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Submit { position: over }),
            cx,
        );
    })
    .unwrap();
    wait_arrived(&mut cx, window, &["photo.png", "notes.txt"]);
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "tray");

    // Marked a spoiler, the picture blurs; described, its control says so.
    click_label(&mut cx, window, &tr::mark_spoiler("photo.png"));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "tray-spoiler");
    click_label(&mut cx, window, &tr::describe_attachment("photo.png"));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::attachment_description())
            .is_some()
    });
    type_into(
        &mut cx,
        window,
        &tr::attachment_description(),
        "A gradient, for the check",
    );
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "describe");
    click_label(&mut cx, window, &tr::save());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::edit_attachment_description("photo.png"))
            .is_some()
    });

    // The picture opens whole, the caller's own spoiler shown to them.
    click_label(&mut cx, window, &tr::view_attachment("photo.png"));
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::gallery::label()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "tray-gallery");
    assert!(
        !has(&mut cx, window, &tr::gallery::open()),
        "a picture not yet sent has nowhere to open"
    );
    click_label(&mut cx, window, &tr::gallery::close());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::gallery::label()).is_none()
    });

    // A file kept in the draft comes back with it.
    click_label(&mut cx, window, "random");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::message_placeholder("random"))
            .is_some()
    });
    click_label(&mut cx, window, "general");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::remove_attachment("notes.txt"))
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "draft-files");

    // Sent, the message carries both, as described and marked, and storage holds their bytes.
    type_into(&mut cx, window, &general, "Two files");
    press(&mut cx, window, "enter");
    wait_tray_empty(&mut cx, window);
    let sent = &newest(1)[0];
    assert_eq!(sent.content, "Two files");
    let carried = attachments(&owner, sent);
    assert_eq!(names(&carried), ["photo.png", "notes.txt"]);
    let picture = &carried[0];
    assert_eq!(
        picture.description.as_deref(),
        Some("A gradient, for the check")
    );
    assert!(picture.spoiler, "the spoiler mark went with it");
    assert_eq!((picture.width, picture.height), (Some(640), Some(480)));
    assert_eq!(stored(&io, picture), photo_bytes);
    assert_eq!(stored(&io, &carried[1]), notes_bytes);
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "sent");

    // A picture pasted is named by the moment, and sent with no text at all.
    let pasted = png(32, 48);
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            pasted.clone(),
        )))
    });
    click_label(&mut cx, window, &general);
    press(&mut cx, window, "ctrl-v");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::pending_attachments_label())
            .is_some()
    });
    assert_eq!(
        input_value(&mut cx, window, &general),
        "",
        "a picture is not written in"
    );
    save(&mut cx, window, &directory, "pasted-picture");
    press(&mut cx, window, "enter");
    wait_tray_empty(&mut cx, window);
    settle_sent(&owner, seeded.channel, |message| {
        message.attachments.len() == 1
    });
    let sent = &newest(1)[0];
    let carried = attachments(&owner, sent);
    let name = &carried[0].file_name;
    assert!(
        name.starts_with(&format!("{}_", tr::pasted_image_stem())) && name.ends_with(".png"),
        "a pasted picture is named by the moment: {name}"
    );
    assert_eq!(stored(&io, &carried[0]), pasted);

    // A file copied with its name: the name is not written in, the file is attached; removed,
    // it goes from the tray.
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths(vec![notes.clone()].into())),
                ClipboardEntry::String(ClipboardString::new(notes.display().to_string())),
            ],
        })
    });
    click_label(&mut cx, window, &general);
    press(&mut cx, window, "ctrl-v");
    wait_arrived(&mut cx, window, &["notes.txt"]);
    assert_eq!(input_value(&mut cx, window, &general), "");
    save(&mut cx, window, &directory, "pasted-file");
    click_label(&mut cx, window, &tr::remove_attachment("notes.txt"));
    wait_tray_empty(&mut cx, window);

    // Text too long for a message is attached as a file instead, and sent whole.
    let long = "x".repeat(MESSAGE_CHARS + 5);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(long.clone())));
    click_label(&mut cx, window, &general);
    press(&mut cx, window, "ctrl-v");
    let text_file = tr::pasted_text_file_name();
    wait_arrived(&mut cx, window, &[&text_file]);
    assert_eq!(input_value(&mut cx, window, &general), "");
    save(&mut cx, window, &directory, "pasted-long");
    type_into(&mut cx, window, &general, "The whole of it");
    press(&mut cx, window, "enter");
    wait_tray_empty(&mut cx, window);
    let sent = &newest(1)[0];
    assert_eq!(sent.content, "The whole of it");
    let carried = attachments(&owner, sent);
    assert_eq!(names(&carried), [text_file.as_str()]);
    assert_eq!(carried[0].mime_type, "text/plain;charset=utf-8");
    assert_eq!(stored(&io, &carried[0]), long.into_bytes());

    // A message the member sends from another device while its file uploads there waits under
    // the newest message, its file on its way from elsewhere; deleted here, the deployment holds
    // it no longer.
    let elsewhere = support::signed_in(&io, &origin, &member_name);
    let reserved = block_on(elsewhere.call(operations::init_attachment_upload(
        &AttachmentUploadInitRequest {
            byte_size: 1024,
            description: None,
            file_name: "elsewhere.bin".try_into().unwrap(),
            height: None,
            mime_type: "application/octet-stream".to_owned(),
            spoiler: None,
            width: None,
        },
    )))
    .expect("reserving a file on the other device");
    let held = match block_on(elsewhere.call(operations::create_message(
        &seeded.channel,
        &MessageCreateRequest {
            content: "Sent while its file uploads".to_owned(),
            attachments: vec![reserved.id],
            reply_to: None,
            tag_replied: None,
            echo_to_parent: None,
            may_hold: Some(true),
            await_uploads: Some(true),
        },
    )))
    .expect("sending from the other device")
    {
        CreateMessageAnswer::Status202(held) => held,
        CreateMessageAnswer::Status201(_) => panic!("a message awaiting its file was posted"),
    };
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::pending::label()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(300));
    assert!(
        !has(&mut cx, window, &tr::pending::retry()),
        "a file on its way from another device is not this one's to send again"
    );
    save(&mut cx, window, &directory, "unsent-elsewhere");
    click_label(&mut cx, window, &tr::pending::delete());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::pending::label()).is_none()
    });
    let still_held = block_on(elsewhere.call(operations::list_held_messages(
        &ListHeldMessagesQuery {
            cursor: None,
            limit: None,
        },
    )))
    .expect("reading the member's held messages")
    .data;
    assert!(
        still_held.iter().all(|message| message.id != held.id),
        "a deleted message is no longer held"
    );

    // Files dragged in straight after typing are attached, the pointer having come no nearer than
    // the drag brings it, and what was typed stays.
    if DROP_AFTER_TYPING {
        type_into(&mut cx, window, &general, "Typed first");
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::FileDrop(FileDropEvent::Entered {
                    position: over,
                    paths: ExternalPaths(vec![notes.clone()].into()),
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::FileDrop(FileDropEvent::Submit { position: over }),
                cx,
            );
        })
        .unwrap();
        wait_arrived(&mut cx, window, &["notes.txt"]);
        assert_eq!(input_value(&mut cx, window, &general), "Typed first");
        save(&mut cx, window, &directory, "dropped-after-typing");
        click_label(&mut cx, window, &tr::remove_attachment("notes.txt"));
        wait_tray_empty(&mut cx, window);
        press(&mut cx, window, "ctrl-a");
        press(&mut cx, window, "backspace");
    } else {
        println!(
            "skipped: dropping files straight after typing, which needs the gpui fork's FileDrop \
             modality (DROP_AFTER_TYPING)"
        );
    }

    // Where the member may not attach files, the button is gone and a paste of a file says why.
    deny_attaching(&owner, seeded.channel);
    click_label(&mut cx, window, "random");
    let random_box = tr::message_placeholder("random");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&random_box).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    assert!(!has(&mut cx, window, &tr::attach_file()));
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            pasted.clone(),
        )))
    });
    click_label(&mut cx, window, &random_box);
    press(&mut cx, window, "ctrl-v");
    // The refusal is the box's alert, which has no name but its text; the screen shows which.
    settle(&mut cx, window, |window| {
        window
            .find_all_by_role(Role::Alert)
            .iter()
            .any(|alert| alert.path().last() == Some(&ElementId::Name("composer-failed".into())))
    });
    assert!(!has(&mut cx, window, &tr::pending_attachments_label()));
    save(&mut cx, window, &directory, "refused");

    println!("every check passed");
}

/// Whether the screen holds something labelled `label`.
fn has(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

/// Waits until each file named is in the tray and none of them is still uploading.
fn wait_arrived(cx: &mut HeadlessAppContext, window: AnyWindowHandle, names: &[&str]) {
    settle(cx, window, |window| {
        names.iter().all(|name| {
            window
                .try_find_by_label(&tr::remove_attachment(name))
                .is_some()
                && window
                    .try_find_by_label(&tr::uploading_file(name))
                    .is_none()
        })
    });
}

fn wait_tray_empty(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::pending_attachments_label())
            .is_none()
    });
}

/// Waits until the newest message of `channel` is one `done` holds of.
fn settle_sent(reader: &Client, channel: ChannelId, done: impl Fn(&Message) -> bool) {
    let started = std::time::Instant::now();
    while !support::newest_messages(reader, channel, 1)
        .first()
        .is_some_and(&done)
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the message was not posted"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

fn input_value(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_by_label(label)
            .value()
            .unwrap_or_default()
            .to_owned()
    })
    .unwrap()
}

/// `message`'s attachments as the deployment holds them, in its order.
fn attachments(reader: &Client, message: &Message) -> Vec<Attachment> {
    message
        .attachments
        .iter()
        .map(|id: &AttachmentId| {
            block_on(reader.call(operations::get_attachment(id))).expect("reading an attachment")
        })
        .collect()
}

fn names(attachments: &[Attachment]) -> Vec<&str> {
    attachments
        .iter()
        .map(|attachment| attachment.file_name.as_str())
        .collect()
}

/// The bytes storage holds of `attachment`.
fn stored(io: &Io, attachment: &Attachment) -> Vec<u8> {
    let read = block_on(io.read_media(
        attachment.download_url.clone(),
        64 << 20,
        Box::new(|_| false),
    ))
    .expect("reading the file from storage");
    assert!(read.is_success() && read.complete, "storage gave the file");
    read.body
}

/// Takes Attach files from everyone in the community's second channel.
fn deny_attaching(owner: &Client, general: ChannelId) {
    let community = block_on(owner.call(operations::get_channel(&general)))
        .expect("reading the channel")
        .community
        .expect("a community's channel");
    let random = block_on(owner.call(operations::list_community_channels(&community)))
        .expect("listing the channels")
        .data
        .into_iter()
        .find(|channel| channel.name == "random")
        .expect("the second channel")
        .id;
    let everyone = block_on(owner.call(operations::list_roles(&community)))
        .expect("listing the roles")
        .data
        .into_iter()
        .find(|role| role.everyone)
        .expect("the everyone role")
        .id;
    block_on(
        owner.call(operations::set_channel_override(
            &random,
            &everyone,
            &serde_json::from_value(json!({
                "allow": [],
                "deny": [Permission::AttachFiles],
            }))
            .unwrap(),
        )),
    )
    .expect("denying Attach files");
}

/// A PNG `width` by `height`: squares over a gradient, which show whether it is drawn whole and
/// whether a thumbnail of it is blurred.
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let light = (x / 40 + y / 40) % 2 == 0;
        image::Rgba([
            (x * 255 / width.max(1)) as u8,
            (y * 255 / height.max(1)) as u8,
            if light { 255 } else { 40 },
            255,
        ])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}
