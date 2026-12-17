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

/// The most threads a puzzle is split across (`MAX_PUZZLE_WORKERS`).
#[cfg(not(target_family = "wasm"))]
pub const MAX_PUZZLE_THREADS: usize = 8;

/// One past the last nonce the solvers search: every nonce a JavaScript number holds exactly
/// (`Number.MAX_SAFE_INTEGER`), as the TypeScript client's solvers search, though the deployment
/// reads any `u64`.
#[cfg(not(target_family = "wasm"))]
const LAST_NONCE: u64 = (1 << 53) - 1;

/// How many threads to split a puzzle across (`puzzleWorkerCount`): one per logical core, which
/// the system may not say, up to [`MAX_PUZZLE_THREADS`].
#[cfg(not(target_family = "wasm"))]
pub fn puzzle_thread_count(cores: Option<usize>) -> usize {
    cores.map_or(1, |cores| cores.clamp(1, MAX_PUZZLE_THREADS))
}

/// The nonces from 0 to 2^53 - 1 split into `parts` contiguous ranges that do not overlap and
/// leave none out, for that many solvers side by side (`puzzleRanges`, held to it by
/// `spec/device_puzzle_range_vectors.json`). Each is at least 2^50 long for up to eight parts,
/// far more than any puzzle up to [`MAX_PUZZLE_BITS`] needs. `parts` is at least one.
#[cfg(not(target_family = "wasm"))]
pub fn puzzle_ranges(parts: usize) -> Vec<std::ops::Range<u64>> {
    let parts = parts.max(1) as u64;
    let span = LAST_NONCE / parts;
    (0..parts)
        .map(|part| {
            let end = if part == parts - 1 {
                LAST_NONCE
            } else {
                (part + 1) * span
            };
            part * span..end
        })
        .collect()
}

/// Solves across threads of its own (`solveInWorkers`), one per core up to
/// [`MAX_PUZZLE_THREADS`], each searching its own range of nonces ([`puzzle_ranges`]), started
/// for each puzzle and ended with it: every thread stops at its next slice once one finds a
/// nonce or the future is dropped.
#[cfg(not(target_family = "wasm"))]
pub struct ThreadSolver;

#[cfg(not(target_family = "wasm"))]
impl PuzzleSolver for ThreadSolver {
    fn solve(&self, challenge: Vec<u8>, bits: u8) -> LocalBoxFuture<'static, Option<u64>> {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        struct StopOnDrop(Arc<AtomicBool>);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let stop = Arc::new(AtomicBool::new(false));
        let (found, answer) = futures::channel::oneshot::channel();
        // Taken by the first thread to find a nonce; dropped with the last thread, which ends the
        // answer unsolved, once every range is searched.
        let found = Arc::new(Mutex::new(Some(found)));
        let cores = std::thread::available_parallelism().ok().map(usize::from);
        let challenge: Arc<[u8]> = challenge.into();
        let mut started = 0;
        for range in puzzle_ranges(puzzle_thread_count(cores)) {
            let (stopped, found, challenge) = (
                Arc::clone(&stop),
                Arc::clone(&found),
                Arc::clone(&challenge),
            );
            let spawned = std::thread::Builder::new()
                .name("device puzzle".into())
                .spawn(move || {
                    let mut search = Search::from(&challenge, bits, range.start);
                    let mut next = range.start;
                    while next < range.end && !stopped.load(Ordering::Relaxed) {
                        let slice = SLICE.min(range.end - next);
                        if let Some(nonce) = search.step(slice) {
                            stopped.store(true, Ordering::Relaxed);
                            let sender = found.lock().ok().and_then(|mut found| found.take());
                            if let Some(sender) = sender {
                                let _ = sender.send(nonce);
                            }
                            return;
                        }
                        next += slice;
                    }
                });
            match spawned {
                Ok(_) => started += 1,
                Err(error) => {
                    log::warn!("could not start a thread to solve the device puzzle: {error}")
                }
            }
        }
        drop(found);
        if started == 0 {
            log::error!("no thread could be started to solve the device puzzle");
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
