//! A choice of device as a control (`DeviceSelect.tsx`): the choices that are not devices, the
//! devices listed, and the one chosen while it is not connected, so the choice is not lost. What
//! lists the devices and keeps the choice is its caller's: the calls' (`calls::devices`) on the
//! desktops, and the browser's speakers (`sounds::web_speakers`) on the web.

use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{DeviceChoice, NotificationChoice};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// A device as the system or the browser lists it, by the id it is chosen by. Its name is empty
/// where it was given none.
pub(crate) struct Listed<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

/// A choice offered for a kind of device, and whether it is the one chosen.
pub(crate) struct Choice {
    pub choice: NotificationChoice,
    pub label: String,
    pub selected: bool,
}

/// The system's default, which every kind of device offers.
pub(crate) fn system_default() -> (NotificationChoice, String) {
    (
        NotificationChoice::Device(DeviceChoice::Default),
        tr::settings::system_default(),
    )
}

/// What the speaker notification sounds play through offers before the devices.
pub(crate) fn notification_defaults() -> Vec<(NotificationChoice, String)> {
    vec![
        (
            NotificationChoice::SameAsVoice,
            tr::settings::same_as_voice(),
        ),
        system_default(),
    ]
}

/// `defaults`, each of `devices`, and `held` itself while it is a device that is not among them.
/// `found` is the id of the one `held` means, and a device with no name is called what `unnamed`
/// says of its place in the list.
pub(crate) fn choices(
    held: NotificationChoice,
    found: Option<&str>,
    defaults: Vec<(NotificationChoice, String)>,
    devices: &[Listed],
    unnamed: impl Fn(usize) -> String,
) -> Vec<Choice> {
    let mut offered: Vec<Choice> = defaults
        .into_iter()
        .map(|(choice, label)| Choice {
            selected: choice == held,
            choice,
            label,
        })
        .collect();
    offered.extend(devices.iter().enumerate().map(|(place, device)| {
        let label = if device.name.trim().is_empty() {
            unnamed(place)
        } else {
            device.name.to_owned()
        };
        Choice {
            choice: NotificationChoice::Device(DeviceChoice::Named {
                id: device.id.to_owned(),
                label: device.name.to_owned(),
            }),
            label,
            selected: found == Some(device.id),
        }
    }));
    let named = match &held {
        NotificationChoice::Device(DeviceChoice::Named { .. }) => true,
        NotificationChoice::Device(DeviceChoice::Default) | NotificationChoice::SameAsVoice => {
            false
        }
    };
    if named && found.is_none() {
        offered.push(Choice {
            choice: held,
            label: tr::settings::missing_device(),
            selected: true,
        });
    }
    offered
}

/// `menu` with each of `offered`, checked where chosen, which `choose` keeps.
pub(crate) fn with_choices(
    menu: PopupMenu,
    offered: Vec<Choice>,
    choose: impl Fn(&NotificationChoice, &mut App) + Clone + 'static,
) -> PopupMenu {
    offered.into_iter().fold(menu, |menu, offered| {
        let (choose, choice) = (choose.clone(), offered.choice);
        menu.item(
            PopupMenuItem::new(offered.label)
                .checked(offered.selected)
                .on_click(move |_, _, cx| choose(&choice, cx)),
        )
    })
}

/// Settings' choice of a kind of device, `id` telling it from the others: its label over a
/// button naming the one of `offered` chosen, whose menu `items` fills.
pub(crate) fn select(
    id: &str,
    label: String,
    offered: &[Choice],
    items: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    let shown = offered
        .iter()
        .find(|offered| offered.selected)
        .map_or_else(tr::settings::system_default, |offered| {
            offered.label.clone()
        });
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.clone()),
        )
        .child(
            h_flex().child(
                Button::new(SharedString::from(format!("settings-{id}")))
                    .outline()
                    .label(shown)
                    .icon(KitIcon::new(Icon::CaretDown).xsmall())
                    .accessibility_label(label.clone())
                    .named_menu(label, items),
            ),
        )
        .into_any_element()
}
