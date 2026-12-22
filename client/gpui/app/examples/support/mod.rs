//! What the examples share: accounts on a running deployment to sign in with, and a community
//! with some history to show.

pub mod admin;
pub mod bots;
pub mod drive;
pub mod mail;

use aspen_client_api::Method;
use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::net::{
    Client, ClientOptions, LoginOutcome, MemoryDeviceCredentialStore, MemorySessionStore, Request,
    ThreadSolver, Transport, UnrecordedSession,
};
use aspen_client_io::Io;
use aspen_wire::message_enum::{Community, Message};
use aspen_wire::{AttachmentId, ChannelId, CommunityId, CustomEmojiId, MessageId};
use futures::executor::block_on;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::json;
use std::io::Cursor;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Every account the examples register signs in with this.
pub const PASSWORD: &str = "correct horse battery staple";

/// A client of the deployment at `origin`, keeping its session in memory.
pub fn client(io: &Io, origin: &str) -> Client {
    Client::new(ClientOptions {
        base_url: origin.into(),
        loopback_plain_text: true,
        transport: Rc::new(io.clone()),
        runtime: Rc::new(io.clone()),
        sessions: Box::new(MemorySessionStore::default()),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(ThreadSolver),
    })
    .unwrap()
}

/// A request as JSON names its fields, so an example lists only those it sets.
pub fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Registers an account with a fresh name on the deployment at `origin` and returns its name.
/// The deployment must allow registration without an invite.
pub fn register(io: &Io, origin: &str) -> String {
    let name = format!("gpui{}", fastrand::u32(..));
    block_on(client(io, origin).call(operations::create_user(
        &Default::default(),
        &request(json!({ "name": name, "password": PASSWORD })),
    )))
    .expect("registering");
    name
}

/// A client signed in as `name`, for the reads that check what the deployment holds.
pub fn signed_in(io: &Io, origin: &str, name: &str) -> Client {
    let client = client(io, origin);
    match block_on(client.login(name, PASSWORD)).expect("signing in") {
        LoginOutcome::SignedIn(_) => client,
        LoginOutcome::SecondFactorRequired { .. } => panic!("{name} has a second factor"),
    }
}

/// A community `seed_community` made.
pub struct Seeded {
    pub community: CommunityId,
    /// The text channel holding the conversation.
    pub channel: ChannelId,
    /// Its second text channel, `random`, where nothing is posted.
    pub other: ChannelId,
    /// The conversation's last message.
    pub newest: MessageId,
}

/// Makes a community owned by `owner`, which `other` joins, whose default channel (the text
/// channel it starts with, where the join is announced) holds their conversation: runs of
/// messages by each in turn, among them long ones, several lines, right-to-left and CJK text, and
/// Markdown, the last of them with reactions.
pub fn seed_community(io: &Io, origin: &str, owner: &str, other: &str) -> Seeded {
    let owner = signed_in(io, origin, owner);
    let other = signed_in(io, origin, other);
    let community = shared_community(&owner, &other);
    let channel = default_channel(&community);
    let community = community.id;
    let random = block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "random", "sortIndex": 1, "ty": "text",
    })))))
    .expect("making a second channel")
    .id;
    let lines = [
        "Markdown: **strong**, *emphasis*, ~~struck~~, `inline code`, a link to \
         <https://example.com/release>, and a spoiler: ||the build is green||.",
        "> A quote from the release notes,\n> over two lines.\n\n- one item\n- two items\n\n\
         1. first\n2. second",
        "```rust\nfn main() {\n    println!(\"hello\");\n}\n```",
        "| Check | Result |\n| --- | :---: |\n| clippy | clean |\n| tests | 105 passed |",
        "Morning! Is everyone around for the release check?",
        "I am. The build finished overnight.",
        "Here is what changed since last week:\n- the sign-in screen\n- the palettes\n- the sync",
        "A long one, to see how a message wraps when it runs past the width of the window: \
         the quick brown fox jumps over the lazy dog, again and again, until the line has no \
         choice but to break and carry on beneath itself.",
        "مرحبا بكم في القناة",
        "你好，世界。今天的会议在三点。",
        "Sounds good 👍",
    ];
    let mut newest = None;
    for n in 0..60 {
        // Runs of three by one person, then three by the other.
        let author = if (n / 3) % 2 == 0 { &owner } else { &other };
        let line = lines[n % lines.len()];
        // Numbered at the end, but for a code block or a table, which the number would break.
        let content = if line.starts_with(['`', '|']) {
            line.to_owned()
        } else {
            format!("{line} ({n})")
        };
        let posted = block_on(author.call(operations::create_message(
            &channel,
            &request(json!({ "content": content })),
        )))
        .expect("posting");
        match posted {
            CreateMessageAnswer::Status201(message) => newest = Some(message.id),
            CreateMessageAnswer::Status202(_) => panic!("message {n} was held"),
        }
    }
    let newest = newest.expect("a message was posted");
    // Reactions on the last message: one both share, and one only the other gave, for the owner
    // to add theirs to.
    for (who, emoji) in [(&owner, "👍"), (&other, "👍"), (&other, "🚀")] {
        block_on(who.call(operations::add_reaction(&newest, &emoji.to_owned()))).expect("reacting");
    }
    Seeded {
        community,
        channel,
        other: random,
        newest,
    }
}

