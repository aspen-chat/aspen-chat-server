//! Someone's menu in a call (`ParticipantMenu.tsx`), titled Actions for them, opening on a right
//! click on their row or tile, or from the three dots each has for someone else (`menu_button`).
//! For someone else: how loud they are to this user alone, 0 to [`MAX_USER_VOLUME`] in steps of
//! five percent, and while they share a screen how loud its sound is, apart from their voice;
//! muting either for this user alone, which keeps its volume; or, while they are blocked, that
//! they are silenced. Those are this install's preferences,
//! which the TypeScript client reads too, and the call applies them at once
//! ([`Calls::preferences_changed`]). With Manage calls in the call's community, Server mute or
//! unmute, which the community keeps past the call, and Remove from call. After a rule, the
//! person's own menu (`person_menu`), on everyone's, the user's own too.

use super::live::Calls;
use crate::failure::say_failure;
use crate::icons::Icon;
use crate::named_menu::{NamedContextMenu as _, NamedDropdownMenu as _};
use crate::person_menu;
use crate::profile_card::Place;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    DevicePreference, MAX_USER_VOLUME, stream_muted, stream_volume, user_muted, user_volume,
};
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId, UserId};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon as KitIcon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The slider's step, in percent.
const STEP: f32 = 5.;

/// Who a menu is for, as their row shows them.
#[derive(Clone)]
pub struct Participant {
    pub user: UserId,
    pub name: String,
    pub channel: ChannelId,
    pub place: Place,
    pub me: bool,
    pub blocked: bool,
    pub sharing: bool,
    /// Muted, as their participant record says: what Server mute offers to undo until the
    /// community's own record of their mute is read.
    pub muted: bool,
}

impl Participant {
    /// `participant` as the call's rows and tiles show them, named `name` where the call is.
    pub fn of(
        sync: &Sync,
        participant: &VoiceParticipantState,
        community: Option<CommunityId>,
        name: String,
    ) -> Participant {
        let store = sync.store();
        let user = participant.user;
        Participant {
            user,
            name,
            channel: participant.channel,
            place: Place {
                community,
                channel: Some(participant.channel),
            },
            me: store.me().is_some_and(|me| me.id == user),
            blocked: store.blocked(user),
            sharing: participant.sharing_screen,
            muted: participant.muted,
        }
    }
}

/// The button opening `participant`'s call menu (`ParticipantMenuButton`): three dots named
/// Actions for them, for the keyboard and wherever there is no right click.
pub fn menu_button(
    id: impl Into<ElementId>,
    sync: &Sync,
    calls: &Entity<Calls>,
    participant: Participant,
    dots: Dots,
) -> AnyElement {
    let label = tr::voice::participant_actions(&participant.name);
    let (sync, calls) = (sync.clone(), calls.clone());
    let button = Button::new(id)
        .ghost()
        .accessibility_label(label.clone())
        .tooltip(label.clone());
    let button = match dots {
        Dots::Plain => button.xsmall().icon(Icon::DotsThreeVertical),
        Dots::OnPicture => button.small().icon(
            KitIcon::new(Icon::DotsThreeVertical)
                .small()
                .text_color(white()),
        ),
        Dots::OnHover(group) => button
            .xsmall()
            .icon(Icon::DotsThreeVertical)
            .when(!crate::layout::touch_only(), |button| button.opacity(0.))
            .group_hover(group, |style| style.opacity(1.))
            .focus_visible(|style| style.opacity(1.)),
    };
    button
        .named_menu(label, move |popup, window, cx| {
            menu(popup, &sync, &calls, &participant, window, cx)
        })
        .into_any_element()
}

/// How a [`menu_button`] is drawn.
pub enum Dots {
    /// At all times, in the text's colour.
    Plain,
    /// At all times, white, for a dark chip over a picture.
    OnPicture,
    /// Only while the pointer is over the element of this group, or the button has the
    /// keyboard's focus; at all times on a touch screen.
    OnHover(SharedString),
}

/// `row` with `participant`'s call menu opening on a right click, in an element that takes the
/// place `row` would have had among its siblings: a row sized among them is sized through this.
pub fn with_participant_menu(
    row: impl IntoElement,
    sync: &Sync,
    calls: &Entity<Calls>,
    participant: Participant,
) -> ContextMenu<Stateful<Div>> {
    let (sync, calls) = (sync.clone(), calls.clone());
    div()
        .id(ElementId::Name(
            format!("voice-menu-{}", participant.user.0).into(),
        ))
        .child(row)
        .named_context_menu(
            tr::voice::participant_actions(&participant.name),
            move |popup, window, cx| menu(popup, &sync, &calls, &participant, window, cx),
        )
}

/// The call's own items, then, parted by a rule, the person's (`person_menu`).
fn menu(
    popup: PopupMenu,
    sync: &Sync,
    calls: &Entity<Calls>,
    participant: &Participant,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let popup = call_items(popup, sync, calls, participant, window, cx);
    let popup = if participant.me {
        popup
    } else {
        popup.separator()
    };
    person_menu::items(
        popup,
        sync,
        participant.user,
        participant.place,
        true,
        window,
        cx,
    )
}

