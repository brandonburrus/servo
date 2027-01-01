//! What the model reads of a plan, and what the owner reads of it in the conversation.

use servo_agent_plugin_sdk::ProjectHold;
pub(crate) use servo_agent_plugin_sdk::helpers::words::line;
use servo_agent_plugin_sdk::protocol::TaskState;

use crate::files::with_files;
use crate::tasks::{Counts, Tasks};

/// The line in the list of commands.
pub(crate) const SUMMARY: &str = "Plan with the user before you change files, and keep the plan's \
     tasks. Start with it for anything that isn't trivial: a choice between designs, a request \
     that can be read in more than one way, or work hard to undo. Not for a question, a small \
     fix, one simple change in many files, or when told to go ahead.";

/// What the owner reads when plan mode starts, whoever started it.
pub(crate) const MODE: &str =
    "Plan mode: Creating a plan with tasks for you to review before making any changes";
pub(crate) const NOT_ENFORCED: &str = "Not enforced, because the sandbox is off";

/// What stands before the places that a command can write to, when a write was refused.
pub(crate) const HELD: &str =
    "Plan mode is on: the project is read-only until the user answers a plan.";

pub(crate) const PIN_MODE: &str =
    "starts plan mode. It stays in your context until the user approves a plan or cancels it.";
pub(crate) const PIN_PLAN: &str = "has the plan that the user approved. It stays in your context \
     until the plan is completed or canceled.";

/// The folder of plan `id`, as the model names it.
pub(crate) fn folder(id: u32) -> String {
    format!("$SESSION/plan/{id}")
}

pub(crate) const SCRATCH: &str = "$SESSION/scratch";

/// `1 task` or `3 tasks`.
/// How a line in the conversation about a task begins.
pub(crate) fn of_task(words: &str) -> String {
    format!("Task: {}", with_files(&line(words, 300)))
}

pub(crate) fn tasks(count: usize) -> String {
    counted(count, "task")
}

pub(crate) fn counted(count: usize, thing: &str) -> String {
    match count {
        1 => format!("1 {thing}"),
        _ => format!("{count} {thing}s"),
    }
}

/// `items` in a sentence, the last one after `last`.
pub(crate) fn joined(items: &[String], last: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} {last} {other}"),
        [first @ .., end] => format!("{}, {last} {end}", first.join(", ")),
    }
}

/// What the model reads when plan mode starts. `others` names what runs and can still write.
pub(crate) fn mode(id: u32, hold: &ProjectHold, others: &[String]) -> String {
    let folder = folder(id);
    let start = match (hold.enforced, hold.git) {
        (true, true) => {
            let mut places = vec![folder.clone(), SCRATCH.to_owned()];
            places.extend(hold.folders.iter().cloned());
            format!(
                "Plan mode is on, for plan {id}. You can't change the project until the user \
                 approves a plan or cancels it.\nYou can read, run commands, and write to {}.\n\
                 Put other build output in {SCRATCH}. Don't push, deploy, or send anything \
                 either.",
                joined(&places, "and")
            )
        }
        (true, false) => format!(
            "Plan mode is on, for plan {id}. You can't change this folder until the user \
             approves a plan or cancels it.\nYou can read, run commands, and write to {folder} \
             and {SCRATCH}. Put build output in the scratch folder.\nDon't deploy or send \
             anything either."
        ),
        (false, _) => format!(
            "Plan mode is on, for plan {id}. Don't change the project until the user approves a \
             plan or cancels it. Nothing stops you from it here, so take care: write only to \
             {folder}, {SCRATCH}, and folders that git ignores. Don't push, deploy, or send \
             anything either."
        ),
    };
    let runs = match others {
        [] => String::new(),
        others => format!(
            "\nThese run already and can still change the project: {}.",
            joined(others, "and")
        ),
    };
    let ask = format!(
        "\nLook around first. Then ask the user with `ask-user` until you know exactly what they \
         want and nothing about it is left open: what it should do, what is out of scope, and \
         which way to go where there is a choice. Ask what the project can't tell you, several \
         questions at once, and say what you recommend. Ask again when an answer opens a new \
         question. Don't guess, and don't put a guess in the plan where you could have asked. \
         Then write the plan to {folder}/plan.md and run `plan propose`. `plan --help` has its \
         form."
    );
    let copy = match hold.enforced {
        true => {
            "\nA tool that updates a tracked file, such as a lockfile, fails here. Copy what it \
             needs to scratch."
        }
        false => "",
    };
    format!("{start}{runs}{ask}{copy}")
}

