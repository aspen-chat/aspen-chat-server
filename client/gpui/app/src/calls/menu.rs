//! Someone else's menu in a call (`ParticipantMenu.tsx`): how loud they are to this user alone,
//! 0 to [`MAX_USER_VOLUME`] in steps of five percent, and muting them for this user, which
//! keeps their volume; or, while they are blocked, that they are silenced. Both are this
//! install's preferences, which the TypeScript client reads too, and the call applies them at
//! once ([`Calls::preferences_changed`]).

use super::live::Calls;
use crate::icons::Icon;
use crate::named_menu::NamedContextMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{MAX_USER_VOLUME, user_muted, user_volume};
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The slider's step, in percent.
const STEP: f32 = 5.;

/// `row` with `user`'s call menu opening on a right click.
pub fn with_participant_menu(
    row: impl IntoElement,
    sync: &Sync,
    calls: &Entity<Calls>,
    user: UserId,
    name: String,
    blocked: bool,
) -> AnyElement {
    let (sync, calls) = (sync.clone(), calls.clone());
    div()
        .id(ElementId::Name(format!("voice-menu-{}", user.0).into()))
        .child(row)
        .named_context_menu(
            tr::voice::participant_actions(&name),
            move |popup, _, cx| {
                let muted = sync.preferences().device(&user_muted(user));
                let gain = sync.preferences().device(&user_volume(user));
                let percent = (gain * 100.).round() as f32;
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max((MAX_USER_VOLUME * 100.) as f32)
                        .step(STEP)
                        .default_value(percent)
                });
                let (setting, told) = (sync.clone(), calls.clone());
                cx.subscribe(&slider, move |_, _, event: &SliderEvent, cx| {
                    let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                    let gain = f64::from(value.start()) / 100.;
                    setting.set_device_preference(&user_volume(user), &gain);
                    told.update(cx, |calls, cx| calls.preferences_changed(cx));
                })
                .detach();
                let toggling = (sync.clone(), calls.clone());
                popup
                    .accessibility_label(tr::voice::participant_actions(&name))
                    .item(PopupMenuItem::element(move |_, cx| {
                        volume_item(&slider, muted || blocked, blocked, cx)
                    }))
                    .when(!blocked, |popup| {
                        popup.item(
                            PopupMenuItem::new(if muted {
                                tr::voice::unmute_for_me()
                            } else {
                                tr::voice::mute_for_me()
                            })
                            .icon(if muted {
                                Icon::SpeakerHigh
                            } else {
                                Icon::SpeakerSlash
                            })
                            .on_click(move |_, _, cx| {
                                let (sync, calls) = &toggling;
                                sync.set_device_preference(&user_muted(user), &!muted);
                                calls.update(cx, |calls, cx| calls.preferences_changed(cx));
                            }),
                        )
                    })
            },
        )
        .into_any_element()
}

fn volume_item(
    slider: &Entity<SliderState>,
    disabled: bool,
    blocked: bool,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let percent = slider.read(cx).value().start().round();
    v_flex()
        .w(px(220.))
        .gap_1()
        .py_1()
        .child(
            h_flex()
                .justify_between()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr::voice::volume()),
                )
                .child(
                    div()
                        .text_color(tokens.ink_muted)
                        .child(format!("{percent}%")),
                ),
        )
        .child(
            Slider::new(slider)
                .disabled(disabled)
                .accessibility_label(tr::voice::volume()),
        )
        .when(blocked, |item| {
            item.child(
                div()
                    .text_xs()
                    .text_color(tokens.ink_muted)
                    .child(tr::blocking::blocked_in_call()),
            )
        })
        .into_any_element()
}
