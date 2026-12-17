//! A QR code on screen and saved (`QrCode.tsx`, `QrDownload`, `InviteQr.tsx`), from
//! `core::qr`'s drawing: black on white whatever the theme, since scanners expect that contrast.
//! The modules are painted as quads, each a whole number of the screen's pixels across so its
//! edges are sharp, and the line mark is drawn over the patch left light for it.

use crate::files::save_made;
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::qr::{MARK_SVG, QrDrawing};
use aspen_client_io::Io;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, v_flex};
use gpui_kit::*;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

/// How wide a saved PNG is: sharp when printed a few inches across.
pub const PNG_PIXELS: u32 = 1024;

/// How wide an invite's code is shown, at most (`InviteQr`'s 176 pixels).
const INVITE_CODE_SIZE: f32 = 176.;

static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        MARK_SVG.as_bytes().to_vec(),
    ))
});

/// `drawing` at most `most` across, named `label` to assistive technology.
pub fn qr_code(
    id: impl Into<ElementId>,
    drawing: Rc<QrDrawing>,
    label: SharedString,
    most: Pixels,
    window: &Window,
) -> impl IntoElement {
    let scale = window.scale_factor();
    let extent = drawing.extent() as f32;
    let module = px((f32::from(most) * scale / extent).floor().max(1.) / scale);
    let mark = drawing.mark;
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(label)
        .relative()
        .flex_none()
        .size(module * extent)
        .bg(white())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    for (row, column, length) in drawing.dark_runs() {
                        let origin =
                            bounds.origin + point(module * column as f32, module * row as f32);
                        window.paint_quad(fill(
                            Bounds::new(origin, size(module * length as f32, module)),
                            black(),
                        ));
                    }
                },
            )
            .size_full(),
        )
        .child(
            img(MARK.clone())
                .absolute()
                .left(module * mark.x)
                .top(module * mark.y)
                .w(module * mark.width)
                .h(module * mark.height),
        )
        .test_support()
}

/// How far a code that has stopped working is blurred (`blur-md`): a Gaussian's standard
/// deviation, in the pixels the code is drawn at.
const COVER_BLUR: f32 = 12.;

/// `drawing` blurred past reading, `size` across, for what says it has stopped working to lie
/// over (`QrCode`'s `cover`). It is no image to assistive technology, as the cover says what it
/// was.
pub fn covered_code(drawing: &QrDrawing, size: Pixels) -> impl IntoElement + use<> {
    let pixels = f32::from(size).round() as u32;
    let document = drawing.covered_document(pixels, COVER_BLUR);
    img(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        document.into_bytes(),
    )))
    .size(size)
    .rounded_md()
}

