//! What a session knows of its plans, and what Servo does about them.

mod answer;
mod goal;
mod hand;
mod keep;
mod remind;
mod work;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::{
    CommandFacts, CommandNews, PlanFacts, PlanState, QuestionReview,
};
use servo_agent_plugin_sdk::{
    AgentState, BackgroundKind, ContextEdit, HoldRequest, MsgId, NoticeKind, PlanGoals, PlanNote,
    SESSION_PLAN_DIR, ServiceHandle, SessionCtx, SessionId, SessionOps, TurnId,
};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::ID;
use crate::folder::session_dir;
use crate::plan::Plan;
use crate::settings::ModelStarts;
use crate::{review, words};

pub(crate) use hand::{HAND_OFF, Model};
use keep::{Keeping, Kept};
pub(crate) use remind::Told;

/// What was asked for, or why it was not done.
pub(crate) type Said<T> = Result<T, String>;

/// The turn that runs.
#[derive(Debug)]
struct Turn {
    id: TurnId,
    /// Whether it ran a command.
    worked: bool,
}

/// The message that starts plan mode, before its id is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pin {
    /// It is in the output of a command.
    Command,
    /// It goes with a message of the owner.
    Message,
    /// The same, when it has a plan that another session handed over.
    Plan,
}

#[derive(Default)]
pub(crate) struct State {
    kept: Kept,
    turn: Option<Turn>,
    /// What is said once the owner's message is in the conversation.
    saying: Vec<(PlanNote, String)>,
    /// What the owner is asked, while the question is up.
    question: Option<AbortHandle>,
    pin: Option<Pin>,
    /// Whether the plan came with the session, which the log doesn't say yet.
    arrived: bool,
    /// The model that the owner chose for the session that gets the plan, and its effort.
    chosen: Option<hand::Model>,
    /// Why the plan could not be handed off, for the review.
    problem: Option<String>,
    /// Whether what is owed to the model was handed to the session.
    handed: bool,
    /// How many requests this turn has sent since a task was marked.
    requests: u32,
    /// How many messages the last request had.
    messages: usize,
    /// Whether the model was told of the open tasks at the end of a turn, since the owner's last
    /// message.
    reminded: bool,
    /// Whether the owner wants no plan for what they asked last.
    unwanted: bool,
    /// What the conversation says of the plan.
    shown: Option<PlanFacts>,
}

impl State {
    /// The plan that is worked on or written. Only the newest of those that are open is.
    pub(crate) fn plan(&self) -> Option<&Plan> {
        self.kept.plans.iter().rev().find(|plan| plan.is_open())
    }

    fn plan_mut(&mut self) -> Option<&mut Plan> {
        let mut plans = self.kept.plans.iter_mut().rev();
        plans.find(|plan| plan.is_open())
    }

    /// The same, or else the last one when it is completed, which can be taken up again.
    fn taken_up(&mut self) -> Option<&mut Plan> {
        if self.plan().is_some() {
            return self.plan_mut();
        }
        let last = self.kept.plans.last_mut();
        last.filter(|plan| plan.state == PlanState::Completed)
    }

    fn drop_question(&mut self) {
        if let Some(task) = self.question.take() {
            task.abort();
        }
    }
}

/// The way to the session's goal, which a reload replaces.
type Goals = Arc<Mutex<ServiceHandle<dyn PlanGoals>>>;

/// What does not depend on the session.
#[derive(Default)]
pub(crate) struct Hub {
    model_starts: Mutex<ModelStarts>,
    goals: Goals,
    tracks: Mutex<HashMap<SessionId, Arc<Track>>>,
}

impl Hub {
    /// Go by what was just registered.
    pub(crate) fn set_up(&self, model_starts: ModelStarts, goals: ServiceHandle<dyn PlanGoals>) {
        *lock(&self.model_starts) = model_starts;
        *lock(&self.goals) = goals;
    }

    pub(crate) fn model_starts(&self) -> ModelStarts {
        *lock(&self.model_starts)
    }

    pub(crate) fn track(&self, ctx: &SessionCtx) -> Arc<Track> {
        self.track_in(&mut lock(&self.tracks), ctx)
    }

    fn track_in(
        &self,
        tracks: &mut HashMap<SessionId, Arc<Track>>,
        ctx: &SessionCtx,
    ) -> Arc<Track> {
        let track = tracks
            .entry(ctx.session_id().clone())
            .or_insert_with(|| Arc::new(Track::load(ctx.clone(), Arc::clone(&self.goals))));
        Arc::clone(track)
    }

    /// The same for a surface, which can still show the session while it closes.
    pub(crate) fn shown(&self, ctx: &SessionCtx) -> Option<Arc<Track>> {
        // Looked at under the lock, so that a session is not let go of in between.
        let mut tracks = lock(&self.tracks);
        (!ctx.session_ending()).then(|| self.track_in(&mut tracks, ctx))
    }

