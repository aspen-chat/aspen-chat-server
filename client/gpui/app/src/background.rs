//! Running without the window (`client/docs/architecture/background-and-tray.md`): the desktop
//! app keeps running with its window hidden, so messages, notifications, and calls still reach
//! the reader. The window is hidden, never closed, so everything drawn in it, its event streams,
//! and any call go on as they were (`Window::set_shown`, which the `gpui` fork adds).
//!
//! What only the desktop shell can do, it gives as a [`Shell`]: keeping `background.json`, the
//! tray icon and its menu, and opening at sign-in. The rest is decided here, for every shell
//! alike: whether a close hides the window or closes it, the first hide's notice, asking before
//! a close that would stop messages still sending, what the tray shows (its words in the reader's
//! language, whether the window is shown, and the call under any account), and what its menu
//! does. A build without a shell (the web, the phones, the drivers that install none) closes
//! as it always did.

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

/// What the desktop shell does for running in the background.
pub trait Shell {
    /// What this install keeps, read once and then as last kept.
    fn kept(&self) -> Kept;
    fn keep(&self, kept: Kept);
    /// Whether this platform keeps the app in a tray, so that closing the window may hide it
    /// there. macOS keeps it in the Dock instead.
    fn has_tray(&self) -> bool;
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
        homes: Vec::new(),
        tray: None,
        refreshing: false,
    });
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
/// While the reader keeps the app running and it is not quitting, the window hides instead
/// where the platform can hide it, the first time saying so; otherwise it closes, once the
/// sending guard allows.
pub fn close_requested(window: &mut Window, cx: &mut App) -> bool {
    let Some(background) = cx.try_global::<Background>() else {
        return true;
    };
    let hides = !background.quitting
        && background.shell.has_tray()
        && background.shell.kept().hide_on_close;
    if hides && hide(window, cx) {
        tell_hidden(cx);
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

/// Shows the window, if hidden, and brings it to the front: from the tray, a second launch, or
/// a link the system hands the app.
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

/// Quits the app, once the sending guard allows: the tray's Quit.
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

/// Asks whether to leave while messages are still sending, as the Electron app's sending guard
/// does: leaving goes on, and staying ends the quit, so the next close hides again.
fn ask_before_leaving(leaving: Leaving, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        dialog
            .confirm()
            .title(tr::pending::leave_question())
            .description(tr::pending::leave_detail())
            .ok_text(tr::pending::leave_quit())
            .cancel_text(tr::pending::leave_stay())
            .on_ok(move |_, window, cx| {
                match leaving {
                    Leaving::Close => window.remove_window(),
                    Leaving::Quit => cx.quit(),
                }
                true
            })
            .on_cancel(|_, _, cx| {
                if cx.has_global::<Background>() {
                    cx.global_mut::<Background>().quitting = false;
                }
                true
            })
    });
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
        hide_on_close: background.shell.has_tray(),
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
    let hide_on_close = shell.has_tray().then(|| shell.kept().hide_on_close);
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
