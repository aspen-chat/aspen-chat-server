//! Registers a crowd on a running deployment for a driver outside Rust to fill a call with: the
//! owner of a new community, and `<count>` people in it with them. Prints each one's name, id, and
//! session token, a line each, the owner's first, the token good for a call right away:
//! `cargo run -p aspen_gpui --example crowd -- http://127.0.0.1:18640 <count>`.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_io::Io;
use futures::executor::block_on;
use serde_json::json;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [origin, count] = arguments.as_slice() else {
        panic!("usage: crowd <origin> <count>");
    };
    let count: usize = count.parse().expect("how many to register");
    let io = Io::new().unwrap();
    let register = || {
        let name = support::register(&io, origin);
        let client = support::signed_in(&io, origin, &name);
        let session = client.session().expect("a client signed in has a session");
        println!("{name} {} {}", session.user_id.0, session.session_token);
        client
    };
    let owner = register();
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &support::request(json!({
            "name": "A crowd",
        })),
    )))
    .expect("making a community")
    .record;
    // One invite for all: how often one person may make them is limited.
    let invite = block_on(owner.call(operations::create_invite(
        &community.id,
        &support::request(json!({})),
    )))
    .expect("inviting");
    for _ in 0..count {
        block_on(register().call(operations::join_community(
            &community.id,
            &Default::default(),
            &support::request(json!({ "inviteCode": invite.code })),
        )))
        .expect("joining");
    }
}
