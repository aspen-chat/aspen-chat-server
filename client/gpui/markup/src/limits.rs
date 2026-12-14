//! How deep and how large a message may be and still be drawn as Markdown
//! (`markdownLimits.ts`).

/// How deeply a message's syntax tree may nest (quotes in quotes, lists in lists, emphasis in
/// emphasis) before the message is shown as plain text instead: parsing and drawing recurse
/// once per level, and a message of a few kilobytes can write thousands (`>>>>…`). No message
/// a person writes to be read comes near it. The TypeScript client's `MAX_NESTING`.
pub const MAX_NESTING: usize = 32;

/// The widest table, in columns, drawn as a table; a wider one shows as its source in a code
/// block. Tables cost one element per cell however little text each holds.
pub const MAX_TABLE_COLUMNS: usize = 64;

/// The largest table, in cells, drawn as a table; a larger one shows as its source.
pub const MAX_TABLE_CELLS: usize = 5000;

/// Whether a table of `columns` columns (as its delimiter row has them) and rows of the
/// lengths given is too large to draw (`tooLarge`).
pub fn table_too_large(columns: usize, rows: impl IntoIterator<Item = usize>) -> bool {
    let mut cells = 0;
    for row in rows {
        if row > MAX_TABLE_COLUMNS {
            return true;
        }
        cells += row;
    }
    columns > MAX_TABLE_COLUMNS || cells > MAX_TABLE_CELLS
}

/// Whether a line of `source` opens more than [`MAX_NESTING`] quotes and lists at once, read
/// from the text alone, in one pass, before anything parses it (`opensTooDeeply`). This is
/// where nesting a message's length could make deep comes from; nesting built some other way
/// (indented lists, which cost more text per level the deeper they go) is caught after parsing.
/// A message that opens too deeply is drawn as its text, unparsed.
pub fn opens_too_deeply(source: &str) -> bool {
    source.split('\n').any(|line| {
        let mut at = 0;
        let mut markers = 0;
        while let Some(next) = container_marker(line.as_bytes(), at) {
            markers += 1;
            if markers > MAX_NESTING {
                return true;
            }
            at = next;
        }
        false
    })
}

/// Where a quote or list marker that starts at `at` in `line` ends: up to three spaces or tabs
/// of indent, then `>`, or a bullet or a number of up to nine digits and `.` or `)` that white
/// space or the line's end follows, then a space or tab if one follows (`CONTAINER_MARKER`).
/// `None` when no marker starts there. A line here is split at `\n`, so a `\r` ending it is
/// white space and its end is a line ending or the source's end, either of which ends a marker.
fn container_marker(line: &[u8], at: usize) -> Option<usize> {
    let mut at = at;
    let indent_end = (at + 3).min(line.len());
    while at < indent_end && matches!(line[at], b' ' | b'\t') {
        at += 1;
    }
    let after_marker = match line.get(at)? {
        b'>' => at + 1,
        b'-' | b'*' | b'+' => at + 1,
        b'0'..=b'9' => {
            let digits = line[at..].iter().take_while(|b| b.is_ascii_digit()).count();
            let close = at + digits;
            if digits > 9 || !matches!(line.get(close), Some(b'.' | b')')) {
                return None;
            }
            close + 1
        }
        _ => return None,
    };
    let next = line.get(after_marker);
    if line[at] != b'>' && !matches!(next, None | Some(b' ' | b'\t' | b'\r')) {
        return None;
    }
    Some(match next {
        Some(b' ' | b'\t') => after_marker + 1,
        _ => after_marker,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_opening_more_than_the_limit_opens_too_deeply() {
        assert!(!opens_too_deeply(&">".repeat(MAX_NESTING)));
        assert!(opens_too_deeply(&">".repeat(MAX_NESTING + 1)));
        assert!(opens_too_deeply(&"> ".repeat(MAX_NESTING + 1)));
        assert!(opens_too_deeply(&"- ".repeat(MAX_NESTING + 1)));
        assert!(opens_too_deeply(&format!(
            "{}a",
            "1. ".repeat(MAX_NESTING + 1)
        )));
        assert!(opens_too_deeply(&format!(
            "a\n{}",
            "-".to_owned() + &" -".repeat(MAX_NESTING)
        )));
        // A bullet with no white space after it is no marker, and stops the count.
        assert!(!opens_too_deeply(&"-".repeat(100)));
        assert!(!opens_too_deeply(&"1234567890. ".repeat(40)));
        assert!(!opens_too_deeply(&format!("    {}", ">".repeat(40))));
    }
}
