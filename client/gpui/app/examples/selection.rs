//! Drives selected text headlessly against a running deployment, saving each state as a PNG:
//! `cargo run -p aspen_gpui --example selection -- http://127.0.0.1:21300 <directory>`.
//! A message holding a link, a tag, and inline code is selected whole, and a draft in the message
//! box is selected too, in every palette's light and dark scheme at standard contrast. In each,
//! the selection's ground is the theme's accent and the text on it is drawn in the ink accent
//! buttons use (`theme::selection`), counted in the screenshot's pixels: the ground covers most of
//! the selected text's box, and the ink is drawn on it. Before any of it is selected, a link and a
//! tag amid Arabic are drawn in their colours, and nothing else is, their elements lie where they
//! do, and the custom emoji between them is drawn there: a line's glyphs lie in the order they are
//! seen, not in the order of its text. Inline code takes room for its box at each end, which a drag
//! over it counts ([`code_room`]). Last, what a hidden spoiler hides ([`concealed`]) is not
//! seen, however much around it is selected, nor copied, nor named by a tooltip, and a custom emoji
//! shown again is copied as its name. The deployment must allow registration without an invite. A
//! development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_gpui::forced_colors::{self, SystemColors};
use aspen_gpui::message_text::{self, MessageText};
use aspen_gpui::text_boxes;
use aspen_gpui::theme::{self, Choices, ContrastChoice, Look, Palette, SchemeChoice, selection};
use aspen_wire::MessageId;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::*;
use image::RgbaImage;
use std::path::PathBuf;
use support::drive::{
    click_at, click_box, find_with_role, input, message_box, message_row, newest_text, press, save,
    settle, shows_box, sign_in,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let member_id = member.session().expect("signed in").user_id;
    let owner = support::signed_in(&io, &origin, &owner_name);
    let owner_id = owner.session().expect("signed in").user_id;
    let emoji = support::custom_emoji(&owner, &io, seeded.community, "magenta", magenta());
    let right_to_left = support::post(
        &io,
        &origin,
        &member_name,
        &seeded.channel,
        &format!(
            "مرحبا <{RIGHT_TO_LEFT_LINK}> <:{}> <@{}>",
            emoji.0, owner_id.0
        ),
    );
    let message = support::post(
        &io,
        &origin,
        &owner_name,
        &seeded.channel,
        &format!(
            "Selected: a link to <https://example.com/release>, `inline code`, and <@{}>.",
            member_id.0
        ),
    );

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    settle(&mut cx, window, |window| {
        shows_box(window, "general") && message_row(window, message).is_some()
    });

    colored(&mut cx, window, &directory, right_to_left, &owner_name);
    code_room(&mut cx, window, &directory, message);

    // The message box draws a selection only while its window is the system's active one.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(&mut cx, window, |window| window.is_window_active());

    // The whole paragraph, by a triple click on its text.
    cx.update_window(window, |_, window, cx| {
        let at = newest_text(window, "general", px(40.));
        triple_click_at(window, at, cx);
    })
    .unwrap();
    let message_bounds = cx
        .update_window(window, |_, window, _| {
            message_row(window, message)
                .expect("the message's row")
                .bounds()
        })
        .unwrap();
    settle(&mut cx, window, |_| true);
    check(&mut cx, window, &directory, "message", message_bounds);

    // A draft, selected whole in the message box.
    click_box(&mut cx, window, "general");
    input(&mut cx, window, "A drafted reply, selected whole");
    press(&mut cx, window, "ctrl-a");
    let box_bounds = cx
        .update_window(window, |_, window, _| {
            message_box(window, "general")
                .expect("the message box")
                .bounds()
        })
        .unwrap();
    check(&mut cx, window, &directory, "box", box_bounds);

    // The first short enough to lie clear of the message's actions, shown over that line.
    let hidden = [
        "how it ends".to_owned(),
        "\u{1f98a}\u{1f98a}".to_owned(),
        format!("<:{}>", emoji.0),
        "<https://a.example/ending>".to_owned(),
        format!("<@{}>", member_id.0),
        format!("<{origin}/communities/{}>", seeded.community.0),
        "~~struck~~ and `code`".to_owned(),
    ];
    let spoilers = support::post(
        &io,
        &origin,
        &owner_name,
        &seeded.channel,
        &hidden
            .iter()
            .enumerate()
            .map(|(line, hidden)| format!("Line {line} ||{hidden}|| ends."))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    settle(&mut cx, window, |window| {
        message_row(window, spoilers).is_some()
    });
    concealed(&mut cx, window, &directory, spoilers, hidden.len());
}

/// Fails unless each of the `count` spoilers of `message`, one to a line saying `Line <n> … ends.`,
/// is a block of one colour, whatever it hides, while nothing is selected and while a drag
/// selects the text around and within it, in both schemes and in the system's own colours; unless
/// a copy of such a selection holds what is around them and nothing of what they hide; and unless
/// a pointer resting on one is told nothing of it.
fn concealed(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    message: MessageId,
    count: usize,
) {
    cx.update(|cx| theme::apply(Choices::default(), WindowAppearance::Light, cx));
    settle(cx, window, |_| true);
    save(cx, window, directory, "spoilers");
    let (row, blocks) = cx
        .update_window(window, |_, window, _| {
            let row = message_row(window, message).expect("the message").bounds();
            let mut blocks: Vec<_> = window
                .find_all_by_label(&tr::reveal_spoiler())
                .iter()
                .map(|spoiler| spoiler.bounds())
                .filter(|block| row.contains(&block.center()))
                .collect();
            blocks.sort_by_key(|block| block.top());
            (row, blocks)
        })
        .unwrap();
    assert_eq!(blocks.len(), count, "a spoiler for each thing hidden");
    let (first, last) = (blocks[0], blocks[count - 1]);
    let line = |index: usize| format!("Line {index}  ends.");
    // From the start of the text to its end, and from within the first block to within the last.
    let whole = (
        point(first.left() - px(49.), first.center().y),
        point(last.right() + px(44.), last.center().y),
    );
    // The lines, without the bar a message that tags the reader has beside it.
    let text = Bounds::from_corners(
        point(whole.0.x, first.top()),
        point(row.right(), last.bottom()),
    );
    let within = (first.center(), last.center());
    let night_sky = SystemColors {
        canvas: gpui_kit::rgb(0x000000),
        canvas_text: gpui_kit::rgb(0xffffff),
        highlight: gpui_kit::rgb(0xd6b4fd),
        highlight_text: gpui_kit::rgb(0x2b2b2b),
    };
    let mut told = Vec::new();
    for (look, scheme, forced) in [
        ("light", SchemeChoice::Light, None),
        ("dark", SchemeChoice::Dark, None),
        ("forced", SchemeChoice::Dark, Some(night_sky)),
    ] {
        cx.update_window(window, |_, window, cx| {
            let choices = Choices {
                scheme,
                ..Choices::default()
            };
            theme::apply(choices, WindowAppearance::Light, cx);
            forced_colors::set(forced, window, cx);
            cx.refresh_windows();
        })
        .unwrap();
        for (selected, ends) in [
            ("none", None),
            ("whole", Some(whole)),
            ("within", Some(within)),
        ] {
            // A press beside the text selects nothing, and ends what was selected.
            let beside = point(row.right() - px(8.), last.center().y);
            let (from, to) = ends.unwrap_or((beside, beside));
            drag(cx, window, from, to);
            settle(cx, window, |_| true);
            save(
                cx,
                window,
                directory,
                &format!("spoilers-{look}-{selected}"),
            );
            let image = cx.capture_screenshot(window).unwrap();
            let picked = selection(cx.update(|cx| cx.global::<Look>().tokens()));
            let scale = image.width() as f32 / f32::from(window_width(cx, window));
            let ground = counted(&image, window_width(cx, window), text, picked).0;
            assert_eq!(
                ground > 500,
                ends.is_some(),
                "the text around the spoilers in {look}, {selected} selected"
            );
            for (index, block) in blocks.iter().enumerate() {
                // Its corners are rounded, and its edges may fall within a pixel.
                let inner = block.inset(px(3.));
                let mut colors: Vec<_> = image
                    .enumerate_pixels()
                    .filter(|(x, y, _)| {
                        inner.contains(&point(px(*x as f32 / scale), px(*y as f32 / scale)))
                    })
                    .map(|(_, _, pixel)| pixel.0)
                    .collect();
                assert!(colors.len() > 100, "the block of line {index}: {block:?}");
                colors.sort_unstable();
                colors.dedup();
                if colors.len() > 1 {
                    told.push(format!(
                        "{look}, {selected} selected: line {index} shows it"
                    ));
                }
            }
            if ends.is_none() {
                continue;
            }
            let copied = copy(cx, window);
            let mut lines: Vec<_> = (0..count).map(line).collect();
            if selected == "within" {
                lines[0] = "ends.".to_owned();
                lines[count - 1] = format!("Line {}", count - 1);
            }
            if copied != lines.join("\n") {
                told.push(format!("{look}, {selected} selected: copies {copied:?}"));
            }
        }
    }
    cx.update_window(window, |_, window, cx| forced_colors::set(None, window, cx))
        .unwrap();

    // The row looks alike wherever the pointer is over it, so all that resting there changes is a
    // tooltip.
    let told_there = |block: &Bounds<Pixels>, cx: &mut HeadlessAppContext| {
        for at in [point(px(4.), px(4.)), block.center()] {
            cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
                .unwrap();
            settle(cx, window, |_| true);
        }
        let arrived = cx.capture_screenshot(window).unwrap();
        // Longer than a tooltip waits, on the clock it waits on.
        cx.advance_clock(std::time::Duration::from_secs(2));
        settle(cx, window, |_| true);
        cx.capture_screenshot(window).unwrap() != arrived
    };
    for (index, block) in blocks.iter().enumerate() {
        if told_there(block, cx) {
            told.push(format!("a pointer resting on line {index} is told it"));
        }
    }
    assert!(told.is_empty(), "what a hidden spoiler hides: {told:#?}");
    // Revealed, the custom emoji is named to the pointer, and copied as its name, as any is.
    let emoji = &blocks[2];
    cx.update_window(window, |_, window, cx| {
        click_at(window, emoji.center(), cx);
    })
    .unwrap();
    assert!(told_there(emoji, cx), "no tooltip names a revealed emoji");
    save(cx, window, directory, "spoilers-revealed");
    let (from, to) = (
        point(whole.0.x, emoji.center().y),
        point(emoji.right() + px(44.), emoji.center().y),
    );
    drag(cx, window, from, to);
    assert_eq!(copy(cx, window), "Line 2 :magenta: ends.");
    println!("{count} spoilers show, copy, and tell nothing of what they hide");
}

/// Fails unless the inline code of `message`, `inline code` followed by a comma, takes room at
/// each end for its box, as the TypeScript client's padding and border take it
/// ([`text_boxes::CODE_EDGES`]): its text stands that far within the box's edges and the comma
/// after it outside them; and unless a drag from within the room at its start to within the room
/// at its end selects the code whole, its selection drawn over that room, so carets and selections
/// count the room with the code.
fn code_room(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    message: MessageId,
) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(point(px(4.), px(4.)), None, cx)
    })
    .unwrap();
    settle(cx, window, |_| true);
    let tokens = cx.update(|cx| cx.global::<Look>().tokens());
    let (row, scale, room) = cx
        .update_window(window, |_, window, cx| {
            let em = MessageText::current(cx)
                .sized(message_text::BODY)
                .to_pixels(window.rem_size());
            let edges = text_boxes::CODE_EDGES;
            (
                message_row(window, message).expect("the message").bounds(),
                window.scale_factor(),
                em * edges.edge + edges.edge_px,
            )
        })
        .unwrap();
    let image = cx.capture_screenshot(window).unwrap();
    let path = directory.join("inline-code.png");
    image.save(&path).unwrap();
    println!("saved {}", path.display());
    let at = |x: u32, y: u32| point(px(x as f32 / scale), px(y as f32 / scale));
    // The box's ground, within its border.
    let ground = rgb(tokens.surface_sunken);
    let (mut left, mut right, mut top, mut bottom) = (u32::MAX, 0, u32::MAX, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if row.contains(&at(x, y)) && near(pixel, ground) {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
    }
    assert!(left < right, "the inline code's box is not drawn");
    // The ink of the text across the box's height, glyph by glyph: far darker than the box's
    // ground and border.
    let ink = |x: u32| {
        (top..=bottom).any(|y| {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            u32::from(r) + u32::from(g) + u32::from(b) < 3 * 110
        })
    };
    let first = (left..=right).find(|&x| ink(x)).expect("the code's text");
    let last = (left..=right)
        .rev()
        .find(|&x| ink(x))
        .expect("the code's text");
    let comma = (right + 1..image.width())
        .find(|&x| ink(x))
        .expect("the comma after the code");
    let to_px = |device: u32| px(device as f32 / scale);
    let (before, after) = (to_px(first - left), to_px(right - last));
    println!("inline code: {before:?} and {after:?} of room within its box, {room:?} wanted");
    // The box's ground starts within the border, and a glyph's ink within its advance.
    let border = px(1.);
    for (side, measured) in [("start", before), ("end", after)] {
        assert!(
            measured >= (room - border) * 0.9,
            "the code's text stands {measured:?} within its box at its {side}, not {room:?}"
        );
    }
    assert!(
        to_px(comma) > to_px(right) + border,
        "the comma after the code touches its box"
    );

    // From within the room at the code's start to within the room at its end.
    let middle = to_px((top + bottom) / 2);
    let (from, to) = (
        point(to_px(left) + px(1.), middle),
        point(to_px(right) - px(1.), middle),
    );
    drag(cx, window, from, to);
    settle(cx, window, |_| true);
    let image = cx.capture_screenshot(window).unwrap();
    let path = directory.join("inline-code-selected.png");
    image.save(&path).unwrap();
    println!("saved {}", path.display());
    assert_eq!(copy(cx, window), "inline code", "what the drag selects");
    let picked = selection(tokens);
    for (side, x) in [("start", left + 1), ("end", right - 1)] {
        let y = (top + bottom) / 2;
        assert!(
            near(image.get_pixel(x, y), rgb(picked.ground)),
            "the selection is not drawn over the room at the code's {side}"
        );
    }
}

