//! What the desktop client and its browser helper (`aspen-browser`) say to each other.
//!
//! The app spawns the helper and speaks to it over the helper's standard input and output: the
//! app sends [`Command`]s and the helper answers with [`Event`]s, each written by [`write`] as its
//! length and then its bytes and read back by [`read`]. The first command is always
//! [`Command::Hello`]. Each page the app shows is a view, named by a [`ViewId`] the app chooses,
//! which the helper draws off screen and sends as [`Event::Frame`]s.
//!
//! The helper puts every page in an iframe of a shell page it serves itself, at [`SHELL_ORIGIN`],
//! giving the iframe the attributes [`frames`] reads from `spec/embed_frames.json`, which the
//! TypeScript client gives its own iframes, so a page runs sandboxed alike in both clients.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::sync::OnceLock;

/// Raised whenever a message changes shape, so an app and a helper from different builds refuse
/// each other rather than misreading each other.
pub const VERSION: u32 = 1;

/// The host the helper serves its shell pages from. Twitch's player wants the embedding page's
/// hostname as `parent`, and in the desktop client that page is the shell.
pub const SHELL_HOST: &str = "embed.aspen.invalid";

/// The origin of the shell pages, `https` so that they are a secure context and send a referrer
/// as the web client's pages do. Nothing is fetched from it: the helper answers every request to
/// it itself, and only those the shell's own main frame makes. `.invalid` can name no real host.
pub const SHELL_ORIGIN: &str = "https://embed.aspen.invalid";

/// The most bytes one message may hold: a frame of [`MAX_VIEW_PIXELS`] and what comes with it.
pub const MAX_MESSAGE_BYTES: usize = MAX_VIEW_PIXELS * 4 + 4096;

/// The most device pixels a view is drawn at; the helper draws a larger view at this size.
pub const MAX_VIEW_PIXELS: usize = 4096 * 4096;

/// A view, named by the app, unique for as long as the helper runs.
pub type ViewId = u64;

/// What the app tells the helper.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Command {
    /// The first command, before any other. The helper starts Chromium in `locale` (a BCP 47 tag)
    /// and asks pages for `accept_languages` (a comma-separated list), and exits when `version`
    /// is not its own [`VERSION`].
    Hello {
        version: u32,
        locale: String,
        accept_languages: String,
    },
    /// Shows `page` in a new view of `size`, on a background of `background` (`0xAARRGGBB`), drawn
    /// until the page paints. A view starts hidden and unfocused.
    Open {
        view: ViewId,
        page: Page,
        size: Size,
        background: u32,
    },
    Resize {
        view: ViewId,
        size: Size,
    },
    /// Whether any of the view is on screen. A hidden view sends no frames, and its page is told
    /// it is hidden, as a page in a background tab is.
    Visible {
        view: ViewId,
        visible: bool,
    },
    Mouse {
        view: ViewId,
        event: Mouse,
    },
    Key {
        view: ViewId,
        event: Key,
    },
    Ime {
        view: ViewId,
        event: Ime,
    },
    /// Whether the view holds the app's keyboard focus.
    Focus {
        view: ViewId,
        focused: bool,
    },
    /// The view was entered by keyboard (Tab or Shift-Tab): the page's frame takes the focus, and
    /// the page's own order of focus goes on from there.
    FocusInto {
        view: ViewId,
    },
    /// For a [`Page::PluginView`]: what the next `hello` says (`spec/plugins.md`, Views), as JSON.
    /// The app sends it before the view's first load and again whenever it changes, so `hello`
    /// says what is current when the page loads.
    Context {
        view: ViewId,
        context: String,
    },
    /// For a [`Page::PluginView`]: posts `message` (JSON) to the page over its port, if the page
    /// still holds one. The app gives each message its `"aspen": 1`.
    Post {
        view: ViewId,
        message: String,
    },
    /// The app has drawn the view's last [`Event::Frame`] and can take another.
    FrameTaken {
        view: ViewId,
    },
    Close {
        view: ViewId,
    },
}

/// What a view shows.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Page {
    /// A provider's video player at `src`, framed as the video card frames it ([`frames`]'s
    /// `player`). `title` names the frame for assistive technology.
    Player { src: String, title: String },
    /// A plugin's view of a channel at `src`, framed as the plugin channel frames it ([`frames`]'s
    /// `pluginView`), with the bridge of `spec/plugins.md`.
    PluginView { src: String, title: String },
}

/// A view's size in logical pixels, and how many device pixels make one.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

