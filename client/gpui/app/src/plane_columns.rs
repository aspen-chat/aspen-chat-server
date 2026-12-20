//! Planes flowing down balanced columns, as the TypeScript client's `PlaneColumns`
//! (`client/docs/architecture/modals.md`, Planes): three where there is room for three readable
//! ones, two where there is room for two, and one where there is not. Their container's width
//! decides, not the window's, so a dialog on a narrow window gets one column.
//!
//! Several columns are a wrapping flex column whose height is the best balance of the planes'
//! measured heights, so the first ones fill the first column, the next the second, and so on, in
//! order, and no plane is split. The planes stay children of one element, so none loses what it
//! holds when the balance moves it to another column. What a frame measures (the container's
//! width and each plane's height) lays out the next, as the web client's `ResizeObserver` does.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The container width, in rems, from which planes stand in two columns (Tailwind's `@2xl`).
const TWO_COLUMNS_REM: f32 = 42.;
/// The container width, in rems, from which planes stand in three columns (Tailwind's `@5xl`).
const THREE_COLUMNS_REM: f32 = 64.;
/// The space between planes, down a column and between columns, in rems (`gap-4`).
const GAP_REM: f32 = 1.;

/// What the last frame measured of a set of planes, kept by the view that draws them.
#[derive(Clone, Default)]
pub struct PlaneColumns(Rc<RefCell<Measured>>);

#[derive(Default, PartialEq)]
struct Measured {
    width: Pixels,
    heights: Vec<Pixels>,
}

/// How many columns planes stand in within a container `width` wide.
pub fn columns_for(width: Pixels, rem: Pixels) -> usize {
    if width >= rem * THREE_COLUMNS_REM {
        3
    } else if width >= rem * TWO_COLUMNS_REM {
        2
    } else {
        1
    }
}

/// The shortest height of `columns` columns holding `heights` in order, each column a run of
/// consecutive planes `gap` apart: the tallest column of the best split. A wrapping flex column of
/// this height fills each column greedily, which never needs more columns than the best split.
pub fn balanced_height(heights: &[f32], columns: usize, gap: f32) -> f32 {
    // `starts[i]`: the planes before the `i`th, summed.
    let starts: Vec<f32> = std::iter::once(0.)
        .chain(heights.iter().scan(0., |sum, height| {
            *sum += height;
            Some(*sum)
        }))
        .collect();
    // The height of a column holding planes `from` up to, not including, `to`.
    let column = |from: usize, to: usize| {
        starts[to] - starts[from] + gap * to.saturating_sub(from).saturating_sub(1) as f32
    };
    // `best[to]`: the shortest tallest column holding the first `to` planes in the columns so far.
    let mut best: Vec<f32> = (0..starts.len()).map(|to| column(0, to)).collect();
    for _ in 2..=columns {
        best = (0..starts.len())
            .map(|to| {
                (0..to).fold(best[to], |shortest, from| {
                    shortest.min(best[from].max(column(from, to)))
                })
            })
            .collect();
    }
    best.last().copied().unwrap_or(0.)
}

/// Has the window drawn once more after the frame being drawn, within which a refresh is dropped.
fn draw_again(window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, _| window.refresh());
}

