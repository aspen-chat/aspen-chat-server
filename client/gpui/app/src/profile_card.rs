//! Someone's profile as a card (`ProfileCard.tsx`), opened from whatever names them: a message's
//! author, a member's row, a reaction's reactors, a DM's header, and a notice's name. Who they
//! are, their pronouns, what they are up to, the email address they chose to show, and their
//! bio, with ways to message, block, and report them when they are someone else. Opened within a
//! community it calls them by their nickname there, if they chose one, with their display name
//! beneath; shows the roles they hold there, with ways to give and take them for those who may;
//! lets the caller choose their own nickname on their own card; and offers clearing someone
//! else's nickname and banning them to those who may, and reporting the nickname to anyone.
//! What it offers is [`CardReach`]'s: the system account's card offers none of it.
//!
//! It opens below what was pressed, at its start, or above where there is no room below
//! (`ProfilePopover`'s "bottom start"), as a dialog shown beside it (`Dialog::beside`), so it
//! keeps the focus and opens the same way from inside another dialog.

use crate::avatar::{AvatarSize, avatar};
use crate::dialogs::Enter;
use crate::failure::failure_text;
use crate::home::Home;
use crate::icons::Icon;
use crate::manage::bans::open_ban;
use crate::manage::colors::{name_color, role_color};
use crate::manage::report::{ReportTarget, open_report};
use crate::manage::{failed, hint, labelled};
use crate::named_menu::{NamedContextMenu as _, NamedDropdownMenu as _};
use crate::presence;
use crate::theme::ActiveTokens as _;
use aspen_client_core::community_settings::{BanChoice, assignable_roles, member_moderation};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::net::Error;
use aspen_client_core::presence::status_name;
use aspen_client_core::profile::{CardFacts, CardReach, status_line};
use aspen_client_core::safe_url::mailto_url;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId, IconId, RoleId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

/// Where a card was opened: the community it names people as they are known in, and the channel
/// it was opened in, inside which a DM's other person is not offered a way to message them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    pub community: Option<CommunityId>,
    pub channel: Option<ChannelId>,
}

/// Each window's signed-in screen, which a card's Message shows the DM it opens in, and its
/// device's `Io`, which a ban's dialog reads the clock through. A window holds one signed-in
/// screen at a time; a card in a window without one opens the DM and shows nothing more, and
/// offers no ban.
#[derive(Default)]
pub struct Reach(HashMap<WindowId, (WeakEntity<Home>, Io)>);

impl Global for Reach {}

impl Reach {
    pub fn register(home: WeakEntity<Home>, io: &Io, window: &Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        let reach = cx.default_global::<Reach>();
        reach.0.retain(|_, (home, _)| home.upgrade().is_some());
        reach.0.insert(id, (home, io.clone()));
    }

    pub(crate) fn of(window: &Window, cx: &App) -> Option<(WeakEntity<Home>, Io)> {
        cx.try_global::<Reach>()?
            .0
            .get(&window.window_handle().window_id())
            .cloned()
    }
}

/// Opens `user`'s card, as it reads where it was opened (`place`).
/// Shows `user`'s card as known at `place`, beside `at` (see [`at_click`] and [`at_pointer`]).
pub fn open(
    sync: &Sync,
    user: UserId,
    place: Place,
    at: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if sync.store().user(user).is_none() {
        sync.ensure_user(user);
    }
    let io = Reach::of(window, cx).map(|(_, io)| io);
    let card = cx.new(|cx| ProfileCard::new(sync.clone(), io, user, place, window, cx));
    let sync = sync.clone();
    let form = card.clone();
    // The nickname field saves on Enter.
    let enter = Enter::InFields;
    crate::unsaved::open(&form, enter, window, cx, move |dialog, _, _| {
        let name = called(&sync, user, place.community).unwrap_or_else(tr::unknown_user);
        dialog
            .w(px(360.))
            .beside(at)
            .entrance(DialogEntrance::FadeSlide)
            .title(tr::profile::card_label(&name))
            .child(card.clone())
    });
}

/// Where a card opened by `event` shows: beside the control pressed from the keyboard, else at
/// the pointer.
pub fn at_click(event: &ClickEvent) -> Bounds<Pixels> {
    match event {
        ClickEvent::Keyboard(event) => event.bounds,
        ClickEvent::Mouse(_) | ClickEvent::Touch(_) => {
            Bounds::new(event.position(), Size::default())
        }
    }
}

