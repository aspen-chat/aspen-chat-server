//! What a conversation shows as the store it draws from is filled again, and, on a touch screen,
//! what a finger does to it ([`touch`]).

mod touch;

use super::Conversation;
use crate::markdown::{Clicked, SpoilerKey};
use crate::media::Media;
use crate::theme::{self, Choices};
use crate::threads::ThreadPanel;
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::deployments::{Deployments, DeploymentsOptions};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::identity_of;
use aspen_client_core::net::stream::{Connector, Incoming};
use aspen_client_core::net::{
    Client, ClientOptions, Enough, MediaRead, MediaReader, MemoryDeviceCredentialStore,
    MemorySessionStore, MemoryStorage, Request, Response, Runtime, Session, SessionStore as _,
    Spawn, Unanswered, UnrecordedSession,
};
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{Status, Sync, SyncListener, Watched};
use aspen_client_core::testing::{
    Connection, Script, Scripted, ScriptedTransport, Solved, TestRuntime, json, path, problem,
    record_json,
};
use aspen_client_io::Io;
use aspen_wire::limits::LIMITS;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, MessageId};
use futures::future::LocalBoxFuture;
use gpui_kit::component::Root;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, IntoElement, MouseButton,
    ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window,
    WindowAppearance, div, point, px,
};
use image::{ImageFormat, RgbaImage};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::rc::Rc;

const ORIGIN: &str = "https://chat.example.org";
/// 2027-01-15T08:00:00Z, the server's time too.
const NOW: i64 = 1_800_000_000_000;
const SERVER_TIME: &str = "2027-01-15T08:00:00Z";
const ME: &str = "11111111-1111-7111-8111-000000000001";
const COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000009";
const CHANNEL: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000001";
const THREAD: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000002";
const STARTER: &str = "eeeeeeee-eeee-7eee-8eee-000000000001";
const REPLY: &str = "eeeeeeee-eeee-7eee-8eee-000000000002";

fn id<T: serde::de::DeserializeOwned>(id: &str) -> T {
    serde_json::from_value(json!(id)).unwrap()
}

fn message(id: &str, channel: &str, content: &str, thread: Option<&str>) -> Value {
    record_json(
        "message",
        json!({
            "id": id, "channelId": channel, "author": ME, "timestamp": SERVER_TIME,
            "content": content, "thread": thread,
        }),
    )
}

fn channel() -> Value {
    record_json(
        "channel",
        json!({ "id": CHANNEL, "community": COMMUNITY, "name": "general", "ty": "text" }),
    )
}

fn thread() -> Value {
    record_json(
        "channel",
        json!({
            "id": THREAD, "community": COMMUNITY, "name": "thread", "ty": "thread",
            "parentChannel": CHANNEL, "starterMessage": STARTER,
        }),
    )
}

/// A deployment whose one community has one channel, whose one message starts a thread of one
/// reply.
fn deployment(request: &Request) -> Response {
    let listed = |data: Value| json!({ "data": data, "included": {}, "nextCursor": null });
    let window = |message: Value| json!({ "data": [message], "included": {}, "moreBefore": false, "moreAfter": false });
    let starter = || message(STARTER, CHANNEL, "what starts it", Some(THREAD));
    let body = match path(request).as_str() {
        "/api/v1/deployment" => json!({
            "displayName": "Gardeners", "icon": null, "webClientUrl": ORIGIN, "limits": LIMITS,
        }),
        "/api/v1/users/@me" => record_json("user", json!({ "id": ME, "name": "me" })),
        "/api/v1/users/@me/communities" => json!({
            "data": [record_json("community", json!({ "id": COMMUNITY, "name": "Garden" }))],
            "included": { "channels": [channel()] },
        }),
        "/api/v1/users/@me/blocks"
        | "/api/v1/users/@me/dms"
        | "/api/v1/users/@me/thread-follows" => listed(json!([])),
        "/api/v1/users/@me/preferences" => json!({ "values": {}, "updatedAt": null }),
        "/api/v1/auth/methods" => json!({
            "federationDomain": null, "identityProviders": [], "passkeys": null,
            "protocol": { "version": 1, "minimum": 1 }, "push": null,
            "registrationInviteRequired": false,
            "software": { "name": "aspen", "version": "1" }, "twoFactorRequired": false,
        }),
        sent if sent == format!("/api/v1/channels/{CHANNEL}/messages") => window(starter()),
        sent if sent == format!("/api/v1/channels/{THREAD}/messages") => {
            window(message(REPLY, THREAD, "what answers it", None))
        }
        sent if sent == format!("/api/v1/channels/{THREAD}") => thread(),
        sent if sent == format!("/api/v1/messages/{STARTER}") => {
            json!({ "data": starter(), "included": {} })
        }
        _ => return problem(404, "notFound"),
    };
    json(200, body)
}

