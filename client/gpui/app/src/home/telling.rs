//! Telling the account of what arrives on every deployment it uses (`NotifyOnMessages.tsx`,
//! `PlaySounds.tsx`): a message its notification settings ask to be told of (the sync's
//! `notifies`), and a plugin's notice, which the server sends only where those settings would
//! tell of a message that tags them. Nothing is told in do not disturb (the home's, which holds
//! on every deployment), nor of the conversation the user is looking at; otherwise the chime
//! plays (`NOTIFICATION_SOUNDS`), and, where notifications are on and allowed
//! (`notify::shows`), the system's notification shows, which opens the message, its thread, or
//! a notice's channel when clicked, bringing this account to the front.
//!
//! A message's notification says what its deployment says one says (`Sync::notification_text`,
//! as a phone's does), read only once it is known the notification will show, within the
//! deployment's budget of readings (`ReadBudget`) and for at most `SERVER_TEXT_WAIT`; past
//! either, the app's own wording (`announce::notification`). A notification that waited shows
//! only if its message is still there and it would still show. With several accounts on, each
//! names the account it is for.
//!
//! Each deployment's event stream lost past `DISCONNECTED_GRACE` is heard, and heard back
//! (`ConnectionSounds`), through the speaker notification sounds play through.

use super::Home;
use crate::notify::{self, Told as Shown};
use crate::sounds::{Sound, notification_output};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::net::Runtime as _;
use aspen_client_core::notifications::{
    ConnectionSounds, ConnectionStep, DISCONNECTED_GRACE, ReadBudget, SERVER_TEXT_WAIT,
    message_body,
};
use aspen_client_core::plugins::plugin_text;
use aspen_client_core::preferences::NOTIFICATION_SOUNDS;
use aspen_client_core::route::Destination;
use aspen_client_core::sync::{
    FailureCause, PluginNotice, Status, Sync, UploadKey, UploadState, WeakSync,
};
use aspen_wire::ChannelId;
use aspen_wire::message_enum::Message;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// What may be told of.
pub(super) enum Told {
    Message(Box<Message>, WeakSync),
    Notice(Box<PluginNotice>, WeakSync),
}

/// What telling keeps between arrivals.
#[derive(Default)]
pub(super) struct Telling {
    /// Each deployment's budget of readings of its wording of a message, by domain (`None` for
    /// the home).
    budgets: HashMap<Option<String>, ReadBudget>,
    /// Each deployment's connection, as heard.
    connections: Vec<Connection>,
    /// The uploads of sent messages, by deployment and key, whose failure has been told and
    /// still stands (`tell_upload_failures`).
    failed_uploads: HashSet<(String, UploadKey)>,
}

struct Connection {
    sync: WeakSync,
    sounds: ConnectionSounds,
    /// Waiting out [`DISCONNECTED_GRACE`].
    grace: Option<Task<()>>,
}

impl Home {
    /// The domain of `sync`'s deployment, `None` for the home; `None` overall for a sync that is
    /// not this account's any more.
    fn domain_of(&self, sync: &Sync) -> Option<Option<String>> {
        if sync.is(&self.home_sync) {
            return Some(None);
        }
        self.deployments
            .list()
            .into_iter()
            .find(|deployment| deployment.sync.as_ref().is_some_and(|held| held.is(sync)))
            .map(|deployment| Some(deployment.domain))
    }

    /// Whether nothing may tell of `channel` of the deployment named `domain` now: do not
    /// disturb, or the user looking at it, in the window in front, this account in front, that
    /// deployment shown, and the channel, or the thread beside it, open.
    fn quiet(
        &self,
        domain: &Option<String>,
        channel: ChannelId,
        window: &Window,
        cx: &App,
    ) -> bool {
        if self.home_sync.store().do_not_disturb() {
            return true;
        }
        let open = self.personal.is_none()
            && self.admin.is_none()
            && (self.channel == Some(channel)
                || self
                    .thread
                    .as_ref()
                    .is_some_and(|thread| thread.read(cx).thread() == Some(channel)));
        window.is_window_active() && self.in_front.get() && self.shown == *domain && open
    }

    /// Plays the chime, where the account asks for it; a phone's only while the app shows, as
    /// its own notification sounds while it does not.
    fn chime(&self, window: &Window, cx: &mut App) {
        let phone = cfg!(any(target_os = "android", target_os = "ios"));
        if self.home_sync.preferences().device(&NOTIFICATION_SOUNDS)
            && (!phone || window.is_window_active())
        {
            crate::sounds::play(Sound::Chime, &notification_output(&self.home_sync), cx);
        }
    }

