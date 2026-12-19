//! The microphones, speakers, and cameras the browser lists (`useAudioDevices.ts`), kept current
//! as devices come and go, and those the user's choices mean among them. Browsers name microphones
//! and speakers only once the page may use the microphone, and cameras once it may use the camera,
//! and asking shows the user a prompt, so a list the browser will not name is left empty until the
//! user presses the button that asks, or a call opens the device.

use crate::calls::live::{Devices, chosen};
use crate::sounds::can_choose_speaker;
use crate::web_page::Events;
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_webrtc::{Device, media_devices};
use futures::StreamExt as _;
use futures::stream;
use gpui_kit::*;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DomException, MediaDeviceInfo, MediaDeviceKind, MediaStream, MediaStreamConstraints,
    MediaStreamTrack, PermissionState, PermissionStatus,
};

/// What the user allows a page, which names the devices of it (`DeviceKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Which names the speakers too.
    Microphone,
    Camera,
}

impl Permission {
    /// The browser's name for it.
    fn name(self) -> &'static str {
        match self {
            Permission::Microphone => "microphone",
            Permission::Camera => "camera",
        }
    }
}

/// Whether the devices a permission names can be listed (`DeviceAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The user has not been asked.
    Locked,
    Granted,
    /// The user or the system refused.
    Denied,
    /// Asking found no such device.
    Absent,
}

/// What the browser lists, named or not.
#[derive(Default, PartialEq, Eq)]
struct Listed {
    microphones: Vec<Device>,
    speakers: Vec<Device>,
    cameras: Vec<Device>,
    microphone: Found,
    camera: Found,
}

/// What the browser lists of the devices a permission names.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Found {
    /// Whether it lists any, its own entries for the default among them.
    any: bool,
    /// Whether it names them.
    named: bool,
}

impl Found {
    fn take(&mut self, name: &str) {
        self.any = true;
        self.named |= !name.is_empty();
    }
}

/// What is known of a permission beside the devices it names.
#[derive(Default)]
struct Answered {
    /// The page's standing permission; `None` where the browser cannot say.
    standing: Option<PermissionState>,
    /// How asking for it last failed.
    refused: Option<Access>,
}

/// The devices the browser lists, followed for as long as this is held.
pub(crate) struct WebDevices {
    /// `None` until the browser has answered.
    listed: Option<Listed>,
    microphone: Answered,
    camera: Answered,
    _following: Task<()>,
}

impl WebDevices {
    pub(crate) fn new(cx: &mut Context<Self>) -> WebDevices {
        let following = cx.spawn(async move |devices, cx| {
            // A browser that does not know the permission's name refuses the query, and is left
            // to say through the lists alone.
            let microphone = standing_permission(Permission::Microphone).await.ok();
            let camera = standing_permission(Permission::Camera).await.ok();
            let mut changes = stream::select_all(
                media_devices()
                    .map(|media| Events::of(&media, "devicechange"))
                    .into_iter()
                    .chain(
                        [&microphone, &camera]
                            .into_iter()
                            .flatten()
                            .map(|permission| Events::of(permission, "change")),
                    ),
            );
            loop {
                let told = devices.update(cx, |devices, _| {
                    devices.microphone.standing = microphone.as_ref().map(PermissionStatus::state);
                    devices.camera.standing = camera.as_ref().map(PermissionStatus::state);
                });
                if told.is_err() || !read_into(&devices, cx).await {
                    return;
                }
                if changes.next().await.is_none() {
                    return;
                }
            }
        });
        WebDevices {
            listed: None,
            microphone: Answered::default(),
            camera: Answered::default(),
            _following: following,
        }
    }

    /// Whether what `permission` names can be listed; `None` until the browser has answered.
    pub(crate) fn access(&self, permission: Permission) -> Option<Access> {
        let listed = self.listed.as_ref()?;
        let (found, answered) = match permission {
            Permission::Microphone => (listed.microphone, &self.microphone),
            Permission::Camera => (listed.camera, &self.camera),
        };
        if found.named {
            return Some(Access::Granted);
        }
        Some(match answered.standing {
            Some(PermissionState::Granted) if found.any => Access::Granted,
            Some(PermissionState::Granted) => Access::Absent,
            Some(PermissionState::Denied) => Access::Denied,
            _ => match answered.refused {
                // A device plugged in since asking found none is worth asking for again.
                Some(Access::Absent) if found.any => Access::Locked,
                refused => refused.unwrap_or(Access::Locked),
            },
        })
    }

    /// The devices the browser names, the speakers among them only where it lets a page choose
    /// one.
    pub(crate) fn shown(&self) -> Devices {
        let (microphone, camera) = (
            self.access(Permission::Microphone),
            self.access(Permission::Camera),
        );
        let mut shown = Devices {
            microphone,
            camera,
            ..Devices::default()
        };
        if let Some(listed) = &self.listed {
            if microphone == Some(Access::Granted) {
                shown.microphones = listed.microphones.clone();
                if can_choose_speaker() {
                    shown.speakers = listed.speakers.clone();
                }
            }
            if camera == Some(Access::Granted) {
                shown.cameras = listed.cameras.clone();
            }
        }
        shown
    }

    /// Asks the user for `permission`, and reads the lists again.
    pub(crate) fn ask(&mut self, permission: Permission, cx: &mut Context<Self>) {
        // Asked for within the press, which a browser may require.
        let asked = ask_for(permission);
        cx.spawn(async move |devices, cx| {
            let refused = asked.await.err();
            let told = devices.update(cx, |devices, cx| {
                let answered = match permission {
                    Permission::Microphone => &mut devices.microphone,
                    Permission::Camera => &mut devices.camera,
                };
                answered.refused = refused;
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

/// The id of the camera `choice` means now; `None` for the browser's own choice and one that is
/// gone.
pub(crate) async fn camera_of(choice: &DeviceChoice) -> Option<String> {
    found(choice, |listed| &listed.cameras).await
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
                listed.microphone.take(&name);
                &mut listed.microphones
            }
            MediaDeviceKind::Audiooutput => &mut listed.speakers,
            MediaDeviceKind::Videoinput => {
                listed.camera.take(&name);
                &mut listed.cameras
            }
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

async fn standing_permission(permission: Permission) -> Result<PermissionStatus, JsValue> {
    let navigator = web_sys::window()
        .ok_or("this page has no window")?
        .navigator();
    let asked = js_sys::Object::new();
    js_sys::Reflect::set(&asked, &"name".into(), &permission.name().into())?;
    let status = JsFuture::from(navigator.permissions()?.query(&asked)?).await?;
    Ok(status.unchecked_into())
}

/// Asks for `permission` at once, and answers how that went; what it captures is let go of.
fn ask_for(permission: Permission) -> impl Future<Output = Result<(), Access>> {
    let asked = media_devices().and_then(|media| {
        let wanted = MediaStreamConstraints::new();
        match permission {
            Permission::Microphone => wanted.set_audio(&JsValue::TRUE),
            Permission::Camera => wanted.set_video(&JsValue::TRUE),
        }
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
