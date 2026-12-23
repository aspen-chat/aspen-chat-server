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
//! keeps the focus and opens the same way from inside another dialog; a person's row in the call's
//! list opens it at the row's end instead ([`open_beside_row`]).

use crate::avatar::{AvatarSize, avatar};
use crate::dialogs::{Enter, PlanesDialog as _, plane, plane_surface};
use crate::failure::failure_text;
use crate::fonts::Tracking as _;
use crate::home::Home;
use crate::icons::{Icon, Weight};
use crate::layout::{IconButton as _, touch_only};
use crate::manage::bans::open_ban;
use crate::manage::colors::{name_color, role_color};
use crate::manage::report::{ReportTarget, open_report};
use crate::manage::{failed, hint};
use crate::named_menu::{NamedContextMenu as _, NamedDropdownMenu as _};
use crate::nickname_form::NicknameForm;
use crate::presence;
use crate::theme::ActiveTokens as _;
use crate::waiting;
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
use aspen_wire::{ChannelId, CommunityId, IconId, RoleId, UserId};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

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

/// Shows `user`'s card as known at `place`, below `at` (see [`at_click`]).
pub fn open(
    sync: &Sync,
    user: UserId,
    place: Place,
    at: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    show(sync, user, place, Beside::Below(at), None, window, cx);
}

/// More a card shows beneath the rest, on a plane of its own (`ProfileCard`'s `extra`), as the
/// dashboard's Users directory shows what the caller may do to the person across the deployment.
#[derive(Clone)]
pub struct Extra {
    pub draw: DrawExtra,
    pub follow: FollowExtra,
}

/// Draws what [`Extra`]'s plane holds afresh with the card, or nothing, which leaves the plane
/// out.
pub type DrawExtra = Rc<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;

/// Has the card drawn again whenever what [`Extra`]'s `draw` reads changes.
pub type FollowExtra = Rc<dyn Fn(&mut Context<ProfileCard>) -> Vec<Subscription>>;

/// Shows `user`'s card as [`open`] does, with `extra` beneath the rest.
pub fn open_with_extra(
    sync: &Sync,
    user: UserId,
    at: Bounds<Pixels>,
    extra: Extra,
    window: &mut Window,
    cx: &mut App,
) {
    show(
        sync,
        user,
        Place::default(),
        Beside::Below(at),
        Some(extra),
        window,
        cx,
    );
}

/// Shows `user`'s card as known at `place` at the end of `row`, centred on it, as a person's
/// row in a list opens it (`placement="end"`).
pub fn open_beside_row(
    sync: &Sync,
    user: UserId,
    place: Place,
    row: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    show(sync, user, place, Beside::End(row), None, window, cx);
}

/// Where a card shows, beside what opened it.
#[derive(Clone, Copy)]
enum Beside {
    /// `Dialog::beside`.
    Below(Bounds<Pixels>),
    /// `Dialog::beside_end`.
    End(Bounds<Pixels>),
}

fn show(
    sync: &Sync,
    user: UserId,
    place: Place,
    beside: Beside,
    extra: Option<Extra>,
    window: &mut Window,
    cx: &mut App,
) {
    if sync.store().user(user).is_none() {
        sync.ensure_user(user);
    }
    sync.read_presence(user);
    let io = Reach::of(window, cx).map(|(_, io)| io);
    let card = cx.new(|cx| ProfileCard::new(sync.clone(), io, user, place, extra, window, cx));
    let sync = sync.clone();
    let form = card.clone();
    // The nickname field saves on Enter.
    let enter = Enter::InFields;
    crate::unsaved::open(&form, enter, window, cx, move |dialog, window, cx| {
        let name = called(&sync, user, place.community).unwrap_or_else(tr::unknown_user);
        // An 18rem popover of planes on the plain ground, padded 0.5rem, headed by the person's
        // name within it rather than a title row (`ProfileCard.tsx`, `ProfilePopover`).
        let dialog = dialog
            .w(window.rem_size() * 18.)
            .p_2()
            .holds_planes(cx)
            .close_button(false);
        let dialog = match beside {
            Beside::Below(at) => dialog.beside(at),
            Beside::End(row) => dialog.beside_end(row),
        };
        dialog
            .entrance(DialogEntrance::FadeSlide)
            .accessibility_label(tr::profile::card_label(&name))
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

/// Laid over what appears as `appeared` is set, brings it into view in the frame it is first drawn
/// in: it takes room the card did not have and no focus, so it may land below the card's fold.
fn brought_into_view(appeared: Rc<Cell<bool>>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if appeared.take() {
                window.reveal_as_drawn(bounds);
            }
        },
    )
    .absolute()
    .size_full()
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
            .tab_index(0)
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.underline())
            .focus_visible(|style| style.underline())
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
            .tab_index(0)
            .cursor_pointer()
            .on_click(move |event, window, cx| {
                open(&sync, user, place, at_click(event), window, cx)
            }),
        menu,
    )
}