/// Posts `content` to `channel` as `name`, signed in afresh, and answers the message.
pub fn post(io: &Io, origin: &str, name: &str, channel: &ChannelId, content: &str) -> MessageId {
    let author = signed_in(io, origin, name);
    match block_on(author.call(operations::create_message(
        channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

/// Makes a community `owner` owns and `other` has joined by an invite.
pub fn shared_community(owner: &Client, other: &Client) -> Community {
    let name = format!("Screens {}", fastrand::u16(..));
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": name })),
    )))
    .expect("making the community")
    .record;
    join(owner, other, &community);
    community
}

/// Brings `other` into `community` by an invite of `owner`'s.
pub fn join(owner: &Client, other: &Client, community: &Community) {
    let invite = block_on(owner.call(operations::create_invite(
        &community.id,
        &request(json!({})),
    )))
    .expect("inviting");
    block_on(other.call(operations::join_community(
        &community.id,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
}

/// The text channel a community just made starts with, where joins are announced. It is known
/// by the id the community names, never by its place in a listing of the community's channels,
/// which says nothing of which is which: the voice channel a community also starts with has the
/// same sort index.
pub fn default_channel(community: &Community) -> ChannelId {
    community
        .default_channel
        .expect("a community starts with a text channel")
}

/// Makes a community owned by `owner`, which `other` joins, with a voice channel, `Lounge`, for
/// both to call in.
pub fn voice_community(io: &Io, origin: &str, owner: &str, other: &str) -> ChannelId {
    let owner = signed_in(io, origin, owner);
    let other = signed_in(io, origin, other);
    let community = shared_community(&owner, &other).id;
    block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "Lounge", "sortIndex": 1, "ty": "voice",
    })))))
    .expect("making the voice channel")
    .id
}

/// How far `name` has read `channel`, as the deployment holds it.
pub fn read_position(io: &Io, origin: &str, name: &str, channel: ChannelId) -> MessageId {
    block_on(signed_in(io, origin, name).call(operations::get_read_state(&channel)))
        .expect("reading the read position")
        .last_read
}

/// The newest messages of `channel`, newest first, as the deployment holds them for `reader`.
pub fn newest_messages(reader: &Client, channel: ChannelId, count: i32) -> Vec<Message> {
    let query = operations::ListChannelMessagesQuery {
        limit: Some(count),
        ..Default::default()
    };
    block_on(reader.call(operations::list_channel_messages(&channel, &query)))
        .expect("reading the newest messages")
        .data
}

/// The welcome the signed-out screens show the deployment at `origin`, as its profile reads now.
pub fn welcome(io: &Io, origin: &str) -> String {
    let profile = block_on(client(io, origin).deployment_profile()).expect("reading the profile");
    aspen_client_core::signed_out::welcome_text(profile.display_name.as_deref())
}

/// Adds an emoji named `name` to `community` as `me`, its picture `png`.
pub fn custom_emoji(
    me: &Client,
    io: &Io,
    community: CommunityId,
    name: &str,
    png: Vec<u8>,
) -> CustomEmojiId {
    let handle = block_on(me.call(operations::init_icon_upload(&request(json!({
        "byteSize": png.len(), "mimeType": "image/png",
    })))))
    .expect("reserving the icon");
    let stored = block_on(io.send(Request {
        method: Method::Put,
        url: handle.upload_url.clone(),
        headers: vec![(
            "content-type".into(),
            handle.content_type.clone().unwrap_or_else(|| "image/png".into()),
        )],
        body: Some(png),
    }))
    .expect("sending the icon to storage");
    assert!(
        (200..300).contains(&stored.status),
        "storage refused the icon"
    );
    block_on(me.call(operations::confirm_icon_upload(&handle.id))).expect("confirming the icon");
    block_on(me.call(operations::create_emoji(
        &community,
        &request(json!({ "name": name, "icon": handle.id })),
    )))
    .expect("adding the emoji")
    .id
}

