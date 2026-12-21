//! A desktop portal of a check's own, on a session bus of its own (`private_bus.rs`): it offers
//! ScreenCast as xdg-desktop-portal does, and a share asked of it waits, as while its picker is
//! open, for what the check has the user do. `webrtc/tests/portal.rs` and the app's
//! `share_portal` driver share through it.

use futures::executor::block_on;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, connection, interface};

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

/// The portal, running until it is dropped or [`FakePortal::crash`]es.
pub struct FakePortal {
    connection: Connection,
    open: Arc<Mutex<Vec<Open>>>,
}

impl FakePortal {
    /// Takes the portal's name on the bus at `address`.
    pub fn start(address: &str) -> Self {
        let open = Arc::new(Mutex::new(Vec::new()));
        let screen_cast = ScreenCast { open: open.clone() };
        let connection = block_on(async {
            connection::Builder::address(address)?
                .serve_at(PATH, screen_cast)?
                .name(NAME)?
                .build()
                .await
        })
        .expect("the portal takes its name on the bus");
        Self { connection, open }
    }

    /// Whether a share waits for its picker.
    pub fn picking(&self) -> bool {
        !self.open.lock().unwrap().is_empty()
    }

    /// Waits for a share to open the picker.
    pub fn wait_for_picker(&self) {
        let started = Instant::now();
        while !self.picking() {
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "nothing asked the portal to share within 15 s"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Answers the share whose picker is open.
    pub fn answer(&self, answer: Answer) {
        let open = self.open.lock().unwrap().pop().expect("a picker is open");
        let code = match answer {
            Answer::Cancelled => 1,
            Answer::Failed => 2,
        };
        block_on(respond(
            &self.connection,
            &open.sender,
            &open.request,
            code,
            HashMap::new(),
        ));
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

struct ScreenCast {
    open: Arc<Mutex<Vec<Open>>>,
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
    ) -> OwnedObjectPath {
        let sender = sender_of(&header);
        let request = handle("request", &sender, &text(&options, "handle_token"));
        let session = handle("session", &sender, &text(&options, "session_handle_token"));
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
        self.open.lock().unwrap().push(Open {
            sender,
            request: request.clone(),
        });
        request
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