/// What spoilers cover in the message [`covering`] has: files of every kind and the cards of two
/// links, each named with this.
const SECRET: &str = "the secret ending";

/// The files of [`covering`]'s message: a picture where one is drawn, and otherwise text.
struct Files;

impl MediaReader for Files {
    fn read_media(
        &self,
        url: String,
        _: usize,
        _: Enough,
    ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
        let mut body = Vec::new();
        if url.ends_with("preview") || url.ends_with(".png") {
            RgbaImage::new(64, 36)
                .write_to(&mut Cursor::new(&mut body), ImageFormat::Png)
                .unwrap();
        } else {
            body.extend(format!("{SECRET}, written").as_bytes());
        }
        let read = MediaRead {
            status: 200,
            content_type: None,
            cache_control: None,
            body,
            complete: true,
        };
        Box::pin(async move { Ok(read) })
    }
}

/// `deployment`, its message one whose every file and link is a spoiler.
fn covering(request: &Request) -> Response {
    if path(request) != format!("/api/v1/channels/{CHANNEL}/messages") {
        return deployment(request);
    }
    let files = [
        ("picture.png", "image/png"),
        ("video.mp4", "video/mp4"),
        ("sound.mp3", "audio/mpeg"),
        ("page.txt", "text/plain"),
        ("archive.zip", "application/zip"),
    ];
    let files = files
        .into_iter()
        .enumerate()
        .map(|(at, (name, mime_type))| {
            let preview = json!({
                "url": "https://files.invalid/preview", "mimeType": "image/webp",
                "width": 640, "height": 360,
            });
            let seen = mime_type.starts_with("image") || mime_type.starts_with("video");
            record_json(
                "attachment",
                json!({
                    "id": format!("abababab-abab-7bab-8bab-{at:012}"),
                    "fileName": format!("{SECRET} {name}"), "mimeType": mime_type,
                    "downloadUrl": format!("https://files.invalid/{name}"), "inline": true,
                    "preview": seen.then_some(preview), "spoiler": true,
                    "description": format!("{SECRET}, described"),
                }),
            )
        });
    let files: Vec<Value> = files.collect();
    let card = |url: &str, video: Value| {
        json!({
            "url": url, "title": format!("{SECRET}, titled"),
            "description": format!("{SECRET}, told"), "siteName": format!("{SECRET}'s site"),
            "imageUrl": null, "imageWidth": null, "imageHeight": null, "themeColor": null,
            "video": video,
        })
    };
    let (page, video) = (
        "https://page.invalid/a",
        "https://www.youtube.com/watch?v=a",
    );
    let player = json!({
        "src": "https://www.youtube-nocookie.com/embed/a", "width": 560, "height": 315,
    });
    let mut message = message(STARTER, CHANNEL, &format!("||{page}|| ||{video}||"), None);
    message["attachments"] = files.iter().map(|file| file["id"].clone()).collect();
    message["linkPreviews"] = json!([card(page, Value::Null), card(video, player)]);
    json(
        200,
        json!({
            "data": [message], "included": { "attachments": files },
            "moreBefore": false, "moreAfter": false,
        }),
    )
}

/// A `ready` that vouches for everything missed, or does not, and the end of its replay.
fn connected(complete: bool) -> Vec<Incoming> {
    [
        json!({
            "type": "ready", "userId": ME, "resumed": false, "replayComplete": complete,
            "replayedSince": null, "catchUpFollows": true, "webClientBuild": null,
            "serverTime": SERVER_TIME,
        }),
        json!({ "type": "caughtUp" }),
    ]
    .map(|frame| Incoming::Text(frame.to_string()))
    .into()
}

