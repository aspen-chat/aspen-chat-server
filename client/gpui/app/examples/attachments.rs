//! Drives what a message shows besides its text headlessly against a running deployment and saves
//! each state as a PNG: pictures with and without the server's smaller copies, more than fit
//! inline, the gallery (left by a click on nothing in particular, and drawing a picture no larger
//! than its file), a spoiler, text and code files, other files, an SVG, a video, custom emoji in
//! text and in reactions, link previews, and a video card played in the desktop's browser view,
//! full screen among it.
//! `cargo build -p aspen-browser && cargo run -p aspen_gpui --example attachments --
//! http://127.0.0.1:18820 <directory>`; the helper is `ASPEN_BROWSER`, or the one cargo built
//! beside this example's directory.
//! Registers an account to sign in with, so the deployment must allow registration without an
//! invite. The link previews are of public pages, which the deployment must be able to reach; the
//! video is made with `ffmpeg`, and left out where it is not on `PATH`. A development build only,
//! since the address is plain HTTP at this machine.

#[path = "support/pages.rs"]
#[allow(
    dead_code,
    reason = "this driver plays a provider's page, not one of its own"
)]
mod pages;
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations::{self, CreateMessageAnswer, GetMessageQuery};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::message_enum::Message;
use aspen_wire::{AttachmentId, ChannelId, CustomEmojiId};
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{
    click, click_box, click_label, find_with_role, linger, save, settle, shows_box, within,
};
use support::{picture, upload};

/// The page and the video whose previews the deployment fetches.
const PAGE: &str = "https://en.wikipedia.org/wiki/Aspen";
const VIDEO_PAGE: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
/// A link that is itself a picture.
const PICTURE_LINK: &str =
    "https://upload.wikimedia.org/wikipedia/commons/4/47/PNG_transparency_demonstration_1.png";
const SECRET_PAGE: &str = "https://example.com/";

