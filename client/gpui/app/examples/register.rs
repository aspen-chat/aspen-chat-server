//! Registers an account on a running deployment, with a community it shares with a second
//! account holding their conversation, and prints both names, a line each, its own first, for
//! drivers outside Rust (the web build's, in a browser) to sign in with as `support::PASSWORD`:
//! `cargo run -p aspen_gpui --example register -- http://127.0.0.1:18640`.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "the driver of screens checks what is seeded; this one only seeds"
)]
mod support;

use aspen_client_io::Io;

fn main() {
    let origin = std::env::args().nth(1).expect("the deployment's origin");
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    support::seed_community(&io, &origin, &name, &other);
    println!("{name}\n{other}");
}
