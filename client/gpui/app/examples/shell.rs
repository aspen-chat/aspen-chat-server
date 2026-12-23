//! Drives what the desktop shell shows around the app: About Aspen, the Open Source
//! Attributions, and the deployment's Privacy Policy and Terms of Use, signed out and signed in,
//! each checked by what it shows and the window's title, and the window's zoom, from Settings,
//! its keys, and Ctrl with the wheel; each saved as a picture:
//! `cargo run -p aspen_gpui --example shell -- http://127.0.0.1:19820 <directory>`.
//! The deployment must allow registration without an invite, and have published a Privacy Policy
//! (`aspen-ul documents set privacyPolicy <file>`) and no Terms of Use. The attributions listed
//! are the desktop app's, read from this checkout as its build script reads them; Chromium's
//! notices are a file the driver writes in `<directory>`, opened from the list, and then one that
//! is not there.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_attributions::collect::{self, Shipped};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Storage as _};
use aspen_client_core::presence::{CHOICES, duration_name, status_name};
use aspen_client_io::{Io, Profile};
use aspen_gpui::settings::Section;
use aspen_wire::user::UserOnlineStatus;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    Kept, answer_yes, click, click_label, linger, open_at, reveal, reveal_in_settings, save,
    settle, show_section, type_into,
};

/// The desktop app's attributions, as its build script lists them for this machine.
fn attributions() -> &'static [u8] {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let host = std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .expect("rustc runs");
    let host = String::from_utf8(host.stdout).expect("rustc writes text");
    let target = host
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("rustc names its host");
    let listed = collect::list(
        Path::new("cargo"),
        &workspace,
        target,
        &Shipped {
            app: "aspen-desktop",
            sounds: true,
            target_os: std::env::consts::OS,
            openh264: cfg!(target_os = "linux"),
            // Listed from a file beside the library, which a checkout without calls lacks.
            webrtc: None,
            beside: &aspen_attributions::helpers::read(
                &workspace.join("../.."),
                std::env::consts::OS,
            )
            .expect("reading the helpers the desktop app ships"),
            zypak: cfg!(target_os = "linux"),
            obs: cfg!(target_os = "macos"),
        },
    )
    .expect("listing what the desktop app ships");
    Box::leak(listed.attributions.pack().into_boxed_slice())
}

fn title(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
    cx.update_window(window, |_, window, _| window.window_title())
        .unwrap()
}

fn expect_title(cx: &mut HeadlessAppContext, window: AnyWindowHandle, page: &str) {
    assert_eq!(
        title(cx, window),
        tr::document_title(page.to_owned(), tr::app_name())
    );
}

/// Waits for the document page to have read its document, then checks it shows `expected`.
fn expect_document(cx: &mut HeadlessAppContext, window: AnyWindowHandle, expected: &str) {
    settle(cx, window, |window| {
        window.try_find("document-loading").is_none() && window.try_find("document").is_some()
    });
    settle(cx, window, |window| {
        window.try_find_by_label(expected).is_some()
    });
}

fn zoom(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> f32 {
    cx.update_window(window, |_, window, _| window.zoom())
        .unwrap()
}

/// Presses `key` with the zoom's modifier, Ctrl (⌘ on macOS), and checks the window is drawn at
/// `expected` after.
fn zoom_key(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str, expected: f32) {
    let command = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    support::drive::press(cx, window, &format!("{command}-{key}"));
    settle(cx, window, |_| true);
    assert_eq!(zoom(cx, window), expected, "after {command}-{key}");
}

/// Turns the wheel by `delta` with Ctrl held, over the middle of the window.
fn ctrl_wheel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, delta: ScrollDelta) {
    cx.update_window(window, |_, window, cx| {
        let viewport = window.viewport_size();
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: point(viewport.width / 2., viewport.height / 2.),
                delta,
                modifiers: Modifiers::control(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::default(),
            }),
            cx,
        );
    })
    .unwrap();
    settle(cx, window, |_| true);
}

