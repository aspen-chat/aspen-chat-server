//! A pane beside the channel as wide as the reader last made it (`ResizablePane.tsx`). Its edge
//! toward the channel ([`Edge`]) is a separator: dragged, moved with the arrow keys (Shift for
//! bigger steps), Home and End for the narrowest and widest, and a double click or Enter for the
//! default. The width is kept on this device ([`PaneSizing`]) when a drag ends, not as it moves.

use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::PaneSizing;
use aspen_client_core::sync::Sync;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// How far an arrow key moves the edge, and with Shift.
const STEP: f32 = 16.;
const BIG_STEP: f32 = 64.;

/// What a pane's edge is dragged by; the pane follows the pointer from where it was pressed
/// ([`Pane::dragged`]).
#[derive(Clone, Copy, Debug)]
pub struct EdgeDrag;

/// Nothing follows the pointer while an edge is dragged: the edge itself moves with it.
pub struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Which side of a pane its movable edge is on, toward the channel: the inline end of a pane at
/// the start of the row (the channel list), the inline start of one at its end (the member list,
/// a thread's panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// One pane's width as the reader sets it.
pub struct Pane {
    sizing: PaneSizing,
    edge: Edge,
    focus: FocusHandle,
    /// Where the pointer pressed the edge, and the width then, from which a drag measures.
    grabbed: Option<(Pixels, f32)>,
    /// The width while the edge is dragged, kept once the drag ends.
    dragging: Option<f32>,
    /// The width the pane gives way to where the channel beside it is short of its room
    /// ([`super::room`]), worked out on each draw and never kept.
    given: Option<f32>,
}

impl Pane {
    pub fn new(sizing: PaneSizing, edge: Edge, cx: &mut App) -> Pane {
        Pane {
            sizing,
            edge,
            focus: cx.focus_handle().tab_stop(true),
            grabbed: None,
            dragging: None,
            given: None,
        }
    }

    /// The width asked of the pane, in pixels: as dragged during a drag, or as kept.
    pub fn width(&self, sync: &Sync) -> f32 {
        self.dragging
            .map(|width| self.sizing.clamp(width))
            .unwrap_or_else(|| self.kept_width(sync))
    }

    /// The width the pane is drawn at: as asked, or less where it gives way.
    pub fn drawn_width(&self, sync: &Sync) -> f32 {
        self.given.unwrap_or_else(|| self.width(sync))
    }

    /// The width asked of the pane and its narrowest, for it to give way from.
    pub fn asked(&self, sync: &Sync) -> super::room::Asked {
        super::room::Asked {
            width: self.width(sync),
            min: self.sizing.min,
        }
    }

    /// Draws the pane at `given` rather than as asked, or as asked for `None`.
    pub fn give_way(&mut self, given: Option<f32>) {
        self.given = given;
    }

    /// The width kept for the pane, or its default, whatever a drag under way makes of it: what
    /// the panes share the window by ([`super::room`]).
    pub fn kept_width(&self, sync: &Sync) -> f32 {
        self.sizing
            .kept(&sync.preferences())
            .unwrap_or_else(|| self.fallback())
    }

    /// The default width: wider under a coarse pointer, whose larger targets may need more room
    /// (`ResizablePane`'s `coarseFallback`).
    fn fallback(&self) -> f32 {
        match crate::layout::touch_only() {
            true => self.sizing.coarse_fallback,
            false => self.sizing.fallback,
        }
    }

    fn keep(&mut self, width: f32, sync: &Sync) {
        sync.set_device_preference(&self.sizing.preference, &self.sizing.keeping(width));
    }

    /// Whether moving the edge rightward widens the pane: for an edge at the pane's end left to
    /// right, and at its start right to left.
    fn rightward_widens(&self, cx: &App) -> bool {
        (self.edge == Edge::End) != LayoutDirection::global(cx).is_rtl()
    }

