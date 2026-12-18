//! The reader's font library (`fontLibrary.ts`): the font files they added on this install, kept
//! whole in a directory of the install's (`install`) and never sent anywhere. Each file is a face,
//! grouped with the others of its family by the name it gives itself; adding a face of a family,
//! weight, and style already kept replaces it (`font_library::add`). What each face says of itself
//! is kept apart from its file, in `faces.json`, so listing the library reads no font data; each
//! file is `files/<id>`, written before the index names it and removed after the index stops
//! naming it, so the index never names a file that is not there.
//!
//! A family is registered with the text system when first drawn, under an alias of its own
//! (`font_library::alias`), so a name the reader's fonts share with one the system has installed
//! cannot pick the system's, and its faces draw only text that names the alias. The text system
//! cannot forget a face, so an alias is never reused: a family whose faces change is registered
//! again, under a new one, the next time it is drawn.
//!
//! The family chosen for text and for code (`FontRole`) is remembered in the install's storage
//! under the TypeScript client's keys, applied as the app opens (`apply_stored`), before anyone
//! signs in. A family no longer in the library, or none of whose files the text system can draw,
//! falls back to Aspen's own font and is forgotten; a library that cannot be read keeps the
//! choice for the next launch.

use super::FontRole;
use aspen_client_core::font_file::{self, FontFileProblem, FontFormat};
use aspen_client_core::font_library::{self, FontFamily, StoredFace};
use aspen_client_core::net::Storage;
use aspen_embed_shell::{Face, MAX_FACES_BYTES};
use gpui_kit::{App, AppContext as _, Global, SharedString, Task};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The index of the faces kept, beside their files.
const INDEX: &str = "faces.json";
/// The directory each face's file is kept in, named by the face's id.
const FILES: &str = "files";

/// Why the library could not be read or changed, as a person is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryError {
    /// The index could not be read.
    Read,
    /// A face's file or the index could not be written.
    Save,
}

/// Why a file was not added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Read, but not a face the library keeps.
    Font(FontFileProblem),
    /// Could not be read from where it was picked.
    Unreadable,
}

/// A file not added, by the name it was picked under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub file_name: String,
    pub refusal: Refusal,
}

/// The library, once `install` has said where it is kept.
pub struct Library {
    dir: PathBuf,
    /// The faces the index holds, or why it could not be read.
    faces: Result<Vec<StoredFace>, LibraryError>,
    /// Each family registered this run, by its alias; `None` where none of its faces could be
    /// drawn.
    registered: HashMap<String, Option<SharedString>>,
    /// The families `load` is reading, so a family is read once however often it is asked for.
    loading: HashSet<String>,
    /// How many aliases have been given.
    aliases: u32,
    /// Bumped each time a family is chosen for a role, so a choice that finished loading after a
    /// later one is dropped.
    choosing: [u64; 2],
    /// The last change written (`Changed::sequence`), so a change that finishes after a later one
    /// does not put back the faces it read.
    written: u64,
}

impl Global for Library {}

/// Serialises the changes to the files, each of which reads the index afresh under it.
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
    cx.set_global(Library {
        dir,
        faces,
        registered: HashMap::new(),
        loading: HashSet::new(),
        aliases: 0,
        choosing: [0; 2],
        written: 0,
    });
}

/// Whether this build keeps a library: where `install` was called.
pub fn installed(cx: &App) -> bool {
    cx.has_global::<Library>()
}

/// The families kept, in the order `font_library::families` gives them.
pub fn families(cx: &App) -> Result<Vec<FontFamily>, LibraryError> {
    let library = cx.try_global::<Library>().ok_or(LibraryError::Read)?;
    library
        .faces
        .as_ref()
        .map(|faces| font_library::families(faces))
        .map_err(|error| *error)
}

/// The alias `family` is drawn under, once registered and where any of its faces draws.
pub fn alias_of(family: &str, cx: &App) -> Option<SharedString> {
    cx.try_global::<Library>()?
        .registered
        .get(family)
        .cloned()
        .flatten()
}

