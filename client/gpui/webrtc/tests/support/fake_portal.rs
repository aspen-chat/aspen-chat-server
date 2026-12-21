//! A desktop portal of a check's own, on a session bus of its own (`private_bus.rs`): it offers
//! ScreenCast as xdg-desktop-portal does, and a share asked of it waits, as while its picker is
//! open, for what the check has the user do. `webrtc/tests/portal.rs` and the app's
//! `share_portal` driver share through it.

use futures::executor::block_on;
use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::fdo::DBusProxy;
use zbus::message::Header;
use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, ObjectServer, connection, interface};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";

/// What becomes of the picker a share opened.
#[derive(Clone, Copy, Debug)]
pub enum Answer {
    /// The user closes it without picking.
    Cancelled,
    /// The portal says the share failed, as when the desktop's part of it crashes.
    Failed,
}

/// A request to start a share, unanswered.
struct Open {
    sender: String,
    request: OwnedObjectPath,
}

/// What the portal's parts hold between them.
#[derive(Default)]
struct Held {
    /// The pickers open.
    open: Vec<Open>,
    /// The sessions shares began and have not closed, each with who began it.
    sessions: Vec<(OwnedObjectPath, String)>,
    /// Where the PipeWire that gives what was picked listens.
    pipewire: Option<PathBuf>,
}

/// The portal, running until it is dropped or [`FakePortal::crash`]es.
pub struct FakePortal {
    connection: Connection,
    held: Arc<Mutex<Held>>,
}

impl FakePortal {
    /// Takes the portal's name on the bus at `address`.
    pub fn start(address: &str) -> Self {
        let held = Arc::new(Mutex::new(Held::default()));
        let screen_cast = ScreenCast { held: held.clone() };
        let connection = block_on(async {
            connection::Builder::address(address)?
                .serve_at(PATH, screen_cast)?
                .name(NAME)?
                .build()
                .await
        })
        .expect("the portal takes its name on the bus");
        Self { connection, held }
    }

    /// Whether a share waits for its picker.
    pub fn picking(&self) -> bool {
        self.pickers() > 0
    }

    /// How many pickers are open.
    pub fn pickers(&self) -> usize {
        self.held.lock().unwrap().open.len()
    }

    /// Whether a share holds a session of the portal's: one it has not closed, and whose
    /// connection to the bus stands, as a portal ends the sessions of a client that has gone.
    /// GDBus drops what it has yet to send when the last use of its connection ends, WebRTC's
    /// close of the session among it.
    pub fn in_session(&self) -> bool {
        let sessions = self.held.lock().unwrap().sessions.clone();
        block_on(async {
            let bus = DBusProxy::new(&self.connection).await?;
            for (_, began) in sessions {
                if bus.name_has_owner(began.as_str().try_into()?).await? {
                    return zbus::Result::Ok(true);
                }
            }
            Ok(false)
        })
        .expect("the bus says who is on it")
    }

    /// Waits for a share to open the picker.
    pub fn wait_for_picker(&self) {
        until("a share asks the portal for its picker", || self.picking());
    }

    /// Waits for every share to have closed its session.
    pub fn wait_for_no_session(&self) {
        until("the share's session closes", || !self.in_session());
    }

    /// Answers the share whose picker is open.
    pub fn answer(&self, answer: Answer) {
        let code = match answer {
            Answer::Cancelled => 1,
            Answer::Failed => 2,
        };
        self.respond(code, HashMap::new());
    }

    /// Has the user pick a screen in the open picker: `node`, a screen given by the PipeWire that
    /// listens at `pipewire`.
    pub fn pick(&self, pipewire: &Path, node: u32) {
        self.held.lock().unwrap().pipewire = Some(pipewire.to_owned());
        let monitor = HashMap::from([("source_type", Value::from(1_u32))]);
        let streams = Value::from(vec![(node, monitor)]);
        self.respond(0, HashMap::from([("streams", streams)]));
    }

