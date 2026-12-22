//! A list element that can be used to render a large number of differently sized elements
//! efficiently. Clients of this API need to ensure that elements outside of the scrolled
//! area do not change their height for this element to function correctly. If your elements
//! do change height, notify the list element via [`ListState::splice`] or [`ListState::reset`].
//! In order to minimize re-renders, this element's state is stored intrusively
//! on your own views, so that your code can coordinate directly with the list element's cached state.
//!
//! If all of your elements are the same height, see [`crate::UniformList`] for a simpler API

use crate::{
    A11ySubtreeBuilder, AbsoluteLength, Along as _, AnyElement, App, AvailableSpace, Axis, Bounds,
    ContentMask, DispatchPhase, Edges, Element, ElementId, EntityId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, Overflow, Pixels, Point, ScrollDelta, ScrollEvent,
    Size, Style, StyleRefinement, Styled, TouchEvent, TouchId, TouchPhase, Window, point, px, size,
};
use gpui_scheduler::Instant;
use refineable::Refineable as _;
use std::time::Duration;
use std::{cell::RefCell, collections::VecDeque, ops::Range, rc::Rc};
use sum_tree::{Bias, SumTree};

type RenderItemFn = dyn FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static;

/// Construct a new list element
pub fn list(
    state: ListState,
    render_item: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> List {
    List {
        state,
        render_item: Box::new(render_item),
        unseen: None,
        style: StyleRefinement::default(),
        sizing_behavior: ListSizingBehavior::default(),
    }
}

/// A list element
pub struct List {
    state: ListState,
    render_item: Box<RenderItemFn>,
    /// Aspen fork: what assistive technology is told of the items not drawn
    /// ([`List::unseen_items`]).
    unseen: Option<UnseenItems>,
    style: StyleRefinement,
    sizing_behavior: ListSizingBehavior,
}

/// Aspen fork: an item of a list that is not drawn, as assistive technology reads it
/// ([`List::unseen_items`]).
pub struct UnseenItem {
    /// The id of the element the item is drawn as, which must lie in the list inside nothing else
    /// with an id: the item then keeps its node as it is drawn and put away again, and what was
    /// reading it stays on it.
    pub id: ElementId,
    /// The item itself.
    pub node: accesskit::Node,
    /// What lies in it, in order, each one's id told apart from the others' by its place.
    pub children: Vec<accesskit::Node>,
}

type DescribeItemFn = dyn Fn(usize, &mut App) -> Vec<UnseenItem>;
type ReachItemFn = dyn Fn(usize, accesskit::Action, &mut Window, &mut App);

struct UnseenItems {
    describe: Box<DescribeItemFn>,
    reach: Rc<ReachItemFn>,
}

/// Which side of its list an item out of view lies past.
#[derive(Clone, Copy)]
enum Edge {
    Above,
    Below,
}

impl UnseenItems {
    /// Writes the items of `range` into the frame's accessibility tree, under the node being
    /// written, in order. Each lies along `edge`, the side of the list in `bounds` it would come
    /// into view from, without height: AccessKit's adapters take a node that lies nowhere for one
    /// that cannot be scrolled to or given focus.
    fn write(
        &self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        edge: Edge,
        window: &mut Window,
        cx: &mut App,
    ) {
        let y = match edge {
            Edge::Above => bounds.top(),
            Edge::Below => bounds.bottom(),
        };
        let scale = f64::from(window.scale_factor());
        let along = accesskit::Rect {
            x0: f64::from(bounds.left()) * scale,
            y0: f64::from(y) * scale,
            x1: f64::from(bounds.right()) * scale,
            y1: f64::from(y) * scale,
        };
        let told = range.flat_map(|at| {
            (self.describe)(at, cx)
                .into_iter()
                .map(move |item| (at, item))
        });
        for (
            at,
            UnseenItem {
                id,
                mut node,
                children,
            },
        ) in told
        {
            window.with_global_id(id, |id, window| {
                let id = id.accesskit_node_id();
                node.set_bounds(along);
                for action in [accesskit::Action::Focus, accesskit::Action::ScrollIntoView] {
                    node.add_action(action);
                    let reach = self.reach.clone();
                    window.on_a11y_action(id, action, move |_, window, cx| {
                        reach(at, action, window, cx)
                    });
                }
                if !window.a11y.nodes.push(id, node) {
                    return;
                }
                let mut within = A11ySubtreeBuilder::new(id, &mut window.a11y.nodes);
                for (place, child) in children.into_iter().enumerate() {
                    within.push_child(within.synthetic_node_id(place), child);
                }
                window.a11y.nodes.pop();
            });
        }
    }
}

impl List {
    /// Aspen fork: tells assistive technology of the items not drawn, which the list otherwise
    /// leaves out of the accessibility tree: each as `describe` has it (nothing for an item that
    /// is nothing to read, and several for one drawn as several), in its place among the items
    /// drawn. Asked to focus one or to bring it into view, the list calls `reach` with it.
    /// `describe` runs for every item out of view
    /// in every frame drawn while assistive technology is listening, so it answers from what is
    /// at hand; with nothing listening it never runs.
    pub fn unseen_items(
        mut self,
        describe: impl Fn(usize, &mut App) -> Vec<UnseenItem> + 'static,
        reach: impl Fn(usize, accesskit::Action, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.unseen = Some(UnseenItems {
            describe: Box::new(describe),
            reach: Rc::new(reach),
        });
        self
    }

    /// Set the sizing behavior for the list.
    pub fn with_sizing_behavior(mut self, behavior: ListSizingBehavior) -> Self {
        self.sizing_behavior = behavior;
        self
    }
}

/// The list state that views must hold on behalf of the list element.
#[derive(Clone)]
pub struct ListState(Rc<RefCell<StateInner>>);

impl std::fmt::Debug for ListState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ListState")
    }
}

struct StateInner {
    last_layout_bounds: Option<Bounds<Pixels>>,
    last_padding: Option<Edges<Pixels>>,
    items: SumTree<ListItem>,
    scroll_anchor: Option<ScrollAnchor>,
    alignment: ListAlignment,
    overdraw: Pixels,
    reset: bool,
    scroll_handler: Option<Box<dyn FnMut(&ListScrollEvent, &mut Window, &mut App)>>,
    scrollbar_drag_start_height: Option<Pixels>,
    measuring_behavior: ListMeasuringBehavior,
    item_measurement_ready: Option<Box<dyn Fn(usize, &App) -> bool>>,
    follow_state: FollowState,
    /// Aspen fork: where the last layout put the top of the view, moved with the items spliced
    /// since. A list aligned to its bottom with no anchor is pinned to its end, and its logical
    /// scroll top is past its last item.
    last_scroll_top: Option<ListOffset>,
    /// Aspen fork: the item each layout centres in the view, until the reader scrolls
    /// (`scroll_to_center_item`).
    centred: Option<usize>,
    /// Aspen fork: what of the top of the centred item is left out of what is centred
    /// (`scroll_to_center_item_below`).
    centred_lead: AbsoluteLength,
    /// Aspen fork: whether the view, scrolled anywhere but its end, keeps its bottom edge when
    /// the list loses height (`shrinking_keeps_bottom_edge`).
    shrink_keeps_bottom: bool,
    /// Aspen fork: what scrolling past an end does (`ListState::overscroll`).
    overscroll: Overscroll,
    /// Aspen fork: how far past an end the reader has scrolled, and how it is drawn.
    stretch: Stretch,
    /// Aspen fork: how far the last layout drew the items from their places for the stretch.
    drawn_stretch: Pixels,
    /// Aspen fork: the burst of resizes the view is in, if any.
    resizing: Option<Resizing>,
    /// Aspen fork: how far layouts have moved the view down the content to keep its bottom edge
    /// since `ListState::take_bottom_edge_kept` last asked.
    bottom_edge_kept: Pixels,
    /// Aspen fork: the focus handle of the item drawn wherever it is (`ListState::keep_drawn`).
    kept_drawn: Option<FocusHandle>,
    /// Aspen fork: the finger last put on the list, under which nothing in view moves but by it:
    /// a list pinned to its end stays where it is while that finger is down, whatever grows or is
    /// added below, and goes to its end once it has lifted.
    finger: Option<TouchId>,
    /// Aspen fork: whether the layout under way keeps a list pinned to its end where it is.
    held: bool,
    /// Aspen fork: whether a scroll, or whoever holds the list, has sent it to its end since the
    /// last layout, which goes there even under a finger.
    sent_to_end: bool,
}

/// Aspen fork: changes of the view's height that follow one another within [`RESIZE_BURST`] are
/// one change, judged by the height lost or gained across them all, as the TypeScript client's
/// `observeViewport` judges them: a keyboard's come in steps, and judging each alone would keep
/// the bottom edge through one and the view's top through the next, moving what is in view by
/// the step.
#[derive(Clone, Copy, Debug)]
struct Resizing {
    /// The height before the burst's first change.
    from: Pixels,
    /// How far the bottom edge has been kept: what the burst has lost so far, or nothing while
    /// it has gained.
    kept: Pixels,
    /// When its last change was laid out, on the wall clock, as the TypeScript client's timer
    /// counts: where the app is driven headless the executor's clock stands still, and every
    /// resize would be of one burst.
    at: Instant,
}

/// How soon a change of height must follow the last to be of its burst (`RESIZE_BURST_MS`).
const RESIZE_BURST: Duration = Duration::from_millis(250);

/// Aspen fork: what a list does when the reader scrolls past one of its ends, as the platform's
/// own scroll views do. The platform is decided by the application, in one place.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Overscroll {
    /// It stops at the end, as GPUI's list, and browsers on Linux and Windows, stop.
    #[default]
    Stops,
    /// The end stretches like a rubber band under a pointer's precise scrolling (a trackpad's)
    /// and springs back once let go, as `NSScrollView` and `UIScrollView` do. The view's place
    /// does not move meanwhile: the items are drawn displaced, and are laid out where they were.
    Elastic,
}

/// Aspen fork: the stretch of an elastic list past an end. Its measurements are those
/// gpui-base's `ScrollBounce` fitted to `NSScrollView` on macOS: the stretch follows about
/// 0.075 of a trackpad's (accelerated) travel at first, never reaching 36 pixels, and returns at
/// 12.5 per second.
#[derive(Clone, Copy, Debug, Default)]
struct Stretch {
    /// How far past an end the reader has scrolled: negative past the start (the items drawn
    /// lower), positive past the end.
    travel: Pixels,
    /// When the last packet past an end arrived; a pause as long as [`STRETCH_GAP`] lets go.
    moved_at: Option<Instant>,
    /// When the stretch was let go of, and how far it was drawn then, as it springs back.
    released: Option<(Instant, Pixels)>,
}

/// The farthest a stretch is drawn, which it never reaches.
const STRETCH_LIMIT: f32 = 36.;
/// The share of the travel a stretch follows at first.
const STRETCH_TRACKING: f32 = 0.075;
/// How fast a released stretch returns, per second (`2π / 0.5026 s`).
const STRETCH_RETURN: f32 = 12.5;
/// A pause in a gesture's packets that lets go of the stretch: momentum and pointers that send
/// no phase end their stream so.
const STRETCH_GAP: Duration = Duration::from_millis(250);

impl Stretch {
    /// Where `travel` past an end is drawn: a rubber band's curve, `(1 - 1 / (x·c/d + 1))·d`.
    fn drawn_at(travel: Pixels) -> Pixels {
        let x = travel.as_f32().abs();
        let drawn = (1. - 1. / (x * STRETCH_TRACKING / STRETCH_LIMIT + 1.)) * STRETCH_LIMIT;
        px(drawn.copysign(travel.as_f32()))
    }

    /// The travel drawn at `drawn`, which a gesture taking hold of a returning stretch resumes.
    fn travel_for(drawn: Pixels) -> Pixels {
        let d = drawn.as_f32().abs().min(STRETCH_LIMIT * 0.999);
        px((STRETCH_LIMIT / STRETCH_TRACKING * d / (STRETCH_LIMIT - d)).copysign(drawn.as_f32()))
    }

    /// Where the stretch is drawn at `now`, `None` once it has returned.
    fn drawn(&self, now: Instant) -> Option<Pixels> {
        let drawn = match self.released {
            None => Self::drawn_at(self.travel),
            Some((at, from)) => {
                let t = now.saturating_duration_since(at).as_secs_f32() * STRETCH_RETURN;
                from * ((1. + t) * (-t).exp())
            }
        };
        (drawn.abs() >= px(0.5)).then_some(drawn)
    }

    /// Lets go of a stretch still held, to spring back from where it is drawn.
    fn release(&mut self, now: Instant) {
        if self.released.is_none() && self.travel != px(0.) {
            self.released = Some((now, Self::drawn_at(self.travel)));
        }
    }

    /// The travel a gesture resumes from, taking hold of a stretch springing back.
    fn take_hold(&mut self, now: Instant) -> Pixels {
        if self.released.take().is_some() {
            self.travel = self
                .drawn(now)
                .map_or(px(0.), |drawn| Self::travel_for(drawn));
        }
        self.travel
    }
}

#[derive(Clone, Copy)]
struct ScrollAnchor {
    position: ListOffset,
    pending: Option<PendingScroll>,
    provisional: bool,
    pending_end: bool,
    /// Aspen fork: what `StateInner::shift_anchor` moved the view down while the anchor's item
    /// waited to be measured, added once `pending` is resolved.
    pending_shift: Pixels,
}

#[derive(Clone, Copy)]
enum PendingScroll {
    Absolute(Pixels),
    Proportional(f32),
}

enum ScrollAnchorMode {
    Absolute,
    Proportional,
}

/// Controls whether the list automatically follows new content at the end.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FollowMode {
    /// Normal scrolling — no automatic following.
    #[default]
    Normal,
    /// The list should auto-scroll along with the tail, when scrolled to bottom.
    Tail,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum FollowState {
    #[default]
    Normal,
    Tail {
        is_following: bool,
    },
}

impl FollowState {
    fn is_following(&self) -> bool {
        matches!(self, FollowState::Tail { is_following: true })
    }

    fn has_stopped_following(&self) -> bool {
        matches!(
            self,
            FollowState::Tail {
                is_following: false
            }
        )
    }

    fn start_following(&mut self) {
        if let FollowState::Tail {
            is_following: false,
        } = self
        {
            *self = FollowState::Tail { is_following: true };
        }
    }

    fn stop_following(&mut self) {
        if let FollowState::Tail { is_following: true } = self {
            *self = FollowState::Tail {
                is_following: false,
            };
        }
    }
}

/// Whether the list is scrolling from top to bottom or bottom to top.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListAlignment {
    /// The list is scrolling from top to bottom, like most lists.
    Top,
    /// The list is scrolling from bottom to top, like a chat log.
    Bottom,
}

/// A scroll event that has been converted to be in terms of the list's items.
pub struct ListScrollEvent {
    /// The range of items currently visible in the list, after applying the scroll event.
    pub visible_range: Range<usize>,

    /// The number of items that are currently visible in the list, after applying the scroll event.
    pub count: usize,

    /// Whether the list has been scrolled.
    pub is_scrolled: bool,

    /// Whether the list is currently in follow-tail mode (auto-scrolling to end).
    pub is_following_tail: bool,
}

/// The sizing behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListSizingBehavior {
    /// The list should calculate its size based on the size of its items.
    Infer,
    /// The list should not calculate a fixed size.
    #[default]
    Auto,
}

/// The measuring behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListMeasuringBehavior {
    /// Measure all items in the list.
    /// Note: This can be expensive for the first frame in a large list.
    Measure(bool),
    /// Only measure visible items
    #[default]
    Visible,
}

impl ListMeasuringBehavior {
    fn reset(&mut self) {
        match self {
            ListMeasuringBehavior::Measure(has_measured) => *has_measured = false,
            ListMeasuringBehavior::Visible => {}
        }
    }
}

/// The horizontal sizing behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListHorizontalSizingBehavior {
    /// List items' width can never exceed the width of the list.
    #[default]
    FitList,
    /// List items' width may go over the width of the list, if any item is wider.
    Unconstrained,
}

struct LayoutItemsResponse {
    max_item_width: Pixels,
    scroll_top: ListOffset,
    item_layouts: VecDeque<ItemLayout>,
}

struct ItemLayout {
    index: usize,
    element: AnyElement,
    size: Size<Pixels>,
}

/// Frame state used by the [List] element after layout.
pub struct ListPrepaintState {
    hitbox: Hitbox,
    layout: LayoutItemsResponse,
}

#[derive(Clone)]
enum ListItem {
    Unmeasured {
        size_hint: Option<Size<Pixels>>,
        focus_handle: Option<FocusHandle>,
    },
    Measured {
        size: Size<Pixels>,
        focus_handle: Option<FocusHandle>,
    },
}

impl ListItem {
    fn with_measurement(&self, size: Size<Pixels>, ready: bool) -> Self {
        if ready {
            Self::Measured {
                size,
                focus_handle: self.focus_handle(),
            }
        } else {
            Self::Unmeasured {
                size_hint: Some(size),
                focus_handle: self.focus_handle(),
            }
        }
    }

    fn size(&self) -> Option<Size<Pixels>> {
        if let ListItem::Measured { size, .. } = self {
            Some(*size)
        } else {
            None
        }
    }

    fn size_hint(&self) -> Option<Size<Pixels>> {
        match self {
            ListItem::Measured { size, .. } => Some(*size),
            ListItem::Unmeasured { size_hint, .. } => *size_hint,
        }
    }

    fn focus_handle(&self) -> Option<FocusHandle> {
        match self {
            ListItem::Unmeasured { focus_handle, .. } | ListItem::Measured { focus_handle, .. } => {
                focus_handle.clone()
            }
        }
    }

    fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        match self {
            ListItem::Unmeasured { focus_handle, .. } | ListItem::Measured { focus_handle, .. } => {
                focus_handle
                    .as_ref()
                    .is_some_and(|handle| handle.contains_focused(window, cx))
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ListItemSummary {
    count: usize,
    height: Pixels,
    has_focus_handles: bool,
    has_unknown_height: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Count(usize);

#[derive(Clone, Debug, Default)]
struct Height(Pixels);

impl ListState {
    /// Construct a new list state, for storage on a view.
    ///
    /// The overdraw parameter controls how much extra space is rendered
    /// above and below the visible area. Elements within this area will
    /// be measured even though they are not visible. This can help ensure
    /// that the list doesn't flicker or pop in when scrolling.
    pub fn new(item_count: usize, alignment: ListAlignment, overdraw: Pixels) -> Self {
        Self(Rc::new(RefCell::new(StateInner {
            last_layout_bounds: None,
            last_padding: None,
            items: Self::unmeasured_items(item_count, None),
            scroll_anchor: None,
            alignment,
            overdraw,
            scroll_handler: None,
            reset: false,
            scrollbar_drag_start_height: None,
            measuring_behavior: ListMeasuringBehavior::default(),
            item_measurement_ready: None,
            follow_state: FollowState::default(),
            last_scroll_top: None,
            centred: None,
            centred_lead: AbsoluteLength::Pixels(px(0.)),
            shrink_keeps_bottom: false,
            overscroll: Overscroll::Stops,
            stretch: Stretch::default(),
            drawn_stretch: px(0.),
            resizing: None,
            bottom_edge_kept: px(0.),
            kept_drawn: None,
            finger: None,
            held: false,
            sent_to_end: false,
        })))
    }

    fn unmeasured_items(count: usize, size_hint: Option<Size<Pixels>>) -> SumTree<ListItem> {
        SumTree::from_iter(
            (0..count).map(|_| ListItem::Unmeasured {
                size_hint,
                focus_handle: None,
            }),
            (),
        )
    }

    /// Set the list to measure all items in the list in the first layout phase.
    ///
    /// This is useful for ensuring that the scrollbar size is correct instead of based on only rendered elements.
    pub fn measure_all(self) -> Self {
        self.0.borrow_mut().measuring_behavior = ListMeasuringBehavior::Measure(false);
        self
    }

    /// Aspen fork: while the list is scrolled anywhere but its end, losing height keeps the
    /// view's bottom edge where it was in the content, so what stood just above whatever took the
    /// height (a message box growing) stays in view; gaining height keeps the view's top, and the
    /// new room shows what lies below. A list pinned to its end stays at its end either way.
    /// Changes of height within 250 ms of one another are judged as one, by what they lost or
    /// gained in all.
    pub fn shrinking_keeps_bottom_edge(self) -> Self {
        self.0.borrow_mut().shrink_keeps_bottom = true;
        self
    }

    /// Aspen fork: what scrolling past an end does; [`Overscroll::Stops`] unless set.
    pub fn overscroll(self, overscroll: Overscroll) -> Self {
        self.0.borrow_mut().overscroll = overscroll;
        self
    }

    /// Aspen fork: how far the last layout drew the items from where they are laid out, for a
    /// stretch past an end: down (positive) past the start, up past the end.
    pub fn drawn_stretch(&self) -> Pixels {
        self.0.borrow().drawn_stretch
    }

    /// Pre-populate every unmeasured item with a uniform height hint so the scrollbar thumb
    /// is correctly sized from the first frame, without measuring all items up front.
    ///
    /// As items are actually rendered their real heights replace the hint, so the scrollbar
    /// converges to the exact size over time. This is a cheaper alternative to [`Self::measure_all`]
    /// for lists where items have roughly uniform heights (e.g. table rows).
    pub fn with_uniform_item_height(self, height: Pixels) -> Self {
        {
            let mut state = self.0.borrow_mut();
            let size_hint = size(px(0.), height);
            state.items = SumTree::from_iter(
                state.items.iter().map(|item| ListItem::Unmeasured {
                    size_hint: Some(item.size_hint().unwrap_or(size_hint)),
                    focus_handle: item.focus_handle(),
                }),
                (),
            );
        }
        self
    }

    /// Reset this instantiation of the list state.
    ///
    /// Note that this will cause scroll events to be dropped until the next paint.
    pub fn reset(&self, element_count: usize) {
        self.reset_with_size_hint(element_count, None);
    }

    /// Reset the list to `element_count` items, pre-populating every item with a
    /// uniform height hint so the scrollbar thumb is correctly sized from the first
    /// frame even for off-screen items.
    pub fn reset_with_uniform_height(&self, element_count: usize, height: Pixels) {
        self.reset_with_size_hint(element_count, Some(size(px(0.), height)));
    }

    fn reset_with_size_hint(&self, count: usize, size_hint: Option<Size<Pixels>>) {
        let mut state = self.0.borrow_mut();
        state.reset = true;
        state.measuring_behavior.reset();
        // Aspen fork: what was centred is gone with the items.
        state.centred = None;
        state.set_scroll_anchor(None);
        state.scrollbar_drag_start_height = None;
        state.items = Self::unmeasured_items(count, size_hint);
    }

    /// Remeasure all items while preserving proportional scroll position.
    ///
    /// Use this when item heights may have changed (e.g., font size changes)
    /// but the number and identity of items remains the same.
    pub fn remeasure(&self) {
        let count = self.item_count();
        self.remeasure_items_with_scroll_anchor(0..count, ScrollAnchorMode::Proportional);
    }

    /// Mark items in `range` as needing remeasurement while preserving
    /// the current scroll position. Unlike [`Self::splice`], this does
    /// not change the number of items or blow away `logical_scroll_top`.
    ///
    /// Use this when an item's content has changed and its rendered
    /// height may be different (e.g., streaming text, tool results
    /// loading), but the item itself still exists at the same index.
    pub fn remeasure_items(&self, range: Range<usize>) {
        self.remeasure_items_with_scroll_anchor(range, ScrollAnchorMode::Absolute);
    }

    fn remeasure_items_with_scroll_anchor(&self, range: Range<usize>, mode: ScrollAnchorMode) {
        let state = &mut *self.0.borrow_mut();

        if let Some(anchor) = state.scroll_anchor.as_mut()
            && range.contains(&anchor.position.item_ix)
        {
            anchor.pending = match mode {
                // Aspen fork: a share asked for and not yet laid out stands, since the offset
                // kept here is from before the item changed as the share allows for.
                ScrollAnchorMode::Absolute => match anchor.pending {
                    Some(PendingScroll::Proportional(fraction)) => {
                        Some(PendingScroll::Proportional(fraction))
                    }
                    _ => Some(PendingScroll::Absolute(anchor.position.offset_in_item)),
                },
                ScrollAnchorMode::Proportional => {
                    let (_, _, item) = state.items.find::<Count, _>(
                        (),
                        &Count(anchor.position.item_ix),
                        Bias::Right,
                    );
                    item.and_then(|item| item.size())
                        .map(|size| {
                            let fraction = if size.height > px(0.) {
                                (anchor.position.offset_in_item / size.height).clamp(0., 1.)
                            } else {
                                0.
                            };
                            PendingScroll::Proportional(fraction)
                        })
                        .or(anchor.pending)
                }
            };
        }

        // Rebuild the tree, replacing items in the range with
        // Unmeasured copies that keep their focus handles.
        let new_items = {
            let mut cursor = state.items.cursor::<Count>(());
            let mut new_items = cursor.slice(&Count(range.start), Bias::Right);
            let invalidated = cursor.slice(&Count(range.end), Bias::Right);
            new_items.extend(
                invalidated.iter().map(|item| ListItem::Unmeasured {
                    size_hint: item.size_hint(),
                    focus_handle: item.focus_handle(),
                }),
                (),
            );
            new_items.append(cursor.suffix(), ());
            new_items
        };
        state.items = new_items;
        state.measuring_behavior.reset();
    }

    /// The number of items in this list.
    pub fn item_count(&self) -> usize {
        self.0.borrow().items.summary().count
    }

    /// Whether the list is scrolled to the end, or `None` if the list is
    /// not scrollable or the total content height is not yet known.
    pub fn is_scrolled_to_end(&self) -> Option<bool> {
        let state = self.0.borrow();
        let bounds = state.last_layout_bounds?;
        let summary = state.items.summary();
        if summary.has_unknown_height {
            return None;
        }
        let padding = state.last_padding.unwrap_or_default();
        let content_height = summary.height + padding.top + padding.bottom;
        let scroll_max = (content_height - bounds.size.height).max(px(0.));
        if scroll_max <= px(0.) {
            return None;
        }
        let scroll_top = state.scroll_top(&state.logical_scroll_top());
        Some(scroll_top >= scroll_max)
    }

    /// Inform the list state that the items in `old_range` have been replaced
    /// by `count` new items that must be recalculated.
    pub fn splice(&self, old_range: Range<usize>, count: usize) {
        self.splice_focusable(old_range, (0..count).map(|_| None))
    }

    /// Aspen fork: has the item given `focus_handle` drawn though it is out of view, as the item
    /// focus is in is, so Tab can reach it from outside the list. The item focus is in is drawn
    /// rather than it where both are out of view.
    pub fn keep_drawn(&self, focus_handle: Option<FocusHandle>) {
        self.0.borrow_mut().kept_drawn = focus_handle;
    }

    /// Register with the list state that the items in `old_range` have been replaced
    /// by new items. As opposed to [`Self::splice`], this method allows an iterator of optional focus handles
    /// to be supplied to properly integrate with items in the list that can be focused. If a focused item
    /// is scrolled out of view, the list will continue to render it to allow keyboard interaction.
    pub fn splice_focusable(
        &self,
        old_range: Range<usize>,
        focus_handles: impl IntoIterator<Item = Option<FocusHandle>>,
    ) {
        let state = &mut *self.0.borrow_mut();

        let mut spliced_count = 0;
        let replacements = focus_handles.into_iter().map(|focus_handle| {
            spliced_count += 1;
            ListItem::Unmeasured {
                size_hint: None,
                focus_handle,
            }
        });
        state.items = replace_item_range(&state.items, old_range.clone(), replacements);

        // Aspen fork: the centred item moves with the items before it, and goes if replaced.
        state.centred = state.centred.and_then(|centred| {
            if old_range.contains(&centred) {
                None
            } else if old_range.end <= centred {
                Some(centred - old_range.len() + spliced_count)
            } else {
                Some(centred)
            }
        });

        // Aspen fork: so does the top of the view as last laid out, which a scroll before the next
        // layout moves from.
        if let Some(top) = state.last_scroll_top.as_mut() {
            if old_range.contains(&top.item_ix) {
                *top = ListOffset {
                    item_ix: old_range.start,
                    offset_in_item: px(0.),
                };
            } else if old_range.end <= top.item_ix {
                top.item_ix = top.item_ix - old_range.len() + spliced_count;
            }
        }

        if let Some(anchor) = state.scroll_anchor.as_mut() {
            if anchor.provisional && old_range.start <= anchor.position.item_ix {
                anchor.provisional = false;
                anchor.pending = None;
                anchor.position.offset_in_item += std::mem::take(&mut anchor.pending_shift);
            }
            if old_range.contains(&anchor.position.item_ix) {
                anchor.position = ListOffset {
                    item_ix: old_range.start,
                    offset_in_item: px(0.),
                };
                anchor.pending = None;
                anchor.pending_shift = px(0.);
            } else if old_range.end <= anchor.position.item_ix {
                anchor.position.item_ix = anchor.position.item_ix - old_range.len() + spliced_count;
            }
        }
    }

    /// Set a handler that will be called when the list is scrolled.
    pub fn set_scroll_handler(
        &self,
        handler: impl FnMut(&ListScrollEvent, &mut Window, &mut App) + 'static,
    ) {
        self.0.borrow_mut().scroll_handler = Some(Box::new(handler))
    }

    /// Get the current scroll offset, in terms of the list's items.
    pub fn logical_scroll_top(&self) -> ListOffset {
        self.0.borrow().logical_scroll_top()
    }

    /// Scroll the list by the given offset
    pub fn scroll_by(&self, distance: Pixels) {
        if distance == px(0.) {
            return;
        }

        let current_offset = self.logical_scroll_top();
        let state = &mut *self.0.borrow_mut();
        // Aspen fork: a scroll lets go of the centred item.
        state.centred = None;

        if distance < px(0.) {
            state.follow_state.stop_following();
        }

        let mut cursor = state.items.cursor::<ListItemSummary>(());
        cursor.seek(&Count(current_offset.item_ix), Bias::Right);

        let start_pixel_offset = cursor.start().height + current_offset.offset_in_item;
        let new_pixel_offset = (start_pixel_offset + distance).max(px(0.));
        if new_pixel_offset > start_pixel_offset {
            cursor.seek_forward(&Height(new_pixel_offset), Bias::Right);
        } else {
            cursor.seek(&Height(new_pixel_offset), Bias::Right);
        }

        let scroll_top = ListOffset {
            item_ix: cursor.start().count,
            offset_in_item: new_pixel_offset - cursor.start().height,
        };
        drop(cursor);
        state.set_scroll_anchor(Some(scroll_top));
    }

    /// Scroll the list to the very end (past the last item).
    ///
    /// Unlike [`scroll_to_reveal_item`], this uses the total item count as the
    /// anchor, so the list's layout pass will walk backwards from the end and
    /// always show the bottom of the last item — even when that item is still
    /// growing (e.g. during streaming).
    pub fn scroll_to_end(&self) {
        let state = &mut *self.0.borrow_mut();
        // Aspen fork: a scroll lets go of the centred item.
        state.centred = None;
        let item_count = state.items.summary().count;
        state.set_scroll_anchor(Some(ListOffset {
            item_ix: item_count,
            offset_in_item: px(0.),
        }));
    }

    /// Set the follow mode for the list. In `Tail` mode, the list
    /// will auto-scroll to the end and re-engage after the user
    /// scrolls back to the bottom. In `Normal` mode, no automatic
    /// following occurs.
    pub fn set_follow_mode(&self, mode: FollowMode) {
        if mode == FollowMode::Normal {
            self.pause_following_tail();
        }
        let state = &mut *self.0.borrow_mut();

        match mode {
            FollowMode::Normal => {
                state.follow_state = FollowState::Normal;
            }
            FollowMode::Tail => {
                state.follow_state = FollowState::Tail { is_following: true };
                if matches!(mode, FollowMode::Tail) {
                    let item_count = state.items.summary().count;
                    state.set_scroll_anchor(Some(ListOffset {
                        item_ix: item_count,
                        offset_in_item: px(0.),
                    }));
                }
            }
        }
    }

    /// Pause tail-following, freezing the list at its current scroll
    /// position. Unlike [`Self::set_follow_mode`] with [`FollowMode::Normal`],
    /// this keeps the list in `Tail` mode, so it will resume following
    /// automatically once the view returns to the bottom. No-op when the list
    /// isn't currently following.
    ///
    /// Useful when something other than the user grows an item (e.g. zooming a
    /// diagram) and the current position should stay put rather than snapping
    /// to the end.
    pub fn pause_following_tail(&self) {
        let state = &mut *self.0.borrow_mut();
        if state.follow_state.is_following()
            && let Some(anchor) = state.scroll_anchor.as_mut()
        {
            anchor.pending_end = false;
        }
        state.follow_state.stop_following();
    }

    /// Sets a predicate queried after item layout to determine whether the measured height is stable.
    /// Measurements reported as `false` remain provisional and are retried on later layouts.
    /// The consumer must request a new frame when measurement becomes ready.
    pub fn set_item_measurement_readiness(&self, ready: impl Fn(usize, &App) -> bool + 'static) {
        self.0.borrow_mut().item_measurement_ready = Some(Box::new(ready));
    }

    /// Returns whether the list is currently actively following the
    /// tail (snapping to the end on each layout).
    pub fn is_following_tail(&self) -> bool {
        matches!(
            self.0.borrow().follow_state,
            FollowState::Tail { is_following: true }
        )
    }

    /// Scroll the list to the given offset
    pub fn scroll_to(&self, mut scroll_top: ListOffset) {
        let state = &mut *self.0.borrow_mut();
        // Aspen fork: a scroll lets go of the centred item.
        state.centred = None;
        let item_count = state.items.summary().count;
        if scroll_top.item_ix >= item_count {
            scroll_top.item_ix = item_count;
            scroll_top.offset_in_item = px(0.);
        }

        if scroll_top.item_ix < item_count {
            state.follow_state.stop_following();
        }

        state.set_scroll_anchor(Some(scroll_top));
    }

    /// Scroll the list to the given item, such that the item is fully visible.
    pub fn scroll_to_reveal_item(&self, ix: usize) {
        let state = &mut *self.0.borrow_mut();

        // Aspen fork: from where the view is, which a list pinned to its end does not say as its
        // logical scroll top (the item count).
        let mut scroll_top = state.laid_out_scroll_top();
        let height = state
            .last_layout_bounds
            .map_or(px(0.), |bounds| bounds.size.height);
        let padding = state.last_padding.unwrap_or_default();

        // Aspen fork: an item measured and wholly in view is revealed already, so nothing moves
        // and nothing about the view changes, as a browser leaves what it focuses in view where
        // it is: a list pinned to its end stays pinned, and a centred item stays centred.
        if ix < state.items.summary().count {
            let mut cursor = state.items.cursor::<ListItemSummary>(());
            cursor.seek(&Count(ix), Bias::Right);
            let item_top = cursor.start().height;
            cursor.seek_forward(&Count(ix + 1), Bias::Right);
            let item_bottom = cursor.start().height;
            let view_top = state.scroll_top(&scroll_top);
            if item_bottom > item_top
                && item_top >= view_top
                && item_bottom <= view_top + height - padding.top - padding.bottom
            {
                return;
            }
        }
        // Aspen fork: a scroll lets go of the centred item.
        state.centred = None;

        // Aspen fork: whether the reveal brings the list's end into view.
        let to_end;
        if ix <= scroll_top.item_ix {
            to_end = false;
            scroll_top.item_ix = ix;
            scroll_top.offset_in_item = px(0.);
        } else {
            to_end = ix + 1 == state.items.summary().count;
            let mut cursor = state.items.cursor::<ListItemSummary>(());
            cursor.seek(&Count(ix + 1), Bias::Right);
            let bottom = cursor.start().height + padding.top;
            let goal_top = px(0.).max(bottom - height + padding.bottom);

            cursor.seek(&Height(goal_top), Bias::Left);
            let start_ix = cursor.start().count;
            let start_item_top = cursor.start().height;

            if start_ix >= scroll_top.item_ix {
                scroll_top.item_ix = start_ix;
                scroll_top.offset_in_item = goal_top - start_item_top;
            }
        }

        // Aspen fork: revealing the last item of a list aligned to its bottom, from above, leaves
        // the list pinned to its end, as a scroll to the end does, so what comes after it follows.
        if state.alignment == ListAlignment::Bottom && to_end {
            state.set_scroll_anchor(None);
            return;
        }
        state.set_scroll_anchor(Some(scroll_top));
    }

    /// Aspen fork: centres the item `ix` in the view, or puts its top at the view's top when it
    /// is taller than the view, and keeps it so through every layout, whatever changes around it
    /// or inside it, until the list is scrolled by the reader or by any other call that scrolls
    /// it, or the item is spliced away. A list that cannot scroll that far shows as near as it
    /// goes.
    pub fn scroll_to_center_item(&self, ix: usize) {
        self.scroll_to_center_item_below(ix, px(0.));
    }

    /// Aspen fork: [`Self::scroll_to_center_item`], centring what of the item lies below the
    /// first `lead` of it: space an item keeps above what it draws, as a gap from the item
    /// before, is not what the reader is shown the middle of.
    pub fn scroll_to_center_item_below(&self, ix: usize, lead: impl Into<AbsoluteLength>) {
        let state = &mut *self.0.borrow_mut();
        if ix < state.items.summary().count {
            state.follow_state.stop_following();
            state.centred = Some(ix);
            state.centred_lead = lead.into();
        }
    }

    /// Aspen fork: holds a list aligned to its bottom and pinned to its end by the item at the
    /// top of the view instead, as though the reader had scrolled there, so items spliced in
    /// after its end come below the view rather than carrying the view to the new end. A list
    /// not pinned is left as it is.
    pub fn hold_end(&self) {
        let state = &mut *self.0.borrow_mut();
        if state.alignment != ListAlignment::Bottom
            || state.scroll_anchor.is_some()
            || state.last_layout_bounds.is_none()
        {
            return;
        }
        let top = state.list_offset_at_y(state.max_scroll_offset());
        state.follow_state.stop_following();
        state.set_scroll_anchor(Some(top));
    }

    /// Aspen fork: the item [`Self::scroll_to_center_item`] holds centred, while it does.
    pub fn centred_item(&self) -> Option<usize> {
        self.0.borrow().centred
    }

    /// Aspen fork: whether the list is aligned to its bottom and pinned to its end, each layout
    /// putting its last item at the bottom of the view, rather than held by an item.
    pub fn is_pinned_to_end(&self) -> bool {
        let state = self.0.borrow();
        state.alignment == ListAlignment::Bottom && state.scroll_anchor.is_none()
    }

    /// Aspen fork: how far layouts have moved the view down the content to keep its bottom edge
    /// as the view lost height (`shrinking_keeps_bottom_edge`) since this was last asked, which a
    /// record of the view's moves takes as meant.
    pub fn take_bottom_edge_kept(&self) -> Pixels {
        std::mem::take(&mut self.0.borrow_mut().bottom_edge_kept)
    }

    /// Aspen fork: where the last layout put the top of the view, which differs from
    /// [`Self::logical_scroll_top`] while a list aligned to its bottom is pinned to its end.
    pub fn laid_out_scroll_top(&self) -> ListOffset {
        self.0.borrow().laid_out_scroll_top()
    }

    /// Get the bounds for the given item in window coordinates, if it's
    /// been rendered.
    ///
    /// Aspen fork: an item above the top of the view has bounds too, once measured, and the top
    /// of the view is where the last layout put it.
    pub fn bounds_for_item(&self, ix: usize) -> Option<Bounds<Pixels>> {
        let state = &*self.0.borrow();

        let bounds = state.last_layout_bounds.unwrap_or_default();
        let padding = state.last_padding.unwrap_or_default();
        let scroll_top = state.laid_out_scroll_top();

        let mut cursor = state.items.cursor::<ListItemSummary>(());
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);

        let scroll_top = cursor.start().height + scroll_top.offset_in_item;

        cursor.seek(&Count(ix), Bias::Right);
        if let Some(&ListItem::Measured { size, .. }) = cursor.item()
            && cursor.start().count == ix
        {
            let top = bounds.top() + cursor.start().height - scroll_top;
            return Some(Bounds::from_corners(
                point(bounds.left() + padding.left, top),
                point(bounds.right() - padding.right, top + size.height),
            ));
        }
        None
    }

    /// Call this method when the user starts dragging the scrollbar.
    ///
    /// This will prevent the height reported to the scrollbar from changing during the drag
    /// as items in the overdraw get measured, and help offset scroll position changes accordingly.
    pub fn scrollbar_drag_started(&self) {
        let mut state = self.0.borrow_mut();
        state.scrollbar_drag_start_height = Some(state.items.summary().height);
    }

    /// Called when the user stops dragging the scrollbar.
    ///
    /// See `scrollbar_drag_started`.
    pub fn scrollbar_drag_ended(&self) {
        self.0.borrow_mut().scrollbar_drag_start_height.take();
    }

    /// Returns `true` if the scrollbar is currently being dragged.
    ///
    /// This is set between [`scrollbar_drag_started`](Self::scrollbar_drag_started)
    /// and [`scrollbar_drag_ended`](Self::scrollbar_drag_ended) calls. Useful for
    /// consumers that need to distinguish scrollbar drags from wheel/trackpad scrolls,
    /// e.g. to suppress auto-scroll behavior during manual positioning.
    pub fn is_scrollbar_dragging(&self) -> bool {
        self.0.borrow().scrollbar_drag_start_height.is_some()
    }

    /// Set the offset from the scrollbar
    pub fn set_offset_from_scrollbar(&self, point: Point<Pixels>) {
        self.0.borrow_mut().set_offset_from_scrollbar(point);
    }

    /// Returns the maximum scroll offset according to the items we have measured.
    /// This value remains constant while dragging to prevent the scrollbar from moving away unexpectedly.
    pub fn max_offset_for_scrollbar(&self) -> Point<Pixels> {
        let state = self.0.borrow();
        point(Pixels::ZERO, state.max_scroll_offset())
    }

    /// Returns the current scroll offset adjusted for the scrollbar.
    ///
    /// The returned offset has a negative `y` component representing
    /// how far the content has scrolled.
    pub fn scroll_px_offset_for_scrollbar(&self) -> Point<Pixels> {
        let state = &self.0.borrow();

        if state.scroll_anchor.is_none() && state.alignment == ListAlignment::Bottom {
            return Point::new(px(0.), -state.max_scroll_offset());
        }

        Point::new(px(0.), -state.scroll_top(&state.logical_scroll_top()))
    }

    /// Return the bounds of the viewport in pixels.
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().last_layout_bounds.unwrap_or_default()
    }

    /// Returns whether the item is entirely above the viewport, or `None` if
    /// the list has not measured enough layout to know.
    ///
    /// A zero-height viewport still yields a definitive answer: callers may
    /// size sibling UI based on this query (potentially squeezing the list
    /// itself to zero height), so returning `None` in that case would make
    /// the answer oscillate from frame to frame.
    pub fn item_is_above_viewport(&self, ix: usize) -> Option<bool> {
        let viewport_bounds = self.0.borrow().last_layout_bounds?;

        let scroll_top = self.laid_out_scroll_top();
        if ix < scroll_top.item_ix {
            // Rows before the logical scroll top have no item bounds, but
            // their position relative to the viewport is known from scroll state.
            return Some(true);
        }

        let item_bounds = self.bounds_for_item(ix)?;
        Some(item_bounds.bottom() <= viewport_bounds.top())
    }

    /// Returns whether the item is entirely below the viewport, or `None` if
    /// the list has not measured enough layout to know.
    ///
    /// See [`Self::item_is_above_viewport`] for why a zero-height viewport
    /// still yields a definitive answer.
    pub fn item_is_below_viewport(&self, ix: usize) -> Option<bool> {
        let viewport_bounds = self.0.borrow().last_layout_bounds?;

        let scroll_top = self.laid_out_scroll_top();
        if ix < scroll_top.item_ix {
            // Rows before the logical scroll top have no item bounds, but
            // their position relative to the viewport is known from scroll state.
            return Some(false);
        }

        let item_bounds = self.bounds_for_item(ix)?;
        Some(item_bounds.top() >= viewport_bounds.bottom())
    }
}

fn replace_item_range(
    items: &SumTree<ListItem>,
    range: Range<usize>,
    replacements: impl IntoIterator<Item = ListItem>,
) -> SumTree<ListItem> {
    let mut cursor = items.cursor::<Count>(());
    let mut result = cursor.slice(&Count(range.start), Bias::Right);
    cursor.seek_forward(&Count(range.end), Bias::Right);
    result.extend(replacements, ());
    result.append(cursor.suffix(), ());
    result
}

impl StateInner {
    /// Aspen fork: see [`ListState::laid_out_scroll_top`].
    fn laid_out_scroll_top(&self) -> ListOffset {
        match (self.scroll_anchor, self.alignment) {
            (None, ListAlignment::Bottom) => self
                .last_scroll_top
                .filter(|top| top.item_ix < self.items.summary().count)
                .unwrap_or_else(|| self.logical_scroll_top()),
            _ => self.logical_scroll_top(),
        }
    }

    /// Aspen fork: moves the anchor `distance` down the content, as `ListState::scroll_by` does
    /// for the reader.
    ///
    /// While the anchor's item waits to be measured (`ListState::remeasure`), the items around
    /// it have no heights to move across, so the distance waits with it. Returns how far the view
    /// moved, or is to move once measured: less than `distance` where the content's top stops it.
    fn shift_anchor(&mut self, distance: Pixels) -> Pixels {
        if let Some(anchor) = self.scroll_anchor.as_mut()
            && anchor.pending.is_some()
        {
            anchor.pending_shift += distance;
            return distance;
        }
        let current = self.logical_scroll_top();
        let from = self.scroll_top(&current);
        let top = (from + distance).max(px(0.));
        self.set_scroll_anchor(Some(self.list_offset_at_y(top)));
        top - from
    }

    /// Aspen fork: where the top of the view goes for the centred item `ix` to stand in the
    /// middle of a view `available_height` tall, measuring it and the items before it as needed.
    fn centred_scroll_top(
        &mut self,
        ix: usize,
        available_height: Pixels,
        available_item_space: Size<AvailableSpace>,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) -> ListOffset {
        let mut height_of = |state: &Self, ix: usize, window: &mut Window, cx: &mut App| {
            let (_, _, item) = state.items.find::<Count, _>((), &Count(ix), Bias::Right);
            item.and_then(ListItem::size)
                .map(|size| size.height)
                .unwrap_or_else(|| {
                    render_item(ix, window, cx)
                        .layout_as_root(available_item_space, window, cx)
                        .height
                })
        };
        let lead = self.centred_lead.to_pixels(window.rem_size());
        let height = height_of(self, ix, window, cx);
        let mut above = ((available_height - (height - lead)) / 2.).max(px(0.)) - lead;
        let mut top = ix;
        while above > px(0.) && top > 0 {
            top -= 1;
            above -= height_of(self, top, window, cx);
        }
        ListOffset {
            item_ix: top,
            offset_in_item: (-above).max(px(0.)),
        }
    }

    fn max_scroll_offset(&self) -> Pixels {
        let bounds = self.last_layout_bounds.unwrap_or_default();
        let height = self
            .scrollbar_drag_start_height
            .unwrap_or_else(|| self.items.summary().height);
        (height - bounds.size.height).max(px(0.))
    }

    fn visible_range(
        items: &SumTree<ListItem>,
        height: Pixels,
        scroll_top: &ListOffset,
    ) -> Range<usize> {
        let mut cursor = items.cursor::<ListItemSummary>(());
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);
        let start_y = cursor.start().height + scroll_top.offset_in_item;
        cursor.seek_forward(&Height(start_y + height), Bias::Left);
        scroll_top.item_ix..cursor.start().count + 1
    }

    #[allow(clippy::too_many_arguments)]
    fn scroll(
        &mut self,
        scroll_top: &ListOffset,
        height: Pixels,
        delta: Point<Pixels>,
        // Aspen fork: what the packet is, for the stretch past an end.
        precise: bool,
        phase: TouchPhase,
        current_view: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Aspen fork: a gesture's end lets go of the stretch, and its start takes hold of one
        // springing back.
        let now = cx.background_executor().now();
        match phase {
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.stretch.release(now);
                cx.notify(current_view);
            }
            TouchPhase::Started => {
                self.stretch.take_hold(now);
            }
            TouchPhase::Moved => {}
        }
        // Drop scroll events after a reset, since we can't calculate
        // the new logical scroll top without the item heights
        if self.reset || delta.y == px(0.) {
            return;
        }
        // Aspen fork: the reader's scroll lets go of the centred item.
        self.centred = None;

        let padding = self.last_padding.unwrap_or_default();
        let scroll_max =
            (self.items.summary().height + padding.top + padding.bottom - height).max(px(0.));
        // Aspen fork: past an end, an elastic list stretches under precise scrolling, which
        // first takes back the stretch on its way into the list.
        let stretches = self.overscroll == Overscroll::Elastic && precise && scroll_max > px(0.);
        let travel = if stretches {
            self.stretch.take_hold(now)
        } else {
            self.stretch = Stretch::default();
            px(0.)
        };
        let reached = self.scroll_top(scroll_top) + travel - delta.y;
        let new_scroll_top = reached.max(px(0.)).min(scroll_max);
        if stretches {
            self.stretch.travel = reached - new_scroll_top;
            self.stretch.moved_at = Some(now);
        }

        if self.alignment == ListAlignment::Bottom && new_scroll_top == scroll_max {
            self.set_scroll_anchor(None);
        } else {
            self.set_scroll_anchor(Some(self.list_offset_at_y(new_scroll_top)));
        }

        if delta.y > px(0.) {
            self.follow_state.stop_following();
        }

        if let Some(handler) = self.scroll_handler.as_mut() {
            let visible_range = Self::visible_range(&self.items, height, scroll_top);
            handler(
                &ListScrollEvent {
                    visible_range,
                    count: self.items.summary().count,
                    is_scrolled: self.scroll_anchor.is_some(),
                    is_following_tail: matches!(
                        self.follow_state,
                        FollowState::Tail { is_following: true }
                    ),
                },
                window,
                cx,
            );
        }

        cx.notify(current_view);
    }

