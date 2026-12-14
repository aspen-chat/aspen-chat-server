//! What a paste or a drop brings to a message (`transferredContent.ts`): the names its files go
//! by, and whether its text is only their names, which a file manager puts on the clipboard with
//! a copied file and the files already say.

use crate::i18n::LocalTime;
use crate::media::essence;

/// The extensions written on files of these types when they are named here.
const EXTENSIONS: &[(&str, &str)] = &[
    ("image/jpeg", "jpg"),
    ("image/svg+xml", "svg"),
    ("image/x-icon", "ico"),
    ("image/vnd.microsoft.icon", "ico"),
    ("text/plain", "txt"),
];

/// The name a file pasted or dropped goes by: its own, unless it came with none, or is a
/// picture named as systems name picture data that came from no file (`image.png`), when it is
/// `stem` and the moment it was named (`timestamped_name`).
pub fn carried_name(name: &str, mime_type: &str, stem: &str, at: LocalTime) -> String {
    if name.is_empty() || (crate::media::is_image_type(mime_type) && unnamed_image(name)) {
        timestamped_name(stem, mime_type, at)
    } else {
        name.to_owned()
    }
}

/// Whether `name` is `image.` and an extension of letters and digits, in any case.
fn unnamed_image(name: &str) -> bool {
    let Some((stem, extension)) = name.split_once('.') else {
        return false;
    };
    stem.eq_ignore_ascii_case("image")
        && !extension.is_empty()
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Whether every line of `text` names one of the files carried with it (`names`, as they came),
/// by its name, its path, or a `file:` URL; never for no text or no files.
pub fn names_only(text: &str, names: &[&str]) -> bool {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();
    if lines.peek().is_none() || names.is_empty() {
        return false;
    }
    lines.all(|line| names.contains(&last_segment(line).as_str()))
}

/// What follows the last `/` or `\` of `path`, decoded where it is a `file:` URL.
fn last_segment(path: &str) -> String {
    let segment = path
        .rfind(['/', '\\'])
        .map_or(path, |slash| &path[slash + 1..]);
    if !path.starts_with("file:") {
        return segment.to_owned();
    }
    percent_encoding::percent_decode_str(segment)
        .decode_utf8()
        .map_or_else(|_| segment.to_owned(), |decoded| decoded.into_owned())
}

/// The name for a file of `mime_type` that came with none: `stem`, the moment it was named, and
/// the type's extension, as `img_20261110_140327.png`. The moment is the reader's local time, in
/// digits that sort as it does.
pub fn timestamped_name(stem: &str, mime_type: &str, at: LocalTime) -> String {
    use chrono::{Datelike, Timelike};
    let local = chrono::DateTime::from_timestamp_millis(at.at_ms)
        .zip(chrono::FixedOffset::east_opt(at.offset_seconds))
        .map(|(utc, offset)| utc.with_timezone(&offset).naive_local())
        .unwrap_or_default();
    let extension = extension_of(mime_type);
    format!(
        "{stem}_{:04}{:02}{:02}_{:02}{:02}{:02}{}",
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute(),
        local.second(),
        if extension.is_empty() {
            String::new()
        } else {
            format!(".{extension}")
        }
    )
}

/// The extension for `mime_type`: its own where it has one, else its subtype when that is
/// letters and digits alone, else none.
fn extension_of(mime_type: &str) -> String {
    let essence = essence(mime_type);
    if let Some((_, known)) = EXTENSIONS.iter().find(|(type_, _)| *type_ == essence) {
        return (*known).to_owned();
    }
    let subtype = essence.split_once('/').map_or("", |(_, subtype)| subtype);
    if !subtype.is_empty()
        && subtype
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        subtype.to_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-10 14:03:27 where the reader is, an hour east of UTC.
    const AT: LocalTime = LocalTime {
        at_ms: 1_794_315_807_000,
        offset_seconds: 3600,
    };

    #[test]
    fn a_nameless_file_is_named_by_its_stem_the_moment_and_its_type() {
        assert_eq!(
            timestamped_name("img", "image/png", AT),
            "img_20261110_140327.png"
        );
        assert_eq!(
            timestamped_name("img", "IMAGE/JPEG; q=1", AT),
            "img_20261110_140327.jpg"
        );
        assert_eq!(
            timestamped_name("file", "text/plain;charset=utf-8", AT),
            "file_20261110_140327.txt"
        );
        // A subtype that is no plain word gives no extension.
        assert_eq!(
            timestamped_name("file", "application/vnd.ms-excel", AT),
            "file_20261110_140327"
        );
        assert_eq!(timestamped_name("file", "", AT), "file_20261110_140327");
    }

    #[test]
    fn a_picture_named_as_picture_data_is_named_afresh_and_others_keep_theirs() {
        assert_eq!(
            carried_name("image.png", "image/png", "img", AT),
            "img_20261110_140327.png"
        );
        assert_eq!(
            carried_name("Image.PNG", "image/png", "img", AT),
            "img_20261110_140327.png"
        );
        assert_eq!(
            carried_name("", "application/pdf", "file", AT),
            "file_20261110_140327.pdf"
        );
        assert_eq!(
            carried_name("holiday.png", "image/png", "img", AT),
            "holiday.png"
        );
        // Only a picture's `image.` name is taken as no name.
        assert_eq!(
            carried_name("image.txt", "text/plain", "file", AT),
            "image.txt"
        );
        assert_eq!(
            carried_name("image.tar.gz", "image/png", "img", AT),
            "image.tar.gz"
        );
    }

    #[test]
    fn text_naming_only_the_files_carried_is_told_apart_from_text() {
        let names = ["a b.png", "notes.txt"];
        assert!(names_only("a b.png", &names));
        assert!(names_only(
            "/home/me/a b.png\r\nC:\\Users\\me\\notes.txt\n\n",
            &names
        ));
        assert!(names_only("file:///home/me/a%20b.png", &names));
        assert!(!names_only("a b.png and more", &names));
        assert!(!names_only("a%20b.png", &names));
        assert!(!names_only("", &names));
        assert!(!names_only("  \n ", &names));
        assert!(!names_only("a b.png", &[]));
        // A `file:` URL whose escapes are no UTF-8 is matched as it is written.
        assert!(!names_only("file:///%FF.png", &names));
    }
}
