//! What Servo itself asked a model beside the conversation: what it was sent, and what came back.

use servo_agent_plugin_sdk::{
    ASK_PURPOSE, BTW_PURPOSE, COMPACTION_PURPOSE, EventPayload, HANDOFF_PURPOSE, InspectedStep,
    PagePart, REVIEW_PURPOSE, ReqId, SentAside, TITLE_PURPOSE,
};

use super::book::Log;
use super::figures::tokens;
use super::words::first;

/// The longest text that stands open, in bytes.
const OPEN_MOST: usize = 2_000;

/// The requests of `step` that Servo made for itself: the purpose of each, and whether its answer
/// came whole.
fn asked(step: &InspectedStep) -> impl Iterator<Item = (&ReqId, &str, bool)> {
    step.events.iter().filter_map(|event| match &event.payload {
        EventPayload::ModelSideRequest {
            req_id, purpose, ..
        } => Some((req_id, purpose.as_str(), true)),
        EventPayload::ModelUnfinished {
            req_id,
            purpose: Some(purpose),
            ..
        } => Some((req_id, purpose.as_str(), false)),
        _ => None,
    })
}

/// What a request was for, as a sentence.
fn why(purpose: &str) -> &'static str {
    match purpose {
        TITLE_PURPOSE => "Servo asked a model for a short title, from your first message.",
        BTW_PURPOSE => "You asked this with /btw. The conversation does not have it.",
        HANDOFF_PURPOSE => "Servo asked the model for the message that begins a new session.",
        ASK_PURPOSE => "The agent asked another session a question.",
        COMPACTION_PURPOSE => "Servo asked a model to summarize earlier messages.",
        REVIEW_PURPOSE => "Servo asked a model whether a command may run.",
        "goal" => "Servo asked a model whether the goal is met.",
        _ => "Servo asked a model this for itself.",
    }
}

/// The details of a step that is such a request, or nothing for any other.
pub(super) fn details(log: &Log, step: &InspectedStep) -> Vec<PagePart> {
    let mut parts = Vec::new();
    for (req_id, purpose, whole) in asked(step) {
        parts.push(PagePart::text(why(purpose)));
        if !whole {
            parts.push(PagePart::note(
                "It was cut off before the whole answer came.",
            ));
        }
        match log.sent.aside(req_id) {
            Ok(Some(sent)) => said(&mut parts, sent),
            Ok(None) if purpose == ASK_PURPOSE => parts.push(PagePart::note(
                "The question and its answer are with the command that asked.",
            )),
            Ok(None) => parts.push(PagePart::note(NOT_KEPT)),
            Err(why) => parts.push(PagePart::note(why.to_string())),
        }
    }
    parts
}

const NOT_KEPT: &str = "What was sent is not here. Sessions from older versions of Servo don't \
                        have it.";

fn said(parts: &mut Vec<PagePart>, sent: SentAside) {
    if let Some(answer) = sent.answer {
        let answer = match answer.trim() {
            "" => PagePart::note("It answered with no text."),
            _ => text("The answer", answer),
        };
        parts.extend([PagePart::heading("Its answer"), answer]);
    }
    parts.push(PagePart::heading("What it was sent"));
    if sent.instructions.is_none() {
        parts.push(PagePart::note(
            "After the system prompt and the conversation up to here:",
        ));
    }
    parts.push(text("The text", sent.input));
    if let Some(instructions) = sent.instructions {
        parts.push(PagePart::heading("How it was told to answer"));
        parts.push(text("The instructions", instructions));
    }
}

fn text(name: &str, text: String) -> PagePart {
    match text.len() > OPEN_MOST {
        true => fold(name.to_owned(), text),
        false => PagePart::text(text),
    }
}

fn fold(name: String, text: String) -> PagePart {
    PagePart::Fold {
        name,
        preview: first(&text),
        size: tokens(text.len()),
        new: false,
        open: false,
        parts: vec![PagePart::text(text)],
    }
}

/// What the summarizer was sent for the compaction `step`, folded. Its answers are the
/// summaries, which the step shows, unless none was put in place.
pub(super) fn summarizers(log: &Log, step: &InspectedStep) -> Vec<PagePart> {
    let placed = step
        .events
        .iter()
        .any(|event| matches!(event.payload, EventPayload::ContextEdit { .. }));
    let asked: Vec<&ReqId> = asked(step).map(|(req_id, ..)| req_id).collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let mut parts = vec![PagePart::heading("What the summarizer was sent")];
    let all = asked.len();
    for (at, req_id) in asked.into_iter().enumerate() {
        let name = |name: &str| match all {
            1 => name.to_owned(),
            _ => format!("{name}, {} of {all}", at + 1),
        };
        match log.sent.aside(req_id) {
            Ok(Some(sent)) => {
                parts.push(fold(name("The conversation"), sent.input));
                let told = sent.instructions.into_iter();
                parts.extend(told.map(|told| fold(name("How it was told to answer"), told)));
                let answer = sent.answer.filter(|_| !placed).into_iter();
                parts.extend(answer.map(|answer| fold(name("Its answer"), answer)));
            }
            // Once is enough: they are all from the same version.
            Ok(None) if parts.len() > 1 => {}
            Ok(None) => parts.push(PagePart::note(NOT_KEPT)),
            Err(why) => parts.push(PagePart::note(why.to_string())),
        }
    }
    parts
}
