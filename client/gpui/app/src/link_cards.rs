//! The cards a message's link previews are drawn as (`LinkPreviewCard` in `MessageBody.tsx`,
//! `VideoCard.tsx`, `SpoilerCard.tsx`): a page's title, its site, two lines of its description,
//! and its picture, with the page's theme colour down the edge; a video on a provider whose
//! player this client may frame as its poster with a play control. Pressing a card opens its
//! page in the system's browser; pressing play swaps the provider's player in for the poster
//! ([`crate::embed::player`]), so nothing reaches the provider before the reader asks. A preview of a
//! link inside a spoiler is covered until the reader reveals it.

use crate::attachments::play_mark;
use crate::embed::BrowserView;
use crate::icons::{Icon, Weight};
use crate::media::{Media, Seen, Waits};
use aspen_client_core::i18n::tr;
use aspen_client_core::media::video::player_src;
use aspen_client_core::media::{MAX_PICTURE_HEIGHT, kept_room};
use aspen_client_core::safe_url::web_page_url;
use aspen_wire::MessageId;
use aspen_wire::link_preview::LinkPreview;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The widest a card is drawn (`max-w-lg`).
const CARD_WIDTH: f32 = 512.;

pub type OnRevealCard = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// A video card's play control pressed: the player to make for the card of `url`.
pub struct Play {
    pub url: String,
    /// The player's address, as `player_src` checked it.
    pub src: String,
    pub title: String,
    /// The video's own page, which a view that cannot show the player offers to open.
    pub outside: Option<String>,
}

pub type OnPlayCard = Rc<dyn Fn(Play, &mut Window, &mut App)>;

/// What drawing a message's cards needs.
pub struct CardDrawing<'a> {
    pub message: MessageId,
    /// The host the app's pages are served from, which a player that must name the page
    /// framing it is given; empty where there is none.
    pub hostname: &'a str,
    /// The width the message's column gives, in logical pixels.
    pub column: f32,
    /// The addresses of the spoilered cards the reader has revealed in this message.
    pub revealed: &'a HashSet<String>,
    pub on_reveal: OnRevealCard,
    /// The players the reader has started in this message, by the address of their card's link.
    pub playing: &'a HashMap<String, Entity<BrowserView>>,
    pub on_play: OnPlayCard,
    pub waits: &'a Waits,
}

/// Draws the cards of `cards`, each with whether it is of a link inside a spoiler.
pub fn cards(drawing: &CardDrawing, cards: &[(LinkPreview, bool)], cx: &App) -> Vec<AnyElement> {
    cards
        .iter()
        .enumerate()
        .map(|(at, (preview, spoilered))| {
            if *spoilered && !drawing.revealed.contains(&preview.url) {
                covered(
                    drawing,
                    at,
                    &preview.url,
                    card(drawing, at, preview, true, cx),
                    cx,
                )
            } else {
                card(drawing, at, preview, false, cx)
            }
        })
        .collect()
}

/// A card; `still` draws it with nothing that has an id, to lie under a cover, where it would
/// otherwise be heard and pressed though it is not drawn.
fn card(
    drawing: &CardDrawing,
    at: usize,
    preview: &LinkPreview,
    still: bool,
    cx: &App,
) -> AnyElement {
    let width = CARD_WIDTH.min(drawing.column.max(1.));
    if let Some(video) = &preview.video
        && let Some(src) = player_src(&video.src, drawing.hostname)
    {
        return video_card(
            drawing,
            at,
            preview,
            src,
            (video.width, video.height),
            width,
            still,
            cx,
        );
    }
    let theme = cx.theme();
    let title = preview
        .title
        .clone()
        .or_else(|| preview.site_name.clone())
        .unwrap_or_else(|| preview.url.clone());
    let site = preview
        .site_name
        .clone()
        .filter(|_| preview.title.is_some());
    let edge = preview
        .theme_color
        .as_deref()
        .and_then(|color| csscolorparser::parse(color).ok())
        .map(|color| {
            Hsla::from(Rgba {
                r: color.r,
                g: color.g,
                b: color.b,
                a: color.a,
            })
        });
    let picture = preview.image_url.as_deref().and_then(|src| {
        card_picture(
            drawing,
            src,
            preview.image_width,
            preview.image_height,
            width - 18.,
            cx,
        )
    });
    let target = web_page_url(&preview.url);
    let body = v_flex()
        .w(px(width))
        .max_w_full()
        .gap_2()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_sm()
        .when_some(edge, |card, edge| card.border_l_3().border_color(edge))
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.link)
                        .child(title.clone()),
                )
                .children(site.map(|site| div().text_color(theme.muted_foreground).child(site)))
                .children(preview.description.clone().map(|description| {
                    div()
                        .mt_0p5()
                        .text_color(theme.muted_foreground)
                        .line_clamp(2)
                        .child(description)
                })),
        )
        .children(picture);
    if still {
        return body.into_any_element();
    }
    body.id(("link-card", at))
        .role(Role::Link)
        .aria_label(title)
        .when_some(target, |card, target| {
            card.cursor_pointer()
                .hover(|card| card.bg(theme.muted))
                .on_click(move |_, _, cx| cx.open_url(&target))
        })
        .test_support()
        .into_any_element()
}

