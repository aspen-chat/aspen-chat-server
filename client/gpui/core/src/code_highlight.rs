//! Code highlighted as the TypeScript client highlights it (`CodeBlock.tsx`, `highlighter.ts`),
//! for code blocks and code files: by the language a fence names or a file's extension, never
//! guessed, and not at all past [`MAX_HIGHLIGHT_LENGTH`].
//!
//! That client highlights with highlight.js and colours its token classes from the code palette
//! (`styles.css`); this one parses with syntect over bat's grammars (`two-face`) and sorts the
//! TextMate scopes it names into the same six colours, [`CodeToken`]. The languages are those
//! both have, listed once in [`LANGUAGES`] by highlight.js's names and aliases, and
//! `spec/code_highlight_vectors.json` holds the two to the same names and to the same colours on
//! the tokens of a few languages.

use std::ops::Range;
use std::sync::LazyLock;
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// The longest block, in UTF-16 code units, that is highlighted (`MAX_HIGHLIGHT_LENGTH`): a
/// grammar can take most of a second over a few kilobytes written to slow it.
pub const MAX_HIGHLIGHT_LENGTH: usize = 4096;

/// The colours of the code palette a token takes (`--color-code-*`), each standing for the
/// highlight.js classes `styles.css` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeToken {
    /// `keyword`, `literal`, `selector-tag`, `doctag`, `strong`.
    Keyword,
    /// `string`, `regexp`, `addition`, `char.escape`.
    String,
    /// `comment`, `quote`, `deletion`, drawn in italics.
    Comment,
    /// `number`, `symbol`, `bullet`, `link`.
    Number,
    /// `title`, `type`, `class`, `section`, `built_in`.
    Type,
    /// `attr`, `attribute`, `variable`, `meta`, `name`, `property`, `params`, and the selectors'.
    Attr,
}

/// The languages highlighted, each the syntect grammar named first and the names a fence or a
/// file's extension calls it by: highlight.js's name and aliases for the language, and the
/// names `highlighter.ts`'s `ALIASES` adds. A name highlight.js knows that is missing here has
/// no grammar among bat's, and stays plain.
pub const LANGUAGES: &[(&str, &[&str])] = &[
    ("ActionScript", &["actionscript", "as"]),
    ("Ada", &["ada"]),
    ("Apache Conf", &["apache", "apacheconf"]),
    ("AppleScript", &["applescript", "osascript"]),
    ("AsciiDoc (Asciidoctor)", &["asciidoc", "adoc"]),
    ("Assembly (x86_64)", &["x86asm"]),
    ("AWK", &["awk"]),
    ("Batch File", &["dos", "bat", "batch", "cmd"]),
    ("Bourne Again Shell (bash)", &["bash", "sh", "zsh"]),
    ("C", &["c", "h"]),
    ("C#", &["csharp", "cs", "c#"]),
    (
        "C++",
        &["cpp", "cc", "c++", "h++", "hpp", "hh", "hxx", "cxx"],
    ),
    ("Clojure", &["clojure", "clj", "edn"]),
    ("CMake", &["cmake", "cmake.in"]),
    ("CoffeeScript", &["coffeescript", "coffee", "cson", "iced"]),
    ("Crystal", &["crystal", "cr"]),
    ("CSS", &["css"]),
    ("D", &["d"]),
    ("Dart", &["dart"]),
    ("Diff", &["diff", "patch"]),
    ("Dockerfile", &["dockerfile", "docker"]),
    ("Elixir", &["elixir", "ex", "exs"]),
    ("Elm", &["elm"]),
    ("Erlang", &["erlang", "erl"]),
    ("F#", &["fsharp", "fs", "f#"]),
    ("Fortran (Modern)", &["fortran", "f90", "f95"]),
    ("GLSL", &["glsl"]),
    ("Go", &["go", "golang"]),
    ("GraphQL", &["graphql", "gql"]),
    ("Groovy", &["groovy"]),
    ("Haskell", &["haskell", "hs"]),
    ("HTML", &["html", "xhtml", "htm"]),
    ("HTML (Rails)", &["erb"]),
    ("HTML (Twig)", &["twig", "craftcms"]),
    ("HTTP Request and Response", &["http", "https"]),
    ("INI", &["ini"]),
    ("Java", &["java"]),
    ("Java Properties", &["properties"]),
    ("Java Server Page (JSP)", &["jsp"]),
    ("JavaScript", &["javascript", "js", "jsx", "mjs", "cjs"]),
    ("Jinja2", &["django", "jinja"]),
    ("JSON", &["json", "jsonc", "json5"]),
    ("Julia", &["julia", "jl"]),
    ("Kotlin", &["kotlin", "kt", "kts", "ktm", "ktx"]),
    ("LaTeX", &["latex", "tex"]),
    ("Less", &["less"]),
    ("Lisp", &["lisp"]),
    ("LLVM", &["llvm"]),
    ("Lua", &["lua", "pluto"]),
    ("Makefile", &["makefile", "mk", "mak", "make"]),
    ("Markdown", &["markdown", "md", "mkdown", "mkd"]),
    ("MATLAB", &["matlab"]),
    ("nginx", &["nginx", "nginxconf"]),
    ("Nim", &["nim"]),
    ("Nix", &["nix", "nixos"]),
    ("NSIS", &["nsis"]),
    ("Objective-C", &["objectivec", "objc", "obj-c"]),
    ("Objective-C++", &["mm", "obj-c++", "objective-c++"]),
    ("Pascal", &["delphi", "dpr", "dfm", "pas", "pascal"]),
    ("Perl", &["perl", "pl", "pm"]),
    ("PHP", &["php"]),
    ("Protocol Buffer", &["protobuf", "proto"]),
    ("Puppet", &["puppet", "pp"]),
    ("Python", &["python", "py", "gyp", "ipython"]),
    ("QML", &["qml", "qt"]),
    ("R", &["r"]),
    ("Ruby", &["ruby", "rb", "gemspec", "podspec", "thor", "irb"]),
    ("Ruby Haml", &["haml"]),
    ("Rust", &["rust", "rs"]),
    ("Scala", &["scala"]),
    ("SCSS", &["scss"]),
    ("SML", &["sml"]),
    ("SQL", &["sql", "pgsql", "postgres", "postgresql"]),
    ("Stylus", &["stylus", "styl"]),
    ("Swift", &["swift"]),
    ("Tcl", &["tcl", "tk"]),
    ("TOML", &["toml"]),
    ("TypeScript", &["typescript", "ts", "mts", "cts"]),
    ("TypeScriptReact", &["tsx"]),
    ("Verilog", &["verilog", "v"]),
    ("VimL", &["vim"]),
    (
        "XML",
        &[
            "xml", "rss", "atom", "xjb", "xsd", "xsl", "plist", "wsf", "svg",
        ],
    ),
    ("YAML", &["yaml", "yml"]),
];

