//! Several accounts on one install (`accounts.md`, `AccountsHub`): the account in front, whose
//! screen is the window's, and those behind it, each signed in and connected, or kept as signed
//! out until it comes to the front. Adding one signs in with the sign-in screen's own forms in a
//! dialog, keeping what it signs in with under the account's own keys (`Saved::for_account`).
//! Signing one out ends its sessions at home and everywhere from there, and moves the window
//! to the next account.

use super::{Root, Screen, Shown};
use crate::dialogs::{self, Enter};
use crate::home::{AccountSummary, Home};
use crate::saved::Saved;
use crate::signed_out::{SignedIn, SignedOut};
use aspen_client_core::accounts::{Account, MAX_ACCOUNTS, keep_window_front};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, Storage, StorageDeviceCredentialStore};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

/// Whether the message box says which account it posts as: while several accounts are held.
#[derive(Default, Clone, Copy)]
pub struct ActingAs(pub bool);

impl Global for ActingAs {}

/// One of the accounts held, as the switcher and Settings list it.
pub struct AccountEntry {
    pub account: Account,
    /// Its signed-in screen, while it is signed in and owes its deployment nothing.
    pub home: Option<Entity<Home>>,
    pub front: bool,
}

/// What a signed-in screen asks of the window's accounts. It holds the window's root weakly,
/// as the root holds the screen.
#[derive(Clone)]
pub struct AccountsHandle {
    root: WeakEntity<Root>,
    /// The account of the screen holding this.
    account: String,
}

impl AccountsHandle {
    pub(super) fn new(root: WeakEntity<Root>, account: &Account) -> AccountsHandle {
        AccountsHandle {
            root,
            account: account.id.clone(),
        }
    }

    /// The account of the screen holding this.
    pub fn account(&self) -> &str {
        &self.account
    }

    /// Whether several accounts are on.
    pub fn enabled(&self, cx: &App) -> bool {
        self.root
            .upgrade()
            .is_some_and(|root| root.read(cx).several())
    }

    /// Every account held, in the order they were added.
    pub fn entries(&self, cx: &App) -> Vec<AccountEntry> {
        self.root
            .upgrade()
            .map(|root| root.read(cx).entries())
            .unwrap_or_default()
    }

    pub fn switch(&self, id: &str, window: &mut Window, cx: &mut App) {
        let id = id.to_owned();
        let _ = self
            .root
            .update(cx, |root, cx| root.switch_to(&id, window, cx));
    }

    /// Brings this handle's account to the front, as following its call does.
    pub fn bring_forward(&self, window: &mut Window, cx: &mut App) {
        let id = self.account.clone();
        self.switch(&id, window, cx);
    }

    pub fn add(&self, window: &mut Window, cx: &mut App) {
        let _ = self
            .root
            .update(cx, |root, cx| root.add_account(window, cx));
    }

    pub fn sign_out(&self, id: &str, window: &mut Window, cx: &mut App) {
        let id = id.to_owned();
        let _ = self
            .root
            .update(cx, |root, cx| root.sign_out_account(&id, window, cx));
    }

    /// Turns several accounts on, or off, signing out every account but the one in front.
    pub fn set_enabled(&self, on: bool, window: &mut Window, cx: &mut App) {
        let _ = self
            .root
            .update(cx, |root, cx| root.set_several(on, window, cx));
    }
}

/// Forgets the device credential `account` signed in with, once it is not held.
fn forget_device(saved: &Saved, account: &Account) {
    if let Ok(base_url) = url::Url::parse(&account.server_url) {
        StorageDeviceCredentialStore::forget(&**saved.storage(), &base_url, &account.id);
    }
}

/// The home a screen shows, while it shows one.
fn home_of(screen: &Screen) -> Option<&Entity<Home>> {
    match screen {
        Screen::Home {
            shown: Shown::App(home),
            ..
        } => Some(home),
        _ => None,
    }
}

/// The client a screen is signed in with, while it is.
fn client_of(screen: &Screen) -> Option<&Client> {
    match screen {
        Screen::Home { client, .. } => Some(client),
        _ => None,
    }
}

