//! Bots others are offering the user (`BotOffers.tsx`), read when Settings opens, whether or not
//! developer mode is on: each with who offers it and until when, to accept or decline. Accepting
//! makes the bot theirs and shows its new token, this once. Nothing shows while no offer stands.

use super::token_reveal;
use crate::failure::failure_text;
use crate::layout::BesideLarge as _;
use crate::manage::failed;
use aspen_client_api::BotTransfer;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::UserId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;

pub struct BotOffers {
    sync: Sync,
    io: Io,
    offers: Vec<BotTransfer>,
    /// The bot just accepted, by its name, and its new token.
    accepted: Option<(String, String)>,
    error: Option<String>,
    _read: Task<()>,
}

impl BotOffers {
    pub fn new(sync: Sync, io: Io, cx: &mut Context<Self>) -> Self {
        let read = cx.spawn({
            let sync = sync.clone();
            async move |view, cx| {
                let read = sync.load_bot_transfers().await;
                let _ = view.update(cx, |view, cx| {
                    let me = view.sync.store().my_user_id();
                    match read {
                        Ok(all) => {
                            view.offers = all
                                .into_iter()
                                .filter(|offer| Some(offer.to.id) == me)
                                .collect();
                        }
                        Err(error) => view.failed(&error),
                    }
                    cx.notify();
                });
            }
        });
        BotOffers {
            sync,
            io,
            offers: Vec::new(),
            accepted: None,
            error: None,
            _read: read,
        }
    }

    fn failed(&mut self, error: &Error) {
        self.error = Some(failure_text(error, self.sync.client().base_url()));
    }

    /// Accepts the offer of `bot`, or declines it.
    fn settle(&mut self, bot: UserId, accept: bool, cx: &mut Context<Self>) {
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = if accept {
                sync.accept_bot_transfer(bot)
                    .await
                    .map(|made| Some((shown_name(&made.bot).to_owned(), made.token)))
            } else {
                sync.end_bot_transfer(bot).await.map(|()| None)
            };
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(accepted) => {
                        view.offers.retain(|offer| offer.bot.id != bot);
                        if accepted.is_some() {
                            view.accepted = accepted;
                        }
                    }
                    Err(error) => view.failed(&error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for BotOffers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.offers.is_empty() && self.accepted.is_none() && self.error.is_none() {
            return div().id("bot-offers");
        }
        let accepted = self.accepted.as_ref().map(|(name, token)| {
            v_flex()
                .gap_2()
                .child(
                    crate::spoken::said("bot-accepted", tr::bots::accepted(name))
                        .test_support()
                        .text_sm(),
                )
                .child(token_reveal("bot-accepted", name, token, cx))
        });
        let offers = self.offers.iter().map(|offer| {
            let bot = offer.bot.id;
            let until = figures::instant(self.io.local_time(offer.expires_at.timestamp_millis()));
            v_flex()
                .gap_2()
                .child(
                    crate::spoken::said(
                        SharedString::from(format!("bot-offer-{}", bot.0)),
                        tr::bots::offer_from(
                            shown_name(&offer.from),
                            shown_name(&offer.bot),
                            until,
                        ),
                    )
                    .test_support()
                    .text_sm(),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("bot-offer-accept-{}", bot.0)))
                                .primary()
                                .large()
                                .label(tr::bots::accept())
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.settle(bot, true, cx)),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("bot-offer-decline-{}", bot.0)))
                                .outline()
                                .beside_large()
                                .label(tr::bots::decline())
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.settle(bot, false, cx)),
                                ),
                        ),
                )
        });
        v_flex()
            .id("bot-offers")
            .role(Role::Group)
            .aria_label(tr::bots::offers_heading())
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::bots::offers_heading()),
            )
            .children(accepted)
            .children(offers)
            .children(failed("bot-offers-error", self.error.clone(), cx))
    }
}
