//! Choosing one member of a community by typing their name (`MemberPicker.tsx`,
//! `memberSearch.ts`): the member sample until something is typed, then, for those who may
//! search ([`may_search_members`]), a search of every member once typing pauses; everyone else
//! narrows the sample, which in a small community is everyone. Emptying the field chooses no one.

use super::labelled;
use crate::failure::failure_text;
use aspen_client_core::community_settings::may_search_members;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// How long typing pauses before a search is sent.
const SEARCH_DELAY: Duration = Duration::from_millis(300);

/// How many people the list shows at once; typing more narrows it.
const SHOWN: usize = 8;

/// Told whom the picker now names, or `None` once it names no one.
pub type OnPick = Rc<dyn Fn(Option<UserId>, &mut Window, &mut App)>;

pub struct MemberPicker {
    sync: Sync,
    community: CommunityId,
    label: SharedString,
    /// Members not offered, such as the caller.
    exclude: Vec<UserId>,
    input: Entity<InputState>,
    chosen: Option<UserId>,
    /// What the server found, and for which text.
    found: Option<(String, Vec<UserId>)>,
    error: Option<(String, String)>,
    on_pick: OnPick,
    searching: Option<Task<()>>,
    _sample: Task<()>,
    _events: Subscription,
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
        let loader = sync.clone();
        let sample = cx.spawn(async move |_, _| {
            if loader.store().member_ids(community).len() <= 1 {
                // The list shows what the store holds; a failure leaves the search to the server.
                let _ = loader.load_member_sample(community).await;
            }
        });
        MemberPicker {
            sync,
            community,
            label,
            exclude,
            input,
            chosen: None,
            found: None,
            error: None,
            on_pick,
            searching: None,
            _sample: sample,
            _events: events,
        }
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

    fn may_search(&self) -> bool {
        may_search_members(self.sync.store().access(self.community).as_ref())
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.query(cx);
        if text.is_empty() && self.chosen.take().is_some() {
            (self.on_pick)(None, window, cx);
        }
        self.searching = None;
        if self.typing(cx) && !text.is_empty() && self.may_search() {
            let (sync, community) = (self.sync.clone(), self.community);
            self.searching = Some(cx.spawn(async move |picker, cx| {
                cx.background_executor().timer(SEARCH_DELAY).await;
                let found = sync.search_members(community, &text).await;
                let _ = picker.update(cx, |picker, cx| {
                    match found {
                        Ok(users) => {
                            picker.found = Some((text, users.into_iter().map(|u| u.id).collect()));
                            picker.error = None;
                        }
                        Err(error) => {
                            let message = failure_text(&error, picker.sync.client().base_url());
                            picker.error = Some((text, message));
                        }
                    }
                    cx.notify();
                });
            }));
        }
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

    /// Whom the list offers, and whether a search for what is typed is still on its way.
    fn offered(&self, cx: &App) -> (Vec<UserId>, bool) {
        let text = self.query(cx);
        let store = self.sync.store();
        let held: Vec<UserId> = if text.is_empty() || !self.may_search() {
            let lower = text.to_lowercase();
            store
                .members(self.community)
                .into_iter()
                .filter(|user| {
                    lower.is_empty()
                        || shown_name(user).to_lowercase().contains(&lower)
                        || user.name.to_lowercase().contains(&lower)
                })
                .map(|user| user.id)
                .collect()
        } else {
            match &self.found {
                // Someone found who has since left drops out with their membership's event.
                Some((found, users)) if *found == text => users
                    .iter()
                    .copied()
                    .filter(|user| store.member_roles(self.community, *user).is_some())
                    .collect(),
                _ => {
                    let failed = self.error.as_ref().is_some_and(|(at, _)| *at == text);
                    return (Vec::new(), !failed);
                }
            }
        };
        let held = held
            .into_iter()
            .filter(|user| !self.exclude.contains(user))
            .take(SHOWN)
            .collect();
        (held, false)
    }
}

impl Render for MemberPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let typing = self.typing(cx);
        let text = self.query(cx);
        let error = self
            .error
            .as_ref()
            .filter(|(at, _)| *at == text)
            .map(|(_, message)| message.clone());
        let list = typing.then(|| {
            let (offered, searching) = self.offered(cx);
            let store = self.sync.store();
            let rows: Vec<AnyElement> = offered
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
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(match (&error, searching) {
                        (Some(error), _) => error.clone(),
                        (None, true) => tr::loading(),
                        (None, false) => tr::members::none_found(),
                    })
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
    }
}
