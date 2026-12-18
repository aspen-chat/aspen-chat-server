//! What a font file says about itself, as the TypeScript client's `theme/fontFile.ts` reads it:
//! its family, the weight or range of weights it draws, and whether it is upright or slanted, so
//! that files the user adds group into families and each is registered with the weight and style
//! that let bold and italic text find it. TrueType and OpenType files are read directly and WOFF
//! files after inflating the tables needed; WOFF2 and font collections are refused, as the
//! TypeScript client refuses them, each with its reason. Both clients are held to
//! `spec/font_file_vectors.json`.

use serde::{Deserialize, Serialize};

/// Whether a face is upright or slanted, as `fsSelection` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

impl FontStyle {
    /// As CSS's `font-style` writes it.
    pub fn css(self) -> &'static str {
        match self {
            FontStyle::Normal => "normal",
            FontStyle::Italic => "italic",
            FontStyle::Oblique => "oblique",
        }
    }
}

/// One weight, or the bounds of a variable font's weight axis, each from 1 to 1000 as CSS
/// accepts them. Written as a number or a pair, as the TypeScript client writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FontWeight {
    One(u16),
    Range(u16, u16),
}

impl FontWeight {
    /// The lightest weight it draws, which a family's faces are listed by.
    pub fn lightest(self) -> u16 {
        match self {
            FontWeight::One(weight) | FontWeight::Range(weight, _) => weight,
        }
    }

    /// As CSS's `font-weight` descriptor writes it.
    pub fn css(self) -> String {
        match self {
            FontWeight::One(weight) => weight.to_string(),
            FontWeight::Range(lightest, heaviest) => format!("{lightest} {heaviest}"),
        }
    }
}

/// What a face says of itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontInfo {
    /// The typographic family (name 16), or the legacy family (name 1) where it has none.
    pub family: String,
    pub weight: FontWeight,
    pub style: FontStyle,
}

/// Why a file is not a face Aspen can keep, each with a sentence of its own in the catalogue
/// (`fonts.woff2` and the rest), named as the TypeScript client's `FontFileProblem` names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontFileProblem {
    /// WOFF2, whose tables are one Brotli stream, which browsers do not offer to decompress, so
    /// the TypeScript client cannot keep one; refused here too so both clients keep the same
    /// files.
    Woff2,
    /// A font collection, several faces in a file, which neither client can choose between.
    Collection,
    /// Not a font, or one cut short or malformed.
    Unrecognized,
    /// A font that names no family, so it cannot be listed.
    Unnamed,
}

const SFNT_TRUETYPE: u32 = 0x0001_0000;
const SFNT_APPLE_TRUE: u32 = u32::from_be_bytes(*b"true");
const SFNT_OPENTYPE: u32 = u32::from_be_bytes(*b"OTTO");
const WOFF: u32 = u32::from_be_bytes(*b"wOFF");
const WOFF2: u32 = u32::from_be_bytes(*b"wOF2");
const COLLECTION: u32 = u32::from_be_bytes(*b"ttcf");

/// The kinds of file [`read_font_info`] reads, by their first four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFormat {
    /// TrueType or OpenType: a table directory, read as it is.
    Sfnt,
    /// WOFF 1.0: the same tables, each zlib-compressed.
    Woff,
}

/// The format of `bytes`, the whole of a font file, or why it is refused.
pub fn font_format(bytes: &[u8]) -> Result<FontFormat, FontFileProblem> {
    if bytes.len() < 12 {
        return Err(FontFileProblem::Unrecognized);
    }
    match be32(bytes, 0)? {
        SFNT_TRUETYPE | SFNT_APPLE_TRUE | SFNT_OPENTYPE => Ok(FontFormat::Sfnt),
        WOFF => Ok(FontFormat::Woff),
        WOFF2 => Err(FontFileProblem::Woff2),
        COLLECTION => Err(FontFileProblem::Collection),
        _ => Err(FontFileProblem::Unrecognized),
    }
}

