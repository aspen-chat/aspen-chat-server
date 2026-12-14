//! Community settings' Layout tab (`layoutOrder.ts`): a community's channels and categories as
//! one flat list, the top level's heading and its channels and then each category's heading and
//! its channels, and what dropping a row somewhere in it changes.

use crate::reorder::Side;
use aspen_wire::{CategoryId, ChannelId};

/// One row of the layout list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutRow {
    /// The heading of the channels in no category.
    TopLevel,
    Category(CategoryId),
    Channel {
        channel: ChannelId,
        parent_category: Option<CategoryId>,
    },
}

impl LayoutRow {
    /// The group the row heads or is in: a category, or `None` for the top level.
    fn group(self) -> Option<CategoryId> {
        match self {
            LayoutRow::TopLevel => None,
            LayoutRow::Category(category) => Some(category),
            LayoutRow::Channel {
                parent_category, ..
            } => parent_category,
        }
    }

    fn is_heading(self) -> bool {
        !matches!(self, LayoutRow::Channel { .. })
    }
}

/// What a drop changes: one group's channels, and who is in it, or the categories' order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutMove {
    Channels {
        parent_category: Option<CategoryId>,
        order: Vec<ChannelId>,
    },
    Categories(Vec<CategoryId>),
}

/// The list: the top level first, then each category with its channels.
pub fn layout_rows(
    top_level: &[ChannelId],
    categories: &[(CategoryId, Vec<ChannelId>)],
) -> Vec<LayoutRow> {
    let channel = |parent_category| {
        move |&channel: &ChannelId| LayoutRow::Channel {
            channel,
            parent_category,
        }
    };
    std::iter::once(LayoutRow::TopLevel)
        .chain(top_level.iter().map(channel(None)))
        .chain(categories.iter().flat_map(|(category, channels)| {
            std::iter::once(LayoutRow::Category(*category))
                .chain(channels.iter().map(channel(Some(*category))))
        }))
        .collect()
}

/// Where a drop between rows falls among `rows`, which no longer hold what is dragged: the index
/// of the row it lands before, `rows.len()` for the end, or `None` when the target is not among
/// them.
fn gap_at(rows: &[LayoutRow], target: LayoutRow, side: Side) -> Option<usize> {
    let at = rows.iter().position(|row| *row == target)?;
    match side {
        Side::Before => Some(at),
        Side::After => Some(at + 1),
        Side::On => None,
    }
}

/// What dropping `dragged` at `side` of `target` changes, or `None` when the drop means nothing there or
/// would leave everything where it is.
///
/// A channel dropped between two rows joins the group of the row above the gap, right after
/// that row: first in the group under a heading, and so last in the group above when dropped
/// just over a category's heading. Dropped on a heading it goes to the end of that group.
///
/// A category moves with its channels, and only to where a category can stand: just over
/// another category's heading, or at the end of the list.
pub fn plan_move(
    rows: &[LayoutRow],
    dragged: LayoutRow,
    target: LayoutRow,
    side: Side,
) -> Option<LayoutMove> {
    if !rows.contains(&dragged) {
        return None;
    }
    match dragged {
        LayoutRow::TopLevel => None,
        LayoutRow::Channel {
            channel,
            parent_category,
        } => plan_channel_move(rows, dragged, channel, parent_category, target, side),
        LayoutRow::Category(category) => {
            let rest: Vec<LayoutRow> = rows
                .iter()
                .copied()
                .filter(|row| *row == LayoutRow::TopLevel || row.group() != Some(category))
                .collect();
            let gap = gap_at(&rest, target, side)?;
            if gap < rest.len() && !matches!(rest[gap], LayoutRow::Category(_)) {
                return None;
            }
            let categories_in = |rows: &[LayoutRow]| -> Vec<CategoryId> {
                rows.iter()
                    .filter_map(|row| match row {
                        LayoutRow::Category(category) => Some(*category),
                        _ => None,
                    })
                    .collect()
            };
            let mut order = categories_in(&rest[..gap]);
            order.push(category);
            order.extend(categories_in(&rest[gap..]));
            (order != categories_in(rows)).then_some(LayoutMove::Categories(order))
        }
    }
}