impl PlaneColumns {
    /// `planes`, in order, in as many balanced columns as the container's width holds.
    pub fn draw(&self, id: impl Into<ElementId>, planes: Vec<AnyElement>, window: &Window) -> Div {
        let rem = window.rem_size();
        let gap = rem * GAP_REM;
        let (width, heights) = {
            let measured = self.0.borrow();
            (measured.width, measured.heights.clone())
        };
        let columns = columns_for(width, rem);
        let count = planes.len();
        // Laid out in columns once each plane has been measured at the width it takes there.
        let height = (columns > 1 && heights.len() == count).then(|| {
            let heights: Vec<f32> = heights.iter().copied().map(f32::from).collect();
            // A pixel spare, so a plane measured at a fraction of one still fits its column.
            px(balanced_height(&heights, columns, f32::from(gap)).ceil() + 1.)
        });
        let each = (width - gap * (columns as f32 - 1.)) / columns as f32;
        let measure_width = {
            let measured = self.0.clone();
            move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                let mut measured = measured.borrow_mut();
                if (measured.width - bounds.size.width).abs() > px(0.5) {
                    measured.width = bounds.size.width;
                    draw_again(window, cx);
                }
            }
        };
        let measure_heights = {
            let measured = self.0.clone();
            move |bounds: Vec<Bounds<Pixels>>, window: &mut Window, cx: &mut App| {
                let heights: Vec<Pixels> = bounds.iter().map(|plane| plane.size.height).collect();
                let mut measured = measured.borrow_mut();
                let moved = heights.len() != measured.heights.len()
                    || heights
                        .iter()
                        .zip(&measured.heights)
                        .any(|(now, then)| (*now - *then).abs() > px(0.5));
                if moved {
                    measured.heights = heights;
                    draw_again(window, cx);
                }
            }
        };
        div()
            .relative()
            .w_full()
            .child(
                canvas(
                    move |bounds, window, cx| measure_width(bounds, window, cx),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .on_children_prepainted(measure_heights)
                    .id(id)
                    .flex()
                    .flex_col()
                    .gap(gap)
                    .when_some(height, |columns, height| {
                        columns.flex_wrap().content_start().h(height)
                    })
                    .children(planes.into_iter().enumerate().map(|(at, plane)| {
                        div()
                            .id(SharedString::from(format!("plane-{at}")))
                            .flex_shrink_0()
                            .when(height.is_some(), |plane| plane.w(each))
                            .child(plane)
                            .test_support()
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{PlaneColumns, balanced_height, columns_for};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, div,
        point, px,
    };

    #[test]
    fn the_container_s_width_decides_the_columns() {
        let rem = px(16.);
        assert_eq!(columns_for(px(0.), rem), 1);
        assert_eq!(columns_for(px(671.), rem), 1);
        assert_eq!(columns_for(px(672.), rem), 2);
        assert_eq!(columns_for(px(1023.), rem), 2);
        assert_eq!(columns_for(px(1024.), rem), 3);
        // Larger text makes a rem larger, and readable columns wider.
        assert_eq!(columns_for(px(1024.), px(20.)), 2);
    }

    /// Three planes in a container wide enough for two columns.
    struct Planes(PlaneColumns);

    impl Render for Planes {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let planes = (0..3).map(|_| div().h(px(100.)).into_any_element());
            div()
                .w(px(800.))
                .child(self.0.draw("planes", planes.collect(), window))
        }
    }

    /// What one frame measures is laid out by the next with nothing else asking for it.
    #[gpui_kit::test]
    fn planes_reach_their_columns_by_themselves(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Planes(PlaneColumns::default()));
        cx.run_until_parked();
        let last = cx.update(|window, _| window.find("plane-2").bounds());
        assert_eq!(last.origin, point(px(408.), px(0.)));
    }

    #[test]
    fn the_balance_is_the_tallest_column_of_the_best_split() {
        // One column holds everything, the gaps between included.
        assert_eq!(balanced_height(&[100., 50., 30.], 1, 10.), 200.);
        // Two: [100] and [50, 30], the second 50 + 10 + 30 = 90 tall.
        assert_eq!(balanced_height(&[100., 50., 30.], 2, 10.), 100.);
        // In order: the tall last plane stands alone, the three before it together.
        assert_eq!(balanced_height(&[20., 20., 20., 200.], 2, 10.), 200.);
        assert_eq!(
            balanced_height(&[60., 60., 60., 60., 60., 60.], 3, 0.),
            120.
        );
        // More columns than planes leave some empty.
        assert_eq!(balanced_height(&[40., 70.], 3, 10.), 70.);
        assert_eq!(balanced_height(&[], 3, 10.), 0.);
    }
}