/// What the store changed and the sync became, as the app's window hears of both: noted as they
/// happen and followed later.
#[derive(Default)]
struct Notes {
    heard: RefCell<Vec<Vec<Topic>>>,
    /// How often a change left the store without a window of the channel or the thread.
    away: Cell<usize>,
    sync: RefCell<Option<Sync>>,
}

impl SyncListener for Notes {
    fn changed(&self, topics: &[Topic]) {
        if let Some(sync) = &*self.sync.borrow() {
            let store = sync.store();
            let away = [CHANNEL, THREAD]
                .iter()
                .any(|channel| store.messages(id(channel)).is_none());
            self.away.set(self.away.get() + usize::from(away));
        }
        self.heard.borrow_mut().push(topics.to_vec());
    }

    fn status(&self, _: Status) {
        self.heard.borrow_mut().push(Vec::new());
    }

    fn arrived(&self, _: &Message, _: bool) {}
}

struct Shown {
    channel: Entity<Conversation>,
    thread: Option<Entity<ThreadPanel>>,
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(div().size_full().child(self.channel.clone()))
            .children(
                self.thread
                    .clone()
                    .map(|thread| div().size_full().child(thread)),
            )
    }
}

struct Open {
    sync: Sync,
    runtime: Rc<TestRuntime>,
    script: Rc<Script>,
    notes: Rc<Notes>,
    window: AnyWindowHandle,
    shown: Entity<Shown>,
}

impl Open {
    /// Lets everything under way finish, the views following what the store changed. Time
    /// passes, since the store takes a read begun as a record was let go for one that predates
    /// its going.
    fn settle(&self, cx: &mut TestAppContext) {
        for round in 0.. {
            cx.run_until_parked();
            self.runtime.now.set(self.runtime.now.get() + 1);
            let notes = std::mem::take(&mut *self.notes.heard.borrow_mut());
            if notes.is_empty() {
                return;
            }
            assert!(round < 50, "the store never settles: {notes:?}");
            self.with(cx, |shown, window, cx| {
                for topics in notes {
                    shown
                        .channel
                        .update(cx, |channel, cx| channel.changed(&topics, cx));
                    if let Some(thread) = &shown.thread {
                        thread.update(cx, |thread, cx| thread.changed(&topics, window, cx));
                    }
                }
            });
            self.draw(cx);
        }
    }

    fn with<R>(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut Shown, &mut Window, &mut Context<Shown>) -> R,
    ) -> R {
        cx.update_window(self.window, |_, window, cx| {
            self.shown.update(cx, |shown, cx| act(shown, window, cx))
        })
        .unwrap()
    }

    fn draw(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    /// Whether the window draws the row of `message`.
    fn draws(&self, message: &str, cx: &mut TestAppContext) -> bool {
        self.draw(cx);
        let row = super::row_id(id::<MessageId>(message));
        cx.update_window(self.window, |_, window, _| {
            window
                .elements()
                .iter()
                .any(|element| element.path().last() == Some(&row))
        })
        .unwrap()
    }

    /// Has the channel's view keep no place, so that no window comes with a bootstrap, as when its
    /// read fails, and the conversation reads its own.
    fn keep_no_place(&self, cx: &mut TestAppContext) {
        self.with(cx, |shown, _, cx| {
            shown
                .channel
                .update(cx, |channel, _| channel.watched = Watched::default())
        });
    }

    /// What assistive technology is told of each thing the window shows.
    fn heard(&self, cx: &mut TestAppContext) -> Vec<Value> {
        let tree = cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.debug_a11y_tree_json()
        });
        let tree: Value = serde_json::from_str(&tree.unwrap().expect("a tree")).unwrap();
        let nodes = tree["nodes"].as_object().unwrap().values();
        nodes.map(|node| node["aria"].clone()).collect()
    }

    /// How many requests went to `to`.
    fn asked(&self, to: &str) -> usize {
        self.script
            .paths()
            .iter()
            .filter(|sent| *sent == to)
            .count()
    }

    /// Loses the connection's replay: the next connection cannot vouch for everything missed,
    /// so the sync reads everything again.
    fn reconnect(&self, cx: &mut TestAppContext) {
        assert_eq!(self.sync.status(), Status::Reconnecting);
        let bootstraps = self.sync.store().bootstraps();
        for wait in self.runtime.waiting() {
            self.runtime.end_waits(wait);
        }
        self.settle(cx);
        assert_eq!(self.sync.status(), Status::Live);
        assert_eq!(
            self.sync.store().bootstraps(),
            bootstraps + 1,
            "the new connection read nothing again"
        );
    }
}

