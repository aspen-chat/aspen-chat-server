//! A channel's mana while it is busy (`ManaBar`, the server's `app::mana`): a thin bar along the
//! top of the typing line, labelled at the line's end, shown once the channel's mana falls below
//! `MANA_SHOW_BELOW` of its maximum and kept until it is full again, and whenever anything waits
//! for the mana (`queued`), when the label says the channel's priority queue is in force. Beside
//! the label, "View top senders" opens who spent most of the channel's mana in the past hour
//! (`TopSendersDialog`), where each sender the caller may ban has a Ban button whose ban deletes
//! their messages from the past hour, which the list counts. Between the levels the server tells, it is drawn rising steadily,
//! `MANA_FRAME_MS` apart, judged on this device's clock. It lies over the line rather than taking
//! room of its own, so the conversation never moves when it comes or goes.

use super::Composer;
use crate::dialogs::{self, Enter, LargeDialog as _};
use crate::failure::failure_text;
use crate::manage::bans::open_ban;
use crate::waiting;
use aspen_client_api::ManaSender;
use aspen_client_core::community_settings::{BanChoice, DeleteWindow, member_moderation};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::mana::{ChannelMana, MANA_FRAME_MS, MANA_SHOW_BELOW};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, CommunityId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

/// How often the top senders are read again while their list is open, as the server sums them
/// at most this often.
const SENDERS_REFRESH: Duration = Duration::from_secs(5);

/// Whether the bar shows, and what redraws it while it fills.
#[derive(Default)]
pub struct Bar {
    shown: bool,
    frames: Option<Task<()>>,
}