    /// `title`, naming the account it is for while several accounts are on.
    fn titled(&self, title: String, cx: &App) -> String {
        if !self.accounts.enabled(cx) {
            return title;
        }
        match self.home_sync.store().me() {
            Some(me) => tr::accounts::notification_title(&title, shown_name(me)),
            None => title,
        }
    }

    /// Brings this account to the front and shows `destination` of the deployment named
    /// `domain`, if the account is still signed in there.
    fn opener(
        &self,
        domain: Option<String>,
        destination: Destination,
        cx: &mut Context<Self>,
    ) -> notify::Open {
        let (home, accounts) = (cx.entity().downgrade(), self.accounts.clone());
        Rc::new(move |window, cx| {
            accounts.bring_forward(window, cx);
            let _ = home.update(cx, |home, cx| {
                if home.show_deployment(domain.as_deref(), window, cx) {
                    home.go(destination.clone(), window, cx);
                }
            });
        })
    }

    pub(super) fn tell(&mut self, told: Told, window: &mut Window, cx: &mut Context<Self>) {
        match told {
            Told::Message(message, from) => self.tell_message(*message, &from, window, cx),
            Told::Notice(notice, from) => self.tell_notice(*notice, &from, window, cx),
        }
    }

    fn tell_message(
        &mut self,
        message: Message,
        from: &WeakSync,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sync) = from.upgrade() else {
            return;
        };
        let Some(domain) = self.domain_of(&sync) else {
            return;
        };
        let channel = message.channel_id;
        if self.quiet(&domain, channel, window, cx) {
            return;
        }
        self.chime(window, cx);
        if !notify::shows(&self.home_sync) {
            return;
        }
        let ((title, body), destination) = {
            let store = sync.store();
            let held = store.channel(channel);
            let parent = held.and_then(|held| held.parent_channel);
            let place = parent.map_or(held, |parent| store.channel(parent));
            let community = place.and_then(|place| place.community);
            let destination = match parent {
                None => Destination::Channel {
                    community,
                    channel,
                    message: Some(message.id),
                    thread: None,
                },
                Some(parent) => Destination::Channel {
                    community,
                    channel: parent,
                    message: None,
                    thread: Some(channel),
                },
            };
            (crate::announce::notification(&message, &store), destination)
        };
        let shown = Shown {
            title: self.titled(title, cx),
            body,
            tag: format!(
                "{}/{}/{channel}/{}",
                self.accounts.account(),
                domain.as_deref().unwrap_or(""),
                message.id
            ),
            open: self.opener(domain.clone(), destination, cx),
        };
        let now = self.io.now_ms();
        if !self
            .telling
            .budgets
            .entry(domain.clone())
            .or_default()
            .take(now)
        {
            notify::show(shown, window, cx);
            return;
        }
        let (id, io) = (message.id, self.io.clone());
        cx.spawn_in(window, async move |home, cx| {
            let body = message_body(
                sync.notification_text(id),
                shown.body.clone(),
                io.sleep(SERVER_TEXT_WAIT),
            )
            .await;
            let _ = home.update_in(cx, |home, window, cx| {
                if sync.store().message(id).is_none()
                    || home.quiet(&domain, channel, window, cx)
                    || !notify::shows(&home.home_sync)
                {
                    return;
                }
                notify::show(Shown { body, ..shown }, window, cx);
            });
        })
        .detach();
    }

    fn tell_notice(
        &mut self,
        notice: PluginNotice,
        from: &WeakSync,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sync) = from.upgrade() else {
            return;
        };
        let Some(domain) = self.domain_of(&sync) else {
            return;
        };
        // A notice from a plugin the catalogue does not hold yet is not told, as the TypeScript
        // client's `NotifyOnMessages` does not tell it: the sync reads the catalogue again on
        // it (`names_unknown_plugin`), and a notice with no plugin's name has none to show.
        let Some((title, body)) = sync
            .store()
            .plugin(&notice.plugin)
            .map(|plugin| (plugin.name.clone(), plugin_text(plugin, &notice.text)))
        else {
            log::warn!(
                "a notice from plugin {} went untold: the catalogue does not hold it",
                notice.plugin
            );
            return;
        };
        if self.quiet(&domain, notice.channel, window, cx) {
            return;
        }
        self.chime(window, cx);
        if !notify::shows(&self.home_sync) {
            return;
        }
        let destination = match (notice.parent_channel, notice.message) {
            (Some(parent), _) => Destination::Channel {
                community: notice.community,
                channel: parent,
                message: None,
                thread: Some(notice.channel),
            },
            (None, message) => Destination::Channel {
                community: notice.community,
                channel: notice.channel,
                message,
                thread: None,
            },
        };
        let shown = Shown {
            title: self.titled(title, cx),
            body,
            tag: format!(
                "{}/{}/notice/{}",
                self.accounts.account(),
                domain.as_deref().unwrap_or(""),
                notice.id
            ),
            open: self.opener(domain, destination, cx),
        };
        notify::show(shown, window, cx);
    }

    /// The deployment of `from` moved to `status`: its connection's sound, or the wait for it,
    /// as `ConnectionSounds` says.
    pub(super) fn follow_connection(
        &mut self,
        status: Status,
        from: &WeakSync,
        cx: &mut Context<Self>,
    ) {
        self.telling
            .connections
            .retain(|connection| connection.sync.upgrade().is_some());
        let Some(sync) = from.upgrade() else {
            return;
        };
        let connections = &mut self.telling.connections;
        let at = match connections
            .iter()
            .position(|connection| connection.sync.upgrade().is_some_and(|held| held.is(&sync)))
        {
            Some(at) => at,
            None => {
                connections.push(Connection {
                    sync: from.clone(),
                    sounds: ConnectionSounds::new(Status::Bootstrapping),
                    grace: None,
                });
                connections.len() - 1
            }
        };
        match connections[at].sounds.moved(status) {
            ConnectionStep::Nothing => {}
            ConnectionStep::Wait => {
                let (io, from) = (self.io.clone(), from.clone());
                connections[at].grace = Some(cx.spawn(async move |home, cx| {
                    io.sleep(DISCONNECTED_GRACE).await;
                    let _ = home.update(cx, |home, cx| home.grace_passed(&from, cx));
                }));
            }
            ConnectionStep::CallOff => connections[at].grace = None,
            ConnectionStep::Play(sound) => self.play_connection_sound(sound, cx),
        }
    }

    fn grace_passed(&mut self, from: &WeakSync, cx: &mut Context<Self>) {
        let Some(sync) = from.upgrade() else {
            return;
        };
        let heard = self
            .telling
            .connections
            .iter_mut()
            .find(|connection| connection.sync.upgrade().is_some_and(|held| held.is(&sync)))
            .and_then(|connection| connection.sounds.grace_passed());
        if let Some(sound) = heard {
            self.play_connection_sound(sound, cx);
        }
    }

    /// Logged, since what is heard of a connection is otherwise known only to whoever hears it.
    fn play_connection_sound(&self, sound: Sound, cx: &mut Context<Self>) {
        log::info!("a deployment's connection sound: {sound:?}");
        crate::sounds::play(sound, &notification_output(&self.home_sync), cx);
    }
}

