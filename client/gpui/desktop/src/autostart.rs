//! The XDG autostart entry that opens the app, hidden, when the reader signs in to a Linux
//! desktop: `aspen-gpui.desktop` under `$XDG_CONFIG_HOME/autostart` (or `~/.config/autostart`),
//! naming the AppImage or the executable. The entry is written as the Electron app's
//! `autostartEntry.ts` writes its own, which `spec/autostart_entry_vectors.json` holds both to.

use std::path::{Path, PathBuf};

/// The argument a launch at sign-in carries, which keeps the window hidden.
pub const BACKGROUND_ARG: &str = "--background";

/// The entry's file name, the app's id (`APP_ID`).
fn file_name() -> String {
    format!("{}.desktop", crate::APP_ID)
}

/// One argument of an `Exec` key, quoted as the Desktop Entry Specification asks: inside double
/// quotes, with `"`, `` ` ``, `$`, and `\` escaped by a backslash. `%` starts a field code
/// anywhere in the key, so it is doubled.
fn exec_argument(argument: &str) -> String {
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('"');
    for character in argument.chars() {
        match character {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(character);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// The entry for `executable`, named `name` in the session's list of what starts with it and
/// shown with the icon named `icon`. The escapes of a string value (`\s`, `\n`, `\t`, `\r`,
/// `\\`) apply to `Exec` after its own quoting, so each backslash the quoting wrote is doubled
/// again.
pub fn entry(executable: &str, name: &str, icon: &str) -> String {
    let exec = format!("{} {BACKGROUND_ARG}", exec_argument(executable)).replace('\\', "\\\\");
    let label = name.replace(['\r', '\n'], " ");
    format!(
        "[Desktop Entry]\nType=Application\nName={label}\nExec={exec}\nIcon={icon}\n\
         Terminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// Where the entry is kept: under `XDG_CONFIG_HOME` when it is set to an absolute path, as the
/// XDG Base Directory Specification asks, and otherwise `~/.config`.
pub fn file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".config")))?;
    Some(config.join("autostart").join(file_name()))
}

/// The program the entry starts: the AppImage, which runs from a mount that changes each
/// launch, or this executable.
fn executable() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(image) => Ok(PathBuf::from(image)),
        None => std::env::current_exe(),
    }
}

/// Whether the app opens at sign-in: whether the entry is there, as the reader may have removed
/// it through the desktop's own settings.
pub fn is_set(file: &Path) -> bool {
    file.exists()
}

/// Writes the entry, or removes it.
pub fn set(file: &Path, open: bool, name: &str) -> std::io::Result<()> {
    if !open {
        return match std::fs::remove_file(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            done => done,
        };
    }
    let executable = executable()?;
    let Some(executable) = executable.to_str() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is not UTF-8", executable.display()),
        ));
    };
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    // The packages install the app's icons under its id (`desktop/linux/package.py`).
    std::fs::write(file, entry(executable, name, crate::APP_ID))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn writes_the_entries_the_vector_file_holds() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../../spec/autostart_entry_vectors.json"
        ))
        .expect("the vector file is JSON");
        let cases = vectors["cases"].as_array().expect("cases");
        assert!(!cases.is_empty());
        for case in cases {
            let text = |key: &str| case[key].as_str().expect(key).to_owned();
            assert_eq!(
                entry(&text("executable"), &text("name"), &text("icon")),
                text("entry"),
                "{}",
                text("description")
            );
        }
    }

    #[test]
    fn sets_and_clears_the_entry() {
        let directory = std::env::temp_dir().join(format!(
            "aspen-autostart-test-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        let file = directory.join("autostart").join(file_name());
        assert!(!is_set(&file));
        set(&file, true, "Aspen GPUI").expect("written");
        assert!(is_set(&file));
        let written = std::fs::read_to_string(&file).expect("read");
        assert!(
            written.contains(&format!(" {BACKGROUND_ARG}\n")),
            "{written}"
        );
        assert!(
            written.contains(&format!("\nIcon={}\n", crate::APP_ID)),
            "{written}"
        );
        set(&file, false, "Aspen GPUI").expect("removed");
        assert!(!is_set(&file));
        set(&file, false, "Aspen GPUI").expect("removing twice");
        std::fs::remove_dir_all(directory).expect("cleaned up");
    }
}
