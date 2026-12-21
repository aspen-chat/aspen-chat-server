//! Makes `icons::Icon` from `client/gpui/icons/manifest.json`, which `icons/icons.py` writes: a
//! variant for each of Phosphor's icons the TypeScript client imports or this one draws alone, and
//! each that client draws itself, a table of each one's file in each weight, and the SVGs
//! themselves, built into the binary.
//!
//! A missing file, or a weight directory that is not one of `WEIGHTS`, fails the build, since
//! either means the files on disk are not the set the manifest names.

use std::fmt::Write as _;
use std::path::Path;

/// Phosphor's weights, lightest first, as core names its directories.
const WEIGHTS: [&str; 6] = ["thin", "light", "regular", "bold", "fill", "duotone"];

/// Where each kind of icon's files are, under `icons/`.
const SOURCES: [(&str, &str); 2] = [("icons", "phosphor"), ("drawn", "drawn")];

/// The Rust source for `icons::Icon`, `icons::Weight`, and the files, from the directory holding
/// the manifest.
pub fn rust(icons: &Path) -> Result<String, String> {
    let manifest = icons.join("manifest.json");
    let text = std::fs::read_to_string(&manifest)
        .map_err(|error| format!("reading {}: {error}", manifest.display()))?;
    let manifest: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", manifest.display()))?;
    let names = |key: &str| -> Result<Vec<String>, String> {
        manifest[key]
            .as_array()
            .ok_or(format!("the manifest has no list `{key}`"))?
            .iter()
            .map(|name| {
                name.as_str()
                    .map(str::to_owned)
                    .ok_or(format!("`{key}` holds {name}, not a name"))
            })
            .collect()
    };
    let version = manifest["version"]
        .as_str()
        .ok_or("the manifest has no `version`")?;

    for (_, directory) in SOURCES {
        for entry in std::fs::read_dir(icons.join(directory))
            .map_err(|error| format!("reading icons/{directory}: {error}"))?
        {
            let name = entry.map_err(|error| error.to_string())?.file_name();
            if !WEIGHTS.iter().any(|weight| name == *weight) {
                return Err(format!(
                    "icons/{directory}/{} is none of Phosphor's weights",
                    name.to_string_lossy()
                ));
            }
        }
    }

    // (variant, Phosphor's name, directory), sorted by variant.
    let mut all = Vec::new();
    for (key, directory) in SOURCES {
        for name in names(key)? {
            all.push((pascal(&name), name, directory));
        }
    }
    all.sort();
    let mirrored = names("mirroredInRtl")?;
    let own = names("own")?;

    let mut out = String::new();
    writeln!(
        out,
        "/// An icon the app draws: each of Phosphor's the TypeScript client imports, by its name \
         there less `Icon`, each this client draws alone ({}), and each that client draws itself \
         ({}).",
        own.iter()
            .map(|name| format!("`{}`", pascal(name)))
            .collect::<Vec<_>>()
            .join(", "),
        all.iter()
            .filter(|(_, _, directory)| *directory == "drawn")
            .map(|(variant, _, _)| format!("`{variant}`"))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]\n");
    out.push_str("pub enum Icon {\n");
    for (variant, _, _) in &all {
        writeln!(out, "    {variant},").unwrap();
    }
    out.push_str("}\n\n");

    out.push_str(
        "/// Phosphor's weights, lightest first. Every icon has every weight.\n\
         #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]\n\
         pub enum Weight {\n",
    );
    for weight in WEIGHTS {
        if weight == "regular" {
            out.push_str("    #[default]\n");
        }
        writeln!(out, "    {},", pascal(weight)).unwrap();
    }
    out.push_str("}\n\n");

    writeln!(out, "impl Icon {{").unwrap();
    writeln!(out, "    pub const ALL: [Icon; {}] = [", all.len()).unwrap();
    for (variant, _, _) in &all {
        writeln!(out, "        Icon::{variant},").unwrap();
    }
    out.push_str("    ];\n\n");
    out.push_str(
        "    /// Whether the TypeScript client mirrors this icon in right-to-left text \
         (`rtl:-scale-x-100`), as an arrow that points onward does.\n\
         \x20   pub const fn mirrored_in_rtl(self) -> bool {\n",
    );
    if mirrored.is_empty() {
        out.push_str("        false\n");
    } else {
        let variants: Vec<String> = mirrored
            .iter()
            .map(|name| format!("Icon::{}", pascal(name)))
            .collect();
        writeln!(out, "        matches!(self, {})", variants.join(" | ")).unwrap();
    }
    out.push_str("    }\n\n");
    out.push_str(
        "    /// Whether the app draws this icon itself rather than taking it from Phosphor.\n",
    );
    out.push_str("    #[cfg(test)]\n    const fn drawn(self) -> bool {\n        match self {\n");
    for (variant, _, directory) in &all {
        writeln!(
            out,
            "            Icon::{variant} => {},",
            *directory == "drawn"
        )
        .unwrap();
    }
    out.push_str("        }\n    }\n\n");
    writeln!(
        out,
        "    /// Phosphor's icons that the TypeScript client does not import.\n\
         \x20   #[cfg(test)]\n    const OWN: &[Icon] = &[{}];\n}}\n",
        own.iter()
            .map(|name| format!("Icon::{}", pascal(name)))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();

    writeln!(
        out,
        "impl Weight {{\n    pub const ALL: [Weight; {}] = [{}];\n}}\n",
        WEIGHTS.len(),
        WEIGHTS
            .iter()
            .map(|weight| format!("Weight::{}", pascal(weight)))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();

    writeln!(
        out,
        "/// The `@phosphor-icons/react` release whose core commit the icons were fetched from.\n\
         #[cfg(test)]\nconst PHOSPHOR_VERSION: &str = {version:?};\n"
    )
    .unwrap();

    let mut files = Vec::new();
    writeln!(
        out,
        "/// Each icon's asset path in each weight, in `Icon` and `Weight` order.\n\
         const PATHS: [[&str; {}]; {}] = [",
        WEIGHTS.len(),
        all.len()
    )
    .unwrap();
    for (_, name, directory) in &all {
        out.push_str("    [");
        for weight in WEIGHTS {
            let file = if weight == "regular" {
                format!("{name}.svg")
            } else {
                format!("{name}-{weight}.svg")
            };
            let path = format!("{directory}/{weight}/{file}");
            let on_disk = icons.join(&path);
            if !on_disk.is_file() {
                return Err(format!(
                    "{} is missing; run client/gpui/icons/icons.py fetch",
                    on_disk.display()
                ));
            }
            write!(out, "{path:?}, ").unwrap();
            files.push((path, on_disk));
        }
        out.push_str("],\n");
    }
    out.push_str("];\n\n");

    out.push_str(
        "/// The SVG at an asset path in `PATHS`.\n\
         fn svg(path: &str) -> Option<&'static [u8]> {\n    match path {\n",
    );
    for (path, on_disk) in &files {
        let on_disk = on_disk
            .to_str()
            .ok_or_else(|| format!("{} is not UTF-8", on_disk.display()))?;
        writeln!(
            out,
            "        {path:?} => Some(include_bytes!({on_disk:?})),"
        )
        .unwrap();
    }
    out.push_str("        _ => None,\n    }\n}\n");
    Ok(out)
}

/// `arrow-bend-up-left` as `ArrowBendUpLeft`.
fn pascal(name: &str) -> String {
    name.split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}
