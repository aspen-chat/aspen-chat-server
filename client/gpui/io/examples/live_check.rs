//! Signs up and in at a running deployment and reads its event stream until `ready`, through the
//! native I/O: `cargo run -p aspen_client_io --example live_check -- http://127.0.0.1:18640`.
//! The deployment must allow registration without an invite. A development build only, since the
//! address is plain HTTP at this machine.

use aspen_client_api::{UserCreateRequest, operations};
use aspen_client_core::net::stream::{EventStream, Ready, StreamHandler, event_stream_url};
use aspen_client_core::net::{
    Client, ClientOptions, LoginOutcome, MemoryDeviceCredentialStore, MemorySessionStore,
    ThreadSolver, UnrecordedSession,
};
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use aspen_wire::ephemeral::EphemeralEvent;
use aspen_wire::message_enum::server_event::ServerEvent;
use futures::FutureExt;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Default)]
struct Told(RefCell<Option<Ready>>);

impl StreamHandler for Told {
    fn event(&self, event: ServerEvent) {
        println!("event {event:?}");
    }
    fn access_widened(&self, _: CommunityId) {}
    fn ephemeral(&self, _: EphemeralEvent) {}
    fn ready(&self, ready: Ready) {
        println!("ready: {ready:?}");
        *self.0.borrow_mut() = Some(ready);
    }
    fn caught_up(&self) {
        println!("caught up");
    }
    fn connection_lost(&self, reason: &str) {
        println!("connection lost: {reason}");
    }
    fn resync_required(&self) {}
    fn invalid(&self, frame: &str, cause: &str) {
        println!("invalid frame {frame}: {cause}");
    }
    fn enrollment_required(&self) {}
    fn verification_required(&self) {}
}

fn main() {
    let origin = std::env::args().nth(1).expect("the deployment's origin");
    let io = Io::new().unwrap();
    let client = Client::new(ClientOptions {
        base_url: origin.clone(),
        loopback_plain_text: true,
        transport: Rc::new(io.clone()),
        runtime: Rc::new(io.clone()),
        sessions: Box::new(MemorySessionStore::default()),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(ThreadSolver),
    })
    .unwrap();
    futures::executor::block_on(async {
        let name = format!("gpui{}", fastrand::u32(..));
        let password = "correct horse battery staple";
        let started = std::time::Instant::now();
        let request: UserCreateRequest =
            serde_json::from_value(serde_json::json!({ "name": name, "password": password }))
                .unwrap();
        let user = client
            .call(operations::create_user(&Default::default(), &request))
            .await
            .expect("registering");
        println!("registered {} in {:?}", user.name, started.elapsed());
        let LoginOutcome::SignedIn(session) = client.login(&name, password).await.unwrap() else {
            panic!("a new account needs no second factor");
        };
        println!("signed in as {}", session.user_id.0);

        let told = Rc::new(Told::default());
        let token_client = client.clone();
        let stream = EventStream::new(
            event_stream_url(&origin).unwrap(),
            Rc::new(io.clone()),
            Rc::new(io.clone()),
            Rc::new(move |force| {
                let client = token_client.clone();
                async move { client.fresh_session_token(force).await }.boxed_local()
            }),
            Rc::clone(&told) as Rc<dyn StreamHandler>,
        );
        let watching = told.clone();
        let until_ready = async move {
            while watching.0.borrow().is_none() {
                aspen_client_core::net::Runtime::sleep(&io, std::time::Duration::from_millis(50))
                    .await;
            }
        };
        futures::future::select(stream.run().boxed_local(), until_ready.boxed_local()).await;
        let ready = told.0.borrow().clone().expect("ready");
        assert_eq!(ready.user_id, session.user_id);
        println!("live check passed");
    });
}
