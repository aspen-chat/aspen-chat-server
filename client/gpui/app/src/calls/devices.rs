//! Choosing the microphone, the speaker, the speaker notification sounds play through, and the
//! camera, and how loud the microphone is sent and the call plays (`DeviceSelect.tsx`,
//! `VolumeSlider.tsx`, `DeviceArrows.tsx`): in Settings' Audio and video, and behind the arrow at
//! the end of the call bar's mute, deafen, and camera, each kept current while open as devices
//! come and go.
//! Each choice is a device preference under the TypeScript client's key, kept by id and label
//! (`DeviceChoice`), and the call follows it at once (`Calls::preferences_changed`). A device
//! remembered but not connected stays chosen, shown as such, so the choice is not lost. A browser
//! lists devices only once it may say their names, and [`notice`] stands in for them until then.

use super::live::{Calls, chosen};
use crate::device_choice::{self, Choice, Listed, notification_defaults, system_default};
use crate::icons::{Icon, Weight};
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    AUDIO_INPUT, AUDIO_OUTPUT, DeviceChoice, DevicePreference, INPUT_VOLUME, MAX_USER_VOLUME,
    NOTIFICATION_OUTPUT, NotificationChoice, OUTPUT_VOLUME, VIDEO_INPUT,
};
use aspen_client_core::sync::Sync;
use aspen_client_webrtc::Device;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{h_flex, v_flex};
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
        match self {
            Kind::NotificationSpeaker => notification_defaults(),
            Kind::Microphone | Kind::Speaker | Kind::Camera => vec![system_default()],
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

/// The kind's [`Kind::defaults`], each device listed, and the device chosen while it is not
/// connected.
fn choices(kind: Kind, sync: &Sync, calls: &Calls) -> Vec<Choice> {
    let held = kind.held(sync);
    let devices = kind.devices(calls);
    let found = match &held {
        NotificationChoice::Device(device) => chosen(device, devices),
        NotificationChoice::SameAsVoice => None,
    }
    .map(|device| device.id.as_str());
    let listed: Vec<Listed> = devices
        .iter()
        .map(|device| Listed {
            id: &device.id,
            name: &device.name,
        })
        .collect();
    device_choice::choices(held, found, kind.defaults(), &listed, |place| {
        kind.unnamed(place)
    })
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
    let (sync, calls) = (sync.clone(), calls.clone());
    device_choice::select(
        kind.id(),
        kind.label(),
        &offered,
        move |menu, window, cx| {
            let items = {
                let (sync, calls) = (sync.clone(), calls.clone());
                move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                    let offered = choices(kind, &sync, calls.read(cx));
                    with_choices(menu, kind, offered, &sync, &calls)
                }
            };
            keep_current(&calls, items.clone(), window, cx);
            items(menu, window, cx)
        },
    )
}

