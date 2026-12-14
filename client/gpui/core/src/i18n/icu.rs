//! ICU MessageFormat, read as `intl-messageformat` (the TypeScript client's formatter) reads the
//! same catalogue: arguments, `number`, `plural` (with `offset:` and `=n` forms), `selectordinal`,
//! `select`, `#`, and apostrophe quoting. Angle brackets are text, as the TypeScript client
//! parses with `ignoreTag`. `build.rs` includes this file too, to know each template's arguments.

/// One piece of a parsed template.
#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    /// Text, with its quoting undone.
    Text(String),
    /// `{name}`: a value written as given.
    Argument(String),
    /// `{name, number}`: a number written in the reader's locale.
    Number(String),
    /// `{name, plural, …}` or `{name, selectordinal, …}`: the form the number takes.
    Plural {
        name: String,
        offset: f64,
        ordinal: bool,
        options: Vec<(Selector, Vec<Element>)>,
    },
    /// `{name, select, …}`: the form named by a value.
    Select {
        name: String,
        options: Vec<(String, Vec<Element>)>,
    },
    /// `#` inside a plural's form: its number, less the offset, in the reader's locale.
    Pound,
}

/// What chooses a plural's form.
#[derive(Debug, Clone, PartialEq)]
pub enum Selector {
    /// `=n`: exactly this number.
    Exact(f64),
    /// `zero`, `one`, `two`, `few`, `many`, or `other`: the language's category.
    Category(String),
}

/// How an argument is used, which says what type a caller gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    /// Written as text.
    Text,
    /// Formatted or chosen by as a number.
    Number,
}

/// Why a template is not MessageFormat; it is then shown as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub offset: usize,
    pub reason: &'static str,
}

/// A parsed template, and where each run of its text lies in the source (byte ranges), which the
/// pseudo-locales transform while leaving the syntax as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub elements: Vec<Element>,
    pub text_runs: Vec<(usize, usize)>,
}

pub fn parse(source: &str) -> Result<Parsed, ParseError> {
    let mut parser = Parser {
        source,
        position: 0,
        text_runs: Vec::new(),
    };
    let elements = parser.elements(false, false)?;
    if parser.position < source.len() {
        return Err(parser.error("unmatched closing brace"));
    }
    parser.text_runs.sort_unstable();
    Ok(Parsed {
        elements,
        text_runs: parser.text_runs,
    })
}

/// Every argument `elements` name and how each is used; a name used both ways is a number.
pub fn arguments(elements: &[Element], into: &mut Vec<(String, Use)>) {
    fn note(into: &mut Vec<(String, Use)>, name: &str, how: Use) {
        match into.iter_mut().find(|(n, _)| n == name) {
            Some((_, used)) => *used = (*used).max(how),
            None => into.push((name.to_owned(), how)),
        }
    }
    for element in elements {
        match element {
            Element::Text(_) | Element::Pound => {}
            Element::Argument(name) => note(into, name, Use::Text),
            Element::Number(name) => note(into, name, Use::Number),
            Element::Plural { name, options, .. } => {
                note(into, name, Use::Number);
                for (_, form) in options {
                    arguments(form, into);
                }
            }
            Element::Select { name, options } => {
                note(into, name, Use::Text);
                for (_, form) in options {
                    arguments(form, into);
                }
            }
        }
    }
}

struct Parser<'a> {
    source: &'a str,
    position: usize,
    text_runs: Vec<(usize, usize)>,
}

