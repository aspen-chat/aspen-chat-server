//! Reads a long conversation as a screen reader on Linux does, through AT-SPI inside a D-Bus
//! session of its own (`support/atspi.rs`):
//! `cargo run -p aspen_gpui --example read_aloud -- http://127.0.0.1:19620 <directory>`.
//! Every message the conversation holds is to be found, drawn or not, in order, each with who
//! wrote it, when, and what it says: as the channel opens, while a page is on its way and as it
//! lands, and at both ends of a window of [`WINDOW_MAX_MESSAGES`]. Moving to one, by focus or by
//! asking for it to be brought into view, is to show it, and it is to stay where it is as the
//! page it has read lands. Saves a picture of each end, and the tree a check failed on, in the
//! directory. The deployment must allow registration without an invite. Needs what the `a11y`
//! driver does; AT-SPI is Linux's, so elsewhere it only says so.
#![cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        unused_imports,
        reason = "what does not read AT-SPI serves the Linux build alone"
    )
)]

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(target_os = "linux")]
#[path = "support/atspi.rs"]
#[allow(
    dead_code,
    reason = "what the drivers that read AT-SPI share; this one's part of it is not all"
)]
mod atspi;

use aspen_client_core::i18n;
use aspen_client_core::store::WINDOW_MAX_MESSAGES;
use aspen_client_io::Io;
use aspen_wire::MessageId;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;
use support::drive::{click, in_view, linger, message_row, save, settle_on, wheel};
use support::{Posted, new_channel, posting};

/// More than the conversation holds at once, so that it lets go of one end as it reads the other.
const MESSAGES: usize = 420;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the read_aloud example reads the app's tree through AT-SPI, which is Linux's");
    std::process::exit(2);
}

fn said(n: usize) -> String {
    format!("Message {n} of the history.")
}