/// Where a card opened by a press only the pointer can make (a tag in a message's text) shows:
/// at the pointer.
pub fn at_pointer(window: &Window) -> Bounds<Pixels> {
    Bounds::new(window.mouse_position(), Size::default())
}

/// What `user` is called where the card was opened: their nickname in its community, else
/// their display name or username; `None` while their record is not held.
fn called(sync: &Sync, user: UserId, community: Option<CommunityId>) -> Option<String> {
    let store = sync.store();
    let held = store.user(user)?;
    Some(
        community
            .and_then(|community| store.nickname(community, user))
            .map_or_else(|| shown_name(held).to_owned(), str::to_owned),
    )
}

/// A button showing `user`'s card, drawn as their `name` (`PeopleNames` in `DmHeader.tsx`): for
/// names in a line of text, which read as names until pointed at.
pub fn name_button(
    id: impl Into<ElementId>,
    sync: &Sync,
    user: UserId,
    name: String,
    place: Place,
) -> PersonButton {
    let menu = Person {
        sync: sync.clone(),
        user,
        place,
    };
    let sync = sync.clone();
    PersonButton(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(tr::profile::show(&name))
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.underline())
            .on_click(move |event, window, cx| {
                open(&sync, user, place, at_click(event), window, cx)
            })
            .child(name),
        menu,
    )
}

/// A button showing `user`'s card, named for them as `name`, to which the caller adds what it
/// shows: a row of a list of people (`MemberRow` in `MemberList.tsx`).
pub fn row_button(
    id: impl Into<ElementId>,
    sync: &Sync,
    user: UserId,
    name: &str,
    place: Place,
) -> PersonButton {
    let menu = Person {
        sync: sync.clone(),
        user,
        place,
    };
    let sync = sync.clone();
    PersonButton(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(tr::profile::show(name))
            .cursor_pointer()
            .on_click(move |event, window, cx| {
                open(&sync, user, place, at_click(event), window, cx)
            }),
        menu,
    )
}

/// `user`'s picture, a button showing their card, as a message's author is drawn.
pub fn picture_button(
    id: impl Into<ElementId>,
    sync: &Sync,
    user: UserId,
    name: &str,
    icon: Option<IconId>,
    place: Place,
    cx: &App,
) -> PersonButton {
    let picture = avatar(name, icon, AvatarSize::Md, sync, cx);
    let menu = Person {
        sync: sync.clone(),
        user,
        place,
    };
    let sync = sync.clone();
    PersonButton(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(tr::profile::show(name))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .on_click(move |event, window, cx| {
                open(&sync, user, place, at_click(event), window, cx)
            })
            .child(picture),
        menu,
    )
}

/// A name or picture showing a person's card when pressed and their menu (`person_menu`) when
/// right-clicked, styled where it is drawn. It is registered for the drivers' queries as it
/// renders, since that wrapper takes no styles.
#[derive(IntoElement)]
pub struct PersonButton(Stateful<Div>, Person);

/// Whose menu a [`PersonButton`] opens, and where.
struct Person {
    sync: Sync,
    user: UserId,
    place: Place,
}

impl Styled for PersonButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0.style()
    }
}

impl ParentElement for PersonButton {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.0.extend(elements);
    }
}

impl InteractiveElement for PersonButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for PersonButton {}

impl RenderOnce for PersonButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Person { sync, user, place } = self.1;
        self.0.test_support().named_context_menu(
            crate::person_menu::label(&sync, user, place),
            move |popup, window, cx| {
                crate::person_menu::menu(popup, &sync, user, place, window, cx)
            },
        )
    }
}

/// What a part of the card is doing: nothing, waiting on a request, or showing why one failed.
#[derive(Default)]
struct Work {
    pending: bool,
    error: Option<String>,
}

pub struct ProfileCard {
    sync: Sync,
    /// `None` in a window without a signed-in screen, which offers no ban.
    io: Option<Io>,
    user: UserId,
    place: Place,
    /// Block asks once more, saying what it does, before it is done; Unblock does not.
    confirming_block: bool,
    blocking: Work,
    messaging: Work,
    /// Whether the person is a member of the card's community, once a read of their
    /// membership says so, when the community's members held leave them out.
    member: Option<bool>,
    roles: Work,
    /// The caller's own nickname, on their own card in a community.
    nickname: Option<Entity<InputState>>,
    /// The nickname the field was last filled from, so it follows one changed elsewhere.
    nickname_shown: Option<String>,
    naming: Work,
    clearing: Work,
    _events: Vec<Subscription>,
}

