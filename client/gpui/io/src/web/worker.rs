//! The worker the page's long work is done in (`client/gpui/worker`), so the page's one thread
//! goes on drawing: pictures decoded and fonts unpacked by one shared worker, started when first
//! asked and ended once idle, and a device puzzle searched by several of its own.
//!
//! Where no worker starts (its file belongs to a release the deployment no longer serves, or the
//! browser has none), the page does the work itself, slower but the same.

use super::Io;
use aspen_client_core::media::fit::Want;
use aspen_client_core::net::{
    PuzzleSolver, Runtime as _, SlicedSolver, puzzle_ranges, puzzle_thread_count,
};
use aspen_client_pictures::Decoded;
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use futures::stream::FuturesUnordered;
use js_sys::{Array, Object, Reflect, Uint8Array};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Event, MessageEvent, WorkerOptions, WorkerType};

/// How long the shared worker is kept with nothing to do: past the pause between one screen of
/// pictures and the next. Its memory grows to the largest picture it decoded and is given back
/// only with it.
const IDLE: Duration = Duration::from_secs(15);

thread_local! {
    /// Where the build serves the worker; nothing where there is none to start.
    static ADDRESS: RefCell<Option<String>> = const { RefCell::new(None) };
    static SHARED: RefCell<Option<Rc<Worker>>> = const { RefCell::new(None) };
}

/// Has the page's long work done in workers made from the script at `address`.
pub fn work_at(address: &str) {
    ADDRESS.set(Some(address.to_owned()));
}

/// Decodes the picture in `file` as [`aspen_client_pictures::decode`] does. Nothing for what is no
/// picture, and for one whose decoding ended the worker.
pub async fn decode_picture(file: &[u8], want: Want) -> Option<Decoded> {
    let values = [
        Uint8Array::from(file),
        Uint8Array::from(&aspen_client_pictures::want_bytes(want)[..]),
    ];
    let parts = match ask_shared("picture", values.map(JsValue::from)).await {
        Ok(answer) => answer.dyn_into::<Array>().ok()?,
        Err(Unworked::NotStarted) => return aspen_client_pictures::decode(file, want),
        Err(Unworked::Ended) => return None,
    };
    let part = |at| parts.get(at).dyn_into::<Uint8Array>().ok();
    let (head, pixels) = (part(0)?.to_vec(), part(1)?);
    Decoded::from_parts(&head, |range| {
        let (start, end) = (u32::try_from(range.start), u32::try_from(range.end));
        let pixels = pixels.subarray(start.ok()?, end.ok()?).to_vec();
        (pixels.len() == range.len()).then_some(pixels)
    })
}

/// The font the WOFF2 file `woff2` holds.
pub async fn unpack_font(woff2: &[u8]) -> Result<Vec<u8>, String> {
    match ask_shared("font", [Uint8Array::from(woff2).into()]).await {
        Ok(answer) => match answer.dyn_into::<Uint8Array>() {
            Ok(font) => Ok(font.to_vec()),
            Err(_) => Err("it is no WOFF2 font".into()),
        },
        // Every font asked of it is Aspen's own, so none of them is what ended it.
        Err(Unworked::NotStarted | Unworked::Ended) => {
            wuff::decompress_woff2(woff2).map_err(|error| format!("{error:?}"))
        }
    }
}

/// Solves a puzzle across workers of its own, one per core up to eight, each searching its own
/// range of nonces ([`puzzle_ranges`]), ended when one finds a nonce or the future is dropped. One
/// that does not start or ends leaves the rest to go on, and where none is left the page searches,
/// a slice at a time.
pub(super) struct WorkerSolver(pub Io);

impl PuzzleSolver for WorkerSolver {
    fn solve(&self, challenge: Vec<u8>, bits: u8) -> LocalBoxFuture<'static, Option<u64>> {
        let on_page = SlicedSolver(Rc::new(self.0.clone()));
        async move {
            let cores = super::window()
                .ok()
                .map(|window| window.navigator().hardware_concurrency() as usize);
            let mut searches: FuturesUnordered<_> = puzzle_ranges(puzzle_thread_count(cores))
                .into_iter()
                .filter_map(|range| {
                    let worker = Worker::start()?;
                    let values = [
                        Uint8Array::from(&challenge[..]).into(),
                        bits.into(),
                        (range.start as f64).into(),
                        (range.end as f64).into(),
                    ];
                    Some(async move { worker.ask("puzzle", values).await })
                })
                .collect();
            while let Some(answer) = searches.next().await {
                if let Some(nonce) = answer.ok().and_then(|nonce| nonce.as_f64()) {
                    return Some(nonce as u64);
                }
            }
            on_page.solve(challenge, bits).await
        }
        .boxed_local()
    }
}

