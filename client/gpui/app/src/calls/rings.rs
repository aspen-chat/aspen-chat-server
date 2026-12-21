//! DM calls' rings (`IncomingCall.tsx`, `DmCall.tsx`). A call started in a DM or group DM rings
//! its other people until each joins or declines, the call ends, or the ring's `until` passes,
//! which ends it with no event, so every reader judges it by the deployment's clock
//! (`Client::server_now_ms`): a device whose own clock is wrong rings as long as the rest.
//!
//! What is rung shows three ways: the first ring of the user still in force, on any deployment
//! the account uses (the home's first), opens the incoming call dialog, read through that
//! deployment's sync, with the ringtone unless the DM is muted, and nothing rings the user in do
//! not disturb, by the home's answer; the people a call rings who have not joined are tiles on
//! its screen; and while the user is connected to a call that rings someone else, the dial tone
//! plays under it. [`Rings::follow`] decides all three again whenever a store changes and when
//! the next ring runs out.

use crate::home::Home;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::VoiceRing;
use aspen_wire::{ChannelId, UserId};
use gpui_kit::*;
use std::time::Duration;

/// Whether `ring` still rings at `server_now_ms`, the deployment's time (`ringing.ts`).
pub fn in_force(ring: &VoiceRing, server_now_ms: i64) -> bool {
    ring.until.timestamp_millis() > server_now_ms
}

/// Who `channel`'s call still rings and is not in it, in the order the store holds them.
pub fn rung(sync: &Sync, channel: ChannelId) -> Vec<UserId> {
    let now = sync.client().server_now_ms();
    let store = sync.store();
    let voice = store.channel_voice(channel);
    voice
        .rings
        .iter()
        .filter(|ring| {
            in_force(ring, now)
                && !voice
                    .participants
                    .iter()
                    .any(|participant| participant.user == ring.user)
        })
        .map(|ring| ring.user)
        .collect()
}

/// When the next of the rings that show runs out, by the deployment's clock: the user's own and
/// those of the calls in `channels`.
fn next_end(sync: &Sync, channels: &[ChannelId]) -> Option<i64> {
    let now = sync.client().server_now_ms();
    let store = sync.store();
    let mine = store.my_rings();
    let theirs = channels
        .iter()
        .flat_map(|channel| store.channel_voice(*channel).rings);
    mine.into_iter()
        .chain(theirs)
        .filter(|ring| in_force(ring, now))
        .map(|ring| ring.until.timestamp_millis())
        .min()
}

/// One deployment whose rings show.
pub struct RingSource {
    /// Its domain; `None` for the home.
    pub domain: Option<String>,
    pub sync: Sync,
    /// The channels whose rings show beside the user's own there: the DM open and the call
    /// joined.
    pub channels: Vec<ChannelId>,
    /// Its calls, once made, whose call joined plays the dial tone while it rings someone.
    #[cfg(calls)]
    pub calls: Option<Entity<super::live::Calls>>,
}

/// What [`Rings::follow`] decides by.
pub struct Ringing<'a> {
    /// Every deployment the account is signed in to, the home's first.
    pub sources: &'a [RingSource],
    /// Whether nothing rings the user: the home's do not disturb.
    #[cfg(calls)]
    pub quiet: bool,
    /// The home's calls, which the ringtone and the dial tone play through.
    #[cfg(calls)]
    pub sounds: Entity<super::live::Calls>,
    #[cfg(calls)]
    pub answered: incoming::Answered,
    /// The account's name, which the dialog says while several accounts are held.
    #[cfg(calls)]
    pub account: Option<String>,
    /// The account's key among those held, which names its rings' notifications apart from
    /// another account's.
    #[cfg(calls)]
    pub account_key: String,
    /// Whether the system's notifications show (`notify::shows`, by the home's preferences).
    #[cfg(calls)]
    pub notifications: bool,
}

/// The ring whose end the window wakes at: the deployment's domain, and the end by its clock.
type Waking = (Option<String>, i64);

/// The rings the window shows, followed as they change and as they run out.
#[derive(Default)]
pub struct Rings {
    /// Wakes the window when the next ring runs out.
    wake: Option<Task<()>>,
    /// The ring `wake` wakes at the end of.
    waking_at: Option<Waking>,
    #[cfg(calls)]
    incoming: incoming::Incoming,
}

