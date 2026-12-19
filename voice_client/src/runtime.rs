//! The tasks, timers, and clocks the engine runs on: tokio's, on the thread the engine keeps, and
//! in a browser the page's own event loop, where no runtime runs and the standard library's clocks
//! panic. Both have tokio's names and signatures, so the rest of the engine reads the same on each.

#[cfg(not(target_family = "wasm"))]
pub(crate) use native::*;
#[cfg(target_family = "wasm")]
pub(crate) use web::*;

#[cfg(not(target_family = "wasm"))]
mod native {
    pub(crate) use std::time::{SystemTime, UNIX_EPOCH};
    pub(crate) use tokio::spawn;
    pub(crate) use tokio::time::{Instant, sleep, timeout};
}

#[cfg(target_family = "wasm")]
mod web {
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::sync::oneshot;
    pub(crate) use wasmtimer::std::{Instant, SystemTime, UNIX_EPOCH};
    pub(crate) use wasmtimer::tokio::{sleep, timeout};

    /// A task's answer, as `tokio::task::JoinHandle` gives it; dropping it lets the task run on.
    pub(crate) struct JoinHandle<T>(oneshot::Receiver<T>);

    impl<T> Future for JoinHandle<T> {
        type Output = Result<T, oneshot::error::RecvError>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            Pin::new(&mut self.0).poll(cx)
        }
    }

    pub(crate) fn spawn<T: 'static>(task: impl Future<Output = T> + 'static) -> JoinHandle<T> {
        let (answer, answered) = oneshot::channel();
        wasm_bindgen_futures::spawn_local(async move {
            let _ = answer.send(task.await);
        });
        JoinHandle(answered)
    }
}