/// bat's grammars, read the first time anything is highlighted, which takes tens of
/// milliseconds; a session that shows no code never reads them.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// The grammar for `language` as a fence or a file's extension names it, matched whole and
/// without regard to case, as highlight.js looks a name up; `None` for one it is not given.
fn syntax(language: &str) -> Option<&'static SyntaxReference> {
    let name = language.trim().to_lowercase();
    let (grammar, _) = LANGUAGES
        .iter()
        .find(|(_, names)| names.contains(&name.as_str()))?;
    SYNTAXES.find_syntax_by_name(grammar)
}

/// Whether code in `language` is highlighted at all, however long.
pub fn knows(language: &str) -> bool {
    LANGUAGES.iter().any(|(_, names)| {
        let name = language.trim().to_lowercase();
        names.contains(&name.as_str())
    })
}

/// Whether `code` in `language` is highlighted: a language named, known, and code within
/// [`MAX_HIGHLIGHT_LENGTH`]. What [`highlight`] would answer, without the work.
pub fn highlighted(code: &str, language: Option<&str>) -> bool {
    language.is_some_and(knows) && code.encode_utf16().count() <= MAX_HIGHLIGHT_LENGTH
}

/// `code`'s tokens in `language`, each a byte range of it and its colour, in order and
/// apart; what lies between them is drawn as plain code. `None` where [`highlighted`] says the
/// code stays plain.
pub fn highlight(code: &str, language: Option<&str>) -> Option<Vec<(Range<usize>, CodeToken)>> {
    if !highlighted(code, language) {
        return None;
    }
    let syntax = syntax(language?)?;
    let mut parser = ParseState::new(syntax);
    let mut scopes = ScopeStack::new();
    let mut tokens: Vec<(Range<usize>, CodeToken)> = Vec::new();
    let mut offset = 0;
    let mut push = |range: Range<usize>, scopes: &ScopeStack| {
        if range.is_empty() {
            return;
        }
        let Some(token) = token_of(scopes, &code[range.clone()]) else {
            return;
        };
        match tokens.last_mut() {
            Some((last, last_token)) if last.end == range.start && *last_token == token => {
                last.end = range.end;
            }
            _ => tokens.push((range, token)),
        }
    };
    for line in LinesWithEndings::from(code) {
        // A line the grammar cannot parse is left plain, and the next starts from the scopes
        // the line began with.
        if let Ok(operations) = parser.parse_line(line, &SYNTAXES) {
            let mut at = 0;
            for (index, operation) in operations {
                push(offset + at..offset + index, &scopes);
                // An operation the stack cannot take leaves it as it was: the colours may be
                // wrong for the rest of the block, the text never.
                let _ = scopes.apply(&operation);
                at = index;
            }
            push(offset + at..offset + line.len(), &scopes);
        }
        offset += line.len();
    }
    // A line break ends a line's last token rather than being coloured with it.
    for (range, _) in &mut tokens {
        while range.end > range.start && matches!(code.as_bytes()[range.end - 1], b'\n' | b'\r') {
            range.end -= 1;
        }
    }
    tokens.retain(|(range, _)| !range.is_empty());
    Some(tokens)
}