    pub(crate) fn known(&self, id: &SessionId) -> Option<Arc<Track>> {
        lock(&self.tracks).get(id).cloned()
    }

    /// Let go of a session, which is over.
    pub(crate) fn forget(&self, id: &SessionId) {
        let track = lock(&self.tracks).remove(id);
        if let Some(track) = track {
            track.state().drop_question();
        }
    }
}

/// A session and its plans.
pub(crate) struct Track {
    pub(crate) ctx: SessionCtx,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    /// Held while the plans are written down, so that the last change is what stays.
    keeping: Mutex<Keeping>,
    /// Held by whatever starts, proposes, answers, or ends a plan, which takes a while.
    one: tokio::sync::Mutex<()>,
    goals: Goals,
}

const NO_SESSION: &str = "the session is over";

impl Track {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Hears when something changed that a page shows.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The plan that is worked on, for the owner to read and to write notes on.
    pub(crate) fn running(&self) -> Said<QuestionReview> {
        let home = self.home()?;
        let state = self.state();
        let plan = state.plan().or_else(|| state.kept.plans.last());
        let plan = plan.ok_or("there is no plan")?;
        Ok(review::of_running(&home, plan)?.with_notes(state.kept.notes.clone()))
    }

    fn session(&self) -> Said<Arc<dyn SessionOps>> {
        self.ctx.session().ok_or_else(|| NO_SESSION.to_owned())
    }

    /// How the plan stands that is open.
    pub(crate) fn facts(&self) -> Option<PlanFacts> {
        self.state().plan().map(Plan::facts)
    }

    fn say(&self, note: PlanNote, says: &str) {
        self.ctx.notice(NoticeKind::Plan(note), says);
        self.show();
    }

    /// Have the conversation say how the plan stands, if that is news.
    fn show(&self) {
        let facts = {
            let mut state = self.state();
            // One that just ended is said to have.
            let shown = state.shown.as_ref().map(|shown| shown.id);
            let plans = state.kept.plans.iter().rev();
            let facts = state
                .plan()
                .or_else(|| plans.into_iter().find(|plan| Some(plan.id) == shown))
                .map(Plan::facts);
            let Some(facts) = facts.filter(|facts| state.shown.as_ref() != Some(facts)) else {
                return;
            };
            state.shown = Some(facts.clone());
            facts
        };
        let (kind, data) = CommandNews::stands(CommandFacts::Plan(facts), false).event();
        self.ctx.record(&kind, data);
    }

    /// Say what waited for the conversation to have the message that it is about.
    fn say_what_waits(&self) {
        let saying = std::mem::take(&mut self.state().saying);
        for (note, says) in saying {
            self.say(note, &says);
        }
    }

    // Starting.

    /// Turn plan mode on for the owner. `with_message` when a message of theirs follows, which
    /// the model reads what plan mode is with. Says whether there was a plan to open instead.
    pub(crate) async fn start_for_owner(self: &Arc<Self>, with_message: bool) -> Said<()> {
        let _one = self.one.lock().await;
        let (says, notes) = self.start(false).await?;
        let runs = {
            let mut state = self.state();
            state.pin = None;
            state.turn.is_some()
        };
        if runs && !with_message {
            notes.iter().for_each(|(note, says)| self.say(*note, says));
            self.tell(says, Some(words::PIN_MODE), false);
            return Ok(());
        }
        self.update(|state| state.kept.untold = Some(says));
        self.state().pin = Some(Pin::Message);
        match with_message {
            true => self.state().saying.extend(notes),
            false => notes.iter().for_each(|(note, says)| self.say(*note, says)),
        }
        Ok(())
    }

    /// The model wants plan mode. Says what it reads.
    pub(crate) async fn start_for_model(
        self: &Arc<Self>,
        starts: ModelStarts,
        why: &str,
    ) -> Said<String> {
        let _one = self.one.lock().await;
        let session = self.session()?;
        if session.automation().is_some() {
            return Err(
                "an automation can't start a plan, since nobody is there to answer it. \
                        Go on without one"
                    .to_owned(),
            );
        }
        if let Some(plan) = self.state().plan().filter(|plan| plan.holds()) {
            return Err(format!("plan mode is on already, for plan {}", plan.id));
        }
        if self.has_goal() {
            return Err(words::HAS_GOAL.to_owned());
        }
        match starts {
            ModelStarts::Never => Err("only the user starts a plan here, with /plan".to_owned()),
            ModelStarts::Ask if self.state().unwanted => Err(words::NO_PLAN.to_owned()),
            ModelStarts::Ask => {
                self.ask_to_start(&session, why);
                Ok(words::ASKED.to_owned())
            }
            ModelStarts::Allow => {
                let (says, notes) = self.start(true).await?;
                self.state().pin = Some(Pin::Command);
                notes.iter().for_each(|(note, says)| self.say(*note, says));
                Ok(says)
            }
        }
    }

