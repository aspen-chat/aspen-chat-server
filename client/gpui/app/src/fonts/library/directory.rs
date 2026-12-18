//! The font library kept in a directory of the install's: each face's file is `files/<id>`, and
//! what they say of themselves `faces.json`. A file is written before the index names it and
//! removed after the index stops naming it, so the index never names a file that is not there.

use super::super::{FontRole, set_chosen};
use super::{
    Added, Changed, Library, LibraryError, Read, alias_of, readable, register, set_library,
    sort_sources,
};
use aspen_client_core::font_library::{self, StoredFace};
use aspen_client_core::net::Storage;
use gpui_kit::{App, AppContext as _, Task};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The index of the faces kept, beside their files.
const INDEX: &str = "faces.json";
/// The directory each face's file is kept in, named by the face's id.
const FILES: &str = "files";

/// A file to add: where it is.
pub type Source = PathBuf;

/// The directory the library is kept in.
pub(super) struct Shelf(PathBuf);

/// Serialises the changes to the files, each of which reads the index afresh under it, and counts
/// them.
static WRITING: Mutex<u64> = Mutex::new(0);

/// Keeps the library in `dir`, reading what it holds. Called as the app starts, before the first
/// window opens.
pub fn install(dir: PathBuf, cx: &mut App) {
    let faces = read_index(&dir);
    if let Err(error) = &faces {
        log::warn!(
            "the font library in {} cannot be read: {error:?}",
            dir.display()
        );
    }
    set_library(Shelf(dir), faces, cx);
}

/// Applies the families remembered in `storage` for this install, before the first window
/// draws: the files are read on the main thread, as Aspen's own faces are.
pub fn apply_stored(storage: &dyn Storage, cx: &mut App) {
    for role in FontRole::ALL {
        let Some(family) = storage.get(role.storage_key()) else {
            continue;
        };
        let Some(library) = cx.try_global::<Library>() else {
            return;
        };
        if library.faces.is_err() {
            continue;
        }
        if !library.registered.contains_key(&family) {
            let faces = library.shelf.read_now(&library.ids_of(&family));
            register(&family, faces, cx);
        }
        let alias = alias_of(&family, cx);
        if alias.is_none() {
            log::warn!(
                "the {role:?} font, {family}, cannot be drawn; Aspen's own is drawn instead"
            );
            storage.remove(role.storage_key());
        }
        set_chosen(role, alias, cx);
    }
}

impl Shelf {
    /// The faces `ids` name that the text system reads, read here and now.
    fn read_now(&self, ids: &[String]) -> Vec<Vec<u8>> {
        read_faces(&self.0, ids)
    }

    /// Reads each family's faces, given by their ids, off the main thread.
    pub(super) fn read(&self, families: Vec<(String, Vec<String>)>, cx: &App) -> Task<Read> {
        let dir = self.0.clone();
        cx.background_spawn(async move {
            families
                .into_iter()
                .map(|(family, ids)| (family, Ok(read_faces(&dir, &ids))))
                .collect()
        })
    }

    /// The file kept under each of `ids`, as it was added, `None` for one that cannot be read; read
    /// off the main thread.
    pub(super) fn kept(&self, ids: Vec<String>, cx: &App) -> Task<Vec<Option<Vec<u8>>>> {
        let dir = self.0.clone();
        cx.background_spawn(async move { ids.iter().map(|id| read_file(&dir, id)).collect() })
    }

    /// Keeps the faces `sources` hold.
    pub(super) fn add(&self, sources: Vec<Source>, cx: &App) -> Task<Result<Added, LibraryError>> {
        let dir = self.0.clone();
        cx.background_spawn(async move {
            let read = sources
                .into_iter()
                .map(|path| {
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |name| name.to_string_lossy().into(),
                    );
                    let read = std::fs::read(&path).map_err(|error| error.to_string());
                    (name, read)
                })
                .collect();
            let (adding, refused) = sort_sources(read);
            let changed = match adding.is_empty() {
                true => None,
                false => Some(write_added(&dir, adding)?),
            };
            Ok(Added { refused, changed })
        })
    }

    pub(super) fn remove(&self, family: String, cx: &App) -> Task<Result<Changed, LibraryError>> {
        let dir = self.0.clone();
        cx.background_spawn(async move { write_removed(&dir, &family) })
    }
}

/// The faces of `dir` that `ids` name and the text system reads, leaving out the rest.
fn read_faces(dir: &Path, ids: &[String]) -> Vec<Vec<u8>> {
    ids.iter()
        .filter_map(|id| readable(id, read_file(dir, id)?))
        .collect()
}

/// The file `dir` keeps under `id`, `None` for one that cannot be read.
fn read_file(dir: &Path, id: &str) -> Option<Vec<u8>> {
    let path = file_path(dir, id);
    std::fs::read(&path)
        .map_err(|error| log::warn!("{} could not be read: {error}", path.display()))
        .ok()
}

