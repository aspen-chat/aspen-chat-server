//! Rules of the app's own code (`src/`) that the compiler does not hold, checked by parsing each
//! source file whole, and the rule its build script holds the client's version to.

#[path = "../build/version.rs"]
mod version;

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens as _;
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};
use syn::{BinOp, ExprBinary, ExprLet, ExprMatch, Macro, Pat};

fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The app's sources, each parsed, with its path under `src/`.
fn parsed() -> Vec<(PathBuf, syn::File)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    sources(&src, &mut found);
    assert!(found.len() > 50, "the app's sources were not found");
    found
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let file = syn::parse_file(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            (path.strip_prefix(&src).unwrap().to_path_buf(), file)
        })
        .collect()
}

/// Every enum of the call engine's state (`voice_client::state`), read from its source.
fn engine_state_enums() -> Vec<String> {
    let state = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../voice_client/src/state.rs");
    let file = syn::parse_file(&std::fs::read_to_string(&state).unwrap()).unwrap();
    let enums: Vec<String> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(item) => Some(item.ident.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        enums.iter().any(|name| name == "CallStatus"),
        "the engine's state enums were not found in {}",
        state.display()
    );
    enums
}

/// Whether `tokens` name one of `names` anywhere within them, bare or as `state::{name}`; a name
/// under another path (`std::io::ErrorKind`) is another type.
fn names_any(tokens: TokenStream, names: &[String]) -> bool {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    trees.iter().enumerate().any(|(at, tree)| match tree {
        TokenTree::Ident(ident) => {
            let qualifier = match at.checked_sub(3).map(|at| &trees[at..at + 3]) {
                Some(
                    [
                        TokenTree::Ident(qualifier),
                        TokenTree::Punct(first),
                        TokenTree::Punct(second),
                    ],
                ) if first.as_char() == ':' && second.as_char() == ':' => {
                    Some(qualifier.to_string())
                }
                _ => None,
            };
            names.iter().any(|name| ident == name)
                && qualifier.is_none_or(|qualifier| qualifier == "state")
        }
        TokenTree::Group(group) => names_any(group.stream(), names),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

/// Where the app decides on an engine state enum by fewer than all its variants: a comparison
/// with one variant, `matches!`, `if let`, or a `match` with an arm for the rest.
struct PartialMappings<'a> {
    enums: &'a [String],
    file: &'a Path,
    found: Vec<String>,
}

impl PartialMappings<'_> {
    fn report(&mut self, tokens: TokenStream, what: &str) {
        let line = tokens
            .clone()
            .into_iter()
            .next()
            .map_or(0, |tree| tree.span().start().line);
        self.found
            .push(format!("{}:{line}: {what}", self.file.display()));
    }
}

impl<'ast> Visit<'ast> for PartialMappings<'_> {
    fn visit_expr_binary(&mut self, binary: &'ast ExprBinary) {
        let compares = matches!(binary.op, BinOp::Eq(_) | BinOp::Ne(_));
        if compares
            && (names_any(binary.left.to_token_stream(), self.enums)
                || names_any(binary.right.to_token_stream(), self.enums))
        {
            self.report(
                binary.to_token_stream(),
                "compares an engine state with one variant; match every variant by name",
            );
        }
        visit::visit_expr_binary(self, binary);
    }

    fn visit_expr_let(&mut self, binding: &'ast ExprLet) {
        if names_any(binding.pat.to_token_stream(), self.enums) {
            self.report(
                binding.to_token_stream(),
                "`if let` on an engine state; match every variant by name",
            );
        }
        visit::visit_expr_let(self, binding);
    }

    fn visit_macro(&mut self, called: &'ast Macro) {
        if called.path.is_ident("matches") && names_any(called.tokens.clone(), self.enums) {
            self.report(
                called.to_token_stream(),
                "`matches!` on an engine state; match every variant by name",
            );
        }
        visit::visit_macro(self, called);
    }

    fn visit_expr_match(&mut self, decided: &'ast ExprMatch) {
        let names = decided
            .arms
            .iter()
            .any(|arm| names_any(arm.pat.to_token_stream(), self.enums));
        let rest = decided.arms.iter().any(|arm| match &arm.pat {
            Pat::Wild(_) => true,
            // A binding, which takes whatever is left; `None` and other unit variants are
            // capitalised, as Rust names them.
            Pat::Ident(binding) => {
                binding.subpat.is_none()
                    && binding
                        .ident
                        .to_string()
                        .starts_with(|first: char| first.is_lowercase() || first == '_')
            }
            _ => false,
        });
        if names && rest {
            self.report(
                decided.to_token_stream(),
                "an arm stands for the engine state's other variants; name each",
            );
        }
        visit::visit_expr_match(self, decided);
    }
}

/// Every engine state variant is mapped by name with no wildcard (`native-calls.md`), so a
/// variant the engine adds is decided wherever the app reads its state before it builds.
#[test]
fn engine_states_are_mapped_by_name() {
    let enums = engine_state_enums();
    let mut found = Vec::new();
    for (path, file) in parsed() {
        let mut visitor = PartialMappings {
            enums: &enums,
            file: &path,
            found: Vec::new(),
        };
        visitor.visit_file(&file);
        found.extend(visitor.found);
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// Finds `cfg!(calls)`, asking whether this build makes calls.
struct AsksForCalls {
    file: PathBuf,
    found: Vec<String>,
}

impl<'ast> Visit<'ast> for AsksForCalls {
    fn visit_macro(&mut self, called: &'ast Macro) {
        if called.path.is_ident("cfg") && names_any(called.tokens.clone(), &["calls".to_owned()]) {
            let line = called.path.segments[0].ident.span().start().line;
            self.found.push(format!("{}:{line}", self.file.display()));
        }
        visit::visit_macro(self, called);
    }
}

/// What calls differ in is read from `calls::CAPABILITIES` (`native-calls.md`'s capabilities),
/// which the call engine answers (`calls::engine::CallEngine::CAPABILITIES`), never by asking
/// whether the build makes calls, `calls/mod.rs` included.
#[test]
fn call_capabilities_are_read_from_the_calls() {
    let mut found = Vec::new();
    for (path, file) in parsed() {
        let mut visitor = AsksForCalls {
            file: path,
            found: Vec::new(),
        };
        visitor.visit_file(&file);
        found.extend(visitor.found);
    }
    assert!(
        found.is_empty(),
        "read calls::CAPABILITIES rather than cfg!(calls): {found:#?}"
    );
}

#[test]
fn a_release_version_is_what_the_typescript_client_says() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/client_version_vectors.json");
    let vectors: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for (key, released) in [("versions", true), ("refused", false)] {
        let texts = vectors[key].as_array().unwrap();
        assert!(!texts.is_empty(), "{} has no {key}", path.display());
        for text in texts {
            let text = text.as_str().unwrap();
            assert_eq!(version::is_release(text), released, "{text:?}");
        }
    }
}