/// The channel open in a window, at its latest or around `linked`, with its thread beside it
/// when `beside`, over a connection that ends once it has caught up; the next cannot vouch for
/// what was missed.
fn open(linked: Option<&str>, beside: bool, cx: &mut TestAppContext) -> Open {
    open_on(deployment, linked, beside, cx)
}

/// [`open`], on a deployment that answers as `deployment` does.
fn open_on(
    deployment: fn(&Request) -> Response,
    linked: Option<&str>,
    beside: bool,
    cx: &mut TestAppContext,
) -> Open {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::apply(Choices::default(), WindowAppearance::Light, cx);
    });
    let script = Script::new(deployment);
    let runtime = TestRuntime::new(NOW, 1.0);
    runtime.waits_end.set(false);
    let client = {
        let (script, runtime) = (script.clone(), runtime.clone());
        move || {
            let sessions = MemorySessionStore::default();
            sessions.save(&Session {
                user_id: id(ME),
                refresh_token: "refresh".into(),
                session_token: "token".into(),
                session_token_expires: "2030-01-01T00:00:00Z".into(),
                two_factor_enrollment_required: false,
                email_verification_required: false,
                server: None,
            });
            Client::new(ClientOptions {
                base_url: ORIGIN.into(),
                loopback_plain_text: false,
                transport: Rc::new(ScriptedTransport(script.clone())),
                runtime: runtime.clone(),
                sessions: Box::new(sessions),
                unrecorded_session: UnrecordedSession::Adopt,
                devices: Box::new(MemoryDeviceCredentialStore::default()),
                clock: None,
                solver: Rc::new(Solved(None)),
            })
            .unwrap()
        }
    };
    let executor = cx.foreground_executor().clone();
    let spawn: Spawn = Rc::new(move |work| executor.spawn(work).detach());
    let connector = Scripted::new([
        Connection::ending(connected(true)),
        Connection::open(connected(false)),
    ]);
    let sync = Sync::new(
        client(),
        runtime.clone() as Rc<dyn Runtime>,
        connector as Rc<dyn Connector>,
        spawn.clone(),
        Rc::new(MemoryStorage::default()),
    )
    .unwrap();
    let notes = Rc::new(Notes::default());
    *notes.sync.borrow_mut() = Some(sync.clone());
    sync.listen(notes.clone());
    sync.start();
    cx.run_until_parked();
    let io = Io::new().unwrap();
    let drafts = Drafts::new(Rc::new(MemoryStorage::default()));
    let deployments = {
        let home = sync.clone();
        Deployments::new(DeploymentsOptions {
            home: sync.client().clone(),
            client: Box::new(move |_| client()),
            sync: Box::new(move |_| home.clone()),
            sync_stopped: Box::new(|_| {}),
            runtime: runtime.clone(),
            spawn,
        })
    };
    let read = sync.clone();
    let view: Rc<RefCell<Option<Entity<Shown>>>> = Rc::default();
    let window = cx.add_window(|window, cx| {
        let navigate: crate::navigate::Navigate = Rc::new(|_, _, _| {});
        let channel = cx.new(|cx| {
            Conversation::new(
                read.clone(),
                io.clone(),
                drafts.clone(),
                deployments.clone(),
                navigate.clone(),
                id::<ChannelId>(CHANNEL),
                linked.map(id),
                window,
                cx,
            )
        });
        let thread = beside.then(|| {
            cx.new(|cx| {
                ThreadPanel::new(
                    read,
                    io,
                    drafts,
                    deployments,
                    navigate,
                    &channel,
                    id(CHANNEL),
                    id(STARTER),
                    window,
                    cx,
                )
            })
        });
        let shown = cx.new(|_| Shown { channel, thread });
        *view.borrow_mut() = Some(shown.clone());
        // The kit's root, which the dialogs and sheets a conversation opens are drawn in.
        Root::new(shown, window, cx)
    });
    let open = Open {
        sync,
        runtime,
        script,
        notes,
        window: window.into(),
        shown: view.take().unwrap(),
    };
    open.settle(cx);
    open
}

