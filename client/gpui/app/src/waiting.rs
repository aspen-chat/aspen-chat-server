//! What stands in while something is on its way from the network (`Skeleton.tsx`): skeletons
//! sized like what they stand for, which make no node a screen reader meets, in a region that says
//! it is busy and names what it waits for (`LoadingLabel` and `aria-busy`). `app/clippy.toml`
//! refuses gpui-kit's `Skeleton::new` elsewhere, so every skeleton is made here, in its region or
//! as part of something whose own name says what it stands for.

use aspen_client_core::i18n::tr;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

/// What [`waiting`] makes: a region its caller lays out and fills with skeletons. Drivers find it
/// by its id, as they find what `test_support` marks.
pub trait Region: ParentElement + Styled + InteractiveElement + IntoElement {}

impl<E: ParentElement + Styled + InteractiveElement + IntoElement> Region for E {}

/// A region standing in for what is read: busy, and named by `what` (`tr::loading()` where
/// nothing more particular is known), its skeletons added as its children.
pub fn waiting(id: impl Into<ElementId>, what: impl Into<SharedString>) -> impl Region {
    v_flex()
        .id(id)
        .role(Role::Status)
        .aria_label(what)
        .aria_busy(true)
        .test_support()
}

/// [`waiting`] named "Loading…".
pub fn loading(id: impl Into<ElementId>) -> impl Region {
    waiting(id, tr::loading())
}

/// A skeleton: inside a [`waiting`] region, or a part of something whose own name or state says
/// what it waits for (a person's picture, named by the person; a row of a list that is itself
/// [`waiting`]).
#[expect(
    clippy::disallowed_methods,
    reason = "the one place skeletons are made; see the module's comment"
)]
pub fn skeleton() -> Skeleton {
    Skeleton::new()
}

/// Names' widths in a list on its way, so its rows read as names rather than bars.
const NAMES: [f32; 8] = [96., 128., 80., 112., 144., 96., 64., 112.];

/// A picture's size beside a name in most lists, and in one with larger rows (`RowsSkeleton`).
pub const SMALL_PICTURE: Pixels = px(24.);
pub const LARGE_PICTURE: Pixels = px(44.);

/// A list of people or conversations on its way: `count` rows of a picture and a name, the
/// picture `picture` across (`RowsSkeleton`).
pub fn rows(
    id: impl Into<ElementId>,
    what: impl Into<SharedString>,
    count: usize,
    picture: Pixels,
) -> impl Region {
    waiting(id, what)
        .w_full()
        .gap(px(2.))
        .children(NAMES.iter().cycle().take(count).map(|width| {
            h_flex()
                .gap_2()
                .px_2()
                .py_1p5()
                .child(skeleton().size(picture).flex_none().rounded_full())
                .child(skeleton().h(px(14.)).w(px(*width)))
        }))
}

/// Blocks on their way, such as cards and a panel's sections, each as tall as `heights` has it.
pub fn blocks(
    id: impl Into<ElementId>,
    what: impl Into<SharedString>,
    heights: &[f32],
) -> impl Region {
    waiting(id, what).w_full().gap_3().children(
        heights
            .iter()
            .map(|height| skeleton().h(px(*height)).w_full().rounded_lg()),
    )
}

/// A community's channels on their way: a category's heading among their names
/// (`ChannelListSkeleton`).
pub fn channels(id: impl Into<ElementId>) -> impl Region {
    loading(id)
        .flex_1()
        .gap(px(10.))
        .px_4()
        .py_3()
        .overflow_hidden()
        .children(NAMES.iter().enumerate().map(|(at, width)| {
            let row = h_flex().gap_2();
            if at == 3 {
                row.child(skeleton().mt_2().h(px(12.)).w(px(64.)))
            } else {
                row.child(skeleton().size(px(16.)).flex_none().rounded(px(4.)))
                    .child(skeleton().h(px(14.)).w(px(*width)))
            }
        }))
}
