//! Round pictures of communities (`Avatar.tsx`): the icon when there is one, otherwise the
//! initials of the name. While the icon's record or its picture is on its way a skeleton stands
//! in, so the initials never flash before a picture replaces them; an icon that is gone, or
//! whose picture cannot be read or drawn, shows the initials.

use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::theme::ActiveTokens as _;
use aspen_client_api::Icon;
use aspen_client_core::initials::initials;
use aspen_client_core::net::{Method, Request, Transport as _};
use aspen_client_core::signed_out::media_url;
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::IconId;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The most pictures kept; those read longest ago go first. A rail of communities and the
/// tiles of its folders draw well within it.
const PICTURES_KEPT: usize = 256;

#[derive(Clone)]
enum Picture {
    Loading,
    Loaded(Arc<Image>),
    Unavailable,
}

/// The pictures read, by the address they were read from. Views that draw them observe it, as
/// each arrives.
pub struct Pictures {
    io: Io,
    held: HashMap<String, Picture>,
    /// Addresses in the order first read, for letting the oldest go.
    order: VecDeque<String>,
}

impl Pictures {
    pub fn new(io: Io) -> Pictures {
        Pictures {
            io,
            held: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The picture of `icon`, read when first wanted.
    fn picture(&mut self, icon: &Icon, cx: &mut Context<Self>) -> Picture {
        if let Some(held) = self.held.get(&icon.download_url) {
            return held.clone();
        }
        let url = icon.download_url.clone();
        let format = ImageFormat::from_mime_type(&icon.mime_type);
        let (Some(address), Some(format)) = (media_url(&url, LOOPBACK_PLAIN_TEXT), format) else {
            log::warn!("an icon at {url} ({}) cannot be shown", icon.mime_type);
            self.keep(url, Picture::Unavailable);
            return Picture::Unavailable;
        };
        self.keep(url.clone(), Picture::Loading);
        let io = self.io.clone();
        cx.spawn(async move |pictures, cx| {
            let answer = io
                .send(Request {
                    method: Method::Get,
                    url: address,
                    headers: Vec::new(),
                    body: None,
                })
                .await;
            let picture = match answer {
                Ok(response) if response.is_success() => {
                    Picture::Loaded(Arc::new(Image::from_bytes(format, response.body)))
                }
                Ok(response) => {
                    log::warn!("reading an icon from {url} answered {}", response.status);
                    Picture::Unavailable
                }
                Err(unanswered) => {
                    log::warn!("reading an icon from {url} failed: {}", unanswered.cause);
                    Picture::Unavailable
                }
            };
            let _ = pictures.update(cx, |pictures, cx| {
                // Let go of meanwhile, it is read again when next wanted.
                if let Some(held) = pictures.held.get_mut(&url) {
                    *held = picture;
                    cx.notify();
                }
            });
        })
        .detach();
        Picture::Loading
    }

    fn keep(&mut self, url: String, picture: Picture) {
        if self.held.insert(url.clone(), picture).is_none() {
            self.order.push_back(url);
        }
        while self.order.len() > PICTURES_KEPT {
            if let Some(oldest) = self.order.pop_front() {
                self.held.remove(&oldest);
            }
        }
    }
}

/// How large a picture is drawn, as the TypeScript client's `Avatar` sizes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarSize {
    /// The pictures on a closed folder of the rail.
    Xs,
    /// A community on the rail.
    Lg,
}

impl AvatarSize {
    /// Across, and the size of its initials.
    fn measures(self) -> (Pixels, Pixels) {
        match self {
            AvatarSize::Xs => (px(20.), px(8.)),
            AvatarSize::Lg => (px(48.), px(16.)),
        }
    }
}

/// A round picture of `name`: `icon`'s picture when it has one, otherwise its initials.
/// Decorative: what it stands beside names it.
pub fn avatar(
    name: &str,
    icon: Option<IconId>,
    size: AvatarSize,
    sync: &Sync,
    pictures: &Entity<Pictures>,
    cx: &mut App,
) -> AnyElement {
    let (size, text) = size.measures();
    let tokens = cx.tokens();
    let held = icon.map(|icon| {
        let store = sync.store();
        (
            store.icon(icon).cloned(),
            store.missing(Missing::Icon(icon)),
        )
    });
    let picture = match held {
        None | Some((None, true)) => None,
        Some((None, false)) => {
            if let Some(icon) = icon {
                sync.ensure_icon(icon);
            }
            Some(Picture::Loading)
        }
        Some((Some(record), _)) => {
            Some(pictures.update(cx, |pictures, cx| pictures.picture(&record, cx)))
        }
    };
    match picture {
        Some(Picture::Loading) => Skeleton::new()
            .size(size)
            .flex_none()
            .rounded_full()
            .into_any_element(),
        Some(Picture::Loaded(image)) => img(image)
            .size(size)
            .flex_none()
            .rounded_full()
            .object_fit(ObjectFit::Cover)
            .bg(tokens.surface_sunken)
            .into_any_element(),
        None | Some(Picture::Unavailable) => div()
            .size(size)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(tokens.accent_soft)
            .text_color(tokens.accent_strong)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(text)
            .line_height(text)
            .overflow_hidden()
            .child(initials(name))
            .into_any_element(),
    }
}
