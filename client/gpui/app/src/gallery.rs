//! Every picture of a message, one at a time, over the darkened window (`ImageGallery.tsx`):
//! the original fitted to the window, its uploader's description beneath, a counter, and a strip
//! of thumbnails drawn from the smaller copies. The arrows and the arrow keys move between them,
//! the thumbnails jump to one, and Escape, the close control, or a click on nothing in particular
//! leaves. A spoiler the reader has not revealed stays covered here, its thumbnail blurred and
//! its description left out, until they reveal it, which reveals it in the message too.
//!
//! Fingers swipe between the pictures and zoom the current one (`moving`). A zoomed picture
//! spreads over the whole gallery, under the counter and the controls beside it; its description
//! and the thumbnails are put away until it is fitted again, as it is on moving to another
//! picture. Where the device has only fingers the arrows are left out, since the picture needs the
//! width they take on a phone.

mod moving;

use crate::gallery::moving::{Moving, Placed};
use crate::icons::Icon;
use crate::layout::touch_only;
use crate::media::{Arrived, Fit, Media, Seen};
use crate::motion::{self, Token};
use crate::spoiler::SpoilerCover;
use crate::waiting;
use aspen_client_core::i18n::{self, Direction, tr};
use aspen_client_core::media::Picture;
use aspen_wire::AttachmentId;
use gpui_kit::base::{LogicalStyledExt as _, claims_back};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon as Glyph, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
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
    moving: Moving,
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
            moving: Moving::default(),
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
            self.moving.settle();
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

    /// The picture at `index`, fitted to `stage`: its original, the smaller copy while the
    /// original is on its way or where it cannot be drawn, and a blur of it where it is a spoiler
    /// not revealed. Only the `current` one is there for assistive technology.
    fn picture(
        &self,
        index: usize,
        current: bool,
        stage: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, Placed)> {
        let picture = self.pictures.get(index)?;
        let media = Media::global(cx);
        // Zoomed, it is drawn from as many of its own pixels as show.
        let zoom = self.moving.magnified(index);
        let fit = Fit::contain(stage.width * zoom, stage.height * zoom);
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
        // The shown file's own size once it is decoded, past which it is never enlarged, as a
        // browser draws an `img` no larger than its pixels, whatever its message says of it. Until
        // then the size its message says, so it takes the same room whichever of its copies is
        // drawn.
        let natural = media
            .source_size(picture.shown())
            .or_else(|| known_size(picture))
            .or_else(|| media.source_size(src));
        let room = match natural {
            Some(natural) => fitted(natural, stage),
            None => size(UNKNOWN_SIDE, UNKNOWN_SIDE),
        };
        let covering = picture.attachment.filter(|_| self.covered(picture));
        let (drawn, zooms) = match (seen, covering) {
            (Seen::Ready(_), Some(attachment)) => {
                let blurred = match media.blurred(src, fit, cx) {
                    // A few pixels, stretched to the picture's proportions, not its own.
                    Seen::Ready(blurred) => {
                        Some(img(blurred).size_full().object_fit(ObjectFit::Fill))
                    }
                    Seen::Reading | Seen::Failed => None,
                };
                let drawn = if current {
                    let cover = self.cover(attachment, room, cx);
                    match blurred {
                        Some(blurred) => cover.blurred(blurred),
                        None => cover,
                    }
                    .into_any_element()
                } else {
                    div().size_full().children(blurred).into_any_element()
                };
                (drawn, None)
            }
            (Seen::Reading, Some(attachment)) if current => {
                (self.cover(attachment, room, cx).into_any_element(), None)
            }
            (Seen::Ready(image), None) => {
                let image = img(image).size_full().object_fit(ObjectFit::Fill);
                let drawn = if current {
                    div()
                        .id("gallery-picture")
                        .role(Role::Image)
                        .aria_label(picture.alt(|name| tr::image_alt(name)))
                        .size_full()
                        .child(image)
                        .test_support()
                        .into_any_element()
                } else {
                    image.into_any_element()
                };
                (drawn, natural)
            }
            (Seen::Reading, _) if current => (reading(room), None),
            (Seen::Reading, _) => (
                waiting::skeleton()
                    .size_full()
                    .rounded_md()
                    .into_any_element(),
                None,
            ),
            (Seen::Failed, _) => (
                h_flex()
                    .size_full()
                    .justify_center()
                    .text_center()
                    .text_color(gpui_kit::white())
                    .child(tr::attachment_unavailable())
                    .into_any_element(),
                None,
            ),
        };
        Some((
            drawn,
            Placed {
                room,
                natural: zooms,
            },
        ))
    }

    /// The cover of the picture that is `attachment`, a spoiler, where `room` is drawn for it.
    fn cover(
        &self,
        attachment: AttachmentId,
        room: Size<Pixels>,
        cx: &Context<Self>,
    ) -> SpoilerCover {
        let (on_reveal, gallery) = (self.on_reveal.clone(), cx.weak_entity());
        SpoilerCover::new(
            "gallery-reveal",
            div().w(room.width).h(room.height),
            move |window, cx| {
                on_reveal(attachment, window, cx);
                let revealed = gallery.update(cx, |gallery, cx| {
                    gallery.revealed.insert(attachment);
                    cx.notify();
                });
                // The gallery went with the press that revealed it.
                revealed.ok();
            },
        )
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
                // Each thumbnail takes the pointer, and the row between and beside them is
                // nothing in particular, which a click leaves the gallery by.
                let thumbnail = Button::new(("gallery-thumbnail", at))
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
                    .on_click(cx.listener(move |gallery, _, _, cx| gallery.go(at, cx)));
                div().occlude().child(thumbnail).into_any_element()
            })
            .collect();
        let row = h_flex()
            .flex_row_dir(cx)
            .id("gallery-thumbnails")
            .justify_center()
            .gap_2()
            .py_1();
        #[expect(
            clippy::disallowed_methods,
            reason = "a row of buttons, each a stop of its own"
        )]
        let row = row
            .overflow_x_scroll()
            .track_scroll(&self.moving.thumbnails);
        row.children(thumbnails)
    }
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