/// Chromium's entry offers its notices, which open in the system's browser from where the build
/// ships them, and a dialog says so where this copy of the app lacks them (the build `missing`
/// names).
fn chromium_notices(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    notices: &Path,
    missing: &'static aspen_gpui::about::Shipped,
    directory: &Path,
) {
    // The filter holds the last search, which this one replaces.
    type_into(cx, window, &tr::about::find(), "");
    let select_all = if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    };
    support::drive::press(cx, window, select_all);
    cx.update_window(window, |_, window, cx| window.input("Chromium", cx))
        .unwrap();
    settle(cx, window, |window| {
        window.try_find_by_label("Chromium").is_some()
            && window
                .try_find_by_label(&tr::about::open_chromium_notices())
                .is_some()
    });
    let offered = cx
        .update_window(window, |_, window, _| {
            window.find_all_by_label(&tr::about::open_chromium_notices())
        })
        .unwrap();
    assert_eq!(
        offered.len(),
        1,
        "Chromium is listed once, with its notices"
    );
    let licenses = cx
        .update_window(window, |_, window, _| {
            window.find_all_by_label(&tr::about::show_license())
        })
        .unwrap();
    assert!(licenses.is_empty(), "Chromium's texts are its notices");
    save(cx, window, directory, "attributions-chromium");
    click_label(cx, window, &tr::about::open_chromium_notices());
    settle(cx, window, |_| true);
    assert_eq!(cx.opened_path().as_deref(), Some(notices));
    assert!(
        cx.update_window(window, |_, window, _| window
            .try_find("chromium-notices-missing")
            .is_none())
            .unwrap(),
        "the notices that are there open, and nothing says they are missing"
    );

    cx.update(|cx| aspen_gpui::about::install(missing, cx));
    click_label(cx, window, &tr::about::open_chromium_notices());
    settle(cx, window, |window| {
        window.try_find("chromium-notices-missing").is_some()
    });
    assert_eq!(
        cx.opened_path().as_deref(),
        Some(notices),
        "notices that are not there are not opened"
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "chromium-notices-missing");
    support::drive::press(cx, window, "escape");
    linger(cx, window, Duration::from_millis(300));
}

/// Where the strip is drawn, if it is.
fn strip(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find(aspen_gpui::title_bar::STRIP_ID)
            .map(|strip| strip.bounds())
    })
    .unwrap()
}

/// The desktop answering the window's request for decorations: `drawn` by the app, or by the
/// desktop itself.
fn decorated_by_app(cx: &mut HeadlessAppContext, window: AnyWindowHandle, drawn: bool) {
    let decorations = if drawn {
        Decorations::Client {
            tiling: Tiling::default(),
        }
    } else {
        Decorations::Server
    };
    cx.simulate_window_decorations_change(window, decorations);
    settle(&mut *cx, window, |window| {
        window.try_find(aspen_gpui::title_bar::STRIP_ID).is_some() == drawn
    });
}