impl Parser<'_> {
    fn error(&self, reason: &'static str) -> ParseError {
        ParseError {
            offset: self.position,
            reason,
        }
    }

    fn peek(&self) -> Option<char> {
        self.source[self.position..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.position += c.len_utf8();
        Some(c)
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    /// A run of elements, up to a `}` that closes an enclosing form (not consumed) or the end.
    fn elements(&mut self, in_plural: bool, in_form: bool) -> Result<Vec<Element>, ParseError> {
        let mut elements = Vec::new();
        let mut text = String::new();
        let mut text_start = self.position;
        loop {
            match self.peek() {
                None => break,
                Some('}') => {
                    if in_form {
                        break;
                    }
                    return Err(self.error("unmatched closing brace"));
                }
                Some('{') => {
                    self.flush_text(&mut elements, &mut text, text_start);
                    elements.push(self.argument(in_plural)?);
                    text_start = self.position;
                }
                Some('#') if in_plural => {
                    self.flush_text(&mut elements, &mut text, text_start);
                    self.bump();
                    elements.push(Element::Pound);
                    text_start = self.position;
                }
                Some('\'') => self.quoted(&mut text, in_plural),
                Some(c) => {
                    self.bump();
                    text.push(c);
                }
            }
        }
        self.flush_text(&mut elements, &mut text, text_start);
        Ok(elements)
    }

    fn flush_text(&mut self, elements: &mut Vec<Element>, text: &mut String, start: usize) {
        if !text.is_empty() {
            self.text_runs.push((start, self.position));
            elements.push(Element::Text(std::mem::take(text)));
        }
    }

    /// An apostrophe: `''` is one; before a character with syntax of its own it quotes up to the
    /// next lone apostrophe; anywhere else it is itself.
    fn quoted(&mut self, text: &mut String, in_plural: bool) {
        self.bump();
        match self.peek() {
            Some('\'') => {
                self.bump();
                text.push('\'');
            }
            Some('{' | '}') => self.quote_body(text),
            Some('#') if in_plural => self.quote_body(text),
            _ => text.push('\''),
        }
    }

    fn quote_body(&mut self, text: &mut String) {
        while let Some(c) = self.bump() {
            if c == '\'' {
                if self.peek() == Some('\'') {
                    self.bump();
                    text.push('\'');
                } else {
                    return;
                }
            } else {
                text.push(c);
            }
        }
    }

    fn identifier(&mut self) -> Result<String, ParseError> {
        self.skip_whitespace();
        let start = self.position;
        while self
            .peek()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | ',' | '#' | '\''))
        {
            self.bump();
        }
        if self.position == start {
            return Err(self.error("expected a name"));
        }
        let name = self.source[start..self.position].to_owned();
        self.skip_whitespace();
        Ok(name)
    }

    fn expect(&mut self, wanted: char, reason: &'static str) -> Result<(), ParseError> {
        if self.peek() == Some(wanted) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(reason))
        }
    }

    fn argument(&mut self, in_plural: bool) -> Result<Element, ParseError> {
        self.expect('{', "expected an opening brace")?;
        let name = self.identifier()?;
        match self.peek() {
            Some('}') => {
                self.bump();
                return Ok(Element::Argument(name));
            }
            Some(',') => {
                self.bump();
            }
            _ => return Err(self.error("expected a comma or a closing brace")),
        }
        let kind = self.identifier()?;
        match kind.as_str() {
            "number" => {
                // A style (`integer`, a skeleton) is read and the default number format used:
                // the catalogue writes none.
                if self.peek() == Some(',') {
                    self.bump();
                    while self.peek().is_some_and(|c| c != '}') {
                        self.bump();
                    }
                }
                self.expect('}', "expected a closing brace")?;
                Ok(Element::Number(name))
            }
            "plural" | "selectordinal" => {
                self.expect(',', "expected a comma")?;
                self.skip_whitespace();
                let mut offset = 0.0;
                if self.source[self.position..].starts_with("offset:") {
                    self.position += "offset:".len();
                    let value = self.identifier()?;
                    offset = value
                        .parse()
                        .map_err(|_| self.error("expected a number after offset:"))?;
                }
                let mut options = Vec::new();
                while self.peek() != Some('}') {
                    let selector = self.identifier()?;
                    let selector = match selector.strip_prefix('=') {
                        Some(number) => Selector::Exact(
                            number
                                .parse()
                                .map_err(|_| self.error("expected a number after ="))?,
                        ),
                        None => Selector::Category(selector),
                    };
                    let form = self.form(true)?;
                    options.push((selector, form));
                    self.skip_whitespace();
                    if self.peek().is_none() {
                        return Err(self.error("unclosed plural"));
                    }
                }
                self.bump();
                if !options
                    .iter()
                    .any(|(s, _)| *s == Selector::Category("other".into()))
                {
                    return Err(self.error("a plural needs an `other` form"));
                }
                Ok(Element::Plural {
                    name,
                    offset,
                    ordinal: kind == "selectordinal",
                    options,
                })
            }
            "select" => {
                self.expect(',', "expected a comma")?;
                let mut options = Vec::new();
                self.skip_whitespace();
                while self.peek() != Some('}') {
                    let key = self.identifier()?;
                    // `#` in a select inside a plural is still the plural's number.
                    let form = self.form(in_plural)?;
                    options.push((key, form));
                    self.skip_whitespace();
                    if self.peek().is_none() {
                        return Err(self.error("unclosed select"));
                    }
                }
                self.bump();
                if !options.iter().any(|(k, _)| k == "other") {
                    return Err(self.error("a select needs an `other` form"));
                }
                Ok(Element::Select { name, options })
            }
            _ => Err(self.error("unknown argument type")),
        }
    }

    /// `{…}`, one form of a plural or select.
    fn form(&mut self, in_plural: bool) -> Result<Vec<Element>, ParseError> {
        self.skip_whitespace();
        self.expect('{', "expected a form in braces")?;
        let elements = self.elements(in_plural, true)?;
        self.expect('}', "unclosed form")?;
        Ok(elements)
    }
}
