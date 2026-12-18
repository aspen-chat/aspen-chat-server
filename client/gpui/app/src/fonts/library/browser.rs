//! The font library of a browser, kept in the database the TypeScript client keeps it in
//! (`aspen_client_io::font_files`).

use super::{Added, Changed, LibraryError, Read, choose, readable, set_library, sort_sources};
use crate::fonts::FontRole;
use aspen_client_core::font_library::{self, StoredFace};
use aspen_client_core::net::{FileBody, Storage};
use aspen_client_core::sync::LocalFile;
use aspen_client_io::font_files;
use gpui_kit::{App, Task};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// A file to add: one the reader picked.
pub type Source = LocalFile;

/// The page's database, which [`font_files`] opens for each use.
pub(super) struct Shelf;

thread_local! {
    /// How many changes were written, each counted as the transaction that makes it, and that the
    /// next waits for, decides it.
    static WRITTEN: Cell<u64> = const { Cell::new(0) };
}

/// Opens the library, and then draws in the families remembered in `storage`, in Aspen's own until
/// then.
pub fn install_in_browser(storage: Rc<dyn Storage>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let faces = match font_files::faces().await.and_then(read) {
            Ok(faces) => Ok(faces),
            Err(error) => {
                log::warn!("the font library cannot be read: {error}");
                Err(LibraryError::Read)
            }
        };
        let choosing: Vec<_> = cx.update(|cx| {
            set_library(Shelf, faces, cx);
            cx.refresh_windows();
            FontRole::ALL
                .into_iter()
                .filter_map(|role| {
                    let family = storage.get(role.storage_key())?;
                    Some(choose(role, Some(family), storage.clone(), cx))
                })
                .collect()
        });
        for choosing in choosing {
            // A library that cannot be read was said above.
            let _ = choosing.await;
        }
    })
    .detach();
}

impl Shelf {
    /// Reads each family's faces, given by their ids.
    pub(super) fn read(&self, families: Vec<(String, Vec<String>)>, cx: &App) -> Task<Read> {
        cx.foreground_executor().spawn(async move {
            let mut read = Vec::new();
            for (family, ids) in families {
                let faces = match font_files::files(ids).await {
                    Ok(files) => Ok(files
                        .into_iter()
                        .flatten()
                        .filter_map(|file| readable(&family, file))
                        .collect()),
                    Err(error) => {
                        log::warn!("the files of {family} could not be read: {error}");
                        Err(LibraryError::Read)
                    }
                };
                read.push((family, faces));
            }
            read
        })
    }

    /// The file kept under each of `ids`, as it was added, `None` for one that cannot be read.
    pub(super) fn kept(&self, ids: Vec<String>, cx: &App) -> Task<Vec<Option<Vec<u8>>>> {
        cx.foreground_executor().spawn(async move {
            let wanted = ids.len();
            font_files::files(ids).await.unwrap_or_else(|error| {
                log::warn!("the font library's files could not be read: {error}");
                vec![None; wanted]
            })
        })
    }

    /// Keeps the faces `sources` hold.
    pub(super) fn add(&self, sources: Vec<Source>, cx: &App) -> Task<Result<Added, LibraryError>> {
        cx.foreground_executor().spawn(async move {
            let read = sources
                .into_iter()
                .map(|LocalFile { name, body, .. }| match body {
                    FileBody::Bytes(bytes) => (name, Ok(bytes.to_vec())),
                })
                .collect();
            let (adding, refused) = sort_sources(read);
            if adding.is_empty() {
                return Ok(Added {
                    refused,
                    changed: None,
                });
            }
            let changed = change(move |kept| {
                let families = adding
                    .iter()
                    .map(|(face, _)| face.info.family.clone())
                    .collect();
                let added = adding
                    .iter()
                    .map(|(face, file)| {
                        let json =
                            serde_json::to_string(face).map_err(|error| error.to_string())?;
                        Ok((face.id.clone(), json, file.clone()))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let faces = adding.into_iter().map(|(face, _)| face).collect();
                let (holding, gone) = font_library::add(&kept, faces);
                // One replaced by another of those added at once is never put.
                let added = added
                    .into_iter()
                    .filter(|(id, ..)| !gone.contains(id))
                    .collect();
                Ok((holding, gone, added, families))
            })
            .await?;
            font_files::keep().await;
            Ok(Added {
                refused,
                changed: Some(changed),
            })
        })
    }

    pub(super) fn remove(&self, family: String, cx: &App) -> Task<Result<Changed, LibraryError>> {
        cx.foreground_executor().spawn(change(move |kept| {
            let (gone, holding): (Vec<StoredFace>, Vec<StoredFace>) = kept
                .into_iter()
                .partition(|face| face.info.family == family);
            let gone = gone.into_iter().map(|face| face.id).collect();
            Ok((holding, gone, Vec::new(), BTreeSet::from([family])))
        }))
    }
}

/// The faces kept after a change, the ids of those it forgets, each it adds as
/// [`font_files::Change`] takes it, and the families it changes.
type Decided = (
    Vec<StoredFace>,
    Vec<String>,
    Vec<(String, String, Vec<u8>)>,
    BTreeSet<String>,
);

/// Makes the change `deciding` decides from the faces kept.
async fn change(
    deciding: impl FnOnce(Vec<StoredFace>) -> Result<Decided, String> + 'static,
) -> Result<Changed, LibraryError> {
    font_files::change(move |kept| {
        let (faces, gone, added, families) = deciding(read(kept)?)?;
        let sequence = WRITTEN.get() + 1;
        WRITTEN.set(sequence);
        Ok(font_files::Change {
            gone,
            added,
            answer: Changed {
                sequence,
                faces,
                families,
            },
        })
    })
    .await
    .map_err(|error| {
        log::warn!("the font library could not be written: {error}");
        LibraryError::Save
    })
}

fn read(faces: Vec<String>) -> Result<Vec<StoredFace>, String> {
    faces
        .iter()
        .map(|face| serde_json::from_str(face).map_err(|error| error.to_string()))
        .collect()
}
