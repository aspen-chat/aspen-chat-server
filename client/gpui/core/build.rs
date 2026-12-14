//! Generates the client's view of the string catalogue the TypeScript client holds
//! (`client/packages/app/src/i18n/locales/`): the languages it has, the catalogues themselves
//! (included as written), and a function per string, typed by the arguments its English template
//! takes, so a string the catalogue lacks, or an argument it does not take, fails to compile.
//! Also the emoji the picker offers, from the TypeScript client's picker's data (`build/emoji.rs`).

#[path = "build/emoji.rs"]
mod emoji;

#[path = "src/i18n/icu.rs"]
#[allow(dead_code)]
mod icu;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const LOCALES: &str = "../../packages/app/src/i18n/locales";

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let locales = manifest.join(LOCALES);
    println!("cargo::rerun-if-changed={}", locales.display());

    let mut tags: Vec<String> = std::fs::read_dir(&locales)
        .unwrap_or_else(|e| panic!("reading {}: {e}", locales.display()))
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "json").then(|| path.file_stem()?.to_str().map(str::to_owned))?
        })
        .collect();
    tags.sort();
    for tag in &tags {
        println!(
            "cargo::rerun-if-changed={}",
            locales.join(format!("{tag}.json")).display()
        );
    }
    assert!(
        tags.iter().any(|t| t == "en"),
        "{} has no en.json",
        locales.display()
    );

    let english: serde_json::Value = read_json(&locales.join("en.json"));
    let mut out = String::new();
    writeln!(
        out,
        "/// Every catalogue on disk, English first: `(tag, JSON as written)`.\n\
         pub(crate) static CATALOGUES: &[(&str, &str)] = &["
    )
    .unwrap();
    let ordered =
        std::iter::once("en").chain(tags.iter().map(String::as_str).filter(|t| *t != "en"));
    for tag in ordered {
        let path = locales.join(format!("{tag}.json"));
        writeln!(
            out,
            "    ({tag:?}, include_str!({:?})),",
            path.display().to_string()
        )
        .unwrap();
    }
    writeln!(out, "];\n").unwrap();

    let mut module = Module::default();
    collect(&english, &mut Vec::new(), &mut module);
    writeln!(
        out,
        "/// Every string of the catalogue, by the path of its key in `en.json`: a function writing\n\
         /// it in the language shown, taking the arguments its English template names.\n\
         #[allow(clippy::all, non_snake_case, dead_code)]\npub mod tr {{"
    )
    .unwrap();
    module.write(&mut out, 1);
    writeln!(out, "}}").unwrap();

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("catalogue.rs"), out).unwrap();

    println!("cargo::rerun-if-changed=build/emoji.rs");
    for read in emoji::generate(&manifest, &out_dir) {
        println!("cargo::rerun-if-changed={}", read.display());
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[derive(Default)]
struct Module {
    strings: BTreeMap<String, (String, String)>,
    children: BTreeMap<String, Module>,
}

fn collect(value: &serde_json::Value, path: &mut Vec<String>, module: &mut Module) {
    let serde_json::Value::Object(entries) = value else {
        panic!("en.json: {} is not an object", path.join("."));
    };
    for (key, value) in entries {
        path.push(key.clone());
        match value {
            serde_json::Value::String(template) => {
                module
                    .strings
                    .insert(key.clone(), (path.join("."), template.clone()));
            }
            serde_json::Value::Object(_) => {
                collect(value, path, module.children.entry(key.clone()).or_default());
            }
            other => panic!("en.json: {} is {other}, not a string", path.join(".")),
        }
        path.pop();
    }
}

impl Module {
    fn write(&self, out: &mut String, depth: usize) {
        let indent = "    ".repeat(depth);
        for (name, child) in &self.children {
            writeln!(out, "{indent}pub mod {} {{", ident(&snake(name))).unwrap();
            child.write(out, depth + 1);
            writeln!(out, "{indent}}}").unwrap();
        }
        for (name, (key, template)) in &self.strings {
            let mut arguments = Vec::new();
            match icu::parse(template) {
                Ok(parsed) => icu::arguments(&parsed.elements, &mut arguments),
                Err(error) => panic!(
                    "en.json: {key} is not valid MessageFormat at byte {}: {}",
                    error.offset, error.reason
                ),
            }
            let doc = template.replace('\n', " ");
            writeln!(out, "{indent}/// {doc}").unwrap();
            // A key with no letters (`files.validity.1800`) would name its constant as its
            // function; such a constant is `KEY_1800`.
            let constant = snake(name).to_uppercase();
            let constant = if constant == snake(name) {
                format!("KEY{constant}")
            } else {
                constant
            };
            writeln!(
                out,
                "{indent}pub const {constant}: crate::i18n::Key = crate::i18n::Key({key:?});"
            )
            .unwrap();
            let params: Vec<String> = arguments
                .iter()
                .map(|(arg, how)| {
                    let ty = match how {
                        icu::Use::Text => "impl ::std::fmt::Display",
                        icu::Use::Number => "impl crate::i18n::IntoNumber",
                    };
                    format!("{}: {ty}", ident(&snake(arg)))
                })
                .collect();
            let values: Vec<String> = arguments
                .iter()
                .map(|(arg, how)| {
                    let make = match how {
                        icu::Use::Text => "crate::i18n::Value::text",
                        icu::Use::Number => "crate::i18n::Value::number",
                    };
                    format!("({arg:?}, {make}({}))", ident(&snake(arg)))
                })
                .collect();
            writeln!(out, "{indent}/// {doc}").unwrap();
            writeln!(
                out,
                "{indent}pub fn {}({}) -> String {{ crate::i18n::format(crate::i18n::Key({key:?}), &[{}]) }}",
                ident(&snake(name)),
                params.join(", "),
                values.join(", ")
            )
            .unwrap();
        }
    }
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let after_lower =
                i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let before_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let after_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
            if after_lower || (after_upper && before_lower) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else",
        "enum", "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match",
        "mod", "move", "mut", "pub", "ref", "return", "static", "struct", "super", "trait", "true",
        "try", "type", "unsafe", "use", "where", "while", "yield", "abstract", "become", "do",
        "final", "macro", "override", "priv", "typeof", "unsized", "virtual",
    ];
    if name == "self" || name == "Self" {
        format!("{name}_")
    } else if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_owned()
    }
}
