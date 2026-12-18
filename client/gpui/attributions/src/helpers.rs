//! The programs the desktop app ships beside its executable (`client/gpui/desktop/helpers.json`),
//! which its build script lists the crates of and the Linux packages are laid out from
//! (`client/gpui/desktop/linux/package.py`), so the two cannot name different helpers.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The list's path from the repository's root.
pub const LIST: &str = "client/gpui/desktop/helpers.json";

/// A program shipped beside the app.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Helper {
    /// Its file name beside the app's executable, without the system's executable suffix.
    pub executable: String,
    /// The Cargo package whose binary it is.
    pub package: String,
    /// The directory of the Cargo workspace that builds it, from the repository's root.
    pub workspace: PathBuf,
    /// The `target_os` values whose builds ship it.
    pub systems: Vec<String>,
}

#[derive(Deserialize)]
struct List {
    helpers: Vec<Helper>,
}

/// The helpers a build for `target_os` ships, read from the list in the checkout at
/// `repository`.
pub fn read(repository: &Path, target_os: &str) -> Result<Vec<Helper>, String> {
    Ok(all(repository)?
        .into_iter()
        .filter(|helper| helper.systems.iter().any(|system| system == target_os))
        .collect())
}

/// Every helper the list names, whichever systems ship it.
pub fn all(repository: &Path) -> Result<Vec<Helper>, String> {
    let path = repository.join(LIST);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    parse(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn parse(text: &str) -> Result<Vec<Helper>, String> {
    let list: List = serde_json::from_str(text).map_err(|error| error.to_string())?;
    Ok(list.helpers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    #[test]
    fn each_helper_is_built_by_a_workspace_of_the_checkout() {
        let helpers = all(&repository()).expect("the list reads");
        assert!(!helpers.is_empty());
        for helper in helpers {
            let manifest = repository().join(&helper.workspace).join("Cargo.toml");
            assert!(manifest.is_file(), "{} is not there", manifest.display());
            assert!(
                !helper.systems.is_empty(),
                "{} ships nowhere",
                helper.executable
            );
        }
    }

    #[test]
    fn the_phones_ship_no_helper() {
        for os in ["ios", "android"] {
            assert!(read(&repository(), os).expect("the list reads").is_empty());
        }
    }

    #[test]
    fn a_list_that_does_not_read_is_refused() {
        assert!(parse("{\"helpers\": [{\"executable\": 1}]}").is_err());
    }
}
