//! Choosing the microphone, the speaker, the speaker notification sounds play through, and the
//! camera, and how loud the microphone is sent and the call plays (`DeviceSelect.tsx`,
//! `VolumeSlider.tsx`, `DeviceArrows.tsx`): in Settings' Audio and video, and behind the arrow at
//! the end of the call bar's mute, deafen, and camera, each kept current while open as devices
//! come and go.
//! Each choice is a device preference under the TypeScript client's key, kept by id and label
//! (`DeviceChoice`), and the call follows it at once (`Calls::preferences_changed`). A device
//! remembered but not connected stays chosen, shown as such, so the choice is not lost.

use super::live::{Calls, DEVICE_POLL, chosen};
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    AUDIO_INPUT, AUDIO_OUTPUT, DeviceChoice, DevicePreference, INPUT_VOLUME, MAX_USER_VOLUME,
    NOTIFICATION_OUTPUT, NotificationChoice, OUTPUT_VOLUME, VIDEO_INPUT,
};
use aspen_client_core::sync::Sync;
use aspen_client_webrtc::Device;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// A volume slider's step, in percent.
const STEP: f32 = 5.;

/// A kind of device to choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Microphone,
    Speaker,
    /// The speaker notification sounds play through, which may follow the voice chat's.
    NotificationSpeaker,
    Camera,
}

impl Kind {
    /// The device preference of a kind kept as a device alone; `None` for the notification
    /// speaker, kept as `NOTIFICATION_OUTPUT`.
    fn preference(self) -> Option<DevicePreference<DeviceChoice>> {
        match self {
            Kind::Microphone => Some(AUDIO_INPUT),
            Kind::Speaker => Some(AUDIO_OUTPUT),
            Kind::NotificationSpeaker => None,
            Kind::Camera => Some(VIDEO_INPUT),
        }
    }

    fn held(self, sync: &Sync) -> NotificationChoice {
        let preferences = sync.preferences();
        match self.preference() {
            Some(preference) => NotificationChoice::Device(preferences.device(&preference)),
            None => preferences.device(&NOTIFICATION_OUTPUT),
        }
    }

    /// Keeps `choice`, one [`Kind::defaults`] or the devices offered.
    fn keep(self, choice: &NotificationChoice, sync: &Sync) {
        match (self.preference(), choice) {
            (None, choice) => sync.set_device_preference(&NOTIFICATION_OUTPUT, choice),
            (Some(preference), NotificationChoice::Device(device)) => {
                sync.set_device_preference(&preference, device)
            }
            // Offered for the notification speaker alone.
            (Some(_), NotificationChoice::SameAsVoice) => {}
        }
    }

    /// The choices offered before the devices.
    fn defaults(self) -> Vec<(NotificationChoice, String)> {
        let system = (
            NotificationChoice::Device(DeviceChoice::Default),
            tr::settings::system_default(),
        );
        match self {
            Kind::NotificationSpeaker => vec![
                (
                    NotificationChoice::SameAsVoice,
                    tr::settings::same_as_voice(),
                ),
                system,
            ],
            Kind::Microphone | Kind::Speaker | Kind::Camera => vec![system],
        }
    }

    fn label(self) -> String {
        match self {
            Kind::Microphone => tr::settings::microphone(),
            Kind::Speaker => tr::settings::speaker(),
            Kind::NotificationSpeaker => tr::settings::notification_output(),
            Kind::Camera => tr::settings::camera(),
        }
    }

    /// What a device the system names with nothing is called, by its place in the list.
    fn unnamed(self, place: usize) -> String {
        let place = (place + 1).to_string();
        match self {
            Kind::Microphone => tr::settings::unnamed_microphone(place),
            Kind::Speaker | Kind::NotificationSpeaker => tr::settings::unnamed_speaker(place),
            Kind::Camera => tr::settings::unnamed_camera(place),
        }
    }

    fn devices(self, calls: &Calls) -> &[Device] {
        let devices = calls.devices();
        match self {
            Kind::Microphone => &devices.microphones,
            Kind::Speaker | Kind::NotificationSpeaker => &devices.speakers,
            Kind::Camera => &devices.cameras,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Kind::Microphone => "microphone",
            Kind::Speaker => "speaker",
            Kind::NotificationSpeaker => "notification-speaker",
            Kind::Camera => "camera",
        }
    }
}

