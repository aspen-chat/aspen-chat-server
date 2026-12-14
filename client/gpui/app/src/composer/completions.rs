//! The box's one suggestion list (`SuggestionList`), shared by what completes the word at the
//! caret: tags after `@` (`tagging`) and emoji after `:` (`emoji_completion`). A word is one or
//! the other, so at most one offers anything. The arrow keys choose, Enter or Tab picks, and
//! Escape dismisses the list where it is, until the word changes.
//!
//! The list is drawn above the box, its chosen option claiming to be the focused node while the
//! box holds the keyboard, and a status beside the box says how many there are and how to pick
//! one.

use super::Composer;
use super::emoji_completion::EmojiCompletions;
use super::tagging::Completions;
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What picks a row.
pub type Pick = Box<dyn Fn(&mut Composer, &mut Window, &mut Context<Composer>)>;

/// One row of the list.
pub struct Row {
    pub label: String,
    /// What it is, beside its label (a person's handle, "Role").
    pub detail: Option<String>,
    /// Its picture: an avatar's initial, an icon, or the emoji itself.
    pub leading: AnyElement,
    pub pick: Pick,
}

/// What is offered for the word at the caret.
pub enum Offered {
    Tags(Completions),
    Emoji(EmojiCompletions),
}

impl Offered {
    fn len(&self) -> usize {
        match self {
            Offered::Tags(tags) => tags.shown.len(),
            Offered::Emoji(emoji) => emoji.shown.len(),
        }
    }

    fn current(&self) -> usize {
        match self {
            Offered::Tags(tags) => tags.current,
            Offered::Emoji(emoji) => emoji.current,
        }
    }

    /// What a status beside the box says of the list.
    pub fn announcement(&self) -> String {
        match self {
            Offered::Tags(tags) => tr::tagging::suggestions_announcement(tags.shown.len()),
            Offered::Emoji(emoji) => tr::emoji::suggestions_announcement(emoji.shown.len()),
        }
    }
}

impl Composer {
    /// What the word at the caret may complete to, if anything.
    pub(super) fn offered(&self, store: &RecordStore) -> Option<Offered> {
        self.tag_completions(store)
            .map(Offered::Tags)
            .or_else(|| self.emoji_completions(store).map(Offered::Emoji))
    }

    pub(super) fn step_completions(&mut self, step: isize, cx: &mut Context<Self>) {
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        let Some(offered) = offered else {
            return;
        };
        let count = offered.len() as isize;
        let next = (offered.current() as isize + step).rem_euclid(count) as usize;
        match offered {
            Offered::Tags(_) => self.tagging.active = next,
            Offered::Emoji(_) => self.emoji_completing.active = next,
        }
        cx.notify();
    }

    /// Closes the list where it is, until the word changes; whether it was open.
    pub(super) fn dismiss_completions(&mut self, cx: &mut Context<Self>) -> bool {
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        match offered {
            Some(Offered::Tags(tags)) => self.tagging.dismissed_at = Some(tags.query.start),
            Some(Offered::Emoji(emoji)) => {
                self.emoji_completing.dismissed_at = Some(emoji.query.start)
            }
            None => return false,
        }
        cx.notify();
        true
    }

    /// Picks the chosen suggestion; whether there was one.
    pub(super) fn pick_current(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        match offered {
            Some(Offered::Tags(tags)) => {
                let Some(chosen) = tags.shown.into_iter().nth(tags.current) else {
                    return false;
                };
                self.pick_tag(tags.query, chosen, window, cx);
                true
            }
            Some(Offered::Emoji(emoji)) => {
                let Some(chosen) = emoji.shown.into_iter().nth(emoji.current) else {
                    return false;
                };
                self.pick_emoji(emoji.query, chosen, window, cx);
                true
            }
            None => false,
        }
    }

    /// The list above the box, each row picked by a press, which leaves the keyboard in the box.
    pub(super) fn suggestion_list(&self, offered: &Offered, cx: &mut Context<Self>) -> AnyElement {
        let (id, label, rows) = match offered {
            Offered::Tags(tags) => (
                "tag-suggestions",
                tr::tagging::suggestions(),
                self.tag_rows(tags, cx),
            ),
            Offered::Emoji(emoji) => (
                "emoji-suggestions",
                tr::emoji::suggestions(),
                self.emoji_rows(emoji, cx),
            ),
        };
        let current_at = offered.current();
        let theme = cx.theme();
        let rows = rows.into_iter().enumerate().map(|(at, row)| {
            let current = at == current_at;
            let spoken = match &row.detail {
                Some(detail) => format!("{}, {detail}", row.label),
                None => row.label.clone(),
            };
            let pick = row.pick;
            h_flex()
                .id((id, at))
                .role(Role::ListBoxOption)
                .aria_label(spoken)
                .aria_selected(current)
                .when(current, |row| row.aria_active_descendant())
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                // `accent-soft` behind `accent-strong`, as the TypeScript client marks it.
                .when(current, |row| {
                    row.bg(theme.selection).text_color(theme.primary_hover)
                })
                .when(!current, |row| row.hover(|row| row.bg(theme.accent)))
                // A press picks without taking the keyboard from the box.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |composer, _, window, cx| pick(composer, window, cx)))
                .child(row.leading)
                .child(div().flex_1().min_w_0().truncate().child(row.label))
                .children(row.detail.map(|detail| {
                    div()
                        .flex_none()
                        .max_w(rems(10.))
                        .truncate()
                        .text_xs()
                        .text_color(if current {
                            theme.primary_hover
                        } else {
                            theme.muted_foreground
                        })
                        .child(detail)
                }))
                .test_support()
        });
        v_flex()
            .id(id)
            .role(Role::ListBox)
            .aria_label(label)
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
            .children(rows)
            .test_support()
            .into_any_element()
    }
}