/// The caller's own nickname, typed and not yet saved, is what a card holds unsaved.
impl crate::unsaved::Unsaved for ProfileCard {
    fn unsaved(&self, cx: &App) -> bool {
        let (Some(community), Some(field)) = (self.place.community, &self.nickname) else {
            return false;
        };
        let held = self
            .sync
            .store()
            .nickname(community, self.user)
            .unwrap_or_default()
            .to_owned();
        field.read(cx).value().trim() != held
    }
}

impl ProfileCard {
    fn new(
        sync: Sync,
        io: Option<Io>,
        user: UserId,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mine = sync.store().my_user_id() == Some(user);
        let mut events = Vec::new();
        let nickname = (mine && place.community.is_some()).then(|| {
            let field = cx.new(|cx| InputState::new(window, cx));
            events.push(cx.subscribe_in(
                &field,
                window,
                |card, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => card.save_nickname(window, cx),
                        // What was refused is being corrected: the refusal no longer applies.
                        InputEvent::Change => card.naming.error = None,
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                    cx.notify();
                },
            ));
            field
        });
        let mut card = ProfileCard {
            sync,
            io,
            user,
            place,
            confirming_block: false,
            blocking: Work::default(),
            messaging: Work::default(),
            member: None,
            roles: Work::default(),
            nickname,
            nickname_shown: None,
            naming: Work::default(),
            clearing: Work::default(),
            _events: events,
        };
        card.load_member(window, cx);
        // What plugins say about them is read afresh each time a card opens, the read driven by
        // the sync.
        drop(card.sync.load_user_annotations(user));
        card
    }

    /// Runs `work`, keeping `part` of the card told how it goes, and `done` once it succeeded.
    fn run<T: 'static>(
        &mut self,
        part: fn(&mut ProfileCard) -> &mut Work,
        work: impl std::future::Future<Output = Result<T, Error>> + 'static,
        done: impl FnOnce(&mut ProfileCard, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doing = part(self);
        if doing.pending {
            return;
        }
        doing.pending = true;
        doing.error = None;
        cx.spawn_in(window, async move |card, cx| {
            let answer = work.await;
            let _ = card.update_in(cx, |card, window, cx| {
                let origin = card.sync.client().base_url().to_owned();
                part(card).pending = false;
                match answer {
                    Ok(value) => done(card, value, window, cx),
                    Err(error) => part(card).error = Some(failure_text(&error, &origin)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the person's membership when the community's members held leave them out, so the
    /// card can show their roles, or nothing when they are not a member.
    fn load_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(community) = self.place.community else {
            return;
        };
        if self
            .sync
            .store()
            .member_roles(community, self.user)
            .is_some()
        {
            self.member = Some(true);
            return;
        }
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.roles,
            async move { sync.load_member(community, user).await },
            |card, member, _, _| card.member = Some(member),
            window,
            cx,
        );
    }

    fn block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = self.sync.store().blocked(self.user);
        if !blocked && !self.confirming_block {
            self.confirming_block = true;
            cx.notify();
            return;
        }
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.blocking,
            async move { sync.set_blocked(user, !blocked).await },
            |card, (), _, _| card.confirming_block = false,
            window,
            cx,
        );
    }

    /// Opens the caller's DM with the person, making it the first time, and shows it.
    fn message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.messaging,
            async move { sync.open_dm(vec![user]).await },
            |_, dm, window, cx| {
                if let Some((home, _)) = Reach::of(window, cx) {
                    let _ = home.update(cx, |home, cx| home.show_dm(dm.id, window, cx));
                }
                window.close_dialog(cx);
            },
            window,
            cx,
        );
    }

    fn set_role(&mut self, role: RoleId, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(community) = self.place.community else {
            return;
        };
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.roles,
            async move { sync.set_member_role(community, user, role, held).await },
            |_, (), _, _| {},
            window,
            cx,
        );
    }

    fn save_nickname(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(community), Some(field)) = (self.place.community, &self.nickname) else {
            return;
        };
        let typed = field.read(cx).value().trim().to_owned();
        let held = self
            .sync
            .store()
            .nickname(community, self.user)
            .map(str::to_owned);
        if typed.is_empty() || Some(&typed) == held.as_ref() {
            return;
        }
        self.write_nickname(community, Some(typed), window, cx);
    }

    fn write_nickname(
        &mut self,
        community: CommunityId,
        nickname: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let said = match nickname {
            None => tr::profile::nickname_cleared(),
            Some(_) => tr::profile::nickname_saved(),
        };
        let sync = self.sync.clone();
        self.run(
            |card| &mut card.naming,
            async move { sync.set_nickname(community, nickname).await },
            move |_, (), window, cx| window.push_notification(said, cx),
            window,
            cx,
        );
    }

    /// Clears someone else's nickname, for a holder of Manage nicknames ranked above them.
    fn clear_nickname(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(community) = self.place.community else {
            return;
        };
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.clearing,
            async move { sync.clear_nickname(community, user).await },
            |_, (), _, _| {},
            window,
            cx,
        );
    }

    /// The roles the person holds in the card's community, highest first, with ways to give and
    /// take them for those who may; nothing for someone who is not a member.
    fn roles(&self, name: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let community = self.place.community?;
        let tokens = cx.tokens();
        let store = self.sync.store();
        let held = store
            .member_roles(community, self.user)
            .map(<[RoleId]>::to_vec);
        if self.member == Some(false) {
            return None;
        }
        let heading = div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tokens.ink_faint)
            .child(tr::profile::roles());
        let Some(held) = held else {
            // Read once the membership's read answers; until then, what is held stands in.
            return Some(
                v_flex()
                    .gap_1()
                    .child(heading)
                    .child(hint(tr::loading(), cx))
                    .children(failed("card-roles-failed", self.roles.error.clone(), cx))
                    .into_any_element(),
            );
        };
        let roles = store.roles(community);
        let held_community = store.community(community)?;
        let me = store.my_user_id() == Some(self.user);
        let mine = store.access(community);
        let theirs = store.access_of(community, self.user);
        let assignable = assignable_roles(
            mine.as_ref(),
            me,
            held_community,
            self.user,
            theirs.as_ref(),
            &roles,
        );
        let shown: Vec<_> = roles
            .iter()
            .rev()
            .filter(|role| !role.everyone && held.contains(&role.id))
            .map(|role| (role.id, role.name.clone(), role.hue))
            .collect();
        let addable: Vec<(RoleId, String)> = roles
            .iter()
            .rev()
            .filter(|role| assignable.give.contains(&role.id) && !held.contains(&role.id))
            .map(|role| (role.id, role.name.clone()))
            .collect();
        let none = shown.is_empty() && addable.is_empty();
        let pending = self.roles.pending;
        let chips = shown
            .into_iter()
            .enumerate()
            .map(|(at, (role, role_name, hue))| {
                let colour = role_color(&self.sync, hue, cx);
                let removable = assignable.take.contains(&role);
                h_flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(colour.unwrap_or(tokens.line.into()))
                    .text_xs()
                    .child(role_name.clone())
                    .when(removable, |chip| {
                        chip.child(
                            Button::new(("card-take-role", at))
                                .ghost()
                                .xsmall()
                                .icon(KitIcon::new(Icon::X).xsmall())
                                .accessibility_label(tr::profile::remove_role(&role_name, name))
                                .tooltip(tr::profile::remove_role(&role_name, name))
                                .disabled(pending)
                                .on_click(cx.listener(move |card, _, window, cx| {
                                    card.set_role(role, false, window, cx)
                                })),
                        )
                    })
            });
        let view = cx.entity().downgrade();
        let add = (!addable.is_empty()).then(|| {
            Button::new("card-give-role")
                .outline()
                .xsmall()
                .icon(KitIcon::new(Icon::Plus).xsmall())
                .accessibility_label(tr::profile::add_role(name))
                .tooltip(tr::profile::add_role(name))
                .disabled(pending)
                .named_menu(tr::profile::add_role(name), move |menu, _, _| {
                    addable.iter().fold(menu, |menu, (role, role_name)| {
                        let (view, role) = (view.clone(), *role);
                        menu.item(PopupMenuItem::new(role_name.clone()).on_click(
                            move |_, window, cx| {
                                let _ = view.update(cx, |card: &mut ProfileCard, cx| {
                                    card.set_role(role, true, window, cx)
                                });
                            },
                        ))
                    })
                })
        });
        Some(
            v_flex()
                .id("card-roles")
                .role(Role::Group)
                .aria_label(tr::profile::roles())
                .gap_1()
                .child(heading)
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(chips)
                        .when(none, |row| row.child(hint(tr::profile::no_roles(), cx)))
                        .children(add),
                )
                .children(failed("card-roles-failed", self.roles.error.clone(), cx))
                .into_any_element(),
        )
    }

    /// The caller's own nickname in the card's community: a field to choose one, with Save
    /// nickname, and a way to clear the one they have, which needs nothing. Someone who may not
    /// choose one and has none is shown nothing.
    fn nickname_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let community = self.place.community?;
        let field = self.nickname.clone()?;
        let (held, may_change, community_name, display) = {
            let store = self.sync.store();
            let held = store.nickname(community, self.user).map(str::to_owned);
            let may_change = store
                .access(community)
                .is_some_and(|access| access.has(Permissions::CHANGE_NICKNAME));
            let community_name = store
                .community(community)
                .map(|community| community.name.clone())
                .unwrap_or_default();
            let display = store
                .user(self.user)
                .map(|me| shown_name(me).to_owned())
                .unwrap_or_default();
            (held, may_change, community_name, display)
        };
        // The field follows the nickname when it changes elsewhere: another device, or a
        // moderator.
        if self.nickname_shown != held {
            self.nickname_shown = held.clone();
            let value = held.clone().unwrap_or_default();
            field.update(cx, |field, cx| {
                field.set_value(value, window, cx);
                field.set_placeholder(display.clone(), window, cx);
            });
        }
        if !may_change && held.is_none() {
            return None;
        }
        let typed = field.read(cx).value().trim().to_owned();
        let pending = self.naming.pending;
        Some(
            v_flex()
                .gap_2()
                .child(labelled(
                    tr::profile::nickname_in(&community_name).into(),
                    Input::new(&field)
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
                .children(failed(
                    "card-nickname-failed",
                    self.naming.error.clone(),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .when(may_change, |row| {
                            row.child(
                                Button::new("card-save-nickname")
                                    .primary()
                                    .small()
                                    .label(tr::profile::save_nickname())
                                    .disabled(
                                        pending
                                            || typed.is_empty()
                                            || Some(&typed) == held.as_ref(),
                                    )
                                    .on_click(cx.listener(|card, _, window, cx| {
                                        card.save_nickname(window, cx)
                                    })),
                            )
                        })
                        .when(held.is_some(), |row| {
                            row.child(
                                Button::new("card-clear-my-nickname")
                                    .outline()
                                    .small()
                                    .label(tr::profile::clear_my_nickname())
                                    .disabled(pending)
                                    .on_click(cx.listener(move |card, _, window, cx| {
                                        card.write_nickname(community, None, window, cx)
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

/// A small badge beside a name: Bot, or System.
pub(crate) fn badge(id: impl Into<ElementId>, text: String, cx: &App) -> impl IntoElement {
    let tokens = cx.tokens();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .flex_none()
        .px_1()
        .rounded_sm()
        .bg(tokens.accent_soft)
        .text_color(tokens.ink)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .test_support()
}

impl Render for ProfileCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let community = self.place.community;
        let Some(user) = self.sync.store().user(self.user).cloned() else {
            return v_flex()
                .gap_2()
                .child(hint(tr::loading(), cx))
                .into_any_element();
        };
        let (facts, nickname, owner, maker) = {
            let store = self.sync.store();
            let in_their_dm = self
                .place
                .channel
                .and_then(|channel| store.channel(channel))
                .is_some_and(|channel| {
                    channel.ty == ChannelType::Dm && channel.recipients.contains(&self.user)
                });
            let facts = CardFacts {
                mine: store.my_user_id() == Some(self.user),
                system: user.system,
                bot: user.bot,
                blocked: store.silenced(self.user),
                messages_anyone: store
                    .deployment_permissions()
                    .any(|permission| permission == DeploymentPermission::MessageAnyUser),
                in_their_dm,
            };
            let nickname = community
                .and_then(|community| store.nickname(community, self.user).map(str::to_owned));
            let owner = community
                .and_then(|community| store.community(community))
                .is_some_and(|held| held.owner == Some(self.user));
            let maker = user
                .bot_owner
                .map(|owner| store.user(owner).map(|owner| shown_name(owner).to_owned()));
            (facts, nickname, owner, maker)
        };
        if let (Some(owner), Some(None)) = (user.bot_owner, &maker) {
            self.sync.ensure_user(owner);
        }
        let reach = CardReach::of(facts);
        let display = shown_name(&user).to_owned();
        let name = nickname.clone().unwrap_or_else(|| display.clone());
        let colour = name_color(&self.sync, self.user, community, cx);
        let moderation = community
            .map(|community| {
                let store = self.sync.store();
                member_moderation(
                    store.access(community).as_ref(),
                    facts.mine,
                    owner,
                    store.access_of(community, self.user).as_ref(),
                )
            })
            .unwrap_or_default();
        let status = user.online_status;
        let who = v_flex()
            .gap_2()
            .child(
                h_flex().child(
                    div()
                        .relative()
                        .child(avatar(&name, user.icon, AvatarSize::Xl, &self.sync, cx))
                        .child(presence::dot(
                            status,
                            true,
                            cx.theme().background.into(),
                            cx,
                        )),
                ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .id("card-name")
                                    .role(Role::Heading)
                                    .aria_level(3)
                                    .aria_label(name.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when_some(colour, |name, colour| name.text_color(colour))
                                    .child(name.clone())
                                    .test_support(),
                            )
                            .when(user.bot, |row| {
                                row.child(badge("card-bot", tr::bots::badge(), cx))
                            })
                            .when(user.system, |row| {
                                row.child(badge("card-system", tr::system::badge(), cx))
                            }),
                    )
                    .when(nickname.is_some(), |names| {
                        names.child(div().text_sm().truncate().child(display.clone()))
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .truncate()
                            .child(match &user.pronouns {
                                None => handle_of(&user),
                                Some(pronouns) => format!("{} · {pronouns}", handle_of(&user)),
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(status_name(status)),
                    )
                    .when(facts.blocked, |names| {
                        names.child(
                            h_flex()
                                .id("card-blocked")
                                .role(Role::Label)
                                .aria_label(tr::blocking::blocked())
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.ink_faint)
                                .child(KitIcon::new(Icon::Prohibit).xsmall())
                                .child(tr::blocking::blocked())
                                .test_support(),
                        )
                    }),
            )
            .when_some(user.plugin.as_deref(), |who, plugin| {
                who.child(crate::plugins::drawn::account_line(
                    plugin,
                    &self.sync.store(),
                    cx,
                ))
            })
            .when(user.bot && user.plugin.is_none(), |who| {
                who.child(
                    div()
                        .text_xs()
                        .text_color(tokens.ink_muted)
                        .child(match &maker {
                            None => tr::bots::owner_gone(),
                            Some(maker) => {
                                tr::bots::made_by(maker.clone().unwrap_or_else(tr::unknown_user))
                            }
                        }),
                )
            })
            .when_some(user.status.as_ref(), |who, status| {
                who.child(
                    div()
                        .id("card-status")
                        .aria_label(tr::profile::status_label())
                        .text_sm()
                        .child(status_line(status)),
                )
            })
            .when_some(user.public_email.clone(), |who, email| {
                let address = mailto_url(&email);
                who.child(
                    div()
                        .id("card-email")
                        .role(Role::Link)
                        .aria_label(format!("{}: {email}", tr::profile::email_label()))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_sm()
                        .text_color(tokens.accent)
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .on_click(move |_, _, cx| cx.open_url(&address))
                        .child(KitIcon::new(Icon::EnvelopeSimple).xsmall())
                        .child(email),
                )
            })
            .children(crate::plugins::drawn::user_notes(
                self.user,
                &self.sync.store(),
                cx,
            ));
        let bio = user.bio.clone().map(|bio| {
            v_flex()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(tokens.surface_sunken)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.ink_faint)
                        .child(tr::profile::bio()),
                )
                .child(div().text_sm().child(bio))
        });
        let roles = self.roles(&name, cx);
        let nickname_form = self.nickname_form(window, cx);
        // What blocking does here; someone blocked only on another deployment may be blocked
        // here too.
        let blocked = self.sync.store().blocked(self.user);
        let confirming = self.confirming_block && !blocked;
        let actions = reach.block_and_report.then(|| {
            v_flex()
                .gap_2()
                .when(reach.message, |actions| {
                    actions.child(
                        Button::new("card-message")
                            .primary()
                            .w_full()
                            .icon(Icon::ChatCircle)
                            .label(tr::profile::message())
                            .disabled(self.messaging.pending)
                            .on_click(cx.listener(|card, _, window, cx| card.message(window, cx))),
                    )
                })
                .children(failed(
                    "card-message-failed",
                    self.messaging.error.clone(),
                    cx,
                ))
                .when(confirming, |actions| {
                    actions.child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr::blocking::block_title(&name)),
                            )
                            .child(hint(tr::blocking::block_explained(), cx)),
                    )
                })
                .child(
                    Button::new("card-block")
                        .when(confirming, |button| button.danger())
                        .when(!confirming, |button| button.outline())
                        .w_full()
                        .icon(Icon::Prohibit)
                        .label(if blocked {
                            tr::blocking::unblock()
                        } else {
                            tr::blocking::block()
                        })
                        .disabled(self.blocking.pending)
                        .on_click(cx.listener(|card, _, window, cx| card.block(window, cx))),
                )
                .children(failed("card-block-failed", self.blocking.error.clone(), cx))
                .child({
                    let (sync, user, reported) = (self.sync.clone(), self.user, display.clone());
                    Button::new("card-report-profile")
                        .outline()
                        .w_full()
                        .icon(Icon::Flag)
                        .label(tr::reports::report_profile())
                        .accessibility_label(tr::reports::report_profile_label(&reported))
                        .on_click(move |_, window, cx| {
                            open_report(
                                &sync,
                                ReportTarget::Profile {
                                    user,
                                    name: reported.clone(),
                                },
                                window,
                                cx,
                            )
                        })
                })
                .when_some(
                    community.zip(nickname.clone()),
                    |actions, (community, nickname)| {
                        let (sync, user) = (self.sync.clone(), self.user);
                        actions.child(
                            Button::new("card-report-nickname")
                                .outline()
                                .w_full()
                                .icon(Icon::Flag)
                                .label(tr::reports::report_nickname())
                                .on_click(move |_, window, cx| {
                                    open_report(
                                        &sync,
                                        ReportTarget::Nickname {
                                            community,
                                            user,
                                            nickname: nickname.clone(),
                                        },
                                        window,
                                        cx,
                                    )
                                }),
                        )
                    },
                )
                .when(
                    moderation.may_clear_nickname && nickname.is_some(),
                    |actions| {
                        actions.child(
                            Button::new("card-clear-nickname")
                                .outline()
                                .w_full()
                                .label(tr::profile::clear_nickname())
                                .accessibility_label(tr::profile::clear_nickname_label(&name))
                                .disabled(self.clearing.pending)
                                .on_click(cx.listener(|card, _, window, cx| {
                                    card.clear_nickname(window, cx)
                                })),
                        )
                    },
                )
                .children(failed("card-clear-failed", self.clearing.error.clone(), cx))
                .when_some(
                    community
                        .zip(self.io.clone())
                        .filter(|_| moderation.may_ban),
                    |actions, (community, io)| {
                        let (sync, user, named) = (self.sync.clone(), self.user, name.clone());
                        actions.child(
                            Button::new("card-ban")
                                .outline()
                                .w_full()
                                .text_color(tokens.danger)
                                .icon(Icon::Gavel)
                                .label(tr::user_menu::ban())
                                .accessibility_label(tr::members::ban_heading(&named))
                                .on_click(move |_, window, cx| {
                                    open_ban(
                                        &sync,
                                        &io,
                                        community,
                                        user,
                                        named.clone(),
                                        BanChoice::default(),
                                        window,
                                        cx,
                                    )
                                }),
                        )
                    },
                )
        });
        v_flex()
            .id("profile-card")
            .gap_3()
            .child(who)
            .children(bio)
            .children(roles)
            .children(nickname_form)
            .children(actions)
            .when(crate::copy_id::on(&self.sync), |card| {
                let bot = self
                    .sync
                    .store()
                    .user(self.user)
                    .is_some_and(|held| held.bot);
                let thing = if bot {
                    crate::copy_id::IdThing::Bot
                } else {
                    crate::copy_id::IdThing::User
                };
                card.child(
                    h_flex()
                        .justify_end()
                        .child(crate::copy_id::CopyIdButton::new(
                            "card-copy-id",
                            self.user.0,
                            thing,
                        )),
                )
            })
            .into_any_element()
    }
}
