//! What the owner reads of a plan on the whole screen, and how they can answer.

use std::path::Path;

use servo_agent_plugin_sdk::GoalLimits;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::{
    QuestionReview, ReviewChoice, ReviewField, ReviewMore, ReviewPart, ReviewTab, TaskChange,
};

use crate::folder::{File, Kind};
use crate::plan::{self, Copy, Plan};
use crate::tasks::Tasks;
use crate::track::Model;
use crate::words::{self, without_title};

/// The most bytes of a text file that are shown.
const SHOWN: usize = 64 * 1024;

/// The ids of the answers.
pub(crate) const APPROVE: &str = "approve";
pub(crate) const HAND_OFF: &str = "hand_off";
pub(crate) const GOAL: &str = "goal";
pub(crate) const SEND_BACK: &str = "send_back";
pub(crate) const CANCEL: &str = "cancel";
/// It leaves a plan as it was that the model wants to change.
pub(crate) const KEEP: &str = "keep";

const HINT: &str = "Type while you read. Servo gets this with your answer.";
const WANTED: &str = "What should Servo change?";
const WHILE_IT_WORKS: &str = "Type what to change. Servo goes on working.";
pub(crate) const SENT: &str = "Sent. Servo reads it before its next step.";

/// What the owner can be offered about a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoalOffer {
    pub(crate) limits: GoalLimits,
    /// Whether the session has a goal, which the new one replaces.
    pub(crate) replaces: bool,
}

/// The ids of what can be said about the goal.
pub(crate) const CHECK: &str = "check";
pub(crate) const COST: &str = "cost";
pub(crate) const TURNS: &str = "turns";

/// What the owner can be offered about a session that gets the plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HandOffer {
    /// The one of this session first.
    pub(crate) models: Vec<Model>,
    /// What runs in this session, and stays there.
    pub(crate) stays: Vec<String>,
}

/// What can be done with an approved plan beside starting on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offers {
    pub(crate) goal: Option<GoalOffer>,
    pub(crate) hand: Option<HandOffer>,
}

/// The id of the model that gets the plan.
pub(crate) const MODEL: &str = "model";

fn hand_off(offer: &HandOffer, files: bool) -> ReviewChoice {
    let files = if files { ", its files" } else { "" };
    let mut ends = String::new();
    if !offer.models.is_empty() {
        ends.push_str(" It runs on {model}.");
    }
    if !offer.stays.is_empty() {
        let stays = words::joined(&offer.stays, "and");
        ends.push_str(&format!(" It can't see {stays}, which stay in this one."));
    }
    let label = "Approve and hand off";
    let says = format!("A new session starts with the plan{files}, and nothing else.{ends}");
    let noted = format!(
        "A new session starts with the plan{files}, and your notes, and nothing else.{ends}"
    );
    let labels: Vec<String> = offer.models.iter().map(|it| it.label.clone()).collect();
    let more = labels.first().map(|first| {
        let field = ReviewField::new(MODEL, "Model", first.clone()).with_choices(labels.clone());
        ReviewMore::new(
            "Model",
            "Hand off to a new session",
            "Which model works on it?",
            vec![field],
        )
    });
    ReviewChoice::new(HAND_OFF, label, says)
        .once_noted(label, noted)
        .with_more(more)
        .with_then(Some(format!("/plan {}", crate::track::HAND_OFF)))
}

fn as_goal(offer: &GoalOffer) -> ReviewChoice {
    let mut says = match offer.limits.cost {
        Some(_) => {
            "Servo goes on until every task is done, for at most ${cost} and {turns} turns{check}."
        }
        None => "Servo goes on until every task is done, for at most {turns} turns{check}.",
    }
    .to_owned();
    if offer.replaces {
        says.push_str(" This replaces the goal that is open.");
    }
    let mut fields = vec![
        ReviewField::new(CHECK, "Check", "")
            .with_hint("A command that has to pass, such as cargo test".to_owned())
            .with_said(Some(", and until your check passes".to_owned())),
    ];
    if let Some(cost) = &offer.limits.cost {
        fields.push(ReviewField::new(COST, "Cost in $", cost.clone()));
    }
    fields.push(ReviewField::new(TURNS, "Turns", offer.limits.turns.clone()));
    let more = ReviewMore::new("Check and limits", "Run as a goal", "", fields);
    ReviewChoice::new(GOAL, "Approve and run as a goal", says).with_more(Some(more))
}

