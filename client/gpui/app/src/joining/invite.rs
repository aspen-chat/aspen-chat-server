//! What an invite link of the home opens (`InviteScreen`): the community it is for, and joining
//! it, or opening it for someone already in it. A registration link opened while signed in
//! (`RegisterLanding`) comes here too: a dual invite goes on to its community invite, and a plain
//! one, or one that no longer works, goes home.

use super::bootstrapped;
use crate::avatar::{AvatarSize, avatar};
use crate::failure::failure_text;
use crate::navigate::Navigate;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::ProblemCode;
use aspen_client_core::i18n::tr;
use aspen_client_core::route::Destination;
use aspen_client_core::sync::{InviteLookup, Sync};
use aspen_wire::CommunityId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, v_flex};
use gpui_kit::*;

enum Lookup {
    /// A registration link's community invite being read.
    Opening,
    Loading,
    Failed(String),
    Found(Box<InviteLookup>),
}

pub struct InviteScreen {
    sync: Sync,
    navigate: Navigate,
    /// [`Self::navigate`], in this screen's place.
    in_place: Navigate,
    code: String,
    lookup: Lookup,
    joining: bool,
    join_error: Option<String>,
    _read: Task<()>,
}

impl InviteScreen {
    /// The screen of the home's invite `code`.
    pub fn new(
        sync: Sync,
        navigate: Navigate,
        in_place: Navigate,
        code: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let read = Self::look_up(sync.clone(), code.clone(), cx);
        InviteScreen {
            sync,
            navigate,
            in_place,
            code,
            lookup: Lookup::Loading,
            joining: false,
            join_error: None,
            _read: read,
        }
    }

    /// The screen of the community invite the registration invite `code` carries, or home when
    /// it carries none or no longer works.
    pub fn registration(
        sync: Sync,
        navigate: Navigate,
        in_place: Navigate,
        code: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let carried = sync.clone();
        let read = cx.spawn_in(window, async move |screen, cx| {
            let invite = carried.registration_community_invite(&code).await;
            let _ = screen.update_in(cx, |screen, window, cx| match invite {
                Ok(Some(invite)) => {
                    screen.code = invite.clone();
                    screen.lookup = Lookup::Loading;
                    screen._read = Self::look_up(screen.sync.clone(), invite, cx);
                    cx.notify();
                }
                Ok(None) => (screen.in_place)(Destination::Home, window, cx),
                Err(error) => {
                    log::warn!("reading a registration invite failed: {error}");
                    (screen.in_place)(Destination::Home, window, cx);
                }
            });
        });
        InviteScreen {
            sync,
            navigate,
            in_place,
            code: String::new(),
            lookup: Lookup::Opening,
            joining: false,
            join_error: None,
            _read: read,
        }
    }

