//! A desktop's files: picked and placed in the system's dialogs, and named to the engine by their
//! paths as text.

use super::{Picked, Placed, Unpicked};
use aspen_client_core::i18n::tr;
use aspen_client_io::{Io, SaveFailure};
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// What this app's calls offer and where they save, in place of the system's pickers, which the
/// drivers set so a call they drive opens no picker on the desktop they run on: the file each
/// offer is of, and the folder each accepted file is saved in, under its safe name.
#[derive(Clone)]
pub struct CallFilePicker {
    pub offered: PathBuf,
    pub saved_in: PathBuf,
}

impl Global for CallFilePicker {}

/// Asks for a file to offer: the system's picker, or what `CallFilePicker` names; `None` when it
/// is closed without a choice. Its size is read off the window's thread.
pub(super) fn pick(_: &Io, cx: &App) -> Task<Result<Option<Picked>, Unpicked>> {
    let named = cx
        .try_global::<CallFilePicker>()
        .map(|picker| picker.offered.clone());
    let picked = named.is_none().then(|| {
        cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        })
    });
    cx.spawn(async move |cx| {
        let path = match picked {
            None => named,
            Some(picked) => match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    return Err(Unpicked {
                        name: tr::files::no_file(),
                        reason: error.to_string(),
                    });
                }
            },
        };
        let Some(path) = path else {
            return Ok(None);
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (reference, read) = (as_text(&path), path);
        let size = cx
            .background_spawn(async move { std::fs::metadata(&read).map(|read| read.len()) })
            .await;
        match (reference, size) {
            (Ok(reference), Ok(size)) => Ok(Some(Picked {
                reference,
                name,
                size,
            })),
            (Err(reason), _) => Err(Unpicked { name, reason }),
            (_, Err(error)) => Err(Unpicked {
                name,
                reason: error.to_string(),
            }),
        }
    })
}

/// A received file waiting to be saved: none does here, where each is written where the user chose
/// as it arrives.
pub enum HeldFile {}

impl HeldFile {
    pub fn save(&self) -> Result<(), SaveFailure> {
        match *self {}
    }
}

/// Whether a file is asked a place for before it is received.
pub(super) fn can_place(_: &Io) -> bool {
    true
}

/// Asks where a file received as `name` goes, starting in the user's downloads: the system's
/// picker, or the folder `CallFilePicker` names; `None` when it is closed without a choice.
pub(super) fn place(name: String, _: &Io, cx: &App) -> Task<Result<Option<Placed>, String>> {
    if let Some(picker) = cx.try_global::<CallFilePicker>() {
        return Task::ready(placed(&picker.saved_in.join(&name)));
    }
    let start = dirs::download_dir()
        .or_else(std::env::home_dir)
        .unwrap_or_default();
    let picked = cx.prompt_for_new_path(&start, Some(&name));
    cx.spawn(async move |_| match picked.await {
        Ok(Ok(Some(path))) => placed(&path),
        Ok(Ok(None)) | Err(_) => Ok(None),
        Ok(Err(error)) => Err(error.to_string()),
    })
}

fn placed(path: &Path) -> Result<Option<Placed>, String> {
    as_text(path).map(|reference| {
        Some(Placed {
            reference,
            held: None,
        })
    })
}

/// `path` as the engine is told it; one that is not text cannot be named to it.
fn as_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(tr::context_menu::unreadable_file)
}
