//! Drives the message editor, the message box's small parts, unsent messages, and community
//! settings' Emoji tab headlessly against a running deployment, saving each state as a PNG and
//! checking what the deployment holds after each change:
//! `cargo run -p aspen_gpui --example editor -- http://127.0.0.1:18760 <directory>`.
//! A message's tags and custom emoji opened as the picks they were, its emoticons kept as written
//! while newly typed ones become emoji, the emoji keyboard docked below the message, and the
//! length counter with Save waiting past the limit. Then the box's name and placeholder, the
//! suggestion list's chosen row as the box's active descendant, Reply focusing the box, tags drawn
//! as chips only where they count, a message held for a file the app closed on found cut off at
//! the next start and taken back into the box, the draft kept as the app quits, and the owner
//! adding, renaming, and removing an emoji. The window is a member who does not own the
//! community; the owner adds the custom emoji. The deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations::{self, CreateMessageAnswer};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, MemoryStorage, Storage, Transport as _};
use aspen_client_io::Io;
use aspen_wire::{ChannelId, CommunityId, CustomEmojiId, MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use image::{ImageFormat, RgbImage};
use serde_json::json;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    BoxOf, WINDOW, clear_box, click_box, click_label, click_within, hover_newest, in_scope, input,
    linger, message_box, paste, press, save, settle, shows_box, shows_within, sign_in,
    sign_in_over, within,
};

/// The editor's own element, which its field, notes, buttons, and keyboard are inside.
const EDITOR: &str = "message-editor";

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let owner_id = owner.session().expect("signed in").user_id;
    let community = block_on(owner.call(operations::get_channel(&seeded.channel)))
        .expect("reading the channel")
        .community
        .expect("the channel is a community's");
    let emoji = support::custom_emoji(&owner, &io, community, "aspen", picture());
    let message_chars = usize::try_from(
        block_on(member.deployment_profile())
            .expect("the deployment's profile")
            .limits
            .message_chars,
    )
    .unwrap();

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    settle(&mut cx, window, |window| shows_box(window, "general"));

    // A message sent with a tag, an emoticon, and a custom emoji opens with the tag and the emoji
    // by name, and the emoticon as it was written.
    let sent = format!("hello <@{}> :) <:{}>", owner_id.0, emoji.0);
    let message = post(&member, seeded.channel, &sent);
    open_editor(&mut cx, window, message);
    let decoded = format!("hello @{owner_name} :) :aspen:");
    assert_eq!(editor_value(&mut cx, window), decoded);
    save(&mut cx, window, &directory, "editor-decoded");

    // A newly typed emoticon becomes its emoji; the one the message was sent with stays.
    input(&mut cx, window, " :D ");
    assert_eq!(editor_value(&mut cx, window), format!("{decoded} 😃 "));
    save(&mut cx, window, &directory, "editor-emoticon");
    press(&mut cx, window, "enter");
    editor_closed(&mut cx, window);
    let expected = format!("{sent} 😃");
    settle(&mut cx, window, |_| {
        content_of(&member, message) == expected
    });

    // The smiley docks the keyboard below the message; a pick goes in at the caret, and Escape
    // puts the keyboard away, then leaves the message as it was.
    open_editor(&mut cx, window, message);
    click_within(&mut cx, window, EDITOR, &tr::emoji::insert());
    settle(&mut cx, window, |window| {
        in_scope(window, EDITOR, &tr::emoji::keyboard()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "editor-keyboard");
    cx.update_window(window, |_, window, _| {
        let field = in_scope(window, EDITOR, &tr::edit_message_label()).unwrap();
        let keyboard = in_scope(window, EDITOR, &tr::emoji::keyboard()).unwrap();
        let general = message_box(window, "general").expect("the message box");
        assert!(
            keyboard.bounds().top() >= field.bounds().bottom(),
            "the keyboard docks below the message being edited"
        );
        assert!(
            keyboard.bounds().bottom() <= general.bounds().top(),
            "the keyboard docks above the message box"
        );
    })
    .unwrap();
    click_within(&mut cx, window, EDITOR, ":aspen:");
    settle(&mut cx, window, |window| {
        editor_value_in(window).is_some_and(|value| value.ends_with("😃:aspen:"))
    });
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        in_scope(window, EDITOR, &tr::emoji::keyboard()).is_none()
    });
    press(&mut cx, window, "enter");
    editor_closed(&mut cx, window);
    let expected = format!("{expected}<:{}>", emoji.0);
    settle(&mut cx, window, |_| {
        content_of(&member, message) == expected
    });

    // Past the deployment's limit the editor says by how much, and Save waits.
    open_editor(&mut cx, window, message);
    paste(&mut cx, window, &"a".repeat(message_chars));
    settle(&mut cx, window, |window| {
        window
            .find_all_by_role(Role::Alert)
            .iter()
            .any(|alert| within(alert, "message-too-long") && within(alert, EDITOR))
    });
    save(&mut cx, window, &directory, "editor-too-long");
    cx.update_window(window, |_, window, _| {
        let save = in_scope(window, EDITOR, &tr::save()).expect("the editor's Save");
        assert_eq!(
            save.disabled(),
            Some(true),
            "Save waits while the text is too long"
        );
    })
    .unwrap();
    press(&mut cx, window, "enter");
    linger(&mut cx, window, Duration::from_millis(800));
    assert_eq!(
        content_of(&member, message),
        expected,
        "a message past the limit was saved"
    );
    press(&mut cx, window, "escape");
    editor_closed(&mut cx, window);

    the_box_is_named_apart_from_its_placeholder(&mut cx, window);
    the_chosen_suggestion_is_the_box_s_active_descendant(&mut cx, window);
    reply_focuses_the_box(&mut cx, window, &directory);
    tags_are_chips_where_they_count(
        &mut cx,
        window,
        &io,
        &origin,
        &owner,
        &member,
        &member_name,
        seeded.channel,
        &directory,
    );
    let storage = Rc::new(MemoryStorage::default());
    let second = a_message_cut_off_is_taken_back(
        &mut cx,
        &io,
        &origin,
        &member,
        &member_name,
        &owner_name,
        owner_id,
        emoji,
        seeded.channel,
        storage.clone(),
        &directory,
    );
    emoji_are_managed_in_community_settings(
        &mut cx,
        &io,
        &origin,
        &owner,
        &owner_name,
        community,
        &directory,
    );
    the_draft_is_kept_as_the_app_quits(&mut cx, second, &member, seeded.channel, &storage);
    println!("the editor's checks passed");
}