/// The files of the families registered under `aliases`, each face named by its family's alias, as
/// the TypeScript client's `facesUnder` gives them. Reads them off the main thread, and leaves out
/// a file that cannot be read and those past [`MAX_FACES_BYTES`], whose text the page draws in its
/// stacks' next faces.
pub fn faces_under(aliases: &[SharedString], cx: &App) -> Task<Vec<Face>> {
    let Some(library) = cx.try_global::<Library>() else {
        return Task::ready(Vec::new());
    };
    let listed: Vec<(SharedString, StoredFace, PathBuf)> = library
        .faces
        .iter()
        .flatten()
        .filter_map(|face| {
            let alias = library.registered.get(&face.info.family)?.as_ref()?;
            aliases.contains(alias).then(|| {
                let path = file_path(&library.dir, &face.id);
                (alias.clone(), face.clone(), path)
            })
        })
        .collect();
    cx.background_spawn(async move {
        let mut left = MAX_FACES_BYTES;
        listed
            .into_iter()
            .filter_map(|(alias, face, path)| {
                let file = std::fs::read(&path)
                    .map_err(|error| log::warn!("{} could not be read: {error}", path.display()))
                    .ok()?;
                let Some(after) = left.checked_sub(file.len()) else {
                    log::warn!(
                        "{} is too large to hand a plugin's view with the faces before it",
                        face.file_name
                    );
                    return None;
                };
                left = after;
                let info = &face.info;
                Some(Face::new(
                    alias.to_string(),
                    info.weight.css(),
                    info.style.css().to_owned(),
                    &file,
                ))
            })
            .collect()
    })
}

/// Registers each of `families` neither registered nor being read, reading their files off the
/// main thread, and refreshes the windows once they are, so each can be shown in itself. A family
/// the library changed while it was read is left unregistered, and the change, which every
/// observer of the library sees, asks for it again.
pub fn load(families: Vec<String>, cx: &mut App) -> Task<()> {
    let Some(library) = cx.try_global::<Library>() else {
        return Task::ready(());
    };
    let wanted: Vec<String> = families
        .into_iter()
        .filter(|family| {
            !library.registered.contains_key(family) && !library.loading.contains(family)
        })
        .collect();
    if wanted.is_empty() {
        return Task::ready(());
    }
    cx.global_mut::<Library>()
        .loading
        .extend(wanted.iter().cloned());
    read_and_register(wanted, cx)
}

/// Reads `families`' files off the main thread and registers each not registered meanwhile,
/// unless the library changed while they were read, when the files read may be gone or replaced.
fn read_and_register(families: Vec<String>, cx: &mut App) -> Task<()> {
    let library = cx.global::<Library>();
    let written = library.written;
    let wanted: Vec<(String, Vec<PathBuf>)> = families
        .into_iter()
        .map(|family| {
            let files = library.files_of(&family);
            (family, files)
        })
        .collect();
    let reading = cx.background_spawn(async move {
        wanted
            .into_iter()
            .map(|(family, files)| (family, read_faces(&files)))
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let read = reading.await;
        cx.update(|cx| {
            for (family, faces) in read {
                let library = cx.global_mut::<Library>();
                library.loading.remove(&family);
                if library.written == written && !library.registered.contains_key(&family) {
                    register(&family, faces, cx);
                }
            }
            cx.refresh_windows();
        });
    })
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
            let faces = read_faces(&library.files_of(&family));
            register(&family, faces, cx);
        }
        let alias = alias_of(&family, cx);
        if alias.is_none() {
            log::warn!(
                "the {role:?} font, {family}, cannot be drawn; Aspen's own is drawn instead"
            );
            storage.remove(role.storage_key());
        }
        super::set_chosen(role, alias, cx);
    }
}

/// Where `Library::choosing` counts `role`'s choices.
fn slot(role: FontRole) -> usize {
    match role {
        FontRole::Text => 0,
        FontRole::Code => 1,
    }
}