impl Rings {
    /// Decides again what rings show: the incoming call, its ringtone, and the dial tone, and
    /// follows them again (`Home::follow_rings`) when the next ring among the user's own and
    /// those of each source's channels runs out, so its tile and its sounds go with it.
    pub fn follow(&mut self, ringing: Ringing, window: &mut Window, cx: &mut Context<Home>) {
        let Ringing { sources, .. } = ringing;
        #[cfg(calls)]
        {
            let Ringing {
                quiet,
                sounds,
                answered,
                account,
                account_key,
                notifications,
                ..
            } = ringing;
            self.incoming.follow(
                sources,
                incoming::Told {
                    quiet,
                    answered,
                    account,
                    account_key,
                    notifications,
                },
                window,
                cx,
            );
            let dial_tone = sources.iter().any(|source| {
                source.calls.as_ref().is_some_and(|calls| {
                    let calls = calls.read(cx);
                    calls.channel().is_some_and(|channel| {
                        super::live::connected(calls.state().status)
                            && rings_another(&source.sync, channel)
                    })
                })
            });
            let ringtone = self.incoming.ringing(sources, quiet);
            sounds.update(cx, |calls, cx| calls.loop_rings(ringtone, dial_tone, cx));
        }
        // The soonest end, each judged by its own deployment's clock.
        let next = sources
            .iter()
            .filter_map(|source| {
                let until = next_end(&source.sync, &source.channels)?;
                let wait = until.saturating_sub(source.sync.client().server_now_ms());
                Some((wait, (source.domain.clone(), until)))
            })
            .min_by_key(|(wait, _)| *wait);
        let waking = next.as_ref().map(|(_, waking)| waking.clone());
        if waking == self.waking_at {
            return;
        }
        self.waking_at = waking;
        self.wake = next.map(|(wait, _)| {
            let wait = wait.max(0) as u64;
            cx.spawn_in(window, async move |home, cx| {
                // A little past the end, so the ring reads as over when the window looks.
                cx.background_executor()
                    .timer(Duration::from_millis(wait + 50))
                    .await;
                let _ = home.update_in(cx, |home, window, cx| {
                    home.rings.woke();
                    home.follow_rings(window, cx);
                    cx.notify();
                });
            })
        });
    }

    /// The window's dialogs were closed, the incoming call's among them: the next
    /// [`Rings::follow`] opens it again while its ring still rings.
    pub(crate) fn dialogs_closed(&mut self) {
        #[cfg(calls)]
        {
            self.incoming.shown = None;
        }
    }

    /// Forgets the time it wakes at, so the next [`Rings::follow`] sets the wake again.
    fn woke(&mut self) {
        self.waking_at = None;
        self.wake = None;
    }
}

/// Whether `channel`'s call still rings someone other than the user who has not joined it.
#[cfg(calls)]
fn rings_another(sync: &Sync, channel: ChannelId) -> bool {
    let me = sync.store().my_user_id();
    rung(sync, channel).into_iter().any(|user| Some(user) != me)
}

#[cfg(calls)]
pub mod incoming {
    //! The incoming call dialog: who calls and from where, Decline (Escape too) and Accept,
    //! which opens the DM and joins its call. It has no close button: answering is the way out.
    //! A ring answered here shows no more, though the store holds it until the server's event
    //! of the decline or the join. While the window is not the one in front, a ring also posts
    //! one system notification (`IncomingCall.tsx`'s `postRingNotification`), unless the DM is
    //! muted or the caller is not known yet, and it is taken back once the ring stops showing.

    use super::{RingSource, in_force};
    use crate::avatar::{AvatarSize, avatar};
    use crate::dialogs::{self, Enter};
    use crate::icons::Icon;
    use crate::layout::BesideLarge as _;
    use aspen_client_core::dms::dm_title_of;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::identity::shown_name;
    use aspen_client_core::sync::Sync;
    use aspen_wire::channel::ChannelType;
    use aspen_wire::message_enum::VoiceRing;
    use aspen_wire::{ChannelId, VoiceSessionId};
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogId;
    use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
    use gpui_kit::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Told of each answer once the dialog has closed: the DM accepted, by its deployment's
    /// domain (`None` for the home) and its id, to open and join its call, or `None` for a
    /// decline; either way the rings are followed again, so the ringtone stops at once.
    pub type Answered = Rc<dyn Fn(Option<(Option<String>, ChannelId)>, &mut Window, &mut App)>;