fn file_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(FILES).join(id)
}

/// The faces the index in `dir` holds; none where there is no index yet.
fn read_index(dir: &Path) -> Result<Vec<StoredFace>, LibraryError> {
    match std::fs::read(dir.join(INDEX)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
            log::warn!("{}: {error}", dir.join(INDEX).display());
            LibraryError::Read
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => {
            log::warn!("{}: {error}", dir.join(INDEX).display());
            Err(LibraryError::Read)
        }
    }
}

/// Writes `faces` as the index, whole or not at all: to a file beside it, then moved over it.
fn write_index(dir: &Path, faces: &[StoredFace]) -> std::io::Result<()> {
    let json = serde_json::to_vec(faces).map_err(std::io::Error::other)?;
    let writing = dir.join(format!("{INDEX}.writing"));
    std::fs::write(&writing, json)?;
    std::fs::rename(&writing, dir.join(INDEX))
}

/// Keeps `adding` beside the faces the index holds, each replacing a face of the same family,
/// weight, and style: their files first, then the index, then the files of the faces replaced.
fn write_added(dir: &Path, adding: Vec<(StoredFace, Vec<u8>)>) -> Result<Changed, LibraryError> {
    let mut sequence = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = read_index(dir).map_err(|_| LibraryError::Save)?;
    let saving = |error: std::io::Error| {
        log::warn!(
            "the font library in {} could not be written: {error}",
            dir.display()
        );
        LibraryError::Save
    };
    std::fs::create_dir_all(dir.join(FILES)).map_err(saving)?;
    let mut faces = Vec::new();
    for (face, bytes) in adding {
        std::fs::write(file_path(dir, &face.id), bytes).map_err(saving)?;
        faces.push(face);
    }
    let families: BTreeSet<String> = faces.iter().map(|face| face.info.family.clone()).collect();
    let (holding, gone) = font_library::add(&kept, faces);
    write_index(dir, &holding).map_err(saving)?;
    for id in gone {
        if let Err(error) = std::fs::remove_file(file_path(dir, &id)) {
            log::warn!("a replaced font file could not be removed: {error}");
        }
    }
    *sequence += 1;
    Ok(Changed {
        sequence: *sequence,
        faces: holding,
        families,
    })
}