/// What a choice came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// The family drawn now, `None` for Aspen's own font.
    Applied(Option<String>),
    /// A later choice for the role was made while this one loaded, and wins.
    Superseded,
}

/// Draws `role` in `family` (Aspen's own font for `None`) and remembers it in `storage` for the
/// next launch. A family no longer in the library, or none of whose files the text system can
/// draw, falls back to Aspen's own and is forgotten. Fails, keeping what is remembered, when the
/// library cannot be read.
pub fn choose(
    role: FontRole,
    family: Option<String>,
    storage: std::rc::Rc<dyn Storage>,
    cx: &mut App,
) -> Task<Result<Chosen, LibraryError>> {
    let slot = slot(role);
    if !installed(cx) {
        return Task::ready(Err(LibraryError::Read));
    }
    let library = cx.global_mut::<Library>();
    library.choosing[slot] += 1;
    let mine = library.choosing[slot];
    let Some(family) = family else {
        storage.remove(role.storage_key());
        super::set_chosen(role, None, cx);
        return Task::ready(Ok(Chosen::Applied(None)));
    };
    if let Err(error) = library.faces {
        return Task::ready(Err(error));
    }
    cx.spawn(async move |cx| {
        // Read again until a read finishes before the library next changes.
        while let Some(reading) = cx.update(|cx| {
            (!cx.global::<Library>().registered.contains_key(&family))
                .then(|| read_and_register(vec![family.clone()], cx))
        }) {
            reading.await;
        }
        Ok(cx.update(|cx| {
            if cx.global::<Library>().choosing[slot] != mine {
                return Chosen::Superseded;
            }
            let alias = alias_of(&family, cx);
            match &alias {
                Some(_) => storage.set(role.storage_key(), &family),
                None => storage.remove(role.storage_key()),
            }
            super::set_chosen(role, alias.clone(), cx);
            Chosen::Applied(alias.map(|_| family))
        }))
    })
}

/// Adds the font files at `paths`, refusing each that is not a face the library keeps, with its
/// reason. A family that gained or lost a face is registered again the next time it is drawn,
/// and drawn so now where it is chosen (`storage`). Fails, adding nothing, where the library
/// cannot be read or written.
pub fn add(
    paths: Vec<PathBuf>,
    storage: std::rc::Rc<dyn Storage>,
    cx: &mut App,
) -> Task<Result<Vec<Refused>, LibraryError>> {
    let Some(library) = cx.try_global::<Library>() else {
        return Task::ready(Err(LibraryError::Save));
    };
    let dir = library.dir.clone();
    let writing = cx.background_spawn(async move {
        let mut refused = Vec::new();
        let mut adding = Vec::new();
        for path in &paths {
            let file_name = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into(),
            );
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    log::warn!("{} could not be read: {error}", path.display());
                    refused.push(Refused {
                        file_name,
                        refusal: Refusal::Unreadable,
                    });
                    continue;
                }
            };
            match font_file::read_font_info(&bytes) {
                Ok(info) => adding.push((
                    StoredFace {
                        id: uuid::Uuid::now_v7().to_string(),
                        file_name,
                        info,
                    },
                    bytes,
                )),
                Err(problem) => refused.push(Refused {
                    file_name,
                    refusal: Refusal::Font(problem),
                }),
            }
        }
        let changed = if adding.is_empty() {
            None
        } else {
            Some(write_added(&dir, adding)?)
        };
        Ok((refused, changed))
    });
    cx.spawn(async move |cx| {
        let (refused, changed) = writing.await?;
        if let Some(changed) = changed {
            cx.update(|cx| settle(changed, storage, cx));
        }
        Ok(refused)
    })
}

