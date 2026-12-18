//! The GPUI client in a browser. The page (`index.html`) loads this module, which draws the app
//! on a canvas through GPUI's web platform, single-threaded so the page needs no cross-origin
//! isolation and can frame other origins' embeds.

#[cfg(all(target_family = "wasm", feature = "automation"))]
mod automation;

#[cfg(target_family = "wasm")]
mod start {
    use aspen_client_io::Io;
    use gpui_kit::*;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(start)]
    pub fn start() {
        gpui_kit::platform::web_init();
        let io = match Io::new() {
            Ok(io) => io,
            Err(error) => {
                log::error!("{error}");
                return;
            }
        };
        let profile = match io.profile() {
            Ok(profile) => profile,
            Err(error) => {
                log::error!("{error}");
                return;
            }
        };
        gpui_kit::platform::single_threaded_web()
            .with_assets(aspen_gpui::icons::Assets::default())
            .run(move |cx| {
                gpui_kit::init(cx);
                if let Err(error) = aspen_gpui::fonts::install(cx) {
                    log::error!("{error}");
                    return;
                }
                gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                    #[cfg(feature = "automation")]
                    crate::automation::attach(window, cx);
                    cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
                })
                .detach_and_log_err(cx);
            });
    }
}
