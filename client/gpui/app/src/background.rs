//! Running without the window (`client/docs/architecture/background-and-tray.md`): the desktop
//! app keeps running with its window hidden, so messages, notifications, and calls still reach
//! the reader. The window is hidden, never closed, so everything drawn in it, its event streams,
//! and any call go on as they were (`Window::set_shown`, which the `gpui` fork adds).
//!
//! What only the desktop shell can do, it gives as a [`Shell`]: keeping `background.json`, the
//! tray icon and its menu, where the app stays while its window is closed (the tray, or macOS's
//! Dock), and opening at sign-in. The rest is decided here, for every shell alike: whether a close
//! hides the window or closes it, the first hide's notice, asking before a close or a quit (the
//! app's own, or the system's) that would stop messages still sending, what the tray shows (its words in the reader's language, whether the
//! window is shown, and the call under any account), and what its menu does. A build without a
//! shell (the web, the phones, the drivers that install none) closes as it always did.

use crate::home::Home;
use aspen_client_core::i18n::{self, Direction, tr};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use std::rc::Rc;

/// What this install keeps in `background.json`, the desktop shell's to read and write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    /// Whether closing the window hides it in the tray: until the reader turns it off.
    pub hide_on_close: bool,
    /// Whether the reader has been told, the first time the window hid, where the app went.
    pub told: bool,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            hide_on_close: true,
            told: false,
        }
    }
}

/// Where the app stays while its window is closed, so that it keeps running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeper {
    /// A tray icon: closing the window hides it there while the reader keeps the app running
    /// (`Kept::hide_on_close`), the first time saying where it went, and the tray's menu quits.
    Tray,
    /// macOS's Dock, which keeps every app that runs: closing the window always hides it, as a
    /// Mac app's window closes without quitting, the Dock's icon brings it back, and the app menu
    /// quits. Nothing is told, and there is no choice to offer.
    Dock,
}

/// What the desktop shell does for running in the background.
pub trait Shell {
    /// What this install keeps, read once and then as last kept.
    fn kept(&self) -> Kept;
    fn keep(&self, kept: Kept);
    /// Where this platform keeps the app while its window is closed; `None` where it keeps it
    /// nowhere, and closing the window ends the app.
    fn keeper(&self) -> Option<Keeper>;
    /// Shows the tray as `tray` says, making its icon the first time.
    fn show_tray(&self, tray: &Tray);
    /// Whether the app opens, hidden, when the reader signs in to the computer, read back from
    /// where the system keeps that; `None` where this build does not offer it.
    fn opens_at_login(&self) -> Option<bool>;
    fn set_opens_at_login(&self, open: bool) -> Result<(), String>;
}

/// What the tray shows: its menu, and its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tray {
    pub tooltip: String,
    /// Whether the menu and tooltip read right to left, as the language shown does.
    pub right_to_left: bool,
    pub items: Vec<TrayItem>,
}

/// An item of the tray's menu, in the order shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayItem {
    /// Show Aspen or Hide Aspen, by whether the window is shown.
    ShowOrHide(String),
    /// Mute microphone, during a call: ticked while muted, and greyed out where the reader
    /// cannot unmute.
    Mute {
        label: String,
        muted: bool,
        enabled: bool,
    },
    Quit(String),
    Separator,
}

impl TrayItem {
    /// What choosing it does; `None` for a separator.
    pub fn action(&self) -> Option<TrayAction> {
        match self {
            TrayItem::ShowOrHide(_) => Some(TrayAction::ShowOrHide),
            TrayItem::Mute { .. } => Some(TrayAction::ToggleMute),
            TrayItem::Quit(_) => Some(TrayAction::Quit),
            TrayItem::Separator => None,
        }
    }
}

/// What the tray asks of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    /// The icon was clicked: the window comes to the front.
    Activate,
    ShowOrHide,
    ToggleMute,
    Quit,
}

/// The call the tray's menu mutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayCall {
    pub muted: bool,
    /// As the call bar's button: a moderator's mute stands, and a listener has no microphone.
    pub can_mute: bool,
}

