//! The files a build script has the web build serve beside the app, which `web/build.py` copies from
//! `served.json` in its `OUT_DIR`. Browsers keep what is under `/assets/` for good, so the name of
//! each file there says what it holds.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

/// What each file served is a copy of, by its path from the page's root.
#[derive(Default)]
pub struct Served(BTreeMap<String, PathBuf>);

impl Served {
    /// Serves `file` in `directory` (a path ending in `/`) of `/assets/`, and answers the name it is
    /// given there: its own, with a digest of its contents.
    pub fn add(&mut self, directory: &str, file: &Path) -> Result<String, String> {
        let bytes = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
        let mut digest = DefaultHasher::new();
        bytes.hash(&mut digest);
        let part = |part: Option<&std::ffi::OsStr>| {
            part.and_then(|part| part.to_str())
                .map(str::to_owned)
                .ok_or_else(|| format!("{} is not named as a file served is", file.display()))
        };
        let (stem, extension) = (part(file.file_stem())?, part(file.extension())?);
        let name = format!("{stem}-{:016x}.{extension}", digest.finish());
        self.0
            .insert(format!("assets/{directory}{name}"), file.to_owned());
        Ok(name)
    }

    /// Serves `file` at the page's root, as `name`, which browsers ask about on every load.
    pub fn add_to_root(&mut self, name: &str, file: &Path) {
        self.0.insert(name.to_owned(), file.to_owned());
    }

    pub fn write(&self, out: &Path) -> Result<(), String> {
        let listing = serde_json::to_string_pretty(&self.0).map_err(|error| error.to_string())?;
        std::fs::write(out.join("served.json"), listing).map_err(|error| error.to_string())
    }
}
