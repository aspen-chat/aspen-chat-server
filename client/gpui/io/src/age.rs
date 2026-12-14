//! The device's own answer to how old its user is, which the age gate asks before the person
//! (`aspen_client_core::age_gate`, `client/docs/architecture/age-gate.md`).

use aspen_client_core::age_gate::AgeSignal;
use futures::future::LocalBoxFuture;

impl crate::Io {
    /// Asks the device for its user's age, once each time the app starts; `None` where this
    /// device cannot be asked, and the person's own answer decides.
    ///
    /// Every build gives `None`. The desktop and the web have no such signal. The iOS and Android
    /// builds do not ask theirs, which the TypeScript client's `AspenAgePlugin` asks on each
    /// (Declared Age Range on iOS 26 and later, for a range with one gate at 18; Play Age Signals
    /// on Android, judged by the band's lower bound), so their person is asked as the desktop's
    /// is.
    pub fn ask_age(&self) -> Option<LocalBoxFuture<'static, AgeSignal>> {
        None
    }
}
