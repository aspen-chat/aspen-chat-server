//! Sharing a game (`GameCaptureDialog.tsx`). The dialog lists what the capture helper can
//! capture (`capture`), read as it opens, not quietly, so on macOS the system's Screen Recording
//! prompt comes now, when someone asks to share a game, where the permission has not been given.
//!
//! - **A picture the helper captures** (macOS's applications through ScreenCaptureKit, Windows's
//!   windows, and in a development build the `ASPEN_TEST_MEDIA` clip): each is a row, offered
//!   once as `Catalogue::picture_options` decides, with a checkbox, on by default, for its own
//!   sound where its kind has one. Pressing a row shares it at once (`Calls::start_game_capture`),
//!   there being no picker; the helper sends picture and sound on the capture connection. A kind
//!   the helper could not list says why beneath (on macOS, the permission).
//! - **One application's sound beside the app's own picture** (Linux, where the helper captures
//!   no picture): the picture is picked in the portal's own picker, which only the app owning a
//!   window can raise and which says nothing of the application behind the window picked, so the
//!   sound is picked here first, from the applications the helper hears playing. That list is
//!   read again every `AUDIO_REFRESH` while the dialog is open, so one that starts or stops
//!   playing meanwhile appears or goes, and the choice follows it as `AudioChoice` decides. The
//!   button opens the portal's picker.
//!
//! The dialog closes once the share started, and shows the helper's reason when its capture
//! could not start. A share the call could not make is said under the call bar instead, and a
//! declined picker says nothing.

use super::capture::{self, Helper};
use super::live::{Calls, GameSound};
use crate::dialogs::{self, Enter};
use crate::named_menu::{NamedDropdownMenu as _, dropdown};
use crate::waiting;
use aspen_client_core::game_capture::{
    AUDIO_REFRESH, ApplicationLabel, AudioChoice, AudioTarget, CaptureChoice, Catalogue, NO_AUDIO,
    OptionName, audio_target_key,
};
use aspen_client_core::i18n::tr;
use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Opens the dialog for `calls`' call.
pub fn open(calls: &Entity<Calls>, window: &mut Window, cx: &mut App) {
    let helper = capture::helper(cx);
    let dialog = cx.new(|cx| GameDialog::new(calls.clone(), helper, cx));
    let shown = dialog.clone();
    let id = dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .w(px(440.))
            .title(tr::voice::share_game_heading())
            .child(shown.clone())
    });
    dialog.update(cx, |dialog, _| dialog.id = Some(id));
}

struct GameDialog {
    calls: Entity<Calls>,
    /// What the helper last listed; `None` until it first has.
    catalogue: Option<Catalogue>,
    choice: AudioChoice,
    /// Whether a picture the helper captures is shared with its own sound.
    with_audio: bool,
    /// Why the share could not start, in the helper's words.
    error: Option<String>,
    /// Whether a share asked for has not yet started or come to nothing.
    starting: bool,
    id: Option<DialogId>,
    _listing: Task<()>,
}

impl GameDialog {
    fn new(calls: Entity<Calls>, helper: Helper, cx: &mut Context<Self>) -> GameDialog {
        let listing = cx.spawn(async move |dialog, cx| {
            let first = helper.kinds(false).await;
            let relist = first
                .as_ref()
                .is_ok_and(|catalogue| catalogue.application_audio.is_some());
            let heard = dialog.update(cx, |dialog, cx| {
                match first {
                    Ok(catalogue) => {
                        dialog.listed(catalogue);
                    }
                    Err(error) => {
                        dialog.catalogue = Some(Catalogue::default());
                        dialog.error = Some(error);
                    }
                }
                cx.notify();
            });
            if heard.is_err() || !relist {
                return;
            }
            loop {
                cx.background_executor().timer(AUDIO_REFRESH).await;
                // A listing that failed is tried again on the next turn, as the shell's is.
                let Ok(catalogue) = helper.kinds(false).await else {
                    continue;
                };
                let heard = dialog.update(cx, |dialog, cx| {
                    if dialog.listed(catalogue) {
                        cx.notify();
                    }
                });
                if heard.is_err() {
                    return;
                }
            }
        });
        GameDialog {
            calls,
            catalogue: None,
            choice: AudioChoice::default(),
            with_audio: true,
            error: None,
            starting: false,
            id: None,
            _listing: listing,
        }
    }

    /// Takes in a listing; whether anything shown changed.
    fn listed(&mut self, catalogue: Catalogue) -> bool {
        let targets = catalogue
            .application_audio
            .as_ref()
            .and_then(|audio| audio.targets.clone());
        let choice = targets.as_deref().map_or_else(
            || self.choice.clone(),
            |targets| self.choice.refreshed(targets),
        );
        let changed = self.catalogue.as_ref() != Some(&catalogue) || choice != self.choice;
        self.catalogue = Some(catalogue);
        self.choice = choice;
        changed
    }

    fn applications(&self) -> Option<(&str, &[AudioTarget])> {
        let audio = self.catalogue.as_ref()?.application_audio.as_ref()?;
        Some((audio.kind.as_str(), audio.targets.as_deref()?))
    }

    fn choose(&mut self, key: String, cx: &mut Context<Self>) {
        self.choice = AudioChoice { key, chosen: true };
        cx.notify();
    }

    /// Shares `choice`, a picture the helper captures, with its sound as the checkbox says.
    fn capture(&mut self, choice: CaptureChoice, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        self.starting = true;
        self.error = None;
        let with_audio = self.with_audio;
        let started = self.calls.update(cx, |calls, cx| {
            calls.start_game_capture(choice, with_audio, cx)
        });
        self.settle(started, window, cx);
    }

