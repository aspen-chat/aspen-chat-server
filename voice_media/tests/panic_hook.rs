//! The panic hook `install_panic_hook` wraps: a panic `quietly` catches reaches it once a `Seldom`
//! interval, with its message and place, and every other panic reaches it unchanged. A test of
//! its own, since the hook is the process's.

use aspen_metrics::Seldom;
use std::sync::Mutex;
use std::time::Duration;
use voice_media::panics::{Quiet, install_panic_hook, quietly};

/// The message and file of each panic the hook beneath was given.
static GIVEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

static BEFORE: Quiet = Quiet {
    what: "a fault before the hook was installed",
    seldom: Seldom::new(Duration::from_secs(3600)),
};

static PARSING: Quiet = Quiet {
    what: "a fault parsing",
    seldom: Seldom::new(Duration::from_secs(3600)),
};

fn given() -> Vec<(String, String)> {
    std::mem::take(&mut *GIVEN.lock().unwrap())
}

fn panicked(message: &str) -> (String, String) {
    (message.to_string(), file!().to_string())
}

#[test]
fn a_quiet_panic_reaches_the_hook_beneath_once_an_interval_and_any_other_every_time() {
    std::panic::set_hook(Box::new(|info| {
        let message = info
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| info.payload().downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        let file = info
            .location()
            .map_or(String::new(), |at| at.file().to_string());
        GIVEN.lock().unwrap().push((message, file));
    }));

    // Without the wrapping hook, every panic caught reaches the hook, one a datagram.
    for i in 0..3 {
        assert_eq!(quietly(&BEFORE, || -> u8 { panic!("fault {i}") }), None);
    }
    assert_eq!(
        given(),
        [
            panicked("fault 0"),
            panicked("fault 1"),
            panicked("fault 2")
        ]
    );

    install_panic_hook();
    for i in 0..5 {
        assert_eq!(
            quietly(&PARSING, || -> u8 { panic!("parse fault {i}") }),
            None
        );
    }
    assert_eq!(quietly(&PARSING, || 7), Some(7));
    // The first is logged, with its own message and place; the rest of the interval is not.
    assert_eq!(given(), [panicked("parse fault 0")]);

    // A panic anywhere else, after a quiet one and outside one, reaches it as it would have.
    let elsewhere = std::panic::catch_unwind(|| -> u8 { panic!("elsewhere") });
    assert!(elsewhere.is_err());
    let outside = std::thread::spawn(|| -> u8 { panic!("on another thread") }).join();
    assert!(outside.is_err());
    assert_eq!(
        given(),
        [panicked("elsewhere"), panicked("on another thread")]
    );
}
