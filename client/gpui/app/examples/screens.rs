//! Drives the app's screens headlessly against a running deployment and saves each as a PNG,
//! rendered by GPUI's offscreen renderer, so no window opens on the desktop:
//! `cargo run -p aspen_gpui --example screens -- http://127.0.0.1:18640 <directory>`.
//! Registers an account to sign in with, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

use aspen_client_api::{UserCreateRequest, operations};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, ThreadSolver,
};
use aspen_client_io::Io;
use aspen_gpui::Root;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct horse battery staple";

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = register(&io, &origin);

    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("Noto Sans")),
        Arc::new(gpui_kit::assets::Assets),
        || {
            gpui_kit::platform::current_headless_renderer()
                .map(|renderer| renderer.map(|renderer| renderer as _))
        },
    );
    // The network answers on its own threads, in real time.
    cx.allow_parking();
    cx.update(gpui_kit::init);
    let window = cx
        .open_window(size(px(1100.), px(720.)), |window, cx| {
            let root = cx.new(|cx| Root::new(io.clone(), window, cx));
            cx.new(|cx| base::Root::new(root, window, cx))
        })
        .unwrap()
        .into();
    settle(&mut cx, window, |_| true);
    save(&mut cx, window, &directory, "sign-in");

    type_into(&mut cx, window, &tr::server_label(), &origin);
    type_into(&mut cx, window, &tr::username_label(), &name);
    type_into(&mut cx, window, &tr::password_label(), PASSWORD);
    save(&mut cx, window, &directory, "sign-in-filled");
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_out()).is_some()
    });
    save(&mut cx, window, &directory, "home");

    cx.update_window(window, |_, window, cx| {
        let sign_out = window.find_by_label(&tr::sign_out());
        click(window, &sign_out, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_in()).is_some()
    });
    save(&mut cx, window, &directory, "signed-out");
}

fn register(io: &Io, origin: &str) -> String {
    let client = Client::new(ClientOptions {
        base_url: origin.into(),
        loopback_plain_text: true,
        transport: Rc::new(io.clone()),
        runtime: Rc::new(io.clone()),
        sessions: Box::new(MemorySessionStore::default()),
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(ThreadSolver),
    })
    .unwrap();
    let name = format!("gpui{}", fastrand::u32(..));
    let request: UserCreateRequest =
        serde_json::from_value(serde_json::json!({ "name": name, "password": PASSWORD })).unwrap();
    futures::executor::block_on(
        client.call(operations::create_user(&Default::default(), &request)),
    )
    .expect("registering");
    name
}

/// Focuses the input labelled `label` and types `text` into it.
fn type_into(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        let input = window.find_by_label(label);
        click(window, &input, cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// Clicks the middle of `element`, found by its label, since controls of one kind share their
/// element ids.
fn click(window: &mut Window, element: &ElementSnapshot, cx: &mut App) {
    let center = element.bounds().center();
    window.pointer_move(center, None, cx);
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// Runs the app, real time passing, until `done` holds of a rendered frame.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the screen did not settle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn save(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, name: &str) {
    let image = cx.capture_screenshot(window).unwrap();
    let path = directory.join(format!("{name}.png"));
    image.save(&path).unwrap();
    println!("saved {}", path.display());
}