/// `svg`, a code's document, as a PNG `PNG_PIXELS` across.
pub fn png(svg: &str) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| e.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new(PNG_PIXELS, PNG_PIXELS)
        .ok_or_else(|| format!("no {PNG_PIXELS}-pixel canvas"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    // The code is opaque throughout, so its premultiplied pixels are its plain ones.
    let image = image::RgbaImage::from_raw(PNG_PIXELS, PNG_PIXELS, pixmap.take())
        .ok_or_else(|| "the canvas is not the size it was made".to_owned())?;
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Saves `drawing` as the reader picks, named `file_name` and its extension: a PNG, for chat
/// and print shops, or an SVG, which scales to any size. Both are titled `label`.
fn save(
    io: &Io,
    drawing: &QrDrawing,
    label: &str,
    file_name: &str,
    as_png: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let svg = drawing.svg_document(label, PNG_PIXELS);
    if !as_png {
        let name = format!("{file_name}.svg");
        return save_made(io, name, svg.into_bytes(), "image/svg+xml", window, cx);
    }
    match png(&svg) {
        Ok(bytes) => save_made(
            io,
            format!("{file_name}.png"),
            bytes,
            "image/png",
            window,
            cx,
        ),
        Err(reason) => window.push_notification(
            Notification::new().message(tr::context_menu::file_failed(reason)),
            cx,
        ),
    }
}

/// An invite's code and the way to save it (`InviteQr`): what is shown whenever an invite is
/// made or looked at. `link` is what the code holds; `file_name` names the saved file, without
/// its extension. A link too long for any code, which no invite's is, shows nothing.
pub fn invite_qr(
    id: impl Into<ElementId>,
    io: &Io,
    link: &str,
    label: String,
    file_name: String,
    window: &Window,
) -> Option<AnyElement> {
    let id = id.into();
    let drawing = match QrDrawing::new(link) {
        Ok(drawing) => Rc::new(drawing),
        Err(error) => {
            log::error!("an invite's link makes no QR code: {error}");
            return None;
        }
    };
    let (io, saved, label_saved) = (io.clone(), drawing.clone(), label.clone());
    let download = Button::new(ElementId::NamedChild(Arc::new(id.clone()), "save".into()))
        .outline()
        .small()
        .icon(KitIcon::new(Icon::DownloadSimple))
        .label(tr::qr::download())
        .named_menu(tr::qr::download(), move |menu, _, _| {
            [(tr::qr::png(), true), (tr::qr::svg(), false)]
                .into_iter()
                .fold(menu, |menu, (name, as_png)| {
                    let (io, drawing, label, file_name) = (
                        io.clone(),
                        saved.clone(),
                        label_saved.clone(),
                        file_name.clone(),
                    );
                    menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
                        save(&io, &drawing, &label, &file_name, as_png, window, cx)
                    }))
                })
        });
    Some(
        v_flex()
            .items_center()
            .gap_2()
            .child(qr_code(
                id,
                drawing,
                label.into(),
                px(INVITE_CODE_SIZE),
                window,
            ))
            .child(download)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{PNG_PIXELS, png};
    use aspen_client_core::qr::QrDrawing;

    /// A saved PNG, the mark drawn in it, scans as the link it holds.
    #[test]
    fn a_saved_png_scans() {
        let link = "https://chat.example.org/invite/AbCdEfGhIjKlMnOp?at=chat.example.org:8443";
        let svg = QrDrawing::new(link)
            .unwrap()
            .svg_document("Invite", PNG_PIXELS);
        let bytes = png(&svg).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_luma8();
        assert_eq!(image.dimensions(), (PNG_PIXELS, PNG_PIXELS));
        let mut prepared = rqrr::PreparedImage::prepare(image);
        let grids = prepared.detect_grids();
        assert_eq!(grids.len(), 1);
        assert_eq!(grids[0].decode().unwrap().1, link);
    }

    /// A code covered as one that has stopped working is blurred past scanning.
    #[test]
    fn a_covered_code_does_not_scan() {
        let link = "aspen://app/device-link?server=chat.example.org#AbCdEfGhIjKlMnOpQrStUvWxYz";
        let drawing = QrDrawing::new(link).unwrap();
        let drawn = |svg: &str| {
            image::load_from_memory(&png(svg).unwrap())
                .unwrap()
                .to_luma8()
        };
        let scans = |svg: &str| {
            rqrr::PreparedImage::prepare(drawn(svg))
                .detect_grids()
                .iter()
                .any(|grid| grid.decode().is_ok())
        };
        assert!(scans(&drawing.svg_document("Code", PNG_PIXELS)));
        // Blurred as on screen at the device link's 224 pixels, and read at a saved code's
        // size, the most a scanner could get of it.
        let blur = super::COVER_BLUR * PNG_PIXELS as f32 / 224.;
        let covered = drawing.covered_document(PNG_PIXELS, blur);
        assert!(!scans(&covered));
        // Still the code, blurred, rather than nothing: darker where its modules crowd.
        let luma = drawn(&covered);
        let darkest = luma.pixels().map(|pixel| pixel.0[0]).min().unwrap();
        let lightest = luma.pixels().map(|pixel| pixel.0[0]).max().unwrap();
        assert!(
            darkest < 200 && lightest - darkest > 20,
            "{darkest}..{lightest}"
        );
    }
}
