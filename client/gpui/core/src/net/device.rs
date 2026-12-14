use super::Runtime;
use aspen_limits::puzzle::Search;
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// The header a request without a session presents its device credential in.
pub const DEVICE_HEADER: &str = "aspen-device";
/// The header an answer renews the device credential in, past half its life.
pub const RENEWAL_HEADER: &str = "aspen-device-credential";

/// The hardest puzzle a client solves: 256 times the usual twenty bits' work, minutes on a
/// phone. A deployment asking for more is treated as unreachable rather than let keep a core
/// busy. The TypeScript client's `MAX_PUZZLE_BITS`.
pub const MAX_PUZZLE_BITS: u8 = 28;

/// How long a client works on one puzzle before giving the deployment up as unreachable. The
/// TypeScript client's `PUZZLE_TIME_LIMIT_MS`.
pub const PUZZLE_TIME_LIMIT: Duration = Duration::from_secs(60);

/// Why a device credential was not earned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PuzzleRefusal {
    /// The deployment asked for more than [`MAX_PUZZLE_BITS`].
    TooHard { bits: i64 },
    /// It was not solved within [`PUZZLE_TIME_LIMIT`].
    TooSlow,
}

/// Where a deployment's device credential is kept. It outlives sign-outs: it stands for this
/// device, not for who is signed in.
pub trait DeviceCredentialStore {
    fn load(&self) -> Option<String>;
    fn save(&self, credential: &str);
}

#[derive(Default)]
pub struct MemoryDeviceCredentialStore(RefCell<Option<String>>);

impl DeviceCredentialStore for MemoryDeviceCredentialStore {
    fn load(&self) -> Option<String> {
        self.0.borrow().clone()
    }

    fn save(&self, credential: &str) {
        *self.0.borrow_mut() = Some(credential.to_owned());
    }
}

/// Finds the nonce that solves a challenge (`aspen_limits::puzzle`), given as its decoded
/// bytes. Dropping the future stops the work.
pub trait PuzzleSolver {
    fn solve(&self, challenge: Vec<u8>, bits: u8) -> LocalBoxFuture<'static, Option<u64>>;
}

/// Nonces tried between yields of a [`SlicedSolver`]: a few milliseconds' work.
const SLICE: u64 = 1 << 14;

/// Solves on the calling thread a slice at a time, yielding between slices so the UI stays
/// responsive: the web build's solver, which has no thread to give it.
pub struct SlicedSolver(pub Rc<dyn Runtime>);

impl PuzzleSolver for SlicedSolver {
    fn solve(&self, challenge: Vec<u8>, bits: u8) -> LocalBoxFuture<'static, Option<u64>> {
        let runtime = Rc::clone(&self.0);
        async move {
            let mut search = Search::new(&challenge, bits);
            loop {
                if let Some(nonce) = search.step(SLICE) {
                    return Some(nonce);
                }
                runtime.sleep(Duration::ZERO).await;
            }
        }
        .boxed_local()
    }
}

/// Solves on a thread of its own, which stops at the next slice once the future is dropped.
#[cfg(not(target_family = "wasm"))]
pub struct ThreadSolver;

#[cfg(not(target_family = "wasm"))]
impl PuzzleSolver for ThreadSolver {
    fn solve(&self, challenge: Vec<u8>, bits: u8) -> LocalBoxFuture<'static, Option<u64>> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct StopOnDrop(Arc<AtomicBool>);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (found, answer) = futures::channel::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("device puzzle".into())
            .spawn(move || {
                let mut search = Search::new(&challenge, bits);
                while !stopped.load(Ordering::Relaxed) {
                    if let Some(nonce) = search.step(SLICE) {
                        let _ = found.send(nonce);
                        return;
                    }
                }
            });
        if let Err(error) = spawned {
            log::error!("could not start a thread to solve the device puzzle: {error}");
            return futures::future::ready(None).boxed_local();
        }
        let guard = StopOnDrop(stop);
        async move {
            let _guard = guard;
            answer.await.ok()
        }
        .boxed_local()
    }
}