    /// Hold the project for a new plan. Gives back what the model reads, and what the
    /// conversation says.
    async fn start(&self, by_model: bool) -> Said<(String, Vec<(PlanNote, String)>)> {
        let session = self.session()?;
        let dir = session_dir(&self.ctx)
            .filter(|_| self.ctx.plugin_dir().is_some())
            .ok_or("a plan needs a session that is kept")?;
        let plans = dir.join(SESSION_PLAN_DIR);
        let id = self.state().kept.last.max(highest(&plans)) + 1;
        let before = of_plan(pins(&*session).await);
        files::private_dir(&plans.join(id.to_string()))
            .map_err(|error| format!("the plan's folder can't be made: {error}"))?;
        let others = still_writing(&*session).await;
        let hold = session
            .hold_project(held_for(id))
            .await
            .map_err(|error| format!("the project can't be held: {error}"))?;
        self.update(|state| {
            state.drop_question();
            state.kept.before = before;
            state.kept.last = id;
            state.kept.notes.clear();
            state.kept.owed = None;
            state
                .kept
                .plans
                .push(Plan::new(id, by_model, hold.enforced));
        });
        let mut mode = words::MODE.to_owned();
        if !others.is_empty() {
            mode.push_str(&format!(
                "\nStill able to change files: {}",
                others.join(", ")
            ));
        }
        let mut notes = vec![(PlanNote::Mode, mode)];
        if !hold.enforced {
            notes.push((PlanNote::NotEnforced, words::NOT_ENFORCED.to_owned()));
        }
        Ok((words::mode(id, &hold, &others), notes))
    }

    /// The owner typed `/plan` while there is a plan, so that it is theirs too.
    pub(crate) fn joined(&self) {
        let by_model = self.state().plan().is_some_and(|plan| plan.by_model);
        if by_model {
            self.update(|state| {
                if let Some(plan) = state.plan_mut() {
                    plan.by_model = false;
                }
            });
        }
    }

    // Ending.

    /// Let the project go, and what is pinned for the plan that ended.
    async fn let_go(&self) {
        self.release();
        let Ok(session) = self.session() else {
            return;
        };
        self.state().pin = None;
        let pins = pins(&*session).await;
        if !pins.is_empty() {
            let _ = session.edit_context(ContextEdit::release_for(ID)).await;
        }
        // A plan that was set aside goes on, and its own message stays.
        let before = self.update(|state| state.kept.before.take());
        if self.state().plan().is_some()
            && let Some(id) = of_plan(pins).or(before)
        {
            let pin = ContextEdit::pin_for(ID, vec![id], words::PIN_PLAN.to_owned());
            let _ = session.edit_context(pin).await;
        }
    }

    /// Bring what holds the project and the plan together again. One of them can be missing
    /// after a start without the plugin, after a crash, and after a file that couldn't be read.
    pub(crate) async fn agree(&self) {
        let Ok(session) = self.session() else {
            return;
        };
        // Whatever has it now does both, and a command that starts a plan waits for no hook.
        let Ok(_one) = self.one.try_lock() else {
            return;
        };
        let hold = session.project_hold();
        let is_held = hold.is_some_and(|hold| hold.plugin == ID);
        let plan = self
            .state()
            .plan()
            .filter(|plan| plan.holds())
            .map(|plan| plan.id);
        match plan {
            Some(id) if !is_held => {
                let held = session.hold_project(held_for(id)).await;
                if let Err(error) = held {
                    self.ctx.warn(
                        &format!("The project can't be held for the plan: {error}"),
                        "/plan cancel ends plan mode",
                    );
                }
            }
            None if is_held => self.release(),
            _ => {}
        }
    }

    fn release(&self) {
        let released = self.session().map(|session| session.release_project(ID));
        if let Ok(Err(error)) = released {
            self.ctx.warn(
                &format!("The project is still held: {error}"),
                "open the session again to let commands change it",
            );
        }
    }

    /// The owner gives up the plan, or plan mode. It says so in the conversation.
    pub(crate) async fn cancel(&self) -> Said<()> {
        let _one = self.one.lock().await;
        self.end_for_owner().await
    }

