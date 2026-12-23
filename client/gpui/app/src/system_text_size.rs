//! The system's text size, which every text sized in rems follows as the platforms' own apps'
//! text follows it: type grows and shrinks, while spacing, icons, and pictures keep their sizes
//! and the layout is not zoomed (`Window::set_base_text_scale`, the `gpui` fork's; the message
//! text size multiplies it inside messages). See `client/docs/architecture/gpui-client.md`.
//!
//! GPUI's platform says the factor (`App::text_scale_factor`) and when it changes. On Linux under
//! Wayland that is the XDG desktop portal's `org.gnome.desktop.interface` `text-scaling-factor`:
//! GNOME's Large Text and its text scaling set it, and on KDE Plasma `kde-gtk-config` writes it,
//! read through the GTK portal. Under X11 the desktop folds the same setting into `Xft.dpi`, which
//! GPUI draws the whole window at, so the factor here stays 1. In a browser it is the text size its
//! reader chose, which the page's root font size follows. On macOS it is Accessibility's Text size,
//! each notch's factor being the body size Apple's own apps give it over the default's (the
//! `gpui_platform_macos` fork's `text_size`). Windows reports none: the factor is 1 there.

use gpui_kit::*;

/// The factor the system's text size sets, 1 where it sets none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemTextSize(pub f32);

impl Global for SystemTextSize {}

/// The factor text follows now, 1 before [`install`].
pub fn factor(cx: &App) -> f32 {
    cx.try_global::<SystemTextSize>()
        .map_or(1., |system| system.0)
}

/// Follows the platform's text size from now on, drawing every window again when it changes.
/// Called once, before the first window draws.
pub fn install(cx: &mut App) {
    if cx.has_global::<SystemTextSize>() {
        return;
    }
    set(cx.text_scale_factor(), cx);
    cx.on_text_scale_factor_change(|cx| {
        let factor = cx.text_scale_factor();
        set(factor, cx);
    })
    .detach();
}

/// Draws text at `factor` from now on, until the platform says otherwise: what the platform
/// reports, or a driver's choice where the platform reports nothing.
pub fn set(factor: f32, cx: &mut App) {
    let factor = if factor.is_finite() && factor > 0. {
        factor
    } else {
        1.
    };
    if cx
        .try_global::<SystemTextSize>()
        .is_some_and(|system| system.0 == factor)
    {
        return;
    }
    cx.set_global(SystemTextSize(factor));
    cx.refresh_windows();
}

/// Gives `window` the factor, called as it is drawn.
pub fn apply(window: &mut Window, cx: &App) {
    window.set_base_text_scale(factor(cx));
}

#[cfg(test)]
mod tests {
    use super::{apply, factor, set};
    use gpui_kit::{
        Context, IntoElement, Render, TestAppContext, TextScale, TextStyleRefinement, Window, div,
        px, relative, rems,
    };

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// The system's factor scales text sized in rems, with its line height, on top of whatever
    /// scale a part of the window sets (the message text size); text sized in pixels keeps its
    /// size, and a factor that is not finite and above zero is 1.
    #[gpui_kit::test]
    fn the_systems_size_scales_text_in_rems_and_nothing_else(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Empty);
        window
            .update(cx, |_, window, cx| {
                window.set_rem_size(px(16.));
                set(1.25, cx);
                apply(window, cx);
                window.set_base_text_style(TextStyleRefinement {
                    font_size: Some(rems(1.).into()),
                    line_height: Some(relative(1.5)),
                    ..Default::default()
                });
                let style = window.text_style();
                assert_eq!(style.font_size, px(20.).into());
                assert_eq!(style.line_height_in_pixels(px(16.)), px(30.));
                let scaled = TextScale {
                    size: 2.,
                    line_height: 1.2,
                };
                let both = window.with_text_scale(scaled, |window| window.text_style());
                assert_eq!(both.font_size, px(40.).into());
                assert_eq!(both.line_height_in_pixels(px(16.)), px(72.));
                window.set_base_text_style(TextStyleRefinement {
                    font_size: Some(px(13.).into()),
                    ..Default::default()
                });
                assert_eq!(window.text_style().font_size, px(13.).into());
                for unusable in [0., -1., f32::NAN, f32::INFINITY] {
                    set(unusable, cx);
                    assert_eq!(factor(cx), 1.);
                    apply(window, cx);
                    assert_eq!(window.base_text_scale(), 1.);
                }
            })
            .unwrap();
    }
}