/// Forgets every face of `family`, removing their files. Fails, removing nothing, where the
/// library cannot be read or written.
pub fn remove(
    family: String,
    storage: std::rc::Rc<dyn Storage>,
    cx: &mut App,
) -> Task<Result<(), LibraryError>> {
    let Some(library) = cx.try_global::<Library>() else {
        return Task::ready(Err(LibraryError::Save));
    };
    let dir = library.dir.clone();
    let writing = cx.background_spawn(async move { write_removed(&dir, &family) });
    cx.spawn(async move |cx| {
        let changed = writing.await?;
        cx.update(|cx| settle(changed, storage, cx));
        Ok(())
    })
}

/// A change written: the faces the index holds after it, and the families it changed.
struct Changed {
    sequence: u64,
    faces: Vec<StoredFace>,
    families: BTreeSet<String>,
}

/// Takes in a change written: the faces it left, each family it changed forgotten, so it is
/// registered again when next drawn, and drawn again where it is chosen.
fn settle(changed: Changed, storage: std::rc::Rc<dyn Storage>, cx: &mut App) {
    let library = cx.global_mut::<Library>();
    if changed.sequence > library.written {
        library.written = changed.sequence;
        library.faces = Ok(changed.faces);
    }
    for family in &changed.families {
        library.registered.remove(family);
    }
    for role in FontRole::ALL {
        let Some(family) = storage.get(role.storage_key()) else {
            continue;
        };
        if changed.families.contains(&family) && super::chosen(role, cx).is_some() {
            choose(role, Some(family), storage.clone(), cx).detach();
        }
    }
    cx.refresh_windows();
}

impl Library {
    /// The files of `family`'s faces.
    fn files_of(&self, family: &str) -> Vec<PathBuf> {
        self.faces.as_ref().map_or_else(
            |_| Vec::new(),
            |faces| {
                faces
                    .iter()
                    .filter(|face| face.info.family == family)
                    .map(|face| file_path(&self.dir, &face.id))
                    .collect()
            },
        )
    }
}

/// Registers `faces` as `family`'s, under a new alias, where any can be drawn.
fn register(family: &str, faces: Vec<Vec<u8>>, cx: &mut App) {
    let library = cx.global_mut::<Library>();
    library.aliases += 1;
    let alias = font_library::alias(library.aliases);
    let added = if faces.is_empty() {
        0
    } else {
        cx.text_system().add_fonts_as(&alias, faces)
    };
    cx.global_mut::<Library>()
        .registered
        .insert(family.to_owned(), (added > 0).then(|| alias.into()));
}

/// The faces of `files` the text system reads: a WOFF file's tables inflated, and a file that
/// cannot be read or inflated left out.
fn read_faces(files: &[PathBuf]) -> Vec<Vec<u8>> {
    files
        .iter()
        .filter_map(|path| {
            let bytes = std::fs::read(path)
                .map_err(|error| log::warn!("{} could not be read: {error}", path.display()))
                .ok()?;
            match font_file::font_format(&bytes) {
                Ok(FontFormat::Sfnt) => Some(bytes),
                Ok(FontFormat::Woff) => wuff::decompress_woff1(&bytes)
                    .map_err(|error| {
                        log::warn!("{} could not be inflated: {error:?}", path.display());
                    })
                    .ok(),
                Err(problem) => {
                    log::warn!("{} is not a face: {problem:?}", path.display());
                    None
                }
            }
        })
        .collect()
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
    use super::*;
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
            super::super::install(cx).unwrap();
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
            .read(|cx| super::super::chosen(FontRole::Code, cx))
            .unwrap();
        assert_eq!(alias, "AspenFont1");
        app.read(|cx| {
            assert_eq!(super::super::code(cx).family, alias);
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
            app.read(|cx| super::super::chosen(FontRole::Code, cx))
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
            app.read(|cx| super::super::chosen(FontRole::Code, cx)),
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
                super::super::chosen(FontRole::Text, cx).as_deref(),
                Some("AspenFont1")
            );
            assert_eq!(super::super::chosen(FontRole::Code, cx), None);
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
            assert_eq!(super::super::chosen(FontRole::Text, cx), None);
        });
        assert_eq!(
            storage.get(FontRole::Text.storage_key()).as_deref(),
            Some("Intel One Mono")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
