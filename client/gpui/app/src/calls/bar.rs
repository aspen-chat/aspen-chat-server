//! The call the user is in, above their user bar (`CallBar.tsx`): where it stands and where it
//! is, which opens its channel, and its buttons: mute, deafen, the camera and share while the
//! call lets the user send them (share a menu of the screen or a game where the capture helper
//! can capture one), the call's files where the call's screen does not show them
//! (`files::button`), and leave, filled in the danger colour, which also puts a failed join
//! away. A build that draws no video offers no camera (`Capabilities::video`).
//! Mute is a mark instead while a moderator has muted the user, or while the call lets them only
//! listen. Under the buttons, a mute or deafen the voice server refused, and why the microphone,
//! the camera, or the screen is not sent, each until it is dismissed.

use super::devices::{self, Kind};
use super::live::{
    self, Calls, CameraFailure, ShareFailure, ShareOffer, Sharing, Unsent, UnsentSource,
};
use crate::icons::Icon;
use crate::layout::{IconButton as _, in_grid, toned, touch_only};
#[cfg(native_media)]
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use crate::tip::Tip as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::sync::Sync;
use aspen_wire::ChannelId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
#[cfg(native_media)]
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use voice_client::state::{CallStatus, ErrorKind};

/// How large the icon of a call bar button is drawn.
const CONTROL_ICON: f32 = 24.;

/// Opens a channel's screen, as the call bar's place does.
pub type OpenChannel = Rc<dyn Fn(ChannelId, &mut Window, &mut App)>;

/// The call bar, or `None` while the user is in no call and no join has failed.
pub fn bar(
    calls: &Entity<Calls>,
    sync: &Sync,
    open: OpenChannel,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = cx.tokens();
    let held = calls.read(cx);
    let state = held.state();
    let (status, detail) = match (held.unavailable(), held.channel()) {
        (Some(reason), _) => (tr::voice::failed(), Some(reason.to_owned())),
        (None, None) => return None,
        (None, Some(channel)) => {
            let status = match state.status {
                CallStatus::Connected => tr::voice::connected(),
                CallStatus::Rejoining => tr::voice::rejoining(),
                CallStatus::Failed => match state.error_kind {
                    Some(ErrorKind::Microphone) => tr::voice::microphone_failed(),
                    Some(
                        ErrorKind::Offer
                        | ErrorKind::Server
                        | ErrorKind::Refused
                        | ErrorKind::Device,
                    )
                    | None => tr::voice::failed(),
                },
                CallStatus::Joining | CallStatus::Idle => tr::voice::joining(),
            };
            let detail = match (&state.status, &state.error) {
                (CallStatus::Failed, Some(error)) => Some(match state.error_kind {
                    Some(ErrorKind::Refused) => state.retry_after_seconds.map_or_else(
                        || error.clone(),
                        |wait| tr::voice::too_fast(i18n::seconds(wait)),
                    ),
                    Some(ErrorKind::Microphone) => {
                        held.microphone_refusal().unwrap_or_else(|| error.clone())
                    }
                    Some(ErrorKind::Offer | ErrorKind::Server | ErrorKind::Device) | None => {
                        error.clone()
                    }
                }),
                (CallStatus::Failed, None)
                | (
                    CallStatus::Idle
                    | CallStatus::Joining
                    | CallStatus::Connected
                    | CallStatus::Rejoining,
                    _,
                ) => {
                    // A DM is named by its people, as its header names it.
                    let store = sync.store();
                    store.channel(channel).map(|held| {
                        if aspen_client_core::notify_rules::is_dm(held) {
                            aspen_client_core::dms::dm_title_of(&store, held)
                        } else {
                            held.name.clone()
                        }
                    })
                }
            };
            (status, detail)
        }
    };
    let connected = live::connected(state.status) && held.unavailable().is_none();
    let told_why = held.unavailable().is_some()
        || match state.status {
            CallStatus::Failed => true,
            CallStatus::Idle
            | CallStatus::Joining
            | CallStatus::Connected
            | CallStatus::Rejoining => false,
        };
    let channel = held.channel();
    // Named by what it reads, as a link is by its text.
    let place_label = match &detail {
        Some(detail) => format!("{status} {detail}"),
        None => status.clone(),
    };
    let place = v_flex()
        .id("call-place")
        .min_w_0()
        .when_some(channel, |place, channel| {
            place
                .cursor_pointer()
                .role(Role::Link)
                .aria_label(place_label)
                // A stop of its own, where Enter presses it as a click does.
                .tab_index(0)
                .rounded_md()
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|style| style.border_color(tokens.accent))
                .on_click(move |_, window, cx| open(channel, window, cx))
        })
        .child(
            div()
                .id("call-status")
                .truncate()
                .text_base()
                .font_weight(FontWeight::MEDIUM)
                .when(connected, |line| line.text_color(tokens.online))
                .role(Role::Status)
                .aria_label(status.clone())
                .child(status)
                .test_support(),
        )
        .children(detail.map(|detail| {
            // A channel's name is cut short where it must be, and why a join failed is read whole.
            div()
                .when(!told_why, |line| line.truncate())
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(detail)
        }));
    let refused = state.state_refused.clone().filter(|_| connected);
    let problems = connected
        .then(|| {
            let Unsent {
                microphone,
                camera,
                share,
            } = held.unsent();
            let camera = camera.map(|failure| match failure {
                CameraFailure::None => tr::voice::camera_none(),
                #[cfg(target_family = "wasm")]
                CameraFailure::Denied => tr::voice::camera_denied(),
                CameraFailure::Failed => tr::voice::camera_failed(),
                CameraFailure::Unsent => tr::voice::camera_unsent(),
            });
            [
                (
                    "call-microphone-problem",
                    UnsentSource::Microphone,
                    microphone.then(|| {
                        held.microphone_refusal()
                            .unwrap_or_else(tr::voice::microphone_unsent)
                    }),
                ),
                ("call-camera-problem", UnsentSource::Camera, camera),
                (
                    "call-share-problem",
                    UnsentSource::Screen,
                    share.map(share_failure_text),
                ),
            ]
        })
        .into_iter()
        .flatten()
        .filter_map(|(id, source, text)| {
            let calls = calls.clone();
            Some(problem(
                id,
                text?,
                move |cx| {
                    calls.update(cx, |calls, cx| calls.dismiss_unsent(source, cx));
                },
                cx,
            ))
        })
        .collect::<Vec<_>>();
    Some(
        v_flex()
            .id("call-bar")
            .test_support()
            .role(Role::Region)
            .aria_label(tr::voice::call_bar_label())
            .flex_none()
            .gap_3()
            .px_3()
            .py_4()
            .border_t_1()
            .border_color(tokens.line)
            .child(place)
            .child(controls(calls, sync, window, cx))
            .children(refused.map(|refusal| {
                let text = match refusal.retry_after_seconds {
                    Some(wait) => tr::voice::state_refused_wait(i18n::seconds(wait)),
                    None => tr::voice::state_refused(),
                };
                let calls = calls.clone();
                problem(
                    "call-refusal",
                    text,
                    move |cx| calls.read(cx).clear_state_refusal(),
                    cx,
                )
            }))
            .children(problems)
            .into_any_element(),
    )
}

