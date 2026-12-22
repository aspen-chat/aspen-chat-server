//! Choosing one member of a community by typing their name (`MemberPicker.tsx`), from whom a
//! [`MemberSearch`] finds. Emptying the field chooses no one, as does the option a picker that
//! narrows something by a member offers while nothing narrows its list
//! ([`MemberPicker::offering_anyone`], `useAnyoneOption`). The list shows while the field has the
//! focus. The field is a combo box: Up and Down move through the open list, its active row the
//! field's active descendant, as the TypeScript client's `ComboBox` has it; Enter chooses the
//! active row, or else the first that what is typed finds, and Escape closes the list.

use super::labelled;
use super::search::{MemberSearch, Offered};
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// How many people the list shows at once; typing more narrows it.
const SHOWN: usize = 8;

/// Told whom the picker now names, or `None` once it names no one.
pub type OnPick = Rc<dyn Fn(Option<UserId>, &mut Window, &mut App)>;

/// A row of the open list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// The option choosing no one ([`MemberPicker::offering_anyone`]).
    Anyone,
    Member(UserId),
}

pub struct MemberPicker {
    sync: Sync,
    label: SharedString,
    /// Members not offered, such as the caller.
    exclude: Vec<UserId>,
    input: Entity<InputState>,
    chosen: Option<UserId>,
    /// Whether the list shows: from the field's focus or an edit until a choice or the blur.
    open: bool,
    /// The row Up and Down have moved to, while the list still offers it; typing and closing the
    /// list forget it.
    active: Option<Entry>,
    /// The name of the option choosing no one, for a picker that narrows something by a member.
    anyone: Option<SharedString>,
    search: Entity<MemberSearch>,
    on_pick: OnPick,
    _events: [Subscription; 2],
}

impl MemberPicker {
    pub fn new(
        sync: Sync,
        community: CommunityId,
        label: SharedString,
        exclude: Vec<UserId>,
        on_pick: OnPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(
            &input,
            window,
            |picker, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    picker.open = true;
                    picker.typed(window, cx);
                }
                InputEvent::Focus => {
                    picker.open = true;
                    cx.notify();
                }
                InputEvent::Blur => picker.close(cx),
                // Enter is taken before the field has it (`render`).
                InputEvent::PressEnter { .. } => {}
            },
        );
        let search = cx.new(|cx| MemberSearch::new(sync.clone(), community, cx));
        let found = cx.observe(&search, |_, _, cx| cx.notify());
        MemberPicker {
            sync,
            label,
            exclude,
            input,
            chosen: None,
            open: false,
            active: None,
            anyone: None,
            search,
            on_pick,
            _events: [events, found],
        }
    }

    /// Offers an option named `label` choosing no one, which the field shows while it names no
    /// one.
    pub fn offering_anyone(
        mut self,
        label: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let label = label.into();
        self.input.update(cx, |input, cx| {
            input.set_placeholder(label.clone(), window, cx)
        });
        self.anyone = Some(label);
        self
    }

    /// The option choosing no one, where the list offers it: while nothing narrows the list.
    fn anyone_offered(&self, cx: &App) -> Option<SharedString> {
        self.anyone
            .clone()
            .filter(|_| !self.typing(cx) || self.query(cx).is_empty())
    }

    /// The rows the list shows of `users`, whom it offers: the option choosing no one first, where
    /// it is offered, and then each of them whose record is held.
    fn entries(&self, users: &[UserId], cx: &App) -> Vec<Entry> {
        let store = self.sync.store();
        self.anyone_offered(cx)
            .map(|_| Entry::Anyone)
            .into_iter()
            .chain(
                users
                    .iter()
                    .copied()
                    .filter(|user| store.user(*user).is_some())
                    .map(Entry::Member),
            )
            .collect()
    }

    /// The active row, where the list still offers it.
    fn active_of(&self, entries: &[Entry]) -> Option<Entry> {
        self.active.filter(|active| entries.contains(active))
    }

    /// Moves the active row one `down` or up, opening the list where it is closed. From no
    /// active row, Down goes to the first and Up to the last; neither goes past the ends.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        self.open = true;
        let entries = self.entries(&self.offered(cx).users, cx);
        let at = self
            .active_of(&entries)
            .and_then(|active| entries.iter().position(|entry| *entry == active));
        let last = entries.len().checked_sub(1);
        let next = match (at, down) {
            (None, true) => last.map(|_| 0),
            (None, false) => last,
            (Some(at), true) => Some((at + 1).min(entries.len() - 1)),
            (Some(at), false) => Some(at.saturating_sub(1)),
        };
        self.active = next.map(|at| entries[at]);
        cx.notify();
    }

    /// Chooses the active row, or else the first that what is typed finds, and does nothing where
    /// the list is closed or neither is there. Says whether it chose.
    fn choose_on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.open {
            return false;
        }
        let entries = self.entries(&self.offered(cx).users, cx);
        let narrowed = self.typing(cx) && !self.query(cx).is_empty();
        let chosen = self
            .active_of(&entries)
            .or_else(|| entries.first().copied().filter(|_| narrowed));
        if let Some(entry) = chosen {
            self.choose(entry, window, cx);
        }
        chosen.is_some()
    }

    fn choose(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        match entry {
            Entry::Anyone => self.choose_anyone(window, cx),
            Entry::Member(user) => self.pick(user, window, cx),
        }
    }

    fn choose_anyone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.take().is_some() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            (self.on_pick)(None, window, cx);
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.active = None;
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    /// The name the field shows for `user`.
    fn name_of(&self, user: UserId) -> String {
        self.sync
            .store()
            .user(user)
            .map(|user| shown_name(user).to_owned())
            .unwrap_or_default()
    }

    /// Whether the list is narrowed by what is typed: not while the field shows whom it names.
    fn typing(&self, cx: &App) -> bool {
        self.chosen
            .is_none_or(|chosen| self.query(cx) != self.name_of(chosen))
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.query(cx);
        if text.is_empty() && self.chosen.take().is_some() {
            (self.on_pick)(None, window, cx);
        }
        // While the field shows whom it names, nothing is searched for.
        let sought = if self.typing(cx) { text } else { String::new() };
        self.active = None;
        self.search
            .update(cx, |search, cx| search.typed(&sought, cx));
        cx.notify();
    }

    fn pick(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_of(user);
        let changed = self.chosen.replace(user) != Some(user);
        self.input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        // Choosing again whom the field already shows tells the caller nothing.
        if changed {
            (self.on_pick)(Some(user), window, cx);
        }
        self.close(cx);
    }

    /// Whom the list offers, the caller and others excluded left out.
    fn offered(&self, cx: &App) -> Offered {
        // While the field shows whom it names, the list is not narrowed by that name.
        let sought = if self.typing(cx) {
            self.query(cx)
        } else {
            String::new()
        };
        let mut offered = self.search.read(cx).offered(&sought);
        offered.users = offered
            .users
            .into_iter()
            .filter(|user| !self.exclude.contains(user))
            .take(SHOWN)
            .collect();
        offered
    }
}

