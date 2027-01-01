//! A plan as an editor shows it: its tasks as the plan that the protocol has, and the question
//! what to do with it as a form, or as a few choices where there are no forms.
//!
//! The whole plan stands in the chat above the question, since neither has room for it.

use serde_json::json;
use servo_agent_plugin_sdk::protocol::{
    PlanFacts, PlanItem, PlanState, PlanTask, QuestionReview, ReviewChoice, ReviewPart,
    ReviewReply, TaskChange, TaskState,
};

use crate::acp::{ChoiceKind, EntryStatus, FormAnswer, PermissionChoice, PlanEntry, SessionUpdate};
use crate::asking::{ANSWER, CHOICE, Choosing, Form, NO};
use crate::text::{block, code, plain, spelled};

/// The options of a question without a form, in the order of the answers.
const OPTIONS: [&str; 6] = [
    "answer-1", "answer-2", "answer-3", "answer-4", "answer-5", "answer-6",
];

/// Said when the owner closed the form without an answer.
pub(crate) const WAITS: &str = "The plan waits for your answer. Type `/plan` to give it.";

/// The tasks for the editor, which shows one flat list. A plan that is over has none.
pub(crate) fn entries(plan: &PlanFacts) -> SessionUpdate {
    let mut entries = Vec::new();
    if matches!(
        plan.state,
        PlanState::Waiting | PlanState::Working | PlanState::Completed
    ) {
        flat(&plan.tasks, &mut entries);
    }
    if plan.state == PlanState::Working {
        let mut open = entries.iter_mut();
        if let Some(next) = open.find(|entry| entry.is_open) {
            next.status = EntryStatus::InProgress;
        }
    }
    SessionUpdate::Plan { entries }
}

fn flat(items: &[PlanItem], into: &mut Vec<PlanEntry>) {
    for item in items {
        match item {
            PlanItem::Task(task) => entry(task, into),
            PlanItem::AnyOrder { tasks } => tasks.iter().for_each(|task| entry(task, into)),
            _ => {}
        }
    }
}

fn entry(task: &PlanTask, into: &mut Vec<PlanEntry>) {
    if !task.below.is_empty() {
        return flat(&task.below, into);
    }
    let why = task
        .why
        .as_deref()
        .map(|why| format!(" ({})", spelled(why)));
    let why = why.unwrap_or_default();
    let words = spelled(&task.words);
    // The protocol has no word for one that failed or waits, so it is said.
    let (status, content) = match task.state {
        TaskState::Dropped => return,
        TaskState::Done => (EntryStatus::Completed, words),
        TaskState::Failed => (EntryStatus::Completed, format!("Failed: {words}{why}")),
        TaskState::Waiting => (EntryStatus::Pending, format!("Waiting: {words}{why}")),
        _ => (EntryStatus::Pending, words),
    };
    into.push(PlanEntry {
        content,
        priority: "medium",
        status,
        is_open: task.state == TaskState::Open,
    });
}

/// The whole of what is asked about, or nothing when a part of it is not known here, because an
/// answer would be one to something that nobody saw.
pub(crate) fn whole(review: &QuestionReview) -> Option<String> {
    let mut said = Vec::new();
    for (at, tab) in review.tabs.iter().enumerate() {
        // The tasks have a part of their own, and are in the first one too.
        let is_tasks = matches!(tab.parts[..], [ReviewPart::Tasks { .. }]);
        if at > 0 && is_tasks {
            continue;
        }
        if at > 0 {
            said.push(format!("---\n\n**{}**", plain(&tab.name)));
        }
        for part in &tab.parts {
            said.push(shown(part)?);
        }
    }
    Some(said.join("\n\n"))
}

fn shown(part: &ReviewPart) -> Option<String> {
    Some(match part {
        ReviewPart::Markdown { text, change } => match change {
            None => spelled(text),
            Some(TaskChange::New) => format!("_New:_\n\n{}", spelled(text)),
            Some(_) => format!("_Removed:_\n\n{}", spelled(text)),
        },
        ReviewPart::Said { title, text } => format!("**{}**: {}", plain(title), plain(text)),
        ReviewPart::Label { text, note, warns } => {
            let words = [text, note, warns].into_iter().filter(|it| !it.is_empty());
            let words: Vec<String> = words.map(|it| plain(it)).collect();
            format!("_{}_", words.join(" "))
        }
        ReviewPart::Tasks { tasks } => {
            let mut lines = Vec::new();
            listed(tasks, 0, &mut lines)?;
            lines.join("\n")
        }
        ReviewPart::Code { text, language } => {
            block(&spelled(text), language.as_deref().unwrap_or_default())
        }
        ReviewPart::Picture { name, path, .. } => {
            format!(
                "{} is a picture: {}",
                plain(name),
                code(&path.to_string_lossy())
            )
        }
        ReviewPart::Rule => "---".to_owned(),
        _ => return None,
    })
}

