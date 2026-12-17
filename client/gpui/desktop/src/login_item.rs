//! Opening at sign-in on macOS: the app registers itself as a login item through
//! `SMAppService.mainAppService`, which System Settings' Login Items lists under the bundle's name,
//! and a launch at sign-in is told apart by the Apple event that opened it, as the Electron app's
//! `wasOpenedAtLogin` tells it. `SMAppService` is macOS 13's; on 12 the choice is not offered.

use objc2_core_services::{
    kAEOpenApplication, kCoreEventClass, keyAELaunchedAsLogInItem, keyAEPropData,
};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSBundle};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// The login item to register: the app itself, which only a bundle can be registered as.
fn service() -> Option<objc2::rc::Retained<SMAppService>> {
    if !objc2::available!(macos = 13.0) || NSBundle::mainBundle().bundleIdentifier().is_none() {
        return None;
    }
    // SAFETY: called on macOS 13 or later, from a bundle, as the class requires.
    Some(unsafe { SMAppService::mainAppService() })
}

/// Whether the app opens at sign-in; `None` where it cannot (macOS 12, or a bare executable).
/// A login item the reader turned off in System Settings reads as not set, since it does not
/// open.
pub fn is_set() -> Option<bool> {
    let service = service()?;
    // SAFETY: `service` is a live `SMAppService`.
    Some(unsafe { service.status() } == SMAppServiceStatus::Enabled)
}

pub fn set(open: bool) -> Result<(), String> {
    let service = service().ok_or("this is not a macOS 13 app bundle")?;
    // SAFETY: `service` is a live `SMAppService`; registering and unregistering it may be asked
    // from any thread.
    unsafe {
        let done = if open {
            service.registerAndReturnError()
        } else {
            service.unregisterAndReturnError()
        };
        if open && service.status() == SMAppServiceStatus::RequiresApproval {
            // The reader turned it off in System Settings before, and only they can turn it on
            // again there: show them where.
            SMAppService::openSystemSettingsLoginItems();
        }
        done.map_err(|error| error.localizedDescription().to_string())
    }
}

/// Whether the system opened the app as a login item. Read while the app finishes launching,
/// inside `Application::run`, when the event that opened it is the one being handled.
pub fn launched_at_login() -> bool {
    opened_at_login(
        NSAppleEventManager::sharedAppleEventManager()
            .currentAppleEvent()
            .as_deref(),
    )
}

/// Whether `event` opens the app as a login item: an open-application event whose property data
/// says so.
fn opened_at_login(event: Option<&NSAppleEventDescriptor>) -> bool {
    event.is_some_and(|event| {
        event.eventClass() == kCoreEventClass
            && event.eventID() == kAEOpenApplication
            && event
                .paramDescriptorForKeyword(keyAEPropData)
                .is_some_and(|data| data.enumCodeValue() == keyAELaunchedAsLogInItem)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_application(data: Option<u32>) -> objc2::rc::Retained<NSAppleEventDescriptor> {
        let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            kCoreEventClass,
            kAEOpenApplication,
            None,
            0,
            0,
        );
        if let Some(code) = data {
            event.setParamDescriptor_forKeyword(
                &NSAppleEventDescriptor::descriptorWithEnumCode(code),
                keyAEPropData,
            );
        }
        event
    }

    #[test]
    fn a_launch_at_sign_in_is_told_by_its_event() {
        assert!(opened_at_login(Some(&open_application(Some(
            keyAELaunchedAsLogInItem
        )))));
        assert!(!opened_at_login(Some(&open_application(None))));
        // Any other launch: a reopen, which macOS sends a running app's Dock icon click as.
        assert!(!opened_at_login(Some(&open_application(Some(
            u32::from_be_bytes(*b"rapp")
        )))));
        assert!(!opened_at_login(None));
    }

    #[test]
    fn a_bare_executable_offers_no_login_item() {
        // The test runs outside any bundle, as `cargo run` does.
        assert_eq!(is_set(), None);
        assert!(set(true).is_err());
    }
}
