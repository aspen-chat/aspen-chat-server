//! The faces text falls back to in a browser: the files the TypeScript client ships (`shipped`),
//! listed into the build (`build.rs`) and served beside the app (`web/build.py`), each fetched only
//! once text needs a character in its `unicode-range`, as a browser fetches an `@font-face`
//! source. While a face is on its way, the browser's own fonts draw what it would where that can be
//! drawn a grapheme at a time (emoji and CJK), and a space stands elsewhere; once it is here, every
//! window is laid out again.

use super::shipped::{Families, Shipped};
use gpui_kit::{App, AsyncApp, FontBytes, LazyFont};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::task::Poll;

/// The listing `build.rs` writes, each face's file by the name it is served under.
static LISTED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/web_fonts.postcard"));

/// Where `web/build.py` lays the files out. What is under `/assets/` is kept by browsers for good,
/// since its name says what it holds.
const SERVED: &str = "/assets/fonts";

thread_local! {
    /// What is told when a face arrives.
    static TOLD: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };
    static ON_THEIR_WAY: Cell<usize> = const { Cell::new(0) };
}

/// Has the faces that arrive from here on redraw `cx`'s windows.
pub(super) fn tell(cx: &mut App) {
    TOLD.set(Some(cx.to_async()));
}

/// How many files have been asked for and are not here yet.
pub fn on_their_way() -> usize {
    ON_THEIR_WAY.get()
}

/// The families and their faces.
pub(super) fn read() -> Result<(Families, Vec<LazyFont>), String> {
    let Shipped { families, faces } =
        postcard::from_bytes(LISTED).map_err(|error| format!("the listing of fonts: {error}"))?;
    // A file two families draw from (the emoji face, at two sizes) is fetched and kept once.
    let mut files: BTreeMap<PathBuf, Arc<File>> = BTreeMap::new();
    let faces = faces
        .into_iter()
        .map(|face| {
            let file = files
                .entry(face.file)
                .or_insert_with_key(|name| {
                    Arc::new(File {
                        url: format!("{SERVED}/{}", name.display()),
                        state: Mutex::new(State::Unasked),
                    })
                })
                .clone();
            LazyFont {
                family: face.family.into(),
                italic: face.italic,
                ranges: face.ranges,
                size_adjust: face.size_adjust,
                load: Arc::new(move || ask(&file)),
            }
        })
        .collect();
    Ok((families, faces))
}

struct File {
    url: String,
    state: Mutex<State>,
}

#[derive(Clone)]
enum State {
    Unasked,
    OnItsWay,
    Here(Result<Arc<Vec<u8>>, String>),
}

/// `file`'s bytes if they are here, asking for them the first time.
fn ask(file: &Arc<File>) -> Poll<anyhow::Result<FontBytes>> {
    let mut state = file.state.lock().unwrap_or_else(|held| held.into_inner());
    match &*state {
        State::Here(Ok(bytes)) => Poll::Ready(Ok(bytes.clone())),
        State::Here(Err(error)) => Poll::Ready(Err(anyhow::Error::msg(error.clone()))),
        State::OnItsWay => Poll::Pending,
        State::Unasked => {
            *state = State::OnItsWay;
            ON_THEIR_WAY.set(ON_THEIR_WAY.get() + 1);
            let file = file.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let bytes = fetch(&file.url).await.map(Arc::new);
                *file.state.lock().unwrap_or_else(|held| held.into_inner()) = State::Here(bytes);
                ON_THEIR_WAY.set(ON_THEIR_WAY.get() - 1);
                // Borrowed only to be copied out: what it is told may ask for more faces.
                let told = TOLD.with_borrow(Clone::clone);
                if let Some(cx) = told {
                    cx.update(|cx| {
                        cx.text_system().lazy_fonts_arrived();
                        cx.refresh_windows();
                    });
                }
            });
            Poll::Pending
        }
    }
}

async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let said = |error| format!("{url}: {error}");
    let woff2 = aspen_client_io::own_file(url).await.map_err(said)?;
    aspen_client_io::unpack_font(&woff2).await.map_err(said)
}
