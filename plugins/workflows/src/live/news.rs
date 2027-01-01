//! What the session hears of a run: what Servo knows, and apart from that the words of steps.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::{WorkflowNews, WorkflowRepair};
use servo_agent_plugin_sdk::{Error, JobNews, Result};

use super::{CLOSED, Held, Live, SESSIONS_LIMIT, standing};
use crate::change::editable;
use crate::folder::FILE;
use crate::run::State;
use crate::show;

/// Why a run ended that its owner stopped.
const BY_OWNER: &str = "the user stopped it";

/// The most of the words of one step in the news.
const WORDS_MAX: usize = 16 * 1024;

impl Live {
    pub(super) fn log_start(&self) {
        let held = self.held();
        let workflow = held.run.workflow();
        let steps = workflow.steps.iter().map(|step| step.name.clone());
        let news = WorkflowNews::started(&self.name, self.number, steps.collect());
        self.log(&news.with_diagram(crate::page::plan(workflow).mermaid()));
    }

    /// Say how the run stands, with what the session has to read.
    pub(super) fn tell(self: &Arc<Self>, held: &mut Held) {
        let Some(post) = self.post.get() else {
            return;
        };
        let state = standing(held.run.state());
        let note = show::progress(&held.run);
        let failed = std::mem::take(&mut held.fresh);
        let ended_steps = held.run.ended_steps();
        if !failed.is_empty() || !held.run.state().goes_on() {
            held.stored.told_at = ended_steps;
        }
        if state.is_over() {
            // What it still had at work can end later than the run.
            if std::mem::replace(&mut held.told_over, true) {
                return;
            }
            let ms = held.stored.lasted_ms(0);
            let mut news = WorkflowNews::ended(&self.name, self.number, state, ms);
            if let WorkflowNews::Ended {
                reason,
                cost_micros,
                by_owner,
                ..
            } = &mut news
            {
                *reason = held.run.reason().map(str::to_owned);
                *cost_micros = post.spent().cost_micros;
                *by_owner = held.run.reason() == Some(BY_OWNER);
            }
            self.log(&news);
            // Whoever stopped it knows, or is told by who did.
            if held.run.state() == State::Stopped {
                post.stands(state, Some(note));
            } else {
                post.tell(ended(self, held), state, Some(note));
            }
            return;
        }
        if held.run.state().is_paused() {
            if std::mem::replace(&mut held.told_paused, true) {
                post.stands(state, Some(note));
                return;
            }
            let reason = held.run.reason().unwrap_or_default();
            self.log(&WorkflowNews::paused(
                &self.name,
                self.number,
                state,
                reason,
            ));
            match held.run.state() {
                State::Limited => post.tell(self.limited(reason), state, Some(note)),
                // The session ends, and hears of it when it is opened again.
                _ => post.stands(state, Some(note)),
            }
            return;
        }
        if failed.is_empty() {
            let every = held.stored.told_every(held.run.workflow());
            let is_due = every.is_some_and(|every| {
                ended_steps.saturating_sub(held.stored.told_at) >= every as usize
            });
            match every.filter(|_| is_due) {
                Some(every) => {
                    held.stored.told_at = ended_steps;
                    post.tell(self.look(held, every), state, Some(note));
                }
                None => post.stands(state, Some(note)),
            }
            return;
        }
        let mut wakes = false;
        for (at, work) in failed.iter().enumerate() {
            let is_last = at + 1 == failed.len();
            let reason = held.run.why(*work);
            let (step, entry) = (held.run.name(*work), show::input(&held.run, *work));
            self.log(&WorkflowNews::step_failed(
                &self.name,
                self.number,
                step,
                entry,
                reason,
            ));
            let news = failure(self, held, *work);
            wakes |= news.wakes;
            let news = news.with_wakes(is_last && wakes);
            post.tell(news, state, Some(note.clone()));
        }
    }

    /// How a run that goes well stands.
    fn look(&self, held: &Held, every: u32) -> JobNews {
        let spent = show::spent_of(&self.stored(held), &held.run.workflow().limits);
        JobNews::new(vec![
            format!(
                "The workflow {} is running: {}.",
                self.name,
                show::progress(&held.run)
            ),
            format!("{spent}."),
            format!(
                "You are told this after every {}. If nothing has to change, end your turn. \
                 `workflow show` has the steps and their results, and `workflow progress` changes \
                 how often you are told.",
                show::steps(every)
            ),
        ])
        .with_is_look(true)
    }

    /// Have the session told after every so many steps, or never for 0, and get after how many
    /// more the next time is.
    pub(crate) fn told_every(self: &Arc<Self>, every: u32) -> usize {
        let left = {
            let mut held = self.held();
            held.stored.progress = Some(every);
            let since = held.run.ended_steps().saturating_sub(held.stored.told_at);
            (every as usize).saturating_sub(since)
        };
        // It is written down with the run, and may be due now.
        self.change(|_| Ok::<_, String>(Vec::new())).ok();
        left
    }

    fn limited(&self, reason: &str) -> JobNews {
        let raise = match reason.starts_with(SESSIONS_LIMIT) {
            true => "Once the user has raised it, `workflow resume` goes on from there.".to_owned(),
            false => format!(
                "Whether to raise it is up to the user. If they want that, change `limits` in {}, \
                 run `workflow change`, which asks them, and then `workflow resume`.",
                self.edited().join(FILE).display()
            ),
        };
        JobNews::new(vec![
            format!(
                "The workflow {} has stopped at a limit: {reason}.",
                self.name
            ),
            "What works was interrupted, and what has finished is kept.".to_owned(),
            format!("{raise} `workflow stop` ends the run."),
        ])
    }