/// The answers to a plan. `changed` says that one was approved before, and then it goes on as it
/// was carried out so far.
pub(crate) fn answers(changed: bool, files: bool, offers: &Offers) -> Vec<ReviewChoice> {
    let (starts, noted, again) = match changed {
        true => (
            "Servo goes on with the changed plan.",
            "Servo reads your notes, then goes on with the changed plan.",
            "Servo changes it again and shows it again.",
        ),
        false => (
            "Servo starts with the first task.",
            "Servo reads your notes, then starts with the first task.",
            "Servo changes the plan and shows it again.",
        ),
    };
    let (last, label, says) = match changed {
        true => (
            KEEP,
            "Keep the old plan",
            "Servo goes on with the tasks that were left.",
        ),
        false => (
            CANCEL,
            "Cancel the plan",
            "Servo stops here and waits for you.",
        ),
    };
    let mut answers =
        vec![ReviewChoice::new(APPROVE, "Approve", starts).once_noted("Approve with notes", noted)];
    if !changed {
        answers.extend(offers.hand.as_ref().map(|offer| hand_off(offer, files)));
        answers.extend(offers.goal.as_ref().map(as_goal));
    }
    answers.extend([
        ReviewChoice::new(
            SEND_BACK,
            "Send back with notes",
            "Write in the notes what to change.",
        )
        .once_noted("Send back with notes", again)
        .with_needs_notes(true),
        ReviewChoice::new(last, label, says)
            .once_noted(label, format!("{says} Your notes are not sent.")),
    ]);
    answers
}

/// The review of the copy that waits, with what the owner wrote of it before.
pub(crate) fn of_proposed(
    home: &Path,
    plan: &Plan,
    notes: &str,
    offers: &Offers,
    problem: Option<&str>,
) -> Result<QuestionReview, String> {
    let copy = plan.proposed.as_ref().ok_or("no plan waits")?;
    let draft = plan::read(home, plan.id, copy.number)?;
    let before = plan.answered.as_ref();
    let before = before.and_then(|answered| {
        let draft = plan::read(home, plan.id, answered.copy.number).ok()?;
        Some((draft, answered.notes.as_str()))
    });
    let tasks = plan.marked(&draft, before.as_ref().map(|(draft, _)| draft));
    let (new, removed) = tasks.changes();
    let note = match new + removed {
        0 => tasks.counts().total.to_string(),
        _ => changes(new, removed),
    };
    let mut about = Vec::new();
    if let Some(problem) = problem {
        about.push(said("It was not handed off", problem));
    }
    if let Some((_, notes)) = before
        .as_ref()
        .filter(|(_, notes)| !notes.trim().is_empty())
    {
        about.push(said("Your notes, and what changed since", notes));
    }
    if let Some(why) = &copy.why {
        about.push(said("Why it changed", why));
    }
    let text = match &before {
        Some((before, _)) => compared(
            without_title(&before.title, &before.text),
            without_title(&draft.title, &draft.text),
        ),
        None => vec![ReviewPart::markdown(without_title(
            &draft.title,
            &draft.text,
        ))],
    };
    let tabs = tabs(
        home,
        plan.id,
        copy,
        &tasks,
        (note, String::new()),
        (about, text),
    );
    Ok(QuestionReview::new(tabs, HINT)
        .with_notes(notes.to_owned())
        .with_wanted(WANTED.to_owned())
        .with_answers(answers(
            plan.approved.is_some(),
            !copy.files.is_empty(),
            offers,
        )))
}

/// An approved plan and how far it is, on the tab of its tasks.
pub(crate) fn of_running(home: &Path, plan: &Plan) -> Result<QuestionReview, String> {
    let copy = plan.approved.as_ref().ok_or("no plan is approved")?;
    let draft = plan::read(home, plan.id, copy.number)?;
    let counts = plan.tasks.counts();
    let note = format!("{} of {}", counts.done, counts.total);
    let (note, warns) = match counts.failed {
        0 => (note, String::new()),
        failed => (format!("{note},"), format!("{failed} failed")),
    };
    let text = vec![ReviewPart::markdown(without_title(
        &draft.title,
        &draft.text,
    ))];
    let tabs = tabs(
        home,
        plan.id,
        copy,
        &plan.tasks,
        (note, warns),
        (Vec::new(), text),
    );
    let hint = match plan.state {
        servo_agent_plugin_sdk::protocol::PlanState::Working => WHILE_IT_WORKS,
        _ => "",
    };
    Ok(QuestionReview::new(tabs, hint).with_start(1))
}

fn said(title: &str, text: &str) -> ReviewPart {
    ReviewPart::Said {
        title: title.to_owned(),
        text: text.trim().to_owned(),
    }
}

/// `2 new, 1 removed`.
fn changes(new: usize, removed: usize) -> String {
    let said = [(new, "new"), (removed, "removed")];
    let said = said.iter().filter(|(count, _)| *count > 0);
    let said: Vec<String> = said
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    said.join(", ")
}

