//! Replies: the line above a reply naming the message it answers (`ReplyLine.tsx`). The bar over
//! the message box while what is written there replies to one is the box's
//! (`composer::reply_bar`).

use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::person_chip::on_the_way;
use crate::waiting;
use aspen_client_api::LinkedState;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_client_markup::reply_preview::{decode_custom_emoji, decode_tags, reply_preview};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, MessageId, UserId};
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::component::{ActiveTheme, Icon as Glyph, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What is said of the message a reply answers.
pub(crate) enum Original<'a> {
    Shown(&'a Message),
    /// By someone the reader blocked, here or on another deployment: who wrote it may be said,
    /// and none of what it says.
    Blocked(&'a Message),
    Deleted,
    /// Gone where the reader cannot follow: its channel is no longer theirs to read.
    Unavailable,
    Loading,
}

impl<'a> Original<'a> {
    pub(crate) fn of(id: MessageId, store: &'a RecordStore) -> Original<'a> {
        match store.linked_message(id).map(|link| link.state) {
            Some(LinkedState::Deleted) => return Original::Deleted,
            // A state this build cannot read is taken as one the reader cannot follow.
            Some(LinkedState::Unavailable | LinkedState::Unrecognized) => {
                return Original::Unavailable;
            }
            Some(LinkedState::Available) | None => {}
        }
        match store.message(id) {
            Some(message) if store.silenced(message.author) => Original::Blocked(message),
            Some(message) => Original::Shown(message),
            None if store.missing(Missing::Message(id)) => Original::Deleted,
            None => Original::Loading,
        }
    }
}

/// How a person is named where `community`'s nicknames hold; `None` while their record has not
/// arrived.
pub(crate) fn person_name(
    user: UserId,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> Option<String> {
    let found = store.user(user)?;
    Some(
        community
            .and_then(|community| store.nickname(community, user))
            .unwrap_or_else(|| shown_name(found))
            .to_owned(),
    )
}

pub type OnJump = Rc<dyn Fn(MessageId, &mut Window, &mut App)>;

/// Above `reply`, the message it answers: its author's picture and name (with `@` before it when
/// the reply tagged them), and a line of its text, or that it is a blocked message where the reader
/// blocked its author, which jumps to it when pressed. A bend from
/// the picture's column joins the two, as a thread drawn between them.
pub fn line(
    reply: &Message,
    original: MessageId,
    community: Option<CommunityId>,
    store: &RecordStore,
    sync: &Sync,
    on_jump: &OnJump,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    // The bend is at the corner where the start edge meets the top, which no logical helper
    // names alone.
    let rtl = LayoutDirection::global(cx).is_rtl();
    let spine = div()
        .flex_none()
        .ms(rems(1.3125), cx)
        .mt_2()
        .h_2()
        .w(rems(1.6875))
        .self_start()
        .map(|spine| {
            if rtl {
                spine.rounded_tr_md()
            } else {
                spine.rounded_tl_md()
            }
        })
        .border_s(px(2.), cx)
        .border_t_2()
        .border_color(theme.border);
    let faint = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .italic()
            .text_color(theme.muted_foreground)
            .child(text)
    };
    let shown = match Original::of(original, store) {
        Original::Deleted => faint(tr::replies::deleted()).into_any_element(),
        Original::Unavailable => faint(tr::replies::unavailable()).into_any_element(),
        Original::Loading => waiting::waiting("reply-loading", tr::replies::loading())
            .flex_row()
            .items_center()
            .gap_1p5()
            .child(waiting::skeleton().size(px(20.)).flex_none().rounded_full())
            .child(waiting::skeleton().h_4().w(rems(12.)))
            .into_any_element(),
        Original::Shown(original) | Original::Blocked(original) => {
            shown_original(reply, original, community, store, sync, on_jump, cx).into_any_element()
        }
    };
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(spine)
        .child(shown)
        .into_any_element()
}

fn shown_original(
    reply: &Message,
    original: &Message,
    community: Option<CommunityId>,
    store: &RecordStore,
    sync: &Sync,
    on_jump: &OnJump,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let name = person_name(original.author, community, store)
        .or_else(|| (!on_the_way(original.author, store)).then(tr::unknown_user));
    let tagged = reply.mentions.users.contains(&original.author);
    let color = crate::manage::colors::name_color(sync, original.author, community, cx);
    let blocked = store.silenced(original.author);
    let preview = if blocked {
        tr::blocking::blocked_messages(1)
    } else {
        preview(original, community, store)
    };
    let picture = avatar(
        name.as_deref().unwrap_or_default(),
        store.user(original.author).and_then(|author| author.icon),
        AvatarSize::Xs,
        sync,
        cx,
    );
    let (on_jump, id) = (on_jump.clone(), original.id);
    h_flex()
        .flex_row_dir(cx)
        .id("reply-original")
        .test_support()
        .role(Role::Button)
        .aria_label(format!(
            "{} {} {}",
            tr::replies::replying_to(),
            name.clone().unwrap_or_default(),
            preview
        ))
        .min_w_0()
        .items_center()
        .gap_1p5()
        .rounded_sm()
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.text_color(theme.foreground))
        .focus_visible(|style| style.text_color(theme.foreground).underline())
        .on_click(move |_, window, cx| on_jump(id, window, cx))
        .child(picture)
        .child(match name {
            Some(name) => div()
                .id("reply-author")
                .test_support()
                .flex_none()
                .max_w(rems(16.))
                .truncate()
                .font_medium()
                .when_some(color, |name, color| name.text_color(color))
                .child(if tagged { format!("@{name}") } else { name })
                .into_any_element(),
            None => waiting::skeleton().h_4().w(rems(4.)).into_any_element(),
        })
        .child(if preview.is_empty() {
            let (icon, said) = if original.kind == MessageKind::Poll {
                (Some(Icon::ChartBar), tr::replies::poll())
            } else if !original.attachments.is_empty() {
                (Some(Icon::Image), tr::replies::attachment())
            } else {
                (None, tr::replies::open_original())
            };
            h_flex()
                .flex_row_dir(cx)
                .min_w_0()
                .items_center()
                .gap_1()
                .italic()
                .children(icon.map(|icon| Glyph::new(icon).small()))
                .child(div().min_w_0().truncate().child(said))
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .when(blocked, |line| line.italic())
                .child(preview)
                .into_any_element()
        })
}

/// A line of `message`'s text: its spoilers hidden, its tags and custom emoji read as names,
/// a tag whose record is not here as a tag with no name rather than its id.
fn preview(message: &Message, community: Option<CommunityId>, store: &RecordStore) -> String {
    reply_preview(&message.content, &tr::replies::spoiler(), |text| {
        let tagged = decode_tags(
            text,
            |id| {
                let name = uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|id| store.user(UserId::from(id)))
                    .map(|user| aspen_client_core::identity::username(user).to_owned());
                Some(name.unwrap_or_else(|| "…".to_owned()))
            },
            |id| {
                let name = uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|id| store.role(id.into()))
                    .map(|role| role.name.clone());
                Some(name.unwrap_or_else(|| "…".to_owned()))
            },
        );
        match community {
            None => tagged,
            Some(_) => decode_custom_emoji(&tagged, |id| {
                uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|id| store.custom_emoji_by_id(id.into()))
                    .map(|emoji| emoji.name.clone())
            }),
        }
    })
}