    /// Where the session can edit the workflow of the run.
    fn edited(&self) -> PathBuf {
        let session = self.session();
        let place = session.and_then(|it| editable(it.as_ref(), self.number, &self.name));
        place.map_or_else(|| self.folder(), |place| place.path())
    }

    /// Say that the run goes on, and to the session when its owner did it.
    pub(crate) fn told_resumed(&self, by_owner: bool) {
        self.log(&WorkflowNews::resumed(&self.name, self.number, by_owner));
        if by_owner {
            self.note(&format!("The user resumed the workflow {}.", self.name));
        }
    }

    /// Write an event into the log of the session, from which a surface draws its line.
    pub(crate) fn log(&self, news: &WorkflowNews) {
        if let Some(post) = self.post.get() {
            let (kind, data) = news.event();
            post.log(&kind, data);
        }
    }

    pub(super) fn warn(&self, error: &std::io::Error) {
        if let Some(post) = self.post.get() {
            post.note(&format!(
                "The state of the workflow {} could not be written: {error}. It goes on, and is \
                 not there after a restart.",
                self.name
            ));
        }
    }

    /// Do what the owner decided about a step that failed. The session hears of it the next
    /// time it asks the model.
    ///
    /// # Errors
    ///
    /// When the step does not wait for a repair any more.
    pub(crate) fn repair(self: &Arc<Self>, step: &str, how: WorkflowRepair) -> Result<()> {
        let done = self.change(|run| match how {
            WorkflowRepair::Redo => run.redo(step),
            _ => run.skip(step),
        });
        done.map_err(Error::Invalid)?;
        self.log(&WorkflowNews::repaired(&self.name, self.number, step, how));
        let did = match how {
            WorkflowRepair::Redo => format!("had the step {step} run again"),
            _ => format!("skipped the step {step}"),
        };
        self.note(&format!("The user {did} in the workflow {}.", self.name));
        Ok(())
    }

    /// End the run because the owner wants that, and leave the session a line about it.
    pub(crate) async fn stop_for_owner(self: &Arc<Self>) {
        self.stop(BY_OWNER).await;
        self.note(&format!("The user stopped the workflow {}.", self.name));
    }

    pub(super) fn note(&self, line: &str) {
        if let Some(post) = self.post.get() {
            post.note(line);
        }
    }
}

fn failure(live: &Live, held: &Held, work: usize) -> JobNews {
    let run = &held.run;
    let name = run.name(work);
    let reason = run.why(work);
    let goes_on = match run.working().len() {
        0 => "Nothing else can go on until it is repaired.".to_owned(),
        1 => "What needs it waits, and 1 other step works on.".to_owned(),
        many => format!("What needs it waits, and {many} other steps work on."),
    };
    let quoted = show::quoted(&name);
    if run.is_question(work) {
        let facts = vec![
            format!(
                "The step {name} of the workflow {} asked the user, and has no answer: {reason}.",
                live.name
            ),
            goes_on,
            format!(
                "Only the user can answer it. `workflow redo {quoted}` asks them again, `workflow \
                 skip {quoted}` goes on without an answer, and `workflow stop` ends the run."
            ),
        ];
        // Whoever closes a question is there, and knows.
        return JobNews::new(facts).with_wakes(reason != CLOSED);
    }
    let mut ways = vec![format!("`workflow redo {quoted}`")];
    if run.has_run_out(work) {
        ways = vec![format!(
            "`workflow finish {quoted}` to take its last round as it is"
        )];
    } else if run.record.works[work].is_leaf() || run.record.works[work].grows.is_some() {
        ways.push(format!("`workflow finish {quoted} name=value...`"));
    }
    ways.push(format!("`workflow skip {quoted}`"));
    let facts = vec![
        format!(
            "The step {name} of the workflow {} has failed: {reason}.",
            live.name
        ),
        goes_on,
        format!(
            "`workflow show {quoted}` has the details. To go on: {}, or `workflow stop`.",
            ways.join(", ")
        ),
    ];
    let told = held.stored.steps.get(&work);
    JobNews::new(facts).with_words(told.and_then(|told| told.said.as_deref()).map(cut))
}

fn ended(live: &Live, held: &Held) -> JobNews {
    let run = &held.run;
    let took = show::lasted_ms(held.stored.lasted_ms(0));
    let reason = run.reason().unwrap_or_default();
    let first = match run.state() {
        State::Failed => format!(
            "The workflow {} has failed after {took}: {reason}.",
            live.name
        ),
        _ => format!("The workflow {} has finished after {took}.", live.name),
    };
    let mut facts = vec![first];
    let failed = show::failed(run);
    if !failed.is_empty() {
        let (names, more) = failed.split_at(failed.len().min(8));
        let more = match more.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        facts.push(format!("Steps that failed: {}{more}.", names.join(", ")));
    }
    facts.extend(held.stored.left.iter().cloned());
    facts.push("`workflow show` has every step and its results.".to_owned());
    let words = held.stored.setup_said.clone().or_else(|| show::result(run));
    JobNews::new(facts).with_words(words.as_deref().map(cut))
}

/// `text`, or its beginning with a line that says so.
fn cut(text: &str) -> String {
    if text.len() <= WORDS_MAX {
        return text.to_owned();
    }
    let mut to = WORDS_MAX;
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    format!("{}\n[the rest is in `workflow show`]", &text[..to])
}
