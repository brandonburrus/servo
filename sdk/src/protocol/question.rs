//! The vocabulary of a model-authored question to the owner and the owner's
//! reply. A question is information, never an approval.

use serde::{Deserialize, Serialize};

use crate::protocol::{CallId, id_type};
use crate::{Error, Result};

id_type! {
    /// Identifies one question from the model, separate from an approval.
    QuestionId
}

/// How the owner answered a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionOutcome {
    /// The owner supplied an answer. The answer itself is command output, not
    /// part of this record.
    Answered,
    /// The owner declined to answer.
    Declined,
    /// The turn, call, or surface ended before an answer was resolved.
    Cancelled,
}

impl QuestionOutcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }
}

/// The owner's reply to a pending question.
///
/// Cancellation and unavailability are errors to the waiting command, not an
/// owner reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionReply {
    /// The owner's non-blank free-form answer, preserved exactly.
    Answered(String),
    /// The owner's chosen offered choices and optional non-blank free-form
    /// context. Choices are distinct and in the order submitted.
    AnsweredChoices {
        choices: Vec<String>,
        context: Option<String>,
    },
    /// The owner declined to answer.
    Declined,
}

/// What the model asked: its question, an optional title, and optional
/// one-line choices. A choice question answers with offered choices and may
/// include optional free-form context.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRequest {
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
    /// Whether a free-form answer may be empty or whitespace-only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_blank: bool,
}

impl QuestionRequest {
    /// A question with no title and a free-form answer.
    #[must_use]
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    #[must_use]
    pub fn with_choices(mut self, choices: Vec<String>, multiple: bool) -> Self {
        self.choices = choices;
        self.multiple = multiple;
        self
    }

    #[must_use]
    pub fn with_allow_blank(mut self, allow_blank: bool) -> Self {
        self.allow_blank = allow_blank;
        self
    }

    /// Trim the title and choices and refuse blank or multiline metadata. The
    /// question keeps its exact whitespace for display.
    pub fn validate(mut self) -> Result<Self> {
        if self.question.trim().is_empty() {
            return Err(Error::Invalid("question must not be blank".to_owned()));
        }
        if let Some(title) = self.title {
            let title = title.trim();
            if title.is_empty() {
                return Err(Error::Invalid(
                    "question title must not be blank".to_owned(),
                ));
            }
            if title.contains(['\n', '\r']) {
                return Err(Error::Invalid("question title must be one line".to_owned()));
            }
            self.title = Some(title.to_owned());
        }
        let mut choices = Vec::with_capacity(self.choices.len());
        for choice in self.choices {
            let choice = choice.trim();
            if choice.is_empty() {
                return Err(Error::Invalid(
                    "question choices must not be blank".to_owned(),
                ));
            }
            if choice.contains(['\n', '\r']) {
                return Err(Error::Invalid(
                    "question choices must be one line".to_owned(),
                ));
            }
            if choices.iter().any(|existing| existing == choice) {
                return Err(Error::Invalid(
                    "question choices must be distinct".to_owned(),
                ));
            }
            choices.push(choice.to_owned());
        }
        if self.multiple && choices.is_empty() {
            return Err(Error::Invalid(
                "a multi-select question needs choices".to_owned(),
            ));
        }
        self.choices = choices;
        Ok(self)
    }
}

