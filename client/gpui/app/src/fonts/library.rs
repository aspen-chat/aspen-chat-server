//! The reader's font library (`fontLibrary.ts`): the font files they added on this install, kept
//! whole on it (`Shelf`: a directory of the install's, or in a browser the page's database) and
//! never sent anywhere. Each file is a face, grouped with the others of its family by the name it
//! gives itself; adding a face of a family, weight, and style already kept replaces it
//! (`font_library::add`). What each face says of itself is kept apart from its file, so listing the
//! library reads no font data.
//!
//! A family is registered with the text system when first drawn, under an alias of its own
//! (`font_library::alias`), so a name the reader's fonts share with one the system has installed
//! cannot pick the system's, and its faces draw only text that names the alias. The text system
//! cannot forget a face, so an alias is never reused: a family whose faces change is registered
//! again, under a new one, the next time it is drawn.
//!
//! The family chosen for text and for code (`FontRole`) is remembered in the install's storage
//! under the TypeScript client's keys, applied as the app opens (`apply_stored`; in a browser, whose
//! database answers later, `install_in_browser`), before anyone signs in. A family no longer in the
//! library, or none of whose files the text system can draw, falls back to Aspen's own font and is
//! forgotten; a library that cannot be read keeps the choice for the next launch.

#[cfg(target_family = "wasm")]
mod browser;
#[cfg(not(target_family = "wasm"))]
mod directory;

#[cfg(target_family = "wasm")]
use browser::Shelf;
#[cfg(target_family = "wasm")]
pub use browser::{Source, install_in_browser};
#[cfg(not(target_family = "wasm"))]
use directory::Shelf;
#[cfg(not(target_family = "wasm"))]
pub use directory::{Source, apply_stored, install};