fn plan_channel_move(
    rows: &[LayoutRow],
    dragged: LayoutRow,
    channel: ChannelId,
    from: Option<CategoryId>,
    target: LayoutRow,
    side: Side,
) -> Option<LayoutMove> {
    let channels_of = |rows: &[LayoutRow], group: Option<CategoryId>| -> Vec<ChannelId> {
        rows.iter()
            .filter_map(|row| match row {
                LayoutRow::Channel {
                    channel,
                    parent_category,
                } if *parent_category == group => Some(*channel),
                _ => None,
            })
            .collect()
    };
    let rest: Vec<LayoutRow> = rows.iter().copied().filter(|row| *row != dragged).collect();
    let (parent_category, order) = match side {
        Side::On => {
            if !target.is_heading() || !rest.contains(&target) {
                return None;
            }
            let group = target.group();
            let mut order = channels_of(&rest, group);
            order.push(channel);
            (group, order)
        }
        Side::Before | Side::After => {
            let gap = gap_at(&rest, target, side)?;
            let above = *rest.get(gap.checked_sub(1)?)?;
            let group = above.group();
            let mut order = channels_of(&rest, group);
            let cut = match above {
                LayoutRow::Channel { channel, .. } => order
                    .iter()
                    .position(|c| *c == channel)
                    .map_or(0, |at| at + 1),
                LayoutRow::TopLevel | LayoutRow::Category(_) => 0,
            };
            order.insert(cut, channel);
            (group, order)
        }
    };
    if parent_category == from && order == channels_of(rows, from) {
        return None;
    }
    Some(LayoutMove::Channels {
        parent_category,
        order,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn category(name: &str) -> CategoryId {
        CategoryId(uuid::Uuid::from_u128(u128::from(name.as_bytes()[0])))
    }

    fn channel(name: &str) -> ChannelId {
        ChannelId(uuid::Uuid::from_u128(
            u128::from(name.as_bytes()[0]) << 8 | u128::from(name.as_bytes()[1]),
        ))
    }

    /// Two top-level channels, then category A with two, B with none, and C with one:
    /// `top-level t1 t2 A a1 a2 B C c1`.
    fn rows() -> Vec<LayoutRow> {
        layout_rows(
            &[channel("t1"), channel("t2")],
            &[
                (category("A"), vec![channel("a1"), channel("a2")]),
                (category("B"), vec![]),
                (category("C"), vec![channel("c1")]),
            ],
        )
    }

    /// The row a test names: the top level, a category by its letter, or a channel.
    fn row(name: &str) -> LayoutRow {
        if name == "top-level" {
            return LayoutRow::TopLevel;
        }
        if name.len() == 1 {
            return LayoutRow::Category(category(name));
        }
        *rows()
            .iter()
            .find(|row| matches!(row, LayoutRow::Channel { channel: c, .. } if *c == channel(name)))
            .unwrap()
    }

    fn before(name: &str) -> (LayoutRow, Side) {
        (row(name), Side::Before)
    }

    fn after(name: &str) -> (LayoutRow, Side) {
        (row(name), Side::After)
    }

    fn on(name: &str) -> (LayoutRow, Side) {
        (row(name), Side::On)
    }

    fn plan(dragged: &str, (target, side): (LayoutRow, Side)) -> Option<LayoutMove> {
        plan_move(&rows(), row(dragged), target, side)
    }

    fn channels(group: Option<&str>, order: &[&str]) -> Option<LayoutMove> {
        Some(LayoutMove::Channels {
            parent_category: group.map(category),
            order: order.iter().map(|name| channel(name)).collect(),
        })
    }

    fn categories(order: &[&str]) -> Option<LayoutMove> {
        Some(LayoutMove::Categories(
            order.iter().map(|name| category(name)).collect(),
        ))
    }

    #[test]
    fn the_top_level_comes_first_then_each_category_with_its_channels() {
        let names = ["top-level", "t1", "t2", "A", "a1", "a2", "B", "C", "c1"];
        assert_eq!(rows(), names.map(row).to_vec());
    }

    #[test]
    fn a_channel_reorders_within_its_group() {
        assert_eq!(plan("a2", before("a1")), channels(Some("A"), &["a2", "a1"]));
        assert_eq!(plan("t1", after("t2")), channels(None, &["t2", "t1"]));
    }

    #[test]
    fn a_channel_moves_into_another_category_where_dropped() {
        assert_eq!(
            plan("t1", after("a1")),
            channels(Some("A"), &["a1", "t1", "a2"])
        );
        assert_eq!(
            plan("c1", before("a1")),
            channels(Some("A"), &["c1", "a1", "a2"])
        );
    }

    #[test]
    fn a_channel_under_a_heading_goes_first_in_its_group() {
        assert_eq!(plan("a2", after("A")), channels(Some("A"), &["a2", "a1"]));
        assert_eq!(plan("t1", after("B")), channels(Some("B"), &["t1"]));
        assert_eq!(
            plan("a1", after("top-level")),
            channels(None, &["a1", "t1", "t2"])
        );
    }

    #[test]
    fn a_channel_just_over_a_heading_goes_last_in_the_group_above() {
        assert_eq!(plan("c1", before("A")), channels(None, &["t1", "t2", "c1"]));
        assert_eq!(
            plan("t1", before("B")),
            channels(Some("A"), &["a1", "a2", "t1"])
        );
        // B is empty, so the gap over C's heading is still B's.
        assert_eq!(plan("t1", before("C")), channels(Some("B"), &["t1"]));
    }

    #[test]
    fn a_channel_on_a_heading_goes_to_the_end_of_its_group() {
        assert_eq!(
            plan("t1", on("A")),
            channels(Some("A"), &["a1", "a2", "t1"])
        );
        assert_eq!(
            plan("a1", on("top-level")),
            channels(None, &["t1", "t2", "a1"])
        );
        assert_eq!(plan("a1", on("A")), channels(Some("A"), &["a2", "a1"]));
    }

    #[test]
    fn a_channel_drop_that_changes_nothing_or_lands_nowhere_is_refused() {
        assert_eq!(plan("a1", after("A")), None);
        assert_eq!(plan("a1", before("a2")), None);
        assert_eq!(plan("a1", after("a1")), None);
        assert_eq!(plan("a2", on("A")), None);
        assert_eq!(plan("a1", on("a2")), None);
        assert_eq!(plan("a1", before("top-level")), None);
    }

    #[test]
    fn a_category_moves_with_its_channels_to_just_over_another_heading() {
        assert_eq!(plan("C", before("A")), categories(&["C", "A", "B"]));
        assert_eq!(plan("A", before("C")), categories(&["B", "A", "C"]));
    }

    #[test]
    fn the_gap_under_a_groups_last_row_is_the_place_over_the_next_heading() {
        assert_eq!(plan("C", after("t2")), categories(&["C", "A", "B"]));
        assert_eq!(plan("C", after("a2")), categories(&["A", "C", "B"]));
        assert_eq!(plan("A", after("B")), categories(&["B", "A", "C"]));
    }

    #[test]
    fn a_category_moves_to_the_end_of_the_list() {
        assert_eq!(plan("A", after("c1")), categories(&["B", "C", "A"]));
    }

    #[test]
    fn a_category_is_refused_inside_a_group_on_a_row_and_where_it_stands() {
        for (dragged, target) in [
            ("C", after("t1")),
            ("C", after("A")),
            ("C", before("a2")),
            ("C", on("A")),
            ("C", before("top-level")),
            ("A", before("a2")),
            ("A", before("B")),
            ("C", after("c1")),
            ("B", before("C")),
        ] {
            assert_eq!(plan(dragged, target), None, "{dragged} at {target:?}");
        }
    }

    #[test]
    fn the_top_levels_heading_never_moves() {
        assert_eq!(plan("top-level", after("c1")), None);
    }
}
