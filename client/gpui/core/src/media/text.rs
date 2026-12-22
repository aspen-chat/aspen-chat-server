//! Text and code files' first lines, shown in their messages (`textPreview.ts`): which files
//! are text, how many lines show, and reading only that much of each file, once however many
//! messages show it.

use super::essence;
use crate::net::{MediaRead, MediaReader};
use futures::FutureExt;
use futures::future::{LocalBoxFuture, Shared};
use indexmap::IndexMap;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

/// How many lines of a text or code attachment show in its message.
pub const TEXT_PREVIEW_LINES: usize = 20;

/// The most of a text or code attachment read for its lines, in bytes: twenty long lines, and a
/// bound on what a file of one enormous line costs the reader. Reading stops there.
pub const TEXT_PREVIEW_MAX_BYTES: usize = 32 * 1024;

/// How many files' first lines are kept, so a channel scrolled back through reads none again.
pub const KEPT_HEADS: usize = 64;

/// Text types outside `text/` that are read as text.
pub const TEXT_TYPES: [&str; 24] = [
    "application/json",
    "application/xml",
    "application/javascript",
    "application/ecmascript",
    "application/typescript",
    "application/x-javascript",
    "application/x-typescript",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-perl",
    "application/x-python",
    "application/x-ruby",
    "application/x-php",
    "application/x-httpd-php",
    "application/sql",
    "application/toml",
    "application/yaml",
    "application/x-yaml",
    "application/x-tex",
    "application/x-latex",
    "application/graphql",
    "application/x-ndjson",
    "application/jsonl",
];

/// File extensions read as text whatever type the uploader's system gave, which for most
/// source files is none (`application/octet-stream`). Each is also the name its code is
/// highlighted by.
pub const TEXT_EXTENSIONS: [&str; 123] = [
    "txt",
    "text",
    "log",
    "md",
    "markdown",
    "rst",
    "adoc",
    "csv",
    "tsv",
    "json",
    "jsonc",
    "json5",
    "jsonl",
    "ndjson",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "properties",
    "env",
    "xml",
    "html",
    "htm",
    "xhtml",
    "svg",
    "css",
    "scss",
    "sass",
    "less",
    "js",
    "mjs",
    "cjs",
    "jsx",
    "ts",
    "mts",
    "cts",
    "tsx",
    "vue",
    "svelte",
    "rs",
    "go",
    "c",
    "h",
    "cc",
    "cpp",
    "cxx",
    "hpp",
    "hh",
    "hxx",
    "m",
    "mm",
    "cs",
    "fs",
    "fsx",
    "java",
    "kt",
    "kts",
    "scala",
    "groovy",
    "gradle",
    "swift",
    "dart",
    "py",
    "pyi",
    "rb",
    "php",
    "pl",
    "pm",
    "lua",
    "r",
    "jl",
    "hs",
    "ml",
    "mli",
    "ex",
    "exs",
    "erl",
    "hrl",
    "clj",
    "cljs",
    "lisp",
    "el",
    "scm",
    "rkt",
    "zig",
    "nim",
    "v",
    "sv",
    "vhd",
    "vhdl",
    "asm",
    "s",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "psm1",
    "bat",
    "cmd",
    "sql",
    "graphql",
    "gql",
    "proto",
    "wit",
    "wat",
    "tex",
    "bib",
    "diff",
    "patch",
    "cmake",
    "mk",
    "nix",
    "tf",
    "hcl",
    "dockerfile",
    "gitignore",
    "gitattributes",
    "editorconfig",
    "srt",
    "vtt",
];

/// Extensions whose text is prose or data, shown as written without highlighting.
pub const PLAIN_EXTENSIONS: [&str; 8] = ["txt", "text", "log", "csv", "tsv", "srt", "vtt", "env"];

/// Whole names, without an extension, that name what their code is written in.
pub const NAMED_FILES: [(&str, &str); 9] = [
    ("dockerfile", "dockerfile"),
    ("containerfile", "dockerfile"),
    ("makefile", "makefile"),
    ("gnumakefile", "makefile"),
    ("cmakelists.txt", "cmake"),
    ("gemfile", "ruby"),
    ("rakefile", "ruby"),
    ("justfile", "makefile"),
    ("build.gradle", "gradle"),
];

