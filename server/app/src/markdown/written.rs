//! Where the parts of a named link, a picture, a reference, and a definition were written, which
//! pulldown-cmark does not say: the clients look for addresses in each part alone
//! (`literalParts.ts`).

use super::tree::Holds;
use pulldown_cmark::LinkType;
use std::ops::Range;

/// The stretches of something written, from end to end of it, with what each is.
pub(super) type Stretches = Vec<(Range<usize>, Holds)>;

/// A named link or a picture whose text is being read.
pub(super) struct Open {
    /// `None` for an autolink in a picture's text, which has no parts.
    named: Option<LinkType>,
    /// Where its text starts, and where what was read of it ends.
    text: Range<usize>,
}

/// The parts of one link and of every picture and link in its text.
#[derive(Default)]
pub(super) struct Parts {
    open: Vec<Open>,
    /// Where a part starts or ends.
    cuts: Vec<usize>,
    /// The destinations and the code spans, which hold no other part.
    whole: Vec<(Range<usize>, Holds)>,
}

impl Parts {
    /// A link opens, or a picture, whose text starts after `!`.
    pub fn open(&mut self, link_type: LinkType, is_picture: bool, source: &Range<usize>) {
        let named = !matches!(link_type, LinkType::Autolink | LinkType::Email);
        let start = source.start + 1 + usize::from(is_picture);
        self.open.push(Open {
            named: named.then_some(link_type),
            text: start..start,
        });
    }

    /// Something ends at `end` in the text of the link that opened last.
    pub fn read_to(&mut self, end: usize) {
        if let Some(open) = self.open.last_mut() {
            open.text.end = open.text.end.max(end);
        }
    }

    pub fn code(&mut self, source: Range<usize>) {
        self.whole.push((source, Holds::Code));
    }

    /// The link that opened last, which ends at `end`, closes. Whether it is the outermost.
    pub fn close(&mut self, content: &str, end: usize) -> bool {
        if let Some(Open {
            named: Some(link_type),
            text,
        }) = self.open.pop()
            && let Some(bracket) = content[text.end..end].find(']')
        {
            let bracket = text.end + bracket;
            self.text(text.start..bracket);
            let rest = bracket + 1..end;
            match link_type {
                // Its destination and title are between parentheses.
                LinkType::Inline if rest.len() > 2 => {
                    self.resource(content, rest.start + 1..end - 1)
                }
                // Its label is between brackets.
                LinkType::Reference if rest.len() > 2 => self.text(rest.start + 1..end - 1),
                _ => {}
            }
        }
        self.read_to(end);
        self.open.is_empty()
    }

    fn text(&mut self, source: Range<usize>) {
        if !source.is_empty() {
            self.cuts.extend([source.start, source.end]);
        }
    }

    fn resource(&mut self, content: &str, source: Range<usize>) {
        if let Some((destination, after)) = destination(content, source.clone()) {
            self.whole.push((destination, Holds::Destination));
            if let Some((title, _)) = title(content, after..source.end) {
                self.text(title);
            }
        }
    }

    /// The stretches of `source` to read alone, from end to end of it.
    pub fn within(mut self, source: &Range<usize>) -> Stretches {
        self.cuts.extend([source.start, source.end]);
        self.whole.retain(|(part, _)| !part.is_empty());
        self.cuts.extend(
            self.whole
                .iter()
                .flat_map(|(part, _)| [part.start, part.end]),
        );
        self.cuts.sort_unstable();
        self.cuts.dedup();
        self.whole.sort_by_key(|(part, _)| part.start);
        let mut whole = self.whole.into_iter().peekable();
        self.cuts
            .windows(2)
            .map(|ends| {
                while whole.next_if(|(part, _)| part.start < ends[0]).is_some() {}
                let holds = whole
                    .peek()
                    .filter(|(part, _)| part.start == ends[0])
                    .map_or(Holds::Words, |(_, holds)| *holds);
                (ends[0]..ends[1], holds)
            })
            .collect()
    }
}

/// The definitions (`[label]: destination "title"`) in `gap`, a stretch of `content` between two
/// blocks, each with its parts. pulldown-cmark reports no block where one is, and of two of one
/// label only the first.
pub(super) fn definitions(content: &str, gap: Range<usize>) -> Vec<(Range<usize>, Stretches)> {
    let mut found = Vec::new();
    let mut at = gap.start;
    while let Some(bracket) = content[at..gap.end].find('[') {
        let start = at + bracket;
        match definition(content, start..gap.end) {
            Some((end, parts)) => {
                let source = start..end;
                let parts = parts.within(&source);
                found.push((source, parts));
                at = end;
            }
            // No block holds it, so nothing after it on its line is a definition.
            None => {
                at = content[start..gap.end]
                    .find('\n')
                    .map_or(gap.end, |line| start + line);
            }
        }
    }
    found
}

fn definition(content: &str, source: Range<usize>) -> Option<(usize, Parts)> {
    let label = source.start + 1..unescaped(content, source.start + 1..source.end, ']')?;
    if content.as_bytes().get(label.end + 1) != Some(&b':') {
        return None;
    }
    let mut parts = Parts::default();
    let (destination, after) = destination(content, label.end + 2..source.end)?;
    parts.text(label);
    parts.whole.push((destination, Holds::Destination));
    let mut end = after;
    // A title ends its line, or is none.
    if let Some((title, after)) = title(content, after..source.end)
        && content[after..source.end]
            .lines()
            .next()
            .is_none_or(|line| line.trim().is_empty())
    {
        parts.text(title);
        end = after;
    }
    Some((end, parts))
}

/// The destination after the white space `source` starts with, without its angle brackets, and
/// where what comes after it starts.
fn destination(content: &str, source: Range<usize>) -> Option<(Range<usize>, usize)> {
    let start = after_space(content, &source);
    let text = &content[start..source.end];
    if text.starts_with('<') {
        let end = unescaped(content, start + 1..source.end, '>')?;
        return Some((start + 1..end, end + 1));
    }
    let length = text
        .find(|c: char| c.is_ascii_control() || c == ' ')
        .unwrap_or(text.len());
    let end = start + length;
    (length > 0).then_some((start..end, end))
}

/// The title after the white space `source` starts with, without its quotes, and where what comes
/// after it starts.
fn title(content: &str, source: Range<usize>) -> Option<(Range<usize>, usize)> {
    let start = after_space(content, &source);
    let closer = match content[start..source.end].chars().next()? {
        '(' => ')',
        quote @ ('"' | '\'') => quote,
        _ => return None,
    };
    let end = unescaped(content, start + 1..source.end, closer)?;
    (start > source.start).then_some((start + 1..end, end + 1))
}

/// Past the white space `source` starts with, and past the marks of the quotes that go on at each
/// line it is on.
fn after_space(content: &str, source: &Range<usize>) -> usize {
    let mut is_new_line = false;
    let text = &content[source.clone()];
    let length = text
        .find(|c: char| {
            is_new_line |= matches!(c, '\n' | '\r');
            !matches!(c, ' ' | '\t' | '\n' | '\r') && !(c == '>' && is_new_line)
        })
        .unwrap_or(text.len());
    source.start + length
}

/// Where the first `closer` in `source` is that no backslash escapes.
pub(super) fn unescaped(content: &str, source: Range<usize>, closer: char) -> Option<usize> {
    let mut escaped = false;
    content[source.clone()]
        .char_indices()
        .find(|(_, c)| {
            let closes = *c == closer && !escaped;
            escaped = *c == '\\' && !escaped;
            closes
        })
        .map(|(at, _)| source.start + at)
}