    /// A ring by the domain of its deployment (`None` for the home) and its session there.
    type RingKey = (Option<String>, VoiceSessionId);

    /// How a ring is told of, beside the sources it rings on.
    pub(super) struct Told {
        /// Whether nothing rings the user: the home's do not disturb.
        pub quiet: bool,
        pub answered: Answered,
        /// The account's name, which the dialog and the notification say while several
        /// accounts are held.
        pub account: Option<String>,
        pub account_key: String,
        /// Whether the system's notifications show.
        pub notifications: bool,
    }

    #[derive(Default)]
    pub(super) struct Incoming {
        /// The ring the dialog shows, and the dialog.
        pub(super) shown: Option<(RingKey, DialogId)>,
        /// The ring last answered here, shared with the dialog's buttons.
        answered: Rc<RefCell<Option<RingKey>>>,
        /// The tag of the system notification posted for the ring showing, once posted.
        posted: Option<String>,
    }

    impl Incoming {
        /// The ring that rings the user now, with the source it rings on: the first still in
        /// force by its deployment's clock and not answered here, the home's first; none while
        /// `quiet`.
        fn current<'a>(
            &self,
            sources: &'a [RingSource],
            quiet: bool,
        ) -> Option<(&'a RingSource, VoiceRing)> {
            if quiet {
                return None;
            }
            let answered = self.answered.borrow();
            sources.iter().find_map(|source| {
                let now = source.sync.client().server_now_ms();
                let store = source.sync.store();
                store
                    .my_rings()
                    .into_iter()
                    .find(|ring| {
                        in_force(ring, now)
                            && answered.as_ref() != Some(&(source.domain.clone(), ring.session))
                    })
                    .map(|ring| (source, ring.clone()))
            })
        }

        /// Whether the ringtone plays: a ring shows, from a DM the user has not muted.
        pub(super) fn ringing(&self, sources: &[RingSource], quiet: bool) -> bool {
            self.current(sources, quiet)
                .is_some_and(|(source, ring)| source.sync.store().mute(ring.channel).is_none())
        }