/// The keys and mouse buttons held during an input event.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// Command on macOS, the Windows key elsewhere.
    pub platform: bool,
    pub left_button: bool,
    pub middle_button: bool,
    pub right_button: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// A pointer event, at `x` and `y` in logical pixels from the view's top left corner.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub enum Mouse {
    Move {
        x: f32,
        y: f32,
        modifiers: Modifiers,
    },
    /// The pointer left the view, last seen at `x` and `y`.
    Leave {
        x: f32,
        y: f32,
        modifiers: Modifiers,
    },
    /// `clicks` counts the presses in quick succession this one ends: 2 for a double click.
    Press {
        x: f32,
        y: f32,
        button: MouseButton,
        clicks: u32,
        modifiers: Modifiers,
    },
    Release {
        x: f32,
        y: f32,
        button: MouseButton,
        clicks: u32,
        modifiers: Modifiers,
    },
    /// A wheel or trackpad scroll of `delta_x` and `delta_y` logical pixels, positive to the
    /// right and down as a browser's wheel events count them.
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: Modifiers,
    },
}

/// A key event as Chromium takes it: a key going down, the character it types, and the key
/// coming up, each its own event, as Windows sends `WM_KEYDOWN`, `WM_CHAR`, and `WM_KEYUP`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub kind: KeyKind,
    /// The key's Windows virtual key code, or for [`KeyKind::Char`] the character typed.
    pub windows_key_code: i32,
    /// The platform's own code for the physical key (an X11 keycode on Linux), from which
    /// Chromium reads a key event's `code`; 0 when unknown.
    pub native_key_code: i32,
    /// The character the key types with the modifiers held, as a UTF-16 code unit; 0 for none.
    pub character: u16,
    /// The character the key types with no modifiers held; 0 for none.
    pub unmodified_character: u16,
    pub modifiers: Modifiers,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Down,
    Up,
    Char,
}

/// Text arriving through an input method. Ranges count UTF-16 code units of the page's focused
/// field.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Ime {
    /// The text being composed, which replaces `replacing` (or the composition so far, or the
    /// selection) and is shown marked, with `selected` selected within it.
    Compose {
        text: String,
        replacing: Option<Span>,
        selected: Span,
    },
    /// Text composed, or typed, which replaces `replacing` (or the composition, or the
    /// selection).
    Commit {
        text: String,
        replacing: Option<Span>,
    },
    /// The composition ends as it stands.
    Finish,
    /// The composition is thrown away.
    Cancel,
}

/// A range of UTF-16 code units, `start` to `end`, end not included.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

/// What the helper tells the app.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Event {
    /// The view's whole picture, `width` by `height` device pixels, in BGRA order, each row
    /// `width * 4` bytes. The helper sends no other frame of the view until the app answers
    /// [`Command::FrameTaken`], and then sends the latest picture, so the app is never behind by
    /// more than one.
    Frame {
        view: ViewId,
        width: u32,
        height: u32,
        #[serde(with = "serde_bytes")]
        pixels: Vec<u8>,
    },
    /// The pointer over the view should look like `cursor`.
    Cursor { view: ViewId, cursor: Cursor },
    /// The view's page started or stopped loading.
    Loading { view: ViewId, loading: bool },
    /// The view's page could not be loaded: `code` is Chromium's network error, `text` its name.
    LoadFailed {
        view: ViewId,
        code: i32,
        text: String,
    },
    /// For a [`Page::PluginView`]: what the page posted over its port (JSON), passed on as the
    /// page wrote it, for the app to check.
    Bridge { view: ViewId, message: String },
    /// For a [`Page::PluginView`]: the frame loaded something after the view's own page (a link,
    /// a redirect, a reload), so its port is closed, and the app offers to load the view again.
    Left { view: ViewId },
    /// The page asks for `url` to be opened in a new window, which the app may open in the
    /// system's browser. Sent only for an `http` or `https` URL, and only on a person's gesture.
    OpenUrl { view: ViewId, url: String },
    /// The page's focus has left it past its last focusable element, or before its first when
    /// `forward` is false, for the app to move its own focus on.
    FocusOut { view: ViewId, forward: bool },
    /// Where an input method's composition is, in logical pixels within the view, for the app to
    /// place the input method's window by.
    Composition { view: ViewId, bounds: Rect },
    /// The process drawing the view's page ended; the view shows nothing more until it is
    /// opened again.
    Crashed { view: ViewId },
}

/// A rectangle in logical pixels within a view.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What the pointer looks like over a page, as CSS's `cursor` names them; the ones a platform
/// lacks are drawn as their nearest.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Default,
    Pointer,
    Text,
    VerticalText,
    Crosshair,
    Move,
    Grab,
    Grabbing,
    NotAllowed,
    Wait,
    Progress,
    Help,
    ContextMenu,
    Cell,
    Copy,
    Alias,
    NoDrop,
    ResizeColumn,
    ResizeRow,
    ResizeEast,
    ResizeWest,
    ResizeNorth,
    ResizeSouth,
    ResizeEastWest,
    ResizeNorthSouth,
    ResizeNorthEastSouthWest,
    ResizeNorthWestSouthEast,
    ZoomIn,
    ZoomOut,
    None,
}

