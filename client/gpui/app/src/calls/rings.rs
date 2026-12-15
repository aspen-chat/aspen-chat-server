//! DM calls' rings (`IncomingCall.tsx`, `DmCall.tsx`). A call started in a DM or group DM rings
//! its other people until each joins or declines, the call ends, or the ring's `until` passes,
//! which ends it with no event, so every reader judges it by the deployment's clock
//! (`Client::server_now_ms`): a device whose own clock is wrong rings as long as the rest.
//!
//! What is rung shows three ways: the first ring of the user still in force opens the incoming
//! call dialog, with the ringtone unless the DM is muted, and nothing rings the user in do not
//! disturb; the people a call rings who have not joined are tiles on its screen; and while the
//! user is connected to a call that rings someone else, the dial tone plays under it.
//! [`Rings::follow`] decides all three again whenever the store changes and when the next ring
//! runs out.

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

/// The rings the window shows, followed as they change and as they run out.
#[derive(Default)]
pub struct Rings {
    /// Wakes the window when the next ring runs out.
    wake: Option<Task<()>>,
    /// When `wake` wakes, by the deployment's clock.
    waking_at: Option<i64>,
    #[cfg(calls)]
    incoming: incoming::Incoming,
}

impl Rings {
    /// Decides again what rings show: the incoming call, its ringtone, and the dial tone, and
    /// follows them again (`Home::follow_rings`) when the next ring among the user's own and
    /// those of `channels` (the DM open and the call joined) runs out, so its tile and its
    /// sounds go with it.
    pub fn follow(
        &mut self,
        sync: &Sync,
        #[cfg(calls)] calls: &Entity<super::live::Calls>,
        #[cfg(calls)] answered: incoming::Answered,
        channels: &[ChannelId],
        window: &mut Window,
        cx: &mut Context<Home>,
    ) {
        #[cfg(calls)]
        {
            self.incoming.follow(sync, answered, window, cx);
            let dial_tone = calls.read(cx).channel().is_some_and(|channel| {
                calls.read(cx).state().status == voice_client::state::CallStatus::Connected
                    && rings_another(sync, channel)
            });
            let ringtone = self.incoming.ringing(sync);
            calls.update(cx, |calls, cx| calls.loop_rings(ringtone, dial_tone, cx));
        }
        let next = next_end(sync, channels);
        if next == self.waking_at {
            return;
        }
        self.waking_at = next;
        self.wake = next.map(|until| {
            let wait = until.saturating_sub(sync.client().server_now_ms()).max(0) as u64;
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
    //! of the decline or the join.

    use super::in_force;
    use crate::avatar::{AvatarSize, avatar};
    use crate::dialogs::{self, Enter};
    use crate::icons::Icon;
    use aspen_client_core::dms::dm_title_of;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::identity::shown_name;
    use aspen_client_core::sync::Sync;
    use aspen_wire::channel::ChannelType;
    use aspen_wire::message_enum::VoiceRing;
    use aspen_wire::{ChannelId, VoiceSessionId};
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogId;
    use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
    use gpui_kit::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Told of each answer once the dialog has closed: the DM accepted, to open and join its
    /// call, or `None` for a decline; either way the rings are followed again, so the ringtone
    /// stops at once.
    pub type Answered = Rc<dyn Fn(Option<ChannelId>, &mut Window, &mut App)>;

    #[derive(Default)]
    pub(super) struct Incoming {
        /// The ring the dialog shows, and the dialog.
        pub(super) shown: Option<(VoiceSessionId, DialogId)>,
        /// The ring last answered here, shared with the dialog's buttons.
        answered: Rc<Cell<Option<VoiceSessionId>>>,
    }

    impl Incoming {
        /// The ring that rings the user now: the first still in force not answered here, none in
        /// do not disturb.
        fn current(&self, sync: &Sync) -> Option<VoiceRing> {
            let store = sync.store();
            if store.do_not_disturb() {
                return None;
            }
            let now = sync.client().server_now_ms();
            let answered = self.answered.get();
            store
                .my_rings()
                .into_iter()
                .find(|ring| in_force(ring, now) && Some(ring.session) != answered)
                .cloned()
        }

        /// Whether the ringtone plays: a ring shows, from a DM the user has not muted.
        pub(super) fn ringing(&self, sync: &Sync) -> bool {
            self.current(sync)
                .is_some_and(|ring| sync.store().mute(ring.channel).is_none())
        }

        /// Opens the dialog for the ring that rings the user now, closing the one for a ring
        /// that no longer does.
        pub(super) fn follow(
            &mut self,
            sync: &Sync,
            answered: Answered,
            window: &mut Window,
            cx: &mut App,
        ) {
            let current = self.current(sync);
            let session = current.as_ref().map(|ring| ring.session);
            if self.shown.map(|(shown, _)| shown) == session {
                return;
            }
            if let Some((_, dialog)) = self.shown.take() {
                window.close_dialog_by_id(dialog, cx);
            }
            if let Some(ring) = current {
                let dialog = open(
                    sync,
                    ring.clone(),
                    self.answered.clone(),
                    answered,
                    window,
                    cx,
                );
                self.shown = Some((ring.session, dialog));
            }
        }
    }

    fn open(
        sync: &Sync,
        ring: VoiceRing,
        answered: Rc<Cell<Option<VoiceSessionId>>>,
        told: Answered,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        let sync = sync.clone();
        let channel = ring.channel;
        // Marks the ring answered, sends a decline, and tells of the answer; the dialog has
        // closed already.
        let answer = {
            let sync = sync.clone();
            Rc::new(move |accepted: bool, window: &mut Window, cx: &mut App| {
                answered.set(Some(ring.session));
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
                told(accepted.then_some(channel), window, cx);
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
                (
                    tr::voice::incoming_call(name.clone()),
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
                                        .flex_1()
                                        .icon(Icon::PhoneX)
                                        .label(tr::voice::decline())
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                            declined(false, window, cx);
                                        }),
                                )
                                .child(
                                    Button::new("incoming-accept")
                                        .primary()
                                        .flex_1()
                                        .icon(Icon::Phone)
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