        /// Opens the dialog for the ring that rings the user now, closing the one for a ring
        /// that no longer does, and tells of it in a system notification while the window is
        /// not in front.
        pub(super) fn follow(
            &mut self,
            sources: &[RingSource],
            told: Told,
            window: &mut Window,
            cx: &mut App,
        ) {
            let Told {
                quiet,
                answered,
                account,
                account_key,
                notifications,
            } = told;
            let current = self.current(sources, quiet);
            let key = current
                .as_ref()
                .map(|(source, ring)| (source.domain.clone(), ring.session));
            let tag = key.as_ref().map(|(domain, session)| {
                format!(
                    "ring/{account_key}/{}/{session}",
                    domain.as_deref().unwrap_or("")
                )
            });
            if let Some(posted) = self.posted.take_if(|posted| Some(&*posted) != tag.as_ref()) {
                crate::notify::withdraw(&posted, window, cx);
            }
            if let (Some((source, ring)), Some(tag)) = (&current, tag)
                && self.posted.is_none()
                && notifications
                && !window.is_window_active()
                && let Some(title) = notification_title(&source.sync, ring, account.as_deref())
            {
                crate::notify::show(
                    crate::notify::Told {
                        title,
                        body: tr::voice::incoming_call_body(),
                        tag: tag.clone(),
                        // The notification brings the window to the front, where the dialog
                        // answers the ring.
                        open: Rc::new(|_, _| {}),
                    },
                    window,
                    cx,
                );
                self.posted = Some(tag);
            }
            if self.shown.as_ref().map(|(shown, _)| shown) == key.as_ref() {
                return;
            }
            if let Some((_, dialog)) = self.shown.take() {
                window.close_dialog_by_id(dialog, cx);
            }
            if let (Some((source, ring)), Some(key)) = (current, key) {
                let dialog = open(
                    &source.sync,
                    key.clone(),
                    ring,
                    self.answered.clone(),
                    answered,
                    account,
                    window,
                    cx,
                );
                self.shown = Some((key, dialog));
            }
        }
    }

    /// The title of `ring`'s notification, the dialog's heading; none while its caller is not
    /// known, so the title never changes, or its DM is muted, which rings silently.
    fn notification_title(sync: &Sync, ring: &VoiceRing, account: Option<&str>) -> Option<String> {
        let store = sync.store();
        if store.mute(ring.channel).is_some() {
            return None;
        }
        let heading = tr::voice::incoming_call(shown_name(store.user(ring.caller)?).to_owned());
        Some(match account {
            Some(account) => tr::accounts::notification_title(heading, account),
            None => heading,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the ring, where it rings, how its answer is told, and the window"
    )]
    pub(crate) fn open(
        sync: &Sync,
        key: RingKey,
        ring: VoiceRing,
        answered: Rc<RefCell<Option<RingKey>>>,
        told: Answered,
        account: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        let sync = sync.clone();
        let channel = ring.channel;
        let domain = key.0.clone();
        // Marks the ring answered, sends a decline, and tells of the answer; the dialog has
        // closed already.
        let answer = {
            let sync = sync.clone();
            Rc::new(move |accepted: bool, window: &mut Window, cx: &mut App| {
                *answered.borrow_mut() = Some(key.clone());
                if !accepted {
                    let sync = sync.clone();
                    cx.foreground_executor()
                        .spawn(async move {
                            if let Err(error) = sync.decline_call(channel).await {
                                log::warn!("declining the call in {channel:?} failed: {error}");
                            }
                        })
                        .detach();
                }
                told(accepted.then(|| (domain.clone(), channel)), window, cx);
            })
        };
        dialogs::open(window, cx, Enter::Nothing, move |dialog, _, cx| {
            let (heading, place, name, icon) = {
                let store = sync.store();
                let caller = store.user(ring.caller);
                let name = caller.map_or_else(tr::unknown_user, |user| shown_name(user).to_owned());
                let place = match store.channel(channel) {
                    Some(dm) if dm.ty == ChannelType::GroupDm => {
                        tr::voice::incoming_group_call(dm_title_of(&store, dm))
                    }
                    Some(_) | None => tr::voice::incoming_direct_call(),
                };
                let heading = tr::voice::incoming_call(name.clone());
                (
                    match &account {
                        Some(account) => tr::accounts::notification_title(heading, account),
                        None => heading,
                    },
                    place,
                    name,
                    caller.and_then(|user| user.icon),
                )
            };
            let (cancelled, declined, accepted) = (answer.clone(), answer.clone(), answer.clone());
            dialog
                .title(heading)
                .close_button(false)
                .overlay_closable(false)
                .w(px(320.))
                // Back would decline by accident, where the ring can wait.
                .closes_on_back(false)
                // Escape declines, as the TypeScript client's overlay does.
                .on_cancel(move |_, window, cx| {
                    cancelled(false, window, cx);
                    true
                })
                .child(
                    v_flex()
                        .items_center()
                        .gap_3()
                        .child(avatar(&name, icon, AvatarSize::Lg, &sync, cx))
                        .child(div().text_sm().child(place))
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(
                                    Button::new("incoming-decline")
                                        .danger()
                                        .beside_large()
                                        .flex_1()
                                        .icon(Icon::PhoneX.sized(18.))
                                        .label(tr::voice::decline())
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                            declined(false, window, cx);
                                        }),
                                )
                                .child(
                                    Button::new("incoming-accept")
                                        .primary()
                                        .large()
                                        .flex_1()
                                        .icon(Icon::Phone.sized(18.))
                                        .label(tr::voice::accept())
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                            accepted(true, window, cx);
                                        }),
                                ),
                        ),
                )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::in_force;
    use aspen_wire::message_enum::VoiceRing;
    use aspen_wire::{ChannelId, UserId, VoiceSessionId};
    use uuid::Uuid;

    fn ring_until(until_ms: i64) -> VoiceRing {
        VoiceRing {
            session: VoiceSessionId(Uuid::nil()),
            user: UserId(Uuid::nil()),
            channel: ChannelId(Uuid::nil()),
            caller: UserId(Uuid::nil()),
            until: chrono::DateTime::from_timestamp_millis(until_ms).unwrap(),
        }
    }

    #[test]
    fn a_ring_rings_until_its_end_and_not_at_it() {
        let ring = ring_until(1_000_000);
        assert!(in_force(&ring, 0));
        assert!(in_force(&ring, 999_999));
        assert!(!in_force(&ring, 1_000_000));
        assert!(!in_force(&ring, 1_000_001));
    }
}
