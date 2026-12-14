//! Writes saved sign-ins through the system's keyring into `<directory>` and reads them back, for
//! checking a keyring by hand: `cargo run -p aspen_client_io --example keyring_probe -- <dir>`.
//! On Linux, run it inside `dbus-run-session` beside a stand-in Secret Service, or it uses the
//! desktop's own keyring.

use aspen_client_core::net::{VaultBackend, VaultRead};
use aspen_client_io::Io;
use aspen_client_io::native_profile::{FileVault, SystemKeyring};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("a directory"));
    std::fs::create_dir_all(&dir).unwrap();
    let vault = FileVault::new(Io::new().unwrap(), &dir, SystemKeyring::new());
    let contents = r#"{"probe":"kept"}"#.to_owned();
    println!("before: {:?}", futures::executor::block_on(vault.read()));
    println!(
        "kept: {}",
        futures::executor::block_on(vault.write(contents.clone()))
    );
    let read = futures::executor::block_on(vault.read());
    println!("after: {read:?}");
    assert_eq!(read, VaultRead::Ok(Some(contents)));
}