    /// Follows the pointer, now at `at`, during a drag of the edge, from the width the pane was drawn
    /// at when it was pressed; whether the width changed.
    pub fn dragged(&mut self, at: Pixels, cx: &App) -> bool {
        let Some((from, width)) = self.grabbed else {
            return false;
        };
        let moved = f32::from(at - from);
        let outward = if self.rightward_widens(cx) {
            moved
        } else {
            -moved
        };
        let width = self.sizing.clamp(width + outward);
        let changed = self.dragging != Some(width);
        self.dragging = Some(width);
        changed
    }

    /// Keeps the width the drag ended at, as drawn: a pane dragged wider than its room allows
    /// stops where the channel would be short of it, and keeps the width it stopped at.
    pub fn dropped(&mut self, sync: &Sync) {
        self.grabbed = None;
        if let Some(width) = self.dragging.take() {
            self.keep(self.given.unwrap_or(width), sync);
        }
    }

    /// What a key pressed on the edge asks; whether it moved it.
    fn key(&mut self, keystroke: &Keystroke, sync: &Sync, cx: &App) -> bool {
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return false;
        }
        let step = if modifiers.shift { BIG_STEP } else { STEP };
        let rightward = self.rightward_widens(cx);
        let width = self.drawn_width(sync);
        let next = match (keystroke.key.as_str(), rightward) {
            ("right", true) | ("left", false) => width + step,
            ("left", true) | ("right", false) => width - step,
            ("home", _) => self.sizing.min,
            ("end", _) => self.sizing.max,
            ("enter", _) => self.fallback(),
            _ => return false,
        };
        self.keep(next, sync);
        true
    }

    /// The separator along the pane's edge, for a pane drawn in a `relative` element.
    /// `this` reaches the pane where it is kept; `pane` names it. The view the pane is in follows
    /// a drag of [`EdgeDrag`] with [`Pane::dragged`] and ends it with [`Pane::dropped`].
    pub fn edge<V: 'static>(
        &self,
        pane: String,
        sync: &Sync,
        this: impl Fn(&mut V) -> &mut Pane + Clone + 'static,
        window: &Window,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let width = self.drawn_width(sync);
        let tokens = cx.tokens();
        let lit = self.dragging.is_some() || self.focus.is_focused(window);
        let lighter = Hsla::from(tokens.accent).opacity(0.6);
        let (on_key, on_down, on_up, on_up_out) = (this.clone(), this.clone(), this.clone(), this);
        let (key_sync, down_sync) = (sync.clone(), sync.clone());
        let edge = self.edge;
        div()
            .id("pane-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .map(|line| match edge {
                Edge::End => line.inset_e(px(-4.), cx),
                Edge::Start => line.inset_s(px(-4.), cx),
            })
            .w(px(8.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeColumn)
            .test_support()
            .group("pane-edge")
            .track_focus(&self.focus)
            .role(Role::Splitter)
            .aria_orientation(Orientation::Vertical)
            .aria_label(tr::layout::resize_pane(pane))
            .aria_min_numeric_value(f64::from(self.sizing.min))
            .aria_max_numeric_value(f64::from(self.sizing.max))
            .aria_numeric_value(f64::from(width.round()))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                if on_key(view).key(&event.keystroke, &key_sync, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    let pane = on_down(view);
                    if event.click_count == 2 {
                        pane.grabbed = None;
                        pane.keep(pane.fallback(), &down_sync);
                        cx.notify();
                    } else {
                        pane.grabbed = Some((event.position.x, pane.drawn_width(&down_sync)));
                    }
                }),
            )
            // Let go of without a drag, the edge is no longer held, so the next drag of another
            // pane's edge does not move this one too.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |view, _: &MouseUpEvent, _, _| on_up(view).grabbed = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |view, _: &MouseUpEvent, _, _| on_up_out(view).grabbed = None),
            )
            .on_drag(EdgeDrag, |_, _, _, cx| cx.new(|_| NoPreview))
            .child(
                div()
                    .w(px(2.))
                    .h_full()
                    .group_hover("pane-edge", |line| line.bg(lighter))
                    .when(lit, |line| line.bg(tokens.accent)),
            )
            .into_any_element()
    }
}
