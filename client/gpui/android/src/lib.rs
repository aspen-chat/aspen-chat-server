//! The GPUI client on Android. The APK's activity (`project/`, a `GameActivity`) loads this
//! library and calls [`android_main`] on a thread of its own, which becomes GPUI's main thread:
//! `gpui_platform_android` runs the activity's looper there and draws on its window.

#[cfg(target_os = "android")]
mod system_bars;

#[cfg(target_os = "android")]
use aspen_client_io::Io;
#[cfg(target_os = "android")]
use gpui_kit::*;

/// The entry point `android-activity`'s glue calls once the activity has started.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: gpui_android::AndroidApp) {
    gpui_android::init(app.clone());
    let io = match Io::new() {
        Ok(io) => io,
        Err(error) => {
            log::error!("{error}");
            return;
        }
    };
    let Some(data_dir) = app.internal_data_path() else {
        log::error!("the activity names no directory for the app's data");
        return;
    };
    let profile = match io.profile_in(&data_dir) {
        Ok(profile) => profile,
        Err(error) => {
            log::error!("{error}");
            return;
        }
    };
    Application::with_platform(gpui_android::current_platform(false))
        .with_assets(aspen_gpui::icons::Assets::default())
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = aspen_gpui::fonts::install(cx) {
                log::error!("{error}");
                cx.quit();
                return;
            }
            system_bars::follow_scheme(app, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
