//! H.264 videos on Linux, decoded by OpenH264 (`aspen_client_media::openh264`): the system's
//! package where one is installed, else Cisco's build, which the reader's device downloads from
//! Cisco once the reader agrees.
//!
//! Where neither is there, the app asks once on the install, after a sign-in completes
//! ([`ask_once`], `core::media::h264::Question`), in a dialog that urges downloading: what it gives
//! (the videos people send play here), what declining costs (they open in the browser), and that it
//! is Cisco's, downloaded once, and small. Downloading is its main button; closing it declines.
//! Settings' Audio and video shows which library plays H.264 and offers the same download where
//! there is none ([`Entry`]), and removes Cisco's build again, as Cisco's licence asks that the
//! reader can turn it off. A video pressed while there is none opens in the browser, the notice
//! saying where in Settings to download it ([`handed_off`]).
//!
//! The download reads Cisco's release for this machine ([`openh264::RELEASE`]), unpacks it, and
//! keeps it only once its SHA-256 is one of Cisco's releases and it makes a decoder
//! ([`openh264::unpack`]). Its progress, success, and failure show wherever the entry is drawn, and
//! a failure offers trying again, scrolled into view where some of the entry is ([`refusal`]).

use crate::dialogs::{self, Enter};
use crate::manage::{failed, hint};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::media::h264::Question;
use aspen_client_core::net::Storage;
use aspen_client_core::preferences::{OPENH264_QUESTION, PreferenceStore};
use aspen_client_io::{DownloadFailure, Io};
use aspen_client_media::openh264::{
    self, CISCO_FILE, Current, MOST_COMPRESSED_BYTES, OpenH264, Origin, Refusal,
};
use aspen_client_media::video::VideoDecoders;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// The words Cisco's licence asks be shown wherever the reader controls the use of its build, as
/// written there and so in no language but its own.
pub const CISCO_NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";

/// Where the app looks for OpenH264 and fetches Cisco's build from.
#[derive(Clone, Debug)]
pub struct Setup {
    /// The root the system's packages are installed under: `/`, or a directory of a driver's.
    pub system_root: PathBuf,
    /// The directory Cisco's build is kept in.
    pub dir: PathBuf,
    /// Where Cisco's build is downloaded from, and how many bytes it is as served; `None` where
    /// Cisco builds none for this machine.
    pub release: Option<(String, u64)>,
}

impl Setup {
    /// The install's: the system's own files, Cisco's build kept in `data_dir`'s `openh264`, and
    /// fetched from Cisco.
    pub fn of_install(data_dir: &Path) -> Setup {
        Setup {
            system_root: PathBuf::from("/"),
            dir: data_dir.join("openh264"),
            release: openh264::RELEASE
                .map(|release| (release.url.to_owned(), release.compressed_bytes)),
        }
    }

    fn cisco(&self) -> PathBuf {
        self.dir.join(CISCO_FILE)
    }
}

/// What the app holds of H.264: where to look, the library found, and the download.
struct H264 {
    setup: Setup,
    io: Io,
    /// The install's preferences, which keep the question's answer.
    preferences: PreferenceStore,
    /// The library found, which calls' WebRTC factories hold too ([`library`]).
    found: Current,
    fetching: Fetching,
    /// Why Cisco's build could not be removed, as last tried.
    unremoved: Option<String>,
}

impl Global for H264 {}

/// The download of Cisco's build.
#[derive(Clone, Debug)]
enum Fetching {
    Idle,
    Running {
        received: u64,
        total: u64,
    },
    Failed(Failure),
    /// Downloaded and kept, in this run.
    Done,
}

/// Why a download was not kept.
#[derive(Clone, Debug)]
enum Failure {
    /// Cisco's server could not be reached, or broke off, for this reason.
    Unreachable(String),
    /// Cisco's server answered with this status.
    Refused(u16),
    /// What arrived is not Cisco's build, or not of a release the decoder takes.
    NotCodec,
    /// It could not be written to the app's directory, for this reason.
    Unsaved(String),
}

impl Failure {
    fn of_download(failure: DownloadFailure) -> Failure {
        match failure {
            DownloadFailure::Unanswered(why) => Failure::Unreachable(why),
            DownloadFailure::Refused(status) => Failure::Refused(status),
            DownloadFailure::TooLong => Failure::NotCodec,
        }
    }