/// One question as the log tells it. The answer is never stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionRecord {
    pub question_id: QuestionId,
    pub call_id: CallId,
    pub question: String,
    pub title: Option<String>,
    pub choices: Vec<String>,
    pub multiple: bool,
    /// Absent while the question is pending.
    pub outcome: Option<QuestionOutcome>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::EventPayload;

    #[test]
    fn a_question_records_the_redacted_text_and_its_call() {
        let payload = EventPayload::QuestionRequested {
            question_id: QuestionId::from("q_1"),
            call_id: CallId::from("call_1"),
            question: "Which file?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
        };

        let json = serde_json::to_value(&payload).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "type": "question.requested",
                "question_id": "q_1",
                "call_id": "call_1",
                "question": "Which file?",
                "multiple": false
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn question_metadata_round_trips_and_stays_optional_on_the_wire() {
        let payload = EventPayload::QuestionRequested {
            question_id: QuestionId::from("q_1"),
            call_id: CallId::from("call_1"),
            question: "Which checks?\nKeep both.?".to_owned(),
            title: Some("Checks".to_owned()),
            choices: vec!["Lint".to_owned(), "Tests".to_owned()],
            multiple: true,
            allow_blank: false,
        };

        let json = serde_json::to_value(&payload).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "type": "question.requested",
                "question_id": "q_1",
                "call_id": "call_1",
                "question": "Which checks?\nKeep both.?",
                "title": "Checks",
                "choices": ["Lint", "Tests"],
                "multiple": true
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );

        let old = serde_json::json!({
            "type": "question.requested",
            "question_id": "q_2",
            "call_id": "call_2",
            "question": "Earlier?"
        });
        assert_eq!(
            serde_json::from_value::<EventPayload>(old).unwrap(),
            EventPayload::QuestionRequested {
                question_id: QuestionId::from("q_2"),
                call_id: CallId::from("call_2"),
                question: "Earlier?".to_owned(),
                title: None,
                choices: Vec::new(),
                multiple: false,
                allow_blank: false,
            }
        );
    }

    #[test]
    fn a_question_trims_metadata_and_keeps_the_question_exact() {
        let request = QuestionRequest::new("  Which branch?\n  ")
            .with_title("  Branch  ")
            .with_choices(vec!["  Lint ".to_owned(), " Tests\t".to_owned()], true)
            .validate()
            .expect("valid question");

        assert_eq!(
            request,
            QuestionRequest {
                question: "  Which branch?\n  ".to_owned(),
                title: Some("Branch".to_owned()),
                choices: vec!["Lint".to_owned(), "Tests".to_owned()],
                multiple: true,
                allow_blank: false,
            }
        );
    }

    #[test]
    fn a_question_refuses_blank_multiline_or_duplicate_metadata() {
        let blank = QuestionRequest::new(" \n ");
        assert!(blank.validate().is_err());
        let blank_title = QuestionRequest::new("Which?").with_title(" \t ");
        assert!(blank_title.validate().is_err());
        let multiline_title = QuestionRequest::new("Which?").with_title("Line\nTwo");
        assert!(multiline_title.validate().is_err());
        let blank_choice = QuestionRequest::new("Which?")
            .with_choices(vec![" Lint ".to_owned(), " \t".to_owned()], false);
        assert!(blank_choice.validate().is_err());
        let multiline_choice =
            QuestionRequest::new("Which?").with_choices(vec!["Li\nnt".to_owned()], false);
        assert!(multiline_choice.validate().is_err());
        let duplicates = QuestionRequest::new("Which?")
            .with_choices(vec!["Lint".to_owned(), " Lint ".to_owned()], true);
        assert!(duplicates.validate().is_err());
        let empty_multiple = QuestionRequest::new("Which?").with_choices(Vec::new(), true);
        assert!(empty_multiple.validate().is_err());
    }

    #[test]
    fn a_question_resolution_carries_only_an_outcome() {
        let payload = EventPayload::QuestionResolved {
            question_id: QuestionId::from("q_1"),
            outcome: QuestionOutcome::Answered,
        };

        let json = serde_json::to_value(&payload).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "type": "question.resolved",
                "question_id": "q_1",
                "outcome": "answered"
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn question_events_do_not_decode_as_approval_events() {
        let requested = serde_json::json!({
            "type": "approval.requested",
            "question_id": "q_1",
            "call_id": "call_1",
            "question": "Which file?"
        });
        assert!(serde_json::from_value::<EventPayload>(requested).is_err());

        let resolved = serde_json::json!({
            "type": "approval.resolved",
            "question_id": "q_1",
            "outcome": "answered"
        });
        assert!(serde_json::from_value::<EventPayload>(resolved).is_err());
    }

    #[test]
    fn question_ids_round_trip_as_opaque_strings() {
        let id = QuestionId::from("q_7");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"q_7\"");
        assert_eq!(serde_json::from_str::<QuestionId>("\"q_7\"").unwrap(), id);
        assert_eq!(id.to_string(), "q_7");
        assert_eq!(id.as_str(), "q_7");
    }

    #[test]
    fn question_events_do_not_decode_as_approval_events_and_approval_events_do_not_decode_as_questions()
     {
        let question_requested = serde_json::json!({
            "type": "question.requested",
            "question_id": "q_1",
            "call_id": "call_1",
            "question": "Which file?"
        });
        assert!(serde_json::from_value::<EventPayload>(question_requested.clone()).is_ok());
        let mut approval_shape = question_requested;
        approval_shape["type"] = serde_json::json!("approval.requested");
        assert!(serde_json::from_value::<EventPayload>(approval_shape).is_err());

        let approval_requested = serde_json::json!({
            "type": "approval.requested",
            "approval_id": "apr_1",
            "call_id": "call_1",
            "kind": "sandbox.escalation",
            "detail": {"exit_code": 1, "denials": [], "grant": null}
        });
        assert!(serde_json::from_value::<EventPayload>(approval_requested.clone()).is_ok());
        let mut question_shape = approval_requested;
        question_shape["type"] = serde_json::json!("question.requested");
        assert!(serde_json::from_value::<EventPayload>(question_shape).is_err());

        let resolved = serde_json::json!({
            "type": "question.resolved",
            "question_id": "q_1",
            "outcome": "answered"
        });
        let mut approval_resolved = resolved;
        approval_resolved["type"] = serde_json::json!("approval.resolved");
        assert!(serde_json::from_value::<EventPayload>(approval_resolved).is_err());

        let approval_resolved = serde_json::json!({
            "type": "approval.resolved",
            "approval_id": "apr_1",
            "decision": "allow_once",
            "by": "owner"
        });
        let mut question_resolved = approval_resolved;
        question_resolved["type"] = serde_json::json!("question.resolved");
        assert!(serde_json::from_value::<EventPayload>(question_resolved).is_err());
    }

    #[test]
    fn a_resolved_question_records_no_answer_text() {
        let payload = EventPayload::QuestionResolved {
            question_id: QuestionId::from("q_1"),
            outcome: QuestionOutcome::Answered,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "question.resolved",
                "question_id": "q_1",
                "outcome": "answered"
            })
        );
        assert!(json.get("answer").is_none());
    }

    #[test]
    fn every_outcome_round_trips() {
        for (outcome, text) in [
            (QuestionOutcome::Answered, "\"answered\""),
            (QuestionOutcome::Declined, "\"declined\""),
            (QuestionOutcome::Cancelled, "\"cancelled\""),
        ] {
            assert_eq!(serde_json::to_string(&outcome).unwrap(), text);
            assert_eq!(
                serde_json::from_str::<QuestionOutcome>(text).unwrap(),
                outcome
            );
            assert_eq!(outcome.as_str(), text.trim_matches('"'));
        }
    }

    #[test]
    fn an_unknown_outcome_is_refused() {
        assert!(serde_json::from_str::<QuestionOutcome>("\"allowed\"").is_err());
    }

    #[test]
    fn a_snapshot_without_questions_starts_with_none() {
        use crate::protocol::SessionSnapshot;

        assert!(SessionSnapshot::default().questions.is_empty());
    }

    #[test]
    fn an_old_log_line_still_decodes_beside_question_events() {
        let old = r#"{"seq":1,"ts":"2026-12-09T10:00:00.000Z","type":"warning","code":"truncated","message":"reply hit the token limit"}"#;
        assert!(serde_json::from_str::<crate::protocol::Event>(old).is_ok());
    }
}
