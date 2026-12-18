//! Runs the helper as the app does and checks what it draws: a page's frame arrives with the
//! page's colours, a resize draws at the new size, frames wait for the app to take the last one,
//! and the helper exits once the app closes its input. A plugin's view says `hello` with the
//! app's context, its port carries messages both ways, and its leaving is told. The helper is the
//! one cargo built, or the one `ASPEN_BROWSER` names.

use aspen_browser_protocol::{Command, Event, Face, Page, Size, VERSION, ViewId};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpListener;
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
        // On macOS CEF runs only from an app bundle, so there the test runs the helper
        // `desktop/macos/bundle.py` laid out, named by `ASPEN_BROWSER`.
        let helper = std::env::var_os("ASPEN_BROWSER")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_aspen-browser").into());
        let mut child = std::process::Command::new(helper)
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

    /// The next event of `view` other than a frame or a change of loading or cursor.
    fn told(&self, view: ViewId) -> Event {
        loop {
            match self.events.recv_timeout(PATIENCE) {
                Ok(Event::Frame { .. } | Event::Loading { .. } | Event::Cursor { .. }) => {}
                Ok(event) if event_view(&event) == view => return event,
                Ok(_) => {}
                Err(error) => panic!("nothing was told: {error}"),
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

fn event_view(event: &Event) -> ViewId {
    match event {
        Event::Frame { view, .. }
        | Event::Cursor { view, .. }
        | Event::Loading { view, .. }
        | Event::LoadFailed { view, .. }
        | Event::Bridge { view, .. }
        | Event::Left { view }
        | Event::OpenUrl { view, .. }
        | Event::FocusOut { view, .. }
        | Event::Composition { view, .. }
        | Event::FullScreen { view, .. }
        | Event::Crashed { view } => *view,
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
        context: None,
        faces: Vec::new(),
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

/// A plugin's view that answers `hello` with the context it was given, echoes what comes over its
/// port, and on `leave` goes to another page.
const PLUGIN_VIEW: &str = "<!doctype html><script>
addEventListener('message', (hello) => {
  if (hello.data?.type !== 'hello') return;
  const port = hello.ports[0];
  port.onmessage = (event) => {
    if (event.data.type === 'leave') { location.href = '/gone'; return; }
    port.postMessage({ type: 'echo', got: event.data });
  };
  port.postMessage({ type: 'hello', context: hello.data.context });
});
</script>";

/// Serves `page` at every path of an origin of its own on a loopback address, as a deployment in
/// development serves a plugin's view, and returns that origin. A page at a data address would
/// not do: it takes the shell's Content-Security-Policy, which runs no script but the shell's own.
fn serve(page: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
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
    origin
}

/// What a bridge event of `view` carries, read as JSON.
fn bridged(event: Event, view: ViewId) -> serde_json::Value {
    match event {
        Event::Bridge {
            view: from,
            message,
        } if from == view => serde_json::from_str(&message).expect("the message is JSON"),
        other => panic!("expected a message over the bridge, got {other:?}"),
    }
}

#[test]
fn a_plugin_view_s_bridge_carries_messages_both_ways_until_it_leaves() {
    let mut helper = Helper::start();
    helper.send(Command::Open {
        view: 3,
        page: Page::PluginView {
            src: format!("{}/view", serve(PLUGIN_VIEW)),
            title: "A plugin's view".into(),
        },
        size: Size {
            width: 100,
            height: 100,
            scale: 1.,
        },
        background: 0xffff_ffff,
        context: Some(r#"{"channel":"c1","theme":{"bg":"</script>"}}"#.into()),
        faces: Vec::new(),
    });

    assert_eq!(
        bridged(helper.told(3), 3),
        serde_json::json!({
            "type": "hello",
            "context": { "channel": "c1", "theme": { "bg": "</script>" } },
        })
    );

    helper.send(Command::Post {
        view: 3,
        message: r#"{"aspen":1,"type":"event","n":[1,2]}"#.into(),
    });
    assert_eq!(
        bridged(helper.told(3), 3),
        serde_json::json!({
            "type": "echo",
            "got": { "aspen": 1, "type": "event", "n": [1, 2] },
        })
    );

    // A message that is not JSON is never run in the shell.
    helper.send(Command::Post {
        view: 3,
        message: "}) ; aspenShell = null; ({".into(),
    });
    helper.send(Command::Post {
        view: 3,
        message: r#"{"type":"leave"}"#.into(),
    });
    match helper.told(3) {
        Event::Left { view: 3 } => {}
        other => panic!("expected the view to leave, got {other:?}"),
    }
    helper.send(Command::Close { view: 3 });
}

/// A plugin's view that answers each theme it is told, in `hello` and after, with the faces it
/// names: how long each file is and its first byte, and whether it is an `ArrayBuffer`.
const FONT_VIEW: &str = "<!doctype html><script>
const tell = (port, theme) => port.postMessage({ faces: theme.fonts.faces.map((face) => ({
  family: face.family, weight: face.weight, style: face.style,
  buffer: face.data instanceof ArrayBuffer, length: face.data.byteLength,
  first: new Uint8Array(face.data)[0] })), sans: theme.fonts.sans });
addEventListener('message', (event) => {
  const port = event.ports[0];
  port.onmessage = ({ data }) => tell(port, data.theme);
  tell(port, event.data.context.theme);
});
</script>";

#[test]
fn a_plugin_view_is_handed_the_person_s_own_faces_as_files() {
    let face = |family: &str, file: &[u8]| {
        Face::new(family.into(), "100 900".into(), "italic".into(), file)
    };
    let told = |family: &str, length: usize, first: u8| {
        serde_json::json!({
            "family": family, "weight": "100 900", "style": "italic",
            "buffer": true, "length": length, "first": first,
        })
    };
    let mut helper = Helper::start();
    helper.send(Command::Open {
        view: 4,
        page: Page::PluginView {
            src: format!("{}/view", serve(FONT_VIEW)),
            title: "A plugin's view".into(),
        },
        size: Size {
            width: 100,
            height: 100,
            scale: 1.,
        },
        background: 0xffff_ffff,
        context: Some(r#"{"theme":{"fonts":{"sans":"A","faces":[]}}}"#.into()),
        faces: vec![face("AspenFont1", &[7, 8, 9])],
    });
    assert_eq!(
        bridged(helper.told(4), 4),
        serde_json::json!({ "faces": [told("AspenFont1", 3, 7)], "sans": "A" })
    );

    // A file as large as a face of many scripts is.
    let large = vec![5; 20 << 20];
    helper.send(Command::Faces {
        view: 4,
        faces: vec![face("AspenFont2", &large), face("AspenFont3", &[1])],
    });
    helper.send(Command::Post {
        view: 4,
        message: r#"{"aspen":1,"type":"theme","theme":{"fonts":{"sans":"B","faces":[]}}}"#.into(),
    });
    assert_eq!(
        bridged(helper.told(4), 4),
        serde_json::json!({
            "faces": [told("AspenFont2", large.len(), 5), told("AspenFont3", 1, 1)],
            "sans": "B",
        })
    );
    helper.send(Command::Close { view: 4 });
}