/// The tray for a window `shown` or hidden, during `call` or none, in the language shown.
pub fn tray(shown: bool, call: Option<TrayCall>) -> Tray {
    let mut items = vec![TrayItem::ShowOrHide(if shown {
        tr::desktop_background::hide()
    } else {
        tr::desktop_background::show()
    })];
    if let Some(call) = call {
        items.push(TrayItem::Separator);
        items.push(TrayItem::Mute {
            label: tr::desktop_background::mute(),
            muted: call.muted,
            enabled: call.can_mute,
        });
    }
    items.push(TrayItem::Separator);
    items.push(TrayItem::Quit(tr::desktop_background::quit()));
    Tray {
        tooltip: tr::desktop_background::tooltip(),
        right_to_left: i18n::shown().direction == Direction::RightToLeft,
        items,
    }
}

/// The shell, and what the app tracks of the window for it.
struct Background {
    shell: Rc<dyn Shell>,
    /// Whether the window is shown, as this module last showed or hid it.
    shown: bool,
    /// Set once the app is on its way out (the tray's Quit, or a close that does not hide), after
    /// which a close closes; a close the reader refuses at the sending guard clears it.
    quitting: bool,
    /// Whether the reader is being asked before leaving, whose answer also answers the system's
    /// request to quit made meanwhile.
    asking: bool,
    /// Whether a quit the system asked for waits for the reader's answer (`App::on_should_quit`).
    held_quit: bool,
    /// Every account's home, whose uploads the sending guard asks after and whose call the tray
    /// mutes.
    homes: Vec<WeakEntity<Home>>,
    /// The tray as last shown, so it is given again only when it changes.
    tray: Option<Tray>,
    /// Whether a refresh of the tray waits to run.
    refreshing: bool,
}

impl Global for Background {}

/// Gives the app the desktop shell's side of running in the background; called as the app
/// opens, before its window.
pub fn install(shell: Rc<dyn Shell>, cx: &mut App) {
    cx.set_global(Background {
        shell,
        shown: true,
        quitting: false,
        asking: false,
        held_quit: false,
        homes: Vec::new(),
        tray: None,
        refreshing: false,
    });
    cx.on_should_quit(quit_requested);
}

/// Starts following `window`, the app's one window: whether it opened shown, and its close
/// requests, which [`close_requested`] answers. Shows the tray.
pub fn attach(window: &mut Window, cx: &mut App) {
    if !cx.has_global::<Background>() {
        return;
    }
    cx.global_mut::<Background>().shown = window.is_shown();
    window.on_window_should_close(cx, close_requested);
    refresh(cx);
}

/// Follows `home`'s account: its uploads for the sending guard, and its call for the tray,
/// until it is gone.
pub(crate) fn follow(home: &Entity<Home>, cx: &mut App) {
    if !cx.has_global::<Background>() {
        return;
    }
    cx.global_mut::<Background>().homes.push(home.downgrade());
    cx.observe_release(home, |_, cx| refresh(cx)).detach();
    refresh(cx);
}

/// Answers a request to close `window` (the system's, or the title bar's X): `false` to keep it.
/// Unless the app is quitting, the window hides instead where the platform can hide it: in the
/// Dock always, and in the tray while the reader keeps the app running, the first time saying
/// so. Otherwise it closes, once the sending guard allows.
pub fn close_requested(window: &mut Window, cx: &mut App) -> bool {
    let Some(background) = cx.try_global::<Background>() else {
        return true;
    };
    let keeper = background.shell.keeper();
    let hides = !background.quitting
        && match keeper {
            Some(Keeper::Tray) => background.shell.kept().hide_on_close,
            Some(Keeper::Dock) => true,
            None => false,
        };
    if hides && hide(window, cx) {
        if keeper == Some(Keeper::Tray) {
            tell_hidden(cx);
        }
        return false;
    }
    // A close that does not hide ends the app, as quitting does.
    cx.global_mut::<Background>().quitting = true;
    if !sending(cx) {
        return true;
    }
    ask_before_leaving(Leaving::Close, window, cx);
    false
}