/// Waits until the server has made the previews of `attachments`.
pub fn wait_for_previews(me: &Client, attachments: &[AttachmentId]) {
    let started = Instant::now();
    for attachment in attachments {
        loop {
            let record =
                block_on(me.call(operations::get_attachment(attachment))).expect("reading it");
            if record.preview.is_some() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(90),
                "no preview of {} was made",
                record.file_name
            );
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Uploads `bytes` as a file named `name` of type `mime_type`, with `more` of the upload's
/// fields, as the app does: reserved, sent to storage, and confirmed.
pub fn upload(
    me: &Client,
    io: &Io,
    bytes: Vec<u8>,
    name: &str,
    mime_type: &str,
    more: serde_json::Value,
) -> AttachmentId {
    let mut body = json!({ "fileName": name, "mimeType": mime_type, "byteSize": bytes.len() });
    if let (Some(body), Some(more)) = (body.as_object_mut(), more.as_object()) {
        body.extend(more.clone());
    }
    let handle = block_on(me.call(operations::init_attachment_upload(&request(body))))
        .expect("reserving the upload");
    let stored = block_on(io.send(Request {
        method: Method::Put,
        url: handle.upload_url.clone(),
        headers: vec![(
            "content-type".into(),
            handle.content_type.clone().unwrap_or_else(|| mime_type.into()),
        )],
        body: Some(bytes),
    }))
    .expect("sending the file to storage");
    assert!(
        (200..300).contains(&stored.status),
        "storage refused {name}: {}",
        stored.status
    );
    block_on(me.call(operations::confirm_attachment_upload(&handle.id)))
        .expect("confirming the upload");
    handle.id
}

/// A picture of `width` by `height` shading from `color` to its complement, encoded as `format`.
pub fn picture(width: u32, height: u32, format: ImageFormat, color: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        let along = x as f32 / width as f32;
        let down = y as f32 / height as f32;
        let mix = |channel: u8| {
            let from = f32::from(channel);
            (from + (255. - 2. * from) * (along + down) / 2.) as u8
        };
        Rgb([mix(color[0]), mix(color[1]), mix(color[2])])
    });
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

/// Whether this build can call, for a step that needs WebRTC: without the library it says it
/// left `step` out, unless `ASPEN_WEBRTC_REQUIRED` is set, where the library's absence is a
/// failure, as it is to the build that reads the same variable.
pub fn calls_for(step: &str) -> bool {
    if aspen_client_webrtc::AVAILABLE {
        return true;
    }
    assert!(
        std::env::var_os("ASPEN_WEBRTC_REQUIRED").is_none(),
        "{step} needs WebRTC, which ASPEN_WEBRTC_REQUIRED requires and this build lacks"
    );
    println!("{step}: not run, since this build has no WebRTC library");
    false
}

/// What [`posting`] posted to a channel, oldest first.
pub struct Posted {
    pub channel: ChannelId,
    pub messages: Vec<Message>,
}

impl Posted {
    pub fn first(&self) -> MessageId {
        self.messages[0].id
    }

    pub fn newest(&self) -> MessageId {
        self.messages[self.messages.len() - 1].id
    }
}

/// Makes a text channel named `name` in `community`, which `owner` may.
pub fn new_channel(owner: &Client, community: CommunityId, name: &str) -> ChannelId {
    block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": name, "sortIndex": 1, "ty": "text",
    })))))
    .expect("making a channel")
    .id
}

/// Posts `count` messages to `channel` as `name` on a thread of its own, each as `message` has
/// it, within the deployment's ten a second for one person in one channel.
pub fn posting(
    origin: &str,
    name: &str,
    channel: ChannelId,
    count: usize,
    message: fn(usize, &Client, &Io) -> serde_json::Value,
) -> std::thread::JoinHandle<Posted> {
    let (origin, name) = (origin.to_owned(), name.to_owned());
    std::thread::spawn(move || {
        let io = Io::new().unwrap();
        let author = signed_in(&io, &origin, &name);
        let messages = (0..count)
            .map(|n| {
                let request = request(message(n, &author, &io));
                let answer = block_on(author.call(operations::create_message(&channel, &request)));
                std::thread::sleep(std::time::Duration::from_millis(110));
                match answer.expect("posting") {
                    CreateMessageAnswer::Status201(message) => message,
                    CreateMessageAnswer::Status202(_) => panic!("message {n} was held"),
                }
            })
            .collect();
        Posted { channel, messages }
    })
}
