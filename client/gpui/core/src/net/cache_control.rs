//! What a `Cache-Control` answer says may be kept (RFC 9111, section 5.2): the header is read
//! whole by its grammar, a list of directives each a token with an optional value, a token or a
//! quoted string, and its directives are matched by their whole names, as HTTP compares them,
//! without regard to case. A header that does not follow the grammar says nothing, and nothing
//! is kept of its answer.

/// Whether an answer whose `Cache-Control` is `header` may be kept on this device and given
/// again for its address with no request: it says `immutable`, that what is at the address never
/// changes, and not `no-store`. `private` forbids only caches shared between people, which this
/// one is not.
pub fn kept_forever(header: &str) -> bool {
    let Some(directives) = directives(header) else {
        return false;
    };
    let says = |name: &str| {
        directives
            .iter()
            .any(|said| said.eq_ignore_ascii_case(name))
    };
    says("immutable") && !says("no-store")
}

/// The names of `header`'s directives, or `None` where it does not follow the grammar.
fn directives(header: &str) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    let mut rest = header;
    loop {
        rest = rest.trim_start_matches(is_whitespace);
        // A list may hold empty elements (RFC 9110, section 5.6.1.2).
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            continue;
        }
        if rest.is_empty() {
            return Some(names);
        }
        let name_end = rest.find(|c: char| !is_token(c)).unwrap_or(rest.len());
        if name_end == 0 {
            return None;
        }
        names.push(&rest[..name_end]);
        rest = &rest[name_end..];
        if let Some(value) = rest.strip_prefix('=') {
            rest = match value.strip_prefix('"') {
                Some(quoted) => after_quoted(quoted)?,
                None => {
                    let value_end = value.find(|c: char| !is_token(c)).unwrap_or(value.len());
                    if value_end == 0 {
                        return None;
                    }
                    &value[value_end..]
                }
            };
        }
        rest = rest.trim_start_matches(is_whitespace);
        match rest.strip_prefix(',') {
            Some(after) => rest = after,
            None if rest.is_empty() => return Some(names),
            None => return None,
        }
    }
}

/// What follows a quoted string whose opening quote is already read, or `None` where it is not
/// closed.
fn after_quoted(quoted: &str) -> Option<&str> {
    let mut characters = quoted.char_indices();
    while let Some((at, character)) = characters.next() {
        match character {
            '"' => return Some(&quoted[at + 1..]),
            '\\' => {
                characters.next()?;
            }
            _ => {}
        }
    }
    None
}

fn is_whitespace(character: char) -> bool {
    character == ' ' || character == '\t'
}

/// A `tchar` (RFC 9110, section 5.6.2).
fn is_token(character: char) -> bool {
    character.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(character)
}

#[cfg(test)]
mod tests {
    use super::kept_forever;

    #[test]
    fn what_storage_says_of_its_files_keeps_them() {
        assert!(kept_forever("public, max-age=31536000, immutable"));
        assert!(kept_forever("IMMUTABLE"));
        assert!(kept_forever(" immutable ,, max-age=1"));
        assert!(kept_forever("private, immutable"));
        assert!(kept_forever(r#"immutable, community="a, \"b\" no-store""#));
    }

    #[test]
    fn an_answer_that_may_change_or_must_not_be_stored_is_not_kept() {
        assert!(!kept_forever(""));
        assert!(!kept_forever("public, max-age=31536000"));
        assert!(!kept_forever("no-cache"));
        assert!(!kept_forever("immutable, no-store"));
        assert!(!kept_forever("immutable-ish"));
        assert!(!kept_forever("not-immutable"));
        assert!(!kept_forever("max-age=immutable"));
    }

    #[test]
    fn a_header_that_does_not_follow_the_grammar_says_nothing() {
        assert!(!kept_forever("immutable; max-age=1"));
        assert!(!kept_forever("immutable, max-age="));
        assert!(!kept_forever(r#"immutable, x="unclosed"#));
        assert!(!kept_forever("immutable max-age=1"));
        assert!(!kept_forever("immutable, =1"));
    }
}
