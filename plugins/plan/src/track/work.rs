//! The tasks of a plan that is worked on.

use servo_agent_sdk::ContextEdit;
use servo_agent_sdk::PlanNote;
use servo_agent_sdk::protocol::{PlanState, TaskState};

use super::{Said, State, Track};
use crate::ID;
use crate::plan::Plan;
use crate::tasks::{Place, Task};
use crate::words;

/// The plan whose tasks take marks.
fn worked_on(state: &mut State) -> Said<&mut Plan> {
    let plan = match state.plan().is_some() {
        true => state.plan_mut(),
        // The last one can be taken up again.
        false => {
            let last = state.kept.plans.last_mut();
            last.filter(|plan| plan.state == PlanState::Completed)
        }
    };
    let plan = plan.ok_or("there is no plan. `plan start WHY` starts one")?;
    match plan.approved {
        Some(_) => Ok(plan),
        None => Err(format!("the user hasn't approved plan {} yet", plan.id)),
    }
}

impl Track {
    /// Mark tasks, and say what the model reads.
    pub(crate) async fn mark(
        &self,
        numbers: &[String],
        mark: TaskState,
        why: Option<&str>,
    ) -> Said<String> {
        let _one = self.one.lock().await;
        let why = why.map(|why| words::line(&self.ctx.redact(why), 500));
        let (marked, counts, next) = self.update(|state| {
            let plan = worked_on(state)?;
            let marked = plan.tasks.mark(numbers, mark, why.as_deref())?;
            let counts = plan.tasks.counts();
            if plan.state == PlanState::Completed && !counts.is_over() {
                plan.state = PlanState::Working;
            }
            let next = words::next(&plan.tasks);
            state.requests = 0;
            Ok::<_, String>((marked, counts, next))
        })?;
        let (note, _) = said(mark);
        let last = marked.len().saturating_sub(1);
        for (at, task) in marked.iter().enumerate() {
            let about = match (mark, &why) {
                (TaskState::Done, _) if at == last => words::progress(counts),
                (TaskState::Open, _) => "open again".to_owned(),
                (_, Some(why)) => why.clone(),
                _ => String::new(),
            };
            let says = format!("{}  {about}", words::line(&task.words, 300));
            self.say(note, says.trim_end());
        }
        let over = self.finish_if_over().await;
        Ok(output(mark, &marked, next, over))
    }

    /// Add a task, and say what the model reads.
    pub(crate) async fn add(&self, words: &str, place: &Place) -> Said<String> {
        let _one = self.one.lock().await;
        let words = self.ctx.redact(words);
        let (task, next) = self.update(|state| {
            let plan = worked_on(state)?;
            let task = plan.tasks.add(&words, place)?;
            if plan.state == PlanState::Completed {
                plan.state = PlanState::Working;
            }
            Ok::<_, String>((task, words::next(&plan.tasks)))
        })?;
        self.say(
            PlanNote::TaskAdded,
            &format!("{}  added to the plan", task.words),
        );
        Ok(ends(format!("Added: {}", task.line()), next))
    }

    /// When no task is left to do, the plan is completed.
    pub(super) async fn finish_if_over(&self) -> bool {
        let counts = self.update(|state| {
            let plan = state.plan_mut()?;
            let counts = plan.tasks.counts();
            if plan.state != PlanState::Working || !counts.is_over() {
                return None;
            }
            plan.state = PlanState::Completed;
            plan.leave = None;
            state.drop_question();
            Some(counts)
        });
        let Some(counts) = counts else {
            return false;
        };
        let failed = match counts.failed {
            0 => String::new(),
            failed => format!(", {failed} failed"),
        };
        let says = format!("Plan completed  {}{failed}", words::tasks(counts.total));
        self.say(PlanNote::Completed, &says);
        // The answer that it is pinned with can still be on its way.
        if self.state().kept.owed.is_none()
            && let Ok(session) = self.session()
        {
            let _ = session.edit_context(ContextEdit::release_for(ID)).await;
        }
        true
    }

    /// What `plan show` prints.
    pub(crate) fn list(&self, source: bool) -> Said<String> {
        let state = self.state();
        let plan = state.plan().or_else(|| state.kept.plans.last());
        let plan = plan.ok_or("there is no plan. `plan start WHY` starts one")?;
        let folder = words::folder(plan.id);
        let Some(copy) = &plan.approved else {
            return Err(match plan.state {
                PlanState::Waiting => format!("plan {} waits for the user's answer", plan.id),
                PlanState::Planning => format!(
                    "plan {} has no tasks yet. Write it to {folder}/plan.md and run `plan propose`",
                    plan.id
                ),
                _ => format!("plan {} was canceled", plan.id),
            });
        };
        if source {
            return Ok(plan.tasks.source().trim_end().to_owned());
        }
        let stands = match plan.state {
            PlanState::Working => String::new(),
            PlanState::Completed => ", completed".to_owned(),
            PlanState::Ended => ", ended".to_owned(),
            _ => ", and a changed copy of it is not approved".to_owned(),
        };
        Ok(format!(
            "Plan {}: {}{stands}\nIts text is in {folder}/plan.md\n\n{}",
            plan.id,
            copy.title,
            plan.tasks.list()
        ))
    }

    /// Send the model what the owner wrote about a plan that it works on.
    pub(crate) async fn send_notes(&self, notes: &str) -> Said<()> {
        let _one = self.one.lock().await;
        let works = |plan: &Plan| plan.state == PlanState::Working;
        if !self.state().plan().is_some_and(works) {
            return Err("The plan is not worked on any more".to_owned());
        }
        self.answered("notes", notes);
        self.update(|state| state.kept.notes.clear());
        self.owner_spoke();
        self.say(
            PlanNote::Kept,
            &format!("Your notes on the plan\n{}", notes.trim_end()),
        );
        self.tell(words::notes(notes), None, true);
        Ok(())
    }

    /// Keep what the owner wrote and did not send.
    pub(crate) fn keep_notes(&self, notes: &str) {
        self.update(|state| notes.clone_into(&mut state.kept.notes));
    }
}

/// What the conversation shows of a mark, and what the model reads before the task.
const fn said(mark: TaskState) -> (PlanNote, &'static str) {
    match mark {
        TaskState::Failed => (PlanNote::TaskFailed, "Marked as failed"),
        TaskState::Waiting => (PlanNote::TaskWaits, "Waiting"),
        TaskState::Dropped => (PlanNote::TaskDropped, "Dropped"),
        TaskState::Open => (PlanNote::TaskOpen, "Open again"),
        _ => (PlanNote::TaskDone, "Done"),
    }
}

fn output(mark: TaskState, marked: &[Task], next: Option<String>, over: bool) -> String {
    let (_, head) = said(mark);
    if mark == TaskState::Failed && !over {
        let numbers: Vec<&str> = marked.iter().map(|task| task.number.as_str()).collect();
        return format!(
            "{head}: {}. If this changes the approach or breaks what comes after it, change the \
             plan and run `plan propose <why>`. Otherwise go on with the next task.",
            numbers.join(", ")
        );
    }
    let lines: Vec<String> = marked.iter().map(Task::line).collect();
    ends(format!("{head}: {}", lines.join(", ")), next)
}

/// `says`, and what comes next.
fn ends(says: String, next: Option<String>) -> String {
    let dot = if says.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    match next {
        Some(next) => format!("{says}{dot} {next}"),
        None => format!("{says}{dot} That was the last task."),
    }
}
