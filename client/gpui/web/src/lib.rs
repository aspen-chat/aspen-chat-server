//! The GPUI client in a browser. The page (`index.html`) loads this module, which draws the app
//! on a canvas through GPUI's web platform, single-threaded so the page needs no cross-origin
//! isolation and can frame other origins' embeds.

#[cfg(all(target_family = "wasm", feature = "automation"))]
mod automation;
#[cfg(target_family = "wasm")]
mod failure;

#[cfg(target_family = "wasm")]
mod shipped {
    include!(concat!(env!("OUT_DIR"), "/shipped.rs"));
}

#[cfg(target_family = "wasm")]
mod start {
    use crate::failure::{self, Reason};
    use aspen_client_io::Io;
    use gpui_kit::platform::WebBackendPreference;
    use gpui_kit::web::{CanvasFontFallback, WebPlatform};
    use gpui_kit::*;
    use std::rc::Rc;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(raw_module = "./worker_address.js")]
    extern "C" {
        /// Where `build.py` laid this build's worker (`client/gpui/worker`).
        fn worker_address() -> String;
    }

    #[wasm_bindgen(start)]
    pub fn start() {
        gpui_kit::platform::web_init();
        failure::show_panics();
        aspen_client_io::work_at(&worker_address());
        if let Err(error) = run() {
            not_loaded(&error);
        }
    }

    fn run() -> Result<(), String> {
        let io = Io::new()?;
        let profile = io.profile()?;
        // As `gpui_kit::platform::single_threaded_web` makes it, but for what the browser's own
        // fonts draw: whatever none of Aspen's does, not emoji alone, as they do for the
        // TypeScript client.
        let platform = WebPlatform::new_with_backend_and_font_fallback(
            false,
            WebBackendPreference::Auto,
            CanvasFontFallback::EveryGrapheme,
        )
        .on_graphics_unavailable(|| failure::show(Reason::NoGraphics));
        Application::with_platform(Rc::new(platform))
            .with_assets(aspen_gpui::icons::Assets)
            .run(move |cx| {
                gpui_kit::init(cx);
                failure::follow(cx);
                aspen_gpui::about::install(&crate::shipped::SHIPPED, cx);
                if let Err(error) = aspen_gpui::fonts::install(cx) {
                    return not_loaded(&error);
                }
                let opened =
                    gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                        #[cfg(feature = "automation")]
                        crate::automation::attach(window, cx);
                        cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
                    });
                cx.spawn(async move |_| {
                    if let Err(error) = opened.await {
                        not_loaded(&error);
                    }
                })
                .detach();
            });
        Ok(())
    }

    fn not_loaded(error: &impl std::fmt::Display) {
        log::error!("the app could not start: {error}");
        failure::show(Reason::NotLoaded);
    }
}
