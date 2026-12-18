//! The speakers the browser lists, for Settings' choice of the one notification sounds play
//! through (`useAudioDevices.ts`), kept current as devices come and go. Browsers name devices only
//! once the page may use the microphone, and asking shows the user a prompt, so a list the browser
//! will not name is left empty until the user presses the button that asks.

use super::web_speaker::can_choose_device;
use crate::device_choice::{self, Choice, Listed, notification_defaults};
use crate::theme::ActiveTokens as _;
use crate::web_page::Events;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{DeviceChoice, NOTIFICATION_OUTPUT, NotificationChoice};
use aspen_client_core::sync::Sync;
use futures::StreamExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::v_flex;
use gpui_kit::*;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DomException, MediaDeviceInfo, MediaDeviceKind, MediaDevices, MediaStream,
    MediaStreamConstraints, MediaStreamTrack, PermissionState, PermissionStatus,
};

/// A speaker as the browser lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Speaker {
    pub(super) id: String,
    pub(super) name: String,
}

/// Whether the speakers can be listed (`DeviceAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    /// The user has not been asked.
    Locked,
    Granted,
    /// The user or the system refused.
    Denied,
    /// Asking found no microphone.
    Absent,
}

/// What the browser lists: the speakers, and what it shows of the microphones, whose names say
/// whether it names devices at all.
#[derive(Default, PartialEq, Eq)]
struct Devices {
    speakers: Vec<Speaker>,
    microphones: usize,
    named: bool,
}

pub(crate) struct Speakers {
    devices: Devices,
    /// The page's standing permission for the microphone; `None` where the browser cannot say.
    standing: Option<PermissionState>,
    /// How asking for the microphone last failed.
    refused: Option<Access>,
    _following: Task<()>,
    _permission: Task<()>,
}

impl Speakers {
    pub(crate) fn new(cx: &mut Context<Self>) -> Speakers {
        let following = cx.spawn(async move |speakers, cx| {
            let Some(media) = media_devices() else {
                return;
            };
            let mut changes = Events::of(&media, "devicechange");
            loop {
                if !read_into(&speakers, cx).await {
                    return;
                }
                if changes.next().await.is_none() {
                    return;
                }
            }
        });
        let permission = cx.spawn(async move |speakers, cx| {
            // A browser that does not know the permission's name refuses the query, and is left
            // to say through the list alone.
            let Ok(status) = microphone_permission().await else {
                return;
            };
            let mut changes = Events::of(&status, "change");
            loop {
                let told = speakers.update(cx, |speakers, cx| {
                    speakers.standing = Some(status.state());
                    cx.notify();
                });
                if told.is_err() || changes.next().await.is_none() {
                    return;
                }
            }
        });
        Speakers {
            devices: Devices::default(),
            standing: None,
            refused: None,
            _following: following,
            _permission: permission,
        }
    }

    fn access(&self) -> Access {
        let listed = self.devices.microphones > 0;
        if self.devices.named {
            return Access::Granted;
        }
        match self.standing {
            Some(PermissionState::Granted) if listed => Access::Granted,
            Some(PermissionState::Granted) => Access::Absent,
            Some(PermissionState::Denied) => Access::Denied,
            _ => match self.refused {
                // A device plugged in since asking found none is worth asking for again.
                Some(Access::Absent) if listed => Access::Locked,
                refused => refused.unwrap_or(Access::Locked),
            },
        }
    }

    /// Asks the user for the microphone, whose permission names the devices, and lists them.
    fn ask(&mut self, cx: &mut Context<Self>) {
        // Asked for within the press, which a browser may require.
        let asked = ask_for_microphone();
        cx.spawn(async move |speakers, cx| {
            let refused = asked.await.err();
            let told = speakers.update(cx, |speakers, cx| {
                speakers.refused = refused;
                cx.notify();
            });
            if told.is_ok() {
                read_into(&speakers, cx).await;
            }
        })
        .detach();
    }

    fn choices(&self, sync: &Sync) -> Vec<Choice> {
        let held = sync.preferences().device(&NOTIFICATION_OUTPUT);
        let speakers: &[Speaker] = match self.access() {
            Access::Granted if can_choose_device() => &self.devices.speakers,
            Access::Granted | Access::Locked | Access::Denied | Access::Absent => &[],
        };
        let found = match &held {
            NotificationChoice::Device(device) => resolve(device, speakers),
            NotificationChoice::SameAsVoice => None,
        };
        let listed: Vec<Listed> = speakers
            .iter()
            .map(|speaker| Listed {
                id: &speaker.id,
                name: &speaker.name,
            })
            .collect();
        device_choice::choices(
            held,
            found.as_deref(),
            notification_defaults(),
            &listed,
            |place| tr::settings::unnamed_speaker((place + 1).to_string()),
        )
    }
}