/// Does what the tray asks.
pub fn act(action: TrayAction, window: &mut Window, cx: &mut App) {
    match action {
        TrayAction::Activate => reveal(window, cx),
        TrayAction::ShowOrHide => {
            if cx
                .try_global::<Background>()
                .is_some_and(|background| background.shown)
            {
                hide(window, cx);
            } else {
                reveal(window, cx);
            }
        }
        TrayAction::ToggleMute => toggle_mute(cx),
        TrayAction::Quit => quit(window, cx),
    }
}

/// Shows the window, if hidden, and brings it to the front: from the tray, the Dock, a second
/// launch, or a link the system hands the app.
pub fn reveal(window: &mut Window, cx: &mut App) {
    if window.set_shown(true, cx) && cx.has_global::<Background>() {
        cx.global_mut::<Background>().shown = true;
        refresh(cx);
    }
    window.activate_window();
}

/// Hides the window; answers whether the platform could.
fn hide(window: &mut Window, cx: &mut App) -> bool {
    if !window.set_shown(false, cx) {
        return false;
    }
    if cx.has_global::<Background>() {
        cx.global_mut::<Background>().shown = false;
        refresh(cx);
    }
    true
}

/// Quits the app, once the sending guard allows: the tray's Quit, and the app menu's.
pub fn quit(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Background>() {
        cx.global_mut::<Background>().quitting = true;
    }
    if !sending(cx) {
        cx.quit();
        return;
    }
    // The question is asked in the window, so it is shown to ask it.
    reveal(window, cx);
    ask_before_leaving(Leaving::Quit, window, cx);
}

/// Quits the app at once, asking nothing even while messages still send: the system's SIGTERM on
/// Linux and macOS, which the session's end and a shutdown send and which waits for no answer.
pub fn terminated(cx: &mut App) {
    if cx.has_global::<Background>() {
        cx.global_mut::<Background>().quitting = true;
    }
    cx.quit();
}

/// Answers the system asking the app to quit (macOS's Quit from the Dock, logging out, shutting
/// down): quitting at once unless messages still send, when the window is shown to ask, as the app
/// menu's Quit asks, and the quit is held until the reader answers.
fn quit_requested(cx: &mut App) -> bool {
    let Some(background) = cx.try_global::<Background>() else {
        return true;
    };
    if background.asking {
        cx.global_mut::<Background>().held_quit = true;
        return false;
    }
    if !sending(cx) {
        return true;
    }
    let Some(window) = cx.windows().into_iter().next() else {
        return true;
    };
    let asked = window.update(cx, |_, window, cx| {
        cx.global_mut::<Background>().quitting = true;
        reveal(window, cx);
        ask_before_leaving(Leaving::Quit, window, cx);
    });
    if asked.is_err() {
        return true;
    }
    cx.global_mut::<Background>().held_quit = true;
    false
}

/// What the reader is asked about before.
#[derive(Clone, Copy)]
enum Leaving {
    Close,
    Quit,
}

/// Whether a message an account sent still waits for files this process is uploading, which
/// closing the app would stop (`sending-while-uploading.md`).
fn sending(cx: &App) -> bool {
    cx.try_global::<Background>().is_some_and(|background| {
        background
            .homes
            .iter()
            .filter_map(WeakEntity::upgrade)
            .any(|home| {
                home.read(cx)
                    .every_sync()
                    .iter()
                    .any(|sync| sync.uploads_sending())
            })
    })
}

/// What [`ask_before_leaving`]'s dialog is called where it is broken on purpose.
#[cfg(debug_assertions)]
const QUESTION: &str = "the question before leaving";