/// The message [`told_whole`]'s channel holds: a reply saying something of every kind a message's
/// text can, with a picture that is described, two reactions, and an edit.
const TOLD: &str = "eeeeeeee-eeee-7eee-8eee-000000000003";
const PICTURE: &str = "abababab-abab-7bab-8bab-000000000001";
/// What the row of [`TOLD`] is named.
const NAMED: &str = "me, Replying to me, Look at this page, @me: hidden spoiler. \
    Quote: so it was said, 1. first, 2. second, Image: A red bicycle, Edited, Reactions: 👍 2, ";

/// `deployment`, its channel holding [`TOLD`], [`STARTER`], and two system messages.
fn told_whole(request: &Request) -> Response {
    if path(request) != format!("/api/v1/channels/{CHANNEL}/messages") {
        return deployment(request);
    }
    let text = format!(
        "Look at **this** page, <@{ME}>: ||{SECRET}||.\n\
         > so it was said\n\n1. first\n2. second"
    );
    let mut told = message(TOLD, CHANNEL, &text, None);
    told["replyTo"] = STARTER.into();
    told["editedAt"] = SERVER_TIME.into();
    told["attachments"] = json!([PICTURE]);
    let mut joined = message(REPLY, CHANNEL, "", None);
    joined["kind"] = "memberJoined".into();
    let picture = record_json(
        "attachment",
        json!({
            "id": PICTURE, "fileName": "img.png", "mimeType": "image/png",
            "downloadUrl": "https://files.invalid/img.png", "inline": true,
            "description": "A red bicycle",
        }),
    );
    json(
        200,
        json!({
            "data": [message(STARTER, CHANNEL, "what starts it", None), joined, told],
            "included": {
                "attachments": [picture],
                "reactions": [{ "messageId": TOLD, "emoji": "👍", "count": 2, "me": true, "users": [ME] }],
            },
            "moreBefore": false, "moreAfter": false,
        }),
    )
}

