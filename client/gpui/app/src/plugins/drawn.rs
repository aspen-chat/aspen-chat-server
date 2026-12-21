//! What plugins put beside messages and people (`Annotations.tsx`, `PluginCard.tsx`): the card a
//! plugin's account put on its message, the notes plugins keep about a message or a person, the
//! mark of a message they changed, the line naming a plugin's own account, and the notice above
//! a DM that plugins read DMs. Each is drawn from the plugin's catalogue, with no code of the
//! plugin's; what a plugin the catalogue does not list said is not drawn.

use crate::icons::Icon;
use crate::markdown::AfterMark;
use crate::replies::person_name;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_api::PluginInfo;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::plugins::{names, plugin_text};
use aspen_client_core::safe_url::web_page_url;
use aspen_client_core::store::RecordStore;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use aspen_wire::message_enum::{Message, MessageAnnotation, UserAnnotation};
use aspen_wire::plugin::PluginText;
use aspen_wire::plugin::annotation::Severity;
use aspen_wire::plugin::card::{ButtonStyle, CardValue};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The widest a card is drawn (`max-w-lg`).
const CARD_WIDTH: Rems = rems(32.);

/// The widest a note's popover is drawn (`max-w-xs`).
const NOTE_WIDTH: Rems = rems(20.);

/// Presses a card's button, by its id.
pub type OnPress = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// A card's buttons as the reader is using them.
pub struct Pressing {
    /// The button whose press is on its way; every button waits for it.
    pub button: Option<String>,
    /// Why the last press failed.
    pub failure: Option<String>,
    /// What a press does; `None` draws the card for reference, without its buttons.
    pub on_press: Option<OnPress>,
}

/// The card `message` carries, when its plugin is one the catalogue lists.
pub fn card(
    message: &Message,
    store: &RecordStore,
    community: Option<CommunityId>,
    io: &Io,
    pressing: Pressing,
    cx: &App,
) -> Option<AnyElement> {
    let card = message.card.as_ref()?;
    let plugin = store.plugin(&card.plugin)?;
    let tokens = cx.tokens();
    let title = card.title.as_ref().map(|title| plugin_text(plugin, title));
    let id = message.id;
    let fields = card.fields.iter().enumerate().map(|(at, field)| {
        let shown = value_words(&field.value, plugin, community, store, &|at| {
            i18n::full_date_time(io.local_time(at))
        });
        let said = |text: String| spoken::said(("card-value", at), text).test_support();
        let value = match &field.value {
            CardValue::Plain { .. }
            | CardValue::Time { .. }
            | CardValue::Count { .. }
            | CardValue::Person { .. } => said(shown).into_any_element(),
            // The rest of the card still stands; this line says why it is not all here.
            CardValue::Unrecognized => said(shown).text_color(tokens.ink_muted).into_any_element(),
            CardValue::Link { url, .. } => match web_page_url(url) {
                None => said(shown).into_any_element(),
                Some(href) => div()
                    .id(("card-link", at))
                    .role(Role::Link)
                    .aria_label(shown.clone())
                    .tab_index(0)
                    .text_color(tokens.accent)
                    .underline()
                    .cursor_pointer()
                    .child(shown)
                    .on_click(move |_, _, cx| cx.open_url(&href))
                    .into_any_element(),
            },
        };
        h_flex()
            .items_start()
            .gap_3()
            .child(
                spoken::said(("card-label", at), plugin_text(plugin, &field.label))
                    .flex_none()
                    .max_w(relative(0.45))
                    .text_color(tokens.ink_muted)
                    .test_support(),
            )
            .child(div().flex_1().min_w_0().child(value))
    });
    let buttons = pressing
        .on_press
        .clone()
        .filter(|_| !card.buttons.is_empty())
        .map(|on_press| {
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(card.buttons.iter().map(|button| {
                    let pressed = button.id.clone();
                    let on_press = on_press.clone();
                    Button::new(SharedString::from(format!("card-{id}-{}", button.id)))
                        .small()
                        .map(|drawn| match button.style {
                            ButtonStyle::Primary => drawn.primary(),
                            ButtonStyle::Danger => drawn.danger(),
                            ButtonStyle::Secondary | ButtonStyle::Unrecognized => drawn.outline(),
                        })
                        .label(plugin_text(plugin, &button.label))
                        .disabled(pressing.button.is_some())
                        .on_click(move |_, window, cx| on_press(pressed.clone(), window, cx))
                }))
        });
    let failure = pressing.failure.clone().map(|failure| {
        div()
            .id(SharedString::from(format!("card-{id}-failed")))
            .role(Role::Alert)
            .aria_label(failure.clone())
            .text_sm()
            .text_color(tokens.danger)
            .child(failure)
    });
    Some(
        v_flex()
            .id(SharedString::from(format!("card-{id}")))
            .role(Role::Region)
            .aria_label(title.clone().unwrap_or_else(|| plugin.name.clone()))
            .mt_1()
            .w_full()
            .max_w(CARD_WIDTH)
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .children(title.map(|title| {
                spoken::heading(SharedString::from(format!("card-{id}-title")), 3, title)
                    .font_weight(FontWeight::MEDIUM)
                    .test_support()
            }))
            .when(!card.fields.is_empty(), |drawn| {
                drawn.child(v_flex().gap_1().text_sm().children(fields))
            })
            .children(buttons)
            .children(failure)
            .test_support()
            .into_any_element(),
    )
}

