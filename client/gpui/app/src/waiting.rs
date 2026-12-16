//! What stands in while something is on its way from the network (`Skeleton.tsx`): skeletons
//! sized like what they stand for, which make no node a screen reader meets, in a region that says
//! it is busy and names what it waits for (`LoadingLabel` and `aria-busy`). `app/clippy.toml`
//! refuses gpui-kit's `Skeleton::new` elsewhere, so every skeleton is made here, in its region or
//! as part of something whose own name says what it stands for.

use aspen_client_core::i18n::tr;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::v_flex;
use gpui_kit::*;

/// A region standing in for what is read: busy, and named by `what` (`tr::loading()` where
/// nothing more particular is known), its skeletons added as its children.
pub fn waiting(id: impl Into<ElementId>, what: impl Into<SharedString>) -> Stateful<Div> {
    v_flex()
        .id(id)
        .role(Role::Status)
        .aria_label(what)
        .aria_busy(true)
}

/// [`waiting`] named "Loading…".
pub fn loading(id: impl Into<ElementId>) -> Stateful<Div> {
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