/// Forgets every face of `family`: the index first, then their files.
fn write_removed(dir: &Path, family: &str) -> Result<Changed, LibraryError> {
    let mut sequence = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = read_index(dir).map_err(|_| LibraryError::Save)?;
    let (gone, holding): (Vec<StoredFace>, Vec<StoredFace>) = kept
        .into_iter()
        .partition(|face| face.info.family == family);
    write_index(dir, &holding).map_err(|error| {
        log::warn!(
            "the font library in {} could not be written: {error}",
            dir.display()
        );
        LibraryError::Save
    })?;
    for face in gone {
        if let Err(error) = std::fs::remove_file(file_path(dir, &face.id)) {
            log::warn!("a removed font file could not be removed: {error}");
        }
    }
    *sequence += 1;
    Ok(Changed {
        sequence: *sequence,
        faces: holding,
        families: BTreeSet::from([family.to_owned()]),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Chosen, Refusal, Refused, add, choose, families, remove};
    use super::*;
    use aspen_client_core::font_file::FontFileProblem;
    use aspen_client_core::net::MemoryStorage;
    use gpui_kit::TestApp;
    use gpui_renderer_wgpu::CosmicTextSystem;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    const FACE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fonts/intelonemono/IntelOneMono[wght].ttf"
    );

    /// A directory of its own for a library.
    fn library_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("aspen-fonts-{name}-{}", fastrand::u64(..)))
    }

    /// An app over the system's faces and Aspen's, as on Linux, its library kept in `dir`.
    fn app_at(dir: &Path) -> TestApp {
        let text_system = Arc::new(CosmicTextSystem::new("Noto Sans"));
        let mut app = TestApp::with_text_system(text_system);
        app.update(|cx| {
            gpui_kit::init(cx);
            crate::fonts::install(cx).unwrap();
            install(dir.to_owned(), cx);
        });
        app
    }

    /// What `task` comes to, once the app has run it.
    fn settled<T: 'static>(app: &mut TestApp, task: impl FnOnce(&mut App) -> Task<T>) -> T {
        let slot = Rc::new(RefCell::new(None));
        app.update(|cx| {
            let task = task(cx);
            let slot = slot.clone();
            cx.spawn(async move |_| *slot.borrow_mut() = Some(task.await))
                .detach();
        });
        app.run_until_parked();
        slot.borrow_mut().take().expect("the task finished")
    }

    #[::core::prelude::v1::test]
    fn files_are_kept_chosen_replaced_and_removed() {
        let dir = library_dir("kept");
        let mut app = app_at(&dir);
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        let woff2 = dir.join("picked.woff2");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&woff2, b"wOF2 and the rest of it").unwrap();
        let missing = dir.join("gone.ttf");
        let paths = vec![PathBuf::from(FACE), woff2, missing];
        let refused = settled(&mut app, |cx| add(paths, storage.clone(), cx)).unwrap();
        assert_eq!(
            refused,
            [
                Refused {
                    file_name: "picked.woff2".into(),
                    refusal: Refusal::Font(FontFileProblem::Woff2),
                },
                Refused {
                    file_name: "gone.ttf".into(),
                    refusal: Refusal::Unreadable,
                },
            ]
        );
        let kept = app.read(|cx| families(cx).unwrap());
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "Intel One Mono");
        let first = kept[0].faces[0].id.clone();
        assert!(file_path(&dir, &first).is_file());

        let chosen = settled(&mut app, |cx| {
            choose(
                FontRole::Code,
                Some("Intel One Mono".into()),
                storage.clone(),
                cx,
            )
        });
        assert_eq!(chosen, Ok(Chosen::Applied(Some("Intel One Mono".into()))));
        assert_eq!(
            storage.get(FontRole::Code.storage_key()).as_deref(),
            Some("Intel One Mono")
        );
        let alias = app
            .read(|cx| crate::fonts::chosen(FontRole::Code, cx))
            .unwrap();
        assert_eq!(alias, "AspenFont1");
        app.read(|cx| {
            assert_eq!(crate::fonts::code(cx).family, alias);
            assert!(
                cx.text_system()
                    .all_font_names()
                    .iter()
                    .any(|name| *name == *alias),
                "the text system has the family under its alias"
            );
        });

        // The same face again replaces the first, and the family is drawn under a new alias.
        let refused = settled(&mut app, |cx| {
            add(vec![PathBuf::from(FACE)], storage.clone(), cx)
        });
        assert_eq!(refused, Ok(Vec::new()));
        app.run_until_parked();
        let kept = app.read(|cx| families(cx).unwrap());
        assert_eq!(kept[0].faces.len(), 1);
        assert_ne!(kept[0].faces[0].id, first);
        assert!(!file_path(&dir, &first).exists());
        assert_eq!(
            app.read(|cx| crate::fonts::chosen(FontRole::Code, cx))
                .as_deref(),
            Some("AspenFont2")
        );

        let removed = settled(&mut app, |cx| {
            remove("Intel One Mono".into(), storage.clone(), cx)
        });
        assert_eq!(removed, Ok(()));
        assert!(app.read(|cx| families(cx).unwrap()).is_empty());
        assert_eq!(std::fs::read_dir(dir.join(FILES)).unwrap().count(), 0);
        // A family no longer kept falls back to Aspen's own and is forgotten.
        let chosen = settled(&mut app, |cx| {
            choose(
                FontRole::Code,
                Some("Intel One Mono".into()),
                storage.clone(),
                cx,
            )
        });
        assert_eq!(chosen, Ok(Chosen::Applied(None)));
        assert_eq!(storage.get(FontRole::Code.storage_key()), None);
        assert_eq!(
            app.read(|cx| crate::fonts::chosen(FontRole::Code, cx)),
            None
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// As the app opens, a remembered family is drawn; one no longer kept is forgotten; and while
    /// the library cannot be read, the choice is kept for the next launch.
    #[::core::prelude::v1::test]
    fn stored_choices_are_applied_forgotten_or_kept() {
        let dir = library_dir("stored");
        let mut app = app_at(&dir);
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        settled(&mut app, |cx| {
            add(vec![PathBuf::from(FACE)], storage.clone(), cx)
        })
        .unwrap();
        storage.set(FontRole::Text.storage_key(), "Intel One Mono");
        storage.set(FontRole::Code.storage_key(), "A family never added");
        let mut opened = app_at(&dir);
        opened.update(|cx| {
            apply_stored(&*storage, cx);
            assert_eq!(
                crate::fonts::chosen(FontRole::Text, cx).as_deref(),
                Some("AspenFont1")
            );
            assert_eq!(crate::fonts::chosen(FontRole::Code, cx), None);
        });
        assert_eq!(
            storage.get(FontRole::Text.storage_key()).as_deref(),
            Some("Intel One Mono")
        );
        assert_eq!(storage.get(FontRole::Code.storage_key()), None);

        std::fs::write(dir.join(INDEX), b"not the index").unwrap();
        let mut unreadable = app_at(&dir);
        unreadable.update(|cx| {
            assert_eq!(families(cx), Err(LibraryError::Read));
            apply_stored(&*storage, cx);
            assert_eq!(crate::fonts::chosen(FontRole::Text, cx), None);
        });
        assert_eq!(
            storage.get(FontRole::Text.storage_key()).as_deref(),
            Some("Intel One Mono")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