fn share_failure_text(failure: ShareFailure) -> String {
    match failure {
        ShareFailure::Unsupported => tr::voice::share_unsupported(),
        ShareFailure::Failed => tr::voice::share_failed(),
        ShareFailure::Unsent => tr::voice::share_unsent(),
    }
}

/// Why the user's screen is not shared, on a voice channel's screen under its header while the
/// user is in its call, as under the call bar, until dismissed.
pub(crate) fn share_problem(calls: &Entity<Calls>, cx: &App) -> Option<AnyElement> {
    let held = calls.read(cx);
    if !live::connected(held.state().status) {
        return None;
    }
    let text = share_failure_text(held.share_failure()?);
    let calls = calls.clone();
    Some(problem(
        "voice-share-problem",
        text,
        move |cx| {
            calls.update(cx, |calls, cx| {
                calls.dismiss_unsent(UnsentSource::Screen, cx)
            })
        },
        cx,
    ))
}

/// The share control as a labelled button in a voice channel's header while the user is in its
/// call and may share (`ShareControl`'s `panel`).
pub(crate) fn share_button(calls: &Entity<Calls>, cx: &App) -> Option<AnyElement> {
    let held = calls.read(cx);
    let state = held.state();
    let connected = live::connected(state.status) && held.unavailable().is_none();
    if !connected || !state.grants.share_screen {
        return None;
    }
    let tokens = cx.tokens();
    let button = Button::new("voice-share")
        .small()
        .icon(Icon::Screencast.sized(18.));
    share_control(button, calls, held, |button, label, sharing| {
        match sharing {
            Sharing::No | Sharing::Choosing => button.ghost().text_color(tokens.ink_muted),
            Sharing::Shared => button.custom(toned(
                tokens.danger,
                tokens.danger_soft,
                Hsla::from(tokens.danger_soft).opacity(0.8),
                cx,
            )),
        }
        .label(label)
    })
}

