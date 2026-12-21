//! Drives what stands in while an answer is on its way, headlessly against a running deployment:
//! each read is held back as it is sent, and the place that waits for it must show a skeleton
//! that says what it waits for and is about the size of what arrives, gone once the answer is
//! let go. The screens: the community and its channel as the app opens, the
//! security panel, About, a community's bans, a report's
//! reasons, and a picture in the gallery, whose skeleton takes the very room the picture then
//! does. Saves a screen of each:
//! `cargo run -p aspen_gpui --example skeletons -- http://127.0.0.1:19500 <directory>`. The
//! deployment must allow registration without an invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Request;
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use futures::channel::oneshot;
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use support::drive::{
    click_community_tab, click_label, hover_newest, linger, press, reveal, save, settle_on,
    shows_box, sign_in,
};

/// The reads held back: those whose URL's path ends with what is held, or has it
/// as a segment, until let go.
#[derive(Clone, Default)]
struct Held(Arc<Mutex<Holding>>);

#[derive(Default)]
struct Holding {
    /// The end of the paths held back, or a segment of them.
    path: Option<String>,
    waiting: Vec<oneshot::Sender<()>>,
}

impl Held {
    /// Whether a read of `url` waits, and for what.
    fn gate(&self, url: &str) -> Option<oneshot::Receiver<()>> {
        let mut holding = self.0.lock().unwrap();
        let url = url::Url::parse(url).expect("a read of a whole URL");
        let path = holding.path.as_deref()?;
        if !url.path().ends_with(path) && !url.path_segments()?.any(|segment| segment == path) {
            return None;
        }
        let (let_go, wait) = oneshot::channel();
        holding.waiting.push(let_go);
        Some(wait)
    }

    fn hold(&self, path: impl Into<String>) {
        self.0.lock().unwrap().path = Some(path.into());
    }

    /// Lets every read held back go on, and holds back no more. There must be one: a screen that
    /// asked for nothing would show its skeleton for another reason.
    fn let_go(&self) {
        let mut holding = self.0.lock().unwrap();
        let path = holding.path.take().expect("something is held back");
        assert!(!holding.waiting.is_empty(), "nothing read {path}");
        for read in std::mem::take(&mut holding.waiting) {
            let _ = read.send(());
        }
    }
}

/// The region with id `id`, while something is on its way there.
fn region(window: &Window, id: &str) -> Option<ElementSnapshot> {
    window.elements().into_iter().find(|element| {
        matches!(element.path().last(), Some(ElementId::Name(name)) if name.as_ref() == id)
    })
}

/// Waits for the skeleton `id`, at least `least` in size, saves the screen, lets the read go, and
/// waits for the skeleton to be gone. Answers where it stood.
fn stands_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    held: &Held,
    directory: &Path,
    id: &str,
    least: Size<Pixels>,
) -> Bounds<Pixels> {
    settle_on(cx, window, id, |window| region(window, id).is_some());
    let shown = cx
        .update_window(window, |_, window, _| region(window, id).unwrap())
        .unwrap();
    assert_eq!(shown.role(), Some(Role::Status), "{id} is a region's role");
    assert!(
        shown.label().is_some_and(|label| !label.is_empty()),
        "{id} says what it waits for"
    );
    let bounds = shown.bounds();
    assert!(
        bounds.size.width >= least.width && bounds.size.height >= least.height,
        "{id} is {:?}, smaller than {least:?}",
        bounds.size
    );
    save(cx, window, directory, id);
    held.let_go();
    settle_on(cx, window, &format!("{id}'s answer"), |window| {
        region(window, id).is_none()
    });
    println!("{id}: {:?}", bounds.size);
    bounds
}

/// Closes the dialog on top.
fn close(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    press(cx, window, "escape");
    linger(cx, window, std::time::Duration::from_millis(400));
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let held = Held::default();
    let app_io = {
        let (requests, media) = (held.clone(), held.clone());
        io.clone()
            .holding_requests(move |request: &Request| requests.gate(&request.url))
            .holding_media(move |url| media.gate(url))
    };
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    let me = support::signed_in(&io, &origin, &name);
    let (width, height) = (640, 160);
    let pictures: Vec<_> = (0..5)
        .map(|at| {
            support::upload(
                &me,
                &io,
                support::picture(width, height, ImageFormat::Png, [40, 40 * at, 200]),
                &format!("wide-{at}.png"),
                "image/png",
                json!({ "width": width, "height": height }),
            )
        })
        .collect();
    block_on(me.call(operations::create_message(
        &seeded.channel,
        &support::request(json!({ "content": "Pictures", "attachments": pictures })),
    )))
    .expect("posting the pictures");

    let mut cx = support::drive::app();
    let cx = &mut cx;

    // As the app opens, its community's channels and the channel beside them.
    held.hold("/communities");
    let window = sign_in(cx, &app_io, &origin, &name);
    settle_on(cx, window, "the channel's skeleton", |window| {
        region(window, "history-loading").is_some()
    });
    let wide = |width: f32, height: f32| size(px(width), px(height));
    stands_in(
        cx,
        window,
        &held,
        &directory,
        "channels-loading",
        wide(150., 200.),
    );
    settle_on(cx, window, "the channel", |window| {
        shows_box(window, "general")
    });

    let said = support::post(&io, &origin, &other, &seeded.channel, "Something to report");
    settle_on(cx, window, "the newest message", |window| {
        support::drive::in_view(window, said)
    });

    // The settings dialog's panels.
    click_label(cx, window, &tr::settings::title());
    held.hold("/security");
    support::drive::show_section(cx, window, Section::Account);
    reveal(cx, window, &tr::security::open());
    click_label(cx, window, &tr::security::open());
    stands_in(
        cx,
        window,
        &held,
        &directory,
        "security-loading",
        wide(300., 280.),
    );
    close(cx, window);
    held.hold("/auth/methods");
    reveal(cx, window, &tr::about::heading());
    click_label(cx, window, &tr::about::heading());
    settle_on(cx, window, "the protocol's skeleton", |window| {
        region(window, "about-protocol-loading").is_some()
    });
    stands_in(
        cx,
        window,
        &held,
        &directory,
        "about-server-loading",
        wide(90., 14.),
    );
    close(cx, window);
    close(cx, window);

    // The community's settings.
    held.hold("/bans");
    click_label(cx, window, &tr::community_settings::open());
    click_community_tab(cx, window, &tr::community_settings::members_tab());
    stands_in(
        cx,
        window,
        &held,
        &directory,
        "banned-loading",
        wide(200., 70.),
    );
    close(cx, window);

    // The reasons a report gives.
    held.hold("/report-categories");
    hover_newest(cx, window, "general");
    click_label(cx, window, &tr::more_message_actions());
    settle_on(cx, window, "the message's menu", |window| {
        support::drive::menu_item(window, &tr::reports::report_message()).is_some()
    });
    support::drive::click_menu_item(cx, window, &tr::reports::report_message());
    stands_in(
        cx,
        window,
        &held,
        &directory,
        "report-categories-loading",
        wide(200., 36.),
    );
    close(cx, window);

    // The first picture past those shown inline, opened in the gallery, nothing of it read yet.
    held.hold(pictures[3].0.to_string());
    click_label(cx, window, &tr::view_all_images(pictures.len() as u64));
    let stood = stands_in(
        cx,
        window,
        &held,
        &directory,
        "gallery-loading",
        wide(width as f32, height as f32),
    );
    assert_eq!(
        stood.size,
        wide(width as f32, height as f32),
        "the skeleton takes the picture's own room"
    );
    println!("every place that waited showed what it waited for, at its size");
}
