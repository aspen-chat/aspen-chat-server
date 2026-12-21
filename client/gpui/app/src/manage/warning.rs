//! A moderator's warning, as its DM shows it (`WarningBody.tsx`, `ProfileSnapshotCard.tsx`):
//! labelled as one, then what it is about (the message reported, shown even once deleted; the
//! profile as the reports found it, the aspects they named marked; or the nickname, with the
//! community it was chosen in as it was named then), then the moderator's own words.

use super::report::aspect_list;
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::replies::person_name;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{name_shown, shown_name};
use aspen_client_core::store::Missing;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Message;
use aspen_wire::report::{ProfileAspect, ProfileSnapshot, Warning};
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// The most a warning is drawn across (`max-w-xl`).
const WIDEST: Rems = rems(36.);

/// `body`, the moderator's words, framed as the warning `message` is.
pub fn framed(message: &Message, sync: &Sync, body: AnyElement, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let label = h_flex()
        .gap_1p5()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens.danger)
        .child(KitIcon::new(Icon::ShieldWarning).small())
        .child(tr::reports::warning_label());
    let about = message
        .warning
        .as_ref()
        .map(|warning| about(message, warning, sync, cx));
    v_flex()
        .mt_1()
        .max_w(WIDEST)
        .gap_2()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(Hsla::from(tokens.danger).opacity(0.4))
        .bg(Hsla::from(tokens.danger_soft).opacity(0.4))
        .child(label)
        .children(about)
        .child(body)
        .into_any_element()
}

/// The line naming what `warning` is about, to the person warned or to whoever else reads it.
pub(crate) fn about_what(warning: &Warning, store: &RecordStore) -> String {
    let name = store
        .user(warning.subject)
        .map_or_else(tr::unknown_user, |user| shown_name(user).to_owned());
    let mine = store.my_user_id() == Some(warning.subject);
    match (&warning.message, &warning.nickname, mine) {
        (Some(_), _, true) => tr::reports::warning_about(),
        (Some(_), _, false) => tr::reports::warning_about_theirs(&name),
        (None, Some(nickname), true) => {
            tr::reports::warning_about_nickname(&nickname.community_name)
        }
        (None, Some(nickname), false) => {
            tr::reports::warning_about_their_nickname(&name, &nickname.community_name)
        }
        (None, None, true) => tr::reports::warning_about_profile(),
        (None, None, false) => tr::reports::warning_about_their_profile(&name),
    }
}

/// What the warning is about: a line naming it, then the thing itself.
fn about(message: &Message, warning: &Warning, sync: &Sync, cx: &App) -> Div {
    let said = about_what(warning, &sync.store());
    let tokens = cx.tokens();
    let subject = match (warning.message, &warning.nickname, &warning.profile) {
        (Some(warned), _, _) => Some(warned_message(message, warned, sync, cx)),
        (None, Some(nickname), _) => Some(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(tokens.line)
                .bg(tokens.surface)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(nickname.nickname.clone())
                .into_any_element(),
        ),
        (None, None, Some(profile)) => Some(snapshot(profile, &warning.aspects, sync, cx)),
        (None, None, None) => None,
    };
    v_flex()
        .gap_1()
        .child(div().text_xs().text_color(tokens.ink_muted).child(said))
        .children(subject)
}

/// The message reported, as the warning's read brought it, deleted or not; read again when a
/// warning that came by event named it alone.
fn warned_message(
    warning: &Message,
    warned: aspen_wire::MessageId,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let store = sync.store();
    let frame = || {
        v_flex()
            .gap_0p5()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface)
            .text_sm()
    };
    let Some(kept) = store.warned_message(warned) else {
        if store.missing(Missing::Warned(warned)) {
            return frame()
                .text_color(tokens.ink_muted)
                .child(tr::reports::embed_unavailable())
                .into_any_element();
        }
        sync.ensure_warned(warning.id, warned);
        return frame()
            .child(
                waiting::waiting(
                    SharedString::from(format!("warned-loading-{warned}")),
                    tr::reports::embed_loading(),
                )
                .gap_1p5()
                .py_1()
                .child(waiting::skeleton().h(px(14.)).w(relative(1. / 3.)))
                .child(waiting::skeleton().h(px(14.)).w(relative(0.75))),
            )
            .into_any_element();
    };
    let community = store
        .channel(kept.message.channel_id)
        .and_then(|channel| channel.community);
    let author =
        person_name(kept.message.author, community, &store).unwrap_or_else(tr::unknown_user);
    let deleted = kept.deleted_at.is_some().then(|| {
        div()
            .px_1()
            .rounded_sm()
            .bg(tokens.danger_soft)
            .text_xs()
            .text_color(tokens.danger)
            .child(tr::reports::deleted_tag())
    });
    frame()
        .child(
            h_flex()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(author))
                .children(deleted),
        )
        .child(
            div()
                .whitespace_normal()
                .child(kept.message.content.clone()),
        )
        .into_any_element()
}

/// A profile as the reports found it: its picture, names, pronouns, status, and bio, the
/// aspects named marked, and listed beneath.
pub(crate) fn snapshot(
    profile: &ProfileSnapshot,
    aspects: &[ProfileAspect],
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let shown = name_shown(profile.display_name.as_deref(), &profile.name).to_owned();
    let picture = avatar(&shown, profile.icon, AvatarSize::Lg, sync, cx);
    let tokens = cx.tokens();
    let marked = |aspect: ProfileAspect, part: Div| {
        if aspects.contains(&aspect) {
            part.px_0p5().rounded_sm().bg(tokens.danger_soft)
        } else {
            part
        }
    };
    let picture = if aspects.contains(&ProfileAspect::Picture) {
        div()
            .rounded_full()
            .border_2()
            .border_color(tokens.danger)
            .child(picture)
    } else {
        div().child(picture)
    };
    let second = h_flex()
        .text_color(tokens.ink_muted)
        .child(marked(
            ProfileAspect::Username,
            div().child(format!("@{}", profile.name)),
        ))
        .children(profile.pronouns.clone().map(|pronouns| {
            h_flex()
                .child(" · ")
                .child(marked(ProfileAspect::Pronouns, div().child(pronouns)))
        }));
    let status = profile.status.as_ref().map(|status| {
        let line = match &status.emoji {
            Some(emoji) => format!("{emoji} {}", status.text),
            None => status.text.clone(),
        };
        marked(ProfileAspect::Status, div().child(line))
    });
    let bio = profile
        .bio
        .clone()
        .map(|bio| marked(ProfileAspect::Bio, div().whitespace_normal().child(bio)));
    let listed = (!aspects.is_empty()).then(|| {
        div()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(tokens.danger)
            .child(tr::reports::reported_aspects(aspect_list(aspects)))
    });
    v_flex()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .text_sm()
        .child(
            h_flex().gap_2().child(picture).child(
                v_flex()
                    .min_w_0()
                    .child(marked(
                        ProfileAspect::DisplayName,
                        div().font_weight(FontWeight::SEMIBOLD).child(shown),
                    ))
                    .child(second),
            ),
        )
        .children(status)
        .children(bio)
        .children(listed)
        .into_any_element()
}
