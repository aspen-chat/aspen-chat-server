//! Fakes the core's tests share: a transport answering by script, a connector giving each
//! connection a script of frames, and a runtime whose clock, chance, and waits the test sets.

use crate::net::stream::{Connected, Connector, Incoming, Outgoing};
use crate::net::{
    FileBody, FilePut, Method, PuzzleSolver, Request, Response, Runtime, Transport, Unanswered,
};
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use futures::{FutureExt, StreamExt};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

/// Answers each request by `respond`, after yielding once, so requests sent together are in
/// flight together as they are on a network.
pub struct Script {
    pub respond: Box<dyn Fn(&Request) -> Response>,
    pub sent: RefCell<Vec<Request>>,
}

impl Script {
    pub fn new(respond: impl Fn(&Request) -> Response + 'static) -> Rc<Script> {
        Rc::new(Script {
            respond: Box::new(respond),
            sent: RefCell::default(),
        })
    }

    /// The paths of the requests answered so far, in the order they were answered.
    pub fn paths(&self) -> Vec<String> {
        self.sent.borrow().iter().map(path).collect()
    }
}

pub struct ScriptedTransport(pub Rc<Script>);

impl Transport for ScriptedTransport {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>> {
        let script = Rc::clone(&self.0);
        async move {
            yield_once().await;
            let response = (script.respond)(&request);
            script.sent.borrow_mut().push(request);
            Ok(response)
        }
        .boxed_local()
    }

    /// Answers a file's `PUT` by `respond` too, as a request whose body is the file's bytes,
    /// after telling `progress` of half the file and then of all of it.
    fn put_file(&self, mut put: FilePut) -> LocalBoxFuture<'static, Result<u16, Unanswered>> {
        let script = Rc::clone(&self.0);
        async move {
            let body = match put.body {
                FileBody::Bytes(bytes) => bytes.to_vec(),
                FileBody::Path(path) => std::fs::read(path).unwrap(),
            };
            yield_once().await;
            (put.progress)(put.byte_size / 2);
            yield_once().await;
            (put.progress)(put.byte_size);
            let request = Request {
                method: Method::Put,
                url: put.url,
                headers: vec![("content-type".into(), put.content_type)],
                body: Some(body),
            };
            let response = (script.respond)(&request);
            script.sent.borrow_mut().push(request);
            Ok(response.status)
        }
        .boxed_local()
    }
}