/// A choice offered for a kind of device, and whether it is the one chosen.
struct Choice {
    choice: NotificationChoice,
    label: String,
    selected: bool,
}

/// The kind's [`Kind::defaults`], each device listed, and the device chosen while it is not
/// connected.
fn choices(kind: Kind, sync: &Sync, calls: &Calls) -> Vec<Choice> {
    let held = kind.held(sync);
    let devices = kind.devices(calls);
    let device = match &held {
        NotificationChoice::Device(device) => Some(device),
        NotificationChoice::SameAsVoice => None,
    };
    let found = device
        .and_then(|device| chosen(device, devices))
        .map(|device| device.id.clone());
    let mut offered: Vec<Choice> = kind
        .defaults()
        .into_iter()
        .map(|(choice, label)| Choice {
            selected: choice == held,
            choice,
            label,
        })
        .collect();
    offered.extend(devices.iter().enumerate().map(|(place, device)| {
        let label = if device.name.trim().is_empty() {
            kind.unnamed(place)
        } else {
            device.name.clone()
        };
        Choice {
            choice: NotificationChoice::Device(DeviceChoice::Named {
                id: device.id.clone(),
                label: device.name.clone(),
            }),
            label,
            selected: found.as_deref() == Some(device.id.as_str()),
        }
    }));
    if device.is_some_and(|device| *device != DeviceChoice::Default) && found.is_none() {
        offered.push(Choice {
            choice: held,
            label: tr::settings::missing_device(),
            selected: true,
        });
    }
    offered
}

fn choose(
    kind: Kind,
    choice: &NotificationChoice,
    sync: &Sync,
    calls: &Entity<Calls>,
    cx: &mut App,
) {
    kind.keep(choice, sync);
    calls.update(cx, |calls, cx| calls.preferences_changed(cx));
}

/// Settings' choice of a kind of device: its label over a button naming the choice, which lists
/// the rest.
pub fn device_select(kind: Kind, sync: &Sync, calls: &Entity<Calls>, cx: &App) -> AnyElement {
    let offered = choices(kind, sync, calls.read(cx));
    let shown = offered
        .iter()
        .find(|offered| offered.selected)
        .map_or_else(tr::settings::system_default, |offered| {
            offered.label.clone()
        });
    let (sync, calls) = (sync.clone(), calls.clone());
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(kind.label()),
        )
        .child(
            h_flex().child(
                Button::new(SharedString::from(format!("settings-{}", kind.id())))
                    .outline()
                    .label(shown)
                    .icon(KitIcon::new(Icon::CaretDown).xsmall())
                    .accessibility_label(kind.label())
                    .named_menu(kind.label(), move |menu, window, cx| {
                        let items = {
                            let (sync, calls) = (sync.clone(), calls.clone());
                            move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                                let offered = choices(kind, &sync, calls.read(cx));
                                with_choices(menu, kind, offered, &sync, &calls)
                            }
                        };
                        keep_current(&calls, items.clone(), window, cx);
                        items(menu, window, cx)
                    }),
            ),
        )
        .into_any_element()
}

/// `menu` with each choice of `kind`, checked where chosen.
fn with_choices(
    menu: PopupMenu,
    kind: Kind,
    offered: Vec<Choice>,
    sync: &Sync,
    calls: &Entity<Calls>,
) -> PopupMenu {
    offered.into_iter().fold(menu, |menu, offered| {
        let (sync, calls) = (sync.clone(), calls.clone());
        let choice = offered.choice;
        menu.item(
            PopupMenuItem::new(offered.label)
                .checked(offered.selected)
                .on_click(move |_, _, cx| choose(kind, &choice, &sync, &calls, cx)),
        )
    })
}

/// A volume's slider, 0 to [`MAX_USER_VOLUME`] as a percentage, in steps of [`STEP`], written
/// to `preference` as it moves.
pub fn volume_slider(
    preference: DevicePreference<f64>,
    sync: &Sync,
    calls: &Entity<Calls>,
    cx: &mut App,
) -> Entity<SliderState> {
    let percent = (sync.preferences().device(&preference) * 100.).round() as f32;
    let slider = cx.new(|_| {
        SliderState::new()
            .min(0.)
            .max((MAX_USER_VOLUME * 100.) as f32)
            .step(STEP)
            .default_value(percent)
    });
    let (sync, calls) = (sync.clone(), calls.clone());
    cx.subscribe(&slider, move |_, event: &SliderEvent, cx| {
        let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
        let gain = f64::from(value.start()) / 100.;
        sync.set_device_preference(&preference, &gain);
        calls.update(cx, |calls, cx| calls.preferences_changed(cx));
    })
    .detach();
    slider
}