    /// The same, where nothing else is done to the plan meanwhile.
    async fn end_for_owner(&self) -> Said<()> {
        let id = self.state().plan().map(|plan| plan.id);
        let (title, was_shown, runs, unread) = self
            .update(|state| {
                state.drop_question();
                let plan = state.plan_mut()?;
                let title = plan.newest().map(|copy| copy.title.clone());
                plan.end();
                let was_shown = plan.copies > 0;
                state.kept.notes.clear();
                state.kept.owed = None;
                // The model has not read yet that there was one.
                let unread = state.kept.untold.take().is_some() && !was_shown;
                Some((title, was_shown, state.turn.is_some(), unread))
            })
            .ok_or("There is no plan to cancel. /plan starts one")?;
        self.let_go().await;
        self.goal_ends(id);
        match title {
            Some(title) => self.say(PlanNote::Off, &format!("Plan canceled {title}")),
            None => self.say(PlanNote::Off, "Plan mode is off"),
        }
        if unread {
            self.state().saying.clear();
            return Ok(());
        }
        let says = match was_shown {
            true => words::CANCELED,
            false => words::CANCELED_EARLY,
        };
        if !runs || !self.tell(says.to_owned(), None, false) {
            self.update(|state| state.kept.untold = Some(says.to_owned()));
        }
        Ok(())
    }

    /// The model wants to go on without the plan. Says what it reads.
    pub(crate) async fn leave(self: &Arc<Self>, why: &str) -> Said<String> {
        let _one = self.one.lock().await;
        if self.session()?.automation().is_some() {
            return Err("nobody is there to ask. End your turn".to_owned());
        }
        let (may_leave, stays) = {
            let state = self.state();
            let plan = state.plan().ok_or("there is no plan")?;
            (plan.by_model && plan.copies == 0, plan.stays)
        };
        if may_leave {
            self.update(|state| {
                if let Some(plan) = state.plan_mut() {
                    plan.end();
                }
            });
            self.let_go().await;
            let why = words::line(why, 300);
            self.say(PlanNote::Off, &format!("Plan mode is off: {why}"));
            return Ok(words::LEFT.to_owned());
        }
        if stays {
            return Err(self.keeps_planning().to_owned());
        }
        self.update(|state| {
            if let Some(plan) = state.plan_mut() {
                plan.leave = Some(words::line(why, 500));
            }
        });
        self.ask().await?;
        self.show();
        Ok(words::ASKED.to_owned())
    }

    /// What the model reads when the owner doesn't want it to leave.
    fn keeps_planning(&self) -> &'static str {
        match self
            .state()
            .plan()
            .is_some_and(|plan| plan.state == PlanState::Working)
        {
            true => words::KEEPS_PLAN,
            false => words::MAY_NOT_LEAVE,
        }
    }
}

/// The messages that are pinned for a plan, and what is said of each.
async fn pins(session: &dyn SessionOps) -> Vec<(MsgId, String)> {
    let Ok(context) = session.context().await else {
        return Vec::new();
    };
    let pins = servo_agent_plugin_sdk::plugin_pins(&context.edits).into_iter();
    pins.filter(|(_, plugin, _)| plugin == ID)
        .map(|(id, _, says)| (id, says))
        .collect()
}

/// The message with the plan that is worked on.
fn of_plan(pins: Vec<(MsgId, String)>) -> Option<MsgId> {
    let mut pins = pins.into_iter().rev();
    pins.find(|(_, says)| says == words::PIN_PLAN)
        .map(|(id, _)| id)
}

/// What the project is held for while plan `id` is written or waits.
fn held_for(id: u32) -> HoldRequest {
    let places = vec![words::folder(id), words::SCRATCH.to_owned()];
    HoldRequest::new(ID, words::HELD, places)
}

/// The highest number of a plan's folder.
fn highest(plans: &std::path::Path) -> u32 {
    let Ok(entries) = std::fs::read_dir(plans) else {
        return 0;
    };
    let number = |entry: std::io::Result<std::fs::DirEntry>| {
        entry.ok()?.file_name().to_str()?.parse::<u32>().ok()
    };
    entries.filter_map(number).max().unwrap_or(0)
}

/// What runs already and can go on changing files.
async fn still_writing(session: &dyn SessionOps) -> Vec<String> {
    running(session, false).await
}

/// What works beside the session's own turn. With `all` also what only reads.
async fn running(session: &dyn SessionOps, all: bool) -> Vec<String> {
    let agents = session.agents().await.unwrap_or_default();
    let agents = agents.into_iter().filter(|agent| {
        let works = matches!(agent.state, AgentState::Queued | AgentState::Running);
        works && (all || !agent.read_only)
    });
    let mut names: Vec<String> = agents.map(|agent| format!("agent {}", agent.id)).collect();
    let others = session.background().map(|jobs| jobs.entries());
    for other in others.into_iter().flatten() {
        let what = match other.kind {
            BackgroundKind::Command => "job",
            BackgroundKind::Workflow => "workflow",
            _ => continue,
        };
        if other.ended_at_ms.is_none() {
            names.push(format!("{what} {}", other.id));
        }
    }
    names
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