/// The box is named Message, and says where it posts as its placeholder.
fn the_box_is_named_apart_from_its_placeholder(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
) {
    cx.update_window(window, |_, window, _| {
        let general = message_box(window, "general").expect("general's message box");
        assert_eq!(general.label(), Some(tr::message_label().as_str()));
        assert_eq!(
            general.placeholder(),
            Some(BoxOf::Channel("general").placeholder().as_str())
        );
    })
    .unwrap();
}

/// While the box offers completions, the chosen one is its active descendant: assistive
/// technology is told of the row while the focus stays in the box.
fn the_chosen_suggestion_is_the_box_s_active_descendant(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
) {
    // The window's accessibility is written only while something reads it: an adapter that
    // asks for it once, as a screen reader connecting does, and reads nothing more.
    let attached = cx
        .update_window(window, |_, window, _| {
            window.attach_a11y_adapter(|callbacks| {
                std::thread::spawn(move || {
                    let _ = (callbacks.activation)();
                    // Kept for as long as the window, so the adapter never reads as gone.
                    std::mem::forget(callbacks.deactivation);
                });
                Box::new(|_| {})
            })
        })
        .unwrap();
    assert!(attached, "the window takes an adapter");
    settle(cx, window, |window| window.is_a11y_active());
    click_box(cx, window, "general");
    input(cx, window, ":asp");
    settle(cx, window, |window| {
        !window.find_all_by_role(Role::ListBoxOption).is_empty()
    });
    let (focused, active) = cx
        .update_window(window, |_, window, _| {
            let tree: serde_json::Value = serde_json::from_str(
                &window
                    .debug_a11y_tree_json()
                    .expect("the window's accessibility tree"),
            )
            .unwrap();
            let node = |key: &str| {
                let at = tree[key].as_str().unwrap_or_else(|| panic!("no {key}"));
                tree["nodes"][at]["aria"].clone()
            };
            (node("gpui_focus"), node("active_descendant_focus"))
        })
        .unwrap();
    assert_eq!(focused["label"], json!(tr::message_label()));
    assert_eq!(active["role"], json!("ListBoxOption"));
    assert!(
        active["label"]
            .as_str()
            .is_some_and(|label| label.starts_with(":aspen:")),
        "the active descendant is not the emoji offered: {active}"
    );
    press(cx, window, "escape");
    clear_box(cx, window, "general");
}