    /// Closes the dialog once `started` says the share started, or shows why it did not.
    fn settle(
        &mut self,
        started: oneshot::Receiver<Result<(), String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |dialog, cx| {
            let started = started.await;
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                dialog.starting = false;
                match started {
                    Ok(Ok(())) => {
                        if let Some(id) = dialog.id {
                            window.close_dialog_by_id(id, cx);
                        }
                    }
                    Ok(Err(reason)) => dialog.error = Some(reason),
                    Err(oneshot::Canceled) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        let sound = self.applications().and_then(|(kind, targets)| {
            Some(GameSound {
                kind: kind.to_owned(),
                settings: self.choice.of(targets)?.settings.clone(),
            })
        });
        self.starting = true;
        self.error = None;
        let started = self
            .calls
            .update(cx, |calls, cx| calls.start_game_share(sound, window, cx));
        self.settle(started, window, cx);
    }
}

/// How an application playing sound is named in the picker.
fn application_name(target: &AudioTarget) -> String {
    match ApplicationLabel::of(target) {
        ApplicationLabel::Name(name) => name,
        ApplicationLabel::Process(pid) => tr::voice::share_game_audio_process(pid.to_string()),
        ApplicationLabel::Unnamed => tr::voice::share_game_audio_unknown(),
    }
}

impl Render for GameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let body = v_flex().gap_3().text_sm();
        let Some(catalogue) = &self.catalogue else {
            return body.child(waiting::rows(
                "game-loading",
                tr::voice::share_game_loading(),
                4,
                waiting::SMALL_PICTURE,
            ));
        };
        let pictures = catalogue.picture_options();
        let nothing = pictures.is_empty() && catalogue.application_audio.is_none();
        let window_audio = catalogue.window_audio();
        // A platform whose picture kinds have no sound of their own, and no application's sound
        // to go beside them, shares a game silent, and says so.
        let silent =
            !catalogue.kinds.is_empty() && !window_audio && catalogue.application_audio.is_none();
        let unavailable: Vec<String> = catalogue
            .kinds
            .iter()
            .filter_map(|kind| kind.unavailable.clone())
            .collect();
        let body = match self.applications() {
            Some((_, targets)) => {
                let options: Vec<(String, String)> =
                    std::iter::once((NO_AUDIO.to_owned(), tr::voice::share_game_audio_none()))
                        .chain(
                            targets
                                .iter()
                                .map(|target| (audio_target_key(target), application_name(target))),
                        )
                        .collect();
                let chosen = self.choice.key.clone();
                let shown = options
                    .iter()
                    .find(|(key, _)| *key == chosen)
                    .map_or_else(tr::voice::share_game_audio_none, |(_, name)| name.clone());
                let view = cx.entity().downgrade();
                let picker = dropdown("game-audio", tr::voice::share_game_audio_label(), shown)
                    .named_menu(tr::voice::share_game_audio_label(), move |menu, _, _| {
                        options.iter().fold(menu, |menu, (key, name)| {
                            let (view, key) = (view.clone(), key.clone());
                            menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(key == chosen)
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |dialog: &mut GameDialog, cx| {
                                            dialog.choose(key.clone(), cx)
                                        });
                                    }),
                            )
                        })
                    });
                body.child(
                    div()
                        .text_color(muted)
                        .child(tr::voice::share_game_two_steps()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr::voice::share_game_audio_label()),
                        )
                        .child(picker)
                        .when(targets.is_empty(), |field| {
                            field.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tr::voice::share_game_audio_nobody()),
                            )
                        }),
                )
                .child(
                    Button::new("game-share")
                        .primary()
                        .large()
                        .label(tr::voice::share_game_choose_window())
                        .loading(self.starting)
                        .disabled(self.starting)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.share(window, cx))),
                )
            }
            None if nothing => {
                body.child(div().text_color(muted).child(tr::voice::share_game_none()))
            }
            None => body,
        };
        let starting = self.starting;
        let rows = pictures.into_iter().enumerate().map(|(at, option)| {
            let name = match option.name {
                OptionName::Target(name) => name,
                OptionName::TestPattern => tr::voice::share_game_test_pattern(),
            };
            let choice = option.choice;
            Button::new(("game-picture", at))
                .ghost()
                .w_full()
                .justify_start()
                .label(name)
                .disabled(starting)
                .on_click(cx.listener(move |dialog, _, window, cx| {
                    dialog.capture(choice.clone(), window, cx)
                }))
        });
        let rows: Vec<Button> = rows.collect();
        let body = body
            .when(!rows.is_empty(), |body| {
                body.child(
                    v_flex()
                        .id("game-pictures")
                        .role(Role::List)
                        .aria_label(tr::voice::share_game_heading())
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .p_1()
                        .gap_0p5()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows),
                )
            })
            .children(
                unavailable
                    .into_iter()
                    .map(|reason| div().text_xs().text_color(muted).child(reason)),
            )
            .when(window_audio, |body| {
                body.child(
                    Checkbox::new("game-picture-audio")
                        .label(tr::voice::share_game_audio())
                        .checked(self.with_audio)
                        .on_click(cx.listener(|dialog, checked: &bool, _, cx| {
                            dialog.with_audio = *checked;
                            cx.notify();
                        })),
                )
            })
            .when(silent, |body| {
                body.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr::voice::share_game_no_audio()),
                )
            });
        body.children(self.error.clone().map(|error| {
            div()
                .id("game-error")
                .role(Role::Alert)
                .aria_label(error.clone())
                .text_color(danger)
                .child(error)
                .test_support()
        }))
    }
}