/// The name of a row holds all its message says, in the order it is told: a screen reader says a
/// focused row's name, and nothing within it.
#[gpui_kit::test]
fn a_row_is_named_by_all_its_message_says(cx: &mut TestAppContext) {
    let io = Io::new().unwrap();
    cx.update(|cx| Media::install_reading(&io, Rc::new(Files), cx));
    let open = open_on(told_whole, None, false, cx);
    VisualTestContext::from_window(open.window, cx).simulate_accessibility_activation();
    let names = |open: &Open, cx: &mut TestAppContext| -> Vec<String> {
        open.heard(cx)
            .iter()
            .filter(|aria| aria["role"] == "Article")
            .map(|aria| aria["label"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    let at = {
        let store = open.sync.store();
        let sent = store.message(id(STARTER)).unwrap().timestamp;
        open.shown.read_with(cx, |shown, cx| {
            let io = shown.channel.read(cx).io.clone();
            aspen_client_core::i18n::date_time(io.local_time(sent.timestamp_millis()))
        })
    };
    assert_eq!(
        names(&open, cx),
        [
            format!("me, what starts it, {at}"),
            format!("me joined the community. {at}"),
            format!("{NAMED}{at}"),
        ]
    );

    // Once the reader reveals the spoiler it is said, in time.
    open.with(cx, |shown, window, cx| {
        let revealed = SpoilerKey {
            message: id(TOLD),
            text: 0,
            spoiler: 0,
        };
        shown.channel.update(cx, |channel, cx| {
            channel.clicked(Clicked::Reveal(revealed), window, cx)
        });
    });
    assert_eq!(
        names(&open, cx)[2],
        format!("{NAMED}{at}").replace("hidden spoiler", SECRET)
    );
}

const RUDE: &str = "11111111-1111-7111-8111-000000000002";
const ELSEWHERE: &str = "eeeeeeee-eeee-7eee-8eee-000000000004";
const ECHOED: &str = "eeeeeeee-eeee-7eee-8eee-000000000005";

/// `deployment`, its channel holding a message by [`RUDE`] and an echo of their reply in a thread,
/// then [`TOLD`], which answers that message and links to another of theirs with a covered picture.
fn told_of_another(request: &Request) -> Response {
    if path(request) != format!("/api/v1/channels/{CHANNEL}/messages") {
        return deployment(request);
    }
    let by_them = |id: &str, channel: &str, content: &str| {
        let mut message = message(id, channel, content, None);
        message["author"] = RUDE.into();
        message
    };
    let mut echo = by_them(REPLY, CHANNEL, "");
    echo["kind"] = "threadEcho".into();
    echo["echoOf"] = ECHOED.into();
    let mut linked = by_them(ELSEWHERE, THREAD, "A rude link with ||a secret||");
    linked["attachments"] = json!([PICTURE]);
    let mut told = message(TOLD, CHANNEL, "Did you see this?", None);
    told["replyTo"] = STARTER.into();
    told["linkedMessages"] = json!([ELSEWHERE]);
    let picture = record_json(
        "attachment",
        json!({
            "id": PICTURE, "fileName": "img.png", "mimeType": "image/png", "spoiler": true,
            "downloadUrl": "https://files.invalid/img.png", "inline": true,
            "description": "A rude picture",
        }),
    );
    json(
        200,
        json!({
            "data": [by_them(STARTER, CHANNEL, "A rude remark"), echo, told],
            "included": {
                "users": [record_json("user", json!({ "id": RUDE, "name": "rude" }))],
                "attachments": [picture],
                "messages": [by_them(ECHOED, THREAD, "A rude reply"), linked],
                "linkedMessages": [
                    { "community": COMMUNITY, "id": ELSEWHERE, "state": "available" },
                ],
            },
            "moreBefore": false, "moreAfter": false,
        }),
    )
}

/// `told_of_another`, the reader having blocked [`RUDE`].
fn told_of_someone_blocked(request: &Request) -> Response {
    if path(request) == "/api/v1/users/@me/blocks" {
        let block = json!({ "user": RUDE, "createdAt": SERVER_TIME });
        return json(
            200,
            json!({ "data": [block], "included": {}, "nextCursor": null }),
        );
    }
    told_of_another(request)
}

/// The names of the rows drawn, and all the tree says beside them.
fn rows_and_rest(open: &Open, cx: &mut TestAppContext) -> (Vec<String>, String) {
    let heard = open.heard(cx);
    let (rows, rest): (Vec<_>, Vec<_>) = heard.iter().partition(|aria| aria["role"] == "Article");
    (
        rows.iter()
            .map(|aria| aria["label"].as_str().unwrap_or_default().to_owned())
            .collect(),
        rest.iter().map(|aria| aria.to_string()).collect(),
    )
}

/// What [`told_of_another`]'s channel shows of [`RUDE`]'s messages while nobody is blocked.
fn shows_their_words(open: &Open, cx: &mut TestAppContext) {
    let (names, drawn) = rows_and_rest(open, cx);
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names[0].starts_with("rude, A rude remark, "), "{names:?}");
    assert!(names[1].contains("A rude reply"), "{names:?}");
    assert!(
        names[2].starts_with(
            "me, Replying to rude, Did you see this? Quoting rude: A rude link with hidden \
             spoiler, Image hidden as a spoiler, "
        ),
        "{names:?}"
    );
    for shown in ["A rude link with", "A rude remark"] {
        assert!(drawn.contains(shown), "{shown:?} is not drawn: {drawn}");
    }
}

/// What it shows once they are: their own messages fold into a run, and the message answering and
/// linking to theirs says who wrote those and none of their words, drawn or named.
fn shows_none_of_their_words(open: &Open, cx: &mut TestAppContext) {
    let (names, drawn) = rows_and_rest(open, cx);
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0], "2 blocked messages");
    assert!(
        names[1].starts_with(
            "me, Replying to rude, Did you see this? Quoting rude: 1 blocked message, "
        ),
        "{names:?}"
    );
    assert!(
        drawn.contains("Replying to rude 1 blocked message"),
        "the reply's line says it is blocked: {drawn}"
    );
    let all = format!("{}{drawn}", names.concat());
    for unsaid in ["A rude", "a secret"] {
        assert!(!all.contains(unsaid), "{unsaid:?} is said: {all}");
    }
}