pub async fn yield_once() {
    let mut yielded = false;
    futures::future::poll_fn(|cx| {
        if yielded {
            std::task::Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await;
}

/// A request's path, without its query, percent-decoded as the server's router reads it.
pub fn path(request: &Request) -> String {
    let url = url::Url::parse(&request.url).unwrap();
    percent_encoding::percent_decode_str(url.path())
        .decode_utf8()
        .unwrap()
        .into_owned()
}

/// Notes each wait; its clock stands at `now` and its chance at `random`. Waits end at once
/// unless `waits_end` is false, when each lasts until the test ends it (`end_waits`).
pub struct TestRuntime {
    pub now: Cell<i64>,
    pub random: Cell<f64>,
    pub waits_end: Cell<bool>,
    pub slept: RefCell<Vec<Duration>>,
    /// The waits begun while `waits_end` was false and not yet ended, in the order begun.
    waiting: RefCell<Vec<(Duration, oneshot::Sender<()>)>>,
}

impl TestRuntime {
    pub fn new(now: i64, random: f64) -> Rc<TestRuntime> {
        Rc::new(TestRuntime {
            now: Cell::new(now),
            random: Cell::new(random),
            waits_end: Cell::new(true),
            slept: RefCell::default(),
            waiting: RefCell::default(),
        })
    }

    /// The waits under way: begun, not ended, and not given up by whoever began them.
    pub fn waiting(&self) -> Vec<Duration> {
        self.waiting
            .borrow()
            .iter()
            .filter(|(_, wait)| !wait.is_canceled())
            .map(|(duration, _)| *duration)
            .collect()
    }

    /// Ends every wait under way that is `duration` long, and answers how many there were.
    pub fn end_waits(&self, duration: Duration) -> usize {
        let ending: Vec<oneshot::Sender<()>> = {
            let mut waiting = self.waiting.borrow_mut();
            waiting.retain(|(_, wait)| !wait.is_canceled());
            let (ending, left) = std::mem::take(&mut *waiting)
                .into_iter()
                .partition(|(length, _)| *length == duration);
            *waiting = left;
            ending.into_iter().map(|(_, wait)| wait).collect()
        };
        let ended = ending.len();
        for wait in ending {
            let _ = wait.send(());
        }
        ended
    }
}

impl Runtime for TestRuntime {
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        self.slept.borrow_mut().push(duration);
        if self.waits_end.get() {
            return futures::future::ready(()).boxed_local();
        }
        let (end, ended) = oneshot::channel();
        self.waiting.borrow_mut().push((duration, end));
        // A wait the test never ends lasts for ever, as one the runtime is dropped with does.
        ended
            .then(|ended| match ended {
                Ok(()) => futures::future::ready(()).boxed_local(),
                Err(_) => futures::future::pending().boxed_local(),
            })
            .boxed_local()
    }

    fn now_ms(&self) -> i64 {
        self.now.get()
    }

    fn random(&self) -> f64 {
        self.random.get()
    }
}

pub fn json(status: u16, body: serde_json::Value) -> Response {
    Response {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: serde_json::to_vec(&body).unwrap(),
    }
}

pub fn problem(status: u16, code: &str) -> Response {
    json(
        status,
        serde_json::json!({ "code": code, "status": status, "title": "refused" }),
    )
}

#[derive(Default)]
pub struct Sent(pub RefCell<Vec<String>>);

impl Outgoing for Sent {
    fn send(&self, text: String) -> bool {
        self.0.borrow_mut().push(text);
        true
    }

    fn close(&self) {}
}

/// What one connection hears: its frames, and then either its end or nothing more.
pub struct Connection {
    pub frames: Vec<Incoming>,
    pub stays_open: bool,
}

impl Connection {
    pub fn ending(frames: Vec<Incoming>) -> Connection {
        Connection {
            frames,
            stays_open: false,
        }
    }

    pub fn open(frames: Vec<Incoming>) -> Connection {
        Connection {
            frames,
            stays_open: true,
        }
    }
}

/// Gives each connection the next script, and refuses once the scripts run out.
pub struct Scripted {
    pub scripts: RefCell<VecDeque<Connection>>,
    pub sent: RefCell<Vec<Rc<Sent>>>,
}

impl Scripted {
    pub fn new(scripts: impl IntoIterator<Item = Connection>) -> Rc<Scripted> {
        Rc::new(Scripted {
            scripts: RefCell::new(scripts.into_iter().collect()),
            sent: RefCell::default(),
        })
    }
}

impl Connector for Scripted {
    fn connect(&self, _url: String) -> LocalBoxFuture<'static, Result<Connected, String>> {
        let Some(script) = self.scripts.borrow_mut().pop_front() else {
            return futures::future::ready(Err("no more".to_owned())).boxed_local();
        };
        let outgoing = Rc::new(Sent::default());
        self.sent.borrow_mut().push(Rc::clone(&outgoing));
        let frames = futures::stream::iter(script.frames);
        let incoming = if script.stays_open {
            frames.chain(futures::stream::pending()).boxed_local()
        } else {
            frames.boxed_local()
        };
        futures::future::ready(Ok(Connected { outgoing, incoming })).boxed_local()
    }
}

/// Answers at once with the nonce it holds.
pub struct Solved(pub Option<u64>);

impl PuzzleSolver for Solved {
    fn solve(&self, _: Vec<u8>, _: u8) -> LocalBoxFuture<'static, Option<u64>> {
        futures::future::ready(self.0).boxed_local()
    }
}

/// The record templates the store's vectors are written over (`spec/store_templates.json`).
const TEMPLATES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../spec/store_templates.json"
));

/// A record of `kind` as the template has it, with `fields` laid over it: the record as JSON,
/// as an answer or a frame carries it.
pub fn record_json(kind: &str, fields: serde_json::Value) -> serde_json::Value {
    let templates: serde_json::Value = serde_json::from_str(TEMPLATES).unwrap();
    let mut record = templates
        .get(kind)
        .unwrap_or_else(|| panic!("no template for {kind}"))
        .clone();
    let (serde_json::Value::Object(record_fields), serde_json::Value::Object(fields)) =
        (&mut record, fields)
    else {
        panic!("templates and fields are objects");
    };
    record_fields.extend(fields);
    record
}

/// A record of `kind` as the template has it, with `fields` laid over it.
pub fn record<T: serde::de::DeserializeOwned>(kind: &str, fields: serde_json::Value) -> T {
    serde_json::from_value(record_json(kind, fields)).expect("a record the wire reads")
}