/// Writes `message` to `to` as its length (four bytes, little-endian) and its bytes.
pub fn write<T: Serialize>(to: &mut impl Write, message: &T) -> io::Result<()> {
    let bytes = postcard::to_stdvec(message).map_err(io::Error::other)?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a message of {} bytes is too long to send", bytes.len()),
        ));
    }
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(&bytes)?;
    to.flush()
}

/// Reads one message [`write`] wrote, or `None` when `from` ends before the next begins.
pub fn read<T: for<'de> Deserialize<'de>>(from: &mut impl Read) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    match from.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a message of {length} bytes is longer than any sent"),
        ));
    }
    let mut bytes = vec![0; length];
    from.read_exact(&mut bytes)?;
    postcard::from_bytes(&bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The attributes of the iframe a page is put in, as `spec/embed_frames.json` gives them.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrameAttributes {
    pub sandbox: String,
    /// The permissions policy (`allow`); `None` gives the iframe no `allow` attribute.
    pub allow: Option<String>,
    pub referrer_policy: String,
}

/// The frames of `spec/embed_frames.json`, which the TypeScript client's iframes have too.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Frames {
    pub player: FrameAttributes,
    pub plugin_view: FrameAttributes,
}

/// The frames both clients put pages in, read once from `spec/embed_frames.json`.
pub fn frames() -> &'static Frames {
    static FRAMES: OnceLock<Frames> = OnceLock::new();
    FRAMES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../spec/embed_frames.json"))
            .expect("spec/embed_frames.json is the frames' attributes")
    })
}

impl Page {
    /// The attributes of the iframe this page is put in.
    pub fn frame(&self) -> &'static FrameAttributes {
        match self {
            Page::Player { .. } => &frames().player,
            Page::PluginView { .. } => &frames().plugin_view,
        }
    }
}

/// The shell's half of a plugin view's bridge (`spec/plugins.md`, Views): it says `hello` to the
/// frame's first load with a `MessagePort`, passes on what the page posts over that port alone,
/// and closes the port at any later load. It is written for any embedder: the helper's shell
/// page runs it, and so can the web build for its own iframes.
pub const BRIDGE_SCRIPT: &str = include_str!("bridge.js");

#[cfg(test)]
mod tests {
    use super::*;

    fn modifiers() -> Modifiers {
        Modifiers {
            shift: true,
            control: false,
            alt: true,
            platform: false,
            left_button: true,
            middle_button: false,
            right_button: true,
        }
    }