/// The notes of the owner, each line marked as theirs.
fn quoted(notes: &str) -> String {
    let lines = notes.trim().lines();
    lines
        .map(|line| match line.trim_end() {
            "" => ">".to_owned(),
            line => format!("> {line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const MARK: &str = "Mark each task when it is done, behind the command that proves it: cargo \
     test && plan done 1.1\nApproving the plan allows no command by itself.";
const STAYS: &str = "This message stays in your context until the plan is completed or canceled.";
const FOLLOW: &str = "Where the notes differ from the plan, follow the notes, and use `plan add` \
     and `plan drop` to match.";

/// The whole of a plan, for the model.
pub(crate) struct Whole<'a> {
    pub(crate) title: &'a str,
    pub(crate) text: &'a str,
    pub(crate) tasks: &'a Tasks,
    /// Where the text is, when it is too long to be in the message.
    pub(crate) only_at: Option<String>,
}

impl Whole<'_> {
    fn says(&self) -> String {
        let text = match &self.only_at {
            Some(at) => format!("The text of the plan is in {at}. Read it before you go on."),
            None => without_title(self.title, self.text).to_owned(),
        };
        format!("{}\n\n# {}\n\n{text}", self.tasks.list(), self.title)
            .trim_end()
            .to_owned()
    }
}

/// The text without a heading that only repeats the title.
pub(crate) fn without_title<'a>(title: &str, text: &'a str) -> &'a str {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    match first.strip_prefix("# ").map(str::trim) == Some(title) {
        true => rest.trim_start_matches('\n'),
        false => text,
    }
}

pub(crate) fn approved(notes: &str, whole: &Whole<'_>) -> String {
    let start = match notes.trim() {
        "" => "The user approved your plan. You can change the project now.".to_owned(),
        notes => format!(
            "The user approved your plan, with notes. You can change the project now. Their \
             notes:\n{}\n{FOLLOW}",
            quoted(notes)
        ),
    };
    format!(
        "{start}\n{MARK} The permissions are as before.\n{STAYS}\n\n{}",
        whole.says()
    )
}

/// The first message of a session that got the plan from another one, with the `files` that came
/// with it. The text of the plan is the model's, and the notes are the owner's.
pub(crate) fn handed(notes: &str, files: &[&str], whole: &Whole<'_>) -> String {
    let start = "The user approved this plan in another session and handed it to you. You can't \
                 see that session, and the plan was written so that you don't need it.";
    let notes = match notes.trim() {
        "" => String::new(),
        notes => format!(" Their notes:\n{}\n{FOLLOW}", quoted(notes)),
    };
    let folder = folder(1);
    let here = match files {
        [] => format!("It is plan 1 here, and its file is {folder}/plan.md."),
        files => format!(
            "It is plan 1 here. Its files are in {folder}: {}. Read those that the plan links to \
             before you start.",
            files.join(", ")
        ),
    };
    format!(
        "{start}{notes}\n{here}\n{MARK} The permissions decide as always.\n{STAYS}\n\n{}",
        whole.says()
    )
}

/// What the session reads that handed plan `id` off.
pub(crate) fn handed_away(id: u32) -> String {
    format!(
        "The user approved plan {id} and handed it to a new session, which works on it in this \
         folder. Don't start on it here. Plan mode is off."
    )
}

