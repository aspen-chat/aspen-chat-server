//! The community rail's arrangement: the order the user gave it and the folders they gathered
//! communities into (the `rail.order` and `rail.folders` account preferences), and what a drop on
//! it means. The TypeScript client's `railOrder.ts`; `spec/rail_order_vectors.json` holds the two
//! to the same answers.

use crate::preferences::{FolderColor, RailFolder};
use crate::reorder::{Side, Step};
use serde::Deserialize;

/// What a rail key names a folder with, ahead of its id; no community's key can begin so.
const FOLDER_PREFIX: &str = "folder:";

/// A community's key in the rail order: its id on the user's home deployment, `domain/id` on
/// another.
pub fn rail_key(domain: Option<&str>, community: &str) -> String {
    match domain {
        None => community.to_owned(),
        Some(domain) => format!("{domain}/{community}"),
    }
}

/// A folder's key in the rail order.
pub fn folder_key(id: &str) -> String {
    format!("{FOLDER_PREFIX}{id}")
}

/// The folder a rail key names, or `None` when it names a community.
pub fn folder_id_of(key: &str) -> Option<&str> {
    key.strip_prefix(FOLDER_PREFIX)
}

/// Something the rail shows a community for.
pub trait RailEntry {
    fn rail_key(&self) -> String;
}

/// How the user arranged the rail: its top-level order and its folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RailLayout {
    pub order: Vec<String>,
    pub folders: Vec<RailFolder>,
}

/// One thing standing in the rail: a community, or a folder of them.
#[derive(Debug)]
pub enum RailUnit<'a, T> {
    Community(&'a T),
    Folder {
        folder: RailFolder,
        entries: Vec<&'a T>,
    },
}

/// The rail in the user's arrangement: what `order` names as it names it, a folder standing
/// where its key does with its communities inside it, then the folders it does not name, then
/// the rest of `entries` as they come, so a community joined since shows at the end. A
/// community two folders claim is in the first; a folder holding none of `entries` is not
/// shown.
pub fn arrange<'a, T: RailEntry>(entries: &'a [T], layout: &RailLayout) -> Vec<RailUnit<'a, T>> {
    let keyed: Vec<(String, &'a T)> = entries
        .iter()
        .map(|entry| (entry.rail_key(), entry))
        .collect();
    let find = |key: &str| {
        keyed
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, entry)| *entry)
    };
    let mut placed: Vec<String> = Vec::new();
    // Each community is claimed by the first folder that names it.
    let mut members: Vec<(String, Vec<&'a T>)> = Vec::new();
    for folder in &layout.folders {
        let mut inside = Vec::new();
        for key in &folder.members {
            if let Some(entry) = find(key)
                && !placed.contains(key)
            {
                placed.push(key.clone());
                inside.push(entry);
            }
        }
        members.push((folder.id.clone(), inside));
    }
    let mut units = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    let mut add_folder = |folder: &RailFolder, units: &mut Vec<RailUnit<'a, T>>| {
        let inside = members
            .iter()
            .find(|(id, _)| *id == folder.id)
            .map(|(_, inside)| inside.clone())
            .unwrap_or_default();
        if !inside.is_empty() && !shown.contains(&folder.id) {
            shown.push(folder.id.clone());
            units.push(RailUnit::Folder {
                folder: folder.clone(),
                entries: inside,
            });
        }
    };
    for key in &layout.order {
        if let Some(id) = folder_id_of(key) {
            if let Some(folder) = layout.folders.iter().find(|folder| folder.id == id) {
                add_folder(folder, &mut units);
            }
            continue;
        }
        if let Some(entry) = find(key)
            && !placed.contains(key)
        {
            placed.push(key.clone());
            units.push(RailUnit::Community(entry));
        }
    }
    for folder in &layout.folders {
        add_folder(folder, &mut units);
    }
    for (key, entry) in &keyed {
        if !placed.contains(key) {
            units.push(RailUnit::Community(*entry));
        }
    }
    units
}