    fn logical_scroll_top(&self) -> ListOffset {
        self.scroll_anchor
            .map(|anchor| anchor.position)
            .unwrap_or_else(|| match self.alignment {
                ListAlignment::Top => ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                },
                ListAlignment::Bottom => ListOffset {
                    item_ix: self.items.summary().count,
                    offset_in_item: px(0.),
                },
            })
    }

    fn scroll_top(&self, logical_scroll_top: &ListOffset) -> Pixels {
        let (start, ..) = self.items.find::<ListItemSummary, _>(
            (),
            &Count(logical_scroll_top.item_ix),
            Bias::Right,
        );
        start.height + logical_scroll_top.offset_in_item
    }

    fn list_offset_at_y(&self, y: Pixels) -> ListOffset {
        let (start, ..) = self
            .items
            .find::<ListItemSummary, _>((), &Height(y), Bias::Right);
        ListOffset {
            item_ix: start.count,
            offset_in_item: y - start.height,
        }
    }

    fn is_item_ready(&self, index: usize, cx: &App) -> bool {
        self.item_measurement_ready
            .as_ref()
            .is_none_or(|ready| ready(index, cx))
    }

    fn is_provisional(&self) -> bool {
        self.scroll_anchor.is_some_and(|anchor| anchor.provisional)
    }

    fn set_scroll_anchor(&mut self, position: Option<ListOffset>) {
        let Some(position) = position else {
            self.scroll_anchor = None;
            self.sent_to_end = true;
            return;
        };
        let pending = self
            .scroll_anchor
            .and_then(|anchor| anchor.pending)
            .filter(|_| position.item_ix < self.items.summary().count)
            .and_then(|pending| match (pending, self.is_provisional()) {
                (PendingScroll::Absolute(_), _) | (_, true) => {
                    Some(PendingScroll::Absolute(position.offset_in_item))
                }
                (PendingScroll::Proportional(_), false) => {
                    let (_, _, item) =
                        self.items
                            .find::<Count, _>((), &Count(position.item_ix), Bias::Right);
                    item.and_then(|item| item.size_hint())
                        .filter(|size| size.height > px(0.))
                        .map(|size| {
                            PendingScroll::Proportional(
                                (position.offset_in_item / size.height).clamp(0., 1.),
                            )
                        })
                }
            });
        self.scroll_anchor = Some(ScrollAnchor {
            position,
            pending,
            provisional: false,
            pending_end: false,
            pending_shift: px(0.),
        });
    }

    fn layout_all_items(
        &mut self,
        available_width: Pixels,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) {
        match &mut self.measuring_behavior {
            ListMeasuringBehavior::Visible => {
                return;
            }
            ListMeasuringBehavior::Measure(has_measured) => {
                if *has_measured {
                    return;
                }
                *has_measured = true;
            }
        }

        let available_item_space = size(
            AvailableSpace::Definite(available_width),
            AvailableSpace::MinContent,
        );

        let mut all_ready = true;
        let measured_items = self.items.iter().enumerate().map(|(ix, item)| {
            let size = item.size().unwrap_or_else(|| {
                let mut element = render_item(ix, window, cx);
                element.layout_as_root(available_item_space, window, cx)
            });

            let ready = self.is_item_ready(ix, cx);
            all_ready &= ready;
            item.with_measurement(size, ready)
        });

        self.items = SumTree::from_iter(measured_items, ());
        self.measuring_behavior = ListMeasuringBehavior::Measure(all_ready);
    }

    fn layout_items(
        &mut self,
        available_width: Option<Pixels>,
        available_height: Pixels,
        padding: &Edges<Pixels>,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) -> LayoutItemsResponse {
        let old_items = self.items.clone();
        let mut measured_items = VecDeque::new();
        let mut item_layouts = VecDeque::new();
        let mut rendered_height = padding.top;
        let mut max_item_width = px(0.);
        let mut scroll_top = self.logical_scroll_top();

        // Aspen fork: see `finger`.
        if self.held
            && self.scroll_anchor.is_none()
            && let Some(top) = self.last_scroll_top
        {
            scroll_top = top;
        } else if self.follow_state.is_following()
            || self.scroll_anchor.is_some_and(|anchor| anchor.pending_end)
        {
            scroll_top = ListOffset {
                item_ix: self.items.summary().count,
                offset_in_item: px(0.),
            };
            self.set_scroll_anchor(Some(scroll_top));
        }

        // Aspen fork: the centred item places the view afresh at every layout.
        if let Some(centred) = self
            .centred
            .filter(|centred| *centred < self.items.summary().count)
        {
            let item_space = size(
                available_width.map_or(AvailableSpace::MaxContent, AvailableSpace::Definite),
                AvailableSpace::MinContent,
            );
            scroll_top = self.centred_scroll_top(
                centred,
                available_height - padding.top - padding.bottom,
                item_space,
                render_item,
                window,
                cx,
            );
            self.set_scroll_anchor(Some(scroll_top));
        }

        let preserve_anchor = scroll_top.item_ix < self.items.summary().count;
        if !preserve_anchor {
            self.follow_state.start_following();
        }
        let mut provisional = false;
        let mut rendered_focused_item = false;

        let available_item_space = size(
            available_width.map_or(AvailableSpace::MaxContent, |width| {
                AvailableSpace::Definite(width)
            }),
            AvailableSpace::MinContent,
        );

        let mut cursor = old_items.cursor::<Count>(());

        // Render items after the scroll top, including those in the trailing overdraw
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);
        for (ix, item) in cursor.by_ref().enumerate() {
            let visible_height = rendered_height - scroll_top.offset_in_item;
            if visible_height >= available_height + self.overdraw {
                break;
            }

            let item_index = scroll_top.item_ix + ix;
            let (size, ready) = if visible_height >= available_height
                && let Some(size) = item.size()
            {
                (size, self.is_item_ready(item_index, cx))
            } else {
                let mut element = render_item(item_index, window, cx);
                let element_size = element.layout_as_root(available_item_space, window, cx);
                let ready = self.is_item_ready(item_index, cx);
                if ix == 0
                    && ready
                    && let Some(anchor) = self.scroll_anchor.as_mut()
                    && let Some(pending) = anchor.pending.take()
                {
                    scroll_top.offset_in_item = match pending {
                        PendingScroll::Absolute(offset) => offset.min(element_size.height),
                        PendingScroll::Proportional(fraction) => element_size.height * fraction,
                    } + std::mem::take(&mut anchor.pending_shift);
                    anchor.position = scroll_top;
                }

                if visible_height < available_height {
                    item_layouts.push_back(ItemLayout {
                        index: item_index,
                        element,
                        size: element_size,
                    });
                    if item.contains_focused(window, cx) {
                        rendered_focused_item = true;
                    }
                }
                (element_size, ready)
            };

            rendered_height += size.height;
            max_item_width = max_item_width.max(size.width);
            provisional |= !ready;
            measured_items.push_back(item.with_measurement(size, ready));
            if !ready && visible_height >= available_height {
                break;
            }
        }
        rendered_height += padding.bottom;

        // Prepare to start walking upward from the item at the scroll top.
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);

        // If the rendered items do not fill the visible region, then adjust
        // the scroll top upward.
        if !provisional && rendered_height - scroll_top.offset_in_item < available_height {
            let forward_layout_count = item_layouts.len();
            let forward_focused = rendered_focused_item;
            while rendered_height < available_height {
                cursor.prev();
                if let Some(item) = cursor.item() {
                    let item_index = cursor.start().0;
                    let mut element = render_item(item_index, window, cx);
                    let element_size = element.layout_as_root(available_item_space, window, cx);
                    let ready = self.is_item_ready(item_index, cx);
                    provisional |= !ready;
                    rendered_height += element_size.height;
                    measured_items.push_front(item.with_measurement(element_size, ready));
                    item_layouts.push_front(ItemLayout {
                        index: item_index,
                        element,
                        size: element_size,
                    });
                    if item.contains_focused(window, cx) {
                        rendered_focused_item = true;
                    }
                    if preserve_anchor && provisional {
                        break;
                    }
                } else {
                    break;
                }
            }

            if preserve_anchor && provisional {
                item_layouts.drain(..item_layouts.len() - forward_layout_count);
                rendered_focused_item = forward_focused;
            } else {
                scroll_top = ListOffset {
                    item_ix: cursor.start().0,
                    offset_in_item: rendered_height - available_height,
                };

                match self.alignment {
                    ListAlignment::Top => {
                        scroll_top.offset_in_item = scroll_top.offset_in_item.max(px(0.));
                        self.set_scroll_anchor(Some(scroll_top));
                    }
                    ListAlignment::Bottom => {
                        scroll_top = ListOffset {
                            item_ix: cursor.start().0,
                            offset_in_item: rendered_height - available_height,
                        };
                        self.set_scroll_anchor(None);
                    }
                };
            }
        }

        if let Some(anchor) = self.scroll_anchor.as_mut() {
            anchor.provisional = preserve_anchor && provisional;
            anchor.pending_end = !preserve_anchor && provisional;
        }

        // Measure items in the leading overdraw
        if !provisional {
            let mut leading_overdraw = scroll_top.offset_in_item;
            while leading_overdraw < self.overdraw {
                cursor.prev();
                if let Some(item) = cursor.item() {
                    let size = if let ListItem::Measured { size, .. } = item {
                        *size
                    } else {
                        let mut element = render_item(cursor.start().0, window, cx);
                        element.layout_as_root(available_item_space, window, cx)
                    };

                    leading_overdraw += size.height;
                    let ready = self.is_item_ready(cursor.start().0, cx);
                    measured_items.push_front(item.with_measurement(size, ready));
                    if !ready {
                        break;
                    }
                } else {
                    break;
                }
            }
        }

        let measured_range = cursor.start().0..(cursor.start().0 + measured_items.len());
        self.items = replace_item_range(&old_items, measured_range, measured_items);

        // If follow_tail mode is on but the user scrolled away
        // (is_following is false), check whether the current scroll
        // position has returned to the bottom.
        if !provisional && self.follow_state.has_stopped_following() {
            let padding = self.last_padding.unwrap_or_default();
            let total_height = self.items.summary().height + padding.top + padding.bottom;
            let scroll_offset = self.scroll_top(&scroll_top);
            if scroll_offset + available_height >= total_height - px(1.0) {
                self.follow_state.start_following();
            }
        }

        // If none of the visible items are focused, check if an off-screen item is focused
        // and include it to be rendered after the visible items so keyboard interaction continues
        // to work for it.
        //
        // Aspen fork: or else the item kept drawn, if it is off-screen.
        if !rendered_focused_item {
            let mut cursor = self
                .items
                .filter::<_, Count>((), |summary| summary.has_focus_handles);
            cursor.next();
            let mut off_screen = None;
            while let Some(item) = cursor.item() {
                if item.contains_focused(window, cx) {
                    off_screen = Some(cursor.start().0);
                    break;
                }
                if self.kept_drawn.is_some() && item.focus_handle() == self.kept_drawn {
                    let kept = cursor.start().0;
                    off_screen =
                        Some(kept).filter(|kept| item_layouts.iter().all(|drawn| drawn.index != *kept));
                }
                cursor.next();
            }
            if let Some(item_index) = off_screen {
                let mut element = render_item(item_index, window, cx);
                let size = element.layout_as_root(available_item_space, window, cx);
                item_layouts.push_back(ItemLayout {
                    index: item_index,
                    element,
                    size,
                });
            }
        }

        LayoutItemsResponse {
            max_item_width,
            scroll_top,
            item_layouts,
        }
    }

    fn prepaint_items(
        &mut self,
        bounds: Bounds<Pixels>,
        padding: Edges<Pixels>,
        autoscroll: bool,
        render_item: &mut RenderItemFn,
        unseen: Option<&UnseenItems>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<LayoutItemsResponse, ListOffset> {
        let item_width = bounds.size.width - padding.along(Axis::Horizontal);
        window.transact(|window| {
            match self.measuring_behavior {
                ListMeasuringBehavior::Measure(has_measured) if !has_measured => {
                    self.layout_all_items(item_width, render_item, window, cx);
                }
                _ => {}
            }

            let mut layout_response = self.layout_items(
                Some(item_width),
                bounds.size.height,
                &padding,
                render_item,
                window,
                cx,
            );

            // Avoid honoring autoscroll requests from elements other than our children.
            window.take_autoscroll();

            // Only paint the visible items, if there is actually any space for them (taking padding into account)
            if bounds.size.height > padding.top + padding.bottom {
                let mut item_origin = bounds.origin + Point::new(padding.left, padding.top);
                item_origin.y -= layout_response.scroll_top.offset_in_item;
                // Aspen fork: drawn displaced by the stretch past an end.
                item_origin.y += self.drawn_stretch;
                // Aspen fork: the items not drawn are told of where they stand among those that
                // are. The item focus is in is laid out last when it is out of view; where it
                // stands before the rest, its place is kept for it.
                let mut told = 0;
                let mut kept_place = None;
                let mut edge = Edge::Above;
                let before = layout_response
                    .item_layouts
                    .front()
                    .zip(layout_response.item_layouts.back())
                    .filter(|(first, last)| last.index < first.index)
                    .map(|(_, focused)| focused.index);
                if let Some((unseen, before)) = unseen.zip(before) {
                    unseen.write(0..before, bounds, edge, window, cx);
                    kept_place = Some(window.a11y.nodes.child_count());
                    told = before + 1;
                }
                for item in &mut layout_response.item_layouts {
                    let first_child = window.a11y.nodes.child_count();
                    let returns = item.index < told;
                    if let Some(unseen) = unseen
                        && !returns
                    {
                        unseen.write(told..item.index, bounds, edge, window, cx);
                        told = item.index + 1;
                        edge = Edge::Below;
                    }
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        item.element.prepaint_at(item_origin, window, cx);
                    });
                    if returns && let Some(place) = kept_place.take() {
                        window.a11y.nodes.move_children(first_child, place);
                    }

                    if let Some(autoscroll_bounds) = window.take_autoscroll()
                        && autoscroll
                    {
                        if autoscroll_bounds.top() < bounds.top() {
                            let mut item_ix = item.index;
                            let mut offset_in_item = autoscroll_bounds.top() - item_origin.y;

                            // The requested top can sit above this item's own
                            // top. Walk into earlier items so the offset stays
                            // non-negative and no blank space appears above the
                            // list.
                            if offset_in_item < Pixels::ZERO {
                                let mut cursor = self.items.cursor::<Count>(());
                                cursor.seek(&Count(item_ix), Bias::Right);
                                while offset_in_item < Pixels::ZERO {
                                    cursor.prev();
                                    let Some(prev_item) = cursor.item() else {
                                        offset_in_item = Pixels::ZERO;
                                        break;
                                    };
                                    let size = prev_item.size().unwrap_or_else(|| {
                                        let mut element = render_item(cursor.start().0, window, cx);
                                        let item_available_size =
                                            size(item_width.into(), AvailableSpace::MinContent);
                                        element.layout_as_root(item_available_size, window, cx)
                                    });
                                    item_ix = cursor.start().0;
                                    offset_in_item += size.height;
                                }
                            }

                            return Err(ListOffset {
                                item_ix,
                                offset_in_item,
                            });
                        } else if autoscroll_bounds.bottom() > bounds.bottom() {
                            let mut cursor = self.items.cursor::<Count>(());
                            cursor.seek(&Count(item.index), Bias::Right);
                            let mut height = bounds.size.height - padding.top - padding.bottom;

                            // Account for the height of the element down until the autoscroll bottom.
                            height -= autoscroll_bounds.bottom() - item_origin.y;

                            // Keep decreasing the scroll top until we fill all the available space.
                            while height > Pixels::ZERO {
                                cursor.prev();
                                let Some(item) = cursor.item() else { break };

                                let size = item.size().unwrap_or_else(|| {
                                    let mut item = render_item(cursor.start().0, window, cx);
                                    let item_available_size =
                                        size(item_width.into(), AvailableSpace::MinContent);
                                    item.layout_as_root(item_available_size, window, cx)
                                });
                                height -= size.height;
                            }

                            return Err(ListOffset {
                                item_ix: cursor.start().0,
                                offset_in_item: if height < Pixels::ZERO {
                                    -height
                                } else {
                                    Pixels::ZERO
                                },
                            });
                        }
                    }

                    item_origin.y += item.size.height;
                }
                if let Some(unseen) = unseen {
                    let after = told..self.items.summary().count;
                    unseen.write(after, bounds, Edge::Below, window, cx);
                }
            } else {
                layout_response.item_layouts.clear();
            }

            Ok(layout_response)
        })
    }

    // Scrollbar support

    fn set_offset_from_scrollbar(&mut self, point: Point<Pixels>) {
        let Some(bounds) = self.last_layout_bounds else {
            return;
        };
        // Aspen fork: the reader's scroll lets go of the centred item.
        self.centred = None;
        let height = bounds.size.height;

        let padding = self.last_padding.unwrap_or_default();
        // Scrollbar drag positions are computed from the content height
        // captured at drag start, so map them back using the same height.
        let content_height = self
            .scrollbar_drag_start_height
            .unwrap_or_else(|| self.items.summary().height);
        let scroll_max = (content_height + padding.top + padding.bottom - height).max(px(0.));
        let new_scroll_top = (-point.y).max(px(0.)).min(scroll_max);

        // If content grew during the drag, the frozen bottom is below the
        // live bottom. Treat dragging to the frozen end as resuming tail follow.
        let dragged_to_end =
            scroll_max > px(0.) && new_scroll_top >= (scroll_max - px(1.0)).max(px(0.));
        if dragged_to_end && matches!(self.follow_state, FollowState::Tail { .. }) {
            self.follow_state = FollowState::Tail { is_following: true };
            let item_count = self.items.summary().count;
            self.set_scroll_anchor(Some(ListOffset {
                item_ix: item_count,
                offset_in_item: px(0.),
            }));
            return;
        }

        self.follow_state.stop_following();

        if self.alignment == ListAlignment::Bottom && new_scroll_top == scroll_max {
            self.set_scroll_anchor(None);
        } else {
            self.set_scroll_anchor(Some(self.list_offset_at_y(new_scroll_top)));
        }
    }
}