pub(crate) fn change_approved(notes: &str, whole: &Whole<'_>) -> String {
    let start = match notes.trim() {
        "" => "The user approved the changed plan. You can change the project again.".to_owned(),
        notes => format!(
            "The user approved the changed plan, with notes. You can change the project again. \
             Their notes:\n{}\n{FOLLOW}\n",
            quoted(notes)
        ),
    };
    let gap = if start.ends_with('\n') { "" } else { " " };
    format!(
        "{start}{gap}Finished tasks are kept, and so are the numbers. The new tasks have the next \
         ones, so go by the order:\n{}",
        whole.says()
    )
}

pub(crate) fn sent_back(changed: bool, notes: &str) -> String {
    let start = match changed {
        true => "The user sent the changed plan back. You still can't change the project.",
        false => "The user sent your plan back. You are still in plan mode.",
    };
    format!(
        "{start} Change the plan and propose it again. Their notes:\n{}",
        quoted(notes)
    )
}

pub(crate) const PROPOSED: &str =
    "The user has the plan. End your turn. Their answer comes as a message.";
pub(crate) const CHANGE_PROPOSED: &str = "The user has the changed plan. You can't change the \
     project until they answer. End your turn. Their answer comes as a message.";
pub(crate) const CANCELED: &str = "The user canceled the plan. Plan mode is off. Don't do what it \
     planned unless they ask.";
pub(crate) const CANCELED_EARLY: &str = "The user canceled plan mode. You can change the project \
     now. Go on with what they asked, without a plan.";
pub(crate) const KEPT: &str = "The user wants to keep the plan as it was. You can change the \
     project again. Go on with its tasks, and don't propose this change again.";
pub(crate) const LEFT: &str = "Plan mode is off, and you can change the project now. Go on with \
     what the user asked.";
pub(crate) const ASKED: &str =
    "The user was asked. End your turn. Their answer comes as a message.";
pub(crate) const MAY_LEAVE: &str = "The user agreed. Plan mode is off, and you can change the \
     project now. Go on with what they asked, without a plan.";
pub(crate) const MAY_NOT_LEAVE: &str = "The user wants to keep planning. You are still in plan \
     mode. Don't ask again for this request.";
pub(crate) const KEEPS_PLAN: &str = "The user wants to keep the plan. Go on with its tasks, and don't \
     ask again for this request.";
pub(crate) const NO_PLAN: &str = "The user wants no plan for this. Go on without one, and don't \
     ask again for this request.";
pub(crate) const WAITS: &str = "Your plan still waits for the user's answer, and this message \
     doesn't approve it. If it changes the plan, edit plan.md and propose it again. If they want \
     to approve it, tell them that they can do so in the review, which Ctrl+Y opens.";

pub(crate) fn notes(notes: &str) -> String {
    format!(
        "The user wrote notes on the plan that you are working on:\n{}\nFollow them, and change \
         the tasks to match. If they change the approach, change the plan and run `plan propose \
         <why>`.",
        quoted(notes)
    )
}

/// `4 of 7`, and what failed.
pub(crate) fn progress(counts: Counts) -> String {
    let failed = match counts.failed {
        0 => String::new(),
        failed => format!(", {failed} failed"),
    };
    format!("{} of {}{failed}", counts.done, counts.total)
}

/// How far the tasks are, for the model.
fn far(tasks: &Tasks) -> String {
    let counts = tasks.counts();
    let failed = match counts.failed {
        0 => String::new(),
        failed => format!(", {failed} failed"),
    };
    format!(
        "Plan: {} of {} are done{failed}",
        counts.done,
        self::tasks(counts.total)
    )
}

/// With a message of the owner, while tasks are open.
pub(crate) fn reminder(tasks: &Tasks) -> Option<String> {
    let next = next(tasks)?;
    Some(format!("{}. {next}", far(tasks)))
}

