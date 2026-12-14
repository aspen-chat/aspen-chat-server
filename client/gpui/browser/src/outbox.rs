//! The app's end of the stream: every event goes through one writer thread, in the order sent.

use aspen_browser_protocol::Event;
use std::fs::File;
use std::io::BufWriter;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};

static OUTBOX: OnceLock<Sender<Event>> = OnceLock::new();

/// Starts writing events to `output`. When the app stops reading, the helper has no one left to
/// draw for, so it quits.
pub fn start(output: File) {
    let (sender, receiver) = mpsc::channel::<Event>();
    OUTBOX
        .set(sender)
        .expect("the outbox is started once, by main");
    std::thread::Builder::new()
        .name("outbox".into())
        .spawn(move || {
            let mut output = BufWriter::new(output);
            for event in receiver {
                if let Err(error) = aspen_browser_protocol::write(&mut output, &event) {
                    eprintln!("aspen-browser: the app stopped reading: {error}");
                    crate::views::quit();
                    return;
                }
            }
        })
        .expect("the outbox's thread starts");
}

/// Sends `event` to the app, from any thread.
pub fn send(event: Event) {
    if let Some(outbox) = OUTBOX.get() {
        // The writer is gone only once the app stopped reading, and the helper is quitting.
        let _ = outbox.send(event);
    }
}
