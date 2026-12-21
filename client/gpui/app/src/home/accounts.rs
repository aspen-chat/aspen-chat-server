//! The window's accounts as the signed-in screen shows them (`accounts.md`): the switcher at the
//! foot of the rail (`AccountSwitcher.tsx`), which account the message box posts as
//! (`ActingAs.tsx`), and what an account in front does that one behind does not.

use super::Home;
use super::rail::corner_badge;
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use crate::root::{AccountEntry, AccountsHandle};
use crate::theme::ActiveTokens as _;
use aspen_client_core::accounts::{Account, MAX_ACCOUNTS};
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::sync::Sync;
use aspen_wire::IconId;
use aspen_wire::message_enum::User;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What the switcher and Settings say of one account (`useAccountSummary`).
#[derive(Clone)]
pub struct AccountSummary {
    /// Its home's sync, which its picture is read through; `None` while it is signed out.
    pub sync: Option<Sync>,
    pub name: String,
    /// Its handle and its home's host, or that it is signed out.
    pub line: String,
    pub icon: Option<IconId>,
    /// Whether anything of it, at home or abroad, is unread; never in do not disturb.
    pub unread: bool,
    /// Its unread tags at home and abroad; none in do not disturb.
    pub tags: i64,
}

impl AccountSummary {
    /// An account with no home running: signed out, or owing its deployment something first.
    fn signed_out(account: &Account) -> AccountSummary {
        AccountSummary {
            sync: None,
            name: host_of(&account.server_url),
            line: tr::accounts::signed_out(),
            icon: None,
            unread: false,
            tags: 0,
        }
    }

    /// What `entry` is, read from its home unless that is `this`, which is being drawn.
    pub fn of(entry: &AccountEntry, this: Option<(&Home, EntityId)>, cx: &App) -> AccountSummary {
        match (&entry.home, this) {
            (Some(home), Some((this, id))) if home.entity_id() == id => this.summary(),
            (Some(home), _) => home.read(cx).summary(),
            (None, _) => AccountSummary::signed_out(&entry.account),
        }
    }

    /// The name a menu or a screen reader gives it, with what awaits there.
    pub fn label(&self) -> String {
        if self.tags > 0 {
            tr::accounts::unread_tags(&self.name, self.tags)
        } else if self.unread {
            tr::accounts::unread(&self.name)
        } else {
            self.name.clone()
        }
    }

    /// Its picture, or its initials while signed out.
    pub fn picture(&self, size: AvatarSize, cx: &App) -> AnyElement {
        match &self.sync {
            Some(sync) => avatar(&self.name, self.icon, size, sync, cx),
            None => crate::avatar::initials_avatar(&self.name, size, cx),
        }
    }
}

/// A server's host as an account signed out there is named by (`accountHost`).
fn host_of(server_url: &str) -> String {
    url::Url::parse(server_url)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?.to_owned();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| server_url.to_owned())
}

/// Who the message box posts as, over its corner, while several accounts are held: sending
/// from the wrong one cannot be taken back from the others' view.
pub fn acting_as(me: &User, sync: &Sync, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let name = shown_name(me).to_owned();
    let said = tr::accounts::acting_as(&name);
    div()
        .id("acting-as")
        .aria_label(said.clone())
        .absolute()
        .inset_e(px(8.), cx)
        .top(px(-12.))
        .max_w(relative(0.6))
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .py(px(2.))
        .ps(px(2.), cx)
        .pe(px(8.), cx)
        .rounded_full()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .text_xs()
        .text_color(tokens.ink_muted)
        .child(avatar(&name, me.icon, AvatarSize::Xs, sync, cx))
        .child(div().min_w_0().truncate().child(said))
        .test_support()
        .into_any_element()
}

impl Home {
    /// The account's other deployments, signed out with it.
    pub(crate) fn account_deployments(&self) -> &Deployments<Sync> {
        &self.deployments
    }

    fn summary(&self) -> AccountSummary {
        let store = self.home_sync.store();
        let hidden = store.do_not_disturb();
        let me = store.me().cloned();
        drop(store);
        let (mut unread, mut tags) = (false, 0);
        if !hidden {
            for sync in (self.everywhere)() {
                let store = sync.store();
                for place in store.unread_places() {
                    unread = true;
                    tags += store.place_mentions(place);
                }
            }
        }
        let host = host_of(self.home_sync.client().base_url());
        match me {
            Some(me) => AccountSummary {
                sync: Some(self.home_sync.clone()),
                name: shown_name(&me).to_owned(),
                line: format!("{} · {host}", handle_of(&me)),
                icon: me.icon,
                unread,
                tags,
            },
            None => AccountSummary {
                sync: Some(self.home_sync.clone()),
                name: host.clone(),
                line: tr::accounts::connecting(),
                icon: None,
                unread,
                tags,
            },
        }
    }

    /// Brings this account to the front of the window, or sends it behind: only the account in
    /// front reports the reader's activity and follows its own preferences, and the profile
    /// cards opened in the window are its.
    pub(crate) fn set_front(&mut self, front: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_front.replace(front) == front {
            return;
        }
        if front {
            crate::profile_card::Reach::register(cx.entity().downgrade(), &self.io, window, cx);
            crate::activity::opened(&self.everywhere, window);
            self.language_followed = crate::language::follow_account(&self.home_sync, cx);
            crate::motion::follow_account(&self.home_sync, cx);
            crate::message_text::follow_account(&self.home_sync, cx);
        } else {
            for sync in (self.everywhere)() {
                sync.note_not_attending();
            }
        }
    }