impl std::fmt::Debug for ListItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unmeasured { .. } => write!(f, "Unrendered"),
            Self::Measured { size, .. } => f.debug_struct("Rendered").field("size", size).finish(),
        }
    }
}

/// An offset into the list's items, in terms of the item index and the number
/// of pixels off the top left of the item.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ListOffset {
    /// The index of an item in the list
    pub item_ix: usize,
    /// The number of pixels to offset from the item index.
    pub offset_in_item: Pixels,
}

impl Element for List {
    type RequestLayoutState = ();
    type PrepaintState = ListPrepaintState;

    fn id(&self) -> Option<crate::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (crate::LayoutId, Self::RequestLayoutState) {
        let layout_id = match self.sizing_behavior {
            ListSizingBehavior::Infer => {
                let mut style = Style::default();
                style.overflow.y = Overflow::Scroll;
                style.refine(&self.style);
                window.with_text_style(style.text_style().cloned(), |window| {
                    let state = &mut *self.state.0.borrow_mut();

                    let available_height = if let Some(last_bounds) = state.last_layout_bounds {
                        last_bounds.size.height
                    } else {
                        // If we don't have the last layout bounds (first render),
                        // we might just use the overdraw value as the available height to layout enough items.
                        state.overdraw
                    };
                    let padding = content_insets(
                        &style,
                        state.last_layout_bounds.unwrap_or_default().size,
                        window.rem_size(),
                    );

                    let layout_response = state.layout_items(
                        None,
                        available_height,
                        &padding,
                        &mut self.render_item,
                        window,
                        cx,
                    );
                    let max_element_width = layout_response.max_item_width;

                    let summary = state.items.summary();
                    let total_height = summary.height;

                    window.request_keyed_measured_layout(
                        style,
                        (max_element_width, total_height),
                        move |known_dimensions, available_space, _window, _cx| {
                            let width =
                                known_dimensions
                                    .width
                                    .unwrap_or(match available_space.width {
                                        AvailableSpace::Definite(x) => x,
                                        AvailableSpace::MinContent | AvailableSpace::MaxContent => {
                                            max_element_width
                                        }
                                    });
                            let height = match available_space.height {
                                AvailableSpace::Definite(height) => total_height.min(height),
                                AvailableSpace::MinContent | AvailableSpace::MaxContent => {
                                    total_height
                                }
                            };
                            size(width, height)
                        },
                    )
                })
            }
            ListSizingBehavior::Auto => {
                let mut style = Style::default();
                style.refine(&self.style);
                window.with_text_style(style.text_style().cloned(), |window| {
                    window.request_layout(style, None, cx)
                })
            }
        };
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> ListPrepaintState {
        let state = &mut *self.state.0.borrow_mut();
        state.reset = false;

        let mut style = Style::default();
        style.refine(&self.style);

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        let padding = content_insets(&style, bounds.size, window.rem_size());

        // If the width of the list or the list content insets have changed,
        // invalidate all cached item heights
        let last_item_width =
            state
                .last_layout_bounds
                .zip(state.last_padding)
                .map(|(last_bounds, last_padding)| {
                    last_bounds.size.width - last_padding.along(Axis::Horizontal)
                });
        // Aspen fork: losing height while scrolled keeps the view's bottom edge, judged across
        // a burst of resizes (`Resizing`).
        if let Some(last) = state.last_layout_bounds
            && last.size.width == bounds.size.width
            && bounds.size.height != last.size.height
        {
            let now = Instant::now();
            let mut resizing = state
                .resizing
                .filter(|resizing| now.saturating_duration_since(resizing.at) < RESIZE_BURST)
                .unwrap_or(Resizing {
                    from: last.size.height,
                    kept: px(0.),
                    at: now,
                });
            let keep = (resizing.from - bounds.size.height).max(px(0.));
            let by = keep - resizing.kept;
            resizing.kept = keep;
            resizing.at = now;
            state.resizing = Some(resizing);
            if state.shrink_keeps_bottom
                && state.centred.is_none()
                && state.scroll_anchor.is_some()
                && !state.follow_state.is_following()
                && by != px(0.)
            {
                let moved = state.shift_anchor(by);
                state.bottom_edge_kept += moved;
            }
        }

        if last_item_width
            .is_none_or(|width| width != bounds.size.width - padding.along(Axis::Horizontal))
        {
            let new_items = SumTree::from_iter(
                state.items.iter().map(|item| ListItem::Unmeasured {
                    size_hint: None,
                    focus_handle: item.focus_handle(),
                }),
                (),
            );

            state.items = new_items;
            state.measuring_behavior.reset();
        }

        // Aspen fork: the stretch past an end is let go of after a pause, and drawn until it has
        // sprung back.
        let now = cx.background_executor().now();
        if state.stretch.released.is_none()
            && state
                .stretch
                .moved_at
                .is_some_and(|at| now.saturating_duration_since(at) >= STRETCH_GAP)
        {
            state.stretch.release(now);
        }
        state.drawn_stretch = match state.stretch.drawn(now) {
            Some(drawn) => {
                window.request_animation_frame();
                -drawn
            }
            None => {
                state.stretch = Stretch::default();
                px(0.)
            }
        };

        // Aspen fork: see `finger`; a hand on the scrollbar's thumb holds the list alike. The
        // view's height changing moves the end it is pinned to, which it follows even so, as a
        // keyboard's coming would leave the newest beneath it.
        state.finger = state.finger.filter(|finger| window.is_touch_down(*finger));
        state.held = (state.finger.is_some() || state.scrollbar_drag_start_height.is_some())
            && !state.sent_to_end
            && state.alignment == ListAlignment::Bottom
            && state
                .last_layout_bounds
                .is_some_and(|last| last.size == bounds.size);

        let mut autoscroll = true;
        let layout = loop {
            match state.prepaint_items(
                bounds,
                padding,
                autoscroll,
                &mut self.render_item,
                self.unseen.as_ref().filter(|_| window.is_a11y_active()),
                window,
                cx,
            ) {
                Ok(layout) => break layout,
                Err(autoscroll_request) => {
                    // Aspen fork: bringing a child into view lets go of the centred item.
                    state.centred = None;
                    state.set_scroll_anchor(Some(autoscroll_request));
                    autoscroll = false;
                }
            }
        };

        state.held = false;
        state.sent_to_end = false;
        // Aspen fork: see `ListState::laid_out_scroll_top`.
        state.last_scroll_top = Some(layout.scroll_top);
        state.last_layout_bounds = Some(bounds);
        state.last_padding = Some(padding);
        ListPrepaintState { hitbox, layout }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<crate::Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let current_view = window.current_view();

        // Register the scroll listener before painting children so that, in
        // the bubble phase (which runs in reverse registration order),
        // children's scroll-wheel handlers run first and can stop propagation
        // to prevent the list from scrolling. This matches the ordering of
        // div-based scroll containers.
        let list_state = self.state.clone();
        let height = bounds.size.height;
        let scroll_top = prepaint.layout.scroll_top;
        let hitbox_id = prepaint.hitbox.id;
        let mut accumulated_scroll_delta = ScrollDelta::default();
        // Aspen fork: see `StateInner::finger`. Heard on the way in, before whatever takes the
        // touch for a gesture of its own.
        let touched = self.state.clone();
        window.on_mouse_event(move |event: &TouchEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let state = &mut *touched.0.borrow_mut();
            match event.phase {
                TouchPhase::Started if hitbox_id.should_handle_scroll(window) => {
                    state.finger = Some(event.id);
                }
                TouchPhase::Ended | TouchPhase::Cancelled if state.finger == Some(event.id) => {
                    state.finger = None;
                    cx.notify(current_view);
                }
                TouchPhase::Started
                | TouchPhase::Moved
                | TouchPhase::Ended
                | TouchPhase::Cancelled => {}
            }
        });
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox_id.should_handle_scroll(window) {
                accumulated_scroll_delta = accumulated_scroll_delta.coalesce(event.delta);
                let pixel_delta = accumulated_scroll_delta.pixel_delta(px(20.));
                let state = &mut *list_state.0.borrow_mut();
                // Aspen fork: where this layout put it, moved since with the items spliced.
                let scroll_top = state.last_scroll_top.unwrap_or(scroll_top);
                state.scroll(
                    &scroll_top,
                    height,
                    pixel_delta,
                    event.is_continuous(),
                    event.touch_phase,
                    current_view,
                    window,
                    cx,
                )
            }
        });

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for item in &mut prepaint.layout.item_layouts {
                item.element.paint(window, cx);
            }
        });
    }
}

fn content_insets(style: &Style, size: Size<Pixels>, rem_size: Pixels) -> Edges<Pixels> {
    let padding = style.padding.to_pixels(size.into(), rem_size);
    let border = style.border_widths.to_pixels(rem_size);

    padding + border
}

impl Styled for List {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl sum_tree::Item for ListItem {
    type Summary = ListItemSummary;

    fn summary(&self, _: ()) -> Self::Summary {
        match self {
            ListItem::Unmeasured {
                size_hint,
                focus_handle,
            } => ListItemSummary {
                count: 1,
                height: if let Some(size) = size_hint {
                    size.height
                } else {
                    px(0.)
                },
                has_focus_handles: focus_handle.is_some(),
                has_unknown_height: size_hint.is_none(),
            },
            ListItem::Measured {
                size, focus_handle, ..
            } => ListItemSummary {
                count: 1,
                height: size.height,
                has_focus_handles: focus_handle.is_some(),
                has_unknown_height: false,
            },
        }
    }
}

impl sum_tree::ContextLessSummary for ListItemSummary {
    fn zero() -> Self {
        Default::default()
    }

    fn add_summary(&mut self, summary: &Self) {
        self.count += summary.count;
        self.height += summary.height;
        self.has_focus_handles |= summary.has_focus_handles;
        self.has_unknown_height |= summary.has_unknown_height;
    }
}

impl<'a> sum_tree::Dimension<'a, ListItemSummary> for Count {
    fn zero(_cx: ()) -> Self {
        Default::default()
    }