fn open_told_of_another(deployment: fn(&Request) -> Response, cx: &mut TestAppContext) -> Open {
    let io = Io::new().unwrap();
    cx.update(|cx| Media::install_reading(&io, Rc::new(Files), cx));
    let open = open_on(deployment, None, false, cx);
    VisualTestContext::from_window(open.window, cx).simulate_accessibility_activation();
    assert!(open.draws(TOLD, cx), "the channel never loaded");
    open
}

#[gpui_kit::test]
fn the_words_of_someone_blocked_are_hidden_wherever_a_row_quotes_them(cx: &mut TestAppContext) {
    let open = open_told_of_another(told_of_someone_blocked, cx);
    shows_none_of_their_words(&open, cx);
}

/// A block made on another deployment the account uses hides them as one made here does, in a
/// channel already open, and lifting it shows them again.
#[gpui_kit::test]
fn a_block_made_elsewhere_hides_their_words_while_the_channel_is_open(cx: &mut TestAppContext) {
    let open = open_told_of_another(told_of_another, cx);
    shows_their_words(&open, cx);
    let domain = "chat.example.org";
    let them = identity_of(id(RUDE), None, None, domain, None);
    open.sync
        .set_blocked_identities(domain, None, HashSet::from([them]));
    open.settle(cx);
    shows_none_of_their_words(&open, cx);
    open.sync
        .set_blocked_identities(domain, None, HashSet::new());
    open.settle(cx);
    shows_their_words(&open, cx);
}

#[gpui_kit::test]
fn a_channels_messages_are_read_again_once_a_bootstrap_lets_them_go(cx: &mut TestAppContext) {
    let open = open(None, false, cx);
    assert!(open.draws(STARTER, cx), "the channel never loaded");
    open.keep_no_place(cx);
    open.reconnect(cx);
    assert!(open.draws(STARTER, cx), "the messages never came back");
    assert_eq!(
        open.asked(&format!("/api/v1/channels/{CHANNEL}/messages")),
        2
    );
}

/// The messages of the channel and of the thread beside it are drawn in every frame while
/// everything is read again, so a press meant for one finds it.
#[gpui_kit::test]
fn messages_stay_in_view_while_everything_is_read_again(cx: &mut TestAppContext) {
    let open = open(None, true, cx);
    assert!(open.draws(STARTER, cx) && open.draws(REPLY, cx));
    open.notes.away.set(0);
    open.reconnect(cx);
    assert!(open.draws(STARTER, cx) && open.draws(REPLY, cx));
    assert_eq!(
        open.notes.away.get(),
        0,
        "a view was told of a store without them"
    );
}

/// The reader's own doings in a message outlast its being let go and read again by the
/// conversation itself: an edit half written is the same editor, a video goes on in the same
/// player, and what was opened stays open.
#[gpui_kit::test]
fn what_the_reader_left_in_a_message_outlasts_its_being_read_again(cx: &mut TestAppContext) {
    let open = open(None, false, cx);
    let starter = id::<MessageId>(STARTER);
    let gone = id::<MessageId>(REPLY);
    let address = String::from("https://video.example/watch");
    let (editor, player, row) = open.with(cx, |shown, window, cx| {
        shown.channel.update(cx, |channel, cx| {
            channel.start_editing(starter, window, cx);
            let player = crate::embed::player(
                "https://www.youtube-nocookie.com/embed/aspen".into(),
                "A walk among aspens".into(),
                None,
                cx,
            );
            for message in [starter, gone] {
                channel
                    .players
                    .insert(message, HashMap::from([(address.clone(), player.clone())]));
                channel
                    .revealed_cards
                    .insert(message, HashSet::from([address.clone()]));
            }
            let editor = channel.editing.as_ref().unwrap().editor.entity_id();
            (
                editor,
                player.entity_id(),
                channel.row_focus[&starter].clone(),
            )
        })
    });
    open.keep_no_place(cx);
    open.notes.away.set(0);
    open.reconnect(cx);
    assert_ne!(open.notes.away.get(), 0, "the messages were never away");
    assert!(open.draws(STARTER, cx), "the messages never came back");
    open.with(cx, |shown, _, cx| {
        let channel = shown.channel.read(cx);
        let editing = channel.editing.as_ref().expect("the edit was given up");
        assert_eq!(editing.editor.entity_id(), editor);
        assert_eq!(channel.players[&starter][&address].entity_id(), player);
        assert!(channel.revealed_cards[&starter].contains(&address));
        assert_eq!(channel.row_focus[&starter], row);
        // What is kept of a message the channel does not hold goes once the window says so.
        assert!(!channel.players.contains_key(&gone));
        assert!(!channel.revealed_cards.contains_key(&gone));
    });
}