/// The colour of `text` under `scopes`: a key of a mapping (JSON's, YAML's) is an attribute
/// whatever it is written as, as highlight.js's `attr`; otherwise the innermost scope that
/// stands for a colour decides, so a string's quotes are the string's.
fn token_of(scopes: &ScopeStack, text: &str) -> Option<CodeToken> {
    let names: Vec<String> = scopes
        .as_slice()
        .iter()
        .map(|scope| scope.build_string())
        .collect();
    if names.iter().any(|name| is(name, "meta.mapping.key")) {
        return Some(CodeToken::Attr);
    }
    names.iter().rev().find_map(|name| scope_token(name, text))
}

/// Whether `scope` is `prefix` or one of its narrower scopes, matched by whole segments.
fn is(scope: &str, prefix: &str) -> bool {
    scope
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The colour a TextMate scope stands for over `text`, by the highlight.js class that marks the
/// same thing; `None` for a scope that leaves the decision to the one around it.
fn scope_token(scope: &str, text: &str) -> Option<CodeToken> {
    use CodeToken::*;
    let any = |prefixes: &[&str]| prefixes.iter().any(|prefix| is(scope, prefix));
    if any(&["comment", "markup.quote", "markup.deleted"]) {
        Some(Comment)
    } else if any(&["string", "constant.character", "markup.inserted"]) {
        Some(String)
    } else if any(&[
        "constant.numeric",
        "keyword.other.unit",
        "constant.other.symbol",
        "markup.list",
        "markup.underline.link",
    ]) {
        Some(Number)
    } else if any(&["constant.language", "markup.bold"]) {
        Some(Keyword)
    } else if is(scope, "keyword.operator") {
        // Operators are plain, but for those written as words (`and`, `in`, `typeof`).
        is_word_operator(scope).then_some(Keyword)
    } else if is(scope, "storage.type") {
        // `fn`, `class`, and `let` declare, as highlight.js's keywords; `int` and `bool` are
        // types, as its `type`. Grammars name some of each by `storage.type` alone, so there
        // the word decides.
        Some(if is_declaration(scope, text) {
            Keyword
        } else {
            Type
        })
    } else if any(&["keyword", "storage"]) {
        Some(Keyword)
    } else if any(&[
        "support.type.property-name",
        "entity.name.tag",
        "entity.other.attribute-name",
        "variable.parameter",
        "meta.preprocessor",
        "meta.annotation",
    ]) {
        Some(Attr)
    } else if any(&[
        "entity.name.function",
        "entity.name.type",
        "entity.name.class",
        "entity.name.struct",
        "entity.name.enum",
        "entity.name.trait",
        "entity.name.interface",
        "entity.name.section",
        "entity.other.inherited-class",
        "support.type",
        "support.class",
        "support.function",
        "variable.function",
        "markup.heading",
    ]) {
        Some(Type)
    } else {
        None
    }
}

fn is_word_operator(scope: &str) -> bool {
    scope.split('.').any(|segment| segment == "word")
}

/// Whether the `storage.type` scope `scope` over `text` declares something rather than naming
/// a type: by what the scope says past `storage.type`, or where it says nothing, by the word.
fn is_declaration(scope: &str, text: &str) -> bool {
    const DECLARING: [&str; 18] = [
        "class",
        "const",
        "def",
        "enum",
        "fn",
        "function",
        "impl",
        "interface",
        "let",
        "mod",
        "module",
        "namespace",
        "static",
        "struct",
        "trait",
        "type",
        "union",
        "var",
    ];
    let narrower: Vec<&str> = scope
        .strip_prefix("storage.type")
        .unwrap_or_default()
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect();
    match narrower.as_slice() {
        // The language's own name alone, as `storage.type.rust`.
        [] | [_] => DECLARING.contains(&text.trim()),
        segments => segments.iter().any(|segment| DECLARING.contains(segment)),
    }
}

#[cfg(test)]
mod tests;
