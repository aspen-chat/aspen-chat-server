//! Community settings' Muted in calls (`VoiceMutedList.tsx`), under Members for holders of Manage
//! calls: the people a moderator muted in the community's calls, newest first, a page at a time,
//! each with when and an Unmute that lifts the mute whether or not they are in a call. The
//! community's `voiceMute` events keep it current.

use crate::failure::failure_text;
use crate::manage::{failed, hint};
use crate::replies::person_name;
use crate::waiting;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::store::PagedList;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::{HashMap, HashSet};

pub struct MutedList {
    sync: Sync,
    io: Io,
    community: CommunityId,
    /// Whose unmute is on its way.
    pending: HashSet<UserId>,
    /// Why each person's last unmute failed.
    errors: HashMap<UserId, String>,
    /// Why the last page failed to load.
    error: Option<String>,
}

impl MutedList {
    /// The list of `community`'s mutes, its first page read now.
    pub fn new(
        sync: Sync,
        io: Io,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut list = MutedList {
            sync,
            io,
            community,
            pending: HashSet::new(),
            errors: HashMap::new(),
            error: None,
        };
        list.load(false, window, cx);
        list
    }

    fn load(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |list, cx| {
            let loaded = sync.load_voice_mutes(community, more).await;
            let _ = list.update(cx, |list, cx| {
                list.error = loaded
                    .err()
                    .map(|error| failure_text(&error, list.sync.client().base_url()));
                cx.notify();
            });
        })
        .detach();
    }

    fn lift(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pending.insert(user) {
            return;
        }
        self.errors.remove(&user);
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |list, cx| {
            let lifted = sync.lift_voice_mute(community, user).await;
            let _ = list.update(cx, |list, cx| {
                list.pending.remove(&user);
                if let Err(error) = lifted {
                    list.errors
                        .insert(user, failure_text(&error, list.sync.client().base_url()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for MutedList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let store = self.sync.store();
        let mutes: Option<Vec<(UserId, i64)>> = store.voice_mutes(self.community).map(|mutes| {
            mutes
                .into_iter()
                .map(|mute| (mute.user, mute.muted_at.timestamp_millis()))
                .collect()
        });
        let body = match mutes {
            None => waiting::rows(
                "voice-muted-loading",
                tr::loading(),
                2,
                waiting::SMALL_PICTURE,
            )
            .into_any_element(),
            Some(mutes) if mutes.is_empty() => {
                hint(tr::members::voice_muted_none(), cx).into_any_element()
            }
            Some(mutes) => v_flex()
                .id("voice-muted-list")
                .role(Role::List)
                .aria_label(tr::members::voice_muted_heading())
                .gap_1()
                .children(mutes.into_iter().enumerate().map(|(at, (user, since))| {
                    let name =
                        person_name(user, Some(self.community), &store).unwrap_or_else(tr::loading);
                    let busy = self.pending.contains(&user);
                    let since = i18n::date_time(self.io.local_time(since));
                    v_flex()
                        .id(("voice-muted", at))
                        .role(Role::ListItem)
                        .aria_label(name.clone())
                        .gap_1()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(tr::members::voice_muted_since(since)),
                                        ),
                                )
                                .child(
                                    Button::new(("lift-voice-mute", at))
                                        .outline()
                                        .small()
                                        .label(if busy {
                                            tr::members::lifting_voice_mute()
                                        } else {
                                            tr::members::lift_voice_mute()
                                        })
                                        .disabled(busy)
                                        .on_click(cx.listener(move |list, _, window, cx| {
                                            list.lift(user, window, cx)
                                        })),
                                ),
                        )
                        .children(failed(
                            "lift-voice-mute-failed",
                            self.errors.get(&user).cloned(),
                            cx,
                        ))
                        .test_support()
                }))
                .into_any_element(),
        };
        let more = store.voice_mutes(self.community).is_some()
            && !store.list_complete(PagedList::VoiceMutes(self.community));
        drop(store);
        v_flex()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("voice-muted-heading")
                    .test_support()
                    .role(Role::Heading)
                    .aria_label(tr::members::voice_muted_heading())
                    .aria_level(3)
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr::members::voice_muted_heading()),
            )
            .child(body)
            .children(failed("voice-mutes-failed", self.error.clone(), cx))
            .children(more.then(|| {
                Button::new("voice-mutes-more")
                    .outline()
                    .small()
                    .label(tr::show_more())
                    .on_click(cx.listener(|list, _, window, cx| list.load(true, window, cx)))
            }))
    }
}
