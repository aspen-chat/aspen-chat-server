//! Every picture of a message, one at a time, over the darkened window (`ImageGallery.tsx`):
//! the original fitted to the window, its uploader's description beneath, a counter, and a strip
//! of thumbnails drawn from the smaller copies. The arrows and the arrow keys move between them,
//! the thumbnails jump to one, and Escape, the close control, or a click on nothing in particular
//! leaves. A spoiler the reader has not revealed stays covered here, its thumbnail blurred and
//! its description left out, until they reveal it, which reveals it in the message too.
//!
//! Swiping, pinching, and zooming are a touch screen's, which this client does not run on yet.

use crate::icons::{Icon, Weight};
use crate::media::{Arrived, Fit, Media, Seen};
use crate::waiting;
use aspen_client_core::i18n::{self, Direction, tr};
use aspen_client_core::media::Picture;
use aspen_wire::AttachmentId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon as Glyph, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// The side of a thumbnail in the strip beneath the stage.
const THUMBNAIL: Rems = rems(3.5);

pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;
pub type OnReveal = Rc<dyn Fn(AttachmentId, &mut Window, &mut App)>;

pub struct Gallery {
    pictures: Rc<Vec<Picture>>,
    index: usize,
    /// The spoilers revealed, here or in the message.
    revealed: HashSet<AttachmentId>,
    focus: FocusHandle,
    on_close: OnClose,
    on_reveal: OnReveal,
    _arrivals: Subscription,
}

