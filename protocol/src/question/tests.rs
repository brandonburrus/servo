use super::*;
use crate::EventPayload;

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
        own_words: false,
        look: crate::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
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
        own_words: false,
        look: crate::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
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
            own_words: false,
            look: crate::QuestionLook::default(),
            page: None,
            agent: None,
            steps: Vec::new(),
            later: false,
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
            own_words: false,
            look: QuestionLook::default(),
            page: None,
            steps: Vec::new(),
            later: false,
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
        said: None,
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
        said: None,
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
    use crate::SessionSnapshot;

    assert!(SessionSnapshot::default().questions.is_empty());
}

#[test]
fn an_old_log_line_still_decodes_beside_question_events() {
    let old = r#"{"seq":1,"ts":"2026-12-09T10:00:00.000Z","type":"warning","code":"truncated","message":"reply hit the token limit"}"#;
    assert!(serde_json::from_str::<crate::Event>(old).is_ok());
}

fn page() -> QuestionPage {
    let field = QuestionLine::Field {
        name: "Folder".to_owned(),
        value: "~/servo".to_owned(),
        warns: false,
    };
    let text = |text: &str| text.to_owned();
    let lines = vec![
        field,
        QuestionLine::code("Look", "python"),
        QuestionLine::Note { text: text("Note") },
        QuestionLine::Added { text: text("new") },
        QuestionLine::Removed { text: text("old") },
    ];
    let path = vec!["Proposed automation".to_owned()];
    QuestionPage::new(path, "What for", vec![QuestionSection::new("Task", lines)])
}

#[test]
fn a_page_needs_choices_of_which_one_is_taken() {
    let choices = || vec!["Save".to_owned(), "No".to_owned()];
    let asked = |many| QuestionRequest::new("Save it?").with_choices(choices(), many);
    let paged = asked(false).with_page(page()).validate().unwrap();
    assert_eq!(paged.page.as_deref(), Some(&page()));
    let many = asked(true).with_page(page());
    assert!(many.validate().is_err());
    let open = QuestionRequest::new("Save it?").with_page(page());
    assert!(open.validate().is_err());
}

#[test]
fn every_text_of_a_page_can_be_changed() {
    let mut page = page();
    let count = page.texts_mut().map(|text| *text = "x".to_owned()).count();
    assert_eq!(count, 9);
    let json = serde_json::to_string(&page).unwrap();
    for text in [
        "Folder", "servo", "Look", "Note", "new", "old", "What for", "Proposed",
    ] {
        assert!(!json.contains(text), "{text} is still in {json}");
    }
}

/// A line that a later version adds is kept as something that is missing, so that the page
/// can say so.
#[test]
fn a_page_with_a_line_of_a_later_version_still_reads() {
    let json = serde_json::json!({
        "path": [], "about": "",
        "sections": [{ "title": "Task", "lines": [
            { "type": "picture", "file": "a.png" },
            { "type": "text", "text": "Look" },
        ]}],
    });
    let page: QuestionPage = serde_json::from_value(json).unwrap();
    let look = QuestionLine::text("Look");
    assert_eq!(page.sections[0].lines, [QuestionLine::Unknown, look]);
}

#[test]
fn a_secret_is_only_written_out_where_it_is_sent() {
    let reply = QuestionReply::Secret(SecretAnswer::new("k-123"));
    assert!(!format!("{reply:?}").contains("k-123"));
    let json = serde_json::to_value(&reply).unwrap();
    assert_eq!(json, serde_json::json!({ "secret": "k-123" }));
    let read: QuestionReply = serde_json::from_value(json).unwrap();
    assert_eq!(read, reply);
}

#[test]
fn a_question_for_a_secret_is_one_field_on_one_line() {
    let asked = || QuestionRequest::new("Key?").with_secret();
    let look = asked().validate().unwrap().look;
    assert!(look.secret && look.one_line);
    let choices = asked().with_choices(vec!["A".to_owned()], false);
    assert!(choices.validate().is_err());
    assert!(asked().with_allow_blank(true).validate().is_err());
}

#[test]
fn what_a_box_says_beside_its_question_is_on_one_line() {
    let asked = || QuestionRequest::new("Key?");
    let good = asked()
        .with_keys("Check", "Back")
        .with_refusal(Some("No.".to_owned()));
    let look = good.validate().unwrap().look;
    assert!(look.refused);
    assert_eq!(look.submit.as_deref(), Some("Check"));
    assert_eq!(look.decline.as_deref(), Some("Back"));
    assert!(!asked().with_refusal(None).look.refused);
    let refusal = asked().with_refusal(Some("a\nb".to_owned()));
    assert!(refusal.validate().is_err());
    assert!(asked().with_keys("a\nb", "c").validate().is_err());
    assert!(asked().with_keys("a", "b\rc").validate().is_err());
}

#[test]
fn only_an_answer_is_one() {
    let yes = QuestionReply::Answered("yes".to_owned());
    assert_eq!(Asked::Answered(yes.clone()).answer().unwrap(), yes);
    let why = |asked: Asked| asked.answer().unwrap_err().to_string();
    assert!(why(Asked::Declined).contains("declined"));
    assert!(why(Asked::Cancelled).contains("cancelled"));
    assert!(why(Asked::Nobody("gone".to_owned())).contains("gone"));
}

#[test]
fn only_choices_of_a_question_that_takes_several_start_picked() {
    let asked = |multiple, picked| {
        let choices = vec!["Lint".to_owned(), "Tests".to_owned()];
        let asked = QuestionRequest::new("Which?").with_choices(choices, multiple);
        asked.with_picked(picked).validate()
    };
    assert_eq!(asked(true, vec![0, 1]).unwrap().look.picked, [0, 1]);
    assert!(asked(false, vec![0]).is_err());
    assert!(asked(true, vec![2]).is_err());
}

/// A field that holds text and is left out of this is logged as it was written.
#[test]
fn every_text_of_a_question_can_be_changed() {
    let mut request = QuestionRequest::new("secret")
        .with_refusal(Some("secret".to_owned()))
        .with_keys("secret", "secret")
        .with_lines(vec![QuestionLine::text("secret")])
        .with_page(page());
    request.title = Some("secret".to_owned());
    request.choices = vec!["secret".to_owned()];
    request.look.about = vec!["secret".to_owned()];
    request.look.details = vec!["secret".to_owned()];
    request.look.groups = vec!["secret".to_owned()];
    request.look.workflow = Some("secret".to_owned());

    for text in request.texts_mut() {
        "[redacted]".clone_into(text);
    }

    let json = serde_json::to_string(&request).unwrap();
    for left in [
        "secret", "Folder", "servo", "Look", "Note", "new", "old", "What for", "Proposed",
    ] {
        assert!(!json.contains(left), "{left} is still in {json}");
    }
}

#[test]
fn a_question_in_markdown_has_a_sentence_for_one_line() {
    let brief = question_in_brief;
    assert_eq!(brief("Which one?"), "Which one?");
    assert_eq!(
        brief("## Uploads\n\n```mermaid\nA --> B?\n```\n\nWhich **way** for `upload()`?"),
        "Which way for upload()?"
    );
    assert_eq!(
        brief("| a | b? |\n|---|---|\n- Say how\n- Or why"),
        "Say how"
    );
    assert_eq!(brief("```\nonly code\n```"), "```");
    assert_eq!(brief("````\n```\nWhy?\n````\nAnd now"), "And now");
}