/// Linux's title bar (title-bar.md): the strip is drawn where the app decorates the window, and
/// gone where the reader keeps the desktop's title bar and the desktop draws it; where the
/// desktop draws none (GNOME, or a compositor that leaves decorating to the app), the strip is
/// drawn whatever the choice, as Chromium draws a frame of its own for the Electron app there.
/// A dialog's backdrop starts below the strip, and a menu, a popover, or a tooltip drawn over the
/// strip takes a press on it, which moves no window.
fn title_strip(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    // A headless window starts as one the desktop decorates.
    assert_eq!(
        strip(cx, window),
        None,
        "a strip drawn under the desktop's title bar"
    );
    decorated_by_app(cx, window, true);
    let drawn = strip(cx, window).expect("the strip");
    // At the top of what the window draws: inside the shadow it draws around itself, and the
    // frame's border of a pixel.
    let inset = cx
        .update_window(window, |_, window, _| {
            gpui_kit::component::window_paddings(window).top
        })
        .unwrap();
    assert!(
        drawn.top() >= inset && drawn.top() <= inset + px(1.),
        "the strip starts at {:?}, not at the frame's top {inset:?}",
        drawn.top()
    );
    assert_eq!(drawn.size.height, aspen_gpui::title_bar::height(1.));
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "title-strip");

    // A dialog dims the window below the strip and leaves the strip as it was, as a system title
    // bar is left.
    let before = cx
        .capture_screenshot(window)
        .expect("a picture of the window");
    click_label(cx, window, &tr::settings::title());
    show_section(cx, window, Section::Appearance);
    linger(cx, window, Duration::from_millis(300));
    let after = cx
        .capture_screenshot(window)
        .expect("a picture of the window");
    save(cx, window, directory, "title-strip-dialog");
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();
    // A row a little below the strip, beside the dialog, is dimmed.
    let device = |length: Pixels| (f32::from(length) * scale) as u32;
    let (top, bottom) = (device(drawn.top()), device(drawn.bottom()));
    let (left, right) = (device(drawn.left()), device(drawn.right()));
    // The strip's upper half, which a backdrop over it would dim too, and which the dialog's
    // shadow, reaching a few pixels into the strip's foot, leaves alone.
    let changed_in_strip: Vec<(u32, u32)> = (top..(top + bottom) / 2)
        .flat_map(|y| (left..right).map(move |x| (x, y)))
        .filter(|(x, y)| before.get_pixel(*x, *y) != after.get_pixel(*x, *y))
        .collect();
    assert!(
        changed_in_strip.is_empty(),
        "a dialog changed {} of the strip's pixels, from {:?} to {:?}, in the strip at x {left}..{right}, y {top}..{bottom}",
        changed_in_strip.len(),
        changed_in_strip.first(),
        changed_in_strip.last(),
    );
    assert_ne!(
        before.get_pixel(left + 4, bottom + 8),
        after.get_pixel(left + 4, bottom + 8),
        "a dialog left the window below the strip undimmed"
    );

    // Keeping the desktop's title bar, which the desktop draws.
    reveal_in_settings(cx, window, Section::Appearance, &tr::settings::title_bar());
    click_label(cx, window, &tr::settings::title_bar());
    settle(cx, window, |window| {
        window.find_by_label(&tr::settings::title_bar()).checked() == Some(false)
    });
    decorated_by_app(cx, window, false);
    save(cx, window, directory, "title-strip-kept-system");
    // A desktop that draws none leaves the window the strip.
    decorated_by_app(cx, window, true);
    save(cx, window, directory, "title-strip-desktop-draws-none");
    reveal_in_settings(cx, window, Section::Appearance, &tr::settings::title_bar());
    click_label(cx, window, &tr::settings::title_bar());
    settle(cx, window, |window| {
        window.find_by_label(&tr::settings::title_bar()).checked() == Some(true)
    });
    support::drive::press(cx, window, "escape");
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::settings::title_bar())
            .is_none()
    });

    // A press on the strip and a little motion, as a hand on a mouse makes, moves the window.
    let moves = cx.window_moves_started(window);
    let bare = cx
        .update_window(window, |_, window, _| {
            let strip = window
                .try_find(aspen_gpui::title_bar::STRIP_ID)
                .expect("the strip")
                .bounds();
            point(strip.left() + px(200.), strip.center().y)
        })
        .unwrap();
    press_with_drift(cx, window, bare);
    assert_eq!(
        cx.window_moves_started(window),
        moves + 1,
        "a press on the strip did not move the window"
    );

    // A menu reaching over the strip takes a press there: the presence menu, open in a window
    // too short for it, lies over the strip, and its Online item ends the status chosen before.
    let names = |status| tr::presence::change(status_name(status));
    click_label(cx, window, &names(UserOnlineStatus::Online));
    // Each but Online is read with what choosing it does.
    for status in CHOICES {
        shows(cx, window, &support::drive::status_choice(status.into()));
    }
    save(cx, window, directory, "status-menu");
    click_label(
        cx,
        window,
        &support::drive::status_choice(UserOnlineStatus::Away),
    );
    shows(cx, window, &duration_name(None));
    click_label(cx, window, &duration_name(None));
    shows(cx, window, &names(UserOnlineStatus::Away));
    click_label(cx, window, &names(UserOnlineStatus::Away));
    let online = status_name(UserOnlineStatus::Online);
    shows(cx, window, &online);
    // The one in force says until when instead.
    shows(
        cx,
        window,
        &format!(
            "{}, {}",
            status_name(UserOnlineStatus::Away),
            tr::presence::for_good()
        ),
    );
    save(cx, window, directory, "status-menu-away");
    cx.simulate_window_resize(window, size(px(1100.), px(170.)));
    let over_strip = |window: &mut Window| {
        let strip = window.try_find(aspen_gpui::title_bar::STRIP_ID)?.bounds();
        let shared = strip.intersect(&support::drive::menu_item(window, &online)?.bounds());
        (shared.size.height > px(4.)).then(|| shared.center())
    };
    settle(cx, window, |window| over_strip(window).is_some());
    save(cx, window, directory, "title-strip-menu-over");
    let at = cx
        .update_window(window, |_, window, _| over_strip(window))
        .unwrap()
        .expect("the Online item over the strip");
    let moves = cx.window_moves_started(window);
    press_with_drift(cx, window, at);
    assert_eq!(
        cx.window_moves_started(window),
        moves,
        "a press on the menu over the strip moved the window"
    );
    cx.simulate_window_resize(window, support::drive::WINDOW);
    shows(cx, window, &names(UserOnlineStatus::Online));

    // A popover reaching over the strip takes a press there too: Edit profile's emoji picker,
    // open in a window too short for it, lies over the strip, with the dialog below the strip.
    // A press on the picker's ground stays in it, and one on its skin tone offers the tones.
    click_label(cx, window, &tr::profile::edit());
    shows(cx, window, &tr::profile::pick_status_emoji());
    // The strip beside a dialog still moves the window.
    let moves = cx.window_moves_started(window);
    press_with_drift(cx, window, bare);
    assert_eq!(
        cx.window_moves_started(window),
        moves + 1,
        "a press on the strip beside a dialog did not move the window"
    );
    click_label(cx, window, &tr::profile::pick_status_emoji());
    shows(cx, window, &tr::emoji_search());
    cx.simulate_window_resize(window, size(px(1100.), px(420.)));
    let picker_over_strip = |window: &mut Window| {
        let strip = window.try_find(aspen_gpui::title_bar::STRIP_ID)?.bounds();
        let picker = window.try_find("emoji-popover")?.bounds();
        let search = window.try_find_by_label(&tr::emoji_search())?.bounds();
        let tone = window.try_find(("skin-tone", 0usize))?.bounds();
        let shared = strip.intersect(&tone);
        // The picker's own ground right of the tone, away from the window's edges, which resize
        // it, and from the search field and the tone, which take a press themselves.
        let ground = point((tone.right() + picker.right()) / 2., shared.center().y);
        (shared.size.height > px(4.) && picker.contains(&ground) && !search.contains(&ground))
            .then_some((ground, shared.center()))
    };
    settle(cx, window, |window| picker_over_strip(window).is_some());
    save(cx, window, directory, "title-strip-popover-over");
    let (ground, tone) = cx
        .update_window(window, |_, window, _| picker_over_strip(window))
        .unwrap()
        .expect("the emoji picker's skin tone over the strip");
    let moves = cx.window_moves_started(window);
    press_with_drift(cx, window, ground);
    press_with_drift(cx, window, tone);
    assert_eq!(
        cx.window_moves_started(window),
        moves,
        "a press on the popover over the strip moved the window"
    );
    settle(cx, window, |window| {
        window.find_all(("skin-tone", 5usize)).len() == 1
    });
    support::drive::press(cx, window, "escape");
    settle(cx, window, |window| {
        window.try_find("emoji-popover").is_none()
    });
    cx.simulate_window_resize(window, support::drive::WINDOW);
    support::drive::press(cx, window, "escape");
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::profile::pick_status_emoji())
            .is_none()
    });

    // A tooltip reaching over the strip takes a press there too: the DMs' New message, whose
    // button heads the sidebar just below the strip, in a window too short for its tooltip
    // above or below it, which is then kept inside the window over the strip. The pointer
    // leaving the button for the tooltip leaves it shown for its grace period, in which the
    // tooltip is pressed.
    click_label(cx, window, &tr::dms::label());
    let new_message = tr::dms::new_message();
    shows(cx, window, &new_message);
    let away = |button: Bounds<Pixels>| point(button.left() - px(200.), button.center().y);
    let tooltip_over_strip = |window: &mut Window| {
        let strip = window.try_find(aspen_gpui::title_bar::STRIP_ID)?.bounds();
        let shared = strip.intersect(&window.try_find("tooltip-popup")?.bounds());
        (shared.size.height > px(4.)).then(|| shared.center())
    };
    let mut over = None;
    for height in (100..=240).rev().step_by(10) {
        cx.simulate_window_resize(window, size(px(1100.), px(height as f32)));
        shows(cx, window, &new_message);
        let button = cx
            .update_window(window, |_, window, _| {
                window.find_by_label(&new_message).bounds()
            })
            .unwrap();
        for at in [away(button), button.center()] {
            cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
                .unwrap();
            settle(cx, window, |_| true);
        }
        // Longer than a tooltip waits, on the clock it waits on.
        cx.advance_clock(Duration::from_secs(2));
        settle(cx, window, |window| {
            window.try_find("tooltip-popup").is_some()
        });
        over = cx
            .update_window(window, |_, window, _| tooltip_over_strip(window))
            .unwrap()
            .map(|at| (at, button));
        if over.is_some() {
            break;
        }
        cx.update_window(window, |_, window, cx| {
            window.pointer_move(away(button), None, cx)
        })
        .unwrap();
        cx.advance_clock(Duration::from_secs(2));
        settle(cx, window, |window| {
            window.try_find("tooltip-popup").is_none()
        });
    }
    let (at, button) = over.expect("New message's tooltip over the strip in no window height");
    save(cx, window, directory, "title-strip-tooltip-over");
    let moves = cx.window_moves_started(window);
    press_with_drift(cx, window, at);
    assert_eq!(
        cx.window_moves_started(window),
        moves,
        "a press on the tooltip over the strip moved the window"
    );
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(away(button), None, cx)
    })
    .unwrap();
    cx.advance_clock(Duration::from_secs(2));
    cx.simulate_window_resize(window, support::drive::WINDOW);
    settle(cx, window, |window| {
        window.try_find("tooltip-popup").is_none()
    });
    decorated_by_app(cx, window, false);
}

