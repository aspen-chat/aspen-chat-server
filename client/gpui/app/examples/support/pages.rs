//! What the browser view's drivers share: the helper to run, and pages served from a loopback
//! address as a deployment in development serves them.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

/// Points `ASPEN_BROWSER` at the helper, if it does not already name one: the helper cargo built
/// beside the examples' directory. Call it before the process starts any thread.
pub fn use_built_helper() {
    let helper = std::env::var_os("ASPEN_BROWSER").map_or_else(
        || {
            let examples = std::env::current_exe().unwrap();
            examples
                .parent()
                .and_then(Path::parent)
                .unwrap()
                .join("aspen-browser")
        },
        PathBuf::from,
    );
    assert!(
        helper.is_file(),
        "{} is not built: cargo build -p aspen-browser",
        helper.display()
    );
    // SAFETY: the caller has started no other thread.
    unsafe { std::env::set_var("ASPEN_BROWSER", &helper) };
}

/// Serves `page` at every path of an origin of its own on a loopback address, and returns its
/// address.
pub fn serve(page: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/page", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                line.clear();
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{page}",
                page.len()
            );
        }
    });
    address
}
