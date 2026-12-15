//! The message box's rules, free of any UI: what was picked in its text and where (`picks`),
//! a line naming a bot's command and what sending it comes to (`commands`), the `@` word being
//! typed and what it may tag (`tags`), the `:` word and the emoji it may be (`emoji`), who is
//! typing said as a sentence (`typing`), drafts kept on the device (`drafts`), the names files
//! pasted or dropped go by (`transferred`), the times a message may be scheduled for
//! (`schedule`), and how long a message is.

pub mod commands;
pub mod drafts;
pub mod emoji;
pub mod picks;
pub mod schedule;
pub mod tags;
pub mod transferred;
pub mod typing;

/// How long a message's text is, counted as the deployment's `Limits.messageChars` is
/// (`messageLength`): in characters, Unicode scalar values, of the text as sent, its tags and
/// custom emoji written out as references.
pub fn message_length(content: &str) -> usize {
    content.chars().count()
}

/// From how near the limit the message box counts what is written.
pub const COUNT_WITHIN: usize = 1_000;

/// What the line beneath the message box says of the text's length (`MessageLengthNote`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthNote {
    /// Nothing: the text is well within the limit, or the limit is not known.
    Quiet,
    /// The count, near the limit.
    Count { length: usize, max: usize },
    /// The count, and how far past the limit it is, while sending waits.
    Over { length: usize, max: usize },
}

impl LengthNote {
    pub fn of(length: usize, max: Option<usize>) -> LengthNote {
        match max {
            Some(max) if length > max => LengthNote::Over { length, max },
            Some(max) if length + COUNT_WITHIN >= max => LengthNote::Count { length, max },
            Some(_) | None => LengthNote::Quiet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_characters_not_bytes_or_code_units() {
        assert_eq!(message_length("a😀é"), 3);
        assert_eq!(message_length(""), 0);
    }

    #[test]
    fn counts_only_near_the_limit_and_says_how_far_past_it() {
        assert_eq!(LengthNote::of(5, None), LengthNote::Quiet);
        assert_eq!(LengthNote::of(2_999, Some(4_000)), LengthNote::Quiet);
        assert_eq!(
            LengthNote::of(3_000, Some(4_000)),
            LengthNote::Count {
                length: 3_000,
                max: 4_000
            }
        );
        assert_eq!(
            LengthNote::of(4_000, Some(4_000)),
            LengthNote::Count {
                length: 4_000,
                max: 4_000
            }
        );
        assert_eq!(
            LengthNote::of(4_001, Some(4_000)),
            LengthNote::Over {
                length: 4_001,
                max: 4_000
            }
        );
        assert_eq!(
            LengthNote::of(10, Some(500)),
            LengthNote::Count {
                length: 10,
                max: 500
            }
        );
    }
}
