//! What the web build has done off the page's one thread, in a worker (`worker.js`) that
//! `aspen_client_io::worker` starts and asks. The page and its worker are one build's, so what
//! crosses between them is as the crates they share write it.
#![cfg(target_family = "wasm")]

use aspen_client_pictures::{Decoded, MAX_SIDE};
use aspen_limits::puzzle::Search;
use js_sys::Uint8Array;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, DedicatedWorkerGlobalScope, ImageBitmap, OffscreenCanvas,
    OffscreenCanvasRenderingContext2d,
};

/// The first nonce from `from` up to `to` that solves the puzzle (`aspen_limits::puzzle`), each
/// one a number JavaScript holds exactly.
#[wasm_bindgen]
pub fn solve_puzzle(challenge: &[u8], bits: u8, from: f64, to: f64) -> Option<f64> {
    Search::from(challenge, bits, from as u64)
        .step((to - from) as u64)
        .map(|nonce| nonce as f64)
}

/// A WOFF2 file's font; nothing for what is none.
#[wasm_bindgen]
pub fn unpack_font(woff2: &[u8]) -> Option<Vec<u8>> {
    wuff::decompress_woff2(woff2).ok()
}

/// A picture as its [`Decoded::into_parts`].
#[wasm_bindgen]
pub struct Picture {
    head: Vec<u8>,
    pixels: Vec<u8>,
}

#[wasm_bindgen]
impl Picture {
    /// Its two parts, in the page's own memory once they are handed over.
    pub fn parts(self) -> js_sys::Array {
        js_sys::Array::of2(
            &Uint8Array::from(&self.head[..]),
            &Uint8Array::from(&self.pixels[..]),
        )
    }
}

/// Decodes the picture `file` holds for `want` (`aspen_client_pictures::want_bytes`), a still by the browser, whose
/// decoders are many times this module's speed, and an animation, or what the browser will not
/// read, by `aspen_client_pictures`. Nothing for what is no picture.
#[wasm_bindgen]
pub async fn decode_picture(file: Uint8Array, want: &[u8]) -> Option<Picture> {
    let want = aspen_client_pictures::want_from(want)?;
    let bytes = file.to_vec();
    let drawn = match aspen_client_pictures::still_size(&bytes) {
        Some(source) => by_browser(&file, source, want.size(source, MAX_SIDE)).await,
        None => None,
    };
    let decoded = match drawn {
        Some(decoded) => decoded,
        None => aspen_client_pictures::decode(&bytes, want)?,
    };
    let (head, pixels) = decoded.into_parts();
    Some(Picture { head, pixels })
}

/// The still picture `file` holds, of `source` pixels as it shows, drawn by the browser at
/// `width` × `height`. `None` where it would not, or read it as another size: it turns a picture
/// by its orientation as `aspen_client_pictures` does, or the two would not agree on where
/// anything in it is.
async fn by_browser(
    file: &Uint8Array,
    source: (u32, u32),
    (width, height): (u32, u32),
) -> Option<Decoded> {
    let blob = Blob::new_with_u8_array_sequence(&js_sys::Array::of1(file)).ok()?;
    let worker: DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let bitmap = JsFuture::from(worker.create_image_bitmap_with_blob(&blob).ok()?);
    let bitmap: ImageBitmap = bitmap.await.ok()?.unchecked_into();
    let pixels = (bitmap.width(), bitmap.height())
        .eq(&source)
        .then(|| drawn(&bitmap, width, height))
        .flatten();
    bitmap.close();
    Decoded::of_still(width, height, pixels?, source)
}

/// `bitmap` scaled to `width` × `height`, in RGBA.
fn drawn(bitmap: &ImageBitmap, width: u32, height: u32) -> Option<Vec<u8>> {
    let canvas = OffscreenCanvas::new(width, height).ok()?;
    let options = js_sys::Object::new();
    // Kept in memory rather than on the GPU, which reading it back would wait for.
    js_sys::Reflect::set(&options, &"willReadFrequently".into(), &true.into()).ok()?;
    let context: OffscreenCanvasRenderingContext2d = canvas
        .get_context_with_context_options("2d", &options)
        .ok()??
        .unchecked_into();
    // Not among web-sys's.
    js_sys::Reflect::set(&context, &"imageSmoothingQuality".into(), &"high".into()).ok()?;
    context
        .draw_image_with_image_bitmap_and_dw_and_dh(
            bitmap,
            0.,
            0.,
            f64::from(width),
            f64::from(height),
        )
        .ok()?;
    let drawn = context
        .get_image_data(0., 0., f64::from(width), f64::from(height))
        .ok()?;
    Some(drawn.data().0)
}
