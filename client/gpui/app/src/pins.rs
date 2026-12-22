//! A channel's pinned messages (`PinsButton.tsx`): the channel and DM headers' pin control, and
//! the list it opens, newest first, each pin drawn as a listed message with a way to go to it
//! and, for those who may pin there, Unpin.
//!
//! The list is the store's (`RecordStore::pins`), read the first time it is shown and kept by
//! `pin` events after. A pin event for a message the store does not hold drops every held list,
//! and the list shown reads its channel's again, as asking for a list the store lacks does.

use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::listed::{self, Bodies, Listed, OnDemand, RowAction, RowStops, Run};
use crate::message_actions;
use crate::navigate::Navigate;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::place::channel_place;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::ChannelId;
use aspen_wire::permissions::Permissions;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// How wide the list is, in logical pixels (`w-[26rem]`), and the most it grows to before it
/// scrolls (`max-h-[32rem]`).
const WIDTH: f32 = 416.;
const MAX_HEIGHT: f32 = 512.;
/// What is beside a pin's pictures and cards in the list: its padding, and the author's picture.
const BESIDE_BODY: f32 = 64.;

/// The list of one channel's pins, shown in the header's popover. One serves every channel:
/// the popover names the channel each time it draws it.
pub struct Pins {
    sync: Sync,
    io: Io,
    navigate: Navigate,
    bodies: Entity<Bodies>,
    on_demand: OnDemand,
    channel: Option<ChannelId>,
    heading: String,
    /// Closes the popover the list is in, as going to a pin does.
    close: Option<Run>,
    scroll: ScrollHandle,
    /// The keyboard's way through the rows, made as the list is first drawn.
    stops: Option<Entity<RowStops>>,
    _bodies: Subscription,
}

impl Pins {
    pub fn new(sync: Sync, io: Io, navigate: Navigate, cx: &mut Context<Self>) -> Pins {
        let bodies = cx.new(|cx| Bodies::new(sync.clone(), io.clone(), navigate.clone(), cx));
        let observed = cx.observe(&bodies, |_, _, cx| cx.notify());
        Pins {
            on_demand: OnDemand::new(sync.clone()),
            sync,
            io,
            navigate,
            bodies,
            channel: None,
            heading: String::new(),
            close: None,
            scroll: ScrollHandle::new(),
            stops: None,
            _bodies: observed,
        }
    }

    /// The store changed: a list shown follows it.
    pub fn changed(&mut self, _: &[Topic], cx: &mut Context<Self>) {
        if self.channel.is_some() {
            cx.notify();
        }
    }

    fn show(&mut self, channel: ChannelId, heading: String, close: Run, cx: &mut Context<Self>) {
        if self.channel != Some(channel) {
            self.channel = Some(channel);
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.bodies
                .update(cx, |bodies, _| bodies.retain(&HashSet::new()));
        }
        self.heading = heading;
        self.close = Some(close);
    }
}

/// The header's pin control for `channel`, `name` as its header names it, opening its pins.
pub fn button(pins: &Entity<Pins>, channel: ChannelId, name: &str) -> impl IntoElement + use<> {
    let label: SharedString = tr::pins::show().into();
    let heading = tr::pins::heading(name);
    let pins = pins.clone();
    Popover::new("pins")
        .accessibility_label(heading.clone())
        .anchor(Anchor::TopRight)
        .p_0()
        .trigger(
            Button::new("pins-open")
                .ghost()
                .in_a_bar(Icon::PushPin, 20., 4.)
                .accessibility_label(label.clone())
                .tooltip(label),
        )
        .content(move |_, _, cx| {
            let state = cx.entity().downgrade();
            let close: Run = Rc::new(move |window, cx| {
                let _ = state.update(cx, |state: &mut PopoverState, cx| state.dismiss(window, cx));
            });
            let heading = heading.clone();
            pins.update(cx, |pins, cx| pins.show(channel, heading, close, cx));
            pins.clone()
        })
}

impl Render for Pins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        // Narrower on a window the list would run off (`max-w-[calc(100vw-2rem)]`).
        let room = window.viewport_size().width - window.rem_size() * 2.;
        let width = WIDTH.min(f32::from(room));
        let Some(channel) = self.channel else {
            return div().into_any_element();
        };
        let stops = self
            .stops
            .get_or_insert_with(|| cx.new(|cx| RowStops::new(window, cx)))
            .clone();
        let store = self.sync.store();
        let may_pin = store
            .channel_access(channel)
            .contains(Permissions::PIN_MESSAGES);
        let pinned: Option<Vec<_>> = store
            .pins(channel)
            .map(|pins| pins.iter().rev().map(|pin| pin.message_id).collect());
        let list = match pinned {
            None => {
                // Read once however many ask, the read driven by the sync.
                drop(self.sync.load_pins(channel));
                v_flex()
                    .id("pins-loading")
                    .role(Role::Status)
                    .aria_label(tr::pins::loading())
                    .aria_busy(true)
                    .gap_1()
                    .children((0..3).map(listed::row_skeleton))
                    .into_any_element()
            }
            Some(pinned) if pinned.is_empty() => {
                stops.update(cx, |stops, cx| stops.drew(Vec::new(), window, cx));
                div()
                    .id("pins-none")
                    .test_support()
                    .track_focus(stops.read(cx).nothing())
                    .aria_label(tr::pins::none())
                    .px_1()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(tr::pins::none())
                    .into_any_element()
            }
            Some(pinned) => {
                let place = channel_place(&store, channel, None);
                let mut drawn = Vec::new();
                let rows: Vec<AnyElement> = pinned
                    .into_iter()
                    .filter_map(|id| {
                        let message = self.on_demand.held(&store, id, cx).ok()?;
                        let unpin = may_pin.then(|| {
                            let sync = self.sync.clone();
                            RowAction {
                                id: format!("unpin-{id}").into(),
                                label: tr::pins::unpin().into(),
                                icon: Icon::PushPinSlash,
                                run: Rc::new(move |window, cx| {
                                    message_actions::set_pinned(&sync, id, false, window, cx)
                                }),
                            }
                        });
                        let key = SharedString::from(id.to_string());
                        let focus = stops.update(cx, |stops, cx| stops.focus_of(&key, cx));
                        drawn.push(key);
                        let listed = Listed {
                            id,
                            message,
                            community: place.community,
                            place: None,
                            go: Some(place.destination(channel, Some(id))),
                            on_go: self.close.clone(),
                            actions: unpin.into_iter().collect(),
                            unread: false,
                            column: width - BESIDE_BODY,
                            focus: Some(focus),
                        };
                        Some(listed::row(
                            listed,
                            &self.bodies,
                            &self.sync,
                            &self.io,
                            &self.navigate,
                            cx,
                        ))
                    })
                    .collect();
                stops.update(cx, |stops, cx| stops.drew(drawn, window, cx));
                RowStops::moves(&stops, v_flex())
                    .id("pins-rows")
                    .role(Role::List)
                    .aria_label(self.heading.clone())
                    .gap_1()
                    // Said as focus comes into the list, not from row to row.
                    .aria_description(tr::heard::moving())
                    .children(rows)
                    .into_any_element()
            }
        };
        drop(store);
        v_flex()
            .id("pins-list")
            .w(px(width))
            .max_h(px(MAX_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p_2()
            .gap_2()
            .child(
                div()
                    .id("pins-heading")
                    .role(Role::Heading)
                    .aria_level(3)
                    .aria_label(self.heading.clone())
                    .px_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.heading.clone()),
            )
            .child(list)
            .child(self.bodies.clone())
            .into_any_element()
    }
}
