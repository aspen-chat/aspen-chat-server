//! Panics a media thread catches where anyone can cause one with each datagram they send: logged
//! at most once a `Seldom` interval, with the count since, rather than once each.

use aspen_metrics::Seldom;
use std::cell::Cell;
use std::panic::PanicHookInfo;

/// What a panic caught by `quietly` is, and how often it is logged.
pub struct Quiet {
    /// The line logged before the panic, with the count since the last.
    pub what: &'static str,
    pub seldom: Seldom,
}

thread_local! {
    /// The `Quiet` of the `quietly` running on this thread.
    static QUIET: Cell<Option<&'static Quiet>> = const { Cell::new(None) };
}

/// Runs `f`, catching a panic, for which it is `None`, as `connection::caught` does; the panic
/// hook `install_panic_hook` installs passes over the panic unless `quiet.seldom` says it is time
/// to log one.
pub fn quietly<T>(quiet: &'static Quiet, f: impl FnOnce() -> T) -> Option<T> {
    let outer = QUIET.replace(Some(quiet));
    let caught = crate::connection::caught(f);
    QUIET.set(outer);
    caught
}

/// Wraps the panic hook installed now in one that passes over a panic `quietly` catches, except
/// when its `Seldom` says it is time to log one: that one is logged with the count since, then
/// given to the hook installed now, which writes its message and place as it would. Every other
/// panic goes to that hook unchanged. A process calls it once, after installing its own hook.
pub fn install_panic_hook() {
    let installed = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        if let Some(quiet) = QUIET.get() {
            let Some(since) = quiet.seldom.count() else {
                return;
            };
            tracing::error!("{} ({since} since last logged)", quiet.what);
        }
        installed(info);
    }));
}