/// The room a picture `natural` pixels in size takes on the `stage`: within it, no larger than it
/// is.
fn fitted(natural: (u32, u32), stage: Size<Pixels>) -> Size<Pixels> {
    let (width, height) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let scale = (f32::from(stage.width) / width)
        .min(f32::from(stage.height) / height)
        .clamp(0., 1.);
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
        self.moving.advance(self.index, window, cx);
        // Drawn before the controls, which stay over a picture zoomed past them, though it is
        // laid out, and read, between them.
        let drawn = Rc::new(RefCell::new(None));
        let stage = canvas(
            {
                let (gallery, drawn) = (cx.entity(), drawn.clone());
                move |bounds, window, cx| {
                    let mut pictures = gallery
                        .update(cx, |gallery, cx| gallery.pictures(bounds, window, cx))
                        .into_any_element();
                    pictures.prepaint_as_root(Point::default(), viewport.into(), window, cx);
                    drawn.replace(Some(pictures));
                }
            },
            |_, (), _, _| (),
        )
        .flex_1()
        .min_w_0()
        .h_full();
        let zoomed = self.moving.zoomed(self.index);
        let (previous, next) = (self.index.saturating_sub(1), self.index + 1);
        let at_start = self.index == 0;
        let at_end = self.index + 1 >= count;
        let description = picture.description.clone().filter(|_| !covered);
        // The pictures pass beneath the system bars and a display cutout; what is pressed, and a
        // fitted picture, keep clear of them.
        let clear = window
            .insets()
            .effective()
            .map(|inset| (*inset).max(px(16.)));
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
            .on_scroll(cx.listener(|gallery, event, window, cx| {
                gallery.panned(event, window, cx);
            }))
            // A click on nothing in particular leaves; what is drawn over this takes its own.
            .child(
                div()
                    .id("gallery-backdrop")
                    .absolute()
                    .inset_0()
                    .on_click(cx.listener(|gallery, event: &ClickEvent, window, cx| {
                        if !gallery.on_picture(event, cx) {
                            gallery.close(window, cx);
                        }
                    })),
            )
            .child(Self::finger_listener(cx.entity()))
            .child(claims_back({
                let gallery = cx.entity();
                move |window, cx| gallery.update(cx, |gallery, cx| gallery.close(window, cx))
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, cx| {
                        if let Some(mut pictures) = drawn.take() {
                            AnyElement::paint(&mut pictures, window, cx);
                        }
                    },
                )
                .absolute()
                .size_0(),
            )
            .child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .pt(clear.top)
                    .pr(clear.right)
                    .pb(clear.bottom)
                    .pl(clear.left)
                    .gap_3()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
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
                                    .flex_row_dir(cx)
                                    .gap_2()
                                    .occlude()
                                    // A picture on this device, not yet sent, has no address
                                    // to open elsewhere.
                                    .when(!Media::is_local(&original), |controls| {
                                        controls.child(
                                            control(
                                                "gallery-open",
                                                Icon::ArrowSquareOut.sized(20.),
                                                tr::gallery::open(),
                                            )
                                            .on_click(move |_, _, cx| cx.open_url(&original)),
                                        )
                                    })
                                    .child(
                                        control(
                                            "gallery-close",
                                            Icon::X.sized(20.),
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
                            .flex_row_dir(cx)
                            .flex_1()
                            .min_h_0()
                            .items_center()
                            .gap_3()
                            .when(!touch_only(), |row| {
                                row.child(
                                    div().occlude().child(
                                        control(
                                            "gallery-previous",
                                            Icon::CaretLeft.along_text().size(px(24.)),
                                            tr::gallery::previous(),
                                        )
                                        .disabled(at_start)
                                        .on_click(
                                            cx.listener(move |gallery, _, _, cx| {
                                                gallery.go(previous, cx)
                                            }),
                                        ),
                                    ),
                                )
                            })
                            .child(stage)
                            .when(!touch_only(), |row| {
                                row.child(
                                    div().occlude().child(
                                        control(
                                            "gallery-next",
                                            Icon::CaretRight.along_text().size(px(24.)),
                                            tr::gallery::next(),
                                        )
                                        .disabled(at_end)
                                        .on_click(
                                            cx.listener(move |gallery, _, _, cx| {
                                                gallery.go(next, cx)
                                            }),
                                        ),
                                    ),
                                )
                            }),
                    )
                    .children(description.map(|description| {
                        // Its uploader's description, for every reader; the picture's text
                        // alternative already carries it to assistive technology.
                        beside_zoom(
                            "gallery-description",
                            zoomed,
                            div()
                                .mx_auto()
                                .max_w(rems(42.))
                                .max_h(rems(6.))
                                .text_center()
                                .text_sm()
                                .child(description),
                        )
                    }))
                    .child(beside_zoom(
                        "gallery-thumbnails-shown",
                        zoomed,
                        self.thumbnails(cx),
                    )),
            )
            .into_any_element()
    }
}

/// `element`, put away while a picture is zoomed and back when it is fitted again, its room kept.
fn beside_zoom(id: &'static str, zoomed: bool, element: impl IntoElement) -> impl IntoElement {
    let element = element.into_any_element();
    motion::transitioned(
        id,
        if zoomed { 0. } else { 1. },
        Token::Fast,
        move |shown| {
            div()
                .opacity(shown)
                .id("beside-zoom")
                .when(shown == 0., |away| away.aria_hidden(true).invisible())
                .child(element)
                .into_any_element()
        },
    )
}
