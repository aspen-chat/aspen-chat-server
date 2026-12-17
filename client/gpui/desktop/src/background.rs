//! The desktop shell's side of running in the background (`aspen_gpui::background`):
//! `background.json` in the profile, the tray on Linux (`tray`) and the Dock on macOS, and
//! opening at sign-in through the XDG autostart entry (`autostart`) or macOS's login items
//! (`login_item`).

use aspen_gpui::background::{Keeper, Kept, Shell, Tray, TrayAction};
use futures::channel::mpsc;
use std::cell::Cell;
use std::path::{Path, PathBuf};

pub struct DesktopShell {
    /// `background.json`, or `None` when the profile has no directory, and nothing is kept past
    /// this run.
    file: Option<PathBuf>,
    kept: Cell<Kept>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    tray: crate::tray::TrayIcon,
}

impl DesktopShell {
    /// The shell for the profile in `data_dir`, whose tray sends what it is asked to `actions`.
    pub fn new(
        data_dir: Option<&Path>,
        actions: mpsc::UnboundedSender<TrayAction>,
    ) -> DesktopShell {
        let file = data_dir.map(|dir| dir.join("background.json"));
        let kept = file.as_deref().map(read).unwrap_or_default();
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        drop(actions);
        DesktopShell {
            file,
            kept: Cell::new(kept),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            tray: crate::tray::TrayIcon::new(actions),
        }
    }
}

/// What `background.json` holds, read leniently as the Electron app reads its own: closing hides
/// the window unless it says `false`, and the reader has been told only if it says `true`.
fn parse(bytes: &[u8]) -> Kept {
    let Ok(serde_json::Value::Object(kept)) = serde_json::from_slice(bytes) else {
        return Kept::default();
    };
    Kept {
        hide_on_close: kept.get("hideOnClose") != Some(&serde_json::Value::Bool(false)),
        told: kept.get("told") == Some(&serde_json::Value::Bool(true)),
    }
}

fn read(file: &Path) -> Kept {
    match std::fs::read(file) {
        Ok(bytes) => parse(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Kept::default(),
        Err(error) => {
            log::error!(
                "{}: {error}; keeping the app running as by default",
                file.display()
            );
            Kept::default()
        }
    }
}

fn written(kept: Kept) -> Vec<u8> {
    let Kept {
        hide_on_close,
        told,
    } = kept;
    serde_json::to_vec(&serde_json::json!({ "hideOnClose": hide_on_close, "told": told }))
        .expect("booleans serialize")
}

/// Whether this build offers opening at sign-in on Linux: an installed one, since a development
/// build would register an executable `cargo` replaces, and not the Flatpak, whose autostart the
/// Background portal keeps. On macOS any app bundle offers it (`login_item`), since the login
/// item is the bundle, which `desktop/macos/bundle.py` rebuilds where it was.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn login_choosable() -> bool {
    !cfg!(debug_assertions) && std::env::var_os("FLATPAK_ID").is_none()
}

impl Shell for DesktopShell {
    fn kept(&self) -> Kept {
        self.kept.get()
    }

    fn keep(&self, kept: Kept) {
        self.kept.set(kept);
        let Some(file) = &self.file else {
            return;
        };
        if let Err(error) = aspen_client_io::native_profile::replace(file, &written(kept)) {
            log::error!(
                "{}: {error}; this change lasts until the app closes",
                file.display()
            );
        }
    }

    fn keeper(&self) -> Option<Keeper> {
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            Some(Keeper::Tray)
        } else if cfg!(target_os = "macos") {
            Some(Keeper::Dock)
        } else {
            None
        }
    }

    fn show_tray(&self, tray: &Tray) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.tray.show(tray);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = tray;
    }

    fn opens_at_login(&self) -> Option<bool> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return login_choosable()
            .then(crate::autostart::file)
            .flatten()
            .map(|file| crate::autostart::is_set(&file));
        #[cfg(target_os = "macos")]
        return crate::login_item::is_set();
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
        None
    }

    fn set_opens_at_login(&self, open: bool) -> Result<(), String> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let file = crate::autostart::file().ok_or("there is no home directory")?;
            crate::autostart::set(&file, open, aspen_client_io::native_profile::APP_NAME)
                .map_err(|error| format!("{}: {error}", file.display()))
        }
        #[cfg(target_os = "macos")]
        return crate::login_item::set(open);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
        {
            let _ = open;
            Err("this platform's sign-in items are not written yet".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_electron_app_reads() {
        let kept = |hide_on_close, told| Kept {
            hide_on_close,
            told,
        };
        assert_eq!(parse(b""), kept(true, false));
        assert_eq!(parse(b"[]"), kept(true, false));
        assert_eq!(parse(b"{}"), kept(true, false));
        assert_eq!(parse(br#"{"hideOnClose":false}"#), kept(false, false));
        assert_eq!(parse(br#"{"hideOnClose":0,"told":1}"#), kept(true, false));
        assert_eq!(
            parse(br#"{"hideOnClose":true,"told":true}"#),
            kept(true, true)
        );
        assert_eq!(parse(br#"{"told":true,"other":3}"#), kept(true, true));
    }

    #[test]
    fn reads_back_what_it_writes() {
        for hide_on_close in [false, true] {
            for told in [false, true] {
                let kept = Kept {
                    hide_on_close,
                    told,
                };
                assert_eq!(parse(&written(kept)), kept);
            }
        }
    }
}