fn call_items(
    popup: PopupMenu,
    sync: &Sync,
    calls: &Entity<Calls>,
    participant: &Participant,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Participant {
        user,
        ref name,
        channel,
        place,
        me,
        blocked,
        sharing,
        muted,
    } = *participant;
    let popup = popup
        .accessibility_label(tr::voice::participant_actions(name))
        .when(!me, |popup| {
            let voice = slider(sync, calls, user_volume(user), cx);
            let stream =
                (sharing && !blocked).then(|| slider(sync, calls, stream_volume(user), cx));
            let voice_muted = sync.preferences().device(&user_muted(user));
            let stream_muted_here = sync.preferences().device(&stream_muted(user));
            popup.item(PopupMenuItem::element(move |_, cx| {
                volumes(
                    &voice,
                    stream.as_ref(),
                    voice_muted || blocked,
                    stream_muted_here,
                    blocked,
                    sharing,
                    cx,
                )
            }))
        });
    if me {
        return popup;
    }
    let popup = popup
        .when(!blocked, |popup| {
            popup.item(toggle(
                sync,
                calls,
                user_muted(user),
                tr::voice::unmute_for_me(),
                tr::voice::mute_for_me(),
                (Icon::SpeakerHigh, Icon::SpeakerSlash),
            ))
        })
        .when(!blocked && sharing, |popup| {
            popup.item(toggle(
                sync,
                calls,
                stream_muted(user),
                tr::voice::unmute_stream_for_me(),
                tr::voice::mute_stream_for_me(),
                (Icon::Monitor, Icon::Monitor),
            ))
        });
    let store = sync.store();
    let community = place.community;
    let moderates = community.is_some()
        && store
            .channel_access(channel)
            .contains(Permissions::MANAGE_CALLS);
    let Some(community) = community.filter(|_| moderates) else {
        return popup;
    };
    let known = store.voice_muted(community, user);
    drop(store);
    if known.is_none() {
        let reading = sync.clone();
        window
            .spawn(cx, async move |_| {
                if let Err(error) = reading.load_voice_mute(community, user).await {
                    log::warn!("reading whether {user:?} is muted in calls failed: {error}");
                }
            })
            .detach();
    }
    let server_muted = known.unwrap_or(muted);
    let (muting, removing) = (sync.clone(), sync.clone());
    popup
        .separator()
        .item(
            PopupMenuItem::new(if server_muted {
                tr::voice::server_unmute()
            } else {
                tr::voice::server_mute()
            })
            .icon(Icon::MicrophoneSlash)
            .on_click(move |_, window, cx| {
                let sync = muting.clone();
                window
                    .spawn(cx, async move |cx| {
                        let done = sync
                            .mute_voice_participant(channel, user, !server_muted)
                            .await;
                        if let Err(error) = done {
                            cx.update(|window, cx| say_failure(&sync, &error, window, cx))
                                .ok();
                        }
                    })
                    .detach();
            }),
        )
        .item(
            PopupMenuItem::new(tr::voice::remove_from_call())
                .icon(Icon::PhoneDisconnect)
                .on_click(move |_, window, cx| {
                    let sync = removing.clone();
                    window
                        .spawn(cx, async move |cx| {
                            if let Err(error) = sync.kick_voice_participant(channel, user).await {
                                cx.update(|window, cx| say_failure(&sync, &error, window, cx))
                                    .ok();
                            }
                        })
                        .detach();
                }),
        )
}

/// A slider of the volume kept as `preference`, in percent, which sets it as it moves.
fn slider(
    sync: &Sync,
    calls: &Entity<Calls>,
    preference: DevicePreference<f64>,
    cx: &mut Context<PopupMenu>,
) -> Entity<SliderState> {
    let percent = (sync.preferences().device(&preference) * 100.).round() as f32;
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
        setting.set_device_preference(&preference, &gain);
        told.update(cx, |calls, cx| calls.preferences_changed(cx));
    })
    .detach();
    slider
}

/// An item that flips the mute kept as `preference`: `unmute` while it is set, else `mute`.
fn toggle(
    sync: &Sync,
    calls: &Entity<Calls>,
    preference: DevicePreference<bool>,
    unmute: String,
    mute: String,
    (unmute_icon, mute_icon): (Icon, Icon),
) -> PopupMenuItem {
    let muted = sync.preferences().device(&preference);
    let (sync, calls) = (sync.clone(), calls.clone());
    PopupMenuItem::new(if muted { unmute } else { mute })
        .icon(if muted { unmute_icon } else { mute_icon })
        .on_click(move |_, _, cx| {
            sync.set_device_preference(&preference, &!muted);
            calls.update(cx, |calls, cx| calls.preferences_changed(cx));
        })
}

/// The voice's volume, labelled Voice volume while a screen's sound has its own beside it, and
/// the screen's; or that someone blocked is silenced.
fn volumes(
    voice: &Entity<SliderState>,
    stream: Option<&Entity<SliderState>>,
    voice_disabled: bool,
    stream_disabled: bool,
    blocked: bool,
    sharing: bool,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let voice_label = if sharing {
        tr::voice::voice_volume()
    } else {
        tr::voice::volume()
    };
    v_flex()
        .w(px(220.))
        .gap_2()
        .py_1()
        .child(volume(voice, voice_label, voice_disabled, cx))
        .when_some(stream, |item, stream| {
            item.child(volume(
                stream,
                tr::voice::stream_volume(),
                stream_disabled,
                cx,
            ))
        })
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

fn volume(slider: &Entity<SliderState>, label: String, disabled: bool, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let percent = slider.read(cx).value().start().round();
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .text_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                .child(
                    div()
                        .text_color(tokens.ink_muted)
                        .child(format!("{percent}%")),
                ),
        )
        .child(
            Slider::new(slider)
                .disabled(disabled)
                .accessibility_label(label),
        )
        .into_any_element()
}
