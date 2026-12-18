//! What a reader does with a file a message holds (`mediaFile.ts`): saving it, putting a picture
//! on the clipboard, copying its address, and opening it elsewhere. Each reads the file from the
//! deployment's storage as a picture is read, without credentials, and says in a notification
//! what went wrong when it does.

#[cfg(not(target_family = "wasm"))]
use crate::media::Media;
use aspen_client_core::call_files::safe_file_name;
use aspen_client_core::i18n::tr;
use aspen_client_io::{Io, SaveFailure};
use futures::future::LocalBoxFuture;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
#[cfg(not(target_family = "wasm"))]
use std::io::Cursor;

/// The most of a picture read to be copied: a deployment's largest attachment.
#[cfg(not(target_family = "wasm"))]
const MAX_COPIED_BYTES: usize = 256 << 20;

/// Says `text` in a notification over the window.
fn tell(text: String, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::new().message(text), cx);
}

fn failure_text(failure: &SaveFailure) -> String {
    match failure {
        SaveFailure::Unreadable => tr::context_menu::unreadable_file(),
        SaveFailure::Refused(status) => tr::context_menu::file_failed(format!("HTTP {status}")),
        SaveFailure::Unwritten(reason) => tr::context_menu::file_failed(reason),
    }
}

/// Where a file is saved: a path natively, and a download's name in a browser.
#[cfg(not(target_family = "wasm"))]
type Target = std::path::PathBuf;
#[cfg(target_family = "wasm")]
type Target = String;

/// Saves a file named `name`, made safe to save under (`safe_file_name`), by `save`: natively where the reader picks, starting in their
/// downloads, and in a browser as its downloads are saved. What goes wrong is said in a
/// notification.
fn save_as(
    name: String,
    save: impl FnOnce(Target) -> LocalBoxFuture<'static, Result<(), SaveFailure>> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let name = safe_file_name(&name);
    #[cfg(not(target_family = "wasm"))]
    {
        let start = dirs::download_dir()
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        let picked = cx.prompt_for_new_path(&start, Some(&name));
        window
            .spawn(cx, async move |cx| {
                let path = match picked.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(error)) => {
                        let _ = cx.update(|window, cx| {
                            tell(tr::context_menu::file_failed(error), window, cx)
                        });
                        return;
                    }
                };
                if let Err(failure) = save(path).await {
                    let _ = cx.update(|window, cx| tell(failure_text(&failure), window, cx));
                }
            })
            .detach();
    }
    #[cfg(target_family = "wasm")]
    window
        .spawn(cx, async move |cx| {
            if let Err(failure) = save(name).await {
                let _ = cx.update(|window, cx| tell(failure_text(&failure), window, cx));
            }
        })
        .detach();
}

/// Saves the file at `url` under `name`.
pub fn save_from(io: &Io, url: String, name: String, window: &mut Window, cx: &mut App) {
    let io = io.clone();
    save_as(name, move |target| io.save_media(url, target), window, cx);
}

/// Saves `bytes`, a file of the media type `mime` this app made, under `name`.
pub fn save_made(
    io: &Io,
    name: String,
    bytes: Vec<u8>,
    mime: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    let io = io.clone();
    #[cfg(not(target_family = "wasm"))]
    let _ = mime;
    save_as(
        name,
        move |target| {
            #[cfg(not(target_family = "wasm"))]
            return io.save_bytes(target, bytes);
            #[cfg(target_family = "wasm")]
            return io.save_bytes(target, bytes, mime);
        },
        window,
        cx,
    );
}

/// Whether pictures can be put on the clipboard here: in a browser, only on a secure page with
/// the Clipboard API.
pub fn can_copy_pictures(io: &Io) -> bool {
    #[cfg(target_family = "wasm")]
    return io.can_copy_pictures();
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = io;
        true
    }
}

/// Puts the picture at `url` on the clipboard as a PNG, the one picture type every clipboard
/// takes. The browser reads the picture and makes the PNG itself, off the page's one thread.
#[cfg(target_family = "wasm")]
pub fn copy_picture(io: &Io, url: String, window: &mut Window, cx: &mut App) {
    // Begun within the press, outside which Safari refuses to write.
    let copying = io.copy_picture(url);
    window
        .spawn(cx, async move |cx| {
            let said = match copying.await {
                Ok(()) => tr::context_menu::copied_picture(),
                Err(failure) => failure_text(&failure),
            };
            let _ = cx.update(|window, cx| tell(said, window, cx));
        })
        .detach();
}

/// Puts the picture at `url` on the clipboard as a PNG, the one picture type every clipboard
/// takes.
#[cfg(not(target_family = "wasm"))]
pub fn copy_picture(_: &Io, url: String, window: &mut Window, cx: &mut App) {
    let reader = Media::global(cx).reader();
    let background = cx.background_executor().clone();
    window
        .spawn(cx, async move |cx| {
            // A picture past the limit is read in part, which fails to decode below.
            let read = match reader
                .read_media(url, MAX_COPIED_BYTES, Box::new(|_| false))
                .await
            {
                Ok(read) if read.is_success() => read,
                Ok(read) => {
                    let failure = SaveFailure::Refused(read.status);
                    let _ = cx.update(|window, cx| tell(failure_text(&failure), window, cx));
                    return;
                }
                Err(_) => {
                    let failure = SaveFailure::Unreadable;
                    let _ = cx.update(|window, cx| tell(failure_text(&failure), window, cx));
                    return;
                }
            };
            let png = background.spawn(async move { as_png(&read.body) }).await;
            let _ = cx.update(|window, cx| match png {
                Ok(png) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                        ImageFormat::Png,
                        png,
                    )));
                    tell(tr::context_menu::copied_picture(), window, cx);
                }
                Err(error) => tell(tr::context_menu::file_failed(error), window, cx),
            });
        })
        .detach();
}

/// `bytes`, a picture of any type this build decodes, as a PNG; what the decoder or encoder
/// said otherwise.
#[cfg(not(target_family = "wasm"))]
fn as_png(bytes: &[u8]) -> Result<Vec<u8>, image::ImageError> {
    if image::guess_format(bytes)? == image::ImageFormat::Png {
        return Ok(bytes.to_vec());
    }
    let picture = image::load_from_memory(bytes)?;
    let mut png = Vec::new();
    picture.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(png)
}

/// Copies a file's address.
pub fn copy_address(url: String, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(url));
    tell(tr::context_menu::copied_address(), window, cx);
}