/// Reply puts the focus in the box, to write the reply at once.
fn reply_focuses_the_box(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    cx.update_window(window, |_, window, cx| window.blur(cx))
        .unwrap();
    settle(cx, window, |window| {
        message_box(window, "general").is_some_and(|general| general.focused() == Some(false))
    });
    hover_newest(cx, window, "general");
    click_label(cx, window, &tr::replies::reply());
    settle(cx, window, |window| {
        message_box(window, "general").is_some_and(|general| general.focused() == Some(true))
    });
    save(cx, window, directory, "editor-reply-focus");
    press(cx, window, "escape");
}

/// A tag that counts is a chip, a person's opening their card; one that does not (a person
/// outside the community) is plain text; the row of a message tagging the reader is marked, and
/// that of one tagging only someone else is not.
#[allow(clippy::too_many_arguments)]
fn tags_are_chips_where_they_count(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    owner: &Client,
    member: &Client,
    member_name: &str,
    channel: ChannelId,
    directory: &Path,
) {
    let member_id = member.session().expect("signed in").user_id;
    let outsider_name = support::register(io, origin);
    let outsider = support::signed_in(io, origin, &outsider_name);
    let outsider_id = outsider.session().expect("signed in").user_id;
    let content = format!(
        "@everyone, <@{}> and <@{}>, have a look",
        member_id.0, outsider_id.0
    );
    let untagging = row(post(
        owner,
        channel,
        &format!("Only <@{}> is asked", outsider_id.0),
    ));
    let message = post(owner, channel, &content);
    let row = row(message);
    let counted = tr::profile::show(member_name);
    settle(cx, window, |window| {
        in_scope(window, &row, &counted).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "editor-tags");
    cx.update_window(window, |_, window, _| {
        assert!(
            shows_tagged_mark(window, &row),
            "the message tagging the reader is marked as one"
        );
        assert!(
            window
                .elements()
                .iter()
                .any(|element| within(element, &untagging))
                && !shows_tagged_mark(window, &untagging),
            "a message tagging only someone else is drawn unmarked"
        );
        for uncounted in [
            tr::profile::show(&outsider_name),
            tr::profile::show(tr::unknown_user()),
        ] {
            assert!(
                in_scope(window, &row, &uncounted).is_none(),
                "a tag that does not count is a chip: {uncounted}"
            );
        }
    })
    .unwrap();
    click_within(cx, window, &row, &counted);
    settle(cx, window, |window| {
        window
            .find_all_by_label(member_name)
            .iter()
            .any(|element| within(element, "card-name"))
    });
    press(cx, window, "escape");
    settle(cx, window, |window| {
        !window
            .elements()
            .iter()
            .any(|element| within(element, "card-name"))
    });
}

/// Whether the row `row` names carries the mark of a message that tags the reader.
fn shows_tagged_mark(window: &Window, row: &str) -> bool {
    window
        .elements()
        .iter()
        .any(|element| within(element, row) && within(element, "tagged-mark"))
}

/// A message held for a file the app closed on before it arrived: the next start finds it cut
/// off, and Edit takes it back into the box, with its tag and custom emoji, while the deployment
/// lets it go. Returns the window, a second device of the member's over `storage`.
#[allow(clippy::too_many_arguments)]
fn a_message_cut_off_is_taken_back(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    member: &Client,
    member_name: &str,
    owner_name: &str,
    owner_id: UserId,
    emoji: CustomEmojiId,
    channel: ChannelId,
    storage: Rc<MemoryStorage>,
    directory: &Path,
) -> AnyWindowHandle {
    let reserved = block_on(
        member.call(operations::init_attachment_upload(&support::request(
            json!({
                "byteSize": 1024,
                "fileName": "cut-off.bin",
                "mimeType": "application/octet-stream",
            }),
        ))),
    )
    .expect("reserving a file");
    let content = format!("taken back <@{}> <:{}>", owner_id.0, emoji.0);
    match block_on(member.call(operations::create_message(
        &channel,
        &support::request(json!({
            "content": content,
            "attachments": [reserved.id],
            "mayHold": true,
            "awaitUploads": true,
        })),
    )))
    .expect("sending while the file uploads")
    {
        CreateMessageAnswer::Status202(_) => {}
        CreateMessageAnswer::Status201(_) => panic!("a message awaiting its file was posted"),
    }
    // What the app notes of an upload handed over to the session, as the run that closed left it.
    let member_id = member.session().expect("signed in").user_id;
    storage.set(
        "aspen.uploads.detached",
        &json!([{
            "userId": member_id,
            "attachmentId": reserved.id,
            "name": "cut-off.bin",
            "mimeType": "application/octet-stream",
            "byteSize": 1024,
        }])
        .to_string(),
    );
    let window = sign_in_over(cx, io, origin, member_name, storage, WINDOW);
    let edit = tr::pending::edit();
    settle(cx, window, |window| {
        window.find_all_by_label(&edit).iter().any(|button| {
            button.path().iter().any(|on| match on {
                ElementId::Name(name) => name.starts_with("unsent-edit"),
                _ => false,
            })
        })
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "unsent-interrupted");
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_label(&edit)
            .into_iter()
            .find(|button| {
                button.path().iter().any(|on| match on {
                    ElementId::Name(name) => name.starts_with("unsent-edit"),
                    _ => false,
                })
            })
            .unwrap();
        support::drive::click(window, &button, cx);
    })
    .unwrap();
    let decoded = format!("taken back @{owner_name} :aspen:");
    settle(cx, window, |window| {
        support::drive::box_value(window, "general") == decoded
    });
    save(cx, window, directory, "unsent-taken-back");
    let held = block_on(member.call(operations::list_held_messages(
        &operations::ListHeldMessagesQuery {
            cursor: None,
            limit: None,
        },
    )))
    .expect("reading the held messages");
    assert!(
        held.data.iter().all(|held| held.content != content),
        "the deployment still holds the message taken back"
    );
    window
}