/// Every community's key in rail order, folders opened in place: each deployment's share of
/// it is what that deployment keeps as the order of the user's memberships.
pub fn sequence<T: RailEntry>(units: &[RailUnit<'_, T>]) -> Vec<String> {
    units
        .iter()
        .flat_map(|unit| match unit {
            RailUnit::Community(entry) => vec![entry.rail_key()],
            RailUnit::Folder { entries, .. } => {
                entries.iter().map(|entry| entry.rail_key()).collect()
            }
        })
        .collect()
}

/// The rail as keys, which a drop rearranges.
#[derive(Clone)]
enum Unit {
    Community(String),
    Folder {
        folder: RailFolder,
        members: Vec<String>,
    },
}

impl Unit {
    fn key(&self) -> String {
        match self {
            Unit::Community(key) => key.clone(),
            Unit::Folder { folder, .. } => folder_key(&folder.id),
        }
    }

    /// A folder's communities; never asked of a community.
    fn members(&mut self) -> &mut Vec<String> {
        match self {
            Unit::Folder { members, .. } => members,
            Unit::Community(key) => unreachable!("{key} is a community, not a folder"),
        }
    }
}

fn model<T: RailEntry>(units: &[RailUnit<'_, T>]) -> Vec<Unit> {
    units
        .iter()
        .map(|unit| match unit {
            RailUnit::Community(entry) => Unit::Community(entry.rail_key()),
            RailUnit::Folder { folder, entries } => Unit::Folder {
                folder: folder.clone(),
                members: entries.iter().map(|entry| entry.rail_key()).collect(),
            },
        })
        .collect()
}

/// The arrangement after dropping the row keyed `dragged` at `position` by the row keyed `key`,
/// or `None` when that drop means nothing. The rail is one list in which an open folder's
/// communities follow it:
///
/// - a community dropped on another makes a folder of the two where the other stood, and one
///   dropped on a folder or on one of its communities joins it;
/// - a community dropped before or after one of an open folder's communities goes into the
///   folder there, except after its last, which takes it out to stand after the folder; just
///   after an open folder's own row is its first place;
/// - a folder moves whole, and stands before or after the folder or community it is dropped by,
///   or by the folder that community is in; it cannot go on anything;
/// - a folder left with one community goes, that community standing where it stood.
///
/// `new_id` names a folder the drop makes.
pub fn move_in_rail<T: RailEntry>(
    units: &[RailUnit<'_, T>],
    dragged: &str,
    key: &str,
    position: Side,
    new_id: impl FnOnce() -> String,
) -> Option<RailLayout> {
    if dragged == key {
        return None;
    }
    let mut model = model(units);
    let top_index = |model: &[Unit], key: &str| model.iter().position(|unit| unit.key() == key);
    let containing = |model: &[Unit], key: &str| {
        model.iter().position(|unit| match unit {
            Unit::Folder { members, .. } => members.iter().any(|member| member == key),
            Unit::Community(_) => false,
        })
    };

    if folder_id_of(dragged).is_some() {
        if position == Side::On {
            return None;
        }
        let from = top_index(&model, dragged)?;
        let moving = model.remove(from);
        let (target, position) = match containing(&model, key) {
            // Dropped among a folder's own communities, it stands after that folder.
            Some(host) => (model[host].key(), Side::After),
            None => (key.to_owned(), position),
        };
        let at = top_index(&model, &target)?;
        let at = if position == Side::Before { at } else { at + 1 };
        model.insert(at, moving);
        return Some(layout_of(&model));
    }

    // Take the community out of wherever it is.
    match containing(&model, dragged) {
        Some(source) => {
            if let Unit::Folder { members, .. } = &mut model[source] {
                members.retain(|member| member != dragged);
            }
        }
        None => {
            let from = top_index(&model, dragged)?;
            model.remove(from);
        }
    }

    let dragged = dragged.to_owned();
    if folder_id_of(key).is_some() {
        let at = top_index(&model, key)?;
        let open = match &model[at] {
            Unit::Folder { folder, .. } => folder.open,
            Unit::Community(_) => return None,
        };
        match (position, open) {
            (Side::On, _) => model[at].members().push(dragged),
            (Side::After, true) => model[at].members().insert(0, dragged),
            (Side::Before, _) => model.insert(at, Unit::Community(dragged)),
            (Side::After, false) => model.insert(at + 1, Unit::Community(dragged)),
        }
    } else if let Some(host) = containing(&model, key) {
        let at = model[host].key();
        let members = model[host].members();
        let index = members
            .iter()
            .position(|member| member == key)
            .expect("the folder holds the key it was found by");
        match position {
            Side::On => members.insert(index + 1, dragged),
            Side::Before => members.insert(index, dragged),
            Side::After if index + 1 < members.len() => {
                members.insert(index + 1, dragged);
            }
            Side::After => {
                let at = top_index(&model, &at)?;
                model.insert(at + 1, Unit::Community(dragged));
            }
        }
    } else {
        let at = top_index(&model, key)?;
        match position {
            Side::On => {
                model[at] = Unit::Folder {
                    folder: RailFolder {
                        id: new_id(),
                        name: String::new(),
                        color: FolderColor::Accent,
                        open: false,
                        members: Vec::new(),
                    },
                    members: vec![key.to_owned(), dragged],
                };
            }
            Side::Before => model.insert(at, Unit::Community(dragged)),
            Side::After => model.insert(at + 1, Unit::Community(dragged)),
        }
    }
    Some(layout_of(&dissolve_singles(model)))
}

/// What a folder's menu or its row changes of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct FolderChange {
    pub name: Option<String>,
    pub color: Option<FolderColor>,
    pub open: Option<bool>,
}

/// The arrangement with one folder changed by `change`.
pub fn update_folder<T: RailEntry>(
    units: &[RailUnit<'_, T>],
    id: &str,
    change: &FolderChange,
) -> RailLayout {
    let mut model = model(units);
    for unit in &mut model {
        if let Unit::Folder { folder, .. } = unit
            && folder.id == id
        {
            if let Some(name) = &change.name {
                folder.name = name.clone();
            }
            if let Some(color) = change.color {
                folder.color = color;
            }
            if let Some(open) = change.open {
                folder.open = open;
            }
        }
    }
    layout_of(&model)
}

/// The arrangement with a folder undone, its communities standing where it stood.
pub fn ungroup_folder<T: RailEntry>(units: &[RailUnit<'_, T>], id: &str) -> RailLayout {
    let model: Vec<Unit> = model(units)
        .into_iter()
        .flat_map(|unit| match unit {
            Unit::Folder { folder, members } if folder.id == id => {
                members.into_iter().map(Unit::Community).collect()
            }
            unit => vec![unit],
        })
        .collect();
    layout_of(&model)
}

/// The arrangement after moving the row keyed `key` one row up or down from the keyboard, or
/// `None` where it can go no further. The rail is one list in which an open folder's communities
/// follow its row, and a step crosses one row of it:
///
/// - a folder trades places with the folder or community beside it, carrying its communities;
/// - a community among an open folder's trades places with the one beside it, and from the
///   folder's first or last place steps out, to stand before or after the folder;
/// - a community beside an open folder steps into it, as its last community from below and its
///   first from above; beside a closed folder it steps past it, as a drop beside one does;
/// - a folder left with one community goes, as [`move_in_rail`] has it.
///
/// Gathering communities into a new folder is left to dropping one on another.
pub fn step_in_rail<T: RailEntry>(
    units: &[RailUnit<'_, T>],
    key: &str,
    step: Step,
) -> Option<RailLayout> {
    let mut model = model(units);
    let top = model.iter().position(|unit| unit.key() == key);
    if folder_id_of(key).is_some() {
        let at = top?;
        let to = match step {
            Step::Up => at.checked_sub(1)?,
            Step::Down => Some(at + 1).filter(|to| *to < model.len())?,
        };
        model.swap(at, to);
        return Some(layout_of(&model));
    }
    let moving = Unit::Community(key.to_owned());
    match top {
        Some(at) => {
            let to = match step {
                Step::Up => at.checked_sub(1)?,
                Step::Down => Some(at + 1).filter(|to| *to < model.len())?,
            };
            match &mut model[to] {
                Unit::Folder { folder, members } if folder.open => {
                    match step {
                        Step::Up => members.push(key.to_owned()),
                        Step::Down => members.insert(0, key.to_owned()),
                    }
                    model.remove(at);
                }
                _ => model.swap(at, to),
            }
        }
        None => {
            let host = model.iter().position(|unit| match unit {
                Unit::Folder { members, .. } => members.iter().any(|member| member == key),
                Unit::Community(_) => false,
            })?;
            let members = model[host].members();
            let index = members
                .iter()
                .position(|member| member == key)
                .expect("the folder holds the key it was found by");
            match step {
                Step::Up if index > 0 => members.swap(index, index - 1),
                Step::Down if index + 1 < members.len() => members.swap(index, index + 1),
                Step::Up => {
                    members.remove(index);
                    model.insert(host, moving);
                }
                Step::Down => {
                    members.remove(index);
                    model.insert(host + 1, moving);
                }
            }
        }
    }
    Some(layout_of(&dissolve_singles(model)))
}

/// Folders of one community or none give way to what they hold.
fn dissolve_singles(model: Vec<Unit>) -> Vec<Unit> {
    model
        .into_iter()
        .flat_map(|unit| match unit {
            Unit::Folder { members, .. } if members.len() < 2 => {
                members.into_iter().map(Unit::Community).collect()
            }
            unit => vec![unit],
        })
        .collect()
}

fn layout_of(model: &[Unit]) -> RailLayout {
    RailLayout {
        order: model.iter().map(Unit::key).collect(),
        folders: model
            .iter()
            .filter_map(|unit| match unit {
                Unit::Folder { folder, members } => Some(RailFolder {
                    members: members.clone(),
                    ..folder.clone()
                }),
                Unit::Community(_) => None,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Place {
        domain: Option<String>,
        community_id: String,
    }

    impl RailEntry for Place {
        fn rail_key(&self) -> String {
            rail_key(self.domain.as_deref(), &self.community_id)
        }
    }

    fn five_at_home() -> Vec<Place> {
        ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(|id| Place {
                domain: None,
                community_id: id.to_owned(),
            })
            .collect()
    }

    /// The rail as the vectors picture it: communities by key, a folder as `[a b]`, open as
    /// `[a b]+`.
    fn shape(units: &[RailUnit<'_, Place>]) -> String {
        units
            .iter()
            .map(|unit| match unit {
                RailUnit::Community(entry) => entry.rail_key(),
                RailUnit::Folder { folder, entries } => format!(
                    "[{}]{}",
                    entries
                        .iter()
                        .map(|entry| entry.rail_key())
                        .collect::<Vec<_>>()
                        .join(" "),
                    if folder.open { "+" } else { "" }
                ),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../spec/rail_order_vectors.json")).unwrap()
    }

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }

    fn folders(value: &Value) -> Vec<RailFolder> {
        let folders = (crate::preferences::RAIL_FOLDERS.parse)(value).unwrap();
        assert_eq!(
            folders.len(),
            value.as_array().unwrap().len(),
            "every folder in the vectors reads"
        );
        folders
    }

    fn layout(value: &Value) -> RailLayout {
        RailLayout {
            order: read(&value["order"]),
            folders: folders(&value["folders"]),
        }
    }

    #[test]
    fn rail_keys_are_as_the_vectors_say() {
        let vectors = vectors();
        for case in vectors["keys"].as_array().unwrap() {
            let place: Place = read(&case["place"]);
            assert_eq!(place.rail_key(), case["key"]);
        }
        for case in vectors["folderKeys"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            assert_eq!(folder_key(id), case["key"]);
            assert_eq!(folder_id_of(&folder_key(id)), Some(id));
        }
        assert_eq!(folder_id_of("a"), None);
    }

    #[test]
    fn the_rail_is_arranged_as_the_vectors_say() {
        for case in vectors()["arrange"].as_array().unwrap() {
            let name = &case["name"];
            let places: Vec<Place> = match case.get("places") {
                Some(places) => read(places),
                None => five_at_home(),
            };
            let units = arrange(&places, &layout(&case["layout"]));
            assert_eq!(shape(&units), case["shape"], "{name}");
            if let Some(expected) = case.get("sequence") {
                assert_eq!(sequence(&units), read::<Vec<String>>(expected), "{name}");
            }
        }
    }

    #[test]
    fn drops_mean_what_the_vectors_say() {
        let places = five_at_home();
        for case in vectors()["move"].as_array().unwrap() {
            let name = &case["name"];
            let moved = move_in_rail(
                &arrange(&places, &layout(&case["layout"])),
                case["dragged"].as_str().unwrap(),
                case["key"].as_str().unwrap(),
                read(&case["position"]),
                || "new".to_owned(),
            );
            let shown = moved.as_ref().map(|moved| shape(&arrange(&places, moved)));
            assert_eq!(shown.as_deref(), case["shape"].as_str(), "{name}");
            if let Some(expected) = case.get("folders") {
                assert_eq!(moved.unwrap().folders, folders(expected), "{name}");
            }
        }
    }

    /// The rail as `shape` writes it after stepping `key` from the arrangement `order` with
    /// `folders`, each `(id, open, members)`; `None` where the step goes nowhere.
    fn stepped(
        order: &[&str],
        folders: &[(&str, bool, &[&str])],
        key: &str,
        step: Step,
    ) -> Option<String> {
        let places = five_at_home();
        let layout = RailLayout {
            order: order.iter().map(|key| (*key).to_owned()).collect(),
            folders: folders
                .iter()
                .map(|(id, open, members)| RailFolder {
                    id: (*id).to_owned(),
                    name: String::new(),
                    color: FolderColor::Accent,
                    open: *open,
                    members: members.iter().map(|key| (*key).to_owned()).collect(),
                })
                .collect(),
        };
        let moved = step_in_rail(&arrange(&places, &layout), key, step)?;
        Some(shape(&arrange(&places, &moved)))
    }

    #[test]
    fn a_step_crosses_one_row() {
        let flat = ["a", "b", "c", "d", "e"];
        assert_eq!(
            stepped(&flat, &[], "c", Step::Up).as_deref(),
            Some("a c b d e")
        );
        assert_eq!(
            stepped(&flat, &[], "c", Step::Down).as_deref(),
            Some("a b d c e")
        );
        assert_eq!(stepped(&flat, &[], "a", Step::Up), None);
        assert_eq!(stepped(&flat, &[], "e", Step::Down), None);
        assert_eq!(stepped(&flat, &[], "z", Step::Down), None);

        let open = ["a", "folder:f", "d", "e"];
        let f: &[(&str, bool, &[&str])] = &[("f", true, &["b", "c"])];
        // Into an open folder from either side, and back out of either end.
        assert_eq!(
            stepped(&open, f, "d", Step::Up).as_deref(),
            Some("a [b c d]+ e")
        );
        assert_eq!(
            stepped(&open, f, "a", Step::Down).as_deref(),
            Some("[a b c]+ d e")
        );
        assert_eq!(
            stepped(&open, f, "b", Step::Down).as_deref(),
            Some("a [c b]+ d e")
        );
        assert_eq!(
            stepped(&open, f, "c", Step::Up).as_deref(),
            Some("a [c b]+ d e")
        );
        // Out of a folder of two, which goes, its other community standing where it stood.
        assert_eq!(
            stepped(&open, f, "b", Step::Up).as_deref(),
            Some("a b c d e")
        );
        assert_eq!(
            stepped(&open, f, "c", Step::Down).as_deref(),
            Some("a b c d e")
        );
        // A folder moves whole.
        assert_eq!(
            stepped(&open, f, "folder:f", Step::Up).as_deref(),
            Some("[b c]+ a d e")
        );
        assert_eq!(
            stepped(&open, f, "folder:f", Step::Down).as_deref(),
            Some("a d [b c]+ e")
        );

        // Past a closed folder.
        let closed: &[(&str, bool, &[&str])] = &[("f", false, &["b", "c"])];
        assert_eq!(
            stepped(&open, closed, "d", Step::Up).as_deref(),
            Some("a d [b c] e")
        );
        assert_eq!(
            stepped(&open, closed, "a", Step::Down).as_deref(),
            Some("[b c] a d e")
        );

        // Out of a folder of three, which stays.
        let three: &[(&str, bool, &[&str])] = &[("f", true, &["b", "c", "d"])];
        let order = ["a", "folder:f", "e"];
        assert_eq!(
            stepped(&order, three, "b", Step::Up).as_deref(),
            Some("a b [c d]+ e")
        );
        assert_eq!(
            stepped(&order, three, "d", Step::Down).as_deref(),
            Some("a [b c]+ d e")
        );
    }

    #[test]
    fn folders_change_and_ungroup_as_the_vectors_say() {
        let places = five_at_home();
        let vectors = vectors();
        for case in vectors["update"].as_array().unwrap() {
            let name = &case["name"];
            let units = arrange(&places, &layout(&case["layout"]));
            let changed = update_folder(
                &units,
                case["folder"].as_str().unwrap(),
                &read(&case["change"]),
            );
            assert_eq!(changed.folders, folders(&case["folders"]), "{name}");
            assert_eq!(shape(&arrange(&places, &changed)), case["shape"], "{name}");
        }
        for case in vectors["ungroup"].as_array().unwrap() {
            let name = &case["name"];
            let units = arrange(&places, &layout(&case["layout"]));
            let undone = ungroup_folder(&units, case["folder"].as_str().unwrap());
            assert_eq!(undone.folders, folders(&case["folders"]), "{name}");
            assert_eq!(shape(&arrange(&places, &undone)), case["shape"], "{name}");
        }
    }
}
