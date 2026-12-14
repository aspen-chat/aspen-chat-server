//! Replies: the line above a reply naming the message it answers (`ReplyLine.tsx`), and the bar
//! over the message box while what is written there replies to one (`ReplyBar.tsx`).

use crate::icons::Icon;
use aspen_client_api::LinkedState;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Reply;
use aspen_client_markup::reply_preview::{decode_custom_emoji, decode_tags, reply_preview};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, MessageId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Icon as Glyph, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What the line says of the message a reply answers.
enum Original<'a> {
    Shown(&'a Message),
    Deleted,
    /// Gone where the reader cannot follow: its channel is no longer theirs to read.
    Unavailable,
    Loading,
}

impl<'a> Original<'a> {
    fn of(id: MessageId, store: &'a RecordStore) -> Original<'a> {
        match store.linked_message(id).map(|link| link.state) {
            Some(LinkedState::Deleted) => return Original::Deleted,
            Some(LinkedState::Unavailable) => return Original::Unavailable,
            Some(LinkedState::Available) | None => {}
        }
        match store.message(id) {
            Some(message) => Original::Shown(message),
            None if store.missing(Missing::Message(id)) => Original::Deleted,
            None => Original::Loading,
        }
    }
}

/// How a person is named where `community`'s nicknames hold; `None` while their record has not
/// arrived.
fn person_name(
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
pub type OnTag = Rc<dyn Fn(bool, &mut Window, &mut App)>;
pub type OnCancel = Rc<dyn Fn(&mut Window, &mut App)>;

/// Above `reply`, the message it answers: its author's initial and name (with `@` before it when
/// the reply tagged them), and a line of its text, which jumps to it when pressed. A bend from
/// the picture's column joins the two, as a thread drawn between them.
pub fn line(
    reply: &Message,
    original: MessageId,
    community: Option<CommunityId>,
    store: &RecordStore,
    on_jump: &OnJump,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let spine = div()
        .flex_none()
        .ml(rems(1.0625))
        .mt_2()
        .h_2()
        .w(rems(1.6875))
        .self_start()
        .rounded_tl_md()
        .border_l_2()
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
        Original::Loading => div()
            .id("reply-loading")
            .aria_label(tr::replies::loading())
            .h_4()
            .w(rems(12.))
            .rounded_sm()
            .bg(theme.muted)
            .into_any_element(),
        Original::Shown(original) => {
            shown_original(reply, original, community, store, on_jump, cx).into_any_element()
        }
    };
    h_flex()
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
    on_jump: &OnJump,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let name = person_name(original.author, community, store);
    let tagged = reply.mentions.users.contains(&original.author);
    let preview = preview(original, community, store);
    let initial: SharedString = name
        .as_deref()
        .and_then(|name| name.chars().next())
        .map(String::from)
        .unwrap_or_default()
        .into();
    let (on_jump, id) = (on_jump.clone(), original.id);
    h_flex()
        .id("reply-original")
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
        .cursor_pointer()
        .hover(|style| style.text_color(theme.foreground))
        .on_click(move |_, window, cx| on_jump(id, window, cx))
        .child(
            div()
                .flex_none()
                .size_5()
                .rounded_full()
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .text_xs()
                .flex()
                .items_center()
                .justify_center()
                .child(initial),
        )
        .child(match name {
            Some(name) => div()
                .flex_none()
                .max_w(rems(16.))
                .truncate()
                .font_medium()
                .child(if tagged { format!("@{name}") } else { name })
                .into_any_element(),
            None => div()
                .h_4()
                .w(rems(4.))
                .rounded_sm()
                .bg(theme.muted)
                .into_any_element(),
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
                .min_w_0()
                .items_center()
                .gap_1()
                .italic()
                .children(icon.map(|icon| Glyph::new(icon).small()))
                .child(div().min_w_0().truncate().child(said))
                .into_any_element()
        } else {
            div().min_w_0().truncate().child(preview).into_any_element()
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
                    .map(|user| user.name.clone());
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
            Original::Shown(message) => Some(message.author),
            Original::Deleted | Original::Unavailable | Original::Loading => None,
        };
        let name = author
            .and_then(|author| person_name(author, self.community, store))
            .unwrap_or_else(tr::unknown_user);
        let said = match original {
            Original::Deleted | Original::Unavailable => tr::replies::target_deleted(),
            Original::Shown(_) | Original::Loading => tr::replies::replying_to_name(&name),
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
            .child(Glyph::new(Icon::ArrowBendUpLeft).small())
            .child(div().flex_1().min_w_0().truncate().child(said))
            .when(taggable, |bar| {
                bar.child(
                    Button::new("reply-tag")
                        .ghost()
                        .xsmall()
                        .icon(Icon::At)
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
                    .xsmall()
                    .icon(Icon::X)
                    .accessibility_label(tr::replies::cancel())
                    .tooltip(tr::replies::cancel())
                    .on_click(move |_, window, cx| on_cancel(window, cx)),
            )
            .into_any_element()
    }
}