/// The owner adds an emoji from a picture, which is scaled to fit, renames it, and removes it.
fn emoji_are_managed_in_community_settings(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    owner: &Client,
    owner_name: &str,
    community: CommunityId,
    directory: &Path,
) {
    let window = sign_in(cx, io, origin, owner_name);
    settle(cx, window, |window| shows_box(window, "general"));
    click_label(cx, window, &tr::community_settings::open());
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::community_settings::emoji_tab())
            .is_some()
    });
    click_label(cx, window, &tr::community_settings::emoji_tab());
    shows_within(cx, window, "emoji-list", ":aspen:");
    shows_within(cx, window, "emoji-add", &tr::emoji_panel::choose_picture());
    save(cx, window, directory, "emoji-tab");

    // A picture larger than an emoji is shown at, named as a file with a space in its name.
    let picked = directory.join("picked");
    std::fs::create_dir_all(&picked).unwrap();
    let file = picked.join("party parrot.png");
    std::fs::write(
        &file,
        support::picture(300, 200, ImageFormat::Png, [200, 60, 120]),
    )
    .unwrap();
    click_within(cx, window, "emoji-add", &tr::emoji_panel::choose_picture());
    settle(cx, window, |_| true);
    for _ in 0..100 {
        if cx.did_prompt_for_paths() {
            break;
        }
        linger(cx, window, Duration::from_millis(50));
    }
    cx.simulate_path_prompt_response(|_| Some(vec![file]));
    shows_within(cx, window, "emoji-add", &tr::emoji_panel::change_picture());
    settle(cx, window, |window| {
        in_scope(window, "emoji-add", &tr::emoji_panel::name_label())
            .and_then(|field| field.value().map(str::to_owned))
            .is_some_and(|name| name == "party_parrot")
    });
    save(cx, window, directory, "emoji-picked");
    click_within(cx, window, "emoji-add", &tr::emoji_panel::add());
    let added = wait_for_emoji(cx, window, owner, community, |emoji| {
        emoji
            .iter()
            .find(|emoji| emoji.name == "party_parrot")
            .cloned()
    });
    let icon = block_on(owner.call(operations::get_icon(&added.icon))).expect("reading its icon");
    let bytes = block_on(io.send(aspen_client_core::net::Request {
        method: aspen_client_api::Method::Get,
        url: icon.download_url.clone(),
        headers: Vec::new(),
        body: None,
    }))
    .expect("reading its picture")
    .body;
    let shown = image::load_from_memory(&bytes).expect("a picture");
    assert_eq!(
        (shown.width(), shown.height()),
        (128, 85),
        "the picture was scaled to fit 128 pixels"
    );
    shows_within(cx, window, "emoji-list", ":party_parrot:");
    save(cx, window, directory, "emoji-added");

    let rename = format!("emoji-rename-{}", added.id);
    click_within(cx, window, &rename, &tr::emoji_panel::rename());
    let row = format!("emoji-row-{}", added.id);
    shows_within(cx, window, &row, &tr::emoji_panel::name_label());
    press(cx, window, "secondary-a");
    input(cx, window, "parrot_renamed");
    save(cx, window, directory, "emoji-renaming");
    press(cx, window, "enter");
    wait_for_emoji(cx, window, owner, community, |emoji| {
        emoji
            .iter()
            .find(|emoji| emoji.name == "parrot_renamed")
            .cloned()
    });
    shows_within(cx, window, "emoji-list", ":parrot_renamed:");

    click_within(
        cx,
        window,
        &format!("emoji-remove-{}", added.id),
        &tr::emoji_panel::remove(),
    );
    save(cx, window, directory, "emoji-removing");
    click_within(
        cx,
        window,
        &format!("emoji-remove-now-{}", added.id),
        &tr::emoji_panel::remove_now(),
    );
    wait_for_emoji(cx, window, owner, community, |emoji| {
        (!emoji.iter().any(|emoji| emoji.id == added.id)).then_some(())
    });
    settle(cx, window, |window| {
        in_scope(window, "emoji-list", ":parrot_renamed:").is_none()
    });
    save(cx, window, directory, "emoji-removed");
}