/// What a field of a card says, its moment written by `time` from milliseconds since the epoch.
pub(crate) fn value_words(
    value: &CardValue,
    plugin: &PluginInfo,
    community: Option<CommunityId>,
    store: &RecordStore,
    time: &dyn Fn(i64) -> String,
) -> String {
    match value {
        CardValue::Plain { text } => text.clone(),
        CardValue::Time { at } => time(at.timestamp_millis()),
        CardValue::Count { count } => i18n::number(*count),
        CardValue::Person { user } => {
            person_name(*user, community, store).unwrap_or_else(tr::unknown_user)
        }
        CardValue::Link { text, .. } => plugin_text(plugin, text),
        CardValue::Unrecognized => tr::plugins::unknown_card_value(),
    }
}

/// What the notes plugins keep about `message` say, each as its chip does.
pub(crate) fn note_words(message: &Message, store: &RecordStore) -> Vec<String> {
    store
        .annotations(message.id)
        .into_iter()
        .filter_map(|annotation| Note::of_message(annotation, store))
        .map(|note| plugin_text(note.plugin, note.label))
        .collect()
}

/// One plugin's note about a message or a person, as drawn.
struct Note<'a> {
    plugin: &'a PluginInfo,
    severity: Severity,
    label: &'a PluginText,
    detail: Option<&'a PluginText>,
    link: Option<&'a str>,
}

impl<'a> Note<'a> {
    fn of_message(annotation: &'a MessageAnnotation, store: &'a RecordStore) -> Option<Note<'a>> {
        Some(Note {
            plugin: store.plugin(&annotation.plugin)?,
            severity: annotation.severity,
            label: &annotation.label,
            detail: annotation.detail.as_ref(),
            link: annotation.link.as_deref(),
        })
    }

    fn of_user(annotation: &'a UserAnnotation, store: &'a RecordStore) -> Option<Note<'a>> {
        Some(Note {
            plugin: store.plugin(&annotation.plugin)?,
            severity: annotation.severity,
            label: &annotation.label,
            detail: annotation.detail.as_ref(),
            link: annotation.link.as_deref(),
        })
    }
}

/// The notes plugins keep about `message`, beneath it (`MessageAnnotations`).
pub fn message_notes(message: &Message, store: &RecordStore, cx: &App) -> Option<AnyElement> {
    let notes: Vec<Note> = store
        .annotations(message.id)
        .into_iter()
        .filter_map(|annotation| Note::of_message(annotation, store))
        .collect();
    note_list(format!("notes-{}", message.id), notes, cx)
}

/// The notes plugins keep about a person, on their card (`UserAnnotations`).
pub fn user_notes(user: aspen_wire::UserId, store: &RecordStore, cx: &App) -> Option<AnyElement> {
    let notes: Vec<Note> = store
        .user_annotations(user)?
        .into_iter()
        .filter_map(|annotation| Note::of_user(annotation, store))
        .collect();
    note_list(format!("user-notes-{user}"), notes, cx)
}

fn note_list(id: String, notes: Vec<Note>, cx: &App) -> Option<AnyElement> {
    if notes.is_empty() {
        return None;
    }
    let count = notes.len();
    Some(
        h_flex()
            .id(SharedString::from(id.clone()))
            .role(Role::List)
            .aria_label(tr::plugins::notes_label())
            .mt_1()
            .flex_wrap()
            .gap_1()
            .children(
                notes
                    .into_iter()
                    .enumerate()
                    .map(|(at, note)| chip(&id, at, count, note, cx)),
            )
            .test_support()
            .into_any_element(),
    )
}