/// The parts of the plan, with `above` and `below` its tasks.
fn tabs(
    home: &Path,
    id: u32,
    copy: &Copy,
    tasks: &Tasks,
    (note, warns): (String, String),
    (above, below): (Vec<ReviewPart>, Vec<ReviewPart>),
) -> Vec<ReviewTab> {
    let list = ReviewPart::Tasks {
        tasks: tasks.shown(),
    };
    let label = ReviewPart::Label {
        text: "Tasks".to_owned(),
        note: note.clone(),
        warns: warns.clone(),
    };
    let mut parts = vec![ReviewPart::markdown(format!("# {}", copy.title))];
    parts.extend(above);
    parts.extend([label, list.clone(), ReviewPart::Rule]);
    parts.extend(below);
    let mut tabs = vec![
        ReviewTab::new("Plan", parts),
        ReviewTab::new("Tasks", vec![list])
            .with_note(note)
            .with_warns(warns),
    ];
    let folder = plan::copies(home, id).join(copy.number.to_string());
    let of_file = |file: &File| ReviewTab::new(file.name.clone(), shown(&folder, file));
    tabs.extend(copy.files.iter().map(of_file));
    tabs
}

/// What a file shows in its own tab.
fn shown(folder: &Path, file: &File) -> Vec<ReviewPart> {
    let path = folder.join(&file.name);
    if let Kind::Picture { width, height } = file.kind {
        return vec![ReviewPart::Picture {
            name: file.name.clone(),
            path,
            width,
            height,
            bytes: file.bytes,
        }];
    }
    let text = match files::read_text(&path, file.bytes.max(1)) {
        Ok(Some(text)) => text,
        Ok(None) => return vec![said("It can't be shown", "The file is gone")],
        Err(error) => return vec![said("It can't be shown", &error.to_string())],
    };
    let cut = text.floor_char_boundary(SHOWN);
    let mut parts = Vec::new();
    if cut < text.len() {
        parts.push(ReviewPart::Label {
            text: format!("The first {} KiB of {}", cut / 1024, text.len() / 1024),
            note: String::new(),
            warns: String::new(),
        });
    }
    let text = text[..cut].to_owned();
    parts.push(match file.kind {
        Kind::Markdown => ReviewPart::markdown(text),
        _ => ReviewPart::Code {
            text,
            language: Path::new(&file.name)
                .extension()
                .map(|ending| ending.to_string_lossy().into_owned()),
        },
    });
    parts
}

/// The blocks of a text in Markdown. A blank line ends one, but not in a block of code.
fn blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let start = line.trim_start();
        let opens = ["```", "~~~"]
            .into_iter()
            .find(|mark| start.starts_with(mark));
        match fence {
            Some(mark) if opens == Some(mark) => fence = None,
            None => fence = opens,
            Some(_) => {}
        }
        if line.trim().is_empty() && fence.is_none() {
            if !block.is_empty() {
                blocks.push(block.join("\n"));
                block.clear();
            }
        } else {
            block.push(line);
        }
    }
    if !block.is_empty() {
        blocks.push(block.join("\n"));
    }
    blocks
}

/// `new` with a mark at what is not in `old`, and with what `old` had there.
fn compared(old: &str, new: &str) -> Vec<ReviewPart> {
    let (old, new) = (blocks(old), blocks(new));
    // How many blocks the rest of both has in common, from each place on.
    let mut same = vec![vec![0_u32; new.len() + 1]; old.len() + 1];
    for (i, left) in old.iter().enumerate().rev() {
        for (j, right) in new.iter().enumerate().rev() {
            same[i][j] = match left == right {
                true => same[i + 1][j + 1] + 1,
                false => same[i + 1][j].max(same[i][j + 1]),
            };
        }
    }
    let mut parts: Vec<(Option<TaskChange>, Vec<String>)> = Vec::new();
    let mut add = |change, block: &String| match parts.last_mut() {
        Some((last, blocks)) if *last == change => blocks.push(block.clone()),
        _ => parts.push((change, vec![block.clone()])),
    };
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            add(None, &new[j]);
            i += 1;
            j += 1;
        } else if i < old.len() && (j == new.len() || same[i + 1][j] >= same[i][j + 1]) {
            add(Some(TaskChange::Removed), &old[i]);
            i += 1;
        } else {
            add(Some(TaskChange::New), &new[j]);
            j += 1;
        }
    }
    let part = |(change, blocks): (_, Vec<String>)| ReviewPart::Markdown {
        text: blocks.join("\n\n"),
        change,
    };
    parts.into_iter().map(part).collect()
}

/// The line of the conversation about a copy: its title, and what comes with it.
pub(crate) fn line(copy: &Copy, tasks: &Tasks) -> String {
    let (new, removed) = tasks.changes();
    let mut has = match (copy.why.is_some(), new + removed) {
        (true, 1..) => {
            let mut said = Vec::new();
            if new > 0 {
                said.push(format!("{} new", words::tasks(new)));
            }
            if removed > 0 {
                said.push(match new {
                    0 => format!("{} removed", words::tasks(removed)),
                    _ => format!("{removed} removed"),
                });
            }
            said.join(", ")
        }
        _ => words::tasks(tasks.counts().total),
    };
    if copy.why.is_none() && !copy.files.is_empty() {
        has.push_str(&format!(", {}", words::counted(copy.files.len(), "file")));
    }
    format!("{}  {has}", copy.title)
}

#[cfg(test)]
mod tests;