impl Bar {
    /// The bar for `mana` at `now`, or nothing while it does not show. While the pool fills, the
    /// box is redrawn `MANA_FRAME_MS` apart.
    pub fn draw(
        &mut self,
        mana: Option<ChannelMana>,
        now: i64,
        channel: ChannelId,
        sync: &Sync,
        io: &Io,
        cx: &mut Context<Composer>,
    ) -> Option<AnyElement> {
        let drawn = mana.map(|mana| (mana, mana.drawn_at(now), i64::from(mana.max) * 1000));
        let filling = drawn.filter(|(_, level, max)| level < max);
        let Some((mana, level, max)) = filling else {
            self.shown = false;
            self.frames = None;
            return None;
        };
        // Shown once below the threshold, and kept until full, so it does not flicker.
        if (level as f64) < max as f64 * MANA_SHOW_BELOW || mana.queued {
            self.shown = true;
        }
        if !self.shown {
            self.frames = None;
            return None;
        }
        if self.frames.is_none() {
            self.frames = Some(cx.spawn(async move |composer, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs_f64(MANA_FRAME_MS / 1000.))
                        .await;
                    if composer.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        let share = (level as f64 / max as f64).clamp(0., 1.);
        let percent = (share * 100.).round();
        let label = if mana.queued {
            tr::mana::depleted()
        } else {
            tr::mana::label()
        };
        let theme = cx.theme();
        let (sync, io, opening) = (sync.clone(), io.clone(), channel);
        // Over the typing line: GPUI places an absolute element against its parent, not against
        // the nearest one positioned, so the layer covers the line for the bar and label to
        // be placed in.
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .child(
                    div()
                        .id("mana")
                        .role(Role::Meter)
                        .aria_label(label.clone())
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(100.)
                        .aria_numeric_value(percent)
                        .aria_value(tr::mana::value(percent))
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h_1()
                        // The fill grows from the start edge.
                        .flex()
                        .flex_row_dir(cx)
                        .bg(theme.border)
                        .child(div().h_full().w(relative(share as f32)).bg(theme.primary))
                        .test_support(),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .absolute()
                        .top_1()
                        .bottom_0()
                        .inset_e(px(0.), cx)
                        .items_center()
                        .gap_3()
                        .ps(rems(0.5), cx)
                        .pe(rems(1.), cx)
                        .bg(theme.muted)
                        // A step under the typing line's message text, as in the TypeScript
                        // client, its line short enough to fit below the bar.
                        .text_sm()
                        .line_height(rems(1.25))
                        .child(
                            div()
                                .when(mana.queued, |text| {
                                    text.font_semibold().text_color(theme.danger)
                                })
                                .when(!mana.queued, |text| text.text_color(theme.muted_foreground))
                                .child(label),
                        )
                        .child(
                            div()
                                .id("mana-top-senders")
                                .role(Role::Link)
                                .aria_label(tr::mana::top_senders())
                                .cursor_pointer()
                                .text_color(theme.link)
                                .tab_index(0)
                                .hover(|link| link.underline())
                                .focus_visible(|link| link.underline())
                                .on_click(move |_, window, cx| {
                                    open_top_senders(sync.clone(), io.clone(), opening, window, cx)
                                })
                                .child(tr::mana::top_senders())
                                .test_support(),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Opens who spent most of `channel`'s mana in the past hour, the most first, read again every
/// `SENDERS_REFRESH` while open. It stays open when the bar goes.
fn open_top_senders(sync: Sync, io: Io, channel: ChannelId, window: &mut Window, cx: &mut App) {
    let heading = tr::mana::top_senders_heading(
        sync.store()
            .channel(channel)
            .map(|channel| channel.name.clone())
            .unwrap_or_default(),
    );
    let senders = cx.new(|cx| TopSenders::new(sync, io, channel, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog.large().title(heading.clone()).child(senders.clone())
    });
}

struct TopSenders {
    sync: Sync,
    io: Io,
    community: Option<CommunityId>,
    senders: Option<Vec<ManaSender>>,
    error: Option<String>,
    _reading: Task<()>,
}

impl TopSenders {
    fn new(sync: Sync, io: Io, channel: ChannelId, cx: &mut Context<Self>) -> Self {
        let community = sync
            .store()
            .channel(channel)
            .and_then(|channel| channel.community);
        let reader = sync.clone();
        let reading = cx.spawn(async move |senders, cx| {
            loop {
                let read = reader.top_mana_senders(channel).await;
                let gone = senders
                    .update(cx, |senders, cx| {
                        match read {
                            Ok(read) => {
                                senders.senders = Some(read);
                                senders.error = None;
                            }
                            Err(error) => {
                                senders.error =
                                    Some(failure_text(&error, senders.sync.client().base_url()));
                            }
                        }
                        cx.notify();
                    })
                    .is_err();
                if gone {
                    break;
                }
                cx.background_executor().timer(SENDERS_REFRESH).await;
            }
        });
        TopSenders {
            sync,
            io,
            community,
            senders: None,
            error: None,
            _reading: reading,
        }
    }
}

impl Render for TopSenders {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let store = self.sync.store();
        let list = match &self.senders {
            None => waiting::rows(
                "top-senders-loading",
                tr::mana::top_senders_loading(),
                4,
                waiting::SMALL_PICTURE,
            )
            .into_any_element(),
            Some(senders) if senders.is_empty() => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(tr::mana::top_senders_none())
                .into_any_element(),
            Some(senders) => v_flex()
                .id("top-senders")
                .role(Role::List)
                .aria_label(tr::mana::top_senders())
                .max_h(rems(24.))
                .overflow_y_scroll()
                .children(senders.iter().enumerate().map(|(at, sender)| {
                    let name = store
                        .user(sender.user)
                        .map(|user| shown_name(user).to_owned())
                        .unwrap_or_else(tr::mana::unknown_sender);
                    let ban = self.community.and_then(|community| {
                        let user = sender.user;
                        let may_ban = member_moderation(
                            store.access(community).as_ref(),
                            store.my_user_id() == Some(user),
                            store
                                .community(community)
                                .is_some_and(|held| held.owner == Some(user)),
                            store.access_of(community, user).as_ref(),
                        )
                        .may_ban;
                        let (sync, io, name) = (self.sync.clone(), self.io.clone(), name.clone());
                        may_ban.then(|| {
                            Button::new(("top-sender-ban", at))
                                .outline()
                                .xsmall()
                                .text_color(theme.danger)
                                .label(tr::members::ban())
                                .accessibility_label(tr::members::ban_heading(&name))
                                .on_click(move |_, window, cx| {
                                    let choice = BanChoice {
                                        window: DeleteWindow::Hour,
                                        ..BanChoice::default()
                                    };
                                    open_ban(
                                        &sync,
                                        &io,
                                        community,
                                        user,
                                        name.clone(),
                                        choice,
                                        window,
                                        cx,
                                    )
                                })
                        })
                    });
                    h_flex()
                        .id(("top-sender", at))
                        .role(Role::ListItem)
                        .items_center()
                        .gap_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .w_8()
                                .flex_none()
                                .text_right()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child((at + 1).to_string()),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .child(
                            div()
                                .flex_none()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(tr::mana::spent(sender.mana)),
                        )
                        .children(ban)
                }))
                .test_support()
                .into_any_element(),
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(tr::mana::top_senders_hint()),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .id("top-senders-failed")
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(list)
    }
}