fn main() {
    pages::use_built_helper();
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    // One session for every write and check, so the drive does not run into the sign-in limit.
    let me = support::signed_in(&io, &origin, &name);
    let (community, channel) = community(&me);

    let mut cx = support::drive::app();
    let window = support::drive::sign_in(&mut cx, &io, &origin, &name);
    until(&mut cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });

    // Two pictures, one described, each with the server's copy, which keeps its room as it loads.
    let landscape = upload(
        &me,
        &io,
        picture(1600, 900, ImageFormat::Png, [240, 120, 40]),
        "sunset.png",
        "image/png",
        json!({ "width": 1600, "height": 900, "description": "A gradient like a sunset" }),
    );
    let portrait = upload(
        &me,
        &io,
        picture(600, 900, ImageFormat::Jpeg, [40, 120, 200]),
        "tall.jpg",
        "image/jpeg",
        json!({ "width": 600, "height": 900 }),
    );
    wait_for_previews(&me, &[landscape, portrait]);
    let pair = post(
        &me,
        channel,
        "Two pictures from the trip",
        &[landscape, portrait],
    );
    // A described picture is named by its description.
    shows(&mut cx, window, "A gradient like a sunset");
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "pictures");

    // Five pictures: three inline, then a tile opening the gallery on the rest.
    let five: Vec<AttachmentId> = (0..5u8)
        .map(|n| {
            upload(
                &me,
                &io,
                picture(400, 300, ImageFormat::Png, [50 * n, 200 - 30 * n, 120]),
                &format!("photo-{n}.png"),
                "image/png",
                json!({ "width": 400, "height": 300 }),
            )
        })
        .collect();
    wait_for_previews(&me, &five);
    post(&me, channel, "Five at once", &five);
    shows(&mut cx, window, &tr::view_all_images(5));
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "more-pictures");
    // Focus is in the message box as the gallery opens, and goes back there as it closes.
    click_box(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::view_all_images(5));
    shows(&mut cx, window, &tr::gallery::label());
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "gallery");
    // The gallery opens at the first picture the tile stood for, its thumbnail the current one.
    current(&mut cx, window, "Image: photo-3.png");
    cx.update_window(window, |_, window, cx| window.press("right", cx))
        .unwrap();
    current(&mut cx, window, "Image: photo-4.png");
    save(&mut cx, window, &directory, "gallery-next");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    gone(&mut cx, window, &tr::gallery::label());
    let after_escape = focused(&mut cx, window);
    assert!(
        after_escape.iter().any(|path| path.contains("message-box")),
        "focus went to {after_escape:?}, not back to the message box, as the gallery closed"
    );
    // A click on nothing in particular leaves as Escape does, focus going back to the same place:
    // beside the picture, and in the row of thumbnails beside them. One on the picture, or on a
    // thumbnail, does not.
    let beside_picture: fn(&Window) -> Point<Pixels> = |window| {
        let picture = find_with_role(window, "Image: photo-4.png", Role::Image).bounds();
        point(picture.left() - px(24.), picture.center().y)
    };
    let beside_thumbnails: fn(&Window) -> Point<Pixels> = |window| {
        let first = window
            .find_all_by_label("Image: photo-0.png")
            .into_iter()
            .find(|element| within(element, "gallery-thumbnail"))
            .expect("the first thumbnail")
            .bounds();
        point(first.left() - px(24.), first.center().y)
    };
    for (beside, at) in [
        ("the picture", beside_picture),
        ("the thumbnails", beside_thumbnails),
    ] {
        click_box(&mut cx, window, "general");
        click_label(&mut cx, window, &tr::view_all_images(5));
        current(&mut cx, window, "Image: photo-3.png");
        linger(&mut cx, window, Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            let picture = find_with_role(window, "Image: photo-3.png", Role::Image);
            click(window, &picture, cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            let thumbnail = window
                .find_all_by_label("Image: photo-4.png")
                .into_iter()
                .find(|element| within(element, "gallery-thumbnail"))
                .expect("the last thumbnail");
            click(window, &thumbnail, cx);
        })
        .unwrap();
        current(&mut cx, window, "Image: photo-4.png");
        cx.update_window(window, |_, window, cx| {
            let place = at(window);
            click_at(window, place, cx);
        })
        .unwrap();
        gone(&mut cx, window, &tr::gallery::label());
        assert_eq!(
            focused(&mut cx, window),
            after_escape,
            "a click beside {beside} left focus elsewhere than Escape"
        );
    }

    // A picture whose message says it is larger than its file is drawn no larger than the
    // file, one of its pixels to a logical pixel, in the gallery.
    let overstated = upload(
        &me,
        &io,
        picture(320, 240, ImageFormat::Png, [90, 60, 200]),
        "overstated.png",
        "image/png",
        json!({ "width": 1280, "height": 960 }),
    );
    wait_for_previews(&me, &[overstated]);
    post(&me, channel, "Said to be larger", &[overstated]);
    shows(&mut cx, window, "Image: overstated.png");
    cx.update_window(window, |_, window, cx| {
        let inline = find_with_role(window, "Image: overstated.png", Role::Button);
        click(window, &inline, cx);
    })
    .unwrap();
    shows(&mut cx, window, &tr::gallery::label());
    until(
        &mut cx,
        window,
        "the overstated picture at its own size",
        |window| {
            window
                .find_all_by_label("Image: overstated.png")
                .iter()
                .filter(|element| element.role() == Some(Role::Image))
                .any(|element| element.bounds().size == size(px(320.), px(240.)))
        },
    );
    save(&mut cx, window, &directory, "gallery-own-size");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    gone(&mut cx, window, &tr::gallery::label());

    // A spoiler picture and a spoiler file, covered until revealed, and heard only as the
    // control that reveals them.
    let secret_picture = upload(
        &me,
        &io,
        picture(800, 500, ImageFormat::Png, [20, 160, 90]),
        "secret.png",
        "image/png",
        json!({ "width": 800, "height": 500, "spoiler": true }),
    );
    let secret_file = upload(
        &me,
        &io,
        b"the ending".to_vec(),
        "ending.txt",
        "text/plain",
        json!({ "spoiler": true }),
    );
    wait_for_previews(&me, &[secret_picture]);
    post(
        &me,
        channel,
        "Careful, spoilers",
        &[secret_picture, secret_file],
    );
    until(&mut cx, window, "two covers", |window| {
        window.find_all_by_label(&tr::reveal_spoiler_card()).len() == 2
    });
    linger(&mut cx, window, Duration::from_secs(2));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find_by_label("ending.txt").is_none(),
            "a covered file is not heard"
        );
    })
    .unwrap();
    save(&mut cx, window, &directory, "spoilers");
    for _ in 0..2 {
        cx.update_window(window, |_, window, cx| {
            let reveal = window.find_all_by_label(&tr::reveal_spoiler_card());
            click(window, &reveal[0], cx);
        })
        .unwrap();
        linger(&mut cx, window, Duration::from_millis(500));
    }
    gone(&mut cx, window, &tr::reveal_spoiler_card());
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "spoilers-revealed");

    // Text and code by their first lines, a longer file offering the rest, and files to save.
    let code = upload(
        &me,
        &io,
        b"fn main() {\n    let greeting = \"hello\";\n    println!(\"{greeting}, world\");\n}\n"
            .to_vec(),
        "main.rs",
        "text/x-rust",
        json!({}),
    );
    let log: String = (1..=80)
        .map(|n| format!("line {n}: all is well\n"))
        .collect();
    let long = upload(
        &me,
        &io,
        log.into_bytes(),
        "build.log",
        "text/plain",
        json!({}),
    );
    let archive = upload(
        &me,
        &io,
        vec![
            0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        "release.zip",
        "application/zip",
        json!({}),
    );
    let sound = upload(&me, &io, silence(), "chime.wav", "audio/wav", json!({}));
    post(
        &me,
        channel,
        "The code, the log, and the rest",
        &[code, long, archive, sound],
    );
    shows(&mut cx, window, &tr::text_attachment_label("main.rs"));
    shows(&mut cx, window, &tr::download_to_see_more());
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "files");

    // An SVG by the picture the server drew of it, and a video by its poster.
    // A deployment without the SVG renderer makes no picture of it, and the SVG is a file to save.
    let drawing = upload(&me, &io, svg(), "logo.svg", "image/svg+xml", json!({}));
    let drawn_svg = has_preview_within(&me, drawing, Duration::from_secs(15));
    if !drawn_svg {
        println!("the deployment drew no picture of the SVG; is its SVG renderer installed?");
    }
    let mut drawn = vec![drawing];
    let video = video();
    if let Some(video) = &video {
        let clip = upload(&me, &io, video.clone(), "clip.mp4", "video/mp4", json!({}));
        wait_for_previews(&me, &[clip]);
        drawn.push(clip);
    }
    post(&me, channel, "A drawing and a clip", &drawn);
    if drawn_svg {
        shows(&mut cx, window, &tr::image_alt("logo.svg"));
    } else {
        shows(&mut cx, window, "logo.svg");
    }
    if video.is_some() {
        shows(&mut cx, window, &tr::play_video("clip.mp4"));
    }
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "svg-and-video");

    // A community's own emoji among words and as a reaction; one it does not hold is a dashed
    // placeholder.
    let emoji = support::custom_emoji(
        &me,
        &io,
        community,
        "aspen",
        picture(64, 64, ImageFormat::Png, [30, 160, 60]),
    );
    let gone_emoji = CustomEmojiId::from(uuid::Uuid::now_v7());
    let with_emoji = post(
        &me,
        channel,
        &format!(
            "Custom emoji <:{}> among words, and one that is gone: <:{}>",
            emoji.0, gone_emoji.0
        ),
        &[],
    );
    block_on(me.call(operations::add_reaction(
        &with_emoji.id,
        &format!("<:{}>", emoji.0),
    )))
    .expect("reacting with the emoji");
    shows(&mut cx, window, &tr::you_reacted_with(":aspen:"));
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "custom-emoji");

    // Link previews: a picture, cards of a page and of a video, and a covered card. Each waits
    // for the one before, since the deployment previews one of an author's messages at a time.
    let picture_only = post(&me, channel, PICTURE_LINK, &[]);
    let mut previewed = wait_for_link_previews(&me, &[picture_only.id]);
    let links = post(
        &me,
        channel,
        &format!("A page {PAGE} and a video {VIDEO_PAGE}"),
        &[],
    );
    previewed &= wait_for_link_previews(&me, &[links.id]);
    linger(&mut cx, window, Duration::from_secs(3));
    save(&mut cx, window, &directory, "link-cards");
    // Playing a video card swaps the provider's player in for its poster, named for the video.
    let video_title = message(&me, links.id)
        .link_previews
        .into_iter()
        .find(|preview| preview.video.is_some())
        .map(|preview| preview.title.unwrap_or(preview.url));
    if let Some(title) = video_title {
        click_label(&mut cx, window, &tr::play_video(&title));
        gone(&mut cx, window, &tr::play_video(&title));
        until(&mut cx, window, "the video's player drawn", |window| {
            window
                .find_all_by_label(&title)
                .iter()
                .any(|frame| frame.role() == Some(Role::Iframe))
        });
        // The provider's page comes from the internet in its own time.
        until_drawn(&mut cx, window, &title);
        linger(&mut cx, window, Duration::from_secs(5));
        save(&mut cx, window, &directory, "video-playing");
        // The player's own key takes it full screen over the whole app, and Escape gives its place
        // in the message back. The page hears the key only once its script runs, which nothing
        // here can see, so the key is pressed again while nothing has come of it.
        cx.update_window(window, |_, window, cx| {
            let frame = find_with_role(window, &title, Role::Iframe);
            click(window, &frame, cx);
        })
        .unwrap();
        linger(&mut cx, window, Duration::from_millis(200));
        let place = cx
            .update_window(window, |_, window, _| {
                find_with_role(window, &title, Role::Iframe).bounds()
            })
            .unwrap();
        for _ in 0..5 {
            let full = cx
                .update_window(window, |_, window, cx| {
                    let full = window.is_fullscreen();
                    if !full {
                        window.dispatch_keystroke(Keystroke::parse("f").unwrap(), cx);
                    }
                    full
                })
                .unwrap();
            if full {
                break;
            }
            linger(&mut cx, window, Duration::from_secs(3));
        }
        until(&mut cx, window, "the player over the whole app", |window| {
            let whole = Bounds::new(Point::default(), window.viewport_size());
            window.is_fullscreen() && find_with_role(window, &title, Role::Iframe).bounds() == whole
        });
        linger(&mut cx, window, Duration::from_secs(2));
        save(&mut cx, window, &directory, "video-full-screen");
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx)
        })
        .unwrap();
        until(&mut cx, window, "the player back in its card", |window| {
            !window.is_fullscreen()
                && find_with_role(window, &title, Role::Iframe).bounds() == place
        });
    } else {
        println!("the deployment made no video card in time; is the internet reachable?");
    }
    let secret = post(&me, channel, &format!("A secret: ||{SECRET_PAGE}||"), &[]);
    previewed &= wait_for_link_previews(&me, &[secret.id]);
    if previewed {
        shows(&mut cx, window, &tr::reveal_spoiler_card());
        linger(&mut cx, window, Duration::from_secs(1));
        save(&mut cx, window, &directory, "link-covered");
        click_label(&mut cx, window, &tr::reveal_spoiler_card());
        gone(&mut cx, window, &tr::reveal_spoiler_card());
        linger(&mut cx, window, Duration::from_secs(1));
        save(&mut cx, window, &directory, "link-revealed");
    } else {
        println!("the deployment made no link previews in time; is the internet reachable?");
    }

    // Taking a file off a message, from its menu, after asking.
    post(
        &me,
        channel,
        "One file too many",
        &[upload(
            &me,
            &io,
            b"oops".to_vec(),
            "oops.bin",
            "application/octet-stream",
            json!({}),
        )],
    );
    shows(&mut cx, window, "oops.bin");
    cx.update_window(window, |_, window, cx| {
        let chip = window.find_by_label("oops.bin");
        let at = chip.bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    shows(&mut cx, window, &tr::context_menu::remove_attachment());
    save(&mut cx, window, &directory, "file-menu");
    click_label(&mut cx, window, &tr::context_menu::remove_attachment());
    shows(&mut cx, window, &tr::remove_sent_attachment_action());
    save(&mut cx, window, &directory, "removing");
    click_label(&mut cx, window, &tr::remove_sent_attachment_action());
    gone(&mut cx, window, "oops.bin");
    linger(&mut cx, window, Duration::from_secs(1));
    let newest = &support::newest_messages(&me, channel, 1)[0];
    assert_eq!(newest.content, "One file too many");
    assert!(newest.attachments.is_empty(), "the file was taken off");
    save(&mut cx, window, &directory, "removed");

    // What the deployment holds is what was drawn: the first message's two pictures.
    let held = message(&me, pair.id);
    assert_eq!(held.attachments, vec![landscape, portrait]);
}

/// A request as JSON names its fields, so the drive lists only those it sets.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Makes a community of the reader's own, returning it and the text channel it starts with.
fn community(me: &Client) -> (aspen_wire::CommunityId, ChannelId) {
    let name = format!("Attachments {}", fastrand::u16(..));
    let community = block_on(me.call(operations::create_community(&request(
        json!({ "name": name }),
    ))))
    .expect("making the community");
    (community.id, support::default_channel(&community))
}

/// Waits until the server has made the previews of `attachments`.
fn wait_for_previews(me: &Client, attachments: &[AttachmentId]) {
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

/// Whether the server makes `attachment`'s preview within `limit`.
fn has_preview_within(me: &Client, attachment: AttachmentId, limit: Duration) -> bool {
    let started = Instant::now();
    loop {
        let record =
            block_on(me.call(operations::get_attachment(&attachment))).expect("reading it");
        if record.preview.is_some() {
            return true;
        }
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Waits until each of `messages` has its link previews; whether they all came.
fn wait_for_link_previews(me: &Client, messages: &[aspen_wire::MessageId]) -> bool {
    let started = Instant::now();
    messages.iter().all(|id| {
        loop {
            if !message(me, *id).link_previews.is_empty() {
                break true;
            }
            if started.elapsed() > Duration::from_secs(45) {
                break false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    })
}

fn message(me: &Client, id: aspen_wire::MessageId) -> Message {
    block_on(me.call(operations::get_message(&id, &GetMessageQuery::default())))
        .expect("reading the message")
        .data
}

/// Sends `content` with `attachments`, waiting out a message held for its previews.
fn post(me: &Client, channel: ChannelId, content: &str, attachments: &[AttachmentId]) -> Message {
    let posted = block_on(me.call(operations::create_message(
        &channel,
        &request(json!({ "content": content, "attachments": attachments })),
    )))
    .expect("posting");
    match posted {
        CreateMessageAnswer::Status201(message) => message,
        CreateMessageAnswer::Status202(held) => panic!("{content:?} was held: {held:?}"),
    }
}

/// Where the screens go, and the screen of a drive that is stuck.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// The paths of what has focus.
fn focused(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .elements()
            .into_iter()
            .filter(|element| element.try_focused().ok().flatten() == Some(true))
            .map(|element| format!("{:?}", element.path()))
            .collect()
    })
    .unwrap()
}

/// Clicks at `position`.
fn click_at(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.pointer_move(position, None, cx);
    window.pointer_down(position, MouseButton::Left, cx);
    window.pointer_up(position, MouseButton::Left, cx);
}

/// Runs the app until something labelled `label` is drawn.
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    until(cx, window, &format!("{label:?} drawn"), |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

/// Runs the app until the gallery's thumbnail labelled `label` is the current one.
fn current(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    until(cx, window, &format!("{label:?} current"), |window| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|element| element.selected() == Some(true))
    });
}

/// Runs the app until nothing labelled `label` is drawn.
fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    until(cx, window, &format!("{label:?} gone"), |window| {
        window.find_all_by_label(label).is_empty()
    });
}

/// Runs the app until the frame labelled `label` holds a picture: more than one colour across its
/// middle.
fn until_drawn(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(500));
        let (frame, scale) = cx
            .update_window(window, |_, window, _| {
                let frame = find_with_role(window, label, Role::Iframe).bounds();
                (frame, window.scale_factor())
            })
            .unwrap();
        let image = cx.capture_screenshot(window).unwrap();
        let pixel = |at: Pixels| (f32::from(at) * scale) as u32;
        let middle = pixel(frame.center().y);
        // Inside the card's border on either side.
        let across = pixel(frame.left() + px(4.))..pixel(frame.right() - px(4.));
        let first = image.get_pixel(across.start, middle);
        if across.clone().any(|x| image.get_pixel(x, middle) != first) {
            return;
        }
        if started.elapsed() > Duration::from_secs(60) {
            save(cx, window, SCREENS.get().unwrap(), "stuck");
            panic!("nothing was ever drawn in {label:?}");
        }
    }
}