use super::FontRole;
use aspen_client_core::font_file::{self, FontFileProblem, FontFormat};
use aspen_client_core::font_library::{self, FontFamily, StoredFace};
use aspen_client_core::net::Storage;
use aspen_embed_shell::{Face, MAX_FACES_BYTES};
use gpui_kit::{App, AppContext as _, Global, SharedString, Task};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Why the library could not be read or changed, as a person is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryError {
    /// What the faces say of themselves could not be read.
    Read,
    /// A face could not be kept, or forgotten.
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

/// The library, once the app has said where it is kept.
pub struct Library {
    shelf: Shelf,
    /// The faces kept, or why they could not be read.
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

/// Takes in the faces `shelf` was read to hold.
fn set_library(shelf: Shelf, faces: Result<Vec<StoredFace>, LibraryError>, cx: &mut App) {
    cx.set_global(Library {
        shelf,
        faces,
        registered: HashMap::new(),
        loading: HashSet::new(),
        aliases: 0,
        choosing: [0; 2],
        written: 0,
    });
}

/// Whether this build keeps a library, and has opened it.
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
    let listed: Vec<(SharedString, StoredFace)> = library
        .faces
        .iter()
        .flatten()
        .filter_map(|face| {
            let alias = library.registered.get(&face.info.family)?.as_ref()?;
            aliases
                .contains(alias)
                .then(|| (alias.clone(), face.clone()))
        })
        .collect();
    let ids = listed.iter().map(|(_, face)| face.id.clone()).collect();
    let reading = library.shelf.kept(ids, cx);
    cx.spawn(async move |cx| {
        let files = reading.await;
        // Written out for the message to the page, which is work over every byte.
        cx.background_spawn(async move {
            let mut left = MAX_FACES_BYTES;
            listed
                .into_iter()
                .zip(files)
                .filter_map(|((alias, face), file)| {
                    let file = file?;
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
        .await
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
    let reading = read_and_register(wanted, cx);
    cx.spawn(async move |_| {
        // Said in the log, and shown as the families in Aspen's own face.
        let _ = reading.await;
    })
}

/// Reads `families`' files off the main thread and registers each not registered meanwhile,
/// unless the library changed while they were read, when the files read may be gone or replaced.
/// A family whose files cannot be read for now is left unregistered, and where `load` asked for it,
/// not asked for again until the library changes it.
fn read_and_register(families: Vec<String>, cx: &mut App) -> Task<Result<(), LibraryError>> {
    let library = cx.global::<Library>();
    let written = library.written;
    let wanted: Vec<(String, Vec<String>)> = families
        .into_iter()
        .map(|family| {
            let ids = library.ids_of(&family);
            (family, ids)
        })
        .collect();
    let reading = library.shelf.read(wanted, cx);
    cx.spawn(async move |cx| {
        let read = reading.await;
        cx.update(|cx| {
            let mut outcome = Ok(());
            for (family, faces) in read {
                let faces = match faces {
                    Ok(faces) => faces,
                    Err(error) => {
                        outcome = Err(error);
                        continue;
                    }
                };
                let library = cx.global_mut::<Library>();
                library.loading.remove(&family);
                if library.written == written && !library.registered.contains_key(&family) {
                    register(&family, faces, cx);
                }
            }
            cx.refresh_windows();
            outcome
        })
    })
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
            reading.await?;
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

/// Adds the font files of `sources`, refusing each that is not a face the library keeps, with its
/// reason. A family that gained or lost a face is registered again the next time it is drawn,
/// and drawn so now where it is chosen (`storage`). Fails, adding nothing, where the library
/// cannot be read or written.
pub fn add(
    sources: Vec<Source>,
    storage: std::rc::Rc<dyn Storage>,
    cx: &mut App,
) -> Task<Result<Vec<Refused>, LibraryError>> {
    let Some(library) = cx.try_global::<Library>() else {
        return Task::ready(Err(LibraryError::Save));
    };
    let adding = library.shelf.add(sources, cx);
    cx.spawn(async move |cx| {
        let Added { refused, changed } = adding.await?;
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
    let removing = library.shelf.remove(family, cx);
    cx.spawn(async move |cx| {
        let changed = removing.await?;
        cx.update(|cx| settle(changed, storage, cx));
        Ok(())
    })
}

/// Each family's faces as the text system reads them, or why its files could not be read for now.
type Read = Vec<(String, Result<Vec<Vec<u8>>, LibraryError>)>;

/// The faces `sources` hold, each under an id of its own with its file, and those refused.
fn sort_sources(
    sources: Vec<(String, Result<Vec<u8>, String>)>,
) -> (Vec<(StoredFace, Vec<u8>)>, Vec<Refused>) {
    let mut adding = Vec::new();
    let mut refused = Vec::new();
    for (file_name, read) in sources {
        let refusal = match read {
            Err(error) => {
                log::warn!("{file_name} could not be read: {error}");
                Refusal::Unreadable
            }
            Ok(bytes) => match font_file::read_font_info(&bytes) {
                Ok(info) => {
                    let id = uuid::Uuid::now_v7().to_string();
                    adding.push((
                        StoredFace {
                            id,
                            file_name,
                            info,
                        },
                        bytes,
                    ));
                    continue;
                }
                Err(problem) => Refusal::Font(problem),
            },
        };
        refused.push(Refused { file_name, refusal });
    }
    (adding, refused)
}

/// What adding files came to.
struct Added {
    refused: Vec<Refused>,
    /// `None` where every file was refused.
    changed: Option<Changed>,
}

/// A change written: the faces kept after it, and the families it changed.
struct Changed {
    /// Counts up in the order the changes were written.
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
        library.loading.remove(family);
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
    /// The ids of `family`'s faces.
    fn ids_of(&self, family: &str) -> Vec<String> {
        self.faces.as_ref().map_or_else(
            |_| Vec::new(),
            |faces| {
                faces
                    .iter()
                    .filter(|face| face.info.family == family)
                    .map(|face| face.id.clone())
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

/// `file`, a face kept as `name`, as the text system reads one: a WOFF file's tables inflated, and
/// `None` for one that cannot be.
fn readable(name: &str, file: Vec<u8>) -> Option<Vec<u8>> {
    match font_file::font_format(&file) {
        Ok(FontFormat::Sfnt) => Some(file),
        Ok(FontFormat::Woff) => wuff::decompress_woff1(&file)
            .map_err(|error| log::warn!("{name} could not be inflated: {error:?}"))
            .ok(),
        Err(problem) => {
            log::warn!("{name} is not a face: {problem:?}");
            None
        }
    }
}