/// `user`'s picture, a button showing their card, as a message's author is drawn. Their name is
/// drawn beside it and opens the same card, so this is neither a Tab stop nor shown to assistive
/// technology, where it would be the same control twice, and one no key reaches.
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
            .aria_hidden(true)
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
    /// Set as Block begins to ask, until what it asks is drawn and brought into view.
    asks_to_block: Rc<Cell<bool>>,
    blocking: Work,
    messaging: Work,
    /// Whether the person is a member of the card's community, once a read of their
    /// membership says so, when the community's members held leave them out.
    member: Option<bool>,
    roles: Work,
    /// The caller's own nickname, on their own card in a community.
    nickname: Option<Entity<NicknameForm>>,
    clearing: Work,
    extra: Option<DrawExtra>,
    _events: Vec<Subscription>,
}

/// The caller's own nickname, typed and not yet saved, is what a card holds unsaved.
impl crate::unsaved::Unsaved for ProfileCard {
    fn unsaved(&self, cx: &App) -> bool {
        self.nickname
            .as_ref()
            .is_some_and(|form| form.read(cx).unsaved(cx))
    }
}

impl ProfileCard {
    fn new(
        sync: Sync,
        io: Option<Io>,
        user: UserId,
        place: Place,
        extra: Option<Extra>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mine = sync.store().my_user_id() == Some(user);
        let nickname = place
            .community
            .filter(|_| mine)
            .map(|community| cx.new(|cx| NicknameForm::new(sync.clone(), community, window, cx)));
        let mut events: Vec<Subscription> = nickname
            .iter()
            .map(|form| cx.observe(form, |_, _, cx| cx.notify()))
            .collect();
        if let Some(extra) = &extra {
            events.extend((extra.follow)(cx));
        }
        let mut card = ProfileCard {
            sync,
            io,
            user,
            place,
            confirming_block: false,
            asks_to_block: Rc::default(),
            blocking: Work::default(),
            messaging: Work::default(),
            member: None,
            roles: Work::default(),
            nickname,
            clearing: Work::default(),
            extra: extra.map(|extra| extra.draw),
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
            self.asks_to_block.set(true);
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

    /// Opens the caller's DM with the person, making it the first time, and shows it, or with
    /// `call` joins its call, starting it when no one is in it yet.
    fn message(&mut self, call: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, user) = (self.sync.clone(), self.user);
        self.run(
            |card| &mut card.messaging,
            async move { sync.open_dm(vec![user]).await },
            move |_, dm, window, cx| {
                if let Some((home, _)) = Reach::of(window, cx) {
                    let _ = home.update(cx, |home, cx| {
                        #[cfg(calls)]
                        if call {
                            return home.call_dm(dm.id, window, cx);
                        }
                        let _ = call;
                        home.show_dm(dm.id, window, cx)
                    });
                }
                window.close_dialog(cx);
            },
            window,
            cx,
        );
    }

    /// The dots that open the person's whole menu (`MoreActions`), everything a right click on
    /// their name offers but their profile, which is this card.
    fn menu_button(&self, name: &str) -> impl IntoElement {
        let (sync, user, place) = (self.sync.clone(), self.user, self.place);
        let label = tr::user_menu::label(name);
        Button::new("card-menu")
            .ghost()
            .around(Icon::DotsThree, 18., 4.)
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .named_menu(label, move |menu, window, cx| {
                crate::person_menu::items(menu, &sync, user, place, false, window, cx)
            })
            .anchor(Anchor::TopRight)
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
        let heading = section_heading("card-roles-heading", tr::profile::roles(), cx);
        let Some(held) = held else {
            // Read once the membership's read answers; until then, what is held stands in.
            return Some(
                plane_surface(v_flex(), cx)
                    .gap_1()
                    .child(heading)
                    .child(
                        waiting::loading("card-roles-loading")
                            .flex_row()
                            .gap_1()
                            .children([64., 80.].map(|width| {
                                waiting::skeleton().h(px(20.)).w(px(width)).rounded_full()
                            })),
                    )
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
                                .around(Icon::X.weight(Weight::Bold), 10., 3.)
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
                .around(Icon::Plus, 12., 6.)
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
            plane_surface(v_flex(), cx)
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
                        // A finger on a chip's X is kept clear of the button after it.
                        .when(touch_only(), |row| row.gap_3())
                        .children(chips)
                        .when(none, |row| row.child(hint(tr::profile::no_roles(), cx)))
                        .children(add),
                )
                .children(failed("card-roles-failed", self.roles.error.clone(), cx))
                .into_any_element(),
        )
    }
}

/// A heading of one of the card's sections (Bio, Roles), small and in capitals
/// (`uppercase`); a level under the person's name, which heads the card.
fn section_heading(id: &'static str, text: String, cx: &App) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(4)
        .aria_label(text.clone())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .tracking_wide()
        .text_color(cx.tokens().ink_faint)
        .child(capitals(&text))
        .test_support()
}

/// `text` in capitals (`uppercase`), as it is drawn.
fn capitals(text: &str) -> impl IntoElement + use<> {
    let shown = SharedString::from(text.to_uppercase());
    shown.clone().test_text(shown)
}

/// The mark beside a bot's or the system account's name, wherever it is named (`BotBadge`,
/// `SystemBadge`): its name is read as written, and shown in capitals (`uppercase`).
pub(crate) fn badge(id: impl Into<ElementId>, text: String, cx: &App) -> impl IntoElement {
    let tokens = cx.tokens();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .flex_none()
        .self_center()
        .px_1()
        .py(px(1.))
        .rounded_sm()
        .bg(tokens.accent_soft)
        .text_color(tokens.accent_strong)
        .text_size(px(10.))
        .line_height(relative(1.))
        .font_weight(FontWeight::SEMIBOLD)
        .tracking_wide()
        .child(capitals(&text))
        .test_support()
}

impl Render for ProfileCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let community = self.place.community;
        let Some(user) = self.sync.store().user(self.user).cloned() else {
            return waiting::rows("card-loading", tr::loading(), 1, waiting::LARGE_PICTURE)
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
        let who = plane(cx)
            .child(
                h_flex()
                    .items_start()
                    .gap_1()
                    // Their name is beside it: the initials drawn for one with no picture are
                    // not a word to read out.
                    .child(
                        div()
                            .id("card-picture")
                            .aria_hidden(true)
                            .flex_1()
                            .min_w_0()
                            .child(avatar(&name, user.icon, AvatarSize::Fill, &self.sync, cx)),
                    )
                    .child(self.menu_button(&name)),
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
                        h_flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(presence::mark(status, px(10.), None, cx))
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
                                .child(Icon::Prohibit.sized(12.))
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
                        .tab_index(0)
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .focus_visible(|style| style.underline())
                        .on_click(move |_, _, cx| cx.open_url(&address))
                        .child(Icon::EnvelopeSimple.sized(14.))
                        .child(email),
                )
            })
            .children(crate::plugins::drawn::user_notes(
                self.user,
                &self.sync.store(),
                cx,
            ));
        let bio = user.bio.clone().map(|bio| {
            plane_surface(v_flex(), cx)
                .gap_1()
                .child(section_heading("card-bio-heading", tr::profile::bio(), cx))
                .child(div().text_sm().child(bio))
        });
        let roles = self.roles(&name, cx);
        let nickname_form = self
            .nickname
            .clone()
            .filter(|form| form.read(cx).shown())
            .map(|form| plane(cx).child(form));
        // What blocking does here; someone blocked only on another deployment may be blocked
        // here too.
        let blocked = self.sync.store().blocked(self.user);
        let confirming = self.confirming_block && !blocked;
        let call = reach.call && crate::calls::CAPABILITIES.calls;
        let actions = reach.block_and_report.then(|| {
            v_flex()
                .gap_2()
                .when(reach.message || call, |actions| {
                    actions.child(
                        h_flex()
                            .gap_2()
                            .when(reach.message, |row| {
                                row.child(
                                    Button::new("card-message")
                                        .primary()
                                        .flex_1()
                                        .icon(Icon::ChatCircle.sized(16.))
                                        .label(tr::profile::message())
                                        .disabled(self.messaging.pending)
                                        .on_click(cx.listener(|card, _, window, cx| {
                                            card.message(false, window, cx)
                                        })),
                                )
                            })
                            .when(call, |row| {
                                let label = tr::profile::call(&name);
                                row.child(
                                    Button::new("card-call")
                                        .outline()
                                        .icon(Icon::Phone.sized(16.))
                                        .accessibility_label(label.clone())
                                        .tooltip(label)
                                        .disabled(self.messaging.pending)
                                        .on_click(cx.listener(|card, _, window, cx| {
                                            card.message(true, window, cx)
                                        })),
                                )
                            }),
                    )
                })
                .children(failed(
                    "card-message-failed",
                    self.messaging.error.clone(),
                    cx,
                ))
                .child(
                    v_flex()
                        .relative()
                        .gap_2()
                        .when(confirming, |asked| {
                            asked
                                .child(brought_into_view(self.asks_to_block.clone()))
                                .child(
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
                                .icon(Icon::Prohibit.sized(16.))
                                .label(if blocked {
                                    tr::blocking::unblock()
                                } else {
                                    tr::blocking::block()
                                })
                                .disabled(self.blocking.pending)
                                .on_click(
                                    cx.listener(|card, _, window, cx| card.block(window, cx)),
                                ),
                        ),
                )
                .children(failed("card-block-failed", self.blocking.error.clone(), cx))
                .child({
                    let (sync, user, reported) = (self.sync.clone(), self.user, display.clone());
                    Button::new("card-report-profile")
                        .outline()
                        .w_full()
                        .icon(Icon::Flag.sized(16.))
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
                                .icon(Icon::Flag.sized(16.))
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
                                .danger()
                                .icon(Icon::Gavel.sized(16.))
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
        let extra = self
            .extra
            .clone()
            .and_then(|draw| draw(window, cx))
            .map(|extra| plane(cx).id("card-extra").child(extra));
        v_flex()
            .id("profile-card")
            .gap_2()
            .child(who)
            .children(bio)
            .children(roles)
            .children(nickname_form)
            .children(actions)
            .children(extra)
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