/// The share control, `button` dressed by `dress` with its label for how far the user's share has
/// come: what they may share (`share_offered`, `None` where nothing is offered); a busy one that
/// takes no press while they choose, since neither the desktop portal, through WebRTC, nor a
/// browser lets the app close the picker it opened; and Stop sharing, pressed, while they share.
fn share_control(
    button: Button,
    calls: &Entity<Calls>,
    held: &Calls,
    dress: impl FnOnce(Button, String, Sharing) -> Button,
) -> Option<AnyElement> {
    let sharing = held.sharing();
    match sharing {
        Sharing::No => Some(share_offered(
            button,
            held.share_offer()?,
            calls,
            |button, label| dress(button, label, sharing),
        )),
        Sharing::Choosing => Some(
            dress(button, tr::voice::choosing_share(), sharing)
                .loading(true)
                .disabled(true)
                .into_any_element(),
        ),
        Sharing::Shared => {
            let calls = calls.clone();
            Some(
                dress(button, tr::voice::stop_sharing(), sharing)
                    .toggled(true)
                    .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.stop_share(cx)))
                    .into_any_element(),
            )
        }
    }
}

/// The share control while the user is not sharing (`ShareControl`), `button` dressed by
/// `dress` with its label: Share screen where only the screen can be shared, a disabled Screen
/// share loading… while the capture helper says what it can capture, and else a menu of the
/// screen or a game, whose dialog `game::open` shows.
fn share_offered(
    button: Button,
    offer: ShareOffer,
    calls: &Entity<Calls>,
    dress: impl FnOnce(Button, String) -> Button,
) -> AnyElement {
    let calls = calls.clone();
    match offer {
        ShareOffer::Screen => dress(button, tr::voice::share_screen())
            .on_click(move |_, window, cx| {
                calls.update(cx, |calls, cx| calls.start_share(window, cx))
            })
            .into_any_element(),
        ShareOffer::Listing => dress(button, tr::voice::share_loading())
            .disabled(true)
            .into_any_element(),
        #[cfg(native_media)]
        ShareOffer::Menu => dress(button, tr::voice::share_menu())
            .named_menu(tr::voice::share_menu(), move |menu, _, _| {
                let (screen, game) = (calls.clone(), calls.clone());
                menu.item(PopupMenuItem::new(tr::voice::share_your_screen()).on_click(
                    move |_, window, cx| {
                        screen.update(cx, |calls, cx| calls.start_share(window, cx))
                    },
                ))
                .item(
                    PopupMenuItem::new(tr::voice::share_game())
                        .on_click(move |_, window, cx| super::game::open(&game, window, cx)),
                )
            })
            .into_any_element(),
    }
}