/// Typing, then quitting before typing pauses, keeps the draft.
fn the_draft_is_kept_as_the_app_quits(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    member: &Client,
    channel: ChannelId,
    storage: &MemoryStorage,
) {
    click_box(cx, window, "general");
    press(cx, window, "end");
    input(cx, window, " kept at quit");
    assert!(
        !storage
            .get("aspen.drafts")
            .is_some_and(|kept| kept.contains("kept at quit")),
        "the draft was kept before the app quit, so quitting is not what kept it"
    );
    cx.update(|cx| cx.shutdown());
    let me = member.session().expect("signed in").user_id;
    let kept = storage.get("aspen.drafts").expect("the drafts kept");
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    let draft = kept
        .as_object()
        .unwrap()
        .iter()
        .find(|(key, _)| {
            key.starts_with(&me.0.to_string()) && key.ends_with(&channel.0.to_string())
        })
        .unwrap_or_else(|| panic!("no draft kept of general: {kept}"));
    assert!(
        draft.1.to_string().contains("kept at quit"),
        "the draft kept is not what was typed: {}",
        draft.1
    );
}

/// Reads `community`'s emoji until `found` finds what it waits for, the app running meanwhile.
fn wait_for_emoji<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Client,
    community: CommunityId,
    mut found: impl FnMut(&[aspen_wire::message_enum::CustomEmoji]) -> Option<T>,
) -> T {
    for _ in 0..100 {
        let listed = block_on(me.call(operations::read_emoji(&community))).expect("reading emoji");
        if let Some(found) = found(&listed.data) {
            return found;
        }
        linger(cx, window, Duration::from_millis(100));
    }
    panic!("the community's emoji never changed as expected");
}

fn post(me: &Client, channel: ChannelId, content: &str) -> MessageId {
    match block_on(me.call(operations::create_message(
        &channel,
        &support::request(serde_json::json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

fn content_of(me: &Client, message: MessageId) -> String {
    block_on(me.call(operations::get_message(
        &message,
        &operations::GetMessageQuery { include: None },
    )))
    .expect("reading the message")
    .data
    .content
}

fn row(message: MessageId) -> String {
    format!("message-{message}")
}

/// Opens the editor of `message`, the newest, from its actions, once its row shows.
fn open_editor(cx: &mut HeadlessAppContext, window: AnyWindowHandle, message: MessageId) {
    let row = row(message);
    for _ in 0..50 {
        hover_newest(cx, window, "general");
        let edit = cx
            .update_window(window, |_, window, _| {
                in_scope(window, &row, &tr::edit_message())
            })
            .unwrap();
        if let Some(edit) = edit {
            cx.update_window(window, |_, window, cx| {
                support::drive::click(window, &edit, cx)
            })
            .unwrap();
            settle(cx, window, |window| {
                window
                    .try_find_by_label(&tr::edit_message_label())
                    .is_some()
            });
            return;
        }
        linger(cx, window, Duration::from_millis(100));
    }
    panic!("the row of {message} never offered Edit");
}

fn editor_closed(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::edit_message_label())
            .is_none()
    });
}

fn editor_value_in(window: &Window) -> Option<String> {
    window
        .try_find_by_label(&tr::edit_message_label())
        .and_then(|field| field.value().map(str::to_owned))
}

fn editor_value(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        editor_value_in(window).unwrap_or_default()
    })
    .unwrap()
}

/// A small PNG for the custom emoji.
fn picture() -> Vec<u8> {
    let mut bytes = Vec::new();
    RgbImage::from_pixel(32, 32, image::Rgb([40, 160, 90]))
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}