/// Settings' choice of the speaker notification sounds play through, under what stands in for the
/// list while the browser names no devices (`AccessNotice`).
pub(crate) fn notification_speaker(
    sync: &Sync,
    speakers: &Entity<Speakers>,
    cx: &App,
) -> AnyElement {
    let held = speakers.read(cx);
    let items = {
        let (sync, speakers) = (sync.clone(), speakers.clone());
        move |menu: PopupMenu, cx: &App| {
            let sync = sync.clone();
            let offered = speakers.read(cx).choices(&sync);
            device_choice::with_choices(menu, offered, move |choice, _| {
                sync.set_device_preference(&NOTIFICATION_OUTPUT, choice);
            })
        }
    };
    let listed = speakers.clone();
    let opened = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
        let again = items.clone();
        cx.observe_in(&listed, window, move |menu, _, window, cx| {
            menu.refresh(window, cx, |menu, _, cx| again(menu, cx));
        })
        .detach();
        items(menu, cx)
    };
    let notice = if can_choose_device() {
        match held.access() {
            Access::Granted => None,
            Access::Locked => Some((tr::settings::microphone_locked(), true)),
            Access::Denied => Some((tr::settings::microphone_denied(), false)),
            Access::Absent => Some((tr::settings::no_microphone(), false)),
        }
    } else {
        Some((tr::settings::output_unsupported(), false))
    };
    let ink = cx.tokens().ink_muted;
    let asking = speakers.clone();
    v_flex()
        .gap_2()
        .child(device_choice::select(
            "notification-speaker",
            tr::settings::notification_output(),
            &held.choices(sync),
            opened,
        ))
        .children(notice.map(|(words, asks)| {
            v_flex()
                .gap_1p5()
                .items_start()
                .child(div().text_sm().text_color(ink).child(words))
                .children(asks.then(|| {
                    Button::new("settings-allow-microphone")
                        .outline()
                        .label(tr::settings::allow_microphone())
                        .on_click(move |_, _, cx| {
                            asking.update(cx, |speakers, cx| speakers.ask(cx));
                        })
                }))
        }))
        .into_any_element()
}

/// The id of the speaker of `speakers` that `choice` means, `None` for the system's default and
/// one that is gone.
pub(super) fn resolve(choice: &DeviceChoice, speakers: &[Speaker]) -> Option<String> {
    choice
        .resolve(
            speakers
                .iter()
                .map(|speaker| (speaker.id.as_str(), speaker.name.as_str())),
        )
        .map(str::to_owned)
}

/// The speakers the browser lists now; none on a page it lists no devices to.
pub(super) async fn listed() -> Result<Vec<Speaker>, JsValue> {
    Ok(read().await?.speakers)
}

/// Reads the devices into `speakers`; whether they are still there.
async fn read_into(speakers: &WeakEntity<Speakers>, cx: &mut AsyncApp) -> bool {
    let read = match read().await {
        Ok(read) => read,
        Err(error) => {
            log::warn!("the browser does not list its devices: {error:?}");
            Devices::default()
        }
    };
    speakers
        .update(cx, |speakers, cx| {
            if speakers.devices != read {
                speakers.devices = read;
                cx.notify();
            }
        })
        .is_ok()
}

async fn read() -> Result<Devices, JsValue> {
    let mut devices = Devices::default();
    let Some(media) = media_devices() else {
        return Ok(devices);
    };
    let listed = JsFuture::from(media.enumerate_devices()?).await?;
    for device in js_sys::Array::from(&listed).iter() {
        let device: MediaDeviceInfo = device.unchecked_into();
        let (id, name) = (device.device_id(), device.label());
        match device.kind() {
            MediaDeviceKind::Audioinput => {
                devices.microphones += 1;
                devices.named |= !name.is_empty();
            }
            // The browser's own entries for the system's default, and for Windows' second one,
            // are dropped, since the app offers the default itself (`sortDevices`).
            MediaDeviceKind::Audiooutput
                if !matches!(id.as_str(), "" | "default" | "communications") =>
            {
                devices.speakers.push(Speaker { id, name });
            }
            _ => {}
        }
    }
    Ok(devices)
}

/// The browser's devices; `None` on a page it gives none to, as one served over plain HTTP.
fn media_devices() -> Option<MediaDevices> {
    let devices = web_sys::window()?.navigator().media_devices().ok()?;
    (!devices.is_undefined()).then_some(devices)
}

async fn microphone_permission() -> Result<PermissionStatus, JsValue> {
    let navigator = web_sys::window()
        .ok_or("this page has no window")?
        .navigator();
    let asked = js_sys::Object::new();
    js_sys::Reflect::set(&asked, &"name".into(), &"microphone".into())?;
    let status = JsFuture::from(navigator.permissions()?.query(&asked)?).await?;
    Ok(status.unchecked_into())
}

/// Asks for the microphone at once, and answers how that went; what it records is let go of.
fn ask_for_microphone() -> impl Future<Output = Result<(), Access>> {
    let asked = media_devices().and_then(|media| {
        let wanted = MediaStreamConstraints::new();
        wanted.set_audio(&JsValue::TRUE);
        media.get_user_media_with_constraints(&wanted).ok()
    });
    async move {
        let stream = JsFuture::from(asked.ok_or(Access::Denied)?)
            .await
            .map_err(|error| {
                let none = error
                    .dyn_ref::<DomException>()
                    .is_some_and(|error| error.name() == "NotFoundError");
                if none { Access::Absent } else { Access::Denied }
            })?;
        let stream: MediaStream = stream.unchecked_into();
        for track in stream.get_tracks().iter() {
            track.unchecked_into::<MediaStreamTrack>().stop();
        }
        Ok(())
    }
}