impl Root {
    /// The window's own storage, which keeps the account it shows: a browser tab's, so two tabs
    /// may show two accounts. A native app has one window, which shows the account the install
    /// had last in front.
    pub(super) fn window_storage(&self) -> Option<std::rc::Rc<dyn Storage>> {
        #[cfg(target_family = "wasm")]
        return self
            .io
            .tab_storage()
            .map(|storage| -> std::rc::Rc<dyn Storage> { storage });
        #[cfg(not(target_family = "wasm"))]
        None
    }

    fn several(&self) -> bool {
        self.registry.as_ref().is_some_and(|registry| {
            let saved = self.saved.as_ref().expect("the registry follows opening");
            registry.state(&Self::chosen_server(saved)).enabled
        })
    }

    fn entries(&self) -> Vec<AccountEntry> {
        let Some(registry) = &self.registry else {
            return Vec::new();
        };
        let saved = self.saved.as_ref().expect("the registry follows opening");
        registry
            .state(&Self::chosen_server(saved))
            .accounts
            .into_iter()
            .map(|account| {
                let front = account.id == self.front.id;
                let screen = if front {
                    Some(&self.screen)
                } else {
                    self.behind
                        .iter()
                        .find(|(held, _)| held.id == account.id)
                        .and_then(|(_, screen)| screen.as_ref())
                };
                AccountEntry {
                    account,
                    home: screen.and_then(home_of).cloned(),
                    front,
                }
            })
            .collect()
    }

    /// The switcher drawn over a screen that is not a home, while several accounts are held.
    pub(super) fn switcher_over(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.several() {
            return None;
        }
        let summaries: Vec<(AccountEntry, AccountSummary)> = self
            .entries()
            .into_iter()
            .map(|entry| {
                let summary = AccountSummary::of(&entry, None, cx);
                (entry, summary)
            })
            .collect();
        if summaries.len() < 2 {
            return None;
        }
        let accounts = AccountsHandle::new(cx.entity().downgrade(), &self.front);
        crate::home::switcher(summaries, accounts, cx)
    }

    /// The account held as `id`, and whether it is in front.
    pub(super) fn held(&self, id: &str) -> Option<(Account, bool)> {
        if self.front.id == id {
            return Some((self.front.clone(), true));
        }
        self.behind
            .iter()
            .find(|(account, _)| account.id == id)
            .map(|(account, _)| (account.clone(), false))
    }

    /// The screen of the account held as `id`, while it has one.
    pub(super) fn screen_of(&mut self, id: &str) -> Option<&mut Screen> {
        if self.front.id == id {
            return Some(&mut self.screen);
        }
        self.behind
            .iter_mut()
            .find(|(account, _)| account.id == id)
            .and_then(|(_, screen)| screen.as_mut())
    }

    /// Gives the account held as `id` its screen: in front, `screen` replaces the window's, and
    /// behind, `None` keeps it as signed out.
    pub(super) fn set_screen(&mut self, id: &str, screen: Option<Screen>) {
        if self.front.id == id {
            if let Some(screen) = screen {
                self.screen = screen;
            }
            return;
        }
        if let Some((_, held)) = self.behind.iter_mut().find(|(account, _)| account.id == id) {
            *held = screen;
        }
    }

    /// Every signed-in screen's home, the front one's first.
    fn homes(&self) -> Vec<Entity<Home>> {
        std::iter::once(&self.screen)
            .chain(self.behind.iter().filter_map(|(_, screen)| screen.as_ref()))
            .filter_map(home_of)
            .cloned()
            .collect()
    }

    /// Tells each home whether it is in front ([`Home::set_front`]), those behind first, so the
    /// front one has the window's last word.
    pub(super) fn settle_front(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mut homes = self.homes().into_iter();
        let front = home_of(&self.screen).cloned();
        if front.is_some() {
            homes.next();
        }
        for home in homes {
            home.update(cx, |home, cx| home.set_front(false, window, cx));
        }
        if let Some(home) = front {
            home.update(cx, |home, cx| home.set_front(true, window, cx));
        }
    }