    fn of_refusal(refusal: Refusal) -> Failure {
        match refusal {
            Refusal::Unloadable(why) => Failure::Unsaved(why),
            Refusal::Missing
            | Refusal::Unsupported(_)
            | Refusal::DecodesNothing(_)
            | Refusal::NotCisco(_) => Failure::NotCodec,
        }
    }

    fn said(&self) -> String {
        match self {
            Failure::Unreachable(why) => tr::openh264::unreachable(why),
            Failure::Refused(status) => tr::openh264::refused(status),
            Failure::NotCodec => tr::openh264::not_codec(),
            Failure::Unsaved(why) => tr::openh264::unsaved(why),
        }
    }
}

/// Looks for a library as the app starts, by `setup`, keeping the question's answer in
/// `storage`. Without it nothing is asked, nothing is offered, and every H.264 video opens in
/// the browser.
pub fn install(setup: Setup, io: Io, storage: Rc<dyn Storage>, cx: &mut App) {
    let found = openh264::find(&setup.system_root, &setup.cisco());
    match &found {
        Some(found) => log::info!(
            "H.264 plays through OpenH264 {} at {}",
            found.version,
            found.path.display()
        ),
        None => log::info!("no OpenH264 is there to play H.264"),
    }
    cx.set_global(H264 {
        setup,
        io,
        preferences: PreferenceStore::new(storage),
        found: Current::new(found),
        fetching: Fetching::Idle,
        unremoved: None,
    });
}

/// Whether Settings has an entry for H.264: where [`install`] was called, and a library is there
/// or Cisco builds one for this machine.
pub fn has_entry(cx: &App) -> bool {
    cx.try_global::<H264>()
        .is_some_and(|h264| h264.found.get().is_some() || h264.setup.release.is_some())
}

/// The decoder of H.264 where a library is there.
pub fn decoders(cx: &App) -> Option<Arc<dyn VideoDecoders>> {
    let found = cx.try_global::<H264>()?.found.get()?;
    Some(Arc::new(OpenH264::of(&found)))
}

/// The library calls encode and decode H.264 with, which follows a download or a removal; none
/// where [`install`] was not called.
pub fn library(cx: &App) -> Current {
    cx.try_global::<H264>()
        .map(|h264| h264.found.clone())
        .unwrap_or_default()
}

/// Whether no library is there and Cisco's build is offered, so an H.264 video opens in the
/// browser for want of one the reader can download.
pub fn missing(cx: &App) -> bool {
    cx.try_global::<H264>()
        .is_some_and(|h264| h264.found.get().is_none() && h264.setup.release.is_some())
}

/// Asks once on the install, after a sign-in completes, where no library is there: the
/// question is kept asked as it shows, so it never shows again, however it is left.
pub fn ask_once(window: &mut Window, cx: &mut App) {
    let Some(h264) = cx.try_global::<H264>() else {
        return;
    };
    let question = h264.preferences.device(&OPENH264_QUESTION);
    if h264.setup.release.is_none() || !question.asks(h264.found.get().is_some()) {
        return;
    }
    answer(Question::Asked, cx);
    window.defer(cx, |window, cx| {
        dialogs::open(
            window,
            cx,
            Enter::Submits(Rc::new(|_, cx| accept(cx))),
            |dialog, _, _| {
                dialog
                    .w(px(480.))
                    .title(tr::openh264::offer_title())
                    .on_close(|_, _, cx| {
                        let question = cx.global::<H264>().preferences.device(&OPENH264_QUESTION);
                        answer(question.closed(), cx);
                    })
                    .child(Entry::new(Place::Question))
            },
        );
    });
}

fn answer(question: Question, cx: &mut App) {
    let h264 = cx.global_mut::<H264>();
    h264.preferences.set_device(&OPENH264_QUESTION, &question);
}

