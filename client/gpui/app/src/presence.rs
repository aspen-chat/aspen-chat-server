//! Drawing someone's presence (`PresenceMark.tsx`), and choosing one's own (`PresenceMenu.tsx`).
//!
//! A status is told by shape as well as colour, so it reads without telling green from yellow,
//! in greyscale, and at any contrast: a full dot for online, a crescent for away, a dot with a
//! bar cut through it for do not disturb, and a ring for offline and for invisible, which only
//! the caller is told of themself and which shows them offline to everyone else. The shapes are
//! the TypeScript client's, drawn on a box ten units across.

use crate::failure::failure_text;
use crate::home::{Source, Sources};
use crate::theme::{ActiveTokens as _, Tokens};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::presence::{
    CHOICES, DURATIONS, duration_name, status_description, status_name,
};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Side, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

/// A status's colour; the shape alone tells them apart, the colour only adds to it.
fn colour(status: UserOnlineStatus, tokens: &Tokens) -> Rgba {
    match status {
        UserOnlineStatus::Online => tokens.online,
        UserOnlineStatus::Away => tokens.away,
        UserOnlineStatus::DoNotDisturb => tokens.busy,
        // A status a newer deployment added is drawn as offline (`presence.md`).
        UserOnlineStatus::Offline
        | UserOnlineStatus::Invisible
        | UserOnlineStatus::Unrecognized => tokens.ink_faint,
    }
}

/// The mark of `status`, `size` across. With `label`, it is named for assistive technology as
/// that; without, it is decoration beside text that says the same, hidden from it.
pub fn mark(status: UserOnlineStatus, size: Pixels, label: Option<String>, cx: &App) -> AnyElement {
    let colour = colour(status, cx.tokens());
    let shape = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if let Some(path) = outline(status, bounds) {
                window.paint_path(path, colour);
            }
        },
    )
    .size(size);
    let holder = div().flex_none().size(size).child(shape);
    match label {
        Some(label) => holder
            .id(SharedString::from(format!("presence-{label}")))
            .role(Role::Image)
            .aria_label(label)
            .into_any_element(),
        None => holder.into_any_element(),
    }
}

/// `bounds`' point at (`x`, `y`) of the ten-unit box the shapes are drawn on.
fn at(bounds: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
    let unit = bounds.size.width.min(bounds.size.height) / 10.;
    point(bounds.origin.x + unit * x, bounds.origin.y + unit * y)
}

/// A whole circle at (`x`, `y`) of radius `r`, in units, as two half arcs.
fn circle(path: &mut PathBuilder, bounds: Bounds<Pixels>, x: f32, y: f32, r: f32, sweep: bool) {
    let unit = bounds.size.width.min(bounds.size.height) / 10.;
    let radii = point(unit * r, unit * r);
    path.move_to(at(bounds, x - r, y));
    path.arc_to(radii, px(0.), false, sweep, at(bounds, x + r, y));
    path.arc_to(radii, px(0.), false, sweep, at(bounds, x - r, y));
    path.close();
}

/// The shape of `status` within `bounds`, filled even-odd: a cut is a contour within the dot.
fn outline(status: UserOnlineStatus, bounds: Bounds<Pixels>) -> Option<Path> {
    let unit = bounds.size.width.min(bounds.size.height) / 10.;
    let mut path = PathBuilder::fill();
    match status {
        UserOnlineStatus::Online => circle(&mut path, bounds, 5., 5., 5., true),
        UserOnlineStatus::Away => {
            // The dot less a circle of radius 3.75 at (2.5, 2.5): from where the two meet at the
            // top, clockwise along the dot's edge the long way round to where they meet at the
            // left, and back along the cut's edge inside the dot.
            let (first, second) = crossings((5., 5., 5.), (2.5, 2.5, 3.75));
            path.move_to(at(bounds, first.0, first.1));
            path.arc_to(
                point(unit * 5., unit * 5.),
                px(0.),
                true,
                true,
                at(bounds, second.0, second.1),
            );
            path.arc_to(
                point(unit * 3.75, unit * 3.75),
                px(0.),
                false,
                false,
                at(bounds, first.0, first.1),
            );
            path.close();
        }
        UserOnlineStatus::DoNotDisturb => {
            circle(&mut path, bounds, 5., 5., 5., true);
            // The bar: six units by two and a half, its ends round.
            let r = 1.25;
            let radii = point(unit * r, unit * r);
            path.move_to(at(bounds, 3.25, 3.75));
            path.line_to(at(bounds, 6.75, 3.75));
            path.arc_to(radii, px(0.), false, true, at(bounds, 6.75, 6.25));
            path.line_to(at(bounds, 3.25, 6.25));
            path.arc_to(radii, px(0.), false, true, at(bounds, 3.25, 3.75));
            path.close();
        }
        UserOnlineStatus::Offline
        | UserOnlineStatus::Invisible
        | UserOnlineStatus::Unrecognized => {
            // A ring three units thick on a circle of radius 3.5: from 5 out to 2 in.
            circle(&mut path, bounds, 5., 5., 5., true);
            circle(&mut path, bounds, 5., 5., 2., false);
        }
    }
    path.with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::EvenOdd,
    }))
    .build()
    .ok()
}

