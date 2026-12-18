//! Choosing one member of a community by typing their name (`MemberPicker.tsx`), from whom a
//! [`MemberSearch`] finds. Emptying the field chooses no one, as does the option a picker that
//! narrows something by a member offers while someone is chosen ([`MemberPicker::offering_anyone`],
//! `useAnyoneOption`).

use super::labelled;
use super::search::{MemberSearch, Offered};
use crate::waiting;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// How many people the list shows at once; typing more narrows it.
const SHOWN: usize = 8;

/// Told whom the picker now names, or `None` once it names no one.
pub type OnPick = Rc<dyn Fn(Option<UserId>, &mut Window, &mut App)>;

pub struct MemberPicker {
    sync: Sync,
    label: SharedString,
    /// Members not offered, such as the caller.
    exclude: Vec<UserId>,
    input: Entity<InputState>,
    chosen: Option<UserId>,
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
            |picker, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    picker.typed(window, cx);
                }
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
            anyone: None,
            search,
            on_pick,
            _events: [events, found],
        }
    }

    /// Offers an option named `label` choosing no one while someone is chosen.
    pub fn offering_anyone(mut self, label: impl Into<SharedString>) -> Self {
        self.anyone = Some(label.into());
        self
    }

    fn choose_anyone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.take().is_some() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            (self.on_pick)(None, window, cx);
        }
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
        self.search
            .update(cx, |search, cx| search.typed(&sought, cx));
        cx.notify();
    }

    fn pick(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_of(user);
        self.chosen = Some(user);
        self.input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        (self.on_pick)(Some(user), window, cx);
        cx.notify();
    }

    /// Whom the list offers, the caller and others excluded left out.
    fn offered(&self, cx: &App) -> Offered {
        let mut offered = self.search.read(cx).offered(&self.query(cx));
        offered.users = offered
            .users
            .into_iter()
            .filter(|user| !self.exclude.contains(user))
            .take(SHOWN)
            .collect();
        offered
    }
}

impl Render for MemberPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let typing = self.typing(cx);
        let anyone =
            self.anyone
                .clone()
                .filter(|_| !typing && self.chosen.is_some())
                .map(|label| {
                    v_flex()
                        .id("member-options")
                        .role(Role::ListBox)
                        .aria_label(self.label.clone())
                        .border_1()
                        .border_color(theme.border)
                        .rounded_md()
                        .p_1()
                        .child(
                            h_flex()
                                .id("member-anyone")
                                .role(Role::ListBoxOption)
                                .aria_label(label.clone())
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|row| row.bg(theme.accent))
                                .on_click(cx.listener(|picker, _, window, cx| {
                                    picker.choose_anyone(window, cx)
                                }))
                                .child(div().truncate().child(label))
                                .test_support(),
                        )
                });
        let list = typing.then(|| {
            let Offered {
                users,
                searching,
                error,
            } = self.offered(cx);
            let store = self.sync.store();
            let rows: Vec<AnyElement> = users
                .iter()
                .enumerate()
                .filter_map(|(at, user)| {
                    let held = store.user(*user)?;
                    let (name, handle) = (shown_name(held).to_owned(), handle_of(held));
                    let user = *user;
                    Some(
                        h_flex()
                            .id(("member-option", at))
                            .role(Role::ListBoxOption)
                            .aria_label(name.clone())
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|row| row.bg(theme.accent))
                            .on_click(cx.listener(move |picker, _, window, cx| {
                                picker.pick(user, window, cx)
                            }))
                            .child(div().truncate().child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(handle),
                            )
                            .test_support()
                            .into_any_element(),
                    )
                })
                .collect();
            let empty = rows.is_empty().then(|| {
                let said = match (&error, searching) {
                    (Some(error), _) => error.clone(),
                    (None, true) => {
                        let (id, picture) = ("member-options-loading", waiting::SMALL_PICTURE);
                        return waiting::rows(id, tr::loading(), 3, picture).into_any_element();
                    }
                    (None, false) => tr::members::none_found(),
                };
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(said)
                    .into_any_element()
            });
            v_flex()
                .id("member-options")
                .role(Role::ListBox)
                .aria_label(self.label.clone())
                .max_h(rems(14.))
                .overflow_y_scroll()
                .border_1()
                .border_color(theme.border)
                .rounded_md()
                .p_1()
                .children(rows)
                .children(empty)
        });
        v_flex()
            .gap_1()
            .child(labelled(
                self.label.clone(),
                Input::new(&self.input).aria_label(self.label.clone()),
            ))
            .children(list)
            .children(anyone)
    }
}