/// Downloads Cisco's build, as the reader chose: from the question or Settings.
fn accept(cx: &mut App) {
    answer(Question::Accepted, cx);
    let h264 = cx.global_mut::<H264>();
    if h264.found.get().is_some() || matches!(h264.fetching, Fetching::Running { .. }) {
        return;
    }
    let Some((url, total)) = h264.setup.release.clone() else {
        return;
    };
    h264.fetching = Fetching::Running { received: 0, total };
    let (io, into) = (h264.io.clone(), h264.setup.cisco());
    cx.refresh_windows();
    let progress = cx.to_async();
    let reading = io.download(url, MOST_COMPRESSED_BYTES, move |received, declared| {
        progress.update(|cx| {
            let h264 = cx.global_mut::<H264>();
            if let Fetching::Running { .. } = h264.fetching {
                h264.fetching = Fetching::Running {
                    received,
                    total: declared.unwrap_or(total).max(received),
                };
            }
            cx.refresh_windows();
        });
    });
    cx.spawn(async move |cx| {
        let kept = match reading.await {
            Ok(compressed) => cx
                .background_spawn(async move { openh264::unpack(&compressed, &into) })
                .await
                .map_err(Failure::of_refusal),
            Err(failure) => Err(Failure::of_download(failure)),
        };
        cx.update(|cx| {
            let said = match kept {
                Ok(found) => {
                    log::info!("Cisco's OpenH264 {} is kept", found.version);
                    let h264 = cx.global_mut::<H264>();
                    h264.found.set(Some(found));
                    h264.fetching = Fetching::Done;
                    tr::openh264::done()
                }
                Err(failure) => {
                    log::warn!("Cisco's OpenH264 was not kept: {failure:?}");
                    let said = failure.said();
                    cx.global_mut::<H264>().fetching = Fetching::Failed(failure);
                    said
                }
            };
            crate::announce::announce(said, cx);
        });
    })
    .detach();
}

/// Removes Cisco's build, so H.264 opens in the browser until it is downloaded again.
fn remove(cx: &mut App) {
    let h264 = cx.global_mut::<H264>();
    let cisco = h264.setup.cisco();
    match std::fs::remove_file(&cisco) {
        Ok(()) => {
            h264.unremoved = None;
            h264.fetching = Fetching::Idle;
            h264.found
                .set(openh264::find(&h264.setup.system_root, &cisco));
        }
        Err(why) => {
            log::warn!("Cisco's OpenH264 at {} stays: {why}", cisco.display());
            h264.unremoved = Some(tr::openh264::remove_failed(why, cisco.display()));
        }
    }
    cx.refresh_windows();
}

/// The notice a pressed H.264 video gives as it opens in the browser for want of a library,
/// saying where Settings downloads one.
pub fn handed_off(window: &mut Window, cx: &mut App) {
    window.push_notification(
        gpui_kit::component::notification::Notification::new().message(tr::openh264::handed_off(
            tr::settings::title(),
            tr::settings::audio(),
            tr::openh264::heading(),
        )),
        cx,
    );
}

/// Where the entry is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The question after a sign-in, which shows only the offer and what becomes of it.
    Question,
    /// Settings' Audio and video, which also says which library plays H.264.
    Settings,
    /// A call showing a video sent in H.264 that its connection could not accept, for want of a
    /// library when the call was joined (`calls::screen`'s notice).
    Call,
}

/// What the reader is offered, as things stand: the offer and its button, the download's
/// progress, its failure and trying again, or, in Settings, the library playing H.264.
#[derive(IntoElement)]
pub struct Entry {
    place: Place,
}

impl Entry {
    fn new(place: Place) -> Entry {
        Entry { place }
    }

    /// Settings' entry, where the app looks for OpenH264 and has a library or Cisco's build to
    /// offer.
    pub fn in_settings(cx: &App) -> Option<Entry> {
        has_entry(cx).then(|| Entry::new(Place::Settings))
    }

    /// A call's, beside a video sent in H.264 the call cannot play, where the app looks for
    /// OpenH264 and has a library or Cisco's build to offer. A library that arrives serves calls
    /// joined from then on, since a connection's codecs are fixed as it is made, so the entry
    /// then says to join again.
    pub fn in_call(cx: &App) -> Option<Entry> {
        has_entry(cx).then(|| Entry::new(Place::Call))
    }
}