/// The two points where circles `a` and `b` (centre x, centre y, radius) cross, one either side
/// of the line from `a`'s centre to `b`'s: the first to its left as it runs, the second to its
/// right. For the away crescent that is the one at the dot's top, then the one at its left.
fn crossings(a: (f32, f32, f32), b: (f32, f32, f32)) -> ((f32, f32), (f32, f32)) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let d = (dx * dx + dy * dy).sqrt();
    let along = (a.2 * a.2 - b.2 * b.2 + d * d) / (2. * d);
    let across = (a.2 * a.2 - along * along).max(0.).sqrt();
    let (mx, my) = (a.0 + along * dx / d, a.1 + along * dy / d);
    let (ox, oy) = (-dy / d * across, dx / d * across);
    ((mx + ox, my + oy), (mx - ox, my - oy))
}

/// A status over someone's picture, on a disc of `ground`, the colour the picture sits on, so
/// it stands clear of it; named for assistive technology. `large` is for a large picture.
pub fn dot(status: UserOnlineStatus, large: bool, ground: Rgba, cx: &App) -> AnyElement {
    let size = if large { px(14.) } else { px(10.) };
    div()
        .absolute()
        .bottom(px(-2.))
        .right(px(-2.))
        .p(px(2.))
        .rounded_full()
        .bg(ground)
        .child(mark(status, size, Some(status_name(status)), cx))
        .into_any_element()
}

/// One status in the menu: its mark, its name, and `detail` beneath, what choosing it does or,
/// for the one chosen, until when. The menu draws the tick beside it.
fn choice_row(
    status: UserOnlineStatus,
    detail: Option<String>,
    chosen: bool,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .py(px(6.))
        .items_center()
        .child(mark(status, px(12.), None, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .when(chosen, |name| name.font_weight(FontWeight::MEDIUM))
                        .child(status_name(status)),
                )
                .children(detail.map(|detail| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail)
                })),
        )
        .into_any_element()
}

/// The menu choosing what the caller shows of their presence. Online lets their connections say
/// it again; away, do not disturb, and invisible each open how long to keep it. The one in force
/// at `sync`, the home, is ticked, and says until when; a choice is set on every one of
/// `sources`, since it is the user's, not one deployment's.
pub fn menu(
    popup: PopupMenu,
    sync: &Sync,
    sources: &Sources,
    io: &Io,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let chosen = sync.store().chosen_presence();
    let ends = chosen.map(|chosen| match chosen.until {
        None => tr::presence::for_good(),
        Some(until) => tr::presence::until(i18n::month_day_time(
            io.local_time(until.timestamp_millis()),
        )),
    });
    let holds_none = chosen.is_none();
    let online = {
        let sources = sources.clone();
        PopupMenuItem::element(move |_, cx| {
            choice_row(UserOnlineStatus::Online, None, holds_none, cx)
        })
        .accessibility_label(status_name(UserOnlineStatus::Online))
        .checked(holds_none)
        .on_click(move |_, window, cx| choose(&sources, None, None, window, cx))
    };
    let mut popup = popup
        .accessibility_label(tr::presence::menu())
        .min_w(px(288.))
        .check_side(Side::Right)
        .item(online);
    for choice in CHOICES {
        let status = UserOnlineStatus::from(choice);
        let is_chosen = chosen.is_some_and(|chosen| chosen.presence_override == choice);
        let detail = match &ends {
            Some(ends) if is_chosen => Some(ends.clone()),
            _ => status_description(status),
        };
        let sources = sources.clone();
        let durations = PopupMenu::build(window, cx, move |popup, _, _| {
            let mut popup = popup.accessibility_label(status_name(status));
            for duration in DURATIONS {
                let sources = sources.clone();
                popup = popup.item(PopupMenuItem::new(duration_name(duration)).on_click(
                    move |_, window, cx| choose(&sources, Some(choice), duration, window, cx),
                ));
            }
            popup
        });
        popup = popup.item(
            PopupMenuItem::submenu(status_name(status), durations)
                .when_some(detail.clone(), |item, detail| item.detail(detail))
                .checked(is_chosen)
                .drawn(move |_, cx| choice_row(status, detail.clone(), is_chosen, cx)),
        );
    }
    popup
}

/// Sets what the caller shows on every deployment they are signed in to, saying in a toast each
/// that refuses, named where it is not the home.
fn choose(
    sources: &Sources,
    chosen: Option<PresenceOverride>,
    duration: Option<Duration>,
    window: &mut Window,
    cx: &mut App,
) {
    for Source { domain, sync } in sources() {
        window
            .spawn(cx, async move |cx| {
                if let Err(error) = sync.set_chosen_presence(chosen, duration).await {
                    let problem = failure_text(&error, sync.client().base_url());
                    let said = match domain {
                        None => tr::presence::failed(problem),
                        Some(domain) => tr::presence::failed_on(domain, problem),
                    };
                    let _ = cx.update(|window, cx| window.push_notification(said, cx));
                }
            })
            .detach();
    }
}
