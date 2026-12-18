//! SIGTERM, which ends the app from outside: the session's manager sends it as the session ends,
//! systemd as the machine shuts down, and `kill` by default. The app hears it as a stream and
//! quits (`aspen_gpui::background::terminated`), as Chromium does, rather than dying where it
//! stands: on its way out, a close the system asks of its window closes it instead of hiding it.

use async_signal::{Signal, Signals};
use futures::stream::{self, BoxStream, StreamExt as _};

/// Each SIGTERM the process receives from now on, which no longer ends it unheard. Empty, and
/// SIGTERM left to end the process, where the handler cannot be installed.
pub fn listen() -> BoxStream<'static, ()> {
    match Signals::new([Signal::Term]) {
        Ok(signals) => signals.map(|_| ()).boxed(),
        Err(error) => {
            log::warn!("SIGTERM will end the app without its quitting: {error}");
            stream::empty().boxed()
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use futures::executor::block_on;

    /// A SIGTERM sent to the running process arrives on the stream, and the process lives on to
    /// quit as it will.
    #[test]
    fn sigterm_arrives_rather_than_ending_the_process() {
        let mut terminations = super::listen();
        // SAFETY: `raise` sends a signal to this process, whose handler `listen` installed.
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        assert_eq!(block_on(terminations.next()), Some(()));
    }
}