impl RenderOnce for Entry {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let h264 = cx.global::<H264>();
        let size = h264.setup.release.as_ref().map(|(_, bytes)| *bytes);
        let (found, fetching, unremoved) = (
            h264.found.get(),
            h264.fetching.clone(),
            h264.unremoved.clone(),
        );
        let failure = match &fetching {
            Fetching::Failed(failure) => Some(failure.said()),
            Fetching::Idle | Fetching::Done | Fetching::Running { .. } => None,
        };
        let refused = failure.clone().or_else(|| unremoved.clone());
        let known = window.use_keyed_state("openh264-refused", cx, |_, _| refused.clone());
        let arrived = known.update(cx, |known, _| {
            let arrived = refused.is_some() && *known != refused;
            *known = refused;
            arrived
        });
        let notice = || hint(CISCO_NOTICE, cx);
        let shown = Rc::new(Cell::new(None));
        let body = v_flex()
            .relative()
            .gap_2()
            .when(arrived, |body| body.child(reveals(shown.clone())));
        match (&found, &fetching) {
            (Some(_), Fetching::Done) if self.place == Place::Question => {
                body.child(status("openh264-done", tr::openh264::done(), cx))
            }
            (Some(_), _) if self.place == Place::Call => {
                body.child(status("openh264-rejoin", tr::openh264::rejoin(), cx))
            }
            (Some(found), _) => {
                let version = found.version.to_string();
                match found.origin {
                    Origin::System => body.child(status(
                        "openh264-system",
                        tr::openh264::from_system(&version),
                        cx,
                    )),
                    Origin::Cisco => body
                        .child(status(
                            "openh264-cisco",
                            tr::openh264::from_cisco(&version),
                            cx,
                        ))
                        .child(notice())
                        .child(
                            h_flex().child(
                                Button::new("openh264-remove")
                                    .outline()
                                    .label(tr::openh264::remove())
                                    .on_click(|_, _, cx| remove(cx)),
                            ),
                        )
                        .child(hint(tr::openh264::remove_hint(), cx))
                        .children(
                            failed("openh264-unremoved", unremoved, cx)
                                .map(|why| refusal(shown).child(why)),
                        ),
                }
            }
            (None, Fetching::Running { received, total }) => {
                let percent = (*received as f32 / (*total).max(1) as f32 * 100.).min(100.);
                body.child(
                    Progress::new("openh264-progress")
                        .value(percent)
                        .accessibility_label(tr::openh264::progress()),
                )
                .child(status(
                    "openh264-downloading",
                    tr::openh264::downloading(figures::size(*received), figures::size(*total)),
                    cx,
                ))
                .child(notice())
            }
            (None, Fetching::Idle | Fetching::Done | Fetching::Failed(_)) => {
                let again = failure.is_some();
                let size = figures::size(size.unwrap_or_default());
                body.child(div().text_sm().child(match self.place {
                    Place::Call => tr::openh264::in_call(size),
                    Place::Question | Place::Settings => tr::openh264::offer(size),
                }))
                .when(self.place != Place::Call, |body| {
                    body.child(hint(tr::openh264::without_it(), cx))
                })
                .child(notice())
                .child(
                    refusal(shown)
                        .children(failed("openh264-failed", failure, cx))
                        .child(
                            h_flex()
                                .when(self.place == Place::Question, |row| row.justify_end())
                                .child(
                                    Button::new("openh264-accept")
                                        .primary()
                                        .label(if again {
                                            tr::openh264::try_again()
                                        } else {
                                            tr::openh264::accept()
                                        })
                                        .on_click(|_, _, cx| accept(cx)),
                                ),
                        ),
                )
            }
        }
    }
}

/// Where why something was refused stands, with what to do about it, which leaves its bounds in
/// `shown` for [`reveals`].
fn refusal(shown: Rc<Cell<Option<Bounds<Pixels>>>>) -> Div {
    v_flex().relative().gap_2().child(
        canvas(move |bounds, _, _| shown.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .size_full(),
    )
}

/// Laid over the entry in the frame a refusal arrives in, brings the [`refusal`] into view: it
/// takes room the entry did not have and no focus, so it may land below the fold of what scrolls
/// around it. A reader who has scrolled the entry away is left where they are.
fn reveals(shown: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |entry, _, window, _| {
            if window.content_mask().bounds.intersects(&entry)
                && let Some(refusal) = shown.get()
            {
                window.reveal_as_drawn(refusal);
            }
        },
    )
    .absolute()
    .size_full()
}

/// A line that says how H.264 stands (the library playing it, or the download), which assistive
/// technology reads as it changes.
fn status(id: &'static str, text: String, cx: &App) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Status)
        .aria_label(text.clone())
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
