//! The box's one suggestion list (`SuggestionList`), shared by what completes the word at the
//! caret: tags after `@` (`tagging`), emoji after `:` (`emoji_completion`), and while the text
//! begins with `/`, bots' commands and their arguments (`commands`), which turn the other two
//! off. A word is one or the other, so at most one offers anything. The arrow keys choose, Enter
//! or Tab picks, and Escape, or the platform's back gesture, dismisses the list where it is, until
//! the word changes.
//!
//! The list is drawn above the box, its chosen option claiming to be the focused node while the
//! box holds the keyboard, and a status beside the box says how many there are and how to pick
//! one. A header above the options (a command's form) shows even when there are none.

use super::commands::{CommandCompletions, Completion};
use super::emoji_completion::EmojiCompletions;
use super::field::{Field, Writes};
use super::tagging::Completions;
use aspen_client_core::composer::emoji::EmojiSuggestion;
use aspen_client_core::composer::tags::TagSuggestion;
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use aspen_client_markup::mentions::Query;
use gpui_kit::base::claims_back;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What a row writes when it is picked.
#[derive(Clone)]
pub enum Chosen {
    /// A tag, over the `@` word.
    Tag(Query, TagSuggestion),
    /// An emoji, over the `:` word.
    Emoji(Query, EmojiSuggestion),
    /// A command, or a value of its argument at the caret.
    Command(Completion),
}

/// One row of the list.
pub struct Row {
    pub label: String,
    /// What it is, beside its label (a person's handle, "Role").
    pub detail: Option<String>,
    /// A line beneath the label, such as what a command does.
    pub description: Option<String>,
    /// Its picture: an avatar's initial, an icon, or the emoji itself.
    pub leading: AnyElement,
    pub chosen: Chosen,
}

/// What is offered for the word at the caret.
pub enum Offered {
    Tags(Completions),
    Emoji(EmojiCompletions),
    Commands(CommandCompletions),
}

impl Offered {
    /// How many options there are; a command's form may show with none.
    pub(super) fn len(&self) -> usize {
        match self {
            Offered::Tags(tags) => tags.shown.len(),
            Offered::Emoji(emoji) => emoji.shown.len(),
            Offered::Commands(commands) => commands.shown.len(),
        }
    }

    fn current(&self) -> usize {
        match self {
            Offered::Tags(tags) => tags.current,
            Offered::Emoji(emoji) => emoji.current,
            Offered::Commands(commands) => commands.current,
        }
    }

    /// What a status beside the box says of the list.
    pub fn announcement(&self) -> String {
        match self {
            Offered::Tags(tags) => tr::tagging::suggestions_announcement(tags.shown.len()),
            Offered::Emoji(emoji) => tr::emoji::suggestions_announcement(emoji.shown.len()),
            Offered::Commands(commands) => commands.announcement(),
        }
    }
}

/// A row's picture where it has no icon: the first letter of what it names, in a circle.
pub(super) fn initial(name: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let initial: SharedString = name
        .chars()
        .next()
        .map(String::from)
        .unwrap_or_default()
        .into();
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
        .child(initial)
        .into_any_element()
}

impl Field {
    /// What the word at the caret may complete to, if anything: while the text is a command
    /// line, only what a command line takes.
    pub(super) fn offered(&self, store: &RecordStore) -> Option<Offered> {
        if self.command_line() {
            return self.command_completions(store).map(Offered::Commands);
        }
        self.tag_completions(store)
            .map(Offered::Tags)
            .or_else(|| self.emoji_completions(store).map(Offered::Emoji))
    }

