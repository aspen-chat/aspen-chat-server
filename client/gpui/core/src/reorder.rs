//! What a drop in a reorderable list does to its order: the TypeScript client's `reorder.ts`,
//! held to it by `spec/reorder_vectors.json`. The rail's drops, which can also make and fill
//! folders, are `rail::move_in_rail`.

use serde::Deserialize;

/// Which side of the item it is dropped by a dragged item lands; a drop on an item lands after
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Before,
    After,
    On,
}

/// Which way a keyboard move takes a row: one place toward the start of its list, or toward the
/// end. The keyboard's alternative to dragging, where a pointer drop names a [`Side`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
}

/// The order of `ids` after moving `moved` to `side` of `target`. The moved items keep their
/// relative order and land together; a drop by one of them, or by an item `ids` lacks, leaves
/// the order alone.
pub fn reorder<T: PartialEq + Clone>(ids: &[T], moved: &[T], target: &T, side: Side) -> Vec<T> {
    if moved.contains(target) {
        return ids.to_vec();
    }
    let (picked, rest): (Vec<T>, Vec<T>) = ids.iter().cloned().partition(|id| moved.contains(id));
    let Some(at) = rest.iter().position(|id| id == target) else {
        return ids.to_vec();
    };
    splice(rest, picked, at, side)
}

/// The order of `ids` after bringing `arriving`, items from another list, to `side` of
/// `target`, together and in the order given; by an item `ids` lacks they go at the end.
pub fn insert<T: PartialEq + Clone>(ids: &[T], arriving: &[T], target: &T, side: Side) -> Vec<T> {
    let rest: Vec<T> = ids
        .iter()
        .filter(|id| !arriving.contains(id))
        .cloned()
        .collect();
    match rest.iter().position(|id| id == target) {
        Some(at) => splice(rest, arriving.to_vec(), at, side),
        None => rest.into_iter().chain(arriving.iter().cloned()).collect(),
    }
}

fn splice<T>(mut rest: Vec<T>, landing: Vec<T>, at: usize, side: Side) -> Vec<T> {
    let cut = match side {
        Side::Before => at,
        Side::After | Side::On => at + 1,
    };
    let after = rest.split_off(cut);
    rest.extend(landing);
    rest.extend(after);
    rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Vectors {
        reorder: Vec<Reorder>,
        insert: Vec<Insert>,
    }

    #[derive(Deserialize)]
    struct Reorder {
        ids: Vec<String>,
        moved: Vec<String>,
        key: String,
        position: Side,
        order: Vec<String>,
    }

    #[derive(Deserialize)]
    struct Insert {
        ids: Vec<String>,
        arriving: Vec<String>,
        key: String,
        position: Side,
        order: Vec<String>,
    }

    #[test]
    fn drops_reorder_as_the_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/reorder_vectors.json")).unwrap();
        for case in vectors.reorder {
            assert_eq!(
                reorder(&case.ids, &case.moved, &case.key, case.position),
                case.order,
                "{:?} moved {:?} {:?} {}",
                case.ids,
                case.moved,
                case.position,
                case.key
            );
        }
        for case in vectors.insert {
            assert_eq!(
                insert(&case.ids, &case.arriving, &case.key, case.position),
                case.order,
                "{:?} brought {:?} {:?} {}",
                case.ids,
                case.arriving,
                case.position,
                case.key
            );
        }
    }
}
