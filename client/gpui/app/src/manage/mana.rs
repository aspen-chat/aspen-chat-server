//! A text channel's mana settings (`ChannelManaDialog` in `ChannelDialogs.tsx`), opened from its
//! menu by holders of Manage channels: how much mana it earns back a second and how much it
//! holds, each left empty to follow the deployment's, which is also the most it may be and which
//! each field's placeholder names once the deployment's profile is read.

use super::{failed, hint, labelled};
use crate::failure::failure_text;
use aspen_client_core::i18n::tr;
use aspen_client_core::mana::channel_setting;
use aspen_client_core::sync::Sync;
use aspen_wire::ChannelId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

/// Opens `channel`'s mana settings, titled by its `name`.
pub fn open_mana(sync: &Sync, channel: ChannelId, name: &str, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| ManaForm::new(sync.clone(), channel, window, cx));
    let title: SharedString = tr::channel_actions::mana_heading(name).into();
    let shown = form.clone();
    crate::unsaved::open(
        &form,
        crate::dialogs::Enter::InFields,
        window,
        cx,
        move |dialog, _, _| dialog.title(title.clone()).child(shown.clone()),
    );
}

/// The deployment's ceilings, once its profile is read: what each field follows when empty and
/// the most it may be.
#[derive(Clone, Copy)]
struct Ceilings {
    recharge: u32,
    max: u32,
}

pub struct ManaForm {
    sync: Sync,
    channel: ChannelId,
    /// What the channel held as the form opened, which the fields start from.
    was: (Option<u32>, Option<u32>),
    recharge: Entity<InputState>,
    max: Entity<InputState>,
    ceilings: Option<Ceilings>,
    pending: bool,
    error: Option<String>,
    _events: [Subscription; 2],
}

impl crate::unsaved::Unsaved for ManaForm {
    fn unsaved(&self, cx: &App) -> bool {
        self.asked(cx).is_none_or(|asked| asked != self.was)
    }
}

impl ManaForm {
    fn new(sync: Sync, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let was = sync
            .store()
            .channel(channel)
            .map_or((None, None), |held| (held.mana_recharge, held.mana_max));
        let field = |value: Option<u32>, window: &mut Window, cx: &mut Context<Self>| {
            // Only digits are taken, as the web client's number field takes only a number.
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .validate(|typed, _| typed.chars().all(|c| c.is_ascii_digit()))
            });
            input.update(cx, |input, cx| {
                input.set_value(value.map(|n| n.to_string()).unwrap_or_default(), window, cx)
            });
            input
        };
        let recharge = field(was.0, window, cx);
        let max = field(was.1, window, cx);
        recharge.update(cx, |input, cx| input.focus(window, cx));
        let events = [&recharge, &max].map(|input| {
            cx.subscribe_in(input, window, |form, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => form.submit(window, cx),
                    // What was refused is being corrected: the refusal no longer applies.
                    InputEvent::Change => form.error = None,
                    InputEvent::Focus | InputEvent::Blur => {}
                }
                cx.notify();
            })
        });
        let reading = sync.clone();
        cx.spawn_in(window, async move |form, cx| {
            // Without the profile the fields still save; only their ceilings go unsaid.
            match reading.client().deployment_profile().await {
                Ok(profile) => {
                    let ceilings = profile.mana.map(|mana| Ceilings {
                        recharge: mana.max_recharge.unsigned_abs(),
                        max: mana.max.unsigned_abs(),
                    });
                    let _ = form.update_in(cx, |form, window, cx| {
                        form.ceilings = ceilings;
                        if let Some(ceilings) = ceilings {
                            for (input, value) in [
                                (&form.recharge, ceilings.recharge),
                                (&form.max, ceilings.max),
                            ] {
                                input.update(cx, |input, cx| {
                                    input.set_placeholder(
                                        tr::channel_actions::mana_default(value.to_string()),
                                        window,
                                        cx,
                                    )
                                });
                            }
                        }
                        cx.notify();
                    });
                }
                Err(error) => log::warn!("reading the deployment's mana for its ceilings: {error}"),
            }
        })
        .detach();
        ManaForm {
            sync,
            channel,
            was,
            recharge,
            max,
            ceilings: None,
            pending: false,
            error: None,
            _events: events,
        }
    }

    /// What the fields ask for, each clamped to the deployment's; `None` while one holds
    /// something that is not a whole number.
    fn asked(&self, cx: &App) -> Option<(Option<u32>, Option<u32>)> {
        let ceilings = self.ceilings;
        let recharge = channel_setting(
            &self.recharge.read(cx).value(),
            ceilings.map(|c| c.recharge),
        );
        let max = channel_setting(&self.max.read(cx).value(), ceilings.map(|c| c.max));
        recharge.ok().zip(max.ok())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        // The fields take nothing but digits, which always read.
        let Some((recharge, max)) = self.asked(cx) else {
            return;
        };
        self.pending = true;
        self.error = None;
        let (sync, channel) = (self.sync.clone(), self.channel);
        cx.spawn_in(window, async move |form, cx| {
            let sent = sync.set_channel_mana(channel, recharge, max).await;
            let _ = form.update_in(cx, |form, window, cx| match sent {
                Ok(()) => window.close_dialog(cx),
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ManaForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let recharge: SharedString = tr::channel_actions::mana_recharge().into();
        let max: SharedString = tr::channel_actions::mana_max().into();
        v_flex()
            .gap_3()
            .child(hint(tr::channel_actions::mana_hint(), cx))
            .child(labelled(
                recharge.clone(),
                Input::new(&self.recharge).aria_label(recharge),
            ))
            .child(labelled(max.clone(), Input::new(&self.max).aria_label(max)))
            .children(failed("mana-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("mana-save")
                        .primary()
                        .large()
                        .label(if self.pending {
                            tr::community_settings::saving()
                        } else {
                            tr::channel_actions::mana_save()
                        })
                        .disabled(self.pending)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}
