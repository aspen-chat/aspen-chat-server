//! Drives file transfers in a call headlessly against a running deployment and its voice server,
//! saving a PNG of each state: `cargo run -p aspen_gpui --example call_files -- <origin>
//! <directory>`. Two accounts share a community with a voice channel; the second is in its call
//! from a call engine of its own, and the first joins it in the app. The other offers a file under
//! a name that tries to pass for another and to climb out of the folder it is saved in, which the
//! app receives directly, shown and saved under its plain, safe name, byte for byte; then a larger
//! one the app receives through the relay alone, whose progress and link between the two tiles
//! show while it moves, and which the app cancels. The app offers a file, for five minutes and
//! directly, which the other receives byte for byte, and withdraws it. An offer withdrawn while
//! the app's receive dialog is open closes it. An offer from someone the app's user blocked is
//! not shown, and is once they are unblocked. A place to save that cannot be written is a failure
//! the panel shows until dismissed. The app picks and saves through `CallFilePicker`, so no picker
//! opens on the desktop; the files are written under `<directory>/files`. The deployment must
//! allow registration without an invite and relay transfers. A development build only, since the
//! address is plain HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::call_files::safe_file_name;
use aspen_client_core::i18n::tr;
use aspen_client_core::media::plain_file_name;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, CameraChoice, ScreenChoice};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::files::CallFilePicker;
use aspen_gpui::calls::live::{CallAudio, CallCamera, CallScreen};
use aspen_wire::UserId;
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::drive::{
    click_channel, click_label, click_within, in_scope, linger, save, settle, settle_on,
    shows_channel, shows_within, sign_in,
};
use uuid::Uuid;
use voice_client::sounds::SoundCue;
use voice_client::state::{
    CallObserver, CallState, CallStatus, EndedBy, TransferState, TransferStatus,
};
use voice_protocol::signal::{TransferMode, TransferRole};

/// The second account's engine's latest snapshot.
#[derive(Default)]
struct Latest(Mutex<CallState>);

impl CallObserver for Latest {
    fn state_changed(&self, state: &CallState) {
        *self.0.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

impl Latest {
    fn read<T>(&self, read: impl FnOnce(&CallState) -> T) -> T {
        read(&self.0.lock().unwrap())
    }

    /// The status of the transfer of `offer` this side takes part in.
    fn transfer(&self, offer: Uuid) -> Option<TransferStatus> {
        self.transfer_state(offer).map(|transfer| transfer.status)
    }

    /// The transfer of `offer` this side takes part in.
    fn transfer_state(&self, offer: Uuid) -> Option<TransferState> {
        self.read(|state| {
            state
                .files
                .transfers
                .iter()
                .find(|transfer| transfer.offer == offer)
                .cloned()
        })
    }
}

/// Writes `length` bytes no two runs of which repeat soon (a xorshift from `seed`) at `path`,
/// and gives them back.
fn write_file(path: &Path, length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let bytes: Vec<u8> = (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn me(client: &Client) -> UserId {
    client.session().expect("a session").user_id
}

fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, &format!("{label} showing"), |window| {
        window.try_find_by_label(label).is_some()
    });
}

fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, &format!("{label} gone"), |window| {
        window.try_find_by_label(label).is_none()
    });
}

