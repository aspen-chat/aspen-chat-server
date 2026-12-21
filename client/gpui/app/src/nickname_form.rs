//! The caller's own nickname in a community (`NicknameForm` in `ProfileCard.tsx`): a field to
//! choose one, with Save nickname, and a way to clear the one they have, which needs nothing.
//! Someone who may not choose one and has none is shown nothing. Their own profile card opened
//! in the community holds it, and so does the community's Overview.

use crate::failure::failure_text;
use crate::layout::BesideLarge as _;
use crate::manage::{failed, hint, labelled};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::sync::Sync;
use aspen_wire::CommunityId;
use aspen_wire::permissions::Permissions;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub struct NicknameForm {
    sync: Sync,
    community: CommunityId,
    field: Entity<InputState>,
    /// The nickname the field was last filled from, so it follows one changed elsewhere.
    shown: Option<Option<String>>,
    pending: bool,
    error: Option<String>,
    _typed: Subscription,
}

impl NicknameForm {
    pub fn new(
        sync: Sync,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe_in(&field, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.save(window, cx),
                // What was refused is being corrected: the refusal no longer applies.
                InputEvent::Change => form.error = None,
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        let mut form = NicknameForm {
            sync,
            community,
            field,
            shown: None,
            pending: false,
            error: None,
            _typed: typed,
        };
        form.follow(window, cx);
        form
    }

    /// Fills the field from the nickname held when it changed since it was last filled: by
    /// another device, or a moderator.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.held();
        if self.shown.as_ref() == Some(&held) {
            return;
        }
        self.shown = Some(held.clone());
        let placeholder = {
            let store = self.sync.store();
            store
                .my_user_id()
                .and_then(|me| store.user(me))
                .map(|me| shown_name(me).to_owned())
                .unwrap_or_default()
        };
        self.field.update(cx, |field, cx| {
            field.set_value(held.unwrap_or_default(), window, cx);
            field.set_placeholder(placeholder, window, cx);
        });
    }

    fn held(&self) -> Option<String> {
        let store = self.sync.store();
        let me = store.my_user_id()?;
        store.nickname(self.community, me).map(str::to_owned)
    }

    fn typed(&self, cx: &App) -> String {
        self.field.read(cx).value().trim().to_owned()
    }

    /// Whether a nickname is typed and not yet saved.
    pub fn unsaved(&self, cx: &App) -> bool {
        self.typed(cx) != self.held().unwrap_or_default()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        if typed.is_empty() || Some(&typed) == self.held().as_ref() {
            return;
        }
        self.write(Some(typed), window, cx);
    }

    fn write(&mut self, nickname: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let said = match nickname {
            None => tr::profile::nickname_cleared(),
            Some(_) => tr::profile::nickname_saved(),
        };
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |form, cx| {
            let done = sync.set_nickname(community, nickname).await;
            let _ = form.update_in(cx, |form, window, cx| {
                form.pending = false;
                match done {
                    Ok(()) => window.push_notification(said, cx),
                    Err(error) => {
                        let origin = form.sync.client().base_url().to_owned();
                        form.error = Some(failure_text(&error, &origin));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether there is anything to show: the caller may choose a nickname, or has one.
    pub fn shown(&self) -> bool {
        self.held().is_some()
            || self
                .sync
                .store()
                .access(self.community)
                .is_some_and(|access| access.has(Permissions::CHANGE_NICKNAME))
    }
}

impl Render for NicknameForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(window, cx);
        let held = self.held();
        let (may_change, community_name) = {
            let store = self.sync.store();
            let may_change = store
                .access(self.community)
                .is_some_and(|access| access.has(Permissions::CHANGE_NICKNAME));
            let community_name = store
                .community(self.community)
                .map(|community| community.name.clone())
                .unwrap_or_default();
            (may_change, community_name)
        };
        if !may_change && held.is_none() {
            return div().into_any_element();
        }
        let typed = self.typed(cx);
        let pending = self.pending;
        v_flex()
            .gap_2()
            .child(labelled(
                tr::profile::nickname_in(&community_name).into(),
                Input::new(&self.field)
                    .aria_label(tr::profile::nickname_in(&community_name))
                    .disabled(!may_change),
            ))
            .child(hint(
                if may_change {
                    tr::profile::nickname_hint()
                } else {
                    tr::profile::nickname_locked()
                },
                cx,
            ))
            .children(failed("nickname-failed", self.error.clone(), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(may_change, |row| {
                        row.child(
                            Button::new("save-nickname")
                                .primary()
                                .large()
                                .label(tr::profile::save_nickname())
                                .disabled(
                                    pending || typed.is_empty() || Some(&typed) == held.as_ref(),
                                )
                                .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                        )
                    })
                    .when(held.is_some(), |row| {
                        row.child(
                            Button::new("clear-my-nickname")
                                .outline()
                                .beside_large()
                                .label(tr::profile::clear_my_nickname())
                                .disabled(pending)
                                .on_click(
                                    cx.listener(|form, _, window, cx| form.write(None, window, cx)),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}