    pub(super) fn step_completions<H: 'static>(&mut self, step: isize, cx: &mut Context<H>) {
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        let Some(offered) = offered.filter(|offered| offered.len() > 0) else {
            return;
        };
        let count = offered.len() as isize;
        let next = (offered.current() as isize + step).rem_euclid(count) as usize;
        match offered {
            Offered::Tags(_) => self.tagging.active = next,
            Offered::Emoji(_) => self.emoji_completing.active = next,
            Offered::Commands(_) => self.commanding.active = next,
        }
        cx.notify();
    }

    /// Closes the list where it is, until the word changes; whether it was open.
    pub(super) fn dismiss_completions<H: 'static>(&mut self, cx: &mut Context<H>) -> bool {
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        match offered {
            Some(Offered::Tags(tags)) => self.tagging.dismissed_at = Some(tags.query.start),
            Some(Offered::Emoji(emoji)) => {
                self.emoji_completing.dismissed_at = Some(emoji.query.start)
            }
            Some(Offered::Commands(commands)) if !commands.shown.is_empty() => {
                self.commanding.dismissed_at = commands.key
            }
            Some(Offered::Commands(_)) | None => return false,
        }
        cx.notify();
        true
    }

    /// Picks the chosen suggestion; whether there was one.
    pub(super) fn pick_current<H: 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> bool {
        let chosen = {
            let store = self.sync.store();
            match self.offered(&store) {
                Some(Offered::Tags(tags)) => tags
                    .shown
                    .into_iter()
                    .nth(tags.current)
                    .map(|chosen| Chosen::Tag(tags.query, chosen)),
                Some(Offered::Emoji(emoji)) => emoji
                    .shown
                    .into_iter()
                    .nth(emoji.current)
                    .map(|chosen| Chosen::Emoji(emoji.query, chosen)),
                Some(Offered::Commands(commands)) => commands
                    .shown
                    .into_iter()
                    .nth(commands.current)
                    .map(Chosen::Command),
                None => None,
            }
        };
        let Some(chosen) = chosen else {
            return false;
        };
        self.pick(chosen, window, cx);
        true
    }

    /// Writes what `chosen` names over the word it completes.
    pub(super) fn pick<H: 'static>(
        &mut self,
        chosen: Chosen,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        match chosen {
            Chosen::Tag(query, suggestion) => self.pick_tag(query, suggestion, window, cx),
            Chosen::Emoji(query, suggestion) => self.pick_emoji(query, suggestion, window, cx),
            Chosen::Command(completion) => self.pick_command(completion, window, cx),
        }
    }

    /// The list above the box, each row picked by a press, which leaves the keyboard in the box,
    /// beneath its header where it has one.
    pub(super) fn suggestion_list<H: Writes>(
        &self,
        offered: &Offered,
        cx: &mut Context<H>,
    ) -> AnyElement {
        let (id, label, rows, header) = match offered {
            Offered::Tags(tags) => (
                "tag-suggestions",
                tr::tagging::suggestions(),
                self.tag_rows(tags, cx),
                None,
            ),
            Offered::Emoji(emoji) => (
                "emoji-suggestions",
                tr::emoji::suggestions(),
                self.emoji_rows(emoji, cx),
                None,
            ),
            Offered::Commands(commands) => (
                "command-suggestions",
                commands.label.clone(),
                self.command_rows(commands, cx),
                commands
                    .hint
                    .as_ref()
                    .map(|hint| self.command_hint(hint, cx)),
            ),
        };
        let current_at = offered.current();
        // The box keeps the focus; the current row is its active descendant, as the TypeScript
        // client's box names it by `aria-activedescendant`.
        let focus = self.input.read(cx).focus_handle(cx);
        let theme = cx.theme();
        let rows = rows.into_iter().enumerate().map(|(at, row)| {
            let current = at == current_at;
            // Read as a name and what it is, without the picture's initial between them.
            let spoken = [
                Some(&row.label),
                row.detail.as_ref(),
                row.description.as_ref(),
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
            let muted = if current {
                theme.primary_hover
            } else {
                theme.muted_foreground
            };
            let chosen = row.chosen;
            h_flex()
                .id((id, at))
                .role(Role::ListBoxOption)
                .aria_label(spoken)
                .aria_selected(current)
                .when(current, |row| row.aria_active_descendant_of(&focus))
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                // `accent-soft` behind `accent-strong`, as the TypeScript client marks it.
                .when(current, |row| {
                    row.bg(theme.list_active).text_color(theme.primary_hover)
                })
                .when(!current, |row| row.hover(|row| row.bg(theme.accent)))
                // A press picks without taking the keyboard from the box.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    host.field_mut().pick(chosen.clone(), window, cx)
                }))
                .child(row.leading)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(row.label))
                        .children(row.description.map(|description| {
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(description)
                        })),
                )
                .children(row.detail.map(|detail| {
                    div()
                        .flex_none()
                        .max_w(rems(10.))
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(detail)
                }))
                .test_support()
        });
        let rows: Vec<_> = rows.collect();
        let host = cx.entity().downgrade();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _ = host.update(cx, |host, cx| host.field_mut().dismiss_completions(cx));
        };
        let options = (!rows.is_empty()).then(|| {
            v_flex()
                .id(id)
                .role(Role::ListBox)
                .aria_label(label)
                .child(claims_back(dismiss))
                .children(rows)
                .test_support()
        });
        v_flex()
            .id("suggestions")
            .absolute()
            .bottom_full()
            .left_0()
            .mb_1()
            .w(rems(20.))
            .max_w_full()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .children(header)
            .children(options)
            .into_any_element()
    }
}