/// Selects from `from` to `to`, leaving the pointer off the message, whose look changes under it.
fn drag(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    from: Point<Pixels>,
    to: Point<Pixels>,
) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        window.render_frame(cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        window.pointer_up(to, MouseButton::Left, cx);
        window.pointer_move(point(px(4.), px(4.)), None, cx);
    })
    .unwrap();
}

/// What Ctrl+C copies of the selection.
fn copy(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("nothing".into())));
    press(cx, window, "ctrl-c");
    cx.update(|cx| cx.read_from_clipboard())
        .and_then(|copied| copied.text())
        .expect("the text copied")
}

/// Short enough that its line does not wrap.
const RIGHT_TO_LEFT_LINK: &str = "https://a.example/b";

fn magenta() -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(64, 64, image::Rgb([255, 0, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

/// Fails unless the link and the tag of `person` in `message`, a line that reads right to left with
/// no Arabic between them, stand in the order they were written, each in its own colours where it
/// lies, and the text around them in neither, with the custom emoji between them drawn there.
fn colored(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    message: MessageId,
    person: &str,
) {
    settle(cx, window, |window| {
        window
            .find_all_by_label(&tr::profile::show(person))
            .iter()
            .any(|element| element.role() == Some(Role::Button))
            && !window.find_all_by_label(RIGHT_TO_LEFT_LINK).is_empty()
    });
    let (row, link, tag) = cx
        .update_window(window, |_, window, _| {
            let row = message_row(window, message).expect("the message's row");
            // The line alone: the row holds its author's name and picture too.
            let link = find_with_role(window, RIGHT_TO_LEFT_LINK, Role::Link).bounds();
            let tag = window
                .find_all_by_label(&tr::profile::show(person))
                .into_iter()
                .map(|element| element.bounds())
                .find(|tag| tag.top() < link.bottom() && tag.bottom() > link.top())
                .expect("the tag on the link's line");
            (row.bounds(), link, tag)
        })
        .unwrap();
    assert!(
        row.contains(&link.center()),
        "the link found is not the message's"
    );
    let line = Bounds::from_corners(
        point(row.left(), link.top().min(tag.top())),
        point(row.right(), link.bottom().max(tag.bottom())),
    );
    let tokens = cx.update(|cx| cx.global::<Look>().tokens());
    // The tag's ground reaches past its text by the chip's reach, at the message text's size.
    let chip_reach = cx
        .update_window(window, |_, window, cx| {
            MessageText::current(cx)
                .sized(message_text::BODY)
                .to_pixels(window.rem_size())
                * text_boxes::CHIP_REACH
        })
        .unwrap();
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();
    // The emoji's picture comes once it is read; the server keeps it as WebP, near its colour.
    let started = std::time::Instant::now();
    let (image, emoji) = loop {
        settle(cx, window, |_| true);
        let image = cx.capture_screenshot(window).unwrap();
        let emoji: Vec<f32> = image
            .enumerate_pixels()
            .filter(|(_, y, pixel)| {
                let y = px(*y as f32 / scale);
                let [r, g, b, _] = pixel.0;
                line.top() <= y && y < line.bottom() && r > 200 && g < 60 && b > 200
            })
            .map(|(x, ..)| x as f32 / scale)
            .collect();
        if emoji.len() > 200 {
            break (image, emoji);
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "the custom emoji in right-to-left text is not drawn"
        );
    };
    let path = directory.join("right-to-left.png");
    image.save(&path).unwrap();
    println!("saved {}", path.display());
    let (tag_side, link_side) = (f32::from(tag.right()), f32::from(link.left()));
    assert!(
        emoji.iter().all(|x| (tag_side..link_side).contains(x)),
        "the custom emoji is not drawn between the tag and the link"
    );
    println!("the emoji: {} pixels between the two", emoji.len());
    // How many of the line's pixels are `color` within `of` and `reach` past it, and how many
    // outside both parts.
    let split = |color: Rgba, of: Bounds<Pixels>, reach: Pixels| {
        let (mut within, mut astray) = (0, 0);
        for (x, y, pixel) in image.enumerate_pixels() {
            let at = point(px(x as f32 / scale), px(y as f32 / scale));
            if !line.contains(&at) || !near(pixel, rgb(color)) {
                continue;
            }
            // Glyphs may reach a pixel past the box their advances make.
            if of.dilate(px(1.) + reach).contains(&at) {
                within += 1;
            } else if !link.dilate(px(1.)).contains(&at) && !tag.dilate(px(1.)).contains(&at) {
                astray += 1;
            }
        }
        (within, astray)
    };
    for (part, color, of, reach) in [
        ("the link", tokens.accent, link, px(0.)),
        ("the tag", tokens.accent_strong, tag, px(0.)),
        ("the tag's ground", tokens.accent_soft, tag, chip_reach),
    ] {
        let (within, astray) = split(color, of, reach);
        println!("{part}: {within} pixels where it lies, {astray} elsewhere on its line");
        assert!(within > 20, "{part} is not drawn in its colour");
        assert_eq!(astray, 0, "text beside {part} is drawn in its colour");
    }
    for (part, of) in [("the link", link), ("the tag", tag)] {
        let (within, _) = split(tokens.ink, of, px(0.));
        assert_eq!(
            within, 0,
            "{part} is drawn in the ink of the text around it"
        );
    }
}

/// Draws every palette's light and dark scheme, saving each as `<name>-<palette>-<scheme>.png`,
/// and fails on one whose selection, within `bounds`, is not drawn on the accent in its ink.
fn check(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &std::path::Path,
    name: &str,
    bounds: Bounds<Pixels>,
) {
    for palette in Palette::ALL {
        for scheme in [SchemeChoice::Light, SchemeChoice::Dark] {
            let choices = Choices {
                palette,
                scheme,
                contrast: ContrastChoice::Standard,
            };
            let tokens = cx.update(|cx| {
                theme::apply(choices, WindowAppearance::Light, cx);
                cx.refresh_windows();
                cx.global::<Look>().tokens()
            });
            settle(cx, window, |_| true);
            let image = cx.capture_screenshot(window).unwrap();
            let path = directory.join(format!("{name}-{}-{}.png", palette.name(), scheme.name()));
            image.save(&path).unwrap();
            let picked = selection(tokens);
            let (ground, ink) = counted(&image, window_width(cx, window), bounds, picked);
            println!(
                "{}: ground {ground} pixels, ink {ink} pixels",
                path.display()
            );
            assert!(
                ground > 2000,
                "{name} in {} {}: the selection's ground is not the accent",
                palette.name(),
                scheme.name()
            );
            assert!(
                ink > 20,
                "{name} in {} {}: the selected text is not drawn in the accent's ink",
                palette.name(),
                scheme.name()
            );
        }
    }
}

/// Three presses at `position`, each counted as the platform counts them, which selects the
/// paragraph there.
fn triple_click_at(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.pointer_move(position, None, cx);
    for click_count in 1..=3 {
        let modifiers = window.modifiers();
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    }
}

fn window_width(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Pixels {
    cx.update_window(window, |_, window, _| window.viewport_size().width)
        .unwrap()
}

fn rgb(color: Rgba) -> [i32; 3] {
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as i32)
}

fn near(pixel: &image::Rgba<u8>, color: [i32; 3]) -> bool {
    (0..3).all(|i| (i32::from(pixel[i]) - color[i]).abs() <= 2)
}

/// How many pixels within `bounds` are the selection's ground, and how many its ink.
fn counted(
    image: &RgbaImage,
    width: Pixels,
    bounds: Bounds<Pixels>,
    selection: theme::Selection,
) -> (usize, usize) {
    let scale = image.width() as f32 / f32::from(width);
    let (ground, ink) = (rgb(selection.ground), rgb(selection.ink));
    let left = (f32::from(bounds.left()) * scale).max(0.) as u32;
    let top = (f32::from(bounds.top()) * scale).max(0.) as u32;
    let right = ((f32::from(bounds.right()) * scale) as u32).min(image.width());
    let bottom = ((f32::from(bounds.bottom()) * scale) as u32).min(image.height());
    // Ink is counted only within a few pixels of the ground on its row, so text of the same
    // colour drawn outside the selection is not taken for it.
    const REACH: u32 = 4;
    let (mut on_ground, mut in_ink) = (0, 0);
    for y in top..bottom {
        for x in left..right {
            let pixel = image.get_pixel(x, y);
            if near(pixel, ground) {
                on_ground += 1;
            } else if near(pixel, ink) {
                let beside = (x.saturating_sub(REACH)..(x + REACH + 1).min(right))
                    .any(|x| near(image.get_pixel(x, y), ground));
                in_ink += usize::from(beside);
            }
        }
    }
    (on_ground, in_ink)
}