/// Asks whether to leave while messages are still sending, as the Electron app's sending guard
/// does: leaving goes on, and staying ends the quit, so the next close hides again.
fn ask_before_leaving(leaving: Leaving, window: &mut Window, cx: &mut App) {
    if cx.has_global::<Background>() {
        cx.global_mut::<Background>().asking = true;
    }
    window.open_alert_dialog(cx, move |dialog, _, _| {
        #[cfg(debug_assertions)]
        crate::contained::breaking::built(QUESTION);
        dialog
            .confirm()
            .title(tr::pending::leave_question())
            .description(tr::pending::leave_detail())
            .ok_text(tr::pending::leave_quit())
            .cancel_text(tr::pending::leave_stay())
            .on_ok(move |_, window, cx| {
                let held_quit = cx.has_global::<Background>() && {
                    let background = cx.global_mut::<Background>();
                    background.asking = false;
                    std::mem::take(&mut background.held_quit)
                };
                match leaving {
                    Leaving::Close => {
                        window.remove_window();
                        // Leaving answers the system's quit too, which closing does not end.
                        if held_quit {
                            cx.quit();
                        }
                    }
                    Leaving::Quit => cx.quit(),
                }
                true
            })
            .on_cancel(|_, _, cx| {
                stay(cx);
                true
            })
            // Closed with no answer, by failing to draw, it would leave every later quit held.
            .on_close(|_, _, cx| {
                if cx
                    .try_global::<Background>()
                    .is_some_and(|background| background.asking)
                {
                    stay(cx);
                }
            })
    });
}

/// Goes on running, the question [`ask_before_leaving`] asked being over.
fn stay(cx: &mut App) {
    if cx.has_global::<Background>() {
        let background = cx.global_mut::<Background>();
        background.quitting = false;
        background.asking = false;
        background.held_quit = false;
    }
    // A quit the system asked for, held for this answer, ends.
    cx.cancel_quit();
}

/// Says where the app went, the first time the window hides in its place.
fn tell_hidden(cx: &mut App) {
    let shell = cx.global::<Background>().shell.clone();
    let kept = shell.kept();
    if kept.told {
        return;
    }
    cx.show_system_notification(SystemNotification {
        tag: "aspen-hidden".into(),
        title: tr::desktop_background::hidden_title().into(),
        body: tr::desktop_background::hidden_body().into(),
        actions: Vec::new(),
    });
    shell.keep(Kept { told: true, ..kept });
}

/// The call under any account, on any deployment, which the tray's menu mutes.
#[cfg(calls)]
fn call(cx: &App) -> Option<(Entity<crate::calls::live::Calls>, TrayCall)> {
    use voice_client::state::CallStatus;
    let background = cx.try_global::<Background>()?;
    background
        .homes
        .iter()
        .filter_map(WeakEntity::upgrade)
        .flat_map(|home| home.read(cx).every_calls())
        .find_map(|calls| {
            let state = calls.read(cx).state();
            let in_call = match state.status {
                CallStatus::Joining
                | CallStatus::Connected
                | CallStatus::Rejoining
                | CallStatus::Failed => true,
                CallStatus::Idle => false,
            };
            let tray = TrayCall {
                muted: state.muted,
                can_mute: !state.server_muted
                    && (state.grants.speak || !crate::calls::live::connected(state.status)),
            };
            in_call.then(|| (calls.clone(), tray))
        })
}

#[cfg(not(calls))]
fn call(_: &App) -> Option<((), TrayCall)> {
    None
}

/// Mutes or unmutes the call under any account, as the call bar's button does; the call's next
/// state ticks the tray's item.
fn toggle_mute(cx: &mut App) {
    #[cfg(calls)]
    if let Some((calls, tray)) = call(cx)
        && tray.can_mute
    {
        calls.read(cx).set_muted(!tray.muted);
    }
    #[cfg(not(calls))]
    let _ = cx;
}

/// Gives the tray what it shows now, once whatever is being updated has finished: the window
/// shown or hidden, a call starting, changing, or ending, an account going, or the language
/// changing.
pub(crate) fn refresh(cx: &mut App) {
    if !cx.has_global::<Background>() {
        return;
    }
    if std::mem::replace(&mut cx.global_mut::<Background>().refreshing, true) {
        return;
    }
    // Deferred, since the home whose call changed may be the one being updated.
    cx.defer(|cx| {
        let call = call(cx).map(|(_, call)| call);
        let background = cx.global_mut::<Background>();
        background.refreshing = false;
        background.homes.retain(|home| home.upgrade().is_some());
        let tray = tray(background.shown, call);
        if background.tray.as_ref() != Some(&tray) {
            background.shell.show_tray(&tray);
            background.tray = Some(tray);
        }
    });
}