    fn respond(&self, code: u32, results: HashMap<&str, Value<'_>>) {
        let open = self.held.lock().unwrap().open.pop();
        let Open { sender, request } = open.expect("a picker is open");
        block_on(respond(&self.connection, &sender, &request, code, results));
    }

    /// Leaves the bus with whatever it was asked unanswered.
    pub fn crash(self) {
        block_on(async {
            self.connection
                .release_name(NAME)
                .await
                .expect("the portal's name is given up");
            self.connection.close().await.expect("the portal leaves");
        });
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "{what} within 15 s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct ScreenCast {
    held: Arc<Mutex<Held>>,
}

/// One share's session, at a path of its own.
struct Session {
    path: OwnedObjectPath,
    held: Arc<Mutex<Held>>,
}

#[interface(name = "org.freedesktop.portal.Session")]
impl Session {
    async fn close(&self, #[zbus(object_server)] server: &ObjectServer) {
        self.held
            .lock()
            .unwrap()
            .sessions
            .retain(|(session, _)| *session != self.path);
        let _ = server.remove::<Session, _>(&self.path).await;
    }
}

/// Where the portal answers a request that `sender` named `token` in `kind`'s namespace, which the
/// caller listens at before it asks.
fn handle(kind: &str, sender: &str, token: &str) -> OwnedObjectPath {
    let sender = sender.trim_start_matches(':').replace('.', "_");
    format!("{PATH}/{kind}/{sender}/{token}")
        .try_into()
        .expect("an object path")
}

/// `options`' string `name`.
fn text(options: &HashMap<String, OwnedValue>, name: &str) -> String {
    options
        .get(name)
        .and_then(|value| String::try_from(value.clone()).ok())
        .unwrap_or_else(|| panic!("the request names its {name}"))
}

async fn respond(
    connection: &Connection,
    sender: &str,
    request: &OwnedObjectPath,
    code: u32,
    results: HashMap<&str, Value<'_>>,
) {
    connection
        .emit_signal(
            Some(sender),
            request,
            "org.freedesktop.portal.Request",
            "Response",
            &(code, results),
        )
        .await
        .expect("the portal answers");
}

fn sender_of(header: &Header<'_>) -> String {
    header.sender().expect("a call has a sender").to_string()
}

#[interface(name = "org.freedesktop.portal.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> OwnedObjectPath {
        let sender = sender_of(&header);
        let request = handle("request", &sender, &text(&options, "handle_token"));
        let session = handle("session", &sender, &text(&options, "session_handle_token"));
        let served = Session {
            path: session.clone(),
            held: self.held.clone(),
        };
        server
            .at(&session, served)
            .await
            .expect("the session is served");
        self.held
            .lock()
            .unwrap()
            .sessions
            .push((session.clone(), sender.clone()));
        let results = HashMap::from([("session_handle", Value::from(session.as_str()))]);
        respond(connection, &sender, &request, 0, results).await;
        request
    }

    async fn select_sources(
        &self,
        _session: OwnedObjectPath,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> OwnedObjectPath {
        let sender = sender_of(&header);
        let request = handle("request", &sender, &text(&options, "handle_token"));
        respond(connection, &sender, &request, 0, HashMap::new()).await;
        request
    }

    async fn start(
        &self,
        _session: OwnedObjectPath,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        let sender = sender_of(&header);
        let request = handle("request", &sender, &text(&options, "handle_token"));
        self.held.lock().unwrap().open.push(Open {
            sender,
            request: request.clone(),
        });
        request
    }

    fn open_pipe_wire_remote(
        &self,
        _session: OwnedObjectPath,
        _options: HashMap<String, OwnedValue>,
    ) -> OwnedFd {
        let held = self.held.lock().unwrap();
        let socket = held.pipewire.as_ref().expect("a screen was picked");
        let remote = UnixStream::connect(socket).expect("PipeWire listens");
        OwnedFd::from(std::os::fd::OwnedFd::from(remote))
    }

    /// Screens and windows.
    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        1 | 2
    }

    /// Hidden, embedded, and as metadata.
    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        1 | 2 | 4
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}