/// Something in the call that did not work, under the buttons, until dismissed.
fn problem(
    id: &'static str,
    text: String,
    dismiss: impl Fn(&mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    h_flex()
        .flex_row_dir(cx)
        .id(id)
        .test_support()
        .role(Role::Status)
        .aria_label(text.clone())
        .gap_2()
        .items_start()
        .text_sm()
        .text_color(tokens.danger)
        .child(KitIcon::new(Icon::WarningCircle).size(px(16.)).flex_none())
        .child(div().flex_1().min_w_0().child(text))
        .child(
            Button::new(SharedString::from(format!("{id}-dismiss")))
                .ghost()
                .around(Icon::X, 14., 0.)
                .accessibility_label(tr::files::dismiss())
                .on_click(move |_, _, cx| dismiss(cx)),
        )
        .into_any_element()
}

/// A button of the call bar, as wide as its share of the row (`callBarShapeClass`).
pub(super) fn bar_button(id: &'static str, icon: Icon) -> Button {
    Button::new(id)
        .icon(icon.sized(CONTROL_ICON))
        .w_full()
        .h(if touch_only() { px(48.) } else { px(40.) })
}

/// Mute, deafen, the camera, share, the files, and leave, each an equal share of its row; mute,
/// deafen, and the camera each with an arrow at their end choosing their device
/// (`devices::arrow`), mute's only while it is a button. A control that does not apply is left
/// out and the next takes its place. On a phone or tablet held upright, too narrow for them all
/// in one row with their arrows, they are two rows of four columns (`CallControls`): what is
/// reached for during the call (mute, deafen, leave) above the rest (the camera, share, the
/// files).
fn controls(calls: &Entity<Calls>, sync: &Sync, window: &Window, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let held = calls.read(cx);
    let state = held.state();
    let (muted, deafened) = (state.muted, state.deafened);
    let connected = live::connected(state.status) && held.unavailable().is_none();
    let listening_only = !state.grants.speak && live::connected(state.status);
    let mute: AnyElement = if state.server_muted {
        mark(
            Icon::MicrophoneSlash,
            tr::voice::server_muted_you(),
            tokens.danger,
        )
    } else if listening_only {
        mark(
            Icon::MicrophoneSlash,
            tr::voice::listening_only(),
            tokens.ink_faint,
        )
    } else {
        let calls = calls.clone();
        let label = if muted {
            tr::voice::unmute()
        } else {
            tr::voice::mute()
        };
        bar_button(
            "call-mute",
            if muted {
                Icon::MicrophoneSlash
            } else {
                Icon::Microphone
            },
        )
        .ghost()
        .when(muted, |button| button.text_color(tokens.danger))
        .accessibility_label(label.clone())
        .tooltip(label)
        .toggled(muted)
        .on_click(move |_, _, cx| calls.read(cx).set_muted(!muted))
        .into_any_element()
    };
    let deafen = {
        let calls = calls.clone();
        let label = if deafened {
            tr::voice::undeafen()
        } else {
            tr::voice::deafen()
        };
        bar_button(
            "call-deafen",
            if deafened {
                Icon::HeadphonesSlash
            } else {
                Icon::Headphones
            },
        )
        .ghost()
        .when(deafened, |button| button.text_color(tokens.danger))
        .accessibility_label(label.clone())
        .tooltip(label)
        .toggled(deafened)
        .on_click(move |_, _, cx| calls.read(cx).set_deafened(!deafened))
        .into_any_element()
    };
    let camera = (connected && state.grants.camera && super::CAPABILITIES.video).then(|| {
        let calls = calls.clone();
        let on = held.camera_on();
        let label = if on {
            tr::voice::camera_off()
        } else {
            tr::voice::camera_on()
        };
        bar_button(
            "call-camera",
            if on {
                Icon::VideoCamera
            } else {
                Icon::VideoCameraSlash
            },
        )
        .ghost()
        .when(on, |button| button.text_color(tokens.accent))
        .when(!on && held.camera_failure().is_some(), |button| {
            button.text_color(tokens.danger)
        })
        .accessibility_label(label.clone())
        .tooltip(label)
        .toggled(on)
        .on_click(move |_, _, cx| {
            calls.update(cx, |calls, cx| {
                if on {
                    calls.stop_camera(cx);
                } else {
                    calls.start_camera(cx);
                }
            });
        })
        .into_any_element()
    });
    let share = (connected && state.grants.share_screen)
        .then(|| {
            let button = bar_button("call-share", Icon::Screencast).ghost();
            share_control(button, calls, held, |button, label, sharing| {
                match sharing {
                    Sharing::No => button,
                    // The kit draws a button's spinner at three quarters of the button's size.
                    Sharing::Choosing => button.with_size(px(CONTROL_ICON / 0.75)),
                    Sharing::Shared => button.text_color(tokens.accent),
                }
                .accessibility_label(label.clone())
                .tooltip(label)
            })
        })
        .flatten();
    let leave = {
        let calls = calls.clone();
        bar_button("call-leave", Icon::PhoneDisconnect)
            .danger()
            .accessibility_label(tr::voice::leave())
            .tooltip(tr::voice::leave())
            .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx)))
            .into_any_element()
    };
    let files = (connected && super::files::on_the_bar(window))
        .then(|| super::files::button(sync, calls, cx))
        .flatten();
    let with_arrow = |control: AnyElement, kind: Option<Kind>| {
        div()
            .flex_1()
            .min_w_0()
            .relative()
            .child(control)
            .children(kind.map(|kind| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .inset_e(px(0.), cx)
                    .flex()
                    .items_center()
                    .child(devices::arrow(kind, sync, calls))
            }))
            .into_any_element()
    };
    // The microphone's choice and volume stay offered while the server mutes the user or they
    // listen only: the choice is theirs, and holds once they may speak.
    let top = [
        with_arrow(mute, Some(Kind::Microphone)),
        with_arrow(deafen, Some(Kind::Speaker)),
    ];
    let bottom: Vec<AnyElement> = camera
        .map(|camera| with_arrow(camera, Some(Kind::Camera)))
        .into_iter()
        .chain(share.map(|share| with_arrow(share, None)))
        .chain(files.map(|files| with_arrow(files, None)))
        .collect();
    let end = with_arrow(leave, None);
    if !touch_only() || crate::layout::medium_width_window(window) {
        return h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .children(top)
            .children(bottom)
            .child(end)
            .into_any_element();
    }
    // Each row is four columns, so a cell is as wide in a row of three as in one of four.
    let row = |cells: Vec<AnyElement>| {
        div()
            .grid()
            .grid_cols(4)
            .gap_2()
            .children(in_grid(cells, 4))
    };
    v_flex()
        .gap_2()
        .child(row(top.into_iter().chain([end]).collect()))
        .when(!bottom.is_empty(), |rows| rows.child(row(bottom)))
        .into_any_element()
}

/// A control that cannot be pressed, saying why.
fn mark(icon: Icon, label: String, color: Rgba) -> AnyElement {
    div()
        .id(SharedString::from(format!("call-mark-{label}")))
        .w_full()
        .flex()
        .justify_center()
        .py_2()
        .test_support()
        .role(Role::Image)
        .named_tip(label)
        .child(icon.sized(CONTROL_ICON).text_color(color))
        .into_any_element()
}
