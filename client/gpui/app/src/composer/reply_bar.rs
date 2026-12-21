//! The bar over the message box while what is written there replies to a message
//! (`ReplyBar.tsx`).

use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::replies::{Original, person_name};
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Reply;
use aspen_wire::CommunityId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

pub type OnTag = Rc<dyn Fn(bool, &mut Window, &mut App)>;
pub type OnCancel = Rc<dyn Fn(&mut Window, &mut App)>;

/// Over the message box while what is written there replies to a message: whom it replies to,
/// whether it tags them (offered where the reader may tag members and the message is someone
/// else's), and a way to stop replying, as Escape in the box does too. A message deleted
/// meanwhile is said to be, since sending would be refused.
pub struct Bar<'a> {
    pub reply: Reply,
    pub community: Option<CommunityId>,
    pub store: &'a RecordStore,
    /// Whether the reader may tag members where they are writing.
    pub may_tag: bool,
    pub on_tag: OnTag,
    pub on_cancel: OnCancel,
}

impl Bar<'_> {
    pub fn draw(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let store = self.store;
        let original = Original::of(self.reply.to, store);
        let author = match &original {
            Original::Shown(message) | Original::Blocked(message) => Some(message.author),
            Original::Deleted | Original::Unavailable | Original::Loading => None,
        };
        let name = author
            .and_then(|author| person_name(author, self.community, store))
            .unwrap_or_else(tr::unknown_user);
        let said = match original {
            Original::Deleted | Original::Unavailable => tr::replies::target_deleted(),
            Original::Shown(_) | Original::Blocked(_) | Original::Loading => {
                tr::replies::replying_to_name(&name)
            }
        };
        let taggable =
            self.may_tag && author.is_some_and(|author| Some(author) != store.my_user_id());
        let tag = self.reply.tag;
        let tag_label = tr::replies::tag_author(&name);
        let (on_tag, on_cancel) = (self.on_tag, self.on_cancel);
        h_flex()
            .items_center()
            .gap_2()
            .pl_2()
            .rounded_md()
            .bg(theme.muted)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(Icon::ArrowBendUpLeft.along_text().small())
            .child(div().flex_1().min_w_0().truncate().child(said))
            .when(taggable, |bar| {
                bar.child(
                    Button::new("reply-tag")
                        .ghost()
                        .xsmall()
                        .h_6()
                        .px_1p5()
                        .icon(Icon::At.sized(14.))
                        .label(if tag {
                            tr::replies::tag_on()
                        } else {
                            tr::replies::tag_off()
                        })
                        .toggled(tag)
                        .accessibility_label(tag_label.clone())
                        .tooltip(tag_label)
                        .on_click(move |_, window, cx| on_tag(!tag, window, cx)),
                )
            })
            .child(
                Button::new("reply-cancel")
                    .ghost()
                    .around(Icon::X, 14., 4.)
                    .accessibility_label(tr::replies::cancel())
                    .tooltip(tr::replies::cancel())
                    .on_click(move |_, window, cx| on_cancel(window, cx)),
            )
            .into_any_element()
    }
}