/// Which of the Desktop app section's choices this build's shell offers, for the settings search
/// to find just those.
pub(crate) fn offered(cx: &App) -> crate::settings_search::index::Desktop {
    let Some(background) = cx.try_global::<Background>() else {
        return crate::settings_search::index::Desktop::default();
    };
    crate::settings_search::index::Desktop {
        hide_on_close: background.shell.keeper() == Some(Keeper::Tray),
        open_at_login: background.shell.opens_at_login().is_some(),
    }
}

/// Settings' Desktop app section (`DesktopSection.tsx`): whether closing the window leaves the
/// app in the tray, and whether it opens, hidden, at sign-in, each where this build offers it,
/// and the section only where it offers either. Each is read back from the shell, so a choice
/// it did not take does not read as made.
pub(crate) fn settings_section(cx: &App) -> Option<AnyElement> {
    use crate::settings::{section, toggle};
    use crate::settings_search::index::Setting;
    let shell = cx.try_global::<Background>()?.shell.clone();
    let hide_on_close = (shell.keeper() == Some(Keeper::Tray)).then(|| shell.kept().hide_on_close);
    let opens_at_login = shell.opens_at_login();
    if hide_on_close.is_none() && opens_at_login.is_none() {
        return None;
    }
    let mut section = section("settings-desktop", tr::desktop_background::settings(), cx);
    if let Some(on) = hide_on_close {
        let hint = if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            format!(
                "{} {}",
                tr::desktop_background::hide_on_close_hint(),
                tr::desktop_background::hide_on_close_no_tray()
            )
        } else {
            tr::desktop_background::hide_on_close_hint()
        };
        let shell = shell.clone();
        section = section.child(toggle(
            "settings-hide-on-close",
            Setting::UserDesktopHideOnClose,
            tr::desktop_background::hide_on_close(),
            hint,
            on,
            move |checked, window, _| {
                shell.keep(Kept {
                    hide_on_close: checked,
                    ..shell.kept()
                });
                window.refresh();
            },
            cx,
        ));
    }
    if let Some(on) = opens_at_login {
        let hint = if cfg!(target_os = "macos") {
            tr::desktop_background::open_at_login_hint_mac()
        } else {
            tr::desktop_background::open_at_login_hint()
        };
        section = section.child(toggle(
            "settings-open-at-login",
            Setting::UserDesktopOpenAtLogin,
            tr::desktop_background::open_at_login(),
            hint,
            on,
            move |checked, window, _| {
                if let Err(error) = shell.set_opens_at_login(checked) {
                    log::error!("opening at sign-in could not be changed: {error}");
                }
                window.refresh();
            },
            cx,
        ));
    }
    Some(section.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{Background, Keeper, Kept, Shell, Tray, close_requested, install, offered};
    use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, div};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Fixed {
        keeper: Option<Keeper>,
        kept: Cell<Kept>,
    }

    impl Shell for Fixed {
        fn kept(&self) -> Kept {
            self.kept.get()
        }

        fn keep(&self, kept: Kept) {
            self.kept.set(kept);
        }

        fn keeper(&self) -> Option<Keeper> {
            self.keeper
        }

        fn show_tray(&self, _: &Tray) {}

        fn opens_at_login(&self) -> Option<bool> {
            None
        }

        fn set_opens_at_login(&self, _: bool) -> Result<(), String> {
            Err("not offered".to_owned())
        }
    }

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// What one close request did.
    #[derive(Debug, PartialEq, Eq)]
    struct Closed {
        closes: bool,
        shown: bool,
        told: usize,
        kept: Kept,
    }

    fn close(keeper: Option<Keeper>, kept: Kept, cx: &mut TestAppContext) -> Closed {
        let shell = Rc::new(Fixed {
            keeper,
            kept: Cell::new(kept),
        });
        cx.update(|cx| {
            // The test platform shows notifications only for an app that names itself.
            cx.set_app_identity("com.aspen_chat.client.gpui", "Aspen GPUI");
            install(shell.clone(), cx);
        });
        let window = cx.add_window(|_, _| Empty);
        let (closes, shown) = window
            .update(cx, |_, window, cx| {
                (close_requested(window, cx), window.is_shown())
            })
            .unwrap();
        cx.run_until_parked();
        Closed {
            closes,
            shown,
            told: cx.shown_system_notifications().len(),
            kept: shell.kept.get(),
        }
    }

    const TOLD: Kept = Kept {
        hide_on_close: true,
        told: true,
    };
    const UNTOLD: Kept = Kept {
        hide_on_close: true,
        told: false,
    };
    const CLOSING: Kept = Kept {
        hide_on_close: false,
        told: false,
    };

    /// In the Dock, closing hides the window whatever `background.json` says and tells nothing,
    /// as a Mac app's window closes without quitting it.
    #[gpui_kit::test]
    fn the_dock_keeps_the_app_on_every_close_and_says_nothing(cx: &mut TestAppContext) {
        for kept in [UNTOLD, CLOSING] {
            assert_eq!(
                close(Some(Keeper::Dock), kept, cx),
                Closed {
                    closes: false,
                    shown: false,
                    told: 0,
                    kept,
                }
            );
        }
        cx.update(|cx| assert!(!offered(cx).hide_on_close));
    }

    /// In the tray, closing hides the window while the reader keeps the app running, saying so
    /// the first time; with it off, and where nothing keeps the app, the window closes.
    #[gpui_kit::test]
    fn the_tray_keeps_the_app_while_the_reader_chooses_it(cx: &mut TestAppContext) {
        assert_eq!(
            close(Some(Keeper::Tray), UNTOLD, cx),
            Closed {
                closes: false,
                shown: false,
                told: 1,
                kept: TOLD,
            }
        );
        cx.update(|cx| assert!(offered(cx).hide_on_close));
        assert_eq!(
            close(Some(Keeper::Tray), TOLD, cx),
            Closed {
                closes: false,
                shown: false,
                told: 1,
                kept: TOLD,
            }
        );
        for keeper in [Some(Keeper::Tray), None] {
            assert_eq!(
                close(keeper, CLOSING, cx),
                Closed {
                    closes: true,
                    shown: true,
                    told: 1,
                    kept: CLOSING,
                }
            );
        }
    }

    /// The system's request to quit (the Dock's Quit, logging out) quits at once while nothing
    /// sends, and while the reader is being asked before leaving it waits for their answer (the
    /// question itself, and the answer, are the `background` driver's).
    #[gpui_kit::test]
    fn the_system_quit_waits_for_the_question_open(cx: &mut TestAppContext) {
        let shell = Rc::new(Fixed {
            keeper: Some(Keeper::Dock),
            kept: Cell::new(UNTOLD),
        });
        cx.update(|cx| install(shell, cx));
        cx.add_window(|_, _| Empty);
        cx.run_until_parked();
        assert!(cx.simulate_quit_request(), "nothing sends, so it quits");
        assert!(!cx.quit_is_held());
        cx.update(|cx| cx.global_mut::<Background>().asking = true);
        assert!(!cx.simulate_quit_request(), "the question open holds it");
        assert!(cx.quit_is_held());
        cx.update(|cx| assert!(cx.global::<Background>().held_quit));
    }

    /// The question closed by failing to draw, with no answer, holds no quit after it.
    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn a_question_that_fails_to_draw_lets_the_app_quit_later(cx: &mut TestAppContext) {
        use super::{Leaving, QUESTION, ask_before_leaving};
        use crate::contained::breaking::{self, Step};
        use gpui_kit::AppContext as _;
        use gpui_kit::component::{Root, WindowExt as _};

        let shell = Rc::new(Fixed {
            keeper: Some(Keeper::Dock),
            kept: Cell::new(UNTOLD),
        });
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(shell, cx);
        });
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| Empty);
            Root::new(view, window, cx)
        });
        let has_question = |cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| window.has_active_dialog(cx))
                .unwrap()
        };
        window
            .update(cx, |_, window, cx| {
                ask_before_leaving(Leaving::Quit, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert!(has_question(cx));
        assert!(!cx.simulate_quit_request(), "the question open holds it");

        breaking::set(Some((QUESTION, Step::Build)));
        window.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();
        breaking::set(None);
        assert!(!has_question(cx));
        assert!(!cx.quit_is_held());
        assert!(cx.simulate_quit_request(), "nothing holds a later one");
    }
}