/// How an attachment shows its first lines (`textLanguage`): `None` when it is not text,
/// `Some(None)` when it is text shown as written, and otherwise the name its code is
/// highlighted by. Its declared type decides first, then its name, since most systems declare
/// no type for source files.
pub fn text_language(file_name: &str, mime_type: &str) -> Option<Option<String>> {
    let name = file_name.trim().to_lowercase();
    if let Some((_, language)) = NAMED_FILES.iter().find(|(named, _)| *named == name) {
        return Some(Some((*language).to_owned()));
    }
    // A name that is all extension (`.gitignore`) is its own extension.
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let essence = essence(mime_type);
    let text_type = essence.starts_with("text/")
        || TEXT_TYPES.contains(&essence.as_str())
        || essence.ends_with("+json")
        || essence.ends_with("+xml");
    if !text_type && !TEXT_EXTENSIONS.contains(&extension) {
        return None;
    }
    if extension.is_empty() || PLAIN_EXTENSIONS.contains(&extension) {
        return Some(None);
    }
    Some(Some(extension.to_owned()))
}

/// A text file's first lines, and whether the file has more than they show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHead {
    pub text: String,
    pub more: bool,
}

/// The first `max_lines` lines of `text`, which is the whole file when `complete` and otherwise
/// only its beginning, whose last line may be cut short. A file's final line break ends its
/// last line rather than starting another (`headLines`).
pub fn head_lines(text: &str, complete: bool, max_lines: usize) -> TextHead {
    let mut lines: Vec<&str> = split_lines(text);
    if complete && lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    TextHead {
        text: lines
            .iter()
            .take(max_lines)
            .copied()
            .collect::<Vec<_>>()
            .join("\n"),
        more: !complete || lines.len() > max_lines,
    }
}

/// `text` split at each `\r\n`, `\r`, or `\n`.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\r' => {
                lines.push(&text[start..at]);
                at += if bytes.get(at + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = at;
            }
            b'\n' => {
                lines.push(&text[start..at]);
                at += 1;
                start = at;
            }
            _ => at += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

/// How many lines `text` would make, counting only `\n` as the TypeScript client's reader does
/// while it decides whether to read on.
fn line_count(text: &str) -> usize {
    1 + text.bytes().filter(|byte| *byte == b'\n').count()
}

static CHARSET: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?i);\s*charset\s*=\s*"?([^";\s]+)"#).expect("a valid pattern")
});

/// The encoding a text type's `charset` names, UTF-8 when it names none this client knows.
fn encoding_for(mime_type: &str) -> &'static encoding_rs::Encoding {
    CHARSET
        .captures(mime_type)
        .and_then(|captures| encoding_rs::Encoding::for_label(captures[1].as_bytes()))
        .unwrap_or(encoding_rs::UTF_8)
}

/// `bytes` decoded as `encoding`, a byte order mark of that encoding dropped; a sequence cut
/// short at the end is left out unless the file is `complete`.
fn decode(encoding: &'static encoding_rs::Encoding, bytes: &[u8], complete: bool) -> String {
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut text = String::with_capacity(
        decoder
            .max_utf8_buffer_length(bytes.len())
            .unwrap_or(bytes.len()),
    );
    let _ = decoder.decode_to_string(bytes, &mut text, complete);
    text
}

/// Why a text file's first lines could not be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadFailure {
    /// Storage gave no answer.
    Unanswered,
    /// Storage answered with this status.
    Refused(u16),
    /// The file holds a NUL, which no text written to be read does.
    NotText,
}

/// Reads the first lines of the text file at `url` from the deployment's storage without
/// credentials, stopping at [`TEXT_PREVIEW_MAX_BYTES`] or the line past
/// [`TEXT_PREVIEW_LINES`], whichever comes first, and dropping the rest of the download.
pub async fn read_head(
    reader: &dyn MediaReader,
    url: &str,
    mime_type: &str,
) -> Result<TextHead, HeadFailure> {
    let encoding = encoding_for(mime_type);
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut decoded = String::new();
    let mut seen = 0;
    let enough = Box::new(move |body: &[u8]| {
        let fresh = &body[seen..];
        seen = body.len();
        decoded.reserve(decoder.max_utf8_buffer_length(fresh.len()).unwrap_or(0));
        let _ = decoder.decode_to_string(fresh, &mut decoded, false);
        line_count(&decoded) > TEXT_PREVIEW_LINES
    });
    let read: MediaRead = reader
        .read_media(url.to_owned(), TEXT_PREVIEW_MAX_BYTES, enough)
        .await
        .map_err(|_| HeadFailure::Unanswered)?;
    if !read.is_success() {
        return Err(HeadFailure::Refused(read.status));
    }
    let text = decode(encoding, &read.body, read.complete);
    if text.contains('\0') {
        return Err(HeadFailure::NotText);
    }
    Ok(head_lines(&text, read.complete, TEXT_PREVIEW_LINES))
}

