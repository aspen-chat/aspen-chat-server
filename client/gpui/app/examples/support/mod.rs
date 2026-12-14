//! What the examples share: an account on a running deployment to sign in with.

use aspen_client_api::{UserCreateRequest, operations};
use aspen_client_core::net::{
    Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, ThreadSolver,
};
use aspen_client_io::Io;
use std::rc::Rc;

/// Every account the examples register signs in with this.
pub const PASSWORD: &str = "correct horse battery staple";

/// Registers an account with a fresh name on the deployment at `origin` and returns its name.
/// The deployment must allow registration without an invite.
pub fn register(io: &Io, origin: &str) -> String {
    let client = Client::new(ClientOptions {
        base_url: origin.into(),
        loopback_plain_text: true,
        transport: Rc::new(io.clone()),
        runtime: Rc::new(io.clone()),
        sessions: Box::new(MemorySessionStore::default()),
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(ThreadSolver),
    })
    .unwrap();
    let name = format!("gpui{}", fastrand::u32(..));
    let request: UserCreateRequest =
        serde_json::from_value(serde_json::json!({ "name": name, "password": PASSWORD })).unwrap();
    futures::executor::block_on(
        client.call(operations::create_user(&Default::default(), &request)),
    )
    .expect("registering");
    name
}