/// After many requests without a mark.
pub(crate) fn unmarked(tasks: &Tasks) -> Option<String> {
    let next = next(tasks)?;
    Some(format!(
        "{}, and none was marked for a while. {next}\nMark what is done with `plan done`. If \
         nothing is, go on.",
        far(tasks)
    ))
}

/// What comes next, for the model.
pub(crate) fn next(tasks: &Tasks) -> Option<String> {
    if let Some(next) = tasks.next() {
        return Some(format!("Next: {next}"));
    }
    let waiting = tasks.that_are(TaskState::Waiting);
    (!waiting.is_empty()).then(|| format!("Waiting: {}", waiting.join(", ")))
}

/// When a turn ends with open tasks.
pub(crate) fn still_open(tasks: &Tasks) -> Option<String> {
    let open = tasks.that_are(TaskState::Open);
    if open.is_empty() {
        return None;
    }
    Some(format!(
        "You are ending your turn with open tasks: {}\nDo them now, or mark them with `plan \
         done`, `plan fail`, `plan drop`, or `plan wait`. If you end your turn again, it ends. \
         Don't repeat what you told the user already.",
        few(&open)
    ))
}

// As a goal.

/// The words of the goal, which count as the owner's. The title is the model's, so it is not
/// in them.
pub(crate) fn goal(id: u32) -> String {
    format!("Carry out plan {id} until every task is done")
}

pub(crate) fn is_goal(id: u32) -> String {
    format!(
        "The plan is also your goal: carry out plan {id} until every task is done.\nA task that \
         you drop needs a reason that the user would accept. One that failed keeps the goal open: \
         try another way, propose a changed plan, drop it with a reason, or ask with `goal \
         blocked`."
    )
}

pub(crate) const GOAL_WAITS: &str = "Not met. The plan waits for the user's answer. End your turn. Their answer comes as a message.";
pub(crate) const GOAL_PLANS: &str = "Not met. The user hasn't approved the plan yet. Write it and \
     run `plan propose`.";
pub(crate) const HAS_GOAL: &str = "the user set a goal and wants you to work on it without a plan. \
     Go on with it";

/// Why a goal is not met that is to carry out these tasks.
pub(crate) fn not_met(tasks: &Tasks) -> Option<String> {
    let kinds = [
        (TaskState::Open, ("is open", "are open"), "open"),
        (TaskState::Waiting, ("is waiting", "are waiting"), "waiting"),
        (TaskState::Failed, ("failed", "failed"), "failed"),
    ];
    let mut parts: Vec<String> = Vec::new();
    for (state, (one, many), later) in kinds {
        let those = tasks.that_are(state);
        let how = match (those.len(), parts.is_empty()) {
            (0, _) => continue,
            (1, true) => format!("1 task {one}"),
            (count, true) => format!("{count} tasks {many}"),
            (count, false) => format!("{count} {later}"),
        };
        let those = few(&those);
        parts.push(format!("{how}: {}.", those.trim_end_matches('.')));
    }
    (!parts.is_empty()).then(|| {
        format!(
            "Not met. {}\nDo them, propose a changed plan, or drop one with a reason.",
            parts.join(" ")
        )
    })
}

/// What a turn is to do that Servo starts for the goal.
pub(crate) fn to_do(tasks: &Tasks) -> Option<String> {
    let failed = tasks.that_are(TaskState::Failed);
    next(tasks).or_else(|| (!failed.is_empty()).then(|| format!("Failed: {}", few(&failed))))
}

/// The first of many, so that a long list doesn't fill the message.
fn few(items: &[String]) -> String {
    const MOST: usize = 8;
    match items.len() > MOST {
        true => format!(
            "{}, and {} more",
            items[..MOST].join(", "),
            items.len() - MOST
        ),
        false => items.join(", "),
    }
}

/// After a compaction, which can have taken the marks away.
pub(crate) fn after_compaction(tasks: &Tasks) -> String {
    format!("{}. Its tasks now:\n{}", far(tasks), tasks.list())
}