/// A note as a chip naming what it says; pressing it tells which plugin said it, with its detail
/// and link, so nothing depends on hover.
fn chip(list: &str, at: usize, count: usize, note: Note, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let (icon, background, ink, border) = match note.severity {
        Severity::Notice => (
            Icon::Note,
            tokens.accent_soft,
            tokens.accent_strong,
            tokens.accent_soft,
        ),
        Severity::Warning => (
            Icon::Warning,
            tokens.danger_soft,
            tokens.danger,
            tokens.danger_soft,
        ),
        // A severity a newer deployment sends is drawn as the least of them.
        Severity::Info | Severity::Unrecognized => (
            Icon::Info,
            tokens.surface_sunken,
            tokens.ink_muted,
            tokens.line,
        ),
    };
    let label = plugin_text(note.plugin, note.label);
    let detail = note.detail.map(|detail| plugin_text(note.plugin, detail));
    let from = tr::plugins::note_from(&note.plugin.name);
    let link = note.link.and_then(web_page_url);
    let id = SharedString::from(format!("{list}-{at}"));
    let trigger = Button::new(id.clone())
        .ghost()
        .xsmall()
        .rounded(px(999.))
        .accessibility_label(label.clone())
        .child(
            h_flex()
                .max_w_full()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(ink)
                .child(KitIcon::new(icon).size(px(12.)).flex_none())
                .child(div().truncate().child(label.clone())),
        )
        .bg(background)
        .border_1()
        .border_color(border);
    let popover = Popover::new(SharedString::from(format!("{id}-popover")))
        .accessibility_label(label.clone())
        .trigger(trigger)
        .content(move |_, _, cx| {
            let tokens = cx.tokens();
            let link = link.clone();
            v_flex()
                .id("note-said")
                .role(Role::Group)
                .aria_label(label.clone())
                .max_w(NOTE_WIDTH)
                .gap_1()
                .text_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                .children(
                    detail
                        .clone()
                        .map(|detail| div().text_color(tokens.ink_muted).child(detail)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.ink_faint)
                        .child(from.clone()),
                )
                .children(link.map(|href| {
                    div()
                        .id("note-link")
                        .role(Role::Link)
                        .aria_label(tr::plugins::note_link())
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(tokens.accent)
                        .cursor_pointer()
                        .hover(|link| link.underline())
                        .child(tr::plugins::note_link())
                        .child(KitIcon::new(Icon::ArrowSquareOut).size(px(12.)))
                        .on_click(move |_, _, cx| cx.open_url(&href))
                }))
                .test_support()
        });
    div()
        .id(("note", at))
        .role(Role::ListItem)
        .aria_position_in_set(at)
        .aria_size_of_set(count)
        .child(popover)
        .test_support()
        .into_any_element()
}

/// That plugins changed `message`'s text before it was sent, naming them (`AlteredBy`), drawn
/// where its text ends as its edited mark is.
pub fn altered_by(message: &Message, store: &RecordStore) -> Option<AfterMark> {
    Some(AfterMark::Words {
        text: altered_words(message, store)?,
        tip: tr::plugins::altered_by_hint(),
    })
}

/// The words that plugins changed `message`'s text by, naming them; `None` where none did.
pub(crate) fn altered_words(message: &Message, store: &RecordStore) -> Option<String> {
    if message.altered_by.is_empty() {
        return None;
    }
    let named: Vec<&str> = message
        .altered_by
        .iter()
        .map(|id| {
            store
                .plugin(id)
                .map_or(id.as_str(), |plugin| plugin.name.as_str())
        })
        .collect();
    Some(tr::plugins::altered_by(names(&named)))
}

/// The plugin an account belongs to, on its card, for a plugin's own account
/// (`PluginAccount`).
pub fn account_line(plugin: &str, store: &RecordStore, cx: &App) -> Div {
    let name = store
        .plugin(plugin)
        .map_or_else(|| plugin.to_owned(), |plugin| plugin.name.clone());
    div()
        .text_xs()
        .text_color(cx.tokens().ink_muted)
        .child(tr::plugins::account_of(name))
}

/// That plugins of this deployment read its DMs, naming them, above a DM, so its people know as
/// the operator who granted it does (`DmPluginNotice`). Nothing while none does.
pub fn dm_notice(store: &RecordStore, cx: &App) -> Option<AnyElement> {
    let readers: Vec<&str> = store
        .plugins()
        .iter()
        .filter(|plugin| plugin.dms)
        .map(|plugin| plugin.name.as_str())
        .collect();
    if readers.is_empty() {
        return None;
    }
    let tokens = cx.tokens();
    let notice = tr::plugins::dm_notice(names(&readers));
    let hint = tr::plugins::dm_notice_hint();
    Some(
        h_flex()
            .id("dm-plugin-notice")
            .role(Role::Note)
            .aria_label(format!("{notice} {hint}"))
            .items_center()
            .gap_1p5()
            .px_4()
            .py_1p5()
            .border_b_1()
            .border_color(tokens.line)
            .bg(tokens.surface_sunken)
            .text_xs()
            .text_color(tokens.ink_muted)
            .child(KitIcon::new(Icon::Info).size(px(14.)).flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_1()
                    .child(notice)
                    .child(div().text_color(tokens.ink_faint).child(hint)),
            )
            .test_support()
            .into_any_element(),
    )
}
