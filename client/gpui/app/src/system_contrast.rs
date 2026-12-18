//! The system's contrast preference, which Contrast: System follows (`theme::Choices::contrast`),
//! as the web client follows `prefers-contrast: more`. Each platform's `read` tells the contrast
//! asked for, the current one first and then each change, until told to stop. Linux reads the XDG
//! desktop portal's `org.freedesktop.appearance` `contrast`, and the web build asks the browser,
//! which says what its system asks for (`prefers-contrast`); macOS, Windows, and the rest read
//! nothing yet (GPUI reports no contrast setting), so System draws Standard there.

use crate::theme::{self, Contrast, Look};
use gpui_kit::*;

/// The contrast the system asks for; Standard until it says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemContrast(pub Contrast);

impl Global for SystemContrast {}

/// Follows the system's contrast for as long as the task is held, drawing `window` again in it
/// whenever it changes.
pub fn follow<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        platform::read(|contrast| {
            cx.update(|window, cx| {
                if cx.try_global::<SystemContrast>().map(|system| system.0) == Some(contrast) {
                    return;
                }
                cx.set_global(SystemContrast(contrast));
                let choices = cx.global::<Look>().choices;
                theme::apply(choices, window.appearance(), cx);
            })
            .is_ok()
        })
        .await
    })
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ashpd::desktop::settings::{Contrast as Asked, Settings};
    use futures::StreamExt as _;

    /// Tells `told` the portal's contrast, then each change, while it answers true. A desktop
    /// with no portal, or one that refuses the read, asks for nothing, which is no failure the
    /// reader can act on: it is logged once and read as Standard.
    pub async fn read(mut told: impl FnMut(Contrast) -> bool) {
        if let Err(error) = watch(&mut told).await {
            log::info!("the desktop portal says no contrast preference: {error}");
            told(Contrast::Standard);
        }
    }

    async fn watch(told: &mut impl FnMut(Contrast) -> bool) -> ashpd::Result<()> {
        let settings = Settings::new().await?;
        let changes = settings.receive_contrast_changed().await?;
        if !told(drawn(settings.contrast().await?)) {
            return Ok(());
        }
        let mut changes = std::pin::pin!(changes);
        while let Some(asked) = changes.next().await {
            if !told(drawn(asked)) {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn drawn(asked: Asked) -> Contrast {
        match asked {
            Asked::NoPreference => Contrast::Standard,
            Asked::High => Contrast::More,
        }
    }
}

#[cfg(target_family = "wasm")]
mod platform {
    use super::*;
    use crate::web_page::MediaQuery;
    use futures::StreamExt as _;

    pub async fn read(mut told: impl FnMut(Contrast) -> bool) {
        let Some(more) = MediaQuery::new("(prefers-contrast: more)") else {
            return;
        };
        let mut changes = more.changes();
        while told(if more.matches() {
            Contrast::More
        } else {
            Contrast::Standard
        }) && changes.next().await.is_some()
        {}
    }
}

#[cfg(not(any(target_os = "linux", target_family = "wasm")))]
mod platform {
    use super::*;

    pub async fn read(_told: impl FnMut(Contrast) -> bool) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::platform::drawn;
    use crate::theme::Contrast;
    use ashpd::desktop::settings::Contrast as Asked;

    #[test]
    fn the_portals_high_contrast_draws_more() {
        assert_eq!(drawn(Asked::High), Contrast::More);
        assert_eq!(drawn(Asked::NoPreference), Contrast::Standard);
    }
}
