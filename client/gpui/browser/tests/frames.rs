//! Runs the helper as the app does and checks what it draws: a page's frame arrives with the
//! page's colours, a resize draws at the new size, frames wait for the app to take the last one,
//! and the helper exits once the app closes its input.

use aspen_browser_protocol::{Command, Event, Page, Size, VERSION, ViewId};
use std::io::{BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(60);

struct Helper {
    child: Child,
    input: BufWriter<ChildStdin>,
    events: Receiver<Event>,
}

impl Helper {
    fn start() -> Helper {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_aspen-browser"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the helper starts");
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut helper = Helper {
            input: BufWriter::new(child.stdin.take().unwrap()),
            events: read_events(output),
            child,
        };
        helper.send(Command::Hello {
            version: VERSION,
            locale: "en-US".into(),
            accept_languages: "en-US,en".into(),
        });
        helper
    }

    fn send(&mut self, command: Command) {
        aspen_browser_protocol::write(&mut self.input, &command).unwrap();
        self.input.flush().unwrap();
    }

    /// The next frame of `view`, skipping every other event.
    fn frame(&self, view: ViewId) -> (u32, u32, Vec<u8>) {
        let started = Instant::now();
        loop {
            let left = PATIENCE.saturating_sub(started.elapsed());
            match self.events.recv_timeout(left) {
                Ok(Event::Frame {
                    view: framed,
                    width,
                    height,
                    pixels,
                }) if framed == view => return (width, height, pixels),
                Ok(Event::Crashed { .. } | Event::LoadFailed { .. }) => {
                    panic!("the page did not draw")
                }
                Ok(_) => {}
                Err(error) => panic!("no frame arrived: {error}"),
            }
        }
    }

    /// Whether any frame arrives within `wait`.
    fn any_frame_within(&self, wait: Duration) -> bool {
        let started = Instant::now();
        loop {
            match self
                .events
                .recv_timeout(wait.saturating_sub(started.elapsed()))
            {
                Ok(Event::Frame { .. }) => return true,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => panic!("the helper ended"),
            }
        }
    }
}

fn read_events(mut output: BufReader<ChildStdout>) -> Receiver<Event> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(Some(event)) = aspen_browser_protocol::read::<Event>(&mut output) {
            if sender.send(event).is_err() {
                break;
            }
        }
    });
    receiver
}

/// The pixel at `x`, `y` of a BGRA picture `width` wide, as red, green, and blue.
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8) {
    let at = ((y * width + x) * 4) as usize;
    (pixels[at + 2], pixels[at + 1], pixels[at])
}

fn page(colour: &str) -> Page {
    Page::Player {
        src: format!("data:text/html,<body style='margin:0;background:{colour}'></body>"),
        title: "A test page".into(),
    }
}

#[test]
fn a_page_is_drawn_resized_and_closed() {
    let mut helper = Helper::start();
    let size = Size {
        width: 200,
        height: 100,
        scale: 2.,
    };
    helper.send(Command::Open {
        view: 1,
        page: page("rgb(255,0,0)"),
        size,
        background: 0xff00_00ff,
    });
    helper.send(Command::Visible {
        view: 1,
        visible: true,
    });

    // The shell's background shows until the page in its frame paints; the page is red.
    let started = Instant::now();
    let (width, height, pixels) = loop {
        let (width, height, pixels) = helper.frame(1);
        if (width, height) == (400, 200)
            && pixel(&pixels, width, width / 2, height / 2) == (255, 0, 0)
        {
            break (width, height, pixels);
        }
        assert!(started.elapsed() < PATIENCE, "the page never painted");
        helper.send(Command::FrameTaken { view: 1 });
    };
    assert_eq!((width, height), (400, 200), "drawn at the view's scale");
    assert_eq!(pixels.len(), 400 * 200 * 4);
    assert_eq!(pixel(&pixels, width, 0, 0), (255, 0, 0));
    assert_eq!(pixel(&pixels, width, width - 1, height - 1), (255, 0, 0));

    // Until the app takes that frame, no other comes, however the page changes.
    helper.send(Command::Resize {
        view: 1,
        size: Size {
            width: 120,
            height: 80,
            scale: 1.,
        },
    });
    assert!(!helper.any_frame_within(Duration::from_secs(2)));
    helper.send(Command::FrameTaken { view: 1 });
    let started = Instant::now();
    loop {
        let (width, height, _) = helper.frame(1);
        if (width, height) == (120, 80) {
            break;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "the view was never drawn resized"
        );
        helper.send(Command::FrameTaken { view: 1 });
    }

    helper.send(Command::Close { view: 1 });
    drop(helper.input);
    let started = Instant::now();
    loop {
        if let Some(status) = helper.child.try_wait().unwrap() {
            assert!(status.success(), "the helper exited with {status}");
            break;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "the helper did not exit once its input closed"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
