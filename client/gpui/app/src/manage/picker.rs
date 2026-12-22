//! Choosing one member of a community by typing their name (`MemberPicker.tsx`), from whom a
//! [`MemberSearch`] finds. Emptying the field chooses no one, as does the option a picker that
//! narrows something by a member offers while nothing narrows its list
//! ([`MemberPicker::offering_anyone`], `useAnyoneOption`). The list shows while the field has the
//! focus; Enter chooses the first that what is typed finds, and Escape closes it.

use super::labelled;
use super::search::{MemberSearch, Offered};
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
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
    /// Whether the list shows: from the field's focus or an edit until a choice or the blur.
    open: bool,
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
                InputEvent::Blur => {
                    picker.open = false;
                    cx.notify();
                }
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

    /// Chooses the first that what is typed finds, or does nothing where nothing narrows the list
    /// or it finds no one. Says whether it chose.
    fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.open || !self.typing(cx) || self.query(cx).is_empty() {
            return false;
        }
        let first = self.offered(cx).users.first().copied();
        if let Some(first) = first {
            self.pick(first, window, cx);
        }
        first.is_some()
    }

    fn choose_anyone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.take().is_some() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            (self.on_pick)(None, window, cx);
        }
        self.open = false;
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
        let changed = self.chosen.replace(user) != Some(user);
        self.input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        // Choosing again whom the field already shows tells the caller nothing.
        if changed {
            (self.on_pick)(Some(user), window, cx);
        }
        self.open = false;
        cx.notify();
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
    /// A row of the list: `name`, with `detail` after it, which `choose` chooses.
    fn option(
        &self,
        id: impl Into<ElementId>,
        name: SharedString,
        detail: Option<String>,
        chosen: bool,
        choose: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .id(id)
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(chosen)
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(theme.accent))
            // Chosen as the button goes down, before the field's blur closes the list.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |picker, _, window, cx| choose(picker, window, cx)),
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
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(label) = self.anyone_offered(cx) {
            rows.push(self.option(
                "member-anyone",
                label,
                None,
                self.chosen.is_none(),
                Self::choose_anyone,
                cx,
            ));
        }
        for (at, user) in users.iter().copied().enumerate() {
            let Some((name, handle)) = self
                .sync
                .store()
                .user(user)
                .map(|held| (shown_name(held).to_owned(), handle_of(held)))
            else {
                continue;
            };
            rows.push(self.option(
                ("member-option", at),
                name.into(),
                Some(handle),
                self.chosen == Some(user),
                move |picker, window, cx| picker.pick(user, window, cx),
                cx,
            ));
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
            // Taken before the field has them, whose Enter and Escape are the form's: one sends it
            // and the other leaves it.
            .capture_action(cx.listener(|picker, _: &Enter, window, cx| {
                if picker.pick_first(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|picker, _: &Escape, _, cx| {
                if std::mem::take(&mut picker.open) {
                    cx.stop_propagation();
                    cx.notify();
                }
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
                            .aria_label(self.label.clone())
                            .suffix(Icon::CaretDown.sized(14.).text_color(cx.tokens().ink_muted)),
                    ),
            ))
            .children(self.open.then(|| self.list(cx)))
    }
}