/// A volume: its label and percentage over its slider.
pub fn volume(label: String, slider: &Entity<SliderState>, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let percent = slider.read(cx).value().start().round();
    v_flex()
        .gap_1()
        .py_1()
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
        .child(Slider::new(slider).accessibility_label(label))
        .into_any_element()
}

/// The arrow at the end of a call bar button, opening the choice of `kind` above it, and for a
/// microphone or speaker how loud it is. The choice is kept current while open.
pub fn arrow(kind: Kind, sync: &Sync, calls: &Entity<Calls>) -> AnyElement {
    let label = match kind {
        Kind::Microphone => tr::voice::microphone_options(),
        Kind::Speaker | Kind::NotificationSpeaker => tr::voice::speaker_options(),
        Kind::Camera => tr::voice::camera_options(),
    };
    let (sync, calls) = (sync.clone(), calls.clone());
    Button::new(SharedString::from(format!("call-{}-options", kind.id())))
        .ghost()
        .xsmall()
        .icon(KitIcon::new(Icon::CaretUp).xsmall())
        .accessibility_label(label.clone())
        .tooltip(label.clone())
        .named_menu(label.clone(), move |menu, window, cx| {
            let capabilities = super::CAPABILITIES;
            let lists = match kind {
                Kind::Microphone | Kind::Speaker | Kind::NotificationSpeaker => {
                    capabilities.audio_device_choice
                }
                Kind::Camera => true,
            };
            let volume_of = match kind {
                Kind::Microphone => capabilities
                    .input_volume
                    .then(|| (INPUT_VOLUME, tr::voice::input_volume())),
                Kind::Speaker => Some((OUTPUT_VOLUME, tr::voice::output_volume())),
                Kind::NotificationSpeaker | Kind::Camera => None,
            };
            let slider = volume_of
                .map(|(preference, name)| (volume_slider(preference, &sync, &calls, cx), name));
            let menu = menu.accessibility_label(label.clone()).label(kind.label());
            let items = {
                let (sync, calls) = (sync.clone(), calls.clone());
                move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                    let menu = if lists {
                        let offered = choices(kind, &sync, calls.read(cx));
                        with_choices(menu, kind, offered, &sync, &calls)
                    } else {
                        menu
                    };
                    match &slider {
                        Some((slider, name)) => {
                            let (slider, name) = (slider.clone(), name.clone());
                            menu.separator().item(PopupMenuItem::element(move |_, cx| {
                                div().w(px(240.)).child(volume(name.clone(), &slider, cx))
                            }))
                        }
                        None => menu,
                    }
                }
            };
            if lists {
                keep_current(&calls, items.clone(), window, cx);
            }
            items(menu, window, cx)
        })
        .anchor(Anchor::BottomLeft)
        .into_any_element()
}

/// Keeps the open menu `cx` is of current as devices come and go: the devices are read again
/// every [`DEVICE_POLL`] while it is open (`Calls::watch_devices`), and `items` draws its items
/// again when what the system lists changed. Both stop once the menu has gone.
fn keep_current(
    calls: &Entity<Calls>,
    items: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) {
    let watch = calls.update(cx, |calls, cx| calls.watch_devices(cx));
    let calls = calls.clone();
    let mut drawn = calls.read(cx).devices().clone();
    cx.spawn_in(window, async move |menu, cx| {
        let _watch = watch;
        loop {
            cx.background_executor().timer(DEVICE_POLL).await;
            if menu.upgrade().is_none() {
                return;
            }
            let Ok(listed) = cx.update(|_, cx| calls.read(cx).devices().clone()) else {
                return;
            };
            if listed == drawn {
                continue;
            }
            drawn = listed;
            let redrawn = menu.update_in(cx, |menu, window, cx| {
                menu.refresh(window, cx, |menu, window, cx| items(menu, window, cx))
            });
            if redrawn.is_err() {
                return;
            }
        }
    })
    .detach();
}