fn path_text(path: &Path) -> String {
    path.to_str().expect("a path in text").to_owned()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    let files = screens.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let received = files.join("received");
    let _ = std::fs::remove_dir_all(&received);
    std::fs::create_dir_all(&received).unwrap();
    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let channel = support::voice_community(&io, &origin, &first, &second);
    let app_rest = support::signed_in(&io, &origin, &first);
    let other = support::signed_in(&io, &origin, &second);
    let other_id = me(&other);

    let mut cx = support::drive::app();
    let offered_path = files.join("offered-by-the-app.bin");
    let offered_bytes = write_file(&offered_path, 300 * 1024, 7);
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
        cx.set_global(CallScreen(ScreenChoice::Pattern));
        cx.set_global(CallFilePicker {
            offered: offered_path.clone(),
            saved_in: received.clone(),
        });
    });
    let window = sign_in(&mut cx, &io, &origin, &first);
    shows_channel(&mut cx, window, "Lounge");

    let other_state = Arc::new(Latest::default());
    let (other_engine, answering) = CallEngine::start(
        &io,
        &other,
        Audio::Tone {
            hz: 660.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        other_state.clone(),
    )
    .expect("the second account's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
    other_engine.join(channel);
    settle(&mut cx, window, |_| {
        other_state.read(|state| state.status == CallStatus::Connected)
    });

    // In the call, the files panel offers a file and says nothing is offered yet.
    click_channel(&mut cx, window, "Lounge");
    shows(&mut cx, window, &tr::voice::connected());
    shows(&mut cx, window, &tr::files::offer());
    shows(&mut cx, window, &tr::files::nothing());
    let relay = other_state.read(|state| state.files.relay_mbps);
    assert!(relay.is_some(), "the deployment relays transfers");
    save(&mut cx, window, &screens, "01-files-panel");

    // The other offers a file under a name that hides its extension behind a right-to-left
    // override and climbs out of the folder it is saved in. It is shown without the override,
    // and saved under a name with no folders either.
    let disguised = "../trip\u{202E}gpj.exe";
    let shown = plain_file_name(disguised);
    let saved_as = received.join(safe_file_name(&shown));
    let small_path = files.join("offered-by-the-other.bin");
    let small_bytes = write_file(&small_path, 200 * 1024, 11);
    let small = Uuid::now_v7();
    other_engine.engine().offer_file(
        small,
        path_text(&small_path),
        disguised.to_owned(),
        true,
        300,
    );
    shows_within(&mut cx, window, "files-incoming", &shown);
    save(&mut cx, window, &screens, "02-offered");
    click_within(
        &mut cx,
        window,
        "files-incoming",
        &tr::files::receive_button(),
    );
    shows(&mut cx, window, &tr::files::receiver_choice());
    save(&mut cx, window, &screens, "03-receive-dialog");
    click_label(&mut cx, window, &tr::files::direct_preferred());
    click_label(&mut cx, window, &tr::files::receive());
    gone(&mut cx, window, &tr::files::receiver_choice());
    shows_within(&mut cx, window, "files-transfers", &tr::files::saved());
    assert_eq!(
        std::fs::read(&saved_as).expect("the file is saved under its safe name"),
        small_bytes,
        "the file arrives byte for byte"
    );
    println!("the app saved {}", saved_as.display());
    save(&mut cx, window, &screens, "04-received");
    click_within(&mut cx, window, "files-transfers", &tr::files::dismiss());
    gone(&mut cx, window, &tr::files::saved());
    other_engine.engine().withdraw_offer(small);
    gone(&mut cx, window, &shown);

    // A larger file through the relay alone moves at the relay's pace: its progress and its
    // link between the two tiles show while it moves, and cancelling it ends it on both sides.
    let large_path = files.join("large.bin");
    write_file(&large_path, 24 * 1024 * 1024, 13);
    let large = Uuid::now_v7();
    other_engine.engine().offer_file(
        large,
        path_text(&large_path),
        "large.bin".to_owned(),
        false,
        300,
    );
    click_within(
        &mut cx,
        window,
        "files-incoming",
        &tr::files::receive_button(),
    );
    click_label(&mut cx, window, &tr::files::relay_only());
    click_label(&mut cx, window, &tr::files::receive());
    settle(&mut cx, window, |_| {
        other_state.transfer(large) == Some(TransferStatus::Moving)
    });
    let link = tr::files::link(&second, &first);
    shows(&mut cx, window, &link);
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &screens, "05-relayed-moving");
    click_within(
        &mut cx,
        window,
        "files-transfers",
        &tr::files::cancel_transfer(),
    );
    shows_within(
        &mut cx,
        window,
        "files-transfers",
        &tr::files::cancelled_by_self(),
    );
    gone(&mut cx, window, &link);
    // The sender hears of it as the receiver's cancel, not as its connection failing.
    settle_on(&mut cx, window, "the sender's transfer ending", |_| {
        other_state
            .transfer(large)
            .is_some_and(|status| match status {
                TransferStatus::Connecting | TransferStatus::Moving => false,
                TransferStatus::Completed
                | TransferStatus::Cancelled
                | TransferStatus::Failed
                | TransferStatus::Left
                | TransferStatus::NotPermitted => true,
            })
    });
    let ended = other_state.transfer_state(large).unwrap();
    assert!(
        ended.status == TransferStatus::Cancelled && ended.ended_by == Some(EndedBy::Peer),
        "the sender's transfer ended otherwise than cancelled by the receiver: {ended:?}"
    );
    save(&mut cx, window, &screens, "06-cancelled");
    click_within(&mut cx, window, "files-transfers", &tr::files::dismiss());
    gone(&mut cx, window, &tr::files::cancelled_by_self());
    other_engine.engine().withdraw_offer(large);
    other_engine
        .engine()
        .dismiss_transfer(large, me(&app_rest).0);

    // The app offers a file, standing five minutes, directly; the other receives it byte for
    // byte, and the app withdraws it.
    click_label(&mut cx, window, &tr::files::offer());
    shows(&mut cx, window, &tr::files::sender_choice());
    click_label(&mut cx, window, &tr::files::choose_file());
    shows(&mut cx, window, "offered-by-the-app.bin");
    click_label(&mut cx, window, &tr::files::valid_for());
    let five_minutes = aspen_client_core::call_files::validity_name(300);
    shows(&mut cx, window, &five_minutes);
    save(&mut cx, window, &screens, "07-offer-dialog");
    click_label(&mut cx, window, &five_minutes);
    click_label(&mut cx, window, &tr::files::allow_direct());
    click_label(&mut cx, window, &tr::files::send());
    gone(&mut cx, window, &tr::files::sender_choice());
    shows_within(&mut cx, window, "files-own", "offered-by-the-app.bin");
    let mut own = None;
    settle(&mut cx, window, |_| {
        own = other_state.read(|state| {
            state
                .files
                .offers
                .iter()
                .find(|offer| !offer.own && offer.name == "offered-by-the-app.bin")
                .map(|offer| (offer.id, offer.allow_direct, offer.expires_at_ms))
        });
        own.is_some()
    });
    let (own, allow_direct, _) = own.unwrap();
    assert!(allow_direct, "the offer allows direct transfers");
    let at_other = received.join("received-by-the-other.bin");
    other_engine
        .engine()
        .accept_offer(own, TransferMode::DirectPreferred, path_text(&at_other));
    settle(&mut cx, window, |_| {
        other_state.transfer(own) == Some(TransferStatus::Completed)
    });
    shows_within(&mut cx, window, "files-transfers", &tr::files::completed());
    assert_eq!(
        std::fs::read(&at_other).unwrap(),
        offered_bytes,
        "the app's file arrives byte for byte"
    );
    save(&mut cx, window, &screens, "08-offered-and-sent");
    click_within(&mut cx, window, "files-own", &tr::files::withdraw());
    gone(&mut cx, window, &tr::files::withdraw());
    settle(&mut cx, window, |_| {
        other_state.read(|state| state.files.offers.iter().all(|offer| offer.id != own))
    });
    click_within(&mut cx, window, "files-transfers", &tr::files::dismiss());
    gone(&mut cx, window, &tr::files::completed());
    assert!(
        other_state.read(|state| state
            .files
            .transfers
            .iter()
            .any(|transfer| transfer.offer == own && transfer.role == TransferRole::Receiver)),
        "the other still holds its record of the transfer"
    );

    // An offer withdrawn while the receive dialog is open closes it.
    let withdrawn = Uuid::now_v7();
    other_engine.engine().offer_file(
        withdrawn,
        path_text(&small_path),
        "withdrawn.bin".to_owned(),
        true,
        300,
    );
    click_within(
        &mut cx,
        window,
        "files-incoming",
        &tr::files::receive_button(),
    );
    shows(&mut cx, window, &tr::files::receiver_choice());
    other_engine.engine().withdraw_offer(withdrawn);
    gone(&mut cx, window, &tr::files::receiver_choice());
    gone(&mut cx, window, "withdrawn.bin");

    // An offer from someone blocked is not shown, and is once they are unblocked.
    block_on(app_rest.call(operations::block_user(&other_id))).expect("blocking the other");
    let blocked = Uuid::now_v7();
    other_engine.engine().offer_file(
        blocked,
        path_text(&small_path),
        "from-the-blocked.bin".to_owned(),
        true,
        300,
    );
    linger(&mut cx, window, Duration::from_millis(1500));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find_by_label("from-the-blocked.bin").is_none(),
            "a blocked person's offer is shown"
        );
    })
    .unwrap();
    save(&mut cx, window, &screens, "09-blocked-offer-hidden");
    block_on(app_rest.call(operations::unblock_user(&other_id))).expect("unblocking the other");
    shows_within(&mut cx, window, "files-incoming", "from-the-blocked.bin");

    // A place that cannot be written fails the receive, which the panel says until dismissed.
    cx.update(|cx| {
        cx.set_global(CallFilePicker {
            offered: offered_path.clone(),
            saved_in: files.join("no-such-folder"),
        });
    });
    click_within(
        &mut cx,
        window,
        "files-incoming",
        &tr::files::receive_button(),
    );
    click_label(&mut cx, window, &tr::files::direct_preferred());
    click_label(&mut cx, window, &tr::files::receive());
    shows_within(
        &mut cx,
        window,
        "files-failure",
        &tr::files::dismiss_failure(),
    );
    save(&mut cx, window, &screens, "10-receive-failed");
    click_within(
        &mut cx,
        window,
        "files-failure",
        &tr::files::dismiss_failure(),
    );
    settle(&mut cx, window, |window| {
        in_scope(window, "files-failure", &tr::files::dismiss_failure()).is_none()
    });
    other_engine.engine().withdraw_offer(blocked);
    gone(&mut cx, window, "from-the-blocked.bin");

    other_engine.leave();
    drop(other_engine);
    click_label(&mut cx, window, &tr::voice::leave());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    gone(&mut cx, window, &tr::files::heading());
    println!("call files driver passed");
}
