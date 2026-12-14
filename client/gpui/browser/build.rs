//! The app ships CEF's library beside the helper, so on Linux the helper looks for it there
//! (`$ORIGIN`) rather than only on the system's library path. Windows finds a DLL beside the
//! executable without being told, and macOS loads CEF's framework from the bundle at run time.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
