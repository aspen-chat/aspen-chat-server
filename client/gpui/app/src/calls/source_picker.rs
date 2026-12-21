//! The app's own picker of a screen or window to share (`SourcePickerDialog.tsx`), for a system
//! without one of its own: macOS 12 and 13, which have no ScreenCaptureKit picker. Where the system
//! has a picker (the desktop portal's on Linux, ScreenCaptureKit's from macOS 14) the share opens
//! that instead, and where it has neither the call bar says sharing is not supported here
//! ([`choose`]).
//!
//! The dialog lists the screens, then the windows, each a tile of a picture of it with its name
//! and, for a window, its application's icon; pressing a tile shares it. Closing the dialog (its X
//! or Escape) declines, which says nothing, as declining the system's picker does.

use aspen_client_core::i18n::tr;
use aspen_client_webrtc::{Picture, Shareable, SourceId, SourceKind};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

use super::live::Calls;
use crate::dialogs::{self, Enter};

/// Which picker a share opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    /// The system's own (`ScreenChoice::System`).
    System,
    /// The app's own, this dialog.
    Own,
    /// None: this system offers no way to share a screen.
    Unsupported,
}

/// What a system offers to pick a screen with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offered {
    /// A picker of the system's own that shares screens or windows.
    pub system: bool,
    /// Screens and windows listed for the app's own picker.
    pub own: bool,
}

/// The picker a share opens: the system's wherever it has one, since only it can share what the
/// system keeps from apps (another app's window on a Wayland desktop) and the system draws it
/// with what the person knows, then the app's own, then none.
pub fn choose(offered: Offered) -> Picker {
    let Offered { system, own } = offered;
    if system {
        Picker::System
    } else if own {
        Picker::Own
    } else {
        Picker::Unsupported
    }
}

/// Told the source picked, once, or `None` when the dialog closed without a pick.
pub type Answer = Box<dyn FnOnce(Option<SourceId>, &mut App)>;

/// Opens the dialog over `window` with `sources`, as `shareable_sources` listed them. It closes
/// unanswered once `calls` no longer wants its answer (`wanted`).
pub fn open(
    sources: Vec<Shareable>,
    answer: Answer,
    calls: &Entity<Calls>,
    wanted: impl Fn(&Calls) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let picker = cx.new(|cx| {
        cx.observe_in(
            calls,
            window,
            move |picker: &mut SourcePicker, calls, window, cx| {
                if !wanted(calls.read(cx)) {
                    picker.answer = None;
                    picker.close(window, cx);
                }
            },
        )
        .detach();
        SourcePicker::new(sources, answer, cx)
    });
    let shown = picker.clone();
    let id = dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .w(px(720.))
            .title(tr::voice::pick_source_heading())
            .child(shown.clone())
    });
    picker.update(cx, |picker, _| picker.id = Some(id));
}

/// A listed source with its pictures made ready to draw.
struct Tile {
    id: SourceId,
    name: SharedString,
    thumbnail: Option<Arc<RenderImage>>,
    icon: Option<Arc<RenderImage>>,
}

struct SourcePicker {
    screens: Vec<Tile>,
    windows: Vec<Tile>,
    /// Taken by the first answer: a pick, or the dialog going without one.
    answer: Option<Answer>,
    id: Option<DialogId>,
}