    fn round_trip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
        message: T,
    ) {
        let mut bytes = Vec::new();
        write(&mut bytes, &message).unwrap();
        let mut from = bytes.as_slice();
        assert_eq!(read::<T>(&mut from).unwrap(), Some(message));
        assert!(from.is_empty(), "the message was read to its end");
        assert_eq!(read::<T>(&mut from).unwrap(), None);
    }

    #[test]
    fn every_command_round_trips() {
        let size = Size {
            width: 640,
            height: 360,
            scale: 1.5,
        };
        let commands = [
            Command::Hello {
                version: VERSION,
                locale: "es-419".into(),
                accept_languages: "es-419,es,en".into(),
            },
            Command::Open {
                view: 1,
                page: Page::Player {
                    src: "https://www.youtube-nocookie.com/embed/x".into(),
                    title: "A video".into(),
                },
                size,
                background: 0xff10_2030,
            },
            Command::Open {
                view: 2,
                page: Page::PluginView {
                    src: "https://chat.example/api/v1/plugins/p/assets/view.html".into(),
                    title: "Board".into(),
                },
                size,
                background: 0,
            },
            Command::Resize { view: 1, size },
            Command::Visible {
                view: 1,
                visible: true,
            },
            Command::Mouse {
                view: 1,
                event: Mouse::Move {
                    x: 1.5,
                    y: 2.0,
                    modifiers: modifiers(),
                },
            },
            Command::Mouse {
                view: 1,
                event: Mouse::Leave {
                    x: -1.0,
                    y: 2.0,
                    modifiers: Modifiers::default(),
                },
            },
            Command::Mouse {
                view: 1,
                event: Mouse::Press {
                    x: 3.0,
                    y: 4.0,
                    button: MouseButton::Middle,
                    clicks: 2,
                    modifiers: modifiers(),
                },
            },
            Command::Mouse {
                view: 1,
                event: Mouse::Release {
                    x: 3.0,
                    y: 4.0,
                    button: MouseButton::Right,
                    clicks: 1,
                    modifiers: modifiers(),
                },
            },
            Command::Mouse {
                view: 1,
                event: Mouse::Wheel {
                    x: 3.0,
                    y: 4.0,
                    delta_x: -12.5,
                    delta_y: 40.0,
                    modifiers: modifiers(),
                },
            },
            Command::Key {
                view: 1,
                event: Key {
                    kind: KeyKind::Down,
                    windows_key_code: 0x41,
                    native_key_code: 38,
                    character: u16::from(b'a'),
                    unmodified_character: u16::from(b'a'),
                    modifiers: modifiers(),
                },
            },
            Command::Key {
                view: 1,
                event: Key {
                    kind: KeyKind::Char,
                    windows_key_code: 0x4e2d,
                    native_key_code: 0,
                    character: 0x4e2d,
                    unmodified_character: 0x4e2d,
                    modifiers: Modifiers::default(),
                },
            },
            Command::Key {
                view: 1,
                event: Key {
                    kind: KeyKind::Up,
                    windows_key_code: 0x0d,
                    native_key_code: 36,
                    character: 0,
                    unmodified_character: 0,
                    modifiers: Modifiers::default(),
                },
            },
            Command::Ime {
                view: 1,
                event: Ime::Compose {
                    text: "にほ".into(),
                    replacing: Some(Span { start: 0, end: 1 }),
                    selected: Span { start: 2, end: 2 },
                },
            },
            Command::Ime {
                view: 1,
                event: Ime::Commit {
                    text: "日本".into(),
                    replacing: None,
                },
            },
            Command::Ime {
                view: 1,
                event: Ime::Finish,
            },
            Command::Ime {
                view: 1,
                event: Ime::Cancel,
            },
            Command::Focus {
                view: 1,
                focused: true,
            },
            Command::FocusInto { view: 1 },
            Command::Context {
                view: 2,
                context: r#"{"plugin":"p"}"#.into(),
            },
            Command::Post {
                view: 2,
                message: r#"{"aspen":1,"type":"theme"}"#.into(),
            },
            Command::FrameTaken { view: 1 },
            Command::Close { view: 1 },
        ];
        for command in commands {
            round_trip(command);
        }
    }

    #[test]
    fn every_event_round_trips() {
        let events = [
            Event::Frame {
                view: 1,
                width: 2,
                height: 1,
                pixels: vec![1, 2, 3, 255, 4, 5, 6, 255],
            },
            Event::Cursor {
                view: 1,
                cursor: Cursor::ResizeNorthWestSouthEast,
            },
            Event::Loading {
                view: 1,
                loading: true,
            },
            Event::LoadFailed {
                view: 1,
                code: -105,
                text: "ERR_NAME_NOT_RESOLVED".into(),
            },
            Event::Bridge {
                view: 2,
                message: r#"{"aspen":1,"type":"request","id":1}"#.into(),
            },
            Event::Left { view: 2 },
            Event::OpenUrl {
                view: 1,
                url: "https://example.com/".into(),
            },
            Event::FocusOut {
                view: 1,
                forward: true,
            },
            Event::Composition {
                view: 1,
                bounds: Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 0.0,
                    height: 18.0,
                },
            },
            Event::Crashed { view: 1 },
        ];
        for event in events {
            round_trip(event);
        }
    }

    #[test]
    fn messages_follow_each_other() {
        let mut bytes = Vec::new();
        write(&mut bytes, &Command::FrameTaken { view: 7 }).unwrap();
        write(&mut bytes, &Command::Close { view: 7 }).unwrap();
        let mut from = bytes.as_slice();
        assert_eq!(
            read::<Command>(&mut from).unwrap(),
            Some(Command::FrameTaken { view: 7 })
        );
        assert_eq!(
            read::<Command>(&mut from).unwrap(),
            Some(Command::Close { view: 7 })
        );
        assert_eq!(read::<Command>(&mut from).unwrap(), None);
    }

    #[test]
    fn a_message_cut_short_is_an_error() {
        let mut bytes = Vec::new();
        write(&mut bytes, &Command::Close { view: 7 }).unwrap();
        bytes.pop();
        assert_eq!(
            read::<Command>(&mut bytes.as_slice()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn a_length_past_the_limit_is_refused_unread() {
        let length = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
        let bytes = length.to_le_bytes();
        assert_eq!(
            read::<Command>(&mut bytes.as_slice()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn the_largest_frame_fits_a_message() {
        let side = 4096;
        let pixels = vec![0; MAX_VIEW_PIXELS * 4];
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            &Event::Frame {
                view: ViewId::MAX,
                width: side,
                height: side,
                pixels,
            },
        )
        .unwrap();
        assert!(bytes.len() <= MAX_MESSAGE_BYTES + 4);
    }

    #[test]
    fn the_frames_are_the_spec_s() {
        let frames = frames();
        assert!(frames.player.sandbox.contains("allow-same-origin"));
        assert!(!frames.plugin_view.sandbox.contains("allow-same-origin"));
        assert_eq!(frames.plugin_view.allow, None);
        assert_eq!(frames.plugin_view.referrer_policy, "no-referrer");
    }
}
