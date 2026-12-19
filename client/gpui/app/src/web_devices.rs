//! The microphones and speakers the browser lists (`useAudioDevices.ts`), kept current as devices
//! come and go, and those the user's choices mean among them. Browsers name devices only once the
//! page may use the microphone, and asking shows the user a prompt, so lists the browser will not
//! name are left empty until the user presses the button that asks, or a call opens the
//! microphone.

use crate::calls::live::chosen;
use crate::sounds::can_choose_speaker;
use crate::web_page::Events;
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_webrtc::{Device, media_devices};
use futures::StreamExt as _;
use futures::future::{self, Either};
use gpui_kit::*;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DomException, MediaDeviceInfo, MediaDeviceKind, MediaStream, MediaStreamConstraints,
    MediaStreamTrack, PermissionState, PermissionStatus,
};

/// Whether the devices can be listed (`DeviceAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The user has not been asked.
    Locked,
    Granted,
    /// The user or the system refused.
    Denied,
    /// Asking found no microphone.
    Absent,
}

/// What the browser lists, named or not.
#[derive(Default, PartialEq, Eq)]
struct Listed {
    microphones: Vec<Device>,
    speakers: Vec<Device>,
    /// Whether it lists any microphone, its own entries for the default among them.
    any_microphone: bool,
    /// Whether it names the microphones, and so the speakers.
    named: bool,
}

/// The devices the browser lists, followed for as long as this is held.
pub(crate) struct WebDevices {
    /// `None` until the browser has answered.
    listed: Option<Listed>,
    /// The page's standing permission for the microphone; `None` where the browser cannot say.
    standing: Option<PermissionState>,
    /// How asking for the microphone last failed.
    refused: Option<Access>,
    _following: Task<()>,
}

impl WebDevices {
    pub(crate) fn new(cx: &mut Context<Self>) -> WebDevices {
        let following = cx.spawn(async move |devices, cx| {
            // A browser that does not know the permission's name refuses the query, and is left
            // to say through the lists alone.
            let permission = microphone_permission().await.ok();
            let mut allowed = permission
                .as_ref()
                .map(|permission| Events::of(permission, "change"));
            let mut changes = media_devices().map(|media| Events::of(&media, "devicechange"));
            loop {
                let standing = permission.as_ref().map(PermissionStatus::state);
                let told = devices.update(cx, |devices, _| devices.standing = standing);
                if told.is_err() || !read_into(&devices, cx).await {
                    return;
                }
                let changed = match (&mut changes, &mut allowed) {
                    (Some(changes), Some(allowed)) => {
                        match future::select(changes.next(), allowed.next()).await {
                            Either::Left((told, _)) | Either::Right((told, _)) => told,
                        }
                    }
                    (Some(events), None) | (None, Some(events)) => events.next().await,
                    (None, None) => None,
                };
                if changed.is_none() {
                    return;
                }
            }
        });
        WebDevices {
            listed: None,
            standing: None,
            refused: None,
            _following: following,
        }
    }

    /// `None` until the browser has answered.
    pub(crate) fn access(&self) -> Option<Access> {
        let listed = self.listed.as_ref()?;
        if listed.named {
            return Some(Access::Granted);
        }
        Some(match self.standing {
            Some(PermissionState::Granted) if listed.any_microphone => Access::Granted,
            Some(PermissionState::Granted) => Access::Absent,
            Some(PermissionState::Denied) => Access::Denied,
            _ => match self.refused {
                // A device plugged in since asking found none is worth asking for again.
                Some(Access::Absent) if listed.any_microphone => Access::Locked,
                refused => refused.unwrap_or(Access::Locked),
            },
        })
    }

    /// The microphones, and the speakers where the browser lets a page choose one; none of
    /// either until it names them.
    pub(crate) fn shown(&self) -> (Vec<Device>, Vec<Device>) {
        match (self.access(), &self.listed) {
            (Some(Access::Granted), Some(listed)) => (
                listed.microphones.clone(),
                if can_choose_speaker() {
                    listed.speakers.clone()
                } else {
                    Vec::new()
                },
            ),
            (
                Some(Access::Granted | Access::Locked | Access::Denied | Access::Absent) | None,
                _,
            ) => (Vec::new(), Vec::new()),
        }
    }

    /// Asks the user for the microphone, and reads the lists again.
    pub(crate) fn ask(&mut self, cx: &mut Context<Self>) {
        // Asked for within the press, which a browser may require.
        let asked = ask_for_microphone();
        cx.spawn(async move |devices, cx| {
            let refused = asked.await.err();
            let told = devices.update(cx, |devices, cx| {
                devices.refused = refused;
                cx.notify();
            });
            if told.is_ok() {
                read_into(&devices, cx).await;
            }
        })
        .detach();
    }

    pub(crate) fn read_again(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |devices, cx| {
            read_into(&devices, cx).await;
        })
        .detach();
    }
}

/// The id of the microphone `choice` means now; `None` for the system's default and one that is
/// gone.
pub(crate) async fn microphone_of(choice: &DeviceChoice) -> Option<String> {
    found(choice, |listed| &listed.microphones).await
}

/// The id of the speaker `choice` means now; `None` for the system's default, one that is gone,
/// and any in a browser that lets a page choose none.
pub(crate) async fn speaker_of(choice: &DeviceChoice) -> Option<String> {
    if !can_choose_speaker() {
        return None;
    }
    found(choice, |listed| &listed.speakers).await
}

async fn found(choice: &DeviceChoice, kind: fn(&Listed) -> &[Device]) -> Option<String> {
    match choice {
        DeviceChoice::Default => None,
        DeviceChoice::Named { .. } => {
            chosen(choice, kind(&read_or_none().await)).map(|device| device.id.clone())
        }
    }
}

/// Reads the devices into `devices`; whether they are still there.
async fn read_into(devices: &WeakEntity<WebDevices>, cx: &mut AsyncApp) -> bool {
    let read = read_or_none().await;
    devices
        .update(cx, |devices, cx| {
            devices.listed = Some(read);
            cx.notify();
        })
        .is_ok()
}

/// What the browser lists now, or nothing, as the log says, where it lists none to this page.
async fn read_or_none() -> Listed {
    read().await.unwrap_or_else(|error| {
        log::warn!("the browser does not list its devices: {error:?}");
        Listed::default()
    })
}

async fn read() -> Result<Listed, JsValue> {
    let mut listed = Listed::default();
    let Some(media) = media_devices() else {
        return Ok(listed);
    };
    let answered = JsFuture::from(media.enumerate_devices()?).await?;
    for device in js_sys::Array::from(&answered).iter() {
        let device: MediaDeviceInfo = device.unchecked_into();
        let (id, name) = (device.device_id(), device.label());
        let kind = match device.kind() {
            MediaDeviceKind::Audioinput => {
                listed.any_microphone = true;
                listed.named |= !name.is_empty();
                &mut listed.microphones
            }
            MediaDeviceKind::Audiooutput => &mut listed.speakers,
            _ => continue,
        };
        // The browser's own entries for the system's default, and for Windows' second one, are
        // dropped, since the app offers the default itself (`sortDevices`).
        if !matches!(id.as_str(), "" | "default" | "communications") {
            let index = u16::try_from(kind.len()).unwrap_or(u16::MAX);
            kind.push(Device { index, name, id });
        }
    }
    Ok(listed)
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