impl SourcePicker {
    fn new(sources: Vec<Shareable>, answer: Answer, cx: &mut Context<Self>) -> SourcePicker {
        // However the dialog goes (its X, Escape, its window closing), a picker never answered
        // answers that nothing was picked, and gives back its pictures.
        cx.on_release(|picker: &mut SourcePicker, cx| {
            if let Some(answer) = picker.answer.take() {
                answer(None, cx);
            }
            for tile in picker.screens.drain(..).chain(picker.windows.drain(..)) {
                for image in [tile.thumbnail, tile.icon].into_iter().flatten() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        let mut screens = Vec::new();
        let mut windows = Vec::new();
        for source in sources {
            let Shareable {
                id,
                name,
                thumbnail,
                icon,
            } = source;
            match id.kind {
                SourceKind::Screen => {
                    // Screens are named by their place where the system gives them no name.
                    let name = if name.is_empty() {
                        tr::voice::pick_screen_number((screens.len() + 1).to_string())
                    } else {
                        name
                    };
                    screens.push(Tile {
                        id,
                        name: name.into(),
                        thumbnail: image(thumbnail),
                        icon: None,
                    });
                }
                SourceKind::Window => windows.push(Tile {
                    id,
                    name: name.into(),
                    thumbnail: image(thumbnail),
                    icon: icon.and_then(image),
                }),
            }
        }
        SourcePicker {
            screens,
            windows,
            answer: Some(answer),
            id: None,
        }
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(id) = self.id {
            window.close_dialog_by_id(id, cx);
        }
    }

    fn pick(&mut self, source: SourceId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(answer) = self.answer.take() else {
            return;
        };
        self.close(window, cx);
        answer(Some(source), cx);
    }

    fn group(
        &self,
        heading: SharedString,
        tiles: &[Tile],
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if tiles.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let buttons = tiles.iter().map(|tile| {
            let source = tile.id;
            let kind = match source.kind {
                SourceKind::Screen => "screen",
                SourceKind::Window => "window",
            };
            Button::new(SharedString::from(format!("source-{kind}-{}", source.id)))
                .outline()
                .accessibility_label(tile.name.clone())
                .h_auto()
                .p_2()
                .child(
                    v_flex()
                        .w(px(FRAME_WIDTH))
                        .gap_1p5()
                        .child(
                            h_flex()
                                .flex_none()
                                .w(px(FRAME_WIDTH))
                                .h(px(FRAME_HEIGHT))
                                .justify_center()
                                .rounded_sm()
                                .overflow_hidden()
                                .bg(gpui_kit::black())
                                .border_1()
                                .border_color(border)
                                .when_some(tile.thumbnail.clone(), |frame, picture| {
                                    let (width, height) = fitted(&picture);
                                    frame.child(img(picture).w(width).h(height).flex_none())
                                }),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_1p5()
                                .text_sm()
                                .when_some(tile.icon.clone(), |row, icon| {
                                    row.child(img(icon).size_4().flex_none())
                                })
                                .child(div().min_w_0().truncate().child(tile.name.clone())),
                        ),
                )
                .on_click(cx.listener(move |picker, _, window, cx| picker.pick(source, window, cx)))
        });
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(heading),
                )
                .child(h_flex().flex_wrap().gap_3().children(buttons)),
        )
    }
}

/// The box a tile's picture is shown in, its border included, 16:9 as most screens are.
const FRAME_WIDTH: f32 = 192.;
const FRAME_HEIGHT: f32 = 108.;
const FRAME_BORDER: f32 = 1.;

/// `picture`'s size scaled to fit inside a tile's frame, its proportions kept. The size is given
/// rather than left to the image's `ObjectFit`, which a box sized by percentages does not hold to:
/// the image's own proportions win over the box's height.
fn fitted(picture: &RenderImage) -> (Pixels, Pixels) {
    let size = picture.size(0);
    let (width, height) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
    let (room_width, room_height) = (
        FRAME_WIDTH - 2. * FRAME_BORDER,
        FRAME_HEIGHT - 2. * FRAME_BORDER,
    );
    let scale = (room_width / width).min(room_height / height);
    (px(width * scale), px(height * scale))
}

/// A picture GPUI can draw, `None` where its pixels do not fill it.
fn image(picture: Picture) -> Option<Arc<RenderImage>> {
    let Picture {
        width,
        height,
        bgra,
    } = picture;
    let buffer = ::image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![::image::Frame::new(
        buffer,
    )])))
}

impl Render for SourcePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screens = self.group(tr::voice::pick_screens().into(), &self.screens, cx);
        let windows = self.group(tr::voice::pick_windows().into(), &self.windows, cx);
        v_flex()
            .id("source-picker")
            .max_h(px(520.))
            .overflow_y_scroll()
            .gap_4()
            .children(screens)
            .children(windows)
    }
}

/// Fake sources for the drivers, which force this picker where the system would open its own or
/// list the machine's screens, which would open the system's capture or ask its permission.
pub fn fake_sources() -> Vec<Shareable> {
    fn picture(width: u32, height: u32, bgra: [u8; 4]) -> Picture {
        Picture {
            width,
            height,
            bgra: bgra.repeat((width * height) as usize),
        }
    }
    vec![
        Shareable {
            id: SourceId {
                kind: SourceKind::Screen,
                id: 1,
            },
            name: String::new(),
            thumbnail: picture(320, 180, [0xc0, 0x80, 0x20, 0xff]),
            icon: None,
        },
        Shareable {
            id: SourceId {
                kind: SourceKind::Screen,
                id: 2,
            },
            name: String::new(),
            thumbnail: picture(240, 180, [0x20, 0x80, 0xc0, 0xff]),
            icon: None,
        },
        Shareable {
            id: SourceId {
                kind: SourceKind::Window,
                id: 77,
            },
            name: "Notes — Shopping list".into(),
            thumbnail: picture(320, 120, [0xf0, 0xf0, 0xf0, 0xff]),
            icon: Some(picture(32, 32, [0x20, 0xb0, 0x40, 0xff])),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::{Offered, Picker, choose};

    #[test]
    fn the_system_picker_comes_first_then_the_app_s_own_then_none() {
        let cases = [
            (true, true, Picker::System),
            (true, false, Picker::System),
            (false, true, Picker::Own),
            (false, false, Picker::Unsupported),
        ];
        for (system, own, picker) in cases {
            assert_eq!(choose(Offered { system, own }), picker, "{system} {own}");
        }
    }
}
