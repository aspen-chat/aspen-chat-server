//! What a report form asks before it may be sent (`ReportDialog.tsx`): a category from those the
//! deployment offers; for a profile, at least one of its aspects; and, for Other, an explanation.

use aspen_wire::message_enum::ReportCategory;
use aspen_wire::report::{BuiltinCategory, ProfileAspect};

/// Whether `category` needs the reporter to say what is wrong in their own words: Other does,
/// since its name says nothing of the matter.
pub fn explanation_required(category: &ReportCategory) -> bool {
    category.builtin == Some(BuiltinCategory::Other)
}

/// What the reporter has chosen and written so far.
pub struct ReportDraft<'a> {
    pub category: Option<&'a ReportCategory>,
    /// Whether the report is of a profile, which names the aspects that are wrong with it.
    pub names_aspects: bool,
    pub aspects: &'a [ProfileAspect],
    pub explanation: &'a str,
}

/// What a ready report sends beside its category.
#[derive(Debug, PartialEq, Eq)]
pub struct ReportWords<R> {
    /// The explanation trimmed, `None` when nothing was written.
    pub explanation: Option<R>,
}

impl ReportDraft<'_> {
    /// The words the report sends, or `None` while it may not be sent: no category is chosen, a
    /// profile's report names no aspect, Other has no explanation, or the explanation is one the
    /// request cannot carry (longer than it allows), which the form's own limit keeps from being
    /// typed.
    pub fn words<R: TryFrom<String>>(&self) -> Option<ReportWords<R>> {
        let category = self.category?;
        if self.names_aspects && self.aspects.is_empty() {
            return None;
        }
        let said = self.explanation.trim();
        if said.is_empty() {
            return (!explanation_required(category)).then_some(ReportWords { explanation: None });
        }
        Some(ReportWords {
            explanation: Some(R::try_from(said.to_owned()).ok()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::ReportCategoryId;

    /// A request's explanation that refuses more than five characters.
    #[derive(Debug, PartialEq, Eq)]
    struct Short(String);

    impl TryFrom<String> for Short {
        type Error = ();
        fn try_from(text: String) -> Result<Self, ()> {
            if text.chars().count() > 5 {
                Err(())
            } else {
                Ok(Short(text))
            }
        }
    }

    fn category(builtin: Option<BuiltinCategory>) -> ReportCategory {
        ReportCategory {
            id: ReportCategoryId::new(),
            builtin,
            name: "Spam".to_owned(),
            description: None,
            hidden: false,
        }
    }

    fn draft<'a>(
        category: Option<&'a ReportCategory>,
        names_aspects: bool,
        aspects: &'a [ProfileAspect],
        explanation: &'a str,
    ) -> ReportDraft<'a> {
        ReportDraft {
            category,
            names_aspects,
            aspects,
            explanation,
        }
    }

    #[test]
    fn a_report_needs_a_category() {
        assert_eq!(draft(None, false, &[], "why").words::<Short>(), None);
    }

    #[test]
    fn other_needs_words_that_are_not_only_space() {
        let other = category(Some(BuiltinCategory::Other));
        assert_eq!(
            draft(Some(&other), false, &[], "  \n").words::<Short>(),
            None
        );
        assert_eq!(
            draft(Some(&other), false, &[], " why ").words::<Short>(),
            Some(ReportWords {
                explanation: Some(Short("why".to_owned()))
            })
        );
    }

    #[test]
    fn other_categories_send_no_explanation_when_none_is_written() {
        for builtin in [Some(BuiltinCategory::Spam), None] {
            let chosen = category(builtin);
            assert_eq!(
                draft(Some(&chosen), false, &[], " ").words::<Short>(),
                Some(ReportWords { explanation: None })
            );
        }
    }

    #[test]
    fn a_profile_report_names_an_aspect() {
        let spam = category(Some(BuiltinCategory::Spam));
        assert_eq!(draft(Some(&spam), true, &[], "").words::<Short>(), None);
        assert!(
            draft(Some(&spam), true, &[ProfileAspect::Bio], "")
                .words::<Short>()
                .is_some()
        );
    }

    #[test]
    fn an_explanation_past_the_request_limit_is_not_sent() {
        let spam = category(Some(BuiltinCategory::Spam));
        assert_eq!(
            draft(Some(&spam), false, &[], "abcdef").words::<Short>(),
            None
        );
        assert!(
            draft(Some(&spam), false, &[], " abcde ")
                .words::<Short>()
                .is_some()
        );
    }
}