/// A card's picture beneath its text, as wide as itself or the card, whichever is narrower,
/// and no taller than a message's pictures. One whose size is known keeps its room while it
/// loads; one whose size is not takes none until it has arrived. One that fails is left out.
fn card_picture(
    drawing: &CardDrawing,
    src: &str,
    width: Option<u32>,
    height: Option<u32>,
    room: f32,
    cx: &App,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let seen = Media::global(cx).picture(src, cx);
    let size = width.zip(height).or(match &seen {
        Seen::Ready(image) => {
            let size = image.size(0);
            Some((size.width.0.max(1) as u32, size.height.0.max(1) as u32))
        }
        Seen::Reading | Seen::Failed => None,
    });
    match seen {
        Seen::Failed => None,
        Seen::Reading => {
            drawing.waits.wait(src, drawing.message);
            let (width, height) = kept_room(size?.0, size?.1, room);
            Some(
                div()
                    .w(px(width))
                    .h(px(height))
                    .rounded_sm()
                    .bg(theme.muted)
                    .into_any_element(),
            )
        }
        Seen::Ready(image) => {
            let (width, height) = size.map_or((room, MAX_PICTURE_HEIGHT), |(width, height)| {
                kept_room(width, height, room)
            });
            Some(
                img(image)
                    .w(px(width))
                    .h(px(height))
                    .rounded_sm()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            )
        }
    }
}

/// A link to a video on a provider whose player this client may frame: its poster from the
/// deployment's storage with a play control, the title, and the provider. Playing swaps in the
/// provider's player at `src`, which stays while the message is held.
#[allow(
    clippy::too_many_arguments,
    reason = "each is a part of the card or of where it is drawn"
)]
fn video_card(
    drawing: &CardDrawing,
    at: usize,
    preview: &LinkPreview,
    src: String,
    (video_width, video_height): (u32, u32),
    width: f32,
    still: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let title = preview.title.clone().unwrap_or_else(|| preview.url.clone());
    let target = web_page_url(&preview.url);
    let site = preview.site_name.clone().unwrap_or_else(|| {
        target
            .as_deref()
            .and_then(|target| url::Url::parse(target).ok())
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    });
    let height = width * video_height.max(1) as f32 / video_width.max(1) as f32;
    let poster = preview.image_url.as_deref().map(|src| {
        let seen = Media::global(cx).picture(src, cx);
        if let Seen::Reading = seen {
            drawing.waits.wait(src, drawing.message);
        }
        match seen {
            Seen::Ready(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            Seen::Reading | Seen::Failed => div().into_any_element(),
        }
    });
    let frame = div()
        .relative()
        .size_full()
        .bg(theme.muted)
        .children(poster)
        .child(play_mark());
    let heading = div()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.link)
        .child(title.clone());
    if still {
        return framed(
            div().w_full().h(px(height)).child(frame).into_any_element(),
            heading.into_any_element(),
            site,
            width,
            cx,
        );
    }
    let frame = match drawing.playing.get(&preview.url) {
        Some(player) => div()
            .w_full()
            .h(px(height))
            .child(player.clone())
            .into_any_element(),
        None => {
            let on_play = drawing.on_play.clone();
            let play = (preview.url.clone(), title.clone(), target.clone());
            Button::new(("play-video-card", at))
                .text()
                .w_full()
                .h(px(height))
                .accessibility_label(tr::play_video(&title))
                .child(frame)
                .on_click(move |_, window, cx| {
                    let (url, title, outside) = play.clone();
                    let src = src.clone();
                    on_play(
                        Play {
                            url,
                            src,
                            title,
                            outside,
                        },
                        window,
                        cx,
                    )
                })
                .into_any_element()
        }
    };
    let heading = heading
        .id(("video-card-title", at))
        .role(Role::Link)
        .when_some(target, |title, target| {
            title
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&target))
        });
    framed(frame, heading.into_any_element(), site, width, cx)
}

/// A video card around `frame`, with `heading` and `site` beneath it.
fn framed(
    frame: AnyElement,
    heading: AnyElement,
    site: String,
    width: f32,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .w(px(width))
        .max_w_full()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .child(frame)
        .child(
            v_flex()
                .gap_0p5()
                .px_3()
                .py_2()
                .text_sm()
                .child(heading)
                .child(div().text_color(theme.muted_foreground).child(site)),
        )
        .into_any_element()
}

/// A card of a link inside a spoiler, `card` drawn still, covered until the reader reveals it,
/// after which it stays shown while the message is.
fn covered(drawing: &CardDrawing, at: usize, url: &str, card: AnyElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (on_reveal, url) = (drawing.on_reveal.clone(), url.to_owned());
    div()
        .relative()
        .overflow_hidden()
        .rounded_md()
        .child(div().invisible().child(card))
        .child(div().absolute().inset_0().bg(theme.muted))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Button::new(("reveal-card", at))
                        .rounded(px(999.))
                        .compact()
                        .icon(Icon::Eye.weight(Weight::Bold))
                        .label(tr::reveal_spoiler_card())
                        .on_click(move |_, window, cx| on_reveal(url.clone(), window, cx)),
                ),
        )
        .into_any_element()
}