    /// `account` signed in with `client`: its home replaces its sign-in. Signing in again may
    /// have been at another server, which the account is on from now.
    pub(super) fn signed_in_as(
        &mut self,
        account: &Account,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.saved.clone().expect("signing in follows opening");
        let account = Account {
            server_url: client.base_url().to_owned(),
            ..account.clone()
        };
        if let Some(registry) = &self.registry {
            registry.set_server(
                &Self::chosen_server(&saved),
                &account.id,
                &account.server_url,
            );
        }
        let held = std::iter::once(&mut self.front)
            .chain(self.behind.iter_mut().map(|(held, _)| held))
            .filter(|held| held.id == account.id);
        for held in held {
            held.clone_from(&account);
        }
        let screen = Self::home(&saved.for_account(&account), client, window, cx);
        self.set_screen(&account.id, Some(screen));
        self.settle_front(window, cx);
        self.note_accounts(cx);
    }

    /// Follows the accounts held, and which are signed in: tells the message boxes whether to say
    /// which account they post as, and redraws.
    pub(super) fn note_accounts(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let signed_in: Vec<&str> = std::iter::once((&self.front, Some(&self.screen)))
                .chain(
                    self.behind
                        .iter()
                        .map(|(held, screen)| (held, screen.as_ref())),
                )
                .filter(|(_, screen)| screen.is_some_and(|screen| client_of(screen).is_some()))
                .map(|(held, _)| held.id.as_str())
                .collect();
            self.history.keep(|account| signed_in.contains(&account));
        }
        let held = self
            .registry
            .as_ref()
            .zip(self.saved.as_ref())
            .map_or(0, |(registry, saved)| {
                registry.state(&Self::chosen_server(saved)).accounts.len()
            });
        cx.set_global(ActingAs(held > 1));
        cx.notify();
    }

    /// Brings the account held as `id` to the front: its home, or the screens that sign in.
    pub(super) fn switch_to(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.front.id == id {
            return;
        }
        let Some(at) = self.behind.iter().position(|(account, _)| account.id == id) else {
            return;
        };
        window.close_all_dialogs(cx);
        let (account, screen) = self.behind.remove(at);
        let screen = match screen {
            Some(screen) => screen,
            None => self.account_screen(&account, window, cx),
        };
        let previous = std::mem::replace(&mut self.front, account);
        let behind = std::mem::replace(&mut self.screen, screen);
        // A sign-in left half done is not kept behind: the account is signed out.
        let behind = match behind {
            Screen::Home { .. } => Some(behind),
            _ => None,
        };
        self.behind.insert(at, (previous, behind));
        if let (Some(registry), Some(saved)) = (&self.registry, &self.saved) {
            registry.set_front(&Self::chosen_server(saved), id);
        }
        keep_window_front(self.window_storage().as_deref(), id);
        self.settle_front(window, cx);
        for home in self.homes() {
            home.update(cx, |home, cx| home.dialogs_closed(window, cx));
        }
        self.open_links(window, cx);
        self.note_accounts(cx);
    }

    /// Asks for another account with the sign-in screen's own forms, in a dialog; once signed
    /// in, it is held and brought to the front, unless it is one already held or the install
    /// holds as many as it may.
    fn add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(registry), Some(saved)) = (&self.registry, self.saved.clone()) else {
            return;
        };
        let chosen = Self::chosen_server(&saved);
        if registry.state(&chosen).accounts.len() >= MAX_ACCOUNTS {
            window.push_notification(
                Notification::new().message(tr::accounts::limit(MAX_ACCOUNTS)),
                cx,
            );
            return;
        }
        let draft = registry.draft("");
        let draft_saved: Saved = saved.for_account(&draft);
        let signing_in = cx.new(|cx| SignedOut::new(draft_saved, window, cx));
        let added = cx.subscribe_in(
            &signing_in,
            window,
            move |root, _, SignedIn(client), window, cx| {
                window.close_all_dialogs(cx);
                root.added(&draft, client.clone(), window, cx);
            },
        );
        let form = signing_in.clone();
        // Enter in a field signs in through the form, which closes the dialog once signed in.
        dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
            dialog
                .w(px(520.))
                .title(tr::accounts::add_heading())
                .child(form.clone())
        });
        // Detached, it lasts as long as the form: a dialog closed without signing in drops both.
        added.detach();
    }

    /// `draft` signed in with `client` from the add dialog.
    fn added(
        &mut self,
        draft: &Account,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(registry), Some(saved)) = (&self.registry, self.saved.clone()) else {
            return;
        };
        let user = client.session().map(|session| session.user_id);
        let already = std::iter::once(&self.screen)
            .chain(self.behind.iter().filter_map(|(_, screen)| screen.as_ref()))
            .filter_map(client_of)
            .any(|held| {
                held.base_url() == client.base_url()
                    && held.session().map(|session| session.user_id) == user
            });
        let account = Account {
            id: draft.id.clone(),
            server_url: client.base_url().to_owned(),
        };
        let refusal = if already {
            Some(tr::accounts::already())
        } else if !registry.add(&Self::chosen_server(&saved), account.clone()) {
            Some(tr::accounts::full())
        } else {
            None
        };
        if let Some(refusal) = refusal {
            // The session just made is of no account held, so it ends here.
            forget_device(&saved, &account);
            cx.spawn(async move |_, _| client.logout().await).detach();
            window.push_notification(Notification::new().message(refusal), cx);
            return;
        }
        let screen = Self::home(&saved.for_account(&account), client, window, cx);
        self.behind.push((account.clone(), Some(screen)));
        self.switch_to(&account.id, window, cx);
    }

    /// Signs the account held as `id` out at home and at every deployment it uses from there,
    /// then lets go of it ([`Root::forget_account`]).
    fn sign_out_account(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.end_account(id, false, window, cx);
    }

    /// Ends the sessions of the account held as `id`, its screen kept until they have ended,
    /// as a home let go of disconnects from its other deployments without signing out there.
    /// Once ended, it is let go of: at once when `dropped`, as turning several accounts off
    /// drops every account behind, and else as [`Root::forget_account`] decides.
    fn end_account(
        &mut self,
        id: &str,
        dropped: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((account, _)) = self.held(id) else {
            return;
        };
        let home = self
            .screen_of(id)
            .and_then(|screen| home_of(screen).cloned());
        let client = self
            .screen_of(id)
            .and_then(|screen| client_of(screen).cloned());
        let signing_out = home.map(|home| home.read(cx).account_deployments().sign_out_all());
        cx.spawn_in(window, async move |root, cx| {
            if let Some(signing_out) = signing_out {
                signing_out.await;
            }
            if let Some(client) = client {
                client.logout().await;
            }
            let _ = root.update_in(cx, |root, window, cx| {
                if dropped {
                    if let Some(saved) = &root.saved {
                        forget_device(saved, &account);
                    }
                    root.behind.retain(|(held, _)| held.id != account.id);
                    root.note_accounts(cx);
                } else {
                    root.forget_account(&account, window, cx);
                }
            });
        })
        .detach();
    }

    /// Lets go of `account` once it is signed out: with others held it is no longer held, and
    /// alone it stays to sign in to again. The window moves to the next account signed in, or
    /// the first, if it was in front.
    fn forget_account(&mut self, account: &Account, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(registry), Some(saved)) = (&self.registry, self.saved.clone()) else {
            return;
        };
        let chosen = Self::chosen_server(&saved);
        if registry.state(&chosen).accounts.len() < 2 {
            return;
        }
        registry.remove(&chosen, &account.id);
        forget_device(&saved, account);
        if self.front.id == account.id {
            let next = self
                .behind
                .iter()
                .find(|(_, screen)| screen.is_some())
                .or(self.behind.first())
                .map(|(next, _)| next.id.clone());
            if let Some(next) = next {
                self.switch_to(&next, window, cx);
            }
        }
        self.behind.retain(|(held, _)| held.id != account.id);
        self.note_accounts(cx);
    }

    /// Turns several accounts on, or off, signing out every account but the one in front.
    fn set_several(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(registry), Some(saved)) = (&self.registry, self.saved.clone()) else {
            return;
        };
        let chosen = Self::chosen_server(&saved);
        if on {
            registry.enable(&chosen);
        } else {
            saved.keep_alone(registry, &chosen, &self.front.id);
            let others: Vec<String> = self
                .behind
                .iter()
                .map(|(account, _)| account.id.clone())
                .collect();
            for id in others {
                self.end_account(&id, true, window, cx);
            }
        }
        self.note_accounts(cx);
    }
}
