//! A browser's files: picked and placed in its own dialogs, and named to the engine by
//! references to what it gave (`aspen_client_io::call::CallFiles`).

use super::{Picked, Placed, Unpicked};
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_client_io::call::{CallPlace, OfferedFile};
use gpui_kit::*;

pub use aspen_client_io::call::HeldFile;

/// Asks for a file to offer; `None` when the dialog is closed without a choice.
pub(super) fn pick(io: &Io, cx: &App) -> Task<Result<Option<Picked>, Unpicked>> {
    let io = io.clone();
    cx.spawn(async move |_| match io.pick_call_file().await {
        Ok(picked) => Ok(picked.map(
            |OfferedFile {
                 reference,
                 name,
                 size,
             }| Picked {
                reference,
                name,
                size,
            },
        )),
        Err(reason) => Err(Unpicked {
            name: tr::files::no_file(),
            reason,
        }),
    })
}

/// Whether a file is asked a place for before it is received.
pub(super) fn can_place(io: &Io) -> bool {
    io.can_choose_call_place()
}

/// Asks where a file received as `name` goes, in a browser with a dialog for it; `None` when that
/// is closed without a choice.
pub(super) fn place(name: String, io: &Io, cx: &App) -> Task<Result<Option<Placed>, String>> {
    let io = io.clone();
    cx.spawn(async move |_| {
        let chosen = io.choose_call_place(name).await?;
        Ok(chosen.map(|CallPlace { reference, held }| Placed { reference, held }))
    })
}
