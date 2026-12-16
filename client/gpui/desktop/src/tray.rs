//! The tray icon on Linux: a StatusNotifierItem with a dbusmenu, which KDE Plasma, most other
//! desktops, and GNOME with the AppIndicator extension show. ksni serves it on a thread of its
//! own; the app sends it each new [`Tray`] and hears its clicks as [`TrayAction`]s.
//!
//! A session without a StatusNotifierWatcher (stock GNOME) shows no icon, and one that gains a
//! watcher later shows it then. Closing still hides the window there; opening the app again
//! brings it back (`hideOnCloseNoTray`).

use aspen_gpui::background::{Tray, TrayAction, TrayItem};
use futures::channel::mpsc::UnboundedSender;
use ksni::blocking::TrayMethods as _;
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Icon, MenuItem, TextDirection, ToolTip};
use std::sync::mpsc;

/// The PNGs the Electron app's tray and window are drawn from, in the sizes a panel picks from.
const ICONS: [&[u8]; 5] = [
    include_bytes!("../../../packages/desktop/build/icons/16x16.png"),
    include_bytes!("../../../packages/desktop/build/icons/24x24.png"),
    include_bytes!("../../../packages/desktop/build/icons/32x32.png"),
    include_bytes!("../../../packages/desktop/build/icons/48x48.png"),
    include_bytes!("../../../packages/desktop/build/icons/64x64.png"),
];

/// The app's side of the tray: the thread serving it starts with the first [`Tray`] shown.
pub struct TrayIcon {
    actions: UnboundedSender<TrayAction>,
    shown: std::cell::RefCell<Option<mpsc::Sender<Tray>>>,
}

impl TrayIcon {
    pub fn new(actions: UnboundedSender<TrayAction>) -> TrayIcon {
        TrayIcon {
            actions,
            shown: std::cell::RefCell::new(None),
        }
    }

    pub fn show(&self, tray: &Tray) {
        let mut shown = self.shown.borrow_mut();
        let sender = shown.get_or_insert_with(|| serve(self.actions.clone()));
        if sender.send(tray.clone()).is_err() {
            log::warn!("the tray's thread has ended; the tray stays as it was");
        }
    }
}

/// Starts the thread that serves the tray, which shows each [`Tray`] sent to it. Connecting to
/// the session bus waits on it, never on the app's thread.
fn serve(actions: UnboundedSender<TrayAction>) -> mpsc::Sender<Tray> {
    let (sender, trays) = mpsc::channel::<Tray>();
    let started = std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            let Ok(first) = trays.recv() else {
                return;
            };
            let item = Item {
                tray: first,
                icons: icons(),
                actions,
            };
            // A panel that starts after the app (as at sign-in) shows the icon once its watcher
            // appears, rather than the app giving up on it.
            let handle = match item.assume_sni_available(true).spawn() {
                Ok(handle) => handle,
                Err(error) => {
                    log::warn!("no tray icon: {error}");
                    return;
                }
            };
            for tray in trays {
                if handle.update(|item| item.tray = tray).is_none() {
                    log::warn!("the tray's service has ended");
                    return;
                }
            }
        });
    if let Err(error) = started {
        log::error!("no tray icon: its thread could not start: {error}");
    }
    sender
}

/// The icon in each size, as the StatusNotifierItem's ARGB32 in network byte order.
fn icons() -> Vec<Icon> {
    ICONS
        .iter()
        .filter_map(|png| {
            let decoded = image::load_from_memory_with_format(png, image::ImageFormat::Png)
                .inspect_err(|error| log::error!("a tray icon could not be decoded: {error}"))
                .ok()?
                .into_rgba8();
            let (width, height) = decoded.dimensions();
            let data = decoded
                .pixels()
                .flat_map(|pixel| {
                    let [r, g, b, a] = pixel.0;
                    [a, r, g, b]
                })
                .collect();
            Some(Icon {
                width: i32::try_from(width).ok()?,
                height: i32::try_from(height).ok()?,
                data,
            })
        })
        .collect()
}

/// A dbusmenu label: an underscore marks the access key that follows, so one meant as text is
/// doubled.
fn label(text: &str) -> String {
    text.replace('_', "__")
}

struct Item {
    tray: Tray,
    icons: Vec<Icon>,
    actions: UnboundedSender<TrayAction>,
}

impl Item {
    fn send(&self, action: TrayAction) {
        // The app is gone once its receiver is, and nothing is left to act.
        let _ = self.actions.unbounded_send(action);
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        crate::APP_ID.into()
    }

    fn title(&self) -> String {
        self.tray.tooltip.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.tray.tooltip.clone(),
            ..ToolTip::default()
        }
    }

    fn text_direction(&self) -> TextDirection {
        if self.tray.right_to_left {
            TextDirection::RightToLeft
        } else {
            TextDirection::LeftToRight
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayAction::Activate);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.tray
            .items
            .iter()
            .map(|item| {
                let action = item.action();
                let activate = Box::new(move |item: &mut Item| {
                    if let Some(action) = action {
                        item.send(action);
                    }
                });
                match item {
                    TrayItem::ShowOrHide(text) | TrayItem::Quit(text) => StandardItem {
                        label: label(text),
                        activate,
                        ..StandardItem::default()
                    }
                    .into(),
                    TrayItem::Mute {
                        label: text,
                        muted,
                        enabled,
                    } => CheckmarkItem {
                        label: label(text),
                        checked: *muted,
                        enabled: *enabled,
                        activate,
                        ..CheckmarkItem::default()
                    }
                    .into(),
                    TrayItem::Separator => MenuItem::Separator,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_icon_as_argb() {
        let icons = icons();
        assert_eq!(icons.len(), ICONS.len());
        for icon in &icons {
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            assert!(icon.data.chunks(4).any(|pixel| pixel[0] == 0xff));
        }
        let widths: Vec<i32> = icons.iter().map(|icon| icon.width).collect();
        assert_eq!(widths, [16, 24, 32, 48, 64]);
    }

    #[test]
    fn keeps_underscores_as_text() {
        assert_eq!(label("Quit_Aspen"), "Quit__Aspen");
        assert_eq!(label("Hide Aspen"), "Hide Aspen");
    }
}
