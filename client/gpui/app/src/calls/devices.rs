//! Choosing the microphone, the speaker, and the camera, and how loud the microphone is sent and
//! the call plays (`DeviceSelect.tsx`, `VolumeSlider.tsx`, `DeviceArrows.tsx`): in Settings'
//! Audio and video, and behind the arrow at the end of the call bar's mute, deafen, and camera.
//! Each choice is a device preference under the TypeScript client's key, kept by id and label
//! (`DeviceChoice`), and the call follows it at once (`Calls::preferences_changed`). A device
//! remembered but not connected stays chosen, shown as such, so the choice is not lost.

use super::live::{Calls, chosen};
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    AUDIO_INPUT, AUDIO_OUTPUT, DeviceChoice, DevicePreference, INPUT_VOLUME, MAX_USER_VOLUME,
    OUTPUT_VOLUME, VIDEO_INPUT,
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
    Camera,
}

impl Kind {
    fn preference(self) -> DevicePreference<DeviceChoice> {
        match self {
            Kind::Microphone => AUDIO_INPUT,
            Kind::Speaker => AUDIO_OUTPUT,
            Kind::Camera => VIDEO_INPUT,
        }
    }

    fn label(self) -> String {
        match self {
            Kind::Microphone => tr::settings::microphone(),
            Kind::Speaker => tr::settings::speaker(),
            Kind::Camera => tr::settings::camera(),
        }
    }

    /// What a device the system names with nothing is called, by its place in the list.
    fn unnamed(self, place: usize) -> String {
        let place = (place + 1).to_string();
        match self {
            Kind::Microphone => tr::settings::unnamed_microphone(place),
            Kind::Speaker => tr::settings::unnamed_speaker(place),
            Kind::Camera => tr::settings::unnamed_camera(place),
        }
    }

    fn devices(self, calls: &Calls) -> &[Device] {
        let devices = calls.devices();
        match self {
            Kind::Microphone => &devices.microphones,
            Kind::Speaker => &devices.speakers,
            Kind::Camera => &devices.cameras,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Kind::Microphone => "microphone",
            Kind::Speaker => "speaker",
            Kind::Camera => "camera",
        }
    }
}

/// A choice offered for a kind of device, and whether it is the one chosen.
struct Choice {
    choice: DeviceChoice,
    label: String,
    selected: bool,
}

/// The system's default, each device listed, and the device chosen while it is not connected.
fn choices(kind: Kind, sync: &Sync, calls: &Calls) -> Vec<Choice> {
    let held = sync.preferences().device(&kind.preference());
    let devices = kind.devices(calls);
    let found = chosen(&held, devices).map(|device| device.id.clone());
    let mut offered = vec![Choice {
        choice: DeviceChoice::Default,
        label: tr::settings::system_default(),
        selected: held == DeviceChoice::Default,
    }];
    offered.extend(devices.iter().enumerate().map(|(place, device)| {
        let label = if device.name.trim().is_empty() {
            kind.unnamed(place)
        } else {
            device.name.clone()
        };
        Choice {
            choice: DeviceChoice::Named {
                id: device.id.clone(),
                label: device.name.clone(),
            },
            label,
            selected: found.as_deref() == Some(device.id.as_str()),
        }
    }));
    if held != DeviceChoice::Default && found.is_none() {
        offered.push(Choice {
            choice: held,
            label: tr::settings::missing_device(),
            selected: true,
        });
    }
    offered
}

fn choose(kind: Kind, choice: &DeviceChoice, sync: &Sync, calls: &Entity<Calls>, cx: &mut App) {
    sync.set_device_preference(&kind.preference(), choice);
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
                    .named_menu(kind.label(), move |menu, _, cx| {
                        let offered = choices(kind, &sync, calls.read(cx));
                        with_choices(menu, kind, offered, &sync, &calls)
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
/// microphone or speaker how loud it is.
pub fn arrow(kind: Kind, sync: &Sync, calls: &Entity<Calls>) -> AnyElement {
    let label = match kind {
        Kind::Microphone => tr::voice::microphone_options(),
        Kind::Speaker => tr::voice::speaker_options(),
        Kind::Camera => tr::voice::camera_options(),
    };
    let (sync, calls) = (sync.clone(), calls.clone());
    Button::new(SharedString::from(format!("call-{}-options", kind.id())))
        .ghost()
        .xsmall()
        .icon(KitIcon::new(Icon::CaretUp).xsmall())
        .accessibility_label(label.clone())
        .tooltip(label.clone())
        .named_menu(label.clone(), move |menu, _, cx| {
            calls.update(cx, |calls, cx| calls.list_devices(cx));
            let offered = choices(kind, &sync, calls.read(cx));
            let menu = with_choices(
                menu.accessibility_label(label.clone()).label(kind.label()),
                kind,
                offered,
                &sync,
                &calls,
            );
            let volume_of = match kind {
                Kind::Microphone => Some((INPUT_VOLUME, tr::voice::input_volume())),
                Kind::Speaker => Some((OUTPUT_VOLUME, tr::voice::output_volume())),
                Kind::Camera => None,
            };
            match volume_of {
                Some((preference, name)) => {
                    let slider = volume_slider(preference, &sync, &calls, cx);
                    menu.separator().item(PopupMenuItem::element(move |_, cx| {
                        div().w(px(240.)).child(volume(name.clone(), &slider, cx))
                    }))
                }
                None => menu,
            }
        })
        .anchor(Anchor::BottomLeft)
        .into_any_element()
}