/// Runs the app until `done` holds, saving the screen and naming what it holds when it does not
/// within half a minute.
fn until(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    let mut held = false;
    settle(cx, window, |window| {
        held = done(window);
        held || started.elapsed() > Duration::from_secs(30)
    });
    if !held {
        save(cx, window, SCREENS.get().unwrap(), "stuck");
        cx.update_window(window, |_, window, _| {
            for element in window.elements() {
                if let Some(label) = element.label() {
                    println!("{:?} {label:?}", element.role());
                }
            }
        })
        .unwrap();
        panic!("waited in vain for {what}");
    }
}

/// A second of silence as a WAV file.
fn silence() -> Vec<u8> {
    let rate: u32 = 8000;
    let data = vec![0u8; rate as usize * 2];
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

fn svg() -> Vec<u8> {
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200" viewBox="0 0 320 200">
<rect width="320" height="200" rx="24" fill="#1d4ed8"/>
<circle cx="100" cy="100" r="60" fill="#fbbf24"/>
<path d="M190 150 L240 50 L290 150 Z" fill="#f8fafc"/>
</svg>"##
        .to_vec()
}

/// Two seconds of a test pattern as an MP4, where `ffmpeg` is on `PATH`.
fn video() -> Option<Vec<u8>> {
    let path = std::env::temp_dir().join(format!("aspen-clip-{}.mp4", fastrand::u32(..)));
    let made = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("testsrc=duration=2:size=640x360:rate=10")
        .args(["-pix_fmt", "yuv420p", "-y"])
        .arg(&path)
        .status()
        .is_ok_and(|status| status.success());
    let video = made.then(|| std::fs::read(&path).ok()).flatten();
    let _ = std::fs::remove_file(&path);
    if video.is_none() {
        println!("no video: ffmpeg made none");
    }
    video
}