type HeadRead = Shared<LocalBoxFuture<'static, Result<TextHead, HeadFailure>>>;

/// Text files' first lines, read once however many messages show a file at once, and kept for
/// the [`KEPT_HEADS`] files asked for most recently. A failed read is not kept, so the next
/// one tries again.
pub struct Heads {
    reader: Rc<dyn MediaReader>,
    /// By address, the least recently asked for first.
    kept: RefCell<IndexMap<String, TextHead>>,
    reading: Rc<RefCell<HashMap<String, HeadRead>>>,
}

impl Heads {
    pub fn new(reader: Rc<dyn MediaReader>) -> Heads {
        Heads {
            reader,
            kept: RefCell::default(),
            reading: Rc::default(),
        }
    }

    /// The first lines of the file at `url`, when they have already been read.
    pub fn kept(&self, url: &str) -> Option<TextHead> {
        let mut kept = self.kept.borrow_mut();
        let at = kept.get_index_of(url)?;
        let last = kept.len() - 1;
        kept.move_index(at, last);
        kept.get_index(last).map(|(_, head)| head.clone())
    }

    /// The first lines of the text file at `url`, read now unless they are kept or on their
    /// way.
    pub fn head(
        self: &Rc<Self>,
        url: &str,
        mime_type: &str,
    ) -> LocalBoxFuture<'static, Result<TextHead, HeadFailure>> {
        if let Some(kept) = self.kept(url) {
            return async move { Ok(kept) }.boxed_local();
        }
        if let Some(reading) = self.reading.borrow().get(url) {
            return reading.clone().boxed_local();
        }
        let (heads, url, mime_type) = (Rc::clone(self), url.to_owned(), mime_type.to_owned());
        let read: HeadRead = {
            let url = url.clone();
            async move {
                let read = read_head(heads.reader.as_ref(), &url, &mime_type).await;
                heads.reading.borrow_mut().remove(&url);
                if let Ok(head) = &read {
                    heads.keep(url, head.clone());
                }
                read
            }
            .boxed_local()
            .shared()
        };
        self.reading.borrow_mut().insert(url, read.clone());
        read.boxed_local()
    }

    fn keep(&self, url: String, head: TextHead) {
        let mut kept = self.kept.borrow_mut();
        kept.shift_remove(&url);
        kept.insert(url, head);
        while kept.len() > KEPT_HEADS {
            kept.shift_remove_index(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Enough, Unanswered};
    use futures::executor::block_on;
    use std::cell::Cell;

    /// Storage holding one file, handing it over in pieces of `piece` bytes.
    struct Stored {
        body: Vec<u8>,
        piece: usize,
        status: u16,
        reads: Cell<usize>,
    }

    impl Stored {
        fn new(body: impl Into<Vec<u8>>) -> Rc<Stored> {
            Rc::new(Stored {
                body: body.into(),
                piece: 7,
                status: 200,
                reads: Cell::new(0),
            })
        }
    }

    impl MediaReader for Stored {
        fn read_media(
            &self,
            _: String,
            max_bytes: usize,
            mut enough: Enough,
        ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
            self.reads.set(self.reads.get() + 1);
            let mut body = Vec::new();
            let mut complete = true;
            for piece in self.body.chunks(self.piece) {
                let room = max_bytes - body.len();
                body.extend_from_slice(&piece[..piece.len().min(room)]);
                if body.len() >= max_bytes || enough(&body) {
                    complete = body.len() == self.body.len();
                    break;
                }
            }
            let read = MediaRead {
                status: self.status,
                content_type: None,
                cache_control: None,
                body,
                complete,
            };
            async move { Ok(read) }.boxed_local()
        }
    }

    #[test]
    fn text_is_known_by_type_and_then_by_name() {
        assert_eq!(
            text_language("main.rs", "application/octet-stream"),
            Some(Some("rs".into()))
        );
        assert_eq!(text_language("notes.TXT", ""), Some(None));
        assert_eq!(
            text_language("Dockerfile", ""),
            Some(Some("dockerfile".into()))
        );
        assert_eq!(
            text_language(".gitignore", ""),
            Some(Some("gitignore".into()))
        );
        assert_eq!(
            text_language("README", "text/plain; charset=utf-8"),
            Some(None)
        );
        assert_eq!(text_language("data", "application/ld+json"), Some(None));
        assert_eq!(text_language("cat.png", "image/png"), None);
        assert_eq!(text_language("archive.zip", "application/zip"), None);
    }

    #[test]
    fn the_head_is_twenty_lines_and_says_when_there_is_more() {
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let head = head_lines(&text, true, TEXT_PREVIEW_LINES);
        assert_eq!(head.text.lines().count(), 20);
        assert!(head.more);
        let short = head_lines("a\r\nb\rc\n", true, TEXT_PREVIEW_LINES);
        assert_eq!(
            short,
            TextHead {
                text: "a\nb\nc".into(),
                more: false
            }
        );
        // Twenty lines exactly, the last ended by a line break, is the whole file.
        let twenty: String = (1..=20).map(|n| format!("{n}\n")).collect();
        assert!(!head_lines(&twenty, true, TEXT_PREVIEW_LINES).more);
        // Cut short, there is more whatever it holds.
        assert!(head_lines("a", false, TEXT_PREVIEW_LINES).more);
    }

    #[test]
    fn reading_stops_past_the_twentieth_line() {
        let text: String = (1..=1000).map(|n| format!("{n}\n")).collect();
        let stored = Stored::new(text);
        let head = block_on(read_head(stored.as_ref(), "u", "text/plain")).unwrap();
        assert_eq!(head.text.lines().count(), 20);
        assert_eq!(head.text.lines().last(), Some("20"));
        assert!(head.more);
    }

    #[test]
    fn reading_stops_at_the_byte_limit() {
        let stored = Stored::new(vec![b'x'; TEXT_PREVIEW_MAX_BYTES * 2]);
        let head = block_on(read_head(stored.as_ref(), "u", "text/plain")).unwrap();
        assert_eq!(head.text.len(), TEXT_PREVIEW_MAX_BYTES);
        assert!(head.more);
    }

    #[test]
    fn a_nul_is_not_text_and_a_refusal_is_a_failure() {
        let binary = Stored::new(b"PK\x03\x04\0\0".to_vec());
        assert_eq!(
            block_on(read_head(binary.as_ref(), "u", "text/plain")),
            Err(HeadFailure::NotText)
        );
        let refused = Rc::new(Stored {
            status: 403,
            ..Rc::into_inner(Stored::new("a")).unwrap()
        });
        assert_eq!(
            block_on(read_head(refused.as_ref(), "u", "text/plain")),
            Err(HeadFailure::Refused(403))
        );
    }

    #[test]
    fn the_charset_decides_how_it_reads() {
        let latin = Stored::new(b"caf\xe9".to_vec());
        let head = block_on(read_head(
            latin.as_ref(),
            "u",
            "text/plain; charset=\"ISO-8859-1\"",
        ));
        assert_eq!(head.unwrap().text, "café");
        let unknown = Stored::new("café".as_bytes().to_vec());
        let head = block_on(read_head(
            unknown.as_ref(),
            "u",
            "text/plain; charset=klingon",
        ));
        assert_eq!(head.unwrap().text, "café");
        let marked = Stored::new(b"\xef\xbb\xbfa".to_vec());
        assert_eq!(
            block_on(read_head(marked.as_ref(), "u", "text/plain"))
                .unwrap()
                .text,
            "a"
        );
    }

    #[test]
    fn heads_are_read_once_and_kept_for_the_most_recent() {
        let stored = Stored::new("one\ntwo\n");
        let heads = Rc::new(Heads::new(stored.clone()));
        let (first, second) = (heads.head("a", "text/plain"), heads.head("a", "text/plain"));
        assert_eq!(block_on(first), block_on(second));
        assert_eq!(stored.reads.get(), 1);
        assert!(heads.kept("a").is_some());
        block_on(heads.head("a", "text/plain")).unwrap();
        assert_eq!(stored.reads.get(), 1);
        for n in 0..KEPT_HEADS {
            block_on(heads.head(&format!("other {n}"), "text/plain")).unwrap();
        }
        assert!(
            heads.kept("a").is_none(),
            "the least recently asked for went"
        );
        assert!(heads.kept("other 0").is_some());
    }

    #[test]
    fn a_failed_read_is_not_kept() {
        let stored = Stored::new(b"\0".to_vec());
        let heads = Rc::new(Heads::new(stored.clone()));
        assert!(block_on(heads.head("a", "text/plain")).is_err());
        assert!(block_on(heads.head("a", "text/plain")).is_err());
        assert_eq!(stored.reads.get(), 2);
    }
}