#[gpui_kit::test]
fn a_linked_message_is_read_around_again(cx: &mut TestAppContext) {
    let open = open(Some(STARTER), false, cx);
    assert!(open.draws(STARTER, cx), "the message never loaded");
    open.keep_no_place(cx);
    open.reconnect(cx);
    assert!(open.draws(STARTER, cx), "the message never came back");
    let around = format!("around={STARTER}");
    let sent = open.script.sent.borrow();
    assert_eq!(
        sent.iter()
            .filter(|request| request.url.contains(&around))
            .count(),
        2
    );
}

#[gpui_kit::test]
fn a_threads_replies_and_record_are_read_again(cx: &mut TestAppContext) {
    let open = open(None, true, cx);
    assert!(open.draws(REPLY, cx), "the thread never loaded");
    open.reconnect(cx);
    assert!(open.draws(REPLY, cx), "the replies never came back");
    assert!(
        open.sync.store().channel(id(THREAD)).is_some(),
        "the thread's record never came back"
    );
}

/// What of `heard` names what the spoilers cover.
fn telling(heard: &[Value]) -> Vec<&Value> {
    let tells = |node: &&Value| node.to_string().contains(SECRET);
    heard.iter().filter(tells).collect()
}

#[gpui_kit::test]
fn nothing_names_what_a_spoiler_covers(cx: &mut TestAppContext) {
    let io = Io::new().unwrap();
    cx.update(|cx| Media::install_reading(&io, Rc::new(Files), cx));
    let open = open_on(covering, None, false, cx);
    VisualTestContext::from_window(open.window, cx).simulate_accessibility_activation();
    let reveal = tr::reveal_spoiler_card().to_string();
    let covers = |heard: &[Value]| {
        let is = |node: &&Value| node["role"] == "Button" && node["label"] == *reveal;
        heard.iter().filter(is).count()
    };
    let heard = open.heard(cx);
    assert_eq!(covers(&heard), 7, "five files and two cards: {heard:#?}");
    assert_eq!(telling(&heard), Vec::<&Value>::new());
    for left in (0..7).rev() {
        cx.update_window(open.window, |_, window, cx| {
            // Its edge: the whole cover reveals, not its words alone.
            let cover = window.find_all_by_label(&reveal)[0].bounds();
            let edge = cover.origin + point(px(3.), cover.size.height / 2.);
            window.pointer_move(edge, None, cx);
            window.pointer_down(edge, MouseButton::Left, cx);
            window.pointer_up(edge, MouseButton::Left, cx);
        })
        .unwrap();
        open.settle(cx);
        let heard = open.heard(cx);
        assert_eq!(covers(&heard), left, "{heard:#?}");
    }
    let heard = open.heard(cx);
    assert!(telling(&heard).len() > 7, "{heard:#?}");
    // What they covered is pressed and reached with Tab: the cards' links, as the files' buttons.
    // The author's picture, hidden from assistive technology, is left to the pointer.
    let of = |role: &'static str| {
        heard
            .iter()
            .filter(move |node| node["role"] == *role && node["hidden"] != true)
    };
    assert_eq!(of("Link").count(), 2, "{heard:#?}");
    for control in of("Link").chain(of("Button")) {
        let actions = control["on_action"].as_array().unwrap();
        for action in ["Click", "Focus"] {
            assert!(actions.contains(&json!(action)), "{control}");
        }
    }
}
