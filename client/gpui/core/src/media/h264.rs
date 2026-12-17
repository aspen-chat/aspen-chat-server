//! Whether the app asks to download Cisco's OpenH264, the decoder of H.264 videos on Linux
//! (`aspen_client_media::openh264`). It asks once on an install, after a sign-in completes, and
//! only where no library is there to use: one of the system's, or Cisco's already downloaded. A
//! reader who declined, or closed the question, downloads it from Settings instead. The answer is
//! kept on the install ([`crate::preferences::OPENH264_QUESTION`]).

use serde::Serialize;
use serde_json::Value;

/// Where the install stands with the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Question {
    /// Never shown.
    Unasked,
    /// Shown and not answered yet, or the app closed while it showed: never shown again.
    Asked,
    /// Closed without downloading.
    Declined,
    /// Downloading was chosen, from the question or Settings.
    Accepted,
}

impl Question {
    /// A question as kept. Any other text is a newer build's answer, which was an answer all the
    /// same, so it reads as [`Question::Asked`] and is never asked again; what is no text reads as
    /// nothing kept.
    pub fn parse(raw: &Value) -> Option<Question> {
        Some(match raw.as_str()? {
            "unasked" => Question::Unasked,
            "asked" => Question::Asked,
            "declined" => Question::Declined,
            "accepted" => Question::Accepted,
            _ => Question::Asked,
        })
    }

    /// Whether to ask now, as a sign-in completes, with `library` saying whether a library is
    /// there to use.
    pub fn asks(self, library: bool) -> bool {
        match self {
            Question::Unasked => !library,
            Question::Asked | Question::Declined | Question::Accepted => false,
        }
    }

    /// What is kept once the question is closed: declined, unless downloading was chosen.
    pub fn closed(self) -> Question {
        match self {
            Question::Accepted => Question::Accepted,
            Question::Unasked | Question::Asked | Question::Declined => Question::Declined,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Question;
    use serde_json::json;

    #[test]
    fn the_question_is_asked_once() {
        assert!(Question::Unasked.asks(false));
        // As it shows, it is kept asked, so neither another sign-in nor a restart with it open
        // asks again, whatever becomes of the answer.
        for kept in [
            Question::Asked,
            Question::Asked.closed(),
            Question::Accepted,
            Question::Accepted.closed(),
        ] {
            assert!(!kept.asks(false), "{kept:?} asks again");
        }
        assert_eq!(Question::Asked.closed(), Question::Declined);
        assert_eq!(Question::Accepted.closed(), Question::Accepted);
    }

    #[test]
    fn nothing_is_asked_where_a_library_is_there() {
        assert!(!Question::Unasked.asks(true));
    }

    #[test]
    fn a_kept_answer_reads_back_and_an_unknown_one_is_never_asked_again() {
        for question in [
            Question::Unasked,
            Question::Asked,
            Question::Declined,
            Question::Accepted,
        ] {
            let kept = serde_json::to_value(question).unwrap();
            assert_eq!(Question::parse(&kept), Some(question));
        }
        assert_eq!(Question::parse(&json!("later")), Some(Question::Asked));
        assert_eq!(Question::parse(&json!(true)), None);
    }
}
