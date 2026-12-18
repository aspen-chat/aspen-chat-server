//! Sharing a game (`GameCaptureDialog.tsx`), as the Linux desktop shares one: the picture is
//! picked in the portal's own picker, which only the app owning a window can raise and which
//! says nothing of the application behind the window picked, so the sound is picked here first,
//! from the applications the capture helper hears playing (`capture`). The list is read again
//! every `AUDIO_REFRESH` while the dialog is open, so one that starts or stops playing meanwhile
//! appears or goes, and the choice follows it as `AudioChoice` decides. The dialog's button
//! opens the portal's picker; it closes once the share started, and shows the helper's reason
//! when the sound could not start. A share the call could not make is said under the call bar
//! instead, and a declined picker says nothing.
//!
//! Where the helper captures a game's picture too (Windows and macOS, through libobs) the
//! Electron shell lists windows or applications instead. This app shares a game on macOS as here,
//! its picture from ScreenCaptureKit's picker.

use super::capture::{self, Helper};
use super::live::{Calls, GameSound};
use crate::dialogs::{self, Enter};
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use aspen_client_core::game_capture::{
    AUDIO_REFRESH, ApplicationLabel, AudioChoice, AudioTarget, Catalogue, NO_AUDIO,
    audio_target_key,
};
use aspen_client_core::i18n::tr;
use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, v_flex,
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
            let first = helper.kinds().await;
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
                let Ok(catalogue) = helper.kinds().await else {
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
            return body.child(
                div()
                    .id("game-loading")
                    .role(Role::Status)
                    .aria_label(tr::voice::share_game_loading())
                    .text_color(muted)
                    .child(tr::voice::share_game_loading())
                    .test_support(),
            );
        };
        let nothing = catalogue.kinds.is_empty() && catalogue.application_audio.is_none();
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
                let picker = Button::new("game-audio")
                    .outline()
                    .label(shown)
                    .icon(KitIcon::new(Icon::CaretDown).xsmall())
                    .accessibility_label(tr::voice::share_game_audio_label())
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
                        .label(tr::voice::share_game_choose_window())
                        .disabled(self.starting)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.share(window, cx))),
                )
            }
            None if nothing => {
                body.child(div().text_color(muted).child(tr::voice::share_game_none()))
            }
            None => body,
        };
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
