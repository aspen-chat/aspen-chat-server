//! Drives selected text headlessly against a running deployment, saving each state as a PNG:
//! `cargo run -p aspen_gpui --example selection -- http://127.0.0.1:21300 <directory>`.
//! A message holding a link, a tag, and inline code is selected whole, and a draft in the message
//! box is selected too, in every palette's light and dark scheme at standard contrast. In each,
//! the selection's ground is the theme's accent and the text on it is drawn in the ink accent
//! buttons use (`theme::selection`), counted in the screenshot's pixels: the ground covers most of
//! the selected text's box, and the ink is drawn on it. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_io::Io;
use aspen_gpui::theme::{self, Choices, ContrastChoice, Look, Palette, SchemeChoice, selection};
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::*;
use image::RgbaImage;
use std::path::PathBuf;
use support::drive::{
    click_box, input, message_box, message_row, newest_text, press, settle, shows_box, sign_in,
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

/// How many pixels within `bounds` are the selection's ground, and how many its ink.
fn counted(
    image: &RgbaImage,
    width: Pixels,
    bounds: Bounds<Pixels>,
    selection: theme::Selection,
) -> (usize, usize) {
    let scale = image.width() as f32 / f32::from(width);
    let rgb =
        |color: Rgba| [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as i32);
    let (ground, ink) = (rgb(selection.ground), rgb(selection.ink));
    let near = |pixel: &image::Rgba<u8>, color: [i32; 3]| {
        (0..3).all(|i| (i32::from(pixel[i]) - color[i]).abs() <= 2)
    };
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