/// Waits for something labelled `label`.
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.try_find_by_label(label).is_some()
    });
}

/// Presses the left button at `at`, moves a few pixels holding it, and lets go there.
fn press_with_drift(cx: &mut HeadlessAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        let moved = point(at.x + px(3.), at.y + px(1.));
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_move(moved, Some(MouseButton::Left), cx);
        window.pointer_up(moved, MouseButton::Left, cx);
    })
    .unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("a directory for the pictures"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    // Chromium's notices, where the build says they are: here, a file of the driver's.
    let notices = directory.join(aspen_attributions::CHROMIUM_NOTICES);
    std::fs::write(&notices, "<p>Chromium's notices</p>").unwrap();
    let shipped = |chromium_notices: &Path| -> &'static aspen_gpui::about::Shipped {
        Box::leak(Box::new(aspen_gpui::about::Shipped {
            commit: Some("0123456789ab"),
            modified: true,
            source: "https://github.com/Xaeroxe/aspen-chat-server",
            issues: "https://github.com/Xaeroxe/aspen-chat-server/issues",
            gpui: "0.3.0",
            attributions: attributions(),
            chromium_notices: Some(String::leak(chromium_notices.display().to_string())),
        }))
    };
    let missing = shipped(
        &directory
            .join("gone")
            .join(aspen_attributions::CHROMIUM_NOTICES),
    );
    let shipped = shipped(&notices);
    let mut cx = support::drive::app();
    cx.update(|cx| aspen_gpui::about::install(shipped, cx));

    // Signed out: the sign-in screen's foot opens each document in place of it. The profile
    // kept a zoom, which the window has from its first frame.
    let storage = MemoryStorage::default();
    storage.set(aspen_gpui::zoom::ZOOM_KEY, "1.25");
    let profile = Profile {
        storage: Rc::new(storage),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    // The sign-in screen's foot, which holds the documents' links, falls below the fold at the
    // zoom, so the driver scrolls to it as a person would.
    let window = open_at(&mut cx, &io, profile, size(px(1100.), px(960.)));
    assert_eq!(zoom(&mut cx, window), 1.25);
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    type_into(&mut cx, window, &tr::deployment_url_label(), &origin);
    click_label(&mut cx, window, &tr::r#continue());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::documents::privacy_policy())
            .is_some()
    });
    reveal(&mut cx, window, &tr::documents::privacy_policy());
    save(&mut cx, window, &directory, "signed-out");

    click_label(&mut cx, window, &tr::documents::privacy_policy());
    expect_document(&mut cx, window, &tr::documents::privacy_policy());
    settle(&mut cx, window, |window| {
        window.try_find("document-updated").is_some()
    });
    expect_title(&mut cx, window, &tr::documents::privacy_policy());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "privacy-signed-out");

    // The sign-in screen comes back scrolled to its top.
    click_label(&mut cx, window, &tr::about::back_to_sign_in());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::about::back_to_sign_in())
            .is_none()
    });
    reveal(&mut cx, window, &tr::documents::terms_of_use());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::documents::terms_of_use())
            .is_some()
    });
    assert_eq!(title(&mut cx, window), tr::app_name());
    click_label(&mut cx, window, &tr::documents::terms_of_use());
    expect_document(&mut cx, window, &tr::documents::no_terms_of_use());
    expect_title(&mut cx, window, &tr::documents::terms_of_use());
    save(&mut cx, window, &directory, "terms-signed-out");
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();

    // Signed in: About Aspen, over Settings, opens the attributions and the documents, closing
    // the dialogs over the screen.
    let window = support::drive::sign_in(&mut cx, &io, &origin, &name);
    let open_about = |cx: &mut HeadlessAppContext| {
        click_label(cx, window, &tr::settings::title());
        settle(cx, window, |window| {
            window.try_find_by_label(&tr::about::heading()).is_some()
        });
        click_label(cx, window, &tr::about::heading());
        settle(cx, window, |window| {
            window
                .try_find_by_label(&tr::about::attributions())
                .is_some()
        });
        linger(cx, window, Duration::from_millis(500));
    };
    open_about(&mut cx);
    save(&mut cx, window, &directory, "about");

    click_label(&mut cx, window, &tr::about::attributions());
    settle(&mut cx, window, |window| {
        window.try_find("attributions-heading").is_some()
            && window.try_find_by_label(&tr::about::heading()).is_none()
    });
    expect_title(&mut cx, window, &tr::about::attributions());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "attributions");

    type_into(&mut cx, window, &tr::about::find(), "serde_json");
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "attributions-filtered");
    let texts = cx
        .update_window(window, |_, window, _| {
            window.find_all_by_label(&tr::about::show_license())
        })
        .unwrap();
    // One entry for each serde_json a part ships: the app's and each helper's that uses it.
    let shipped_serde_json = aspen_attributions::Attributions::unpack(shipped.attributions)
        .expect("the driver's own list unpacks")
        .parts
        .iter()
        .flat_map(|part| &part.packages)
        .filter(|package| package.name == "serde_json")
        .count();
    assert!(
        shipped_serde_json >= 2,
        "the app and a helper ship serde_json"
    );
    assert_eq!(
        texts.len(),
        shipped_serde_json,
        "each serde_json shipped is listed"
    );
    cx.update_window(window, |_, window, cx| click(window, &texts[0], cx))
        .unwrap();
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "license-texts");
    support::drive::press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    chromium_notices(&mut cx, window, &notices, missing, &directory);

    type_into(
        &mut cx,
        window,
        &tr::about::find(),
        "no package is named this",
    );
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::about::no_matches()).is_some()
    });

    click_label(&mut cx, window, &tr::back_home());
    settle(&mut cx, window, |window| {
        window.try_find("attributions-heading").is_none()
    });
    assert_ne!(
        title(&mut cx, window),
        tr::document_title(tr::about::attributions(), tr::app_name())
    );

    open_about(&mut cx);
    click_label(&mut cx, window, &tr::documents::privacy_policy());
    expect_document(&mut cx, window, &tr::documents::privacy_policy());
    settle(&mut cx, window, |window| {
        window.try_find("document-updated").is_some()
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "privacy-signed-in");
    click_label(&mut cx, window, &tr::back_home());

    open_about(&mut cx);
    click_label(&mut cx, window, &tr::documents::terms_of_use());
    expect_document(&mut cx, window, &tr::documents::no_terms_of_use());
    save(&mut cx, window, &directory, "terms-signed-in");

    // The zoom, chosen in Settings, beside the choice of title bar where there is one.
    click_label(&mut cx, window, &tr::back_home());
    click_label(&mut cx, window, &tr::settings::title());
    // The zoom's slider steps through `zoom::STEPS` by its keys, from its start (50%) to 125%.
    reveal_in_settings(&mut cx, window, Section::Appearance, &tr::settings::zoom());
    click_label(&mut cx, window, &tr::settings::zoom());
    support::drive::press(&mut cx, window, "home");
    for _ in 0..7 {
        support::drive::press(&mut cx, window, "right");
    }
    settle(&mut cx, window, |window| window.zoom() == 1.25);
    reveal_in_settings(&mut cx, window, Section::Appearance, &tr::settings::zoom());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "settings-zoomed");
    if aspen_gpui::title_bar::CHOOSABLE {
        reveal_in_settings(
            &mut cx,
            window,
            Section::Appearance,
            &tr::settings::title_bar(),
        );
        linger(&mut cx, window, Duration::from_millis(300));
        save(&mut cx, window, &directory, "settings-title-bar");
    }
    support::drive::press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::settings::zoom()).is_none()
    });

    // The keys, from anywhere in the window.
    zoom_key(&mut cx, window, "-", 1.1);
    zoom_key(&mut cx, window, "0", 1.);
    zoom_key(&mut cx, window, "=", 1.1);
    zoom_key(&mut cx, window, "=", 1.25);
    zoom_key(&mut cx, window, "=", 1.5);
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "zoomed-150");

    // Ctrl with the wheel: a notch a step, and a touchpad's pixels a step to each 50.
    if !cfg!(target_os = "macos") {
        ctrl_wheel(&mut cx, window, ScrollDelta::Lines(point(0., -1.)));
        assert_eq!(zoom(&mut cx, window), 1.25);
        ctrl_wheel(
            &mut cx,
            window,
            ScrollDelta::Pixels(point(px(0.), px(-30.))),
        );
        assert_eq!(zoom(&mut cx, window), 1.25);
        ctrl_wheel(
            &mut cx,
            window,
            ScrollDelta::Pixels(point(px(0.), px(-30.))),
        );
        assert_eq!(zoom(&mut cx, window), 1.1);
        ctrl_wheel(&mut cx, window, ScrollDelta::Lines(point(0., 1.)));
        assert_eq!(zoom(&mut cx, window), 1.25);
    }

    // As large as it goes, where narrow panes must still keep their controls in view.
    zoom_key(&mut cx, window, "0", 1.);
    for expected in [1.1, 1.25, 1.5, 1.75, 2.] {
        zoom_key(&mut cx, window, "=", expected);
    }
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "zoomed-200");
    zoom_key(&mut cx, window, "=", 2.5);
    linger(&mut cx, window, Duration::from_millis(300));
    // The empty home is taller than its pane at this size, and scrolls to its end, Sign out.
    let continues = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let pane = window.find("no-communities").bounds();
            let end = support::drive::in_scope(window, "no-communities", &tr::sign_out())
                .expect("the empty home's Sign out")
                .bounds();
            pane.contains(&end.center())
        })
        .unwrap()
    };
    assert!(
        !continues(&mut cx),
        "the empty home's end starts below the fold"
    );
    cx.update_window(window, |_, window, cx| {
        let pane = window.find("no-communities").bounds();
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: pane.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::default(),
            }),
            cx,
        );
    })
    .unwrap();
    settle(&mut cx, window, |_| true);
    assert!(continues(&mut cx), "the empty home scrolls to its end");
    save(&mut cx, window, &directory, "zoomed-250-scrolled");
    for expected in [3., 3.] {
        zoom_key(&mut cx, window, "=", expected);
    }
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "zoomed-300");

    zoom_key(&mut cx, window, "0", 1.);
    for expected in [0.9, 0.8, 0.75, 0.67] {
        zoom_key(&mut cx, window, "-", expected);
    }
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "zoomed-67");
    zoom_key(&mut cx, window, "0", 1.);

    if aspen_gpui::title_bar::CHOOSABLE {
        title_strip(&mut cx, window, &directory);
    }
    println!("the shell's pages show as they should");
}
