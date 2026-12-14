//! Registers an account on a running deployment and prints its name, for drivers outside Rust
//! (the web build's, in a browser) to sign in with as `support::PASSWORD`:
//! `cargo run -p aspen_gpui --example register -- http://127.0.0.1:18640`.

#[path = "support/mod.rs"]
mod support;

use aspen_client_io::Io;

fn main() {
    let origin = std::env::args().nth(1).expect("the deployment's origin");
    println!("{}", support::register(&Io::new().unwrap(), &origin));
}