impl Gallery {
    pub fn new(
        pictures: Rc<Vec<Picture>>,
        at: usize,
        revealed: HashSet<AttachmentId>,
        on_close: OnClose,
        on_reveal: OnReveal,
        cx: &mut Context<Self>,
    ) -> Self {
        let arrivals = Media::global(cx).arrivals().clone();
        let arrivals = cx.subscribe(&arrivals, |_, _, _: &Arrived, cx| cx.notify());
        Gallery {
            index: at.min(pictures.len().saturating_sub(1)),
            pictures,
            revealed,
            focus: cx.focus_handle(),
            on_close,
            on_reveal,
            _arrivals: arrivals,
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn covered(&self, picture: &Picture) -> bool {
        picture.spoiler
            && picture
                .attachment
                .is_some_and(|id| !self.revealed.contains(&id))
    }

    fn go(&mut self, index: usize, cx: &mut Context<Self>) {
        let index = index.min(self.pictures.len().saturating_sub(1));
        if index != self.index {
            self.index = index;
            cx.notify();
        }
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        (self.on_close)(window, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The key towards the previous picture's control goes back: the right arrow where the
        // app is laid out right to left.
        let right_to_left = i18n::shown().direction == Direction::RightToLeft;
        let (back, forward) = if right_to_left {
            ("right", "left")
        } else {
            ("left", "right")
        };
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close(window, cx);
        } else if key == back {
            self.go(self.index.saturating_sub(1), cx);
        } else if key == forward {
            self.go(self.index + 1, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// The current picture, fitted: its original, the smaller copy while the original is on its
    /// way or where it cannot be drawn, and a blur of it where it is a spoiler not revealed.
    fn stage(&self, picture: &Picture, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let media = Media::global(cx);
        // The stage is the window less its controls, so a picture fitted to the window fills it.
        let viewport = window.viewport_size();
        let fit = Fit::contain(viewport.width, viewport.height);
        let original = media.picture(picture.shown(), fit, cx);
        // The copy is asked for only while the original is not here, so the stage does not make
        // it larger for nothing.
        let copy = match original {
            Seen::Ready(_) => None,
            Seen::Reading | Seen::Failed => picture
                .preview
                .as_ref()
                .map(|preview| (preview.src.as_str(), media.picture(&preview.src, fit, cx))),
        };
        let (src, seen) = match (original, copy) {
            (Seen::Ready(image), _) => (picture.shown(), Seen::Ready(image)),
            (Seen::Reading | Seen::Failed, Some((src, Seen::Ready(image)))) => {
                (src, Seen::Ready(image))
            }
            (Seen::Failed, Some((_, Seen::Failed)) | None) => (picture.shown(), Seen::Failed),
            (Seen::Reading, _) | (Seen::Failed, Some((_, Seen::Reading))) => {
                (picture.shown(), Seen::Reading)
            }
        };
        let covered = self.covered(picture);
        let drawn = match seen {
            Seen::Ready(image) if covered => match media.blurred(src, fit, cx) {
                Seen::Ready(blurred) => {
                    let natural = media
                        .source_size(src)
                        .unwrap_or((image.size(0).width.0 as u32, image.size(0).height.0 as u32));
                    fitted_blur(blurred, natural, window)
                }
                Seen::Reading | Seen::Failed => div().size_full().into_any_element(),
            },
            Seen::Ready(image) => img(image)
                .id("gallery-picture")
                .role(Role::Image)
                .aria_label(picture.alt(|name| tr::image_alt(name)))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .occlude()
                .into_any_element(),
            // The room it will take, where its message says its size.
            Seen::Reading => reading(match known_size(picture) {
                Some(natural) => fitted(natural, window),
                None => size(UNKNOWN_SIDE, UNKNOWN_SIDE),
            }),
            Seen::Failed => div()
                .text_color(gpui_kit::white())
                .child(tr::attachment_unavailable())
                .into_any_element(),
        };
        let reveal = picture.attachment.filter(|_| covered).map(|attachment| {
            let on_reveal = self.on_reveal.clone();
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Button::new("gallery-reveal")
                        .rounded(px(999.))
                        .compact()
                        .icon(Icon::Eye.weight(Weight::Bold))
                        .label(tr::reveal_spoiler_card())
                        .on_click(cx.listener(move |gallery, _, window, cx| {
                            gallery.revealed.insert(attachment);
                            on_reveal(attachment, window, cx);
                            cx.notify();
                        })),
                )
        });
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(drawn)
            .children(reveal)
            .into_any_element()
    }

    fn thumbnails(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let media = Media::global(cx);
        let thumbnails: Vec<AnyElement> = self
            .pictures
            .iter()
            .enumerate()
            .map(|(at, picture)| {
                // The inline copy, where there is one, at a fraction of the original's bytes.
                let src = picture
                    .preview
                    .as_ref()
                    .map_or(picture.shown(), |preview| preview.src.as_str());
                let covered = self.covered(picture);
                let fit = Fit::square(THUMBNAIL);
                let seen = if covered {
                    media.blurred(src, fit, cx)
                } else {
                    media.picture(src, fit, cx)
                };
                let label = if covered {
                    tr::gallery::spoiler()
                } else {
                    picture.alt(|name| tr::image_alt(name))
                };
                let current = at == self.index;
                Button::new(("gallery-thumbnail", at))
                    .text()
                    .size(THUMBNAIL)
                    .rounded(px(6.))
                    .accessibility_label(label)
                    .aria_selected(current)
                    .child(
                        div()
                            .size_full()
                            .overflow_hidden()
                            .rounded_md()
                            .when(current, |frame| {
                                frame.border_2().border_color(gpui_kit::white())
                            })
                            .when(!current, |frame| frame.opacity(0.6))
                            .child(match seen {
                                Seen::Ready(image) => img(image)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                // Nothing, as a browser draws nothing for a picture it is
                                // still reading or could not read that has no words of its own.
                                Seen::Reading | Seen::Failed => {
                                    div().size_full().into_any_element()
                                }
                            }),
                    )
                    .on_click(cx.listener(move |gallery, _, _, cx| gallery.go(at, cx)))
                    .into_any_element()
            })
            .collect();
        let row = h_flex()
            .id("gallery-thumbnails")
            .justify_center()
            .gap_2()
            .py_1();
        #[expect(
            clippy::disallowed_methods,
            reason = "a row of buttons, each a stop of its own"
        )]
        let row = row.overflow_x_scroll();
        row.occlude().children(thumbnails)
    }
}

/// A blurred stand-in drawn at the size the picture itself would be fitted to: the stand-in is
/// a few pixels, so it is stretched to the picture's proportions rather than its own.
fn fitted_blur(
    blurred: std::sync::Arc<RenderImage>,
    natural: (u32, u32),
    window: &Window,
) -> AnyElement {
    let room = fitted(natural, window);
    img(blurred)
        .w(room.width)
        .h(room.height)
        .object_fit(ObjectFit::Fill)
        .rounded_md()
        .into_any_element()
}

/// The side of what stands in for a picture on its way whose size its message does not say.
const UNKNOWN_SIDE: Pixels = px(256.);

/// What stands in the `room` of a picture on its way.
fn reading(room: Size<Pixels>) -> AnyElement {
    waiting::loading("gallery-loading")
        .child(
            waiting::skeleton()
                .w(room.width)
                .h(room.height)
                .rounded_md(),
        )
        .into_any_element()
}

/// The size `picture`'s message gives it: its own, else its copy's, which has the same shape.
fn known_size(picture: &Picture) -> Option<(u32, u32)> {
    picture.width.zip(picture.height).or_else(|| {
        let preview = picture.preview.as_ref()?;
        Some((preview.width, preview.height))
    })
}

/// The room a picture `natural` pixels in size takes on the stage: within it, no larger than it
/// is.
fn fitted(natural: (u32, u32), window: &Window) -> Size<Pixels> {
    let viewport = window.viewport_size();
    let (width, height) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    // Within the stage: the window less the controls around it, about 12rem each way.
    let room_width = (f32::from(viewport.width) - 160.).max(1.);
    let room_height = (f32::from(viewport.height) - 200.).max(1.);
    let scale = (room_width / width).min(room_height / height).min(1.);
    size(px(width * scale), px(height * scale))
}

/// The gallery's round controls, light on the darkened window.
fn control(id: impl Into<ElementId>, icon: Glyph, label: String) -> Button {
    Button::new(id)
        .rounded(px(999.))
        .icon(icon)
        .accessibility_label(label.clone())
        .tooltip(label)
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let Some(picture) = self.pictures.get(self.index).cloned() else {
            return div().into_any_element();
        };
        let count = self.pictures.len();
        let covered = self.covered(&picture);
        let original = picture.src.clone();
        let stage = self.stage(&picture, window, cx);
        let (previous, next) = (self.index.saturating_sub(1), self.index + 1);
        let at_start = self.index == 0;
        let at_end = self.index + 1 >= count;
        let description = picture.description.clone().filter(|_| !covered);
        div()
            .id("gallery")
            .role(Role::Dialog)
            .aria_label(tr::gallery::label())
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|gallery, event, window, cx| gallery.key(event, window, cx)))
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .bg(gpui_kit::black().opacity(0.8))
            .text_color(gpui_kit::white())
            .occlude()
            // A click on nothing in particular leaves; what is drawn over this takes its own.
            .child(
                div()
                    .id("gallery-backdrop")
                    .absolute()
                    .inset_0()
                    .on_click(cx.listener(|gallery, _, window, cx| gallery.close(window, cx))),
            )
            .child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .p_4()
                    .gap_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .rounded_full()
                                    .bg(gpui_kit::black().opacity(0.5))
                                    .px_3()
                                    .py_1()
                                    .text_sm()
                                    .child(tr::gallery::counter(self.index + 1, count)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .occlude()
                                    // A picture on this device, not yet sent, has no address
                                    // to open elsewhere.
                                    .when(!Media::is_local(&original), |controls| {
                                        controls.child(
                                            control(
                                                "gallery-open",
                                                Icon::ArrowSquareOut.into(),
                                                tr::gallery::open(),
                                            )
                                            .on_click(move |_, _, cx| cx.open_url(&original)),
                                        )
                                    })
                                    .child(
                                        control(
                                            "gallery-close",
                                            Icon::X.into(),
                                            tr::gallery::close(),
                                        )
                                        .on_click(
                                            cx.listener(|gallery, _, window, cx| {
                                                gallery.close(window, cx)
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_center()
                            .gap_3()
                            .child(
                                div().occlude().child(
                                    control(
                                        "gallery-previous",
                                        Icon::CaretLeft.along_text(),
                                        tr::gallery::previous(),
                                    )
                                    .disabled(at_start)
                                    .on_click(cx.listener(
                                        move |gallery, _, _, cx| gallery.go(previous, cx),
                                    )),
                                ),
                            )
                            .child(stage)
                            .child(
                                div().occlude().child(
                                    control(
                                        "gallery-next",
                                        Icon::CaretRight.along_text(),
                                        tr::gallery::next(),
                                    )
                                    .disabled(at_end)
                                    .on_click(
                                        cx.listener(move |gallery, _, _, cx| gallery.go(next, cx)),
                                    ),
                                ),
                            ),
                    )
                    .children(description.map(|description| {
                        // Its uploader's description, for every reader; the picture's text
                        // alternative already carries it to assistive technology.
                        div()
                            .mx_auto()
                            .max_w(rems(42.))
                            .max_h(rems(6.))
                            .text_center()
                            .text_sm()
                            .child(description)
                    }))
                    .child(self.thumbnails(cx)),
            )
            .into_any_element()
    }
}