impl Home {
    /// Tells the account, wherever it is, that a message it sent will not be posted because one
    /// of its files failed to upload (`uploadFailures.ts`): the message says so itself at the
    /// foot of its channel, which the account may have left. A file that fails in a message box
    /// is the box's to say, and one cut off by the app closing is said where it is found, so
    /// neither is told here. One tried again that fails again is told again.
    pub(super) fn tell_upload_failures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut failing = HashSet::new();
        let mut tell = Vec::new();
        for sync in self.every_sync() {
            let deployment = sync.client().base_url().to_owned();
            for upload in sync.uploads() {
                let failed_here = match upload.state {
                    UploadState::Failed { cause, .. } => match cause {
                        FailureCause::Refused | FailureCause::Unreachable => true,
                        FailureCause::Interrupted => false,
                    },
                    UploadState::Uploading { .. } => false,
                };
                if !upload.detached || !failed_here {
                    continue;
                }
                let key = (deployment.clone(), upload.key);
                if !self.telling.failed_uploads.contains(&key) {
                    tell.push(upload.name.clone());
                }
                failing.insert(key);
            }
        }
        self.telling.failed_uploads = failing;
        for name in tell {
            window.push_notification(
                Notification::new().message(tr::pending::failed_elsewhere(&name)),
                cx,
            );
        }
    }
}