/// `menu` with each choice of `kind`, checked where chosen.
fn with_choices(
    menu: PopupMenu,
    kind: Kind,
    offered: Vec<Choice>,
    sync: &Sync,
    calls: &Entity<Calls>,
) -> PopupMenu {
    let (sync, calls) = (sync.clone(), calls.clone());
    device_choice::with_choices(menu, offered, move |choice, cx| {
        choose(kind, choice, &sync, &calls, cx)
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
                .flex_row_dir(cx)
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
        .icon(Icon::CaretUp.weight(Weight::Bold).sized(12.))
        .w(px(14.))
        .h(px(24.))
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
                    let menu = match kind {
                        Kind::Microphone | Kind::Camera if lists => {
                            with_notice(menu, kind, &calls, cx)
                        }
                        Kind::Speaker if lists => match no_speaker_choice() {
                            Some(words) => with_words(menu, words),
                            None => menu,
                        },
                        Kind::Microphone
                        | Kind::Speaker
                        | Kind::NotificationSpeaker
                        | Kind::Camera => menu,
                    };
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

/// Keeps the open menu `cx` is of current as devices come and go: the devices are watched while
/// it is open (`Calls::watch_devices`), and `items` draws its items again when what the system
/// lists changed. Both stop once the menu has gone.
fn keep_current(
    calls: &Entity<Calls>,
    items: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) {
    let watch = calls.update(cx, |calls, cx| calls.watch_devices(cx));
    cx.on_release(move |_, _| drop(watch)).detach();
    let mut drawn = calls.read(cx).devices().clone();
    cx.observe_in(calls, window, move |menu, calls, window, cx| {
        let listed = calls.read(cx).devices();
        if *listed != drawn {
            drawn = listed.clone();
            menu.refresh(window, cx, |menu, window, cx| items(menu, window, cx));
        }
    })
    .detach();
}

/// What stands in for devices of `kind` the browser will not name yet, and, while the user can be
/// asked to allow them, what the button that asks says; `None` once they are listed, and where
/// the system lists them unasked.
#[cfg(target_family = "wasm")]
fn withheld(kind: Kind, calls: &Calls) -> Option<(String, Option<String>)> {
    use crate::web_devices::{Access, Permission};
    let (devices, permission) = (calls.devices(), permission_of(kind));
    let access = match permission {
        Permission::Microphone => devices.microphone?,
        Permission::Camera => devices.camera?,
    };
    match (access, permission) {
        (Access::Granted, _) => None,
        (Access::Locked, Permission::Microphone) => Some((
            tr::settings::microphone_locked(),
            Some(tr::settings::allow_microphone()),
        )),
        (Access::Locked, Permission::Camera) => Some((
            tr::settings::camera_locked(),
            Some(tr::settings::allow_camera()),
        )),
        (Access::Denied, Permission::Microphone) => Some((tr::settings::microphone_denied(), None)),
        (Access::Denied, Permission::Camera) => Some((tr::settings::camera_denied(), None)),
        (Access::Absent, Permission::Microphone) => Some((tr::settings::no_microphone(), None)),
        (Access::Absent, Permission::Camera) => Some((tr::settings::no_camera(), None)),
    }
}

#[cfg(not(target_family = "wasm"))]
fn withheld(_: Kind, _: &Calls) -> Option<(String, Option<String>)> {
    None
}

/// The permission that names devices of `kind`.
#[cfg(target_family = "wasm")]
fn permission_of(kind: Kind) -> crate::web_devices::Permission {
    use crate::web_devices::Permission;
    match kind {
        Kind::Microphone | Kind::Speaker | Kind::NotificationSpeaker => Permission::Microphone,
        Kind::Camera => Permission::Camera,
    }
}

/// Asks the user for the permission that names devices of `kind`.
fn allow(kind: Kind, calls: &Entity<Calls>, cx: &mut App) {
    #[cfg(target_family = "wasm")]
    calls.update(cx, |calls, cx| calls.allow_devices(permission_of(kind), cx));
    #[cfg(not(target_family = "wasm"))]
    let _ = (kind, calls, cx);
}

/// Settings' words for the devices of `kind` the browser withholds (`AccessNotice`): a button that
/// asks for the permission while it can still be asked, or what to do once it was refused.
pub fn notice(kind: Kind, calls: &Entity<Calls>, cx: &App) -> Option<AnyElement> {
    let (words, asks) = withheld(kind, calls.read(cx))?;
    let calls = calls.clone();
    Some(
        v_flex()
            .gap_1p5()
            .child(muted(words, cx))
            .children(asks.map(|asks| {
                h_flex().flex_row_dir(cx).child(
                    Button::new(SharedString::from(format!("settings-allow-{}", kind.id())))
                        .outline()
                        .label(asks)
                        .on_click(move |_, _, cx| allow(kind, &calls, cx)),
                )
            }))
            .into_any_element(),
    )
}

/// [`notice`] at the head of the call bar's menu of microphones or cameras.
fn with_notice(menu: PopupMenu, kind: Kind, calls: &Entity<Calls>, cx: &App) -> PopupMenu {
    let Some((words, asks)) = withheld(kind, calls.read(cx)) else {
        return menu;
    };
    let menu = with_words(menu, words);
    let Some(asks) = asks else {
        return menu;
    };
    let calls = calls.clone();
    menu.item(PopupMenuItem::new(asks).on_click(move |_, _, cx| allow(kind, &calls, cx)))
}

fn with_words(menu: PopupMenu, words: String) -> PopupMenu {
    menu.item(PopupMenuItem::element(move |_, cx| {
        div().w(px(240.)).child(muted(words.clone(), cx))
    }))
}

/// That no speaker can be chosen, in a browser that lets a page choose none.
fn no_speaker_choice() -> Option<String> {
    #[cfg(not(target_family = "wasm"))]
    return None;
    #[cfg(target_family = "wasm")]
    (!crate::sounds::can_choose_speaker()).then(tr::settings::output_unsupported)
}

/// Settings' words for a browser that lets a page choose no speaker.
pub fn unsupported(cx: &App) -> Option<AnyElement> {
    no_speaker_choice().map(|words| muted(words, cx).into_any_element())
}

fn muted(words: String, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.tokens().ink_muted)
        .child(words)
}