/// What `bytes`, the whole of a font file, says about the face it holds.
pub fn read_font_info(bytes: &[u8]) -> Result<FontInfo, FontFileProblem> {
    let tables = match font_format(bytes)? {
        FontFormat::Sfnt => sfnt_tables(bytes)?,
        FontFormat::Woff => woff_tables(bytes)?,
    };
    let family = match &tables.name {
        Some(name) => family_name(name)?,
        None => None,
    }
    .ok_or(FontFileProblem::Unnamed)?;
    // `usWeightClass` is at offset 4 and `fsSelection` at 62 in every version of OS/2.
    let os2 = tables.os2.as_deref().filter(|os2| os2.len() >= 64);
    let axis = match &tables.fvar {
        Some(fvar) => weight_axis(fvar)?,
        None => None,
    };
    let weight = match (axis, os2) {
        (Some((min, max)), _) => FontWeight::Range(min, max),
        (None, Some(os2)) => FontWeight::One(clamp_weight(f64::from(be16(os2, 4)?))),
        (None, None) => FontWeight::One(400),
    };
    let style = match os2 {
        Some(os2) => style_of(be16(os2, 62)?),
        None => FontStyle::Normal,
    };
    Ok(FontInfo {
        family,
        weight,
        style,
    })
}

/// The tables read: `name`, `OS/2`, and `fvar`, each where the file has it.
#[derive(Default)]
struct Tables {
    name: Option<Vec<u8>>,
    os2: Option<Vec<u8>>,
    fvar: Option<Vec<u8>>,
}

impl Tables {
    fn slot(&mut self, tag: &[u8]) -> Option<&mut Option<Vec<u8>>> {
        match tag {
            b"name" => Some(&mut self.name),
            b"OS/2" => Some(&mut self.os2),
            b"fvar" => Some(&mut self.fvar),
            _ => None,
        }
    }
}

/// `bytes[offset..offset + length]`, refusing a range that runs past the end of the file.
fn slice(bytes: &[u8], offset: usize, length: usize) -> Result<&[u8], FontFileProblem> {
    offset
        .checked_add(length)
        .and_then(|end| bytes.get(offset..end))
        .ok_or(FontFileProblem::Unrecognized)
}

fn be16(bytes: &[u8], offset: usize) -> Result<u16, FontFileProblem> {
    let read = slice(bytes, offset, 2)?;
    Ok(u16::from_be_bytes([read[0], read[1]]))
}

fn be32(bytes: &[u8], offset: usize) -> Result<u32, FontFileProblem> {
    let read = slice(bytes, offset, 4)?;
    Ok(u32::from_be_bytes([read[0], read[1], read[2], read[3]]))
}

fn be_i32(bytes: &[u8], offset: usize) -> Result<i32, FontFileProblem> {
    Ok(be32(bytes, offset)? as i32)
}

/// The table directory of a TrueType or OpenType file: 16 bytes a table, after a 12-byte header.
fn sfnt_tables(bytes: &[u8]) -> Result<Tables, FontFileProblem> {
    let count = usize::from(be16(bytes, 4)?);
    let mut tables = Tables::default();
    for i in 0..count {
        let record = slice(bytes, 12 + i * 16, 16)?;
        if let Some(slot) = tables.slot(&record[..4]) {
            let offset = be32(record, 8)? as usize;
            let length = be32(record, 12)? as usize;
            *slot = Some(slice(bytes, offset, length)?.to_vec());
        }
    }
    Ok(tables)
}

/// The table directory of a WOFF file: 20 bytes a table, after a 44-byte header, each table
/// zlib-compressed unless its compressed length equals its original length.
fn woff_tables(bytes: &[u8]) -> Result<Tables, FontFileProblem> {
    let count = usize::from(be16(bytes, 12)?);
    let mut tables = Tables::default();
    for i in 0..count {
        let record = slice(bytes, 44 + i * 20, 20)?;
        let Some(slot) = tables.slot(&record[..4]) else {
            continue;
        };
        let offset = be32(record, 4)? as usize;
        let compressed = be32(record, 8)? as usize;
        let original = be32(record, 12)? as usize;
        let data = slice(bytes, offset, compressed)?;
        *slot = Some(if compressed == original {
            data.to_vec()
        } else {
            inflate(data, original)?
        });
    }
    Ok(tables)
}

/// A zlib stream inflated to exactly `length` bytes, refusing one that inflates to any other.
fn inflate(data: &[u8], length: usize) -> Result<Vec<u8>, FontFileProblem> {
    // One byte past the length says a stream that runs long, without inflating all of it.
    let inflated = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, length + 1)
        .map_err(|_| FontFileProblem::Unrecognized)?;
    if inflated.len() != length {
        return Err(FontFileProblem::Unrecognized);
    }
    Ok(inflated)
}

const TYPOGRAPHIC_FAMILY: u16 = 16;
const FAMILY: u16 = 1;
const PLATFORM_MAC: u16 = 1;
const PLATFORM_WINDOWS: u16 = 3;
const WINDOWS_ENGLISH: u16 = 0x409;

