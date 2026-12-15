//! Drives what the desktop shell shows around the app: About Aspen, the Open Source
//! Attributions, and the deployment's Privacy Policy and Terms of Use, signed out and signed in,
//! each checked by what it shows and the window's title, and the window's zoom, from Settings,
//! its keys, and Ctrl with the wheel; each saved as a picture:
//! `cargo run -p aspen_gpui --example shell -- http://127.0.0.1:19820 <directory>`.
//! The deployment must allow registration without an invite, and have published a Privacy Policy
//! (`aspen-ul documents set privacyPolicy <file>`) and no Terms of Use. The attributions listed
//! are the desktop app's, read from this checkout as its build script reads them.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_attributions::collect::{self, Shipped};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Storage as _};
use aspen_client_io::{Io, Profile};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    Kept, answer_yes, click, click_label, linger, open_at, reveal, save, settle, type_into,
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
            beside: &["aspen-browser"],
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

/// Scrolls Settings, by the wheel, until the control labelled `label` lies inside it, as a
/// person would before clicking it.
fn reveal_in_settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    for _ in 0..60 {
        let step = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let inside = window.find("settings").bounds();
                let at = window.find_by_label(label).bounds().center();
                let step = if at.y > inside.bottom() - px(8.) {
                    -120.
                } else if at.y < inside.top() + px(8.) {
                    120.
                } else {
                    return None;
                };
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: inside.center(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(step))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::default(),
                    }),
                    cx,
                );
                Some(())
            })
            .unwrap();
        if step.is_none() {
            return;
        }
        cx.run_until_parked();
    }
    panic!("{label} never scrolled into view");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("a directory for the pictures"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let shipped: &'static aspen_gpui::about::Shipped =
        Box::leak(Box::new(aspen_gpui::about::Shipped {
            commit: Some("0123456789ab"),
            modified: true,
            source: "https://github.com/Xaeroxe/aspen-chat-server",
            gpui: "0.3.0",
            attributions: attributions(),
        }));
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
    // The app's and the browser helper's, each part listing what it ships.
    assert_eq!(texts.len(), 2, "each part ships serde_json");
    cx.update_window(window, |_, window, cx| click(window, &texts[0], cx))
        .unwrap();
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "license-texts");
    support::drive::press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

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
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::settings::zoom()).is_some()
    });
    let percent = |percent| aspen_client_core::i18n::percent(percent);
    reveal_in_settings(&mut cx, window, &tr::settings::zoom());
    click_label(&mut cx, window, &tr::settings::zoom());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&percent(125)).is_some()
    });
    click_label(&mut cx, window, &percent(125));
    settle(&mut cx, window, |window| window.zoom() == 1.25);
    reveal_in_settings(&mut cx, window, &tr::settings::zoom());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "settings-zoomed");
    if aspen_gpui::title_bar::CHOOSABLE {
        reveal_in_settings(&mut cx, window, &tr::settings::title_bar());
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
    // The empty home is taller than its pane at this size, and scrolls to its join form.
    let continues = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let pane = window.find("no-communities").bounds();
            let join = window.find_by_label(&tr::invite_input_label()).bounds();
            pane.contains(&join.center())
        })
        .unwrap()
    };
    assert!(!continues(&mut cx), "the join form starts below the fold");
    cx.update_window(window, |_, window, cx| {
        let pane = window.find("no-communities").bounds();
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: pane.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(-400.))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::default(),
            }),
            cx,
        );
    })
    .unwrap();
    settle(&mut cx, window, |_| true);
    assert!(continues(&mut cx), "the join form scrolls into view");
    save(&mut cx, window, &directory, "zoomed-200-scrolled");
    for expected in [2.5, 3., 3.] {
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
    println!("the shell's pages show as they should");
}
