//! Round pictures of communities and people (`Avatar.tsx`): the icon when there is one, otherwise the
//! initials of the name. While the icon's record or its picture is on its way a skeleton stands
//! in, so the initials never flash before a picture replaces them; an icon that is gone, or
//! whose picture cannot be read or drawn, shows the initials. Pictures are read and kept by the
//! app's one [`Media`], whose arrivals redraw whoever drew them waiting.

use crate::media::{Fit, Media, Seen};
use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::initials::initials;
use aspen_client_core::signed_out::media_url;
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Sync;
use aspen_wire::IconId;
use gpui_kit::*;

/// How large a picture is drawn, as the TypeScript client's `Avatar` sizes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarSize {
    /// The pictures on a closed folder of the rail, the author of the message a reply answers, a
    /// voter, and a person in the list of who you have blocked.
    Xs,
    /// The author of a message shown inside another, and someone in a call under its voice
    /// channel.
    Sm,
    /// A person beside their DM in the list.
    Md,
    /// A community on the rail, and the caller in the user bar.
    Lg,
    /// A person in the profile editor.
    Xl,
    /// A person on their profile card: a square as wide as what holds it, its picture read at
    /// the across [`AvatarSize::measures`] gives.
    Fill,
}

impl AvatarSize {
    /// Across, and the size of its initials. [`AvatarSize::Fill`]'s across is the most its
    /// holder gives it, the card's width less its padding and menu button.
    fn measures(self) -> (Pixels, Pixels) {
        match self {
            AvatarSize::Xs => (px(20.), px(8.)),
            AvatarSize::Sm => (px(28.), px(12.)),
            AvatarSize::Md => (px(32.), px(12.)),
            AvatarSize::Lg => (px(48.), px(16.)),
            AvatarSize::Xl => (px(80.), px(28.)),
            AvatarSize::Fill => (px(320.), px(72.)),
        }
    }

    /// `element` sized round at this size.
    fn sized<E: Styled>(self, element: E) -> E {
        match self {
            AvatarSize::Fill => element.w_full().aspect_ratio(1.),
            fixed => element.size(fixed.measures().0).flex_none(),
        }
        .rounded_full()
    }
}

/// A round picture of `name`: `icon`'s picture when it has one, otherwise its initials.
/// Decorative: what it stands beside names it.
pub fn avatar(
    name: &str,
    icon: Option<IconId>,
    size: AvatarSize,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let asked = size;
    let (size, _) = size.measures();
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
            Some(Seen::Reading)
        }
        Some((Some(record), _)) => Some(picture_at(&record.download_url, size, cx)),
    };
    drawn(name, picture, asked, cx)
}

/// A round picture of `name` from the icon downloaded at `download_url`, an icon held outside
/// the store (the account a sign-in code names), or its initials while it has none.
pub fn avatar_at(name: &str, download_url: Option<&str>, size: AvatarSize, cx: &App) -> AnyElement {
    let picture = download_url.map(|url| picture_at(url, size.measures().0, cx));
    drawn(name, picture, size, cx)
}

/// The picture at `download_url`, read at `size` square.
fn picture_at(download_url: &str, size: Pixels, cx: &App) -> Seen {
    match media_url(download_url, LOOPBACK_PLAIN_TEXT) {
        Some(address) => Media::global(cx).picture(&address, Fit::square(size), cx),
        None => {
            log::warn!("an icon at {download_url} cannot be shown");
            Seen::Failed
        }
    }
}

/// `picture` drawn round at `asked`, its skeleton while it is read, or `name`'s initials.
fn drawn(name: &str, picture: Option<Seen>, asked: AvatarSize, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    match picture {
        Some(Seen::Reading) => asked.sized(waiting::skeleton()).into_any_element(),
        // The picture fills a box of the avatar's own size: an image given a width alone takes
        // its height from its pixels, so a smaller copy drawn while the larger is read (blurry,
        // stretched) would take a smaller copy's room, and what follows it would lie over it.
        Some(Seen::Ready(image)) => asked
            .sized(div())
            .bg(tokens.surface_sunken)
            .child(
                img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element(),
        None | Some(Seen::Failed) => initials_avatar(name, asked, cx),
    }
}

/// A round picture of `name`'s initials, for what has no picture to read.
pub fn initials_avatar(name: &str, size: AvatarSize, cx: &App) -> AnyElement {
    let (_, text) = size.measures();
    let tokens = cx.tokens();
    size.sized(div())
        .flex()
        .items_center()
        .justify_center()
        .bg(tokens.accent_soft)
        .text_color(tokens.accent_strong)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(text)
        .line_height(text)
        .overflow_hidden()
        .child(initials(name))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{AvatarSize, drawn};
    use crate::media::Seen;
    use gpui_kit::test::{TestSupportExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        RenderImage, Styled as _, TestAppContext, Window, WindowAppearance, div, px,
    };
    use std::sync::Arc;

    /// A card's width of room, a picture `side` pixels square filling it, and a line beneath.
    struct Card {
        side: u32,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let frame = ::image::Frame::new(::image::RgbaImage::new(self.side, self.side));
            let picture = Seen::Ready(Arc::new(RenderImage::new(vec![frame])));
            div()
                .w(px(300.))
                .flex()
                .flex_col()
                .child(div().id("picture").test_support().child(drawn(
                    "Ada",
                    Some(picture),
                    AvatarSize::Fill,
                    cx,
                )))
                .child(div().id("beneath").test_support().h(px(20.)))
        }
    }

    /// The small copy a card's picture is drawn from while the larger one is read takes the
    /// room the larger will, so nothing beneath moves, or lies over it, as it arrives.
    #[gpui_kit::test]
    fn a_card_picture_takes_its_room_whichever_copy_is_drawn(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(
                crate::theme::Choices::default(),
                WindowAppearance::Light,
                cx,
            );
        });
        for side in [12, 48, 640] {
            let (_, cx) = cx.add_window_view(|_, _| Card { side });
            cx.update(|window, cx| window.render_frame(cx));
            let (picture, beneath) = cx.update(|window, _| {
                (
                    window.find("picture").bounds(),
                    window.find("beneath").bounds(),
                )
            });
            assert_eq!(picture.size.width, px(300.), "{side}");
            assert_eq!(picture.size.height, px(300.), "{side}");
            assert_eq!(beneath.top(), picture.bottom(), "{side}");
        }
    }
}