impl MemberPicker {
    /// A row of the list: `name`, with `detail` after it, which a press chooses. The `active` row
    /// is the field's active descendant, which a screen reader says as Up and Down reach it, and
    /// the one selected, as WAI-ARIA's combo box pattern has it: a screen reader takes a combo
    /// box's selected option for where its focus is, so the option chosen before, which the field
    /// shows, is not selected too.
    fn option(
        &self,
        id: impl Into<ElementId>,
        entry: Entry,
        name: SharedString,
        detail: Option<String>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (theme, accent) = (cx.theme(), cx.tokens().accent);
        let chosen = match entry {
            Entry::Anyone => self.chosen.is_none(),
            Entry::Member(user) => self.chosen == Some(user),
        };
        let focus = self.input.read(cx).focus_handle(cx);
        h_flex()
            .id(id)
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(active)
            .when(active, |row| {
                row.aria_active_descendant_of(&focus).bg(theme.accent)
            })
            // As the TypeScript client's `optionClass` marks the option chosen.
            .when(chosen, |row| {
                row.font_weight(FontWeight::MEDIUM).text_color(accent)
            })
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .hover(|row| row.bg(theme.accent))
            // Chosen as the button goes down, before the field's blur closes the list.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |picker, _, window, cx| picker.choose(entry, window, cx)),
            )
            .child(div().truncate().child(name))
            .children(detail.map(|detail| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(detail)
            }))
            .test_support()
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Offered {
            users,
            searching,
            error,
        } = self.offered(cx);
        let entries = self.entries(&users, cx);
        let active = self.active_of(&entries);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(entries.len());
        for (at, entry) in entries.iter().copied().enumerate() {
            let (id, name, detail) = match entry {
                Entry::Anyone => (
                    ElementId::from("member-anyone"),
                    self.anyone.clone().unwrap_or_default(),
                    None,
                ),
                Entry::Member(user) => {
                    let Some((name, handle)) = self
                        .sync
                        .store()
                        .user(user)
                        .map(|held| (shown_name(held).to_owned(), handle_of(held)))
                    else {
                        continue;
                    };
                    (("member-option", at).into(), name.into(), Some(handle))
                }
            };
            rows.push(self.option(id, entry, name, detail, active == Some(entry), cx));
        }
        let theme = cx.theme();
        let empty = users.is_empty().then(|| match (error, searching) {
            (None, true) => waiting::rows(
                "member-options-loading",
                tr::loading(),
                3,
                waiting::SMALL_PICTURE,
            )
            .into_any_element(),
            (error, _) => div()
                .px_2()
                .py_1()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(error.unwrap_or_else(tr::members::none_found))
                .into_any_element(),
        });
        v_flex()
            .id("member-options")
            .role(Role::ListBox)
            .aria_label(self.label.clone())
            .max_h(rems(18.))
            .overflow_y_scroll()
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .p_1()
            .children(rows)
            .children(empty)
            .into_any_element()
    }
}

impl Render for MemberPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_1()
            // Taken before the field has them: its Enter and Escape are the form's, one sending it
            // and the other leaving it, and its Up and Down move the caret.
            .capture_action(cx.listener(|picker, _: &Enter, window, cx| {
                if picker.choose_on_enter(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|picker, _: &Escape, _, cx| {
                if picker.open {
                    cx.stop_propagation();
                    picker.close(cx);
                }
            }))
            .capture_action(cx.listener(|picker, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                picker.step(true, cx);
            }))
            .capture_action(cx.listener(|picker, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                picker.step(false, cx);
            }))
            .child(labelled(
                self.label.clone(),
                div()
                    // A press on a field that has the focus already opens the list again.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|picker, _, _, cx| {
                            picker.open = true;
                            cx.notify();
                        }),
                    )
                    .child(
                        Input::new(&self.input)
                            .role(Role::EditableComboBox)
                            .expanded(self.open)
                            .aria_label(self.label.clone())
                            .suffix(Icon::CaretDown.sized(14.).text_color(cx.tokens().ink_muted)),
                    ),
            ))
            .children(self.open.then(|| self.list(cx)))
    }
}