    fn look_up(sync: Sync, code: String, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |screen, cx| {
            let found = sync.lookup_invite(&code).await;
            let _ = screen.update(cx, |screen, cx| {
                screen.lookup = match found {
                    Ok(found) => Lookup::Found(Box::new(found)),
                    Err(error) if error.is(ProblemCode::NotFound) => {
                        Lookup::Failed(tr::invite_not_found())
                    }
                    Err(error) => {
                        Lookup::Failed(failure_text(&error, screen.sync.client().base_url()))
                    }
                };
                cx.notify();
            });
        })
    }

    fn join(&mut self, community: CommunityId, window: &mut Window, cx: &mut Context<Self>) {
        if self.joining {
            return;
        }
        self.joining = true;
        self.join_error = None;
        let (sync, code) = (self.sync.clone(), self.code.clone());
        cx.spawn_in(window, async move |screen, cx| {
            let joined = sync.join_community(community, &code).await;
            let _ = screen.update_in(cx, |screen, window, cx| {
                screen.joining = false;
                match joined {
                    // To the channel it opens at, where their join message is, on every screen.
                    Ok(()) => {
                        let landing = crate::home::landing(&screen.sync.store(), community);
                        let to = match landing {
                            Some(channel) => Destination::Channel {
                                community: Some(community),
                                channel,
                                message: None,
                                thread: None,
                            },
                            None => Destination::Community(community),
                        };
                        (screen.in_place)(to, window, cx)
                    }
                    Err(error) => {
                        screen.join_error =
                            Some(failure_text(&error, screen.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn loading(label: String) -> impl IntoElement {
        v_flex()
            .id("invite-loading")
            .test_support()
            .role(Role::Status)
            .aria_label(label)
            .aria_busy(true)
            .w_full()
            .items_center()
            .gap_4()
            .child(waiting::skeleton().size(px(48.)).rounded_full())
            .child(waiting::skeleton().w(px(192.)).h(px(24.)))
            .child(waiting::skeleton().w(px(144.)).h(px(16.)))
            .child(waiting::skeleton().w_full().h(px(40.)))
    }

    fn found(&self, found: &InviteLookup, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tokens = cx.tokens();
        let community = &found.community;
        // Whether the caller is in it is the store's to say, so joining elsewhere meanwhile, or
        // being removed, shows here at once.
        let member = self.sync.store().is_member(community.id);
        let heading = if member {
            tr::already_member(&community.name)
        } else if found.expired {
            tr::invite_expired_heading()
        } else {
            tr::invited_to(&community.name)
        };
        let id = community.id;
        let mut shown = vec![
            avatar(
                &community.name,
                community.icon,
                AvatarSize::Lg,
                &self.sync,
                cx,
            )
            .into_any_element(),
            div()
                .id("invite-heading")
                .test_support()
                .role(Role::Heading)
                .aria_label(heading.clone())
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading)
                .into_any_element(),
        ];
        if found.expired && !member {
            shown.push(
                div()
                    .text_color(tokens.ink_muted)
                    .child(tr::invite_expired_hint())
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.join_error {
            shown.push(
                div()
                    .id("invite-join-failed")
                    .role(Role::Alert)
                    .w_full()
                    .rounded_md()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .bg(tokens.danger_soft)
                    .text_color(tokens.danger)
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if member {
            shown.push(
                Button::new("invite-open")
                    .primary()
                    .large()
                    .w_full()
                    .label(tr::open_community())
                    .on_click(cx.listener(move |screen, _, window, cx| {
                        (screen.navigate)(Destination::Community(id), window, cx)
                    }))
                    .into_any_element(),
            );
        } else if !found.expired {
            shown.push(
                Button::new("invite-join")
                    .primary()
                    .large()
                    .w_full()
                    .label(if self.joining {
                        tr::joining()
                    } else {
                        tr::join()
                    })
                    .disabled(self.joining)
                    .on_click(cx.listener(move |screen, _, window, cx| screen.join(id, window, cx)))
                    .into_any_element(),
            );
        }
        shown
    }
}

impl Render for InviteScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        // Whether the caller is in the community needs what they hold, so the screen waits for
        // it.
        let held = bootstrapped(&self.sync);
        let body: Vec<AnyElement> = match &self.lookup {
            Lookup::Opening => vec![Self::loading(tr::qr::opening_invite()).into_any_element()],
            Lookup::Loading => vec![Self::loading(tr::looking_up_invite()).into_any_element()],
            Lookup::Found(_) if !held => {
                vec![Self::loading(tr::looking_up_invite()).into_any_element()]
            }
            Lookup::Failed(text) => vec![
                div()
                    .id("invite-heading")
                    .test_support()
                    .role(Role::Heading)
                    .aria_label(tr::invite_unusable_heading())
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::invite_unusable_heading())
                    .into_any_element(),
                div()
                    .id("invite-unusable")
                    .test_support()
                    .role(Role::Paragraph)
                    .aria_label(text.clone())
                    .text_color(tokens.ink_muted)
                    .child(text.clone())
                    .into_any_element(),
            ],
            Lookup::Found(found) => {
                let found = found.clone();
                self.found(&found, cx)
            }
        };
        v_flex()
            .id("invite-screen")
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(384.))
                    .items_center()
                    .gap_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(tokens.line)
                    .bg(tokens.surface_raised)
                    .p_6()
                    .text_center()
                    .children(body),
            )
    }
}