    fn add_summary(&mut self, summary: &'a ListItemSummary, _: ()) {
        self.0 += summary.count;
    }
}

impl sum_tree::SeekTarget<'_, ListItemSummary, ListItemSummary> for Count {
    fn cmp(&self, other: &ListItemSummary, _: ()) -> std::cmp::Ordering {
        Ord::cmp(&self.0, &other.count)
    }
}

impl sum_tree::SeekTarget<'_, ListItemSummary, ListItemSummary> for Height {
    fn cmp(&self, other: &ListItemSummary, _: ()) -> std::cmp::Ordering {
        Ord::cmp(&self.0, &other.height)
    }
}

#[cfg(test)]
mod test {

    use gpui::{ScrollDelta, ScrollEvent};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use crate::{
        self as gpui, AnyElement, AnyWindowHandle, AppContext, Bounds, Context, Element,
        FocusHandle, FollowMode, InteractiveElement, IntoElement, ListOffset, ListSizingBehavior,
        ListState, ParentElement, Pixels, Render, StatefulInteractiveElement, Styled,
        TestAppContext, TouchEvent, TouchId, TouchPhase, UnseenItem, VisualTestContext, Window,
        canvas, div, list, point, px, size,
    };

    #[gpui::test]
    fn test_autoscroll_above_item_top_renders_items_above(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));
        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |ix, _, _| {
                    if ix == 2 {
                        // Request an autoscroll whose top sits 30px above item 2's
                        // own top, mimicking a scroll-margin overshoot.
                        canvas(
                            |bounds, window, _| {
                                window.request_autoscroll(Bounds::from_corners(
                                    point(bounds.left(), bounds.top() - px(30.)),
                                    point(bounds.right(), bounds.top() + px(5.)),
                                ));
                            },
                            |_, _, _, _| {},
                        )
                        .h(px(20.))
                        .w_full()
                        .into_any()
                    } else {
                        div().h(px(20.)).w_full().into_any()
                    }
                })
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(60.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });

        // 30px above item 2's top, with 20px items, lands 10px into item 0.
        let scroll_top = state.logical_scroll_top();
        assert!(
            scroll_top.offset_in_item >= px(0.),
            "offset_in_item must never be negative (would leave blank space above), got {:?}",
            scroll_top.offset_in_item,
        );
        assert_eq!(scroll_top.item_ix, 0);
        assert_eq!(scroll_top.offset_in_item, px(10.));
    }

    #[gpui::test]
    fn test_reset_after_paint_before_scroll(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));

        // Ensure that the list is scrolled to the top
        state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(10.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        // Paint
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });

        // Reset
        state.reset(5);

        // And then receive a scroll event _before_ the next paint
        cx.simulate_event(ScrollEvent {
            position: point(px(1.), px(1.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
            ..Default::default()
        });

        // Scroll position should stay at the top of the list
        assert_eq!(state.logical_scroll_top().item_ix, 0);
        assert_eq!(state.logical_scroll_top().offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_scroll_by_positive_and_negative_distance(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(20.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        // Paint
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });

        // Test positive distance: start at item 1, move down 30px
        state.scroll_by(px(30.));

        // Should move to item 2
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 1);
        assert_eq!(offset.offset_in_item, px(10.));

        // Test negative distance: start at item 2, move up 30px
        state.scroll_by(px(-30.));

        // Should move back to item 1
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 0);
        assert_eq!(offset.offset_in_item, px(0.));

        // Test zero distance
        state.scroll_by(px(0.));
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 0);
        assert_eq!(offset.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_child_scroll_handler_can_stop_list_scroll(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));
        let child_saw_event = Rc::new(Cell::new(false));

        struct TestView {
            state: ListState,
            child_saw_event: Rc<Cell<bool>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let child_saw_event = self.child_saw_event.clone();
                list(self.state.clone(), move |_, _, _| {
                    let child_saw_event = child_saw_event.clone();
                    div()
                        .h(px(20.))
                        .w_full()
                        .on_scroll(move |_, _, cx| {
                            child_saw_event.set(true);
                            cx.stop_propagation();
                        })
                        .into_any()
                })
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                child_saw_event: child_saw_event.clone(),
            })
            .into_any_element()
        });

        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(10.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
            ..Default::default()
        });

        assert!(
            child_saw_event.get(),
            "the child's scroll-wheel handler should run"
        );
        // The child stopped propagation, so the list must not have scrolled.
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 0);
        assert_eq!(offset.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_item_viewport_queries_return_none_before_layout(_cx: &mut TestAppContext) {
        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        assert_eq!(state.item_is_above_viewport(0), None);
        assert_eq!(state.item_is_below_viewport(0), None);
    }

    #[gpui::test]
    fn test_item_viewport_queries_before_logical_scroll_top(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(1), Some(true));
        assert_eq!(state.item_is_below_viewport(1), Some(false));
    }

    #[gpui::test]
    fn test_item_viewport_queries_measured_item_inside_viewport(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(2), Some(false));
        assert_eq!(state.item_is_below_viewport(2), Some(false));
    }

    #[gpui::test]
    fn test_item_viewport_queries_measured_item_above_viewport(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(20.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(2), Some(true));
        assert_eq!(state.item_is_below_viewport(2), Some(false));
    }

    #[gpui::test]
    fn test_item_viewport_queries_measured_item_below_viewport(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(3), Some(false));
        assert_eq!(state.item_is_below_viewport(3), Some(true));
    }

    #[gpui::test]
    fn test_item_viewport_queries_remain_stable_with_zero_height_viewport(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(3), Some(false));
        assert_eq!(state.item_is_below_viewport(3), Some(true));

        // Squeeze the list to zero height, e.g. because a sibling element
        // (sized based on the queries above) consumed all the space. The
        // answers must remain definitive rather than becoming `None`,
        // otherwise the sibling's size can oscillate between frames.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(0.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        assert_eq!(state.item_is_above_viewport(1), Some(true));
        assert_eq!(state.item_is_below_viewport(1), Some(false));
        assert_eq!(state.item_is_above_viewport(3), Some(false));
        assert_eq!(state.item_is_below_viewport(3), Some(true));
    }

    #[gpui::test]
    fn test_item_viewport_queries_after_scroll_to_end_before_layout(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.)).measure_all();

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestListView(state.clone())).into_any_element()
        });

        state.scroll_to_end();

        assert_eq!(state.logical_scroll_top().item_ix, state.item_count());
        assert_eq!(state.item_is_above_viewport(0), Some(true));
        assert_eq!(state.item_is_below_viewport(0), Some(false));
    }

    #[gpui::test]
    fn test_measure_all_after_width_change(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        // First draw at width 100: all 10 items measured (total 500px).
        // Viewport is 200px, so max scroll offset should be 300px.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert_eq!(state.max_offset_for_scrollbar().y, px(300.));

        // Second draw at a different width: items get invalidated.
        // Without the fix, max_offset would drop because unmeasured items
        // contribute 0 height.
        cx.draw(point(px(0.), px(0.)), size(px(200.), px(200.)), |_, _| {
            view.into_any_element()
        });
        assert_eq!(state.max_offset_for_scrollbar().y, px(300.));
    }

    #[gpui::test]
    fn test_remeasure(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // Create a list with 10 items, each 100px tall. We'll keep a reference
        // to the item height so we can later change the height and assert how
        // `ListState` handles it.
        let item_height = Rc::new(Cell::new(100usize));
        let state = ListState::new(10, crate::ListAlignment::Top, px(10.));

        struct TestView {
            state: ListState,
            item_height: Rc<Cell<usize>>,
        }

        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let height = self.item_height.get();
                list(self.state.clone(), move |_, _, _| {
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let state_clone = state.clone();
        let item_height_clone = item_height.clone();
        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state_clone,
                item_height: item_height_clone,
            })
        });

        // Simulate scrolling 40px inside the element with index 2. Since the
        // original item height is 100px, this equates to 40% inside the item.
        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(40.),
        });

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 2);
        assert_eq!(offset.offset_in_item, px(40.));

        // Update the `item_height` to be 50px instead of 100px so we can assert
        // that the scroll position is proportionally preserved, that is,
        // instead of 40px from the top of item 2, it should be 20px, since the
        // item's height has been halved.
        item_height.set(50);
        state.remeasure();

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 2);
        assert_eq!(offset.offset_in_item, px(20.));
    }

    #[gpui::test]
    fn test_remeasure_item_preserves_scroll_offset(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let item_height = Rc::new(Cell::new(100usize));
        let state = ListState::new(20, crate::ListAlignment::Top, px(10.));

        struct TestView {
            state: ListState,
            item_height: Rc<Cell<usize>>,
        }

        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let height = self.item_height.get();
                list(self.state.clone(), move |index, _, _| {
                    let height = if index == 5 { height } else { 100 };
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let state_clone = state.clone();
        let item_height_clone = item_height.clone();
        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state_clone,
                item_height: item_height_clone,
            })
        });

        state.scroll_to(gpui::ListOffset {
            item_ix: 5,
            offset_in_item: px(40.),
        });

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        item_height.set(200);
        state.remeasure_items(5..6);

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 5);
        assert_eq!(offset.offset_in_item, px(40.));
    }

    #[gpui::test]
    fn test_provisional_item_heights_keep_scroll_anchor(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, crate::ListAlignment::Top, px(100.));
        let painted = Rc::new(RefCell::new(Vec::new()));
        let first_rendered = Rc::new(Cell::new(None::<usize>));
        let ready = item_readiness(&state, false);
        state.set_follow_mode(FollowMode::Tail);
        state.scroll_to(list_offset(10, 40.));

        for (height, measurement_ready) in [(0., false), (100., false), (100., true)] {
            ready.set(measurement_ready);
            painted.borrow_mut().clear();
            first_rendered.set(None);
            draw_list(
                &state,
                200.,
                {
                    let painted = painted.clone();
                    let first_rendered = first_rendered.clone();
                    move |index| {
                        first_rendered.set(Some(first_rendered.get().unwrap_or(index).min(index)));
                        painted_item(index, height, &painted)
                    }
                },
                cx,
            );
            assert_eq!(state.logical_scroll_top(), list_offset(10, 40.));
            assert!(!state.is_following_tail());
            assert_eq!(
                first_rendered.get(),
                Some(if measurement_ready { 9 } else { 10 })
            );
            if height > 0. {
                assert_eq!(
                    painted.borrow().as_slice(),
                    &[
                        (10, px(-40.), px(60.)),
                        (11, px(60.), px(160.)),
                        (12, px(160.), px(260.)),
                    ]
                );
            }
        }
    }

    #[gpui::test]
    fn test_unready_measurements_preserve_pending_fraction(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for (provisional_height, destination, final_height, expected_offset) in [
            (Some(200.), None, 200., 100.),
            (None, Some(40.), 200., 80.),
            (Some(200.), Some(50.), 200., 50.),
            (Some(0.), Some(40.), 20., 20.),
            (Some(10.), Some(40.), 100., 40.),
            (Some(200.), Some(50.), 300., 50.),
        ] {
            let state = ListState::new(10, crate::ListAlignment::Top, px(0.));
            let painted = Rc::new(RefCell::new(Vec::new()));
            let draw = |height, cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    200.,
                    move |index| {
                        painted_item(index, if index == 5 { height } else { 100. }, &painted)
                    },
                    cx,
                );
            };
            let ready = item_readiness(&state, true);
            state.scroll_to(list_offset(5, 50.));
            draw(100., cx);
            ready.set(false);
            state.remeasure();
            if let Some(height) = provisional_height {
                for height in [0., height, height] {
                    draw(height, cx);
                    assert_eq!(state.logical_scroll_top(), list_offset(5, 50.));
                }
            }
            if let Some(offset) = destination {
                state.scroll_to(list_offset(5, offset));
            }
            ready.set(true);
            for _ in 0..2 {
                draw(final_height, cx);
                assert_eq!(state.logical_scroll_top(), list_offset(5, expected_offset));
                assert_eq!(
                    painted.borrow().first().copied(),
                    Some((5, px(-expected_offset), px(final_height - expected_offset)))
                );
            }
        }
    }

    #[gpui::test]
    fn test_navigation_cancels_provisional_and_paints_destination(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for measured in [false, true] {
            let navigations: [(&str, fn(&ListState), usize, f32); 7] = [
                (
                    "scroll_to",
                    |state| state.scroll_to(list_offset(12, 0.)),
                    12,
                    0.,
                ),
                ("end", ListState::scroll_to_end, 19, 150.),
                ("down", |state| state.scroll_by(px(5000.)), 19, 150.),
                (
                    "up",
                    |state| state.scroll_by(px(-5000.)),
                    if measured { 0 } else { 6 },
                    0.,
                ),
                (
                    "reveal_below",
                    |state| state.scroll_to_reveal_item(10),
                    10,
                    150.,
                ),
                (
                    "reveal_above",
                    |state| state.scroll_to_reveal_item(0),
                    0,
                    0.,
                ),
                (
                    "follow_tail",
                    |state| state.set_follow_mode(FollowMode::Tail),
                    19,
                    150.,
                ),
            ];
            for (name, navigate, destination, top) in navigations {
                let state = ListState::new(20, crate::ListAlignment::Top, px(0.));
                let state = if measured { state.measure_all() } else { state };
                let painted = Rc::new(RefCell::new(Vec::new()));
                let draw = |cx: &mut VisualTestContext| {
                    painted.borrow_mut().clear();
                    let painted = painted.clone();
                    draw_list(
                        &state,
                        200.,
                        move |index| {
                            painted_item(index, if index == 5 { 0. } else { 50. }, &painted)
                        },
                        cx,
                    );
                };
                state.set_item_measurement_readiness(|index, _| index != 5);
                state.scroll_to(list_offset(5, 20.));
                state.remeasure_items(5..6);
                draw(cx);
                assert!(state.0.borrow().is_provisional(), "{name}");
                navigate(&state);
                assert!(!state.0.borrow().is_provisional(), "{name}");
                draw(cx);
                assert!(!state.0.borrow().is_provisional(), "{name}");
                assert_eq!(
                    painted
                        .borrow()
                        .iter()
                        .find(|(index, _, _)| *index == destination)
                        .copied(),
                    Some((destination, px(top), px(top + 50.))),
                    "{name}, measured={measured}",
                );
            }
        }

        let navigations: [(&str, fn(&ListState)); 6] = [
            ("end_sentinel", |state| state.scroll_to(list_offset(3, 0.))),
            ("scroll_to_end", ListState::scroll_to_end),
            ("follow_tail", |state| {
                state.set_follow_mode(FollowMode::Tail)
            }),
            ("horizontal", ListState::scroll_to_end),
            ("pause_tail", |state| {
                state.set_follow_mode(FollowMode::Tail)
            }),
            ("disable_tail", |state| {
                state.set_follow_mode(FollowMode::Tail)
            }),
        ];
        for (name, navigate) in navigations {
            let state = ListState::new(3, crate::ListAlignment::Top, px(0.)).measure_all();
            let ready = item_readiness(&state, false);
            let painted = Rc::new(RefCell::new(Vec::new()));
            let draw = |height, cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    200.,
                    move |index| painted_item(index, height, &painted),
                    cx,
                );
            };
            navigate(&state);
            for (height, measurement_ready, expected) in [
                (
                    100.,
                    false,
                    [(1, px(0.), px(100.)), (2, px(100.), px(200.))],
                ),
                (
                    150.,
                    true,
                    [(1, px(-100.), px(50.)), (2, px(50.), px(200.))],
                ),
            ] {
                if measurement_ready {
                    match name {
                        "horizontal" => cx.simulate_event(ScrollEvent {
                            position: point(px(50.), px(100.)),
                            delta: ScrollDelta::Pixels(point(px(20.), px(0.))),
                            ..ScrollEvent::default()
                        }),
                        "pause_tail" => state.pause_following_tail(),
                        "disable_tail" => state.set_follow_mode(FollowMode::Normal),
                        _ => {}
                    }
                }
                ready.set(measurement_ready);
                draw(height, cx);
                if !measurement_ready {
                    assert_eq!(
                        state.scroll_px_offset_for_scrollbar().y,
                        px(-100.),
                        "{name}"
                    );
                    assert_eq!(state.logical_scroll_top(), list_offset(1, 0.), "{name}");
                    assert_eq!(state.item_is_above_viewport(2), None, "{name}");
                }
                let paused = name == "pause_tail" || name == "disable_tail";
                let expected = if measurement_ready && paused {
                    [(1, px(0.), px(150.)), (2, px(150.), px(300.))]
                } else {
                    expected
                };
                assert_eq!(
                    state.is_following_tail(),
                    name == "follow_tail" || (paused && !measurement_ready),
                    "{name}"
                );
                assert_eq!(painted.borrow().as_slice(), &expected, "{name}");
            }
            ready.set(false);
            navigate(&state);
            draw(150., cx);
            state.scroll_by(px(-20.));
            draw(150., cx);
            assert_eq!(state.logical_scroll_top(), list_offset(1, 80.), "{name}");
            assert!(!state.is_following_tail(), "{name}");
            assert_eq!(
                painted.borrow().as_slice(),
                &[(1, px(-80.), px(70.)), (2, px(70.), px(220.)),],
                "{name}"
            );
        }
    }

    #[gpui::test]
    fn test_unready_overdraw_and_backfill_preserve_scroll_anchor(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for (overdraw, anchor, unready_item) in
            [(100., list_offset(0, 0.), 2), (0., list_offset(2, 40.), 1)]
        {
            let state = ListState::new(3, crate::ListAlignment::Top, px(overdraw));
            let ready = Rc::new(Cell::new(false));
            state.set_item_measurement_readiness({
                let ready = ready.clone();
                move |index, _| index != unready_item || ready.get()
            });
            let painted = Rc::new(RefCell::new(Vec::new()));
            let draw = |height, cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    200.,
                    move |index| {
                        let height = if index == unready_item { height } else { 100. };
                        painted_item(index, height, &painted)
                    },
                    cx,
                );
            };
            state.set_follow_mode(FollowMode::Tail);
            state.scroll_to(anchor);
            draw(0., cx);
            assert_eq!(state.logical_scroll_top(), anchor);
            assert!(!state.is_following_tail());
            assert_eq!(
                *painted.borrow(),
                if unready_item == 2 {
                    vec![(0, px(0.), px(100.)), (1, px(100.), px(200.))]
                } else {
                    vec![(2, px(-40.), px(60.))]
                }
            );
            ready.set(true);
            draw(500., cx);
            if unready_item == 2 {
                assert_eq!(state.logical_scroll_top(), anchor);
                assert!(!state.is_following_tail());
                assert_eq!(state.max_offset_for_scrollbar().y, px(500.));
                assert_eq!(
                    painted.borrow().as_slice(),
                    &[(0, px(0.), px(100.)), (1, px(100.), px(200.))]
                );
            } else {
                assert_eq!(state.logical_scroll_top(), list_offset(1, 400.));
                assert!(state.is_following_tail());
                assert_eq!(
                    painted.borrow().as_slice(),
                    &[(1, px(-400.), px(100.)), (2, px(100.), px(200.))]
                );
            }
        }
    }

    #[gpui::test]
    fn test_unready_overdraw_stops_at_first_pending_item(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for anchor in [0, 10] {
            let state = ListState::new(13, crate::ListAlignment::Top, px(100.));
            let ready = Rc::new(Cell::new(false));
            let initially_ready = move |index| {
                if anchor == 0 { index < 2 } else { index >= 10 }
            };
            state.set_item_measurement_readiness({
                let ready = ready.clone();
                move |index, _| initially_ready(index) || ready.get()
            });
            state.scroll_to(list_offset(anchor, 0.));
            let rendered = Rc::new(RefCell::new(Vec::new()));
            let painted = Rc::new(RefCell::new(Vec::new()));
            let expected_frames = if anchor == 0 {
                [vec![0, 1, 2], vec![0, 1, 2], vec![0, 1, 2], vec![0, 1]]
            } else {
                [
                    vec![10, 11, 12, 9],
                    vec![10, 11, 9],
                    vec![10, 11, 9],
                    vec![10, 11],
                ]
            };
            for (frame, expected_rendered) in expected_frames.into_iter().enumerate() {
                let measurement_ready = frame >= 2;
                ready.set(measurement_ready);
                rendered.borrow_mut().clear();
                painted.borrow_mut().clear();
                draw_list(
                    &state,
                    200.,
                    {
                        let rendered = rendered.clone();
                        let painted = painted.clone();
                        move |index| {
                            rendered.borrow_mut().push(index);
                            let height = if initially_ready(index) || measurement_ready {
                                100.
                            } else {
                                0.
                            };
                            painted_item(index, height, &painted)
                        }
                    },
                    cx,
                );
                assert_eq!(*rendered.borrow(), expected_rendered);
                assert_eq!(state.item_count(), 13);
                assert_eq!(state.logical_scroll_top(), list_offset(anchor, 0.));
                assert_eq!(
                    painted.borrow().as_slice(),
                    &[(anchor, px(0.), px(100.)), (anchor + 1, px(100.), px(200.))]
                );
            }
        }
    }

    #[gpui::test]
    fn test_scrollbar_and_reset_do_not_resurrect_provisional(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, crate::ListAlignment::Top, px(0.));
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let painted = painted.clone();
            draw_list(
                &state,
                200.,
                move |index| painted_item(index, if index == 5 { 0. } else { 50. }, &painted),
                cx,
            );
        };
        state.set_item_measurement_readiness(|index, _| index != 5);
        assert!(!state.0.borrow().is_provisional());
        state.set_follow_mode(FollowMode::Tail);
        for intervening_frame in [false, true] {
            state.scroll_to(list_offset(5, 20.));
            state.remeasure_items(5..6);
            draw(cx);
            state.scrollbar_drag_started();
            if intervening_frame {
                draw(cx);
                assert!(state.0.borrow().is_provisional());
            }
            state.set_offset_from_scrollbar(point(px(0.), px(-10_000.)));
            assert!(!state.0.borrow().is_provisional());
            state.scrollbar_drag_ended();
            assert!(!state.is_scrollbar_dragging());
            draw(cx);
            assert_eq!(
                painted.borrow().last().copied(),
                Some((19, px(150.), px(200.)))
            );
            assert!(!state.0.borrow().is_provisional());
            state.scroll_to(list_offset(5, 20.));
            assert!(!state.0.borrow().is_provisional());
            draw(cx);
            assert!(state.0.borrow().is_provisional());
            assert_eq!(state.logical_scroll_top(), list_offset(5, 20.));
        }
        state.remeasure_items(5..6);
        state.reset(20);
        assert!(!state.0.borrow().is_provisional());
        draw(cx);
        assert!(!state.0.borrow().is_provisional());
        assert_eq!(state.logical_scroll_top(), ListOffset::default());
        assert_eq!(
            painted.borrow().first().copied(),
            Some((0, px(0.), px(50.)))
        );
    }

    #[gpui::test]
    fn test_splice_preserves_only_surviving_scroll_offsets(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |state: &ListState, height, cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let painted = painted.clone();
            draw_list(
                state,
                200.,
                move |index| painted_item(index, height, &painted),
                cx,
            );
        };
        for (provisional, replacement_count) in [(true, 0), (false, 1)] {
            let state = ListState::new(20, crate::ListAlignment::Top, px(0.));
            let ready = item_readiness(&state, !provisional);
            state.scroll_to(list_offset(8, 50.));
            state.remeasure_items(8..9);
            if provisional {
                draw(&state, 100., cx);
            }
            state.splice(8..9, replacement_count);
            assert!(!state.0.borrow().is_provisional());
            ready.set(true);
            draw(&state, 100., cx);
            assert_eq!(state.logical_scroll_top(), list_offset(8, 0.));
            assert_eq!(
                painted.borrow().first().copied(),
                Some((8, px(0.), px(100.)))
            );
        }
        let state = ListState::new(20, crate::ListAlignment::Top, px(0.)).measure_all();
        state.scroll_to(list_offset(8, 50.));
        draw(&state, 100., cx);
        state.remeasure();
        state.splice(0..2, 0);
        draw(&state, 80., cx);
        assert_eq!(state.logical_scroll_top(), list_offset(6, 40.));
        assert_eq!(
            painted.borrow().first().copied(),
            Some((6, px(-40.), px(40.)))
        );
        let ready = item_readiness(&state, false);
        state.remeasure_items(6..7);
        state.splice(8..10, 3);
        draw(&state, 100., cx);
        assert!(state.0.borrow().is_provisional());
        assert_eq!(state.logical_scroll_top(), list_offset(6, 40.));
        state.splice(0..0, 2);
        assert!(!state.0.borrow().is_provisional());
        draw(&state, 100., cx);
        assert!(state.0.borrow().is_provisional());
        assert_eq!(state.logical_scroll_top(), list_offset(8, 40.));
        ready.set(true);
        draw(&state, 100., cx);
        assert_eq!(state.logical_scroll_top(), list_offset(8, 40.));
        assert_eq!(
            painted.borrow().first().copied(),
            Some((8, px(-40.), px(60.)))
        );
    }

    #[gpui::test]
    fn test_child_autoscroll_overrides_pending_and_release_fills_viewport(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for (count, child, request, expected, released) in [
            (10, 2, 40.0..45.0, list_offset(2, 40.), list_offset(2, 40.)),
            (3, 2, 40.0..45.0, list_offset(2, 40.), list_offset(1, 0.)),
            (10, 4, 80.0..90.0, list_offset(2, 90.), list_offset(2, 90.)),
            (10, 2, -130.0..5.0, list_offset(0, 70.), list_offset(0, 70.)),
            (10, 2, -250.0..5.0, list_offset(0, 0.), list_offset(0, 0.)),
        ] {
            let state = ListState::new(count, crate::ListAlignment::Top, px(0.));
            let requested = Rc::new(Cell::new(false));
            let painted = Rc::new(RefCell::new(Vec::new()));
            let draw = |cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                let requested = requested.clone();
                let request = request.clone();
                draw_list(
                    &state,
                    200.,
                    move |index| {
                        let painted = painted.clone();
                        let requested = requested.clone();
                        let request = request.clone();
                        canvas(
                            move |bounds, window, _| {
                                if index == child && !requested.replace(true) {
                                    window.request_autoscroll(Bounds::from_corners(
                                        point(bounds.left(), bounds.top() + px(request.start)),
                                        point(bounds.right(), bounds.top() + px(request.end)),
                                    ));
                                }
                            },
                            move |bounds, _, _, _| {
                                painted
                                    .borrow_mut()
                                    .push((index, bounds.top(), bounds.bottom()));
                            },
                        )
                        .h(px(100.))
                        .w_full()
                        .into_any()
                    },
                    cx,
                );
            };
            let ready = item_readiness(&state, false);
            state.scroll_to(list_offset(2, 50.));
            state.remeasure_items(2..3);
            for _ in 0..2 {
                draw(cx);
                assert!(requested.get());
                assert!(state.0.borrow().is_provisional());
                assert_eq!(state.logical_scroll_top(), expected);
                assert_eq!(
                    painted.borrow().first().copied(),
                    Some((
                        expected.item_ix,
                        -expected.offset_in_item,
                        px(100.) - expected.offset_in_item,
                    ))
                );
            }
            ready.set(true);
            draw(cx);
            assert!(!state.0.borrow().is_provisional());
            assert_eq!(state.logical_scroll_top(), released);
            let visible_count = if released.offset_in_item == px(0.) {
                2
            } else {
                3
            };
            assert_eq!(
                painted.borrow().as_slice(),
                (0..visible_count)
                    .map(|index| {
                        let top = px(index as f32 * 100.) - released.offset_in_item;
                        (released.item_ix + index, top, top + px(100.))
                    })
                    .collect::<Vec<_>>()
                    .as_slice()
            );
        }
    }

    #[gpui::test]
    fn test_remeasure_then_scroll_does_not_revert_scroll_position(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(20, crate::ListAlignment::Top, px(10.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(100.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = {
            let state = state.clone();
            cx.update(|_, cx| cx.new(|_| TestView(state)))
        };

        state.scroll_to(gpui::ListOffset {
            item_ix: 5,
            offset_in_item: px(40.),
        });

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        state.remeasure_items(5..6);

        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
            ..Default::default()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 5);
        assert_eq!(offset.offset_in_item, px(70.));

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 5);
        assert_eq!(
            offset.offset_in_item,
            px(70.),
            "scrolling after a remeasure should not be reverted by the stale pending scroll"
        );
    }

    #[gpui::test]
    fn test_scroll_after_remeasure_clamps_to_shrunk_item_height(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for provisional in [false, true] {
            let state = ListState::new(20, crate::ListAlignment::Top, px(10.));
            let painted = Rc::new(RefCell::new(Vec::new()));
            let draw = |height, cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    200.,
                    move |index| {
                        painted_item(index, if index == 5 { height } else { 100. }, &painted)
                    },
                    cx,
                );
            };
            let ready = item_readiness(&state, true);
            state.scroll_to(list_offset(5, 40.));
            draw(100., cx);
            ready.set(!provisional);
            state.remeasure_items(5..6);
            if provisional {
                draw(100., cx);
            }
            ready.set(true);
            cx.simulate_event(ScrollEvent {
                position: point(px(50.), px(100.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
                ..ScrollEvent::default()
            });
            assert_eq!(state.logical_scroll_top(), list_offset(5, 70.));
            for _ in 0..2 {
                draw(50., cx);
                assert_eq!(state.logical_scroll_top(), list_offset(5, 50.));
                assert_eq!(
                    painted
                        .borrow()
                        .iter()
                        .find(|(index, _, _)| *index == 6)
                        .copied(),
                    Some((6, px(0.), px(100.)))
                );
            }
        }
    }

    #[gpui::test]
    fn test_follow_tail_stays_at_bottom_as_items_grow(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items, each 50px tall → 500px total content, 200px viewport.
        // With follow-tail on, the list should always show the bottom.
        let item_height = Rc::new(Cell::new(50usize));
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView {
            state: ListState,
            item_height: Rc<Cell<usize>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let height = self.item_height.get();
                list(self.state.clone(), move |_, _, _| {
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let state_clone = state.clone();
        let item_height_clone = item_height.clone();
        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state_clone,
                item_height: item_height_clone,
            })
        });

        state.set_follow_mode(FollowMode::Tail);

        // First paint — items are 50px, total 500px, viewport 200px.
        // Follow-tail should anchor to the end.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        // The scroll should be at the bottom: the last visible items fill the
        // 200px viewport from the end of 500px of content (offset 300px).
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 6);
        assert_eq!(offset.offset_in_item, px(0.));
        assert!(state.is_following_tail());

        // Simulate items growing (e.g. streaming content makes each item taller).
        // 10 items × 80px = 800px total.
        item_height.set(80);
        state.remeasure();

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        // After growth, follow-tail should have re-anchored to the new end.
        // 800px total − 200px viewport = 600px offset → item 7 at offset 40px,
        // but follow-tail anchors to item_count (10), and layout walks back to
        // fill 200px, landing at item 7 (7 × 80 = 560, 800 − 560 = 240 > 200,
        // so item 8: 8 × 80 = 640, 800 − 640 = 160 < 200 → keeps walking →
        // item 7: offset = 800 − 200 = 600, item_ix = 600/80 = 7, remainder 40).
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 7);
        assert_eq!(offset.offset_in_item, px(40.));
        assert!(state.is_following_tail());
    }

    #[gpui::test]
    fn test_pause_following_tail_reengages_when_still_at_bottom(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));
        state.set_follow_mode(FollowMode::Tail);

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        // Pausing while the view is still at the bottom (e.g. a no-op zoom)
        // must not strand follow-tail: the next layout has to re-engage so the
        // invariant "at the bottom + new content => visible" is preserved.
        state.pause_following_tail();
        assert!(!state.is_following_tail());

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });
        assert!(
            state.is_following_tail(),
            "pausing while at the bottom must re-engage follow-tail on the next layout"
        );
    }

    #[gpui::test]
    fn test_pause_following_tail_freezes_off_bottom(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items, 200px viewport. Item height is adjustable to simulate a
        // diagram block growing/shrinking on zoom.
        let item_height = Rc::new(Cell::new(50usize));
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView {
            state: ListState,
            item_height: Rc<Cell<usize>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let height = self.item_height.get();
                list(self.state.clone(), move |_, _, _| {
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                item_height: item_height.clone(),
            })
        });
        state.set_follow_mode(FollowMode::Tail);

        // At the bottom: 500px content, 200px viewport → top at item 6.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert_eq!(state.logical_scroll_top().item_ix, 6);
        assert!(state.is_following_tail());

        // Pause, then grow items (a zoom-in that pushes content below the fold).
        // The frozen top must stay put rather than snapping to the new end, and
        // following stays paused since we're no longer at the bottom.
        state.pause_following_tail();
        item_height.set(80);
        state.remeasure();
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 6);
        assert_eq!(offset.offset_in_item, px(0.));
        assert!(
            !state.is_following_tail(),
            "a paused list must not re-engage while the frozen top is off the bottom"
        );

        // Shrink back (zoom-out) so the frozen top once again reaches the
        // bottom: follow-tail must re-engage on its own.
        item_height.set(50);
        state.remeasure();
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });
        assert!(
            state.is_following_tail(),
            "returning to the bottom must restore follow-tail"
        );
    }

    #[gpui::test]
    fn test_follow_tail_disengages_on_user_scroll(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        state.set_follow_mode(FollowMode::Tail);

        // Paint with follow-tail — scroll anchored to the bottom.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });
        assert!(state.is_following_tail());

        // Simulate the user scrolling up.
        // This should disengage follow-tail.
        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(100.))),
            ..Default::default()
        });

        assert!(
            !state.is_following_tail(),
            "follow-tail should disengage when the user scrolls toward the start"
        );
    }

    #[gpui::test]
    fn test_follow_tail_disengages_on_scrollbar_reposition(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        state.set_follow_mode(FollowMode::Tail);

        // Paint with follow-tail — scroll anchored to the bottom.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        // Simulate the scrollbar moving the viewport to the middle.
        state.set_offset_from_scrollbar(point(px(0.), px(-150.)));

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 3);
        assert_eq!(offset.offset_in_item, px(0.));
        assert!(
            !state.is_following_tail(),
            "follow-tail should disengage when the scrollbar manually repositions the list"
        );

        // A subsequent draw should preserve the user's manual position instead
        // of snapping back to the end.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 3);
        assert_eq!(offset.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_scrollbar_drag_with_growing_content(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let last_item_height = Rc::new(Cell::new(50usize));
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView {
            state: ListState,
            last_item_height: Rc<Cell<usize>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let last_item_height = self.last_item_height.clone();
                list(self.state.clone(), move |index, _, _| {
                    let height = if index == 9 {
                        last_item_height.get()
                    } else {
                        50
                    };
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                last_item_height: last_item_height.clone(),
            })
        });

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        state.scrollbar_drag_started();

        state.set_offset_from_scrollbar(point(px(0.), px(-150.)));
        let scrollbar_offset_before_growth = state.scroll_px_offset_for_scrollbar();

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 3);
        assert_eq!(offset.offset_in_item, px(0.));

        last_item_height.set(550);
        state.remeasure_items(9..10);
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        assert_eq!(state.max_offset_for_scrollbar().y, px(300.));
        assert_eq!(
            state.scroll_px_offset_for_scrollbar(),
            scrollbar_offset_before_growth
        );

        state.set_offset_from_scrollbar(point(px(0.), px(-150.)));
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 3);
        assert_eq!(offset.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_set_follow_tail_snaps_to_bottom(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        // Scroll to the middle of the list (item 3).
        state.scroll_to(gpui::ListOffset {
            item_ix: 3,
            offset_in_item: px(0.),
        });

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 3);
        assert_eq!(offset.offset_in_item, px(0.));
        assert!(!state.is_following_tail());

        // Enable follow-tail — this should immediately snap the scroll anchor
        // to the end, like the user just sent a prompt.
        state.set_follow_mode(FollowMode::Tail);

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        // After paint, scroll should be at the bottom.
        // 500px total − 200px viewport = 300px offset → item 6, offset 0.
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 6);
        assert_eq!(offset.offset_in_item, px(0.));
        assert!(state.is_following_tail());
    }

    #[gpui::test]
    fn test_bottom_aligned_scrollbar_offset_at_end(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        const ITEMS: usize = 10;
        const ITEM_SIZE: f32 = 50.0;

        let state = ListState::new(
            ITEMS,
            crate::ListAlignment::Bottom,
            px(ITEMS as f32 * ITEM_SIZE),
        );

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(ITEM_SIZE)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });

        // Bottom-aligned lists start pinned to the end: logical_scroll_top returns
        // item_ix == item_count, meaning no explicit scroll position has been set.
        assert_eq!(state.logical_scroll_top().item_ix, ITEMS);

        let max_offset = state.max_offset_for_scrollbar();
        let scroll_offset = state.scroll_px_offset_for_scrollbar();

        assert_eq!(
            -scroll_offset.y, max_offset.y,
            "scrollbar offset ({}) should equal max offset ({}) when list is pinned to bottom",
            -scroll_offset.y, max_offset.y,
        );
    }

    /// When the user scrolls away from the bottom during follow_tail,
    /// follow_tail suspends. If they scroll back to the bottom, the
    /// next paint should re-engage follow_tail using fresh measurements.
    #[gpui::test]
    fn test_follow_tail_reengages_when_scrolled_back_to_bottom(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        state.set_follow_mode(FollowMode::Tail);

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        // Scroll up — follow_tail should suspend (not fully disengage).
        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(50.))),
            ..Default::default()
        });
        assert!(!state.is_following_tail());

        // Scroll back down to the bottom.
        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            ..Default::default()
        });

        // After a paint, follow_tail should re-engage because the
        // layout confirmed we're at the true bottom.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(
            state.is_following_tail(),
            "follow_tail should re-engage after scrolling back to the bottom"
        );
    }

    /// When an item is spliced to unmeasured (0px) while follow_tail
    /// is suspended, the re-engagement check should still work correctly
    #[gpui::test]
    fn test_follow_tail_reengagement_not_fooled_by_unmeasured_items(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 20 items × 50px = 1000px total, 200px viewport, 1000px
        // overdraw so all items get measured during the follow_tail
        // paint (matching realistic production settings).
        let state = ListState::new(20, crate::ListAlignment::Top, px(1000.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        state.set_follow_mode(FollowMode::Tail);

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        // Scroll up a meaningful amount — suspends follow_tail.
        // 20 items × 50px = 1000px. viewport 200px. scroll_max = 800px.
        // Scrolling up 200px puts us at 600px, clearly not at bottom.
        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(200.))),
            ..Default::default()
        });
        assert!(!state.is_following_tail());

        // Invalidate the last item (simulates EntryUpdated calling
        // remeasure_items). This makes items.summary().height
        // temporarily wrong (0px for the invalidated item).
        state.remeasure_items(19..20);

        // Paint — layout re-measures the invalidated item with its true
        // height. The re-engagement check uses these fresh measurements.
        // Since we scrolled 200px up from the 800px max, we're at
        // ~600px — NOT at the bottom, so follow_tail should NOT
        // re-engage.
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(
            !state.is_following_tail(),
            "follow_tail should not falsely re-engage due to an unmeasured item \
             reducing items.summary().height"
        );
    }

    #[gpui::test]
    fn test_follow_tail_reengages_after_scrollbar_disengagement(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        // 10 items × 50px = 500px total, 200px viewport, scroll_max = 300px.
        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        state.set_follow_mode(FollowMode::Tail);
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        // Drag the scrollbar up to the middle — follow_tail should suspend.
        state.set_offset_from_scrollbar(point(px(0.), px(-150.)));
        assert!(!state.is_following_tail());

        // Drag the scrollbar back to the bottom — follow_tail should re-engage
        // on the next paint.
        state.set_offset_from_scrollbar(point(px(0.), px(-300.)));
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });
        assert!(
            state.is_following_tail(),
            "follow_tail should re-engage after scrolling back to the bottom via the scrollbar"
        );
    }

    #[gpui::test]
    fn test_follow_tail_reengages_after_scrollbar_drag_to_bottom_while_growing(
        cx: &mut TestAppContext,
    ) {
        let cx = cx.add_empty_window();

        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(50.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| cx.new(|_| TestView(state.clone())));

        state.set_follow_mode(FollowMode::Tail);
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
        assert!(state.is_following_tail());

        state.scrollbar_drag_started();

        state.splice(10..10, 10);
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        state.set_offset_from_scrollbar(point(px(0.), px(-300.)));
        state.scrollbar_drag_ended();

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        assert!(
            state.is_following_tail(),
            "follow_tail should re-engage when the user drags the scrollbar to \
             the bottom of its track, even when content has grown during the drag \
             (so frozen_bottom < live_bottom)"
        );
    }

    #[gpui::test]
    fn test_horizontal_padding_insets_items(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();
        let item_bounds = Rc::new(RefCell::new(Vec::new()));

        struct TestView {
            state: ListState,
            item_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let item_bounds = self.item_bounds.clone();
                list(self.state.clone(), move |_, _, _| {
                    let item_bounds = item_bounds.clone();
                    canvas(
                        move |bounds, _, _| item_bounds.borrow_mut().push(bounds),
                        |_, _, _, _| {},
                    )
                    .w_full()
                    .aspect_ratio(2.)
                    .into_any()
                })
                .pl(px(10.))
                .pr(px(30.))
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                item_bounds: item_bounds.clone(),
            })
            .into_any_element()
        });

        for bounds in item_bounds.borrow().iter() {
            assert_eq!(bounds.origin.x, px(10.));
            assert_eq!(bounds.size.width, px(60.));
        }
        // Each item is 60px wide, so 30px tall: 300px in total.
        assert_eq!(state.max_offset_for_scrollbar().y, px(200.));
    }

    #[gpui::test]
    fn test_inferred_width_includes_horizontal_padding(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(2, crate::ListAlignment::Top, px(10.));
        let full_width_item_bounds = Rc::new(RefCell::new(None));

        struct TestView {
            state: ListState,
            full_width_item_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let full_width_item_bounds = self.full_width_item_bounds.clone();
                div().flex().size_full().child(
                    list(self.state.clone(), move |ix, _, _| {
                        if ix == 0 {
                            div().w(px(50.)).h(px(20.)).into_any()
                        } else {
                            let full_width_item_bounds = full_width_item_bounds.clone();
                            canvas(
                                move |bounds, _, _| {
                                    *full_width_item_bounds.borrow_mut() = Some(bounds)
                                },
                                |_, _, _, _| {},
                            )
                            .h(px(20.))
                            .w_full()
                            .into_any()
                        }
                    })
                    .with_sizing_behavior(ListSizingBehavior::Infer)
                    .pl(px(10.))
                    .pr(px(30.))
                    .h_full(),
                )
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(200.), px(100.)), |_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                full_width_item_bounds: full_width_item_bounds.clone(),
            })
            .into_any_element()
        });

        let bounds = full_width_item_bounds
            .borrow()
            .expect("item 1 was not painted");
        assert_eq!(bounds.origin.x, px(10.));
        assert_eq!(bounds.size.width, px(50.));
    }

    #[gpui::test]
    fn test_autoscroll_above_item_top_with_horizontal_padding(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(0.));
        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |ix, _, _| {
                    if ix == 2 {
                        canvas(
                            |bounds, window, _| {
                                window.request_autoscroll(Bounds::from_corners(
                                    point(bounds.left(), bounds.top() - px(30.)),
                                    point(bounds.right(), bounds.top() + px(5.)),
                                ));
                            },
                            |_, _, _, _| {},
                        )
                        .w_full()
                        .aspect_ratio(2.)
                        .into_any()
                    } else {
                        div().w_full().aspect_ratio(2.).into_any()
                    }
                })
                .pl(px(10.))
                .pr(px(30.))
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(60.)), |_, cx| {
            cx.new(|_| TestView(state.clone())).into_any_element()
        });

        // Items are 60px wide, so 30px tall: 30px above item 2 is the top of item 1.
        let scroll_top = state.logical_scroll_top();
        assert_eq!(scroll_top.item_ix, 1);
        assert_eq!(scroll_top.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_horizontal_padding_change_remeasures_items(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();

        struct TestView {
            state: ListState,
            padding_right: Pixels,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.state.clone(), |_, _, _| {
                    div().w_full().aspect_ratio(2.).into_any()
                })
                .pl(px(10.))
                .pr(self.padding_right)
                .w_full()
                .h_full()
            }
        }

        // The list width stays at 100px while the padding shrinks, so items go
        // from 60px wide (30px tall) to 80px wide (40px tall).
        for (padding_right, expected_max_offset) in [(px(30.), px(200.)), (px(10.), px(300.))] {
            cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
                cx.new(|_| TestView {
                    state: state.clone(),
                    padding_right,
                })
                .into_any_element()
            });
            assert_eq!(state.max_offset_for_scrollbar().y, expected_max_offset);
        }
    }

    #[gpui::test]
    fn test_border_and_padding_inset_items(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();

        let state = ListState::new(10, crate::ListAlignment::Top, px(0.)).measure_all();
        let item_bounds = Rc::new(RefCell::new(Vec::new()));

        struct TestView {
            state: ListState,
            item_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
        }
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let item_bounds = self.item_bounds.clone();
                list(self.state.clone(), move |_, _, _| {
                    let item_bounds = item_bounds.clone();
                    canvas(
                        move |bounds, _, _| item_bounds.borrow_mut().push(bounds),
                        |_, _, _, _| {},
                    )
                    .w_full()
                    .aspect_ratio(2.)
                    .into_any()
                })
                .border_l_4()
                .pl(px(6.))
                .border_r_8()
                .pr(px(22.))
                .w_full()
                .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                item_bounds: item_bounds.clone(),
            })
            .into_any_element()
        });

        let painted_bounds = item_bounds.borrow();
        assert!(!painted_bounds.is_empty());
        for bounds in painted_bounds.iter() {
            assert_eq!(bounds.origin.x, px(10.));
            assert_eq!(bounds.size.width, px(60.));
        }
        assert_eq!(state.max_offset_for_scrollbar().y, px(200.));

        let reported_bounds = state.bounds_for_item(0).expect("item 0 should be measured");
        assert_eq!(reported_bounds.origin.x, px(10.));
        assert_eq!(reported_bounds.size.width, px(60.));
    }

    // Aspen fork: the tests of the fork's own changes.
    #[gpui::test]
    fn test_aspen_centred_item_stays_centred(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, crate::ListAlignment::Top, px(1000.));
        let heights = Rc::new(RefCell::new(vec![100.; 20]));
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let (heights, painted) = (heights.clone(), painted.clone());
            draw_list(
                &state,
                200.,
                move |index| painted_item(index, heights.borrow()[index], &painted),
                cx,
            );
        };
        let painted_at = |index: usize| {
            painted
                .borrow()
                .iter()
                .find(|(at, ..)| *at == index)
                .map(|(_, top, bottom)| (*top, *bottom))
        };

        draw(cx);
        state.scroll_to_center_item(10);
        draw(cx);
        assert_eq!(painted_at(10), Some((px(50.), px(150.))));

        // An item above it growing, and the item itself growing, leave it centred.
        heights.borrow_mut()[5] = 300.;
        heights.borrow_mut()[10] = 120.;
        state.remeasure_items(5..6);
        state.remeasure_items(10..11);
        draw(cx);
        assert_eq!(painted_at(10), Some((px(40.), px(160.))));
        assert_eq!(state.centred_item(), Some(10));

        // Items spliced in above move it; replacing it lets it go.
        state.splice(0..0, 3);
        assert_eq!(state.centred_item(), Some(13));
        state.splice(13..14, 1);
        assert_eq!(state.centred_item(), None);

        // A scroll lets go of it too.
        state.scroll_to_center_item(4);
        state.scroll_by(px(10.));
        assert_eq!(state.centred_item(), None);

        // What lies below the item's first 20 pixels is what is centred: its last 80 stand
        // 60 pixels from either end of the view.
        heights.borrow_mut()[5] = 100.;
        state.remeasure_items(5..6);
        state.scroll_to_center_item_below(7, px(20.));
        draw(cx);
        assert_eq!(painted_at(7), Some((px(40.), px(140.))));
    }

    #[gpui::test]
    fn test_aspen_shrinking_keeps_the_bottom_edge(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for (keeps, top) in [(true, 6), (false, 5)] {
            let mut state = ListState::new(20, crate::ListAlignment::Bottom, px(0.));
            if keeps {
                state = state.shrinking_keeps_bottom_edge();
            }
            state.scroll_to(list_offset(5, 0.));
            let painted = Rc::new(RefCell::new(Vec::new()));
            for height in [300., 200.] {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    height,
                    move |index| painted_item(index, 100., &painted),
                    cx,
                );
            }
            assert_eq!(
                painted.borrow().first().map(|(index, ..)| *index),
                Some(top)
            );
            assert_eq!(state.laid_out_scroll_top(), list_offset(top, 0.));
            // The move is told once, to whoever asks first.
            let told = if keeps { px(100.) } else { px(0.) };
            assert_eq!(state.take_bottom_edge_kept(), told);
            assert_eq!(state.take_bottom_edge_kept(), px(0.));
            assert!(!state.is_pinned_to_end());
        }

        // Within a burst, what is told is the move in all: losing 100 pixels and then gaining
        // 50 back.
        let state =
            ListState::new(20, crate::ListAlignment::Bottom, px(0.)).shrinking_keeps_bottom_edge();
        state.scroll_to(list_offset(5, 0.));
        for height in [300., 200., 250.] {
            draw_list(
                &state,
                height,
                |_| div().h(px(100.)).w_full().into_any(),
                cx,
            );
        }
        assert_eq!(state.laid_out_scroll_top(), list_offset(5, 50.));
        assert_eq!(state.take_bottom_edge_kept(), px(50.));

        // Pinned to its end, the list stays there, and tells of no move.
        let state =
            ListState::new(20, crate::ListAlignment::Bottom, px(0.)).shrinking_keeps_bottom_edge();
        assert!(state.is_pinned_to_end());
        for height in [300., 200.] {
            draw_list(
                &state,
                height,
                |_| div().h(px(100.)).w_full().into_any(),
                cx,
            );
        }
        assert_eq!(state.laid_out_scroll_top(), list_offset(18, 0.));
        assert!(state.is_pinned_to_end());
        assert_eq!(state.take_bottom_edge_kept(), px(0.));
    }

    #[gpui::test]
    fn test_aspen_resized_in_steps(cx: &mut TestAppContext) {
        use super::RESIZE_BURST;
        use std::time::Duration;
        let cx = cx.add_empty_window();
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |state: &ListState, height: f32, cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let painted = painted.clone();
            draw_list(
                state,
                height,
                move |index| painted_item(index, 100., &painted),
                cx,
            );
        };
        // Bursts are timed on the wall clock, so steps apart are slept between, and steps of a
        // burst follow at once.
        let apart = || std::thread::sleep(RESIZE_BURST + Duration::from_millis(50));

        // Pinned to its end, the list stays there through every step, in a burst or apart.
        let pinned =
            ListState::new(20, crate::ListAlignment::Bottom, px(0.)).shrinking_keeps_bottom_edge();
        for (height, wait) in [
            (600., true),
            (450., false),
            (350., false),
            (500., true),
            (600., false),
        ] {
            if wait {
                apart();
            }
            draw(&pinned, height, cx);
            assert_eq!(
                painted
                    .borrow()
                    .last()
                    .map(|(index, _, bottom)| (*index, *bottom)),
                Some((19, px(height))),
                "pinned at {height}px"
            );
        }

        // Scrolled back, a view losing height in steps keeps its bottom edge through them all,
        // and gaining it in steps keeps its top.
        let state =
            ListState::new(20, crate::ListAlignment::Bottom, px(0.)).shrinking_keeps_bottom_edge();
        state.scroll_to(list_offset(5, 0.));
        draw(&state, 600., cx);
        apart();
        for height in [450., 350.] {
            draw(&state, height, cx);
        }
        assert_eq!(state.laid_out_scroll_top(), list_offset(7, 50.));
        apart();
        for height in [500., 600.] {
            draw(&state, height, cx);
        }
        assert_eq!(state.laid_out_scroll_top(), list_offset(7, 50.));

        // Steps of a burst are judged as one by what they lost in all: losing 300 pixels and
        // then gaining 50 keeps the bottom edge of the 250 lost. Apart, each is judged alone,
        // and the view keeps its top through the gain.
        for (wait, top) in [(false, list_offset(7, 50.)), (true, list_offset(8, 0.))] {
            let state = ListState::new(20, crate::ListAlignment::Bottom, px(0.))
                .shrinking_keeps_bottom_edge();
            state.scroll_to(list_offset(5, 0.));
            draw(&state, 600., cx);
            apart();
            draw(&state, 300., cx);
            assert_eq!(state.laid_out_scroll_top(), list_offset(8, 0.));
            if wait {
                apart();
            }
            draw(&state, 350., cx);
            assert_eq!(
                state.laid_out_scroll_top(),
                top,
                "a gain {} after losing 300 pixels",
                if wait { "apart" } else { "within the burst" }
            );
        }
    }

    #[gpui::test]
    fn test_aspen_a_hand_holds_a_pinned_list_still(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, crate::ListAlignment::Bottom, px(0.));
        let last = Rc::new(Cell::new(100.));
        let draw = |cx: &mut VisualTestContext| {
            let last = last.clone();
            let end = state.item_count() - 1;
            draw_list(
                &state,
                200.,
                move |index| {
                    let height = if index == end { last.get() } else { 100. };
                    div().h(px(height)).w_full().into_any()
                },
                cx,
            );
            state.laid_out_scroll_top()
        };
        let touch = |phase, cx: &mut VisualTestContext| {
            cx.simulate_event(TouchEvent {
                id: TouchId(1),
                phase,
                position: point(px(50.), px(50.)),
                predicted_position: None,
                force: None,
            });
        };

        assert_eq!(draw(cx), list_offset(18, 0.));
        touch(TouchPhase::Started, cx);
        last.set(150.);
        state.remeasure_items(19..20);
        assert_eq!(draw(cx), list_offset(18, 0.));
        state.splice(20..20, 1);
        assert_eq!(draw(cx), list_offset(18, 0.));
        state.splice(0..0, 2);
        assert_eq!(draw(cx), list_offset(20, 0.));
        assert!(state.is_pinned_to_end());

        touch(TouchPhase::Ended, cx);
        assert_eq!(draw(cx), list_offset(21, 50.));

        // Sent to its end meanwhile, the list goes there.
        touch(TouchPhase::Started, cx);
        state.splice(23..23, 1);
        assert_eq!(draw(cx), list_offset(21, 50.));
        state.scroll_to_end();
        assert_eq!(draw(cx), list_offset(22, 50.));
        touch(TouchPhase::Ended, cx);

        // A held thumb of its scrollbar keeps it still as a finger does.
        state.scrollbar_drag_started();
        state.splice(24..24, 1);
        assert_eq!(draw(cx), list_offset(22, 50.));
        state.scrollbar_drag_ended();
        assert_eq!(draw(cx), list_offset(23, 50.));

        // The finger lifts while the list is not drawn, which never hears of it.
        touch(TouchPhase::Started, cx);
        state.splice(25..25, 1);
        assert_eq!(draw(cx), list_offset(23, 50.));
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            div()
        });
        touch(TouchPhase::Ended, cx);
        assert_eq!(draw(cx), list_offset(24, 50.));
    }

    #[gpui::test]
    fn test_aspen_shrinking_while_remeasured_keeps_the_bottom_edge(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state =
            ListState::new(20, crate::ListAlignment::Bottom, px(0.)).shrinking_keeps_bottom_edge();
        let item_height = Rc::new(RefCell::new(100.));
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |height: f32, cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let (item_height, painted) = (item_height.clone(), painted.clone());
            draw_list(
                &state,
                height,
                move |index| painted_item(index, *item_height.borrow(), &painted),
                cx,
            );
        };
        state.scroll_to(list_offset(5, 30.));
        draw(300., cx);

        // Every item grows and the view loses 20 pixels in one frame: the top item keeps its
        // proportion, and the view then moves down by what it lost.
        *item_height.borrow_mut() = 150.;
        state.remeasure();
        draw(280., cx);
        assert_eq!(state.laid_out_scroll_top(), list_offset(5, 65.));
        assert_eq!(
            painted
                .borrow()
                .first()
                .map(|(index, top, _)| (*index, *top)),
            Some((5, px(-65.)))
        );
    }

    #[gpui::test]
    fn test_aspen_revealing_the_last_item_pins_the_end(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(5, crate::ListAlignment::Bottom, px(0.));
        let heights = Rc::new(RefCell::new(vec![100.; 5]));
        let painted = Rc::new(RefCell::new(Vec::new()));
        let draw = |cx: &mut VisualTestContext| {
            painted.borrow_mut().clear();
            let (heights, painted) = (heights.clone(), painted.clone());
            draw_list(
                &state,
                300.,
                move |index| painted_item(index, heights.borrow()[index], &painted),
                cx,
            );
        };
        let painted_at = |index: usize| {
            painted
                .borrow()
                .iter()
                .find(|(at, ..)| *at == index)
                .map(|(_, top, bottom)| (*top, *bottom))
        };
        // Drawn at its end and then at its start, so every item is measured.
        draw(cx);
        state.scroll_to(list_offset(0, 0.));
        draw(cx);

        // Revealing an item short of the last holds the list by its top.
        state.scroll_to_reveal_item(3);
        draw(cx);
        assert_eq!(painted_at(3), Some((px(200.), px(300.))));
        assert!(state.logical_scroll_top().item_ix < 5);

        // Revealing the last pins the list to its end, which it keeps as the last item grows.
        state.scroll_to_reveal_item(4);
        assert_eq!(state.logical_scroll_top(), list_offset(5, 0.));
        heights.borrow_mut()[4] = 150.;
        state.remeasure_items(4..5);
        draw(cx);
        assert_eq!(painted_at(4), Some((px(150.), px(300.))));

        // Revealing an item in view from the end moves nothing, and leaves the list pinned to its
        // end, so an item spliced in after it shows at the end.
        state.scroll_to_reveal_item(3);
        draw(cx);
        assert_eq!(painted_at(3), Some((px(50.), px(150.))));
        assert_eq!(state.logical_scroll_top(), list_offset(5, 0.));
        heights.borrow_mut().push(100.);
        state.splice(5..5, 1);
        draw(cx);
        assert_eq!(painted_at(5), Some((px(200.), px(300.))));
    }

    #[gpui::test]
    fn test_aspen_holding_the_end(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(10, crate::ListAlignment::Bottom, px(0.));
        let draw = |cx: &mut VisualTestContext| {
            draw_list(&state, 200., |_| div().h(px(100.)).w_full().into_any(), cx)
        };
        draw(cx);
        assert_eq!(state.laid_out_scroll_top(), list_offset(8, 0.));

        // Held, items spliced in after the end come below the view.
        state.hold_end();
        state.splice(10..10, 5);
        draw(cx);
        assert_eq!(state.laid_out_scroll_top(), list_offset(8, 0.));

        // Pinned, they carry the view along.
        state.scroll_to_end();
        draw(cx);
        state.splice(15..15, 5);
        draw(cx);
        assert_eq!(state.laid_out_scroll_top(), list_offset(18, 0.));
    }

    #[gpui::test]
    fn test_aspen_remeasuring_an_item_keeps_the_share_a_remeasure_asked_for(
        cx: &mut TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let item_height = Rc::new(Cell::new(100usize));
        let state = ListState::new(10, crate::ListAlignment::Top, px(10.));

        struct TestView {
            state: ListState,
            item_height: Rc<Cell<usize>>,
        }

        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let height = self.item_height.get();
                list(self.state.clone(), move |_, _, _| {
                    div().h(px(height as f32)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        let view = cx.update(|_, cx| {
            cx.new(|_| TestView {
                state: state.clone(),
                item_height: item_height.clone(),
            })
        });
        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(40.),
        });
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });

        // Every item halves, and before the next layout the item at the top is remeasured on
        // its own too: the view still keeps 40% of it above.
        item_height.set(50);
        state.remeasure();
        state.remeasure_items(1..3);
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.into_any_element()
        });

        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 2);
        assert_eq!(offset.offset_in_item, px(20.));
    }

    #[gpui::test]
    fn test_aspen_a_scroll_after_a_splice_moves_from_where_the_view_was(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for alignment in [crate::ListAlignment::Top, crate::ListAlignment::Bottom] {
            let state = ListState::new(40, alignment, px(100.));
            let draw = |cx: &mut VisualTestContext| {
                draw_list(&state, 100., |_| div().h(px(20.)).w_full().into_any(), cx)
            };
            state.scroll_to(list_offset(20, 5.));
            draw(cx);
            draw(cx);
            // Items come in above the view, and the reader scrolls before they are drawn.
            state.splice(0..0, 10);
            cx.simulate_event(ScrollEvent {
                position: point(px(1.), px(1.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(15.))),
                ..Default::default()
            });
            draw(cx);
            assert_eq!(state.logical_scroll_top(), list_offset(29, 10.), "{alignment:?}");
        }
    }

    #[gpui::test]
    fn test_aspen_bounds_of_items_above_the_view(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, crate::ListAlignment::Top, px(200.));
        state.scroll_to(list_offset(5, 0.));
        draw_list(&state, 200., |_| div().h(px(100.)).w_full().into_any(), cx);
        assert_eq!(
            state.bounds_for_item(4).map(|bounds| bounds.top()),
            Some(px(-100.))
        );
        assert_eq!(state.item_is_above_viewport(4), Some(true));
        assert_eq!(state.item_is_above_viewport(5), Some(false));
        assert_eq!(state.bounds_for_item(0), None);
    }

    #[gpui::test]
    fn test_aspen_an_elastic_list_stretches_past_its_ends(cx: &mut TestAppContext) {
        use crate::{Overscroll, TouchPhase};
        use std::time::Duration;
        let cx = cx.add_empty_window();
        let painted = Rc::new(RefCell::new(Vec::new()));
        let top_of = |painted: &Rc<RefCell<Vec<(usize, Pixels, Pixels)>>>, index: usize| {
            painted
                .borrow()
                .iter()
                .find(|(at, ..)| *at == index)
                .map(|(_, top, _)| *top)
        };
        let scroll = |cx: &mut VisualTestContext, delta: ScrollDelta, phase: TouchPhase| {
            cx.simulate_event(ScrollEvent {
                position: point(px(50.), px(50.)),
                delta,
                touch_phase: phase,
                ..Default::default()
            });
        };
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));
        for overscroll in [Overscroll::Elastic, Overscroll::Stops] {
            let state = ListState::new(20, crate::ListAlignment::Top, px(100.))
                .measure_all()
                .overscroll(overscroll);
            let draw = |cx: &mut VisualTestContext| {
                painted.borrow_mut().clear();
                let painted = painted.clone();
                draw_list(
                    &state,
                    100.,
                    move |index| painted_item(index, 20., &painted),
                    cx,
                );
            };
            draw(cx);

            // 200 pixels of a trackpad's travel past the start.
            scroll(cx, pixels(200.), TouchPhase::Started);
            draw(cx);
            assert_eq!(
                state.logical_scroll_top(),
                list_offset(0, 0.),
                "{overscroll:?}"
            );
            let stretched = top_of(&painted, 0).unwrap();
            if overscroll == Overscroll::Stops {
                assert_eq!(
                    stretched,
                    px(0.),
                    "a list that stops draws nothing past its start"
                );
                assert_eq!(state.drawn_stretch(), px(0.));
                continue;
            }
            // (1 - 1 / (200 · 0.075 / 36 + 1)) · 36, drawn on the pixel grid.
            let drawn = state.drawn_stretch();
            assert!(
                (drawn.as_f32() - 10.588).abs() < 0.01,
                "the start stretched to {drawn:?}"
            );
            assert!(
                (stretched - drawn).abs() <= px(0.5),
                "{stretched:?} drawn at {drawn:?}"
            );

            // Scrolling back takes the stretch back before the list moves.
            scroll(cx, pixels(-150.), TouchPhase::Moved);
            draw(cx);
            assert_eq!(state.logical_scroll_top(), list_offset(0, 0.));
            let less = top_of(&painted, 0).unwrap();
            assert!(px(0.) < less && less < stretched, "{less:?}");
            scroll(cx, pixels(-70.), TouchPhase::Moved);
            draw(cx);
            assert_eq!(
                top_of(&painted, 1),
                Some(px(0.)),
                "the list scrolled on by 20"
            );
            assert_eq!(state.drawn_stretch(), px(0.));

            // Past the end, the items are drawn up; let go, the stretch springs back.
            scroll(cx, pixels(-1000.), TouchPhase::Moved);
            draw(cx);
            let drawn = state.drawn_stretch();
            assert!(drawn < px(-20.), "{drawn:?}");
            assert!((top_of(&painted, 15).unwrap() - drawn).abs() <= px(0.5));
            scroll(cx, pixels(0.), TouchPhase::Ended);
            cx.executor().advance_clock(Duration::from_millis(100));
            draw(cx);
            let returning = state.drawn_stretch();
            assert!(px(-20.) < returning && returning < px(0.), "{returning:?}");
            cx.executor().advance_clock(Duration::from_secs(1));
            draw(cx);
            assert_eq!(state.drawn_stretch(), px(0.), "the end sprang back");
            assert_eq!(top_of(&painted, 15), Some(px(0.)));

            // A pause lets go of a stretch whose gesture sent no end; a wheel never stretches it.
            scroll(cx, pixels(-200.), TouchPhase::Moved);
            draw(cx);
            assert!(state.drawn_stretch() < px(0.));
            cx.executor().advance_clock(Duration::from_millis(300));
            draw(cx);
            cx.executor().advance_clock(Duration::from_secs(1));
            draw(cx);
            assert_eq!(state.drawn_stretch(), px(0.), "a pause let go");
            scroll(cx, ScrollDelta::Lines(point(0., -10.)), TouchPhase::Moved);
            draw(cx);
            assert_eq!(state.drawn_stretch(), px(0.), "lines do not stretch");
            cx.simulate_event(ScrollEvent {
                position: point(px(50.), px(50.)),
                delta: pixels(-200.),
                source: crate::ScrollSource::Notches,
                ..Default::default()
            });
            draw(cx);
            assert_eq!(
                state.drawn_stretch(),
                px(0.),
                "nor do a wheel's notches in pixels"
            );
        }
    }

    fn draw_list(
        state: &ListState,
        viewport_height: f32,
        render_item: impl Fn(usize) -> AnyElement + 'static,
        cx: &mut VisualTestContext,
    ) {
        cx.draw(
            point(px(0.), px(0.)),
            size(px(100.), px(viewport_height)),
            |_, cx| {
                cx.new(|_| TestView {
                    state: state.clone(),
                    render_item: Rc::new(render_item),
                })
                .into_any_element()
            },
        );
    }

    struct HeardListView {
        state: ListState,
        focus: Vec<FocusHandle>,
        reached: Rc<RefCell<Vec<(usize, accesskit::Action)>>>,
        /// The row that asks, once, to be scrolled into view.
        asking: Rc<Cell<Option<usize>>>,
    }

    impl Render for HeardListView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let focus = self.focus.clone();
            let reached = self.reached.clone();
            let asking = self.asking.clone();
            div()
                .id("rows")
                .role(accesskit::Role::List)
                .size_full()
                .child(
                    list(self.state.clone(), move |at, _, _| {
                        div()
                            .id(("row", at))
                            .role(accesskit::Role::ListItem)
                            .aria_label(format!("row {at}"))
                            .track_focus(&focus[at])
                            .h(px(100.))
                            .w_full()
                            .child({
                                let asking = asking.clone();
                                canvas(
                                    move |bounds, window, _| {
                                        if asking.get() == Some(at) {
                                            asking.set(None);
                                            window.request_autoscroll(bounds);
                                        }
                                    },
                                    |_, _, _, _| {},
                                )
                                .size_full()
                            })
                            .into_any_element()
                    })
                    .unseen_items(
                        |at, _| {
                            // One item is nothing to read.
                            if at == 3 {
                                return Vec::new();
                            }
                            let mut node = accesskit::Node::new(accesskit::Role::ListItem);
                            node.set_label(format!("row {at}"));
                            let mut text = accesskit::Node::new(accesskit::Role::Label);
                            text.set_value(format!("said by {at}"));
                            vec![UnseenItem {
                                id: ("row", at).into(),
                                node,
                                children: vec![text],
                            }]
                        },
                        move |at, action, _, _| reached.borrow_mut().push((at, action)),
                    )
                    .size_full(),
                )
        }
    }

    /// Aspen fork: the item kept drawn is reached by Tab wherever it is, but for
    /// the item focus is in, which is drawn in its place.
    #[gpui::test]
    fn test_aspen_the_item_kept_drawn_is_a_tab_stop_out_of_view(cx: &mut TestAppContext) {
        struct Stops {
            state: ListState,
            focus: Vec<FocusHandle>,
            drawn: Rc<RefCell<Vec<usize>>>,
        }
        impl Render for Stops {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.drawn.borrow_mut().clear();
                let (focus, drawn) = (self.focus.clone(), self.drawn.clone());
                list(self.state.clone(), move |at, _, _| {
                    drawn.borrow_mut().push(at);
                    div()
                        .h(px(50.))
                        .w_full()
                        .track_focus(&focus[at].clone().tab_stop(true))
                        .into_any()
                })
                .size_full()
            }
        }
        let state = ListState::new(0, crate::ListAlignment::Top, px(0.));
        let drawn = Rc::<RefCell<Vec<usize>>>::default();
        let window = cx.open_window(size(px(100.), px(100.)), |_, cx| Stops {
            state: state.clone(),
            focus: (0..20).map(|_| cx.focus_handle()).collect(),
            drawn: drawn.clone(),
        });
        let focus = window.update(cx, |view, _, _| view.focus.clone()).unwrap();
        state.splice_focusable(0..0, focus.iter().cloned().map(Some));
        state.scroll_to(list_offset(0, 0.));
        let redrawn = |cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| {
                    window.refresh();
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            drawn.borrow().clone()
        };
        assert_eq!(redrawn(cx), [0, 1]);
        state.keep_drawn(Some(focus[1].clone()));
        assert_eq!(redrawn(cx), [0, 1]);
        state.keep_drawn(Some(focus[15].clone()));
        assert_eq!(redrawn(cx), [0, 1, 15]);
        window
            .update(cx, |_, window, cx| {
                window.focus(&focus[1], cx);
                window.focus_next(cx);
                assert!(focus[15].is_focused(window));
                window.focus(&focus[0], cx);
            })
            .unwrap();
        // Focus in an item out of view has that one drawn.
        state.keep_drawn(Some(focus[10].clone()));
        window
            .update(cx, |_, window, cx| window.focus(&focus[15], cx))
            .unwrap();
        assert_eq!(redrawn(cx), [0, 1, 15]);
    }

    /// Aspen fork: assistive technology finds every item of a list in order, drawn or not, as one
    /// node however the list scrolls, and asks an item not drawn to take focus or come into view.
    #[gpui::test]
    fn test_aspen_a11y_reads_the_items_out_of_view(cx: &mut TestAppContext) {
        const ITEMS: usize = 40;
        let state = ListState::new(0, crate::ListAlignment::Top, px(0.));
        let reached = Rc::new(RefCell::new(Vec::new()));
        let asking = Rc::new(Cell::new(None));
        let window = cx.open_window(size(px(400.), px(650.)), |_, cx| HeardListView {
            state: state.clone(),
            focus: (0..ITEMS).map(|_| cx.focus_handle()).collect(),
            reached: reached.clone(),
            asking: asking.clone(),
        });
        let focus = window.update(cx, |view, _, _| view.focus.clone()).unwrap();
        state.splice_focusable(0..0, focus.iter().cloned().map(Some));
        state.scroll_to(list_offset(0, 0.));
        let window = AnyWindowHandle::from(window);
        let callbacks = Rc::new(RefCell::new(None));
        let updates = Rc::new(RefCell::new(Vec::<accesskit::TreeUpdate>::new()));
        cx.update_window(window, |_, window, _| {
            let (callbacks, updates) = (callbacks.clone(), updates.clone());
            assert!(window.attach_a11y_adapter(move |given| {
                *callbacks.borrow_mut() = Some(given);
                Box::new(move |update| updates.borrow_mut().push(update))
            }));
        })
        .unwrap();
        assert!((callbacks.borrow().as_ref().unwrap().activation)().is_some());
        // The rows as read: each one's node and label, and what lies in it.
        let bounds_of = |id| {
            let updates = updates.borrow();
            let (_, node) = updates
                .last()
                .unwrap()
                .nodes
                .iter()
                .find(|(node, _)| *node == id)
                .unwrap();
            node.bounds().expect("a row lies somewhere")
        };
        let read = |cx: &mut TestAppContext| {
            updates.borrow_mut().clear();
            cx.update_window(window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            })
            .unwrap();
            let updates = updates.borrow();
            let nodes: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> = updates
                .last()
                .expect("a tree was sent")
                .nodes
                .iter()
                .map(|(id, node)| (*id, node))
                .collect();
            let rows = nodes
                .values()
                .find(|node| node.role() == accesskit::Role::List)
                .expect("the list is read");
            rows.children()
                .iter()
                .map(|id| {
                    let row = nodes[id];
                    let said: Vec<String> = row
                        .children()
                        .iter()
                        .filter_map(|child| nodes[child].value().map(str::to_owned))
                        .collect();
                    (*id, row.label().unwrap().to_owned(), said)
                })
                .collect::<Vec<_>>()
        };
        let labels = |rows: &[(accesskit::NodeId, String, Vec<String>)]| {
            rows.iter()
                .map(|(_, label, _)| label.clone())
                .collect::<Vec<_>>()
        };
        let all = (0..ITEMS).map(|at| format!("row {at}"));
        let without_the_silent: Vec<_> = all.clone().filter(|label| label != "row 3").collect();

        let at_the_top = read(cx);
        // The silent item is drawn here, and so is read as it is drawn.
        assert_eq!(labels(&at_the_top), all.clone().collect::<Vec<_>>());
        assert_eq!(at_the_top[0].2, Vec::<String>::new());
        assert_eq!(at_the_top[39].2, ["said by 39"]);

        // Laid out again in the same frame, because a row partly in view asked to be in it whole,
        // each row is written once.
        asking.set(Some(6));
        assert_eq!(labels(&read(cx)), all.collect::<Vec<_>>());
        assert_eq!(state.logical_scroll_top().offset_in_item, px(50.));

        // Scrolled, the rows put away keep their nodes; the row focus is in, out of view above,
        // stands where it stood.
        cx.update_window(window, |_, window, cx| focus[1].focus(window, cx))
            .unwrap();
        state.scroll_to(list_offset(20, 0.));
        let scrolled = read(cx);
        assert_eq!(labels(&scrolled), without_the_silent);
        let ids = |rows: &[(accesskit::NodeId, String, Vec<String>)]| {
            rows.iter()
                .filter(|(_, label, _)| label != "row 3")
                .map(|(id, ..)| *id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&scrolled), ids(&at_the_top));
        // A row out of view lies along the side of the list it would come into view from.
        let scale = f64::from(
            cx.update_window(window, |_, window, _| window.scale_factor())
                .unwrap(),
        );
        for (at, y) in [(0, 0.), (38, 650.)] {
            let along = bounds_of(scrolled[at].0);
            assert_eq!((along.y0, along.y1), (y * scale, y * scale));
            assert_eq!((along.x0, along.x1), (0., 400. * scale));
        }
        assert_eq!(scrolled[0].2, ["said by 0"]);
        assert_eq!(scrolled[1].2, Vec::<String>::new());

        // And out of view below.
        cx.update_window(window, |_, window, cx| focus[38].focus(window, cx))
            .unwrap();
        assert_eq!(labels(&read(cx)), without_the_silent);

        let ask = |at: usize, action| accesskit::ActionRequest {
            action,
            target_tree: accesskit::TreeId::ROOT,
            target_node: scrolled[at].0,
            data: None,
        };
        for (at, action) in [
            (0, accesskit::Action::ScrollIntoView),
            (35, accesskit::Action::Focus),
        ] {
            let request = ask(at, action);
            (callbacks.borrow().as_ref().unwrap().action)(request);
            cx.run_until_parked();
        }
        assert_eq!(
            *reached.borrow(),
            [
                (0, accesskit::Action::ScrollIntoView),
                (36, accesskit::Action::Focus)
            ]
        );
    }

    fn painted_item(
        index: usize,
        height: f32,
        painted: &Rc<RefCell<Vec<(usize, Pixels, Pixels)>>>,
    ) -> AnyElement {
        let painted = painted.clone();
        canvas(
            |_, _, _| {},
            move |bounds, _, _, _| {
                painted
                    .borrow_mut()
                    .push((index, bounds.top(), bounds.bottom()));
            },
        )
        .h(px(height))
        .w_full()
        .into_any()
    }

    fn item_readiness(state: &ListState, ready: bool) -> Rc<Cell<bool>> {
        let ready = Rc::new(Cell::new(ready));
        state.set_item_measurement_readiness({
            let ready = ready.clone();
            move |_, _| ready.get()
        });
        ready
    }

    fn list_offset(item_ix: usize, offset: f32) -> ListOffset {
        ListOffset {
            item_ix,
            offset_in_item: px(offset),
        }
    }

    struct TestView {
        state: ListState,
        render_item: Rc<dyn Fn(usize) -> AnyElement>,
    }

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let render_item = self.render_item.clone();
            list(self.state.clone(), move |index, _, _| render_item(index))
                .w_full()
                .h_full()
        }
    }

    struct TestListView(ListState);
    impl Render for TestListView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.0.clone(), |_, _, _| {
                div().h(px(20.)).w_full().into_any()
            })
            .w_full()
            .h_full()
        }
    }
}