#[cfg(target_os = "linux")]
fn main() {
    atspi::own_session();
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let [name, other] = [(); 2].map(|()| support::register(&io, &origin));
    let owner = support::signed_in(&io, &origin, &name);
    let community = support::shared_community(&owner, &support::signed_in(&io, &origin, &other));
    let channel = new_channel(&owner, community.id, "history");
    let posted = posting(
        &origin,
        &other,
        channel,
        MESSAGES,
        |n, _, _| json!({ "content": said(n) }),
    )
    .join()
    .expect("the history was posted");
    // Read, so the channel opens at its newest message rather than at the first unread.
    let position = support::request(json!({ "lastRead": posted.newest() }));
    futures::executor::block_on(owner.call(aspen_client_api::operations::put_read_state(
        &channel, &position,
    )))
    .expect("reading the channel");

    let auditor = atspi::Auditor::start();
    let mut cx = support::drive::app();
    let window = support::drive::sign_in(&mut cx, &io, &origin, &name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    atspi::attach(&mut cx, window);
    let row = SharedString::from(format!("channel-{}", channel.0));
    settle_on(&mut cx, window, "the channel list", |window| {
        window.try_find(row.clone()).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let row = window.find(row);
        click(window, &row, cx);
    })
    .unwrap();
    settle_on(&mut cx, window, "the newest message", |window| {
        in_view(window, posted.newest())
    });

    let mut reader = Reader {
        cx,
        window,
        auditor,
        sent: posted
            .messages
            .iter()
            .map(|message| i18n::date_time(io.local_time(message.timestamp.timestamp_millis())))
            .collect(),
        posted,
        author: other,
        directory,
    };
    let opened = reader.hear("opening the channel");
    assert_eq!(opened.end, MESSAGES, "the newest message is read");
    assert!(
        !reader.sees(opened.start),
        "the oldest message held lies out of view, or the check shows nothing"
    );

    let oldest = reader.read_to(0);
    assert_eq!(
        oldest,
        0..WINDOW_MAX_MESSAGES,
        "the oldest messages are read"
    );
    reader.keeps_focus_out_of_view();
    save(&mut reader.cx, window, &reader.directory, "oldest");
    let newest = reader.read_to(MESSAGES - 1);
    assert_eq!(
        newest,
        MESSAGES - WINDOW_MAX_MESSAGES..MESSAGES,
        "the newest messages are read"
    );
    save(&mut reader.cx, window, &reader.directory, "newest");
    reader.auditor.finish();
    println!("every message held was read, in order, at every step");
}

#[cfg(target_os = "linux")]
struct Reader {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: atspi::Auditor,
    posted: Posted,
    /// When each message was sent, as a screen reader hears it.
    sent: Vec<String>,
    /// Who wrote them all.
    author: String,
    directory: PathBuf,
}

#[cfg(target_os = "linux")]
impl Reader {
    /// Checks the tree holds every message of one stretch of the history, in order, each once and
    /// with its author, its time, and its text, and answers the stretch.
    fn hear(&mut self, step: &str) -> Range<usize> {
        let tree = self.auditor.dump();
        let mut rows = Vec::new();
        articles(&tree, &mut rows);
        let heard: Vec<String> = rows
            .iter()
            .map(|row| {
                let mut words = Vec::new();
                text(row, &mut words);
                words.join("\n")
            })
            .collect();
        let start = heard
            .first()
            .and_then(|first| (0..MESSAGES).find(|n| first.contains(&said(*n))));
        let wrong = match start {
            None => Some("no message of the history comes first".to_owned()),
            Some(start) => heard.iter().enumerate().find_map(|(at, heard)| {
                let n = start + at;
                let wanted = [&self.author, self.sent.get(n)?, &said(n)];
                wanted
                    .iter()
                    .any(|wanted| !heard.contains(wanted.as_str()))
                    .then(|| format!("row {at} is heard as {heard:?}, not as {wanted:?}"))
            }),
        };
        if let Some(wrong) = wrong {
            let kept = self.directory.join("failed.json");
            std::fs::write(&kept, serde_json::to_string_pretty(&tree).unwrap()).unwrap();
            panic!("{step}: {wrong} (the tree is in {})", kept.display());
        }
        let start = start.expect("a first message");
        println!("{step}: {} messages from {start}", heard.len());
        start..start + heard.len()
    }

    fn sees(&mut self, n: usize) -> bool {
        let id = self.id(n);
        self.cx
            .update_window(self.window, |_, window, _| in_view(window, id))
            .unwrap()
    }

    fn id(&self, n: usize) -> MessageId {
        self.posted.messages[n].id
    }

    /// Where the row of message `n` is drawn.
    fn top(&mut self, n: usize) -> Pixels {
        let id = self.id(n);
        self.cx
            .update_window(self.window, |_, window, _| {
                message_row(window, id)
                    .unwrap_or_else(|| panic!("message {n} is drawn"))
                    .bounds()
                    .top()
            })
            .unwrap()
    }

    /// Moves to whichever end of what is held lies towards message `to`, by focus and by asking
    /// for it to be seen in turn, hearing the conversation as each page lands, until `to` is held
    /// and in view. Answers the stretch held then.
    fn read_to(&mut self, to: usize) -> Range<usize> {
        let mut focus = true;
        loop {
            let held = self.hear("before moving");
            let back = to < held.end - 1;
            let (end, at) = if back {
                (held.start, 0)
            } else {
                (held.end - 1, -1)
            };
            let how = if focus { "focus" } else { "scrolling" };
            self.auditor.reach("article", at, focus);
            let reached = self.id(end);
            settle_on(
                &mut self.cx,
                self.window,
                &format!("message {end}, reached by {how},"),
                |window| in_view(window, reached),
            );
            if end == to {
                linger(&mut self.cx, self.window, Duration::from_millis(500));
                return self.hear(&format!("at message {to}, by {how}"));
            }
            let place = self.top(end);
            let edge = SharedString::from(if back {
                "older-loading"
            } else {
                "newer-loading"
            });
            let on_its_way = |cx: &mut HeadlessAppContext, window: AnyWindowHandle| {
                cx.update_window(window, |_, window, _| {
                    window.try_find(edge.clone()).is_some()
                })
                .unwrap()
            };
            if on_its_way(&mut self.cx, self.window) {
                self.hear("with a page on its way");
            }
            // The page lands: the first frame that holds it, and then once it has settled.
            let next = self.id(if back { end - 1 } else { end + 1 });
            let window = self.window;
            settle_on(&mut self.cx, window, "the next page", |window| {
                message_row(window, next).is_some() || window.try_find(edge.clone()).is_none()
            });
            let landed = self.hear("as the page lands");
            assert!(landed.contains(&end), "the message reached is still held");
            linger(&mut self.cx, self.window, Duration::from_millis(300));
            let after = self.hear("once it has landed");
            assert!(
                if back {
                    after.start < end
                } else {
                    after.end - 1 > end
                },
                "moving to the end of what was held read on past it"
            );
            let moved = (self.top(end) - place).abs();
            assert!(
                moved <= px(1.),
                "message {end}, reached by {how}, moved {moved:?} as the page landed"
            );
            focus = !focus;
        }
    }

    /// Focus on a row scrolled far out of view, whose row stays laid out for the keyboard, leaves
    /// the order as it was.
    fn keeps_focus_out_of_view(&mut self) {
        self.auditor.reach("article", 2, true);
        linger(&mut self.cx, self.window, Duration::from_millis(300));
        for _ in 0..20 {
            self.cx
                .update_window(self.window, |_, window, cx| {
                    let wheel = wheel(window, -160.);
                    window.dispatch_event(wheel, cx);
                })
                .unwrap();
            linger(&mut self.cx, self.window, Duration::from_millis(40));
        }
        assert!(!self.sees(2), "the message with focus is scrolled away");
        self.hear("with focus out of view");
    }
}

/// The rows of messages in `tree`, in its order.
fn articles<'a>(tree: &'a Value, rows: &mut Vec<&'a Value>) {
    if tree["role"] == "article" {
        rows.push(tree);
        return;
    }
    for child in tree["children"].as_array().into_iter().flatten() {
        articles(child, rows);
    }
}

/// Everything `node` and what it holds are named and say.
fn text<'a>(node: &'a Value, words: &mut Vec<&'a str>) {
    words.extend(["name", "text"].iter().filter_map(|key| node[key].as_str()));
    for child in node["children"].as_array().into_iter().flatten() {
        text(child, words);
    }
}