fn listed(items: &[PlanItem], depth: usize, lines: &mut Vec<String>) -> Option<()> {
    for item in items {
        match item {
            PlanItem::Task(task) => task_line(task, depth, lines)?,
            PlanItem::AnyOrder { tasks } => {
                lines.push(format!("{}- In any order:", "  ".repeat(depth)));
                for task in tasks {
                    task_line(task, depth + 1, lines)?;
                }
            }
            _ => return None,
        }
    }
    Some(())
}

fn task_line(task: &PlanTask, depth: usize, lines: &mut Vec<String>) -> Option<()> {
    let mark = match task.state {
        TaskState::Open => String::new(),
        state => format!("{} ", state.mark()),
    };
    let change = match task.change {
        None => "",
        Some(TaskChange::New) => " _(new)_",
        Some(_) => " _(removed)_",
    };
    let why = task.why.as_deref().map(|why| format!(": {}", plain(why)));
    lines.push(format!(
        "{}- {mark}{}{change}{}",
        "  ".repeat(depth),
        spelled(&task.words).replace('\n', " "),
        why.unwrap_or_default(),
    ));
    listed(&task.below, depth + 1, lines)
}

/// The answers that can be given here. One that takes a window of its own to go on can't.
fn answers(review: &QuestionReview) -> impl Iterator<Item = &ReviewChoice> {
    review.answers.iter().filter(|answer| answer.then.is_none())
}

fn titled(answer: &ReviewChoice) -> String {
    let (label, says) = answer.words(false, &[]);
    match says.is_empty() {
        true => spelled(label),
        false => format!("{}: {}", spelled(label), spelled(&says)),
    }
}

/// `wants` says that the answer they chose needs notes.
pub(crate) fn form(question: &str, review: &QuestionReview, wants: bool) -> Form {
    let offered: Vec<_> = answers(review)
        .map(|answer| json!({"const": answer.id, "title": titled(answer)}))
        .collect();
    let mut message = vec![spelled(question)];
    if wants {
        message.push(spelled(&review.wanted));
    }
    let mut notes = json!({"type": "string", "title": "Notes for Servo"});
    if !review.notes.is_empty() {
        notes["default"] = json!(review.notes);
    }
    Form {
        message: message.join("\n\n"),
        schema: json!({
            "type": "object",
            "properties": {
                CHOICE: {"type": "string", "title": "Answer", "oneOf": offered},
                ANSWER: notes,
            },
            "required": [CHOICE],
        }),
    }
}

/// The owner's answer, or `Err` with their notes when it needs some and has none. A form that is
/// closed leaves the plan as it is.
pub(crate) fn replied(
    review: &QuestionReview,
    answer: FormAnswer,
) -> Result<ReviewReply, ReviewReply> {
    let content = match answer {
        FormAnswer::Accept { content } => content.unwrap_or_default(),
        _ => return Ok(ReviewReply::later(review.notes.clone())),
    };
    let text = |name: &str| content.get(name).and_then(|it| it.as_str());
    let notes = text(ANSWER).unwrap_or_default();
    let chosen = answers(review).find(|answer| Some(answer.id.as_str()) == text(CHOICE));
    let Some(chosen) = chosen else {
        return Ok(ReviewReply::later(notes));
    };
    match chosen.needs_notes && notes.trim().is_empty() {
        true => Err(ReviewReply::later(notes)),
        false => Ok(ReviewReply::new(chosen.id.clone(), notes)),
    }
}

/// The same without a form. What needs notes is written in the chat then.
pub(crate) fn choosing(question: &str, review: &QuestionReview) -> Choosing {
    let mut choices: Vec<PermissionChoice> = answers(review)
        .filter(|answer| !answer.needs_notes)
        .zip(OPTIONS)
        .map(|(answer, option_id)| PermissionChoice {
            option_id,
            name: titled(answer),
            kind: ChoiceKind::AllowOnce,
        })
        .collect();
    choices.push(PermissionChoice {
        option_id: NO,
        name: "Not yet".to_owned(),
        kind: ChoiceKind::RejectOnce,
    });
    Choosing {
        title: plain(question),
        text: "To change the plan, choose Not yet and write here what to change.".to_owned(),
        choices,
    }
}

pub(crate) fn chosen(review: &QuestionReview, chosen: &str) -> ReviewReply {
    let mut offered = answers(review)
        .filter(|answer| !answer.needs_notes)
        .zip(OPTIONS);
    match offered.find(|(_, option)| *option == chosen) {
        Some((answer, _)) => ReviewReply::new(answer.id.clone(), ""),
        None => ReviewReply::later(review.notes.clone()),
    }
}