/// Asks the shared worker, starting it where there is none.
async fn ask_shared<const N: usize>(job: &str, values: [JsValue; N]) -> Result<JsValue, Unworked> {
    let held = SHARED.with_borrow(|shared| shared.clone().filter(|worker| !worker.ended.get()));
    let worker = match held {
        Some(worker) => worker,
        None => {
            let worker = Rc::new(Worker::start().ok_or(Unworked::NotStarted)?);
            SHARED.set(Some(worker.clone()));
            worker
        }
    };
    let answer = worker.ask(job, values).await;
    if matches!(answer, Err(Unworked::NotStarted)) {
        // Asked again, it would not start either, and everything would wait to hear so.
        ADDRESS.set(None);
    }
    end_when_idle(worker);
    answer
}

/// Lets go of the shared worker once it has had nothing to do for [`IDLE`].
fn end_when_idle(worker: Rc<Worker>) {
    let asked = worker.asked.get();
    wasm_bindgen_futures::spawn_local(async move {
        Io.sleep(IDLE).await;
        if worker.asked.get() == asked && worker.waiting.borrow().is_empty() {
            SHARED.with_borrow_mut(|shared| {
                if shared
                    .as_ref()
                    .is_some_and(|held| Rc::ptr_eq(held, &worker))
                {
                    *shared = None;
                }
            });
        }
    });
}

/// Why a worker did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unworked {
    /// It never ran.
    NotStarted,
    /// It ran, and something asked of it ended it.
    Ended,
}

type Waiting = RefCell<HashMap<u32, oneshot::Sender<Result<JsValue, Unworked>>>>;

/// One worker, ended when dropped.
struct Worker {
    worker: web_sys::Worker,
    /// Who waits for each answer, by the question's number.
    waiting: Rc<Waiting>,
    asked: Cell<u32>,
    ended: Rc<Cell<bool>>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(Event)>,
}

impl Worker {
    /// Nothing where the browser makes no worker, or there is no script to make one from.
    fn start() -> Option<Worker> {
        let address = ADDRESS.with_borrow(Clone::clone)?;
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = web_sys::Worker::new_with_options(&address, &options)
            .inspect_err(|error| log::warn!("no worker was made: {error:?}"))
            .ok()?;
        let waiting: Rc<Waiting> = Rc::default();
        let ended = Rc::new(Cell::new(false));
        let started = Rc::new(Cell::new(false));
        let end = {
            let (waiting, ended, started) = (waiting.clone(), ended.clone(), started.clone());
            move || {
                ended.set(true);
                let why = if started.get() {
                    Unworked::Ended
                } else {
                    Unworked::NotStarted
                };
                log::warn!("a worker stopped: {why:?}");
                for (_, waits) in waiting.take() {
                    let _ = waits.send(Err(why));
                }
            }
        };
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new({
            let (waiting, end) = (waiting.clone(), end.clone());
            move |message: MessageEvent| {
                let said = message.data();
                let said = |name: &str| Reflect::get(&said, &name.into()).unwrap_or_default();
                if let Some(id) = said("id").as_f64() {
                    let waits = waiting.borrow_mut().remove(&(id as u32));
                    if let Some(waits) = waits {
                        let _ = waits.send(Ok(said("answer")));
                    }
                } else if said("started").is_truthy() {
                    started.set(true);
                } else {
                    end();
                }
            }
        });
        let on_error = Closure::<dyn FnMut(Event)>::new(move |_| end());
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        Some(Worker {
            worker,
            waiting,
            asked: Cell::new(0),
            ended,
            _on_message: on_message,
            _on_error: on_error,
        })
    }

    /// Asks it to do `job` with `values`, whose bytes are handed over to it.
    async fn ask<const N: usize>(
        &self,
        job: &str,
        values: [JsValue; N],
    ) -> Result<JsValue, Unworked> {
        let id = self.asked.get();
        self.asked.set(id.wrapping_add(1));
        let (answer, answered) = oneshot::channel();
        self.waiting.borrow_mut().insert(id, answer);
        let handed_over: Array = values
            .iter()
            .filter_map(|value| value.dyn_ref::<Uint8Array>())
            .map(|bytes| bytes.buffer())
            .collect();
        let question = Object::new();
        for (name, value) in [
            ("id", id.into()),
            ("job", job.into()),
            ("values", values.iter().collect::<Array>().into()),
        ] {
            // Setting a property of a plain object cannot fail.
            let _ = Reflect::set(&question, &name.into(), &value);
        }
        self.worker
            .post_message_with_transfer(&question, &handed_over)
            .map_err(|error| {
                log::error!("a worker could not be asked: {error:?}");
                Unworked::NotStarted
            })?;
        answered.await.unwrap_or(Err(Unworked::Ended))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}
