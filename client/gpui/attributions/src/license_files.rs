//! Which files in a package's directory are its licence texts, decided as the TypeScript client's
//! attributions plugin decides them (`licenseFiles` in `client/packages/app/attributions/plugin.ts`);
//! `spec/attribution_license_file_vectors.json` holds the two together.

use std::path::Path;

/// The names a licence file begins with, before the end of its name or one of `-`, `.`, `_`.
const LICENSE_STEMS: [&str; 9] = [
    "licence",
    "licences",
    "license",
    "licenses",
    "copying",
    "copyright",
    "notice",
    "unlicense",
    "patents",
];

/// The extensions of files named like licences that are source code, documentation pages, or
/// data.
const NOT_TEXT_EXTENSIONS: [&str; 20] = [
    "rs", "c", "h", "cc", "cpp", "hpp", "py", "js", "mjs", "cjs", "ts", "json", "toml", "yml",
    "yaml", "htm", "html", "xml", "in", "sh",
];

/// Directories whose licence files ship in nothing: tests, examples, and the like. A name
/// beginning with `.` is one too.
const NOT_SHIPPED_DIRECTORIES: [&str; 15] = [
    "test",
    "tests",
    "testdata",
    "test-data",
    "fuzz",
    "fuzzer",
    "example",
    "examples",
    "benches",
    "benchmark",
    "benchmarks",
    "doc",
    "docs",
    "node_modules",
    "target",
];

/// Whether a file of this name is a licence text: named as one, and not source or data.
pub fn is_license_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    let named = LICENSE_STEMS.iter().any(|stem| {
        lower
            .strip_prefix(stem)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.', '_']))
    });
    named && is_text(name)
}

/// Whether a file of this name may be a text, which a file in a directory of licences is
/// whatever it is named.
pub fn is_text(name: &str) -> bool {
    let lower = name.to_lowercase();
    !NOT_TEXT_EXTENSIONS.iter().any(|extension| {
        lower
            .strip_suffix(extension)
            .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// Whether a directory of this name holds only what ships in nothing.
pub fn is_unshipped_directory(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with('.') || NOT_SHIPPED_DIRECTORIES.contains(&lower.as_str())
}

/// Whether a directory of this name holds licence texts alone, as REUSE lays them out.
pub fn is_licenses_directory(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "licences" | "licenses")
}

/// The licence files in `dir` and in its directories down to `depth`, where crates keep the C
/// sources they vendor, as `/`-separated paths relative to it, in order of their bytes.
pub fn license_files(dir: &Path, depth: usize) -> std::io::Result<Vec<String>> {
    let mut found = Vec::new();
    visit(dir, "", 0, depth, false, &mut found)?;
    Ok(found)
}

fn visit(
    path: &Path,
    relative: &str,
    level: usize,
    depth: usize,
    all: bool,
    found: &mut Vec<String>,
) -> std::io::Result<()> {
    let mut entries = std::fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let full = entry.path();
        let inner = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        // `metadata` follows a link to where it leads, as the plugin's `statSync` does.
        if std::fs::metadata(&full)?.is_dir() {
            if is_licenses_directory(&name) {
                visit(&full, &inner, level + 1, depth, true, found)?;
            } else if level < depth && !is_unshipped_directory(&name) {
                visit(&full, &inner, level + 1, depth, false, found)?;
            }
        } else if (all && is_text(&name)) || is_license_file(&name) {
            found.push(inner);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Vectors {
        #[allow(dead_code)]
        comment: String,
        files: Vec<Case>,
        directories: Vec<DirectoryCase>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Case {
        name: String,
        license_file: bool,
        text: bool,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct DirectoryCase {
        name: String,
        unshipped: bool,
        licenses: bool,
    }

    #[test]
    fn names_are_read_as_the_typescript_client_reads_them() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../spec/attribution_license_file_vectors.json"
        );
        let vectors: Vectors =
            serde_json::from_str(&std::fs::read_to_string(path).expect("the vectors are there"))
                .expect("the vectors read");
        for case in vectors.files {
            assert_eq!(
                is_license_file(&case.name),
                case.license_file,
                "{}",
                case.name
            );
            assert_eq!(is_text(&case.name), case.text, "{}", case.name);
        }
        for case in vectors.directories {
            assert_eq!(
                is_unshipped_directory(&case.name),
                case.unshipped,
                "{}",
                case.name
            );
            assert_eq!(
                is_licenses_directory(&case.name),
                case.licenses,
                "{}",
                case.name
            );
        }
    }
}
