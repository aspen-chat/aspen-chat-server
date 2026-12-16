//! The transfers under way in the call (`TransferLinks.tsx`), drawn over its tiles as dashed lines
//! in the accent colour that march from sender to receiver, turning only at right angles
//! (`call_files::link_path`). It shows that files are moving and between whom, never what or how
//! fast. Where motion is reduced the lines stand still, and a screen reader hears them as a list
//! (`TransferLinks.tsx`'s `sr-only` list).

use crate::theme::ActiveTokens as _;
use aspen_client_core::call_files::{self, DASH, TILE_GAP};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use voice_protocol::signal::TransferLink;

/// How fast the dashes march, in pixels a second: a dash and its gap each 0.8 seconds, as the
/// TypeScript client's `animate-march` moves them.
const MARCH: f32 = DASH * 2. / 0.8;

/// The width of a link's line.
const WIDTH: Pixels = px(2.);

/// Where each tile was laid out in the window, by its person, as the tiles' row measured them
/// last.
#[derive(Clone, Default)]
pub struct Tiles(Rc<RefCell<HashMap<Uuid, Bounds<Pixels>>>>);

impl Tiles {
    /// Records the bounds of the tiles of `users`, in their order, as the row lays them out.
    pub fn measure(
        &self,
        users: Vec<Uuid>,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + use<> {
        let tiles = self.0.clone();
        move |bounds, _, _| {
            let mut held = tiles.borrow_mut();
            held.clear();
            held.extend(users.iter().copied().zip(bounds));
        }
    }
}

/// How far the dashes have marched at this moment: a function of the clock alone, so every
/// link's dashes move together with no state kept between frames.
fn phase() -> f32 {
    let period = f64::from(DASH * 2. / MARCH);
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0., |since| since.as_secs_f64());
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a fraction of one period, under a second"
    )]
    let into = (seconds % period) as f32;
    into * MARCH
}

/// The links over the tiles `tiles` measures, and their list for a screen reader; nothing while
/// no transfer is under way.
pub fn overlay(sync: &Sync, links: &[TransferLink], tiles: &Tiles, cx: &App) -> Option<AnyElement> {
    if links.is_empty() {
        return None;
    }
    let accent = cx.tokens().accent;
    let still = cx.reduce_motion();
    let links = links.to_vec();
    let measured = tiles.0.clone();
    let lines = links.clone();
    let drawing = canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let phase = if still { 0. } else { phase() };
            let tiles = measured.borrow();
            let as_box = |bounds: &Bounds<Pixels>| call_files::Box {
                left: f32::from(bounds.origin.x),
                top: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
            };
            // Several links between the same two tiles each take a lane of their own.
            let mut lanes: HashMap<(Uuid, Uuid), u32> = HashMap::new();
            for link in &lines {
                let (Some(from), Some(to)) = (tiles.get(&link.sender), tiles.get(&link.receiver))
                else {
                    continue;
                };
                let pair = if link.sender <= link.receiver {
                    (link.sender, link.receiver)
                } else {
                    (link.receiver, link.sender)
                };
                let lane = lanes.entry(pair).or_default();
                let points = call_files::link_path(as_box(from), as_box(to), TILE_GAP, *lane);
                *lane += 1;
                let mut path = PathBuilder::stroke(WIDTH);
                for dash in call_files::dashes(&points, phase) {
                    let mut at = dash.into_iter().map(|(x, y)| point(px(x), px(y)));
                    if let Some(start) = at.next() {
                        path.move_to(start);
                        for next in at {
                            path.line_to(next);
                        }
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, accent);
                }
            }
            if !still {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .inset_0();
    let store = sync.store();
    let name = |user: Uuid| {
        store
            .user(UserId(user))
            .map_or_else(tr::unknown_user, |user| shown_name(user).to_owned())
    };
    let said: Vec<AnyElement> = links
        .iter()
        .enumerate()
        .map(|(at, link)| {
            div()
                .id(("transfer-link", at))
                .test_support()
                .role(Role::ListItem)
                .aria_label(tr::files::link(name(link.sender), name(link.receiver)))
                .into_any_element()
        })
        .collect();
    Some(
        div()
            .absolute()
            .inset_0()
            .child(drawing)
            .child(
                div()
                    .id("transfer-links")
                    .test_support()
                    .role(Role::List)
                    .aria_label(tr::files::links_label())
                    // Nothing to see: its items are empty, and named for a screen reader alone.
                    .absolute()
                    .size_0()
                    .children(said),
            )
            .into_any_element(),
    )
}
