//! The files a build script has the web build serve beside the app, under `/assets/`, which
//! `web/build.py` copies from `served.json` in its `OUT_DIR`. Browsers keep what is under
//! `/assets/` for good, so each file's name says what it holds.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

/// What each file served is a copy of, by its path under `/assets/`.
#[derive(Default)]
pub struct Served(BTreeMap<String, PathBuf>);

impl Served {
    /// Serves `file` in `directory` (`""`, or a path ending in `/`), and answers the name it is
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
        self.0.insert(format!("{directory}{name}"), file.to_owned());
        Ok(name)
    }

    pub fn write(&self, out: &Path) -> Result<(), String> {
        let listing = serde_json::to_string_pretty(&self.0).map_err(|error| error.to_string())?;
        std::fs::write(out.join("served.json"), listing).map_err(|error| error.to_string())
    }
}
