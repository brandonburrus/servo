//! The reviewer of the permission mode `auto`: the `systemone` API at its path, and the
//! reviews that go to an ordinary model at Chat Completions.
//!
//! Every review is answered here, off the script and out of every count, so that a
//! scenario's replies belong to its turns. A question nobody scripted is answered with
//! a no.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Mock, Script, failure};
use crate::common::scenario::Reply;

/// The opening of the instructions a review starts with
/// (`servo_agent_plugin_reviewer`'s questions), which is how it is told from a turn.
const REVIEW_REQUEST: &str = "You review one shell command";
const COMMAND: &str = "- The command: ";
/// What each review is said to have used.
const INPUT_TOKENS: u64 = 1_000;
const OUTPUT_TOKENS: u64 = 10;

/// How the reviewer answers about the lines that hold some text.
#[derive(Clone, Debug, Default)]
pub struct Verdict {
    line: String,
    /// The probability of a yes, by question.
    answers: BTreeMap<String, f64>,
    reason: Option<String>,
    status: Option<u16>,
    raw: Option<String>,
    delay: Duration,
}

/// A verdict on every line that holds `line`. Until it is told more, it is no to
/// every question.
#[must_use]
pub fn on(line: &str) -> Verdict {
    Verdict {
        line: line.to_owned(),
        ..Verdict::default()
    }
}

impl Verdict {
    /// Yes to `question`, by the name it has in the request, such as `harm_publishes`.
    #[must_use]
    pub fn yes(self, question: &str) -> Self {
        self.likely(question, 0.99)
    }

    /// `probability` for `question`. An ordinary model says yes from a half.
    #[must_use]
    pub fn likely(mut self, question: &str, probability: f64) -> Self {
        self.answers.insert(question.to_owned(), probability);
        self
    }

    /// The sentence of an ordinary model.
    #[must_use]
    pub fn because(mut self, reason: &str) -> Self {
        self.reason = Some(reason.to_owned());
        self
    }

    /// Answer with this HTTP status instead.
    #[must_use]
    pub fn fails(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    /// Answer with `body`, whatever was asked.
    #[must_use]
    pub fn says(mut self, body: &str) -> Self {
        self.raw = Some(body.to_owned());
        self
    }

    /// Hold the answer back.
    #[must_use]
    pub fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// One review the endpoint was asked for.
#[derive(Clone, Debug)]
pub struct Review {
    pub model: String,
    /// The line it is about.
    pub line: String,
    /// All that the reviewer was shown, the line included.
    pub shown: String,
    /// The questions, by name.
    pub questions: BTreeMap<String, String>,
    /// The request as it arrived.
    pub body: Value,
}

impl Mock {
    /// Answer reviews with the first of `verdicts` that fits the line.
    #[must_use]
    pub fn reviewing(self, verdicts: impl IntoIterator<Item = Verdict>) -> Self {
        self.lock().verdicts = verdicts.into_iter().collect();
        self
    }

    /// Every review that was asked for, in order.
    #[must_use]
    pub fn reviews(&self) -> Vec<Review> {
        self.lock().reviews.clone()
    }

    /// The lines that were reviewed, in order.
    #[must_use]
    pub fn reviewed(&self) -> Vec<String> {
        let reviews = self.lock().reviews.clone();
        reviews.into_iter().map(|review| review.line).collect()
    }
}

/// The review that a request to an ordinary model asks for, when it does.
pub(super) fn asked_of_a_chat_model(request: &Value) -> Option<Review> {
    let system = request["messages"][0]["content"].as_str()?;
    if !system.starts_with(REVIEW_REQUEST) {
        return None;
    }
    let shown = text(&request["messages"][1]["content"]);
    let questions = system
        .split_once("\n\nQuestions:\n")
        .map_or("", |(_, questions)| questions)
        .lines()
        .filter_map(|line| line.strip_prefix("- ")?.split_once(": "))
        .map(|(name, question)| (name.to_owned(), question.to_owned()))
        .collect();
    Some(review(request, shown, questions))
}

fn text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        parts => parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect(),
    }
}

fn review(request: &Value, shown: String, questions: BTreeMap<String, String>) -> Review {
    let line = shown
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(COMMAND))
        .and_then(|line| serde_json::from_str(line).ok())
        .unwrap_or_default();
    Review {
        model: request["model"].as_str().unwrap_or_default().to_owned(),
        line,
        shown,
        questions,
        body: request.clone(),
    }
}

/// Take a review down and find what to say to it.
fn verdict(script: &Mutex<Script>, review: Review) -> Verdict {
    let mut script = script.lock().expect("the mock's lock");
    let verdict = script
        .verdicts
        .iter()
        .find(|verdict| review.line.contains(&verdict.line))
        .cloned()
        .unwrap_or_default();
    script.reviews.push(review);
    verdict
}

/// What an ordinary model replies.
pub(super) async fn as_a_chat_model(script: Arc<Mutex<Script>>, review: Review) -> Reply {
    let names: Vec<String> = review.questions.keys().cloned().collect();
    let verdict = verdict(&script, review);
    tokio::time::sleep(verdict.delay).await;
    let answers: BTreeMap<&String, bool> = names
        .iter()
        .map(|name| {
            let probability = verdict.answers.get(name).copied().unwrap_or_default();
            (name, probability >= 0.5)
        })
        .collect();
    let written = json!({"answers": answers, "reason": verdict.reason.unwrap_or_default()});
    Reply {
        text: Some(verdict.raw.unwrap_or_else(|| written.to_string())),
        status: verdict.status,
        usage: Some(json!({
            "prompt_tokens": INPUT_TOKENS,
            "completion_tokens": OUTPUT_TOKENS,
        })),
        ..Reply::default()
    }
}

/// `POST /v1/systemone`.
pub(super) async fn serve(State(script): State<Arc<Mutex<Script>>>, body: String) -> Response {
    let Ok(request) = serde_json::from_str::<Value>(&body) else {
        return failure(StatusCode::BAD_REQUEST, "the request was not json");
    };
    let asked = request["questions"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let questions = asked
        .iter()
        .map(|(name, question)| (name.clone(), text(&question["instructions"])))
        .collect();
    let shown = text(&request["state"]);
    let verdict = verdict(&script, review(&request, shown, questions));
    tokio::time::sleep(verdict.delay).await;
    if let Some(status) = verdict.status {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return failure(status, "scenario failure");
    }
    if let Some(raw) = verdict.raw {
        return raw.into_response();
    }
    let answers: BTreeMap<&String, Value> = asked
        .keys()
        .map(|name| {
            let probability = verdict.answers.get(name).copied().unwrap_or(0.01);
            (name, json!({"type": "noul", "noul": probability}))
        })
        .collect();
    axum::Json(json!({
        "answers": answers,
        "usage": {"input_tokens": INPUT_TOKENS, "output_tokens": OUTPUT_TOKENS},
    }))
    .into_response()
}