    /// The window's dialogs were closed, a ring's among them, which opens again.
    pub(crate) fn dialogs_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rings.dialogs_closed();
        self.follow_rings(window, cx);
    }

    /// The call of an account behind, while the user is in one there: its calls, the sync of
    /// its deployment, and what following the call bar does, which brings that account to the
    /// front and opens the call's channel.
    #[cfg(calls)]
    pub(super) fn call_behind(
        &self,
        cx: &App,
    ) -> Option<(
        Entity<crate::calls::live::Calls>,
        Sync,
        crate::calls::bar::OpenChannel,
    )> {
        self.accounts.entries(cx).into_iter().find_map(|entry| {
            let home = entry.home.filter(|_| !entry.front)?;
            let held = home.read(cx);
            let (domain, calls) = held.call_in_progress(cx)?;
            let sync = held.sync_at(domain.as_deref())?;
            let accounts = held.accounts.clone();
            let home = home.downgrade();
            let open: crate::calls::bar::OpenChannel =
                std::rc::Rc::new(move |channel, window, cx| {
                    accounts.bring_forward(window, cx);
                    let _ = home.update(cx, |home, cx| {
                        if home.show_deployment(domain.as_deref(), window, cx) {
                            home.open_channel(channel, window, cx);
                        }
                    });
                });
            Some((calls, sync, open))
        })
    }

    /// The account in front, at the foot of the rail, whose menu lists every account with what
    /// awaits it; shown once several accounts are turned on. The mark on it says another
    /// account has something unread.
    pub(super) fn account_switcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.accounts.enabled(cx) {
            return None;
        }
        let this = (self, cx.entity_id());
        let entries = self.accounts.entries(cx);
        let summaries: Vec<(AccountEntry, AccountSummary)> = entries
            .into_iter()
            .map(|entry| {
                let summary = AccountSummary::of(&entry, Some(this), cx);
                (entry, summary)
            })
            .collect();
        Some(
            div()
                .mt_auto()
                .pt_2()
                .flex_none()
                .child(switcher(summaries, self.accounts.clone(), cx)?)
                .into_any_element(),
        )
    }
}

/// The account in front's picture, whose menu lists every account in `summaries` with what
/// awaits it and offers to add another; the mark on it says another account has something
/// unread. `None` when none of them is in front.
pub fn switcher(
    summaries: Vec<(AccountEntry, AccountSummary)>,
    accounts: AccountsHandle,
    cx: &App,
) -> Option<AnyElement> {
    let front = summaries.iter().find(|(entry, _)| entry.front)?.1.clone();
    let others = summaries.iter().filter(|(entry, _)| !entry.front);
    let tags: i64 = others.clone().map(|(_, summary)| summary.tags).sum();
    let unread = others.clone().any(|(_, summary)| summary.unread);
    let label: SharedString = tr::accounts::switch().into();
    let badge = corner_badge("others-tags", tags, cx);
    let dot = (tags <= 0 && unread).then(|| others_unread(cx));
    Some(
        Button::new("account-switcher")
            .ghost()
            .rounded_full()
            .p_0()
            .h_auto()
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .child(
                div()
                    .relative()
                    .child(front.picture(AvatarSize::Lg, cx))
                    .child(badge)
                    .children(dot),
            )
            .named_menu(label, move |popup, _, _| {
                let count = summaries.len();
                let popup = summaries.iter().fold(popup, |popup, (entry, summary)| {
                    popup.item(account_item(entry, summary, &accounts))
                });
                let adding = accounts.clone();
                popup.separator().map(|popup| {
                    if count < MAX_ACCOUNTS {
                        popup.item(
                            PopupMenuItem::new(tr::accounts::add())
                                .icon(Icon::Plus.sized(16.))
                                .on_click(move |_, window, cx| adding.add(window, cx)),
                        )
                    } else {
                        popup.item(PopupMenuItem::label(tr::accounts::limit(MAX_ACCOUNTS)))
                    }
                })
            })
            .anchor(Anchor::BottomLeft)
            .into_any_element(),
    )
}

/// The switcher's mark of another account with something unread: a dot on its top end.
fn others_unread(cx: &App) -> Div {
    let tokens = cx.tokens();
    div()
        .absolute()
        .top(px(2.))
        .inset_e(px(2.), cx)
        .size(px(10.))
        .rounded_full()
        .border_2()
        .border_color(tokens.surface_rail)
        .bg(tokens.ink)
}

/// An account in the switcher's menu: its picture, name, and handle, its unread tags, and a
/// check on the one in front; choosing it brings it to the front.
fn account_item(
    entry: &AccountEntry,
    summary: &AccountSummary,
    accounts: &AccountsHandle,
) -> PopupMenuItem {
    let drawn = summary.clone();
    let (accounts, id) = (accounts.clone(), entry.account.id.clone());
    let badge_id = SharedString::from(format!("tags-{id}"));
    PopupMenuItem::element(move |_, cx| {
        let tokens = cx.tokens();
        div()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .min_w(px(220.))
            .child(drawn.picture(AvatarSize::Sm, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(drawn.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(drawn.line.clone()),
                    ),
            )
            .child(super::marks::mention_badge(
                badge_id.clone(),
                drawn.tags,
                cx,
            ))
    })
    .accessibility_label(summary.label())
    .checked(entry.front)
    .on_click(move |_, window, cx| accounts.switch(&id, window, cx))
}
