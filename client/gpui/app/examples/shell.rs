//! Drives what the desktop shell shows around the app: About Aspen, the Open Source
//! Attributions, and the deployment's Privacy Policy and Terms of Use, signed out and signed in,
//! each checked by what it shows and the window's title, and saved as a picture:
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
use aspen_client_core::net::MemoryStorage;
use aspen_client_io::{Io, Profile};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use support::drive::{Kept, answer_yes, click, click_label, linger, open, save, settle, type_into};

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

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("a directory for the pictures"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let shipped: &'static aspen_gpui::about::Shipped =
        Box::leak(Box::new(aspen_gpui::about::Shipped {
            version: "0.1.0",
            commit: Some("0123456789ab"),
            modified: true,
            source: "https://github.com/Xaeroxe/aspen-chat-server",
            gpui: "0.3.0",
            attributions: attributions(),
        }));
    let mut cx = support::drive::app();
    cx.update(|cx| aspen_gpui::about::install(shipped, cx));

    // Signed out: the sign-in screen's foot opens each document in place of it.
    let profile = Profile {
        storage: Rc::new(MemoryStorage::default()),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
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
    save(&mut cx, window, &directory, "signed-out");

    click_label(&mut cx, window, &tr::documents::privacy_policy());
    expect_document(&mut cx, window, &tr::documents::privacy_policy());
    settle(&mut cx, window, |window| {
        window.try_find("document-updated").is_some()
    });
    expect_title(&mut cx, window, &tr::documents::privacy_policy());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "privacy-signed-out");

    click_label(&mut cx, window, &tr::about::back_to_sign_in());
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
    println!("the shell's pages show as they should");
}