/// The family name, preferring the typographic family (which groups every weight under one
/// name, where the legacy family splits off "Light" and "Black"), and among its records the
/// Windows English one, then any Windows one, then a Macintosh Roman one. `None` where it names
/// none, or only as blank text.
fn family_name(name: &[u8]) -> Result<Option<String>, FontFileProblem> {
    let count = usize::from(be16(name, 2)?);
    let storage = usize::from(be16(name, 4)?);
    let mut best: Option<(u8, String)> = None;
    for i in 0..count {
        let record = 6 + i * 12;
        if record + 12 > name.len() {
            break;
        }
        let platform = be16(name, record)?;
        let encoding = be16(name, record + 2)?;
        let language = be16(name, record + 4)?;
        let id = be16(name, record + 6)?;
        if id != TYPOGRAPHIC_FAMILY && id != FAMILY {
            continue;
        }
        let windows = platform == PLATFORM_WINDOWS && (encoding == 1 || encoding == 10);
        let mac = platform == PLATFORM_MAC && encoding == 0;
        if !windows && !mac {
            continue;
        }
        let rank = if id == TYPOGRAPHIC_FAMILY { 0 } else { 3 }
            + match (windows, language == WINDOWS_ENGLISH) {
                (true, true) => 0,
                (true, false) => 1,
                (false, _) => 2,
            };
        if best.as_ref().is_some_and(|(best, _)| *best <= rank) {
            continue;
        }
        let length = usize::from(be16(name, record + 8)?);
        let offset = storage + usize::from(be16(name, record + 10)?);
        let bytes = slice(name, offset, length)?;
        let value = if windows {
            utf16(bytes)
        } else {
            mac_roman(bytes)
        };
        let value = value.trim();
        if !value.is_empty() {
            best = Some((rank, value.to_owned()));
        }
    }
    Ok(best.map(|(_, value)| value))
}

/// Big-endian UTF-16; a byte left over is dropped and an unpaired surrogate becomes U+FFFD.
fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_be_bytes(pair))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Macintosh Roman; family names in it are ASCII in practice, and other bytes become U+FFFD.
fn mac_roman(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if byte < 0x80 {
                char::from(byte)
            } else {
                char::REPLACEMENT_CHARACTER
            }
        })
        .collect()
}

/// The bounds of the `wght` axis of a variable font's `fvar` table, if it has one.
fn weight_axis(fvar: &[u8]) -> Result<Option<(u16, u16)>, FontFileProblem> {
    let axes = usize::from(be16(fvar, 4)?);
    let count = usize::from(be16(fvar, 8)?);
    let size = usize::from(be16(fvar, 10)?);
    for i in 0..count {
        let axis = axes + i * size;
        if axis + 20 > fvar.len() {
            break;
        }
        if &fvar[axis..axis + 4] == b"wght" {
            let min = clamp_weight(f64::from(be_i32(fvar, axis + 4)?) / 65536.);
            let max = clamp_weight(f64::from(be_i32(fvar, axis + 12)?) / 65536.);
            return Ok(Some((min.min(max), min.max(max))));
        }
    }
    Ok(None)
}

/// Within the weights CSS accepts, 1 to 1000, rounded as `Math.round` rounds: halves up.
fn clamp_weight(weight: f64) -> u16 {
    (weight + 0.5).floor().clamp(1., 1000.) as u16
}

/// `fsSelection` in the OS/2 table: bit 0 is italic, bit 9 oblique.
fn style_of(selection: u16) -> FontStyle {
    if selection & 0x1 != 0 {
        FontStyle::Italic
    } else if selection & 0x200 != 0 {
        FontStyle::Oblique
    } else {
        FontStyle::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::{FontFileProblem, FontInfo, read_font_info};
    use base64::Engine as _;

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        file: String,
        #[serde(default)]
        info: Option<FontInfo>,
        #[serde(default)]
        problem: Option<FontFileProblem>,
    }

    /// Reads each file of `spec/font_file_vectors.json` as the TypeScript client's
    /// `fontFile.test.ts` reads it.
    #[test]
    fn reads_font_files_as_the_typescript_client_does() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../../spec/font_file_vectors.json")).unwrap();
        assert!(cases.len() >= 10);
        let mut failures = Vec::new();
        for case in cases {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&case.file)
                .unwrap();
            let expected = match (case.info, case.problem) {
                (Some(info), None) => Ok(info),
                (None, Some(problem)) => Err(problem),
                _ => panic!(
                    "{}: names neither an info nor a problem, or both",
                    case.name
                ),
            };
            let read = read_font_info(&bytes);
            if read != expected {
                failures.push(format!("{}: {read:?}, not {expected:?}", case.name));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
