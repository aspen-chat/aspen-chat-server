//! The call the user is in, above their user bar (`CallBar.tsx`): where it stands and where it
//! is, which opens its channel, and its buttons: mute, deafen, and leave, filled in the danger
//! colour, which also puts a failed join away. Mute is a mark instead while a moderator has
//! muted the user, or while the call lets them only listen. Under the buttons, a mute or deafen
//! the voice server refused, until it is dismissed.

use super::live::Calls;
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::sync::Sync;
use aspen_wire::ChannelId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon as KitIcon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use voice_client::state::{CallStatus, ErrorKind};

/// Opens a channel's screen, as the call bar's place does.
pub type OpenChannel = Rc<dyn Fn(ChannelId, &mut Window, &mut App)>;

/// The call bar, or `None` while the user is in no call and no join has failed.
pub fn bar(calls: &Entity<Calls>, sync: &Sync, open: OpenChannel, cx: &App) -> Option<AnyElement> {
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
                    _ => tr::voice::failed(),
                },
                CallStatus::Joining | CallStatus::Idle => tr::voice::joining(),
            };
            let detail = match (&state.status, &state.error) {
                (CallStatus::Failed, Some(error)) => {
                    Some(match (state.error_kind, state.retry_after_seconds) {
                        (Some(ErrorKind::Refused), Some(wait)) => {
                            tr::voice::too_fast(i18n::seconds(wait))
                        }
                        _ => error.clone(),
                    })
                }
                _ => sync.store().channel(channel).map(|held| held.name.clone()),
            };
            (status, detail)
        }
    };
    let connected = state.status == CallStatus::Connected && held.unavailable().is_none();
    let channel = held.channel();
    let place = v_flex()
        .id("call-place")
        .min_w_0()
        .when_some(channel, |place, channel| {
            place
                .cursor_pointer()
                .role(Role::Link)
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
            div()
                .truncate()
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(detail)
        }));
    let refused = state.state_refused.clone().filter(|_| connected);
    Some(
        v_flex()
            .id("call-bar")
            .role(Role::Region)
            .aria_label(tr::voice::call_bar_label())
            .flex_none()
            .gap_3()
            .px_3()
            .py_4()
            .border_t_1()
            .border_color(tokens.line)
            .child(place)
            .child(controls(calls, cx))
            .children(refused.map(|refusal| {
                let text = match refusal.retry_after_seconds {
                    Some(wait) => tr::voice::state_refused_wait(i18n::seconds(wait)),
                    None => tr::voice::state_refused(),
                };
                let calls = calls.clone();
                h_flex()
                    .gap_2()
                    .items_start()
                    .text_sm()
                    .text_color(tokens.danger)
                    .child(KitIcon::new(Icon::WarningCircle).size(px(16.)).flex_none())
                    .child(div().flex_1().min_w_0().child(text))
                    .child(
                        Button::new("call-refusal-dismiss")
                            .ghost()
                            .compact()
                            .icon(Icon::X)
                            .accessibility_label(tr::files::dismiss())
                            .on_click(move |_, _, cx| {
                                calls.read(cx).clear_state_refusal();
                            }),
                    )
            }))
            .into_any_element(),
    )
}

/// Mute, deafen, and leave, each an equal share of the row.
fn controls(calls: &Entity<Calls>, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let state = calls.read(cx).state();
    let (muted, deafened) = (state.muted, state.deafened);
    let listening_only = !state.grants.speak && state.status == CallStatus::Connected;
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
        Button::new("call-mute")
            .ghost()
            .w_full()
            .icon(if muted {
                Icon::MicrophoneSlash
            } else {
                Icon::Microphone
            })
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
        Button::new("call-deafen")
            .ghost()
            .w_full()
            .icon(if deafened {
                Icon::HeadphonesSlash
            } else {
                Icon::Headphones
            })
            .when(deafened, |button| button.text_color(tokens.danger))
            .accessibility_label(label.clone())
            .tooltip(label)
            .toggled(deafened)
            .on_click(move |_, _, cx| calls.read(cx).set_deafened(!deafened))
            .into_any_element()
    };
    let leave = {
        let calls = calls.clone();
        Button::new("call-leave")
            .danger()
            .w_full()
            .icon(Icon::PhoneDisconnect)
            .accessibility_label(tr::voice::leave())
            .tooltip(tr::voice::leave())
            .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx)))
            .into_any_element()
    };
    h_flex()
        .gap_2()
        .children([mute, deafen, leave].map(|control| div().flex_1().child(control)))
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
        .aria_label(label.clone())
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(KitIcon::new(icon).size(px(18.)).text_color(color))
        .into_any_element()
}
