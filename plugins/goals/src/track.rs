//! What a session knows of its goal, and what Servo does about it.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::{CommandFacts, CommandNews, GoalFacts};
use servo_agent_plugin_sdk::{
    GoalNote, GoalPlans, NoticeKind, OwnTurn, OwnerNews, PlanProgress, PriceTable, QuestionReply,
    QuestionRequest, ServiceHandle, SessionCtx, SessionId, TurnId, TurnReason,
};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::ID;
use crate::goal::{Goal, Stands, Wish};
use crate::settings::Limits;
use crate::words::{self, dollars, line};

/// The file in the plugin's folder of the session.
const FILE: &str = "goal.json";
/// The most bytes that are read of it, far above what the kept turns come to.
const MOST: u64 = 32 * 1024 * 1024;

/// What Servo's turns are about, for the owner.
const CAUSE: &str = "because the goal is still open";

/// How many turns of Servo in a row may run no command.
const IDLE: u32 = 2;
/// How often in a row the model may be wrong about being done.
const REFUSED: u32 = 3;

/// How often it is looked whether what the goal waits for is gone. That it starts a turn is
/// heard at once, so this is only for what ends without one, such as a wake that the owner
/// takes back.
const LOOK: Duration = Duration::from_secs(2);

/// The turn that runs.
#[derive(Debug)]
struct Running {
    id: TurnId,
    /// Whether Servo started it for the goal.
    own: bool,
    /// Whether it ran a command.
    worked: bool,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) goal: Option<Goal>,
    /// What the owner asked for with a message that no turn has read yet.
    wish: Option<Wish>,
    turn: Option<Running>,
    /// Servo's turn that has not begun.
    pending: Option<TurnId>,
    /// What the session had cost when that was last looked at.
    cost: Option<u64>,
    /// The commands that run, by their calls.
    pub(crate) calls: HashMap<String, (String, String)>,
    /// What is said once the owner's message is in the conversation.
    saying: Vec<(GoalNote, String)>,
    /// The question at a limit, while it is up.
    question: Option<AbortHandle>,
    looks: Option<AbortHandle>,
    /// What the conversation says of the goal. Absent until it has the owner's message.
    shown: Option<GoalFacts>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    goal: Option<Goal>,
}

/// The file that the goal is written to.
struct Keeping {
    /// It is still there and could not be read.
    stuck: bool,
    /// What it says, when that is known. No file says as much as one without a goal. A write
    /// waits for the drive, so one that changes nothing is left out: most sessions never have a
    /// goal.
    says: Option<Vec<u8>>,
}

/// The way to the session's plans, which a reload replaces.
type Plans = Arc<Mutex<ServiceHandle<dyn GoalPlans>>>;

/// What does not depend on the session.
#[derive(Default)]
pub(crate) struct Hub {
    limits: Mutex<Limits>,
    plans: Plans,
    prices: Mutex<Option<PriceTable>>,
    tracks: Mutex<HashMap<SessionId, Arc<Track>>>,
}

impl Hub {
    /// Go by what was just registered.
    pub(crate) fn set_up(
        &self,
        limits: Limits,
        prices: Option<PriceTable>,
        plans: ServiceHandle<dyn GoalPlans>,
    ) {
        *lock(&self.limits) = limits;
        *lock(&self.plans) = plans;
        *lock(&self.prices) = prices;
    }

    pub(crate) fn limits(&self) -> Limits {
        *lock(&self.limits)
    }

    /// Whether what `model` costs is known, as far as that can be said before it is asked.
    pub(crate) fn has_price(&self, model: &str) -> bool {
        let prices = lock(&self.prices);
        let named = model.split_once('/');
        match (prices.as_ref(), named) {
            (Some(prices), Some((provider, model))) => prices.get(provider, model).is_some(),
            _ => false,
        }
    }

    /// What is known of the session of `ctx`, which was started by a person.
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
            .or_insert_with(|| Arc::new(Track::load(ctx.clone(), Arc::clone(&self.plans))));
        Arc::clone(track)
    }

    /// The same for a surface, which can still show the session while it closes. Then there is
    /// nothing: a goal that was let go of is not read again.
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
            track.end();
        }
    }
}

/// A session and its goal.
pub(crate) struct Track {
    pub(crate) ctx: SessionCtx,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    /// Held while the goal is written down, so that the last change is what stays.
    keeping: Mutex<Keeping>,
    /// Held while a claim is looked at, which takes a while.
    pub(crate) judging: tokio::sync::Mutex<()>,
    plans: Plans,
}

/// What the model is to know with a message of the owner.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Told {
    /// The message sets the goal.
    Brief(String),
    /// There is a goal.
    Reminder(String),
}

/// What the owner's word came to, or why it did nothing.
pub(crate) type Said<T> = Result<T, String>;

const NO_GOAL: &str = "This session has no goal. /goal sets one";

impl Track {
    fn load(ctx: SessionCtx, plans: Plans) -> Self {
        let (kept, stuck) = match ctx.plugin_dir() {
            Some(home) => read_or_move(&ctx, &home.join(FILE)),
            None => (None, false),
        };
        let says = match (&kept, stuck) {
            (None, false) => serde_json::to_vec(&Kept { goal: None }).ok(),
            _ => None,
        };
        let mut state = State {
            goal: kept.and_then(|kept| kept.goal),
            ..State::default()
        };
        if let Some(goal) = &mut state.goal
            && goal.old_at_limit
            && goal.stands == Stands::NeedsInput
        {
            goal.stands = Stands::AtLimit;
        }
        state.shown = state.goal.as_ref().map(|goal| goal.facts(&ctx));
        // It worked when the process ended, so nobody said that it is to stop, and nobody is
        // there now who said that it is to go on.
        if let Some(goal) = &mut state.goal
            && (goal.stands.is_live() || goal.stands == Stands::AtLimit)
        {
            // The clock stood still with the process.
            goal.since_ms = None;
            goal.stand(Stands::Paused, now_ms());
            state.saying.push((
                GoalNote::Paused,
                "Goal paused, because the session was closed. /goal resume goes on".to_owned(),
            ));
        }
        Self {
            ctx,
            state: Mutex::new(state),
            changed: watch::Sender::new(0),
            keeping: Mutex::new(Keeping { stuck, says }),
            judging: tokio::sync::Mutex::default(),
            plans,
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Hears when something changed that a page shows.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// A copy of the goal, if there is one that is not over.
    pub(crate) fn open(&self) -> Option<Goal> {
        let state = self.state();
        state
            .goal
            .as_ref()
            .filter(|goal| !goal.stands.is_over())
            .cloned()
    }

    /// How the goal stands, if there is one that is not over.
    pub(crate) fn stands(&self) -> Option<Stands> {
        let state = self.state();
        let stands = state.goal.as_ref()?.stands;
        (!stands.is_over()).then_some(stands)
    }

    /// Change the goal, keep it, and have pages show it.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let out = change(&mut self.state());
        if let Err(error) = self.keep() {
            self.ctx.warn(
                &format!("The goal couldn't be written down: {error}"),
                "check the disk space and the permissions of the session's folder",
            );
        }
        self.changed.send_modify(|count| *count += 1);
        out
    }

    fn keep(&self) -> io::Result<()> {
        // A session that is not stored has nothing to go on with later.
        let Some(home) = self.ctx.plugin_dir() else {
            return Ok(());
        };
        let mut keeping = lock(&self.keeping);
        let goal = self.state().goal.clone();
        let kept = serde_json::to_vec(&Kept { goal })?;
        if keeping.says.as_ref() == Some(&kept) {
            return Ok(());
        }
        files::private_dir(&home)?;
        let file = home.join(FILE);
        if keeping.stuck {
            files::set_aside(&file)?;
            keeping.stuck = false;
        }
        // Until it is written, nobody knows what the file says.
        keeping.says = None;
        files::replace(&file, &kept)?;
        keeping.says = Some(kept);
        Ok(())
    }

    pub(crate) fn say(&self, note: GoalNote, says: &str) {
        self.ctx.notice(NoticeKind::Goal(note), says);
        self.show(false);
    }

    /// Say what waited for the conversation to have the message it is about.
    pub(crate) fn say_what_waits(&self) {
        let saying = std::mem::take(&mut self.state().saying);
        for (note, says) in saying {
            self.say(note, &says);
            if note == GoalNote::Set {
                // No message of the owner began one that carries out a plan.
                let is_plans = self.open().is_some_and(|goal| goal.plan.is_some());
                self.show(!is_plans);
            }
        }
    }

    /// Have the conversation say how the goal stands, if that is news. `begins` when the
    /// owner's last message is the one that set it.
    fn show(&self, begins: bool) {
        let facts = {
            let mut state = self.state();
            let Some(facts) = state.goal.as_ref().map(|goal| goal.facts(&self.ctx)) else {
                return;
            };
            let is_news = state.shown.as_ref().is_some_and(|shown| *shown != facts);
            if !begins && !is_news {
                return;
            }
            state.shown = Some(facts.clone());
            facts
        };
        let (kind, data) = CommandNews::stands(CommandFacts::Goal(facts), begins).event();
        self.ctx.record(&kind, data);
    }

    /// Say that the session was closed with an open goal, if that is still to be said. It is
    /// about no message.
    pub(crate) fn say_that_it_was_closed(&self) {
        let closed = {
            let mut state = self.state();
            let at = state
                .saying
                .iter()
                .position(|(note, _)| *note == GoalNote::Paused);
            at.map(|at| state.saying.remove(at))
        };
        if let Some((note, says)) = closed {
            self.say(note, &says);
        }
    }

    // What the owner asks for.

    /// Set `wish` as the goal once the owner's message with its text is read.
    pub(crate) fn wish(&self, wish: Wish) {
        self.state().wish = Some(wish);
    }

    /// Forget what was asked for, since its message was not sent.
    pub(crate) fn unwish(&self) {
        self.state().wish = None;
    }

    /// Read a message of the owner, which may set a goal or go on with one. Says what the model
    /// is to know with it.
    pub(crate) async fn heard(
        self: &Arc<Self>,
        message: &str,
        typed: Option<&str>,
    ) -> Option<Told> {
        let wish = self
            .state()
            .wish
            .take_if(|wish| wish.sent_as(message, typed));
        if let Some(wish) = wish {
            let cost = self.cost_now().await;
            return Some(Told::Brief(self.set(wish, cost, None)));
        }
        let goal = self.open()?;
        match goal.stands {
            // At a limit its question has the answer.
            Stands::Paused | Stands::AtLimit => None,
            Stands::NeedsInput => {
                let cost = self.cost_now().await;
                let goal = self.update(|state| {
                    state.cost = cost;
                    let goal = state.goal.as_mut()?;
                    goal.go_on(now_ms());
                    let id = state.turn.as_ref().map(|turn| turn.id.to_string());
                    if let Some(id) = id
                        && goal.turn().is_none()
                    {
                        goal.begin_turn(id);
                    }
                    Some(goal.clone())
                })?;
                self.look_after();
                Some(Told::Reminder(words::reminder(&goal)))
            }
            _ => Some(Told::Reminder(words::reminder(&goal))),
        }
    }

    /// Set `wish` as the goal for plan `id`, of which the model reads `says`.
    pub(crate) async fn set_for_plan(self: &Arc<Self>, wish: Wish, id: u32, says: &str) -> String {
        let cost = self.cost_now().await;
        self.set(wish, cost, Some((id, says)))
    }

    /// The plan with this number is carried out no more.
    pub(crate) fn plan_ended(&self, id: u32) {
        if self.open().is_some_and(|goal| goal.plan == Some(id)) {
            let says = "Goal ended, because its plan did";
            self.stop(Stands::Ended, GoalNote::Ended, says);
        }
    }

    fn plans(&self) -> Option<Arc<dyn GoalPlans>> {
        lock(&self.plans).get()
    }

    /// How far the plan is that the goal is to carry out.
    fn progress(&self, goal: &Goal) -> Option<PlanProgress> {
        self.plans()?.progress(self.ctx.session_id(), goal.plan?)
    }

    fn set(self: &Arc<Self>, wish: Wish, cost: Option<u64>, plan: Option<(u32, &str)>) -> String {
        // The message of the one that it replaces no longer says that it goes on.
        let replaces = self.update(|state| {
            let open = state.goal.as_mut().filter(|goal| !goal.stands.is_over());
            open.map(|goal| goal.stand(Stands::Ended, now_ms()))
                .is_some()
        });
        self.show(false);
        let brief = self.update(|state| {
            state.drop_question();
            if replaces {
                state.saying.push((
                    GoalNote::Replaced,
                    "Goal replaced by the new one".to_owned(),
                ));
            }
            state.shown = None;
            let mut goal = Goal::new(wish, now_ms());
            if let Some(turn) = &state.turn {
                goal.begin_turn(turn.id.to_string());
            }
            goal.plan = plan.map(|(id, _)| id);
            let brief = match plan {
                Some((_, says)) => words::of_plan(&goal, says),
                None => words::brief(&goal),
            };
            goal.explained = true;
            state.saying.push((
                GoalNote::Set,
                format!(
                    "Goal set. Servo goes on until it is met, for {}",
                    words::at_most(&goal)
                ),
            ));
            state.cost = Some(cost.unwrap_or(0));
            state.goal = Some(goal);
            brief
        });
        let track = Arc::clone(self);
        tokio::spawn(async move {
            let head = crate::run::head(&track.ctx).await;
            track.update(|state| {
                if let Some(goal) = &mut state.goal {
                    goal.head = head;
                }
            });
        });
        self.look_after();
        brief
    }

    /// Have the open goal ask for something else.
    pub(crate) fn change(&self, wish: Wish) -> Said<()> {
        let text = line(&wish.text, 300);
        self.update(|state| {
            let goal = state
                .goal
                .as_mut()
                .filter(|goal| !goal.stands.is_over())
                .ok_or_else(|| NO_GOAL.to_owned())?;
            if goal.check != wish.check {
                goal.checked = None;
                goal.explained = false;
            }
            if goal.text != wish.text {
                // It asks for something of its own now.
                goal.plan = None;
            }
            goal.text = wish.text;
            goal.check = wish.check;
            goal.most_cost = wish.most_cost;
            goal.most_turns = wish.most_turns;
            Ok::<_, String>(())
        })?;
        self.say(GoalNote::Changed, &format!("Goal changed: {text}"));
        Ok(())
    }

    /// Start no more turns until the owner says so. Says whether Servo's own turn runs, which
    /// then has to be interrupted.
    pub(crate) fn pause(&self) -> Said<bool> {
        match self.open().map(|goal| goal.stands) {
            None => return Err(NO_GOAL.to_owned()),
            Some(Stands::Paused) => return Err("The goal is paused already".to_owned()),
            Some(_) => {}
        }
        self.stop(
            Stands::Paused,
            GoalNote::Paused,
            "Goal paused. /goal resume goes on",
        );
        Ok(self.runs_own())
    }

    /// Give the goal up. Says whether Servo's own turn runs.
    pub(crate) fn give_up(&self) -> Said<bool> {
        if self.open().is_none() {
            return Err(NO_GOAL.to_owned());
        }
        self.stop(
            Stands::Ended,
            GoalNote::Ended,
            "Goal ended. What was done stays",
        );
        Ok(self.runs_own())
    }

    fn runs_own(&self) -> bool {
        self.state().turn.as_ref().is_some_and(|turn| turn.own)
    }

    fn stop(&self, stands: Stands, note: GoalNote, says: &str) {
        self.update(|state| {
            state.drop_question();
            if let Some(goal) = &mut state.goal {
                goal.stand(stands, now_ms());
            }
        });
        self.say(note, says);
    }

    /// Go on with a goal that stopped.
    pub(crate) async fn resume(self: &Arc<Self>) -> Said<()> {
        let goal = self.open().ok_or_else(|| NO_GOAL.to_owned())?;
        if goal.stands.is_live() {
            return Err("The goal is being worked on already".to_owned());
        }
        if self.state().question.is_some() {
            return Err("Servo has a question about the goal".to_owned());
        }
        if goal.limit().is_some() {
            self.ask_at_limit();
            return Ok(());
        }
        self.go_on("Goal goes on").await;
        Ok(())
    }

    async fn go_on(self: &Arc<Self>, says: &str) {
        let cost = self.cost_now().await;
        self.update(|state| {
            state.cost = Some(cost.unwrap_or(0));
            if let Some(goal) = &mut state.goal {
                goal.go_on(now_ms());
            }
        });
        self.say(GoalNote::GoesOn, says);
        self.look_after();
        let idle = {
            let state = self.state();
            state.turn.is_none() && state.pending.is_none()
        };
        if idle {
            self.push().await;
        }
    }

    // What the model says.

    /// The model says that the goal is met. Says what to tell it, and whether it is right.
    pub(crate) async fn done(self: &Arc<Self>, claim: &str) -> Said<String> {
        let _one = self.judging.lock().await;
        let goal = self.live()?;
        let plan = self.progress(&goal);
        if let Some(open) = plan.as_ref().and_then(|plan| plan.open.clone()) {
            return Err(open);
        }
        let claim = self.ctx.redact(claim);
        let (verdict, checked) = crate::judge::look(&self.ctx, &goal, &claim, plan.as_ref()).await;
        // It may have been paused, changed or replaced meanwhile.
        let now = self.live()?;
        if now.text != goal.text || now.check != goal.check {
            return Err("The user changed the goal meanwhile. `goal show` prints it".to_owned());
        }
        self.count_cost();
        match verdict {
            crate::judge::Verdict::Met(why) => {
                let why = line(&self.ctx.redact(&why), 300);
                let says = self.update(|state| {
                    let goal = state.goal.as_mut()?;
                    goal.checked = checked;
                    goal.missing = String::new();
                    goal.stand(Stands::Met, now_ms());
                    let cost = match goal.priced {
                        true => format!(", {}", dollars(goal.spent)),
                        false => String::new(),
                    };
                    Some(format!(
                        "Goal met in {}, {}{cost}. {why}",
                        words::turns(goal.worked),
                        words::time(goal.took(now_ms())),
                    ))
                });
                self.say(GoalNote::Met, &says.unwrap_or_default());
                Ok(
                    "The goal is met. Say in a few sentences what was done, and end your turn."
                        .to_owned(),
                )
            }
            crate::judge::Verdict::NotMet(why, printed) => {
                let why = line(&self.ctx.redact(&why), 300);
                let refused = self.update(|state| {
                    let goal = state.goal.as_mut()?;
                    goal.checked = checked;
                    goal.missing.clone_from(&why);
                    goal.refused += 1;
                    Some(goal.refused)
                });
                self.say(GoalNote::NotMet, &format!("Goal not met: {why}"));
                let mut says = format!("The goal is not met yet: {why}");
                if let Some(printed) = printed.filter(|printed| !printed.is_empty()) {
                    says.push_str(&format!("\nThe end of what the check printed:\n{printed}"));
                }
                if refused >= Some(REFUSED) {
                    self.needs_input(&format!(
                        "The model said {REFUSED} times that it is done, and it was not. How \
                         should it go on?"
                    ));
                    says.push_str(
                        "\nThat was the third time in a row, so the user is asked how to go on. \
                         Say what you tried and what is in the way, and end your turn.",
                    );
                }
                Err(says)
            }
            crate::judge::Verdict::Unknown(why) => {
                let why = line(&self.ctx.redact(&why), 300);
                self.stop(
                    Stands::Paused,
                    GoalNote::Paused,
                    &format!(
                        "Goal paused, because the model that looks at it can't be asked: {why}. \
                         /goal resume goes on"
                    ),
                );
                Err(format!(
                    "Nobody could look whether the goal is met: {why}. The goal is paused until \
                     the user goes on with it. Say where things stand, and end your turn."
                ))
            }
        }
    }

    /// The model needs the owner.
    pub(crate) fn blocked(&self, question: &str) -> Said<String> {
        self.live()?;
        self.needs_input(question);
        Ok(
            "The user has your question, and their next message goes on with the goal. End your \
             turn."
                .to_owned(),
        )
    }

    fn live(&self) -> Said<Goal> {
        let goal = self.open().ok_or("this session has no goal")?;
        match goal.stands {
            stands if stands.is_live() => Ok(goal),
            Stands::NeedsInput | Stands::AtLimit => {
                Err("the goal waits for the user. End your turn".to_owned())
            }
            _ => Err("the user paused the goal. Only they can go on with it".to_owned()),
        }
    }

    fn needs_input(&self, question: &str) {
        let question = line(&self.ctx.redact(question), 500);
        self.stop(
            Stands::NeedsInput,
            GoalNote::NeedsInput,
            &format!("Goal needs input: {question}"),
        );
        if let Some(session) = self.ctx.session() {
            session.tell_owner(OwnerNews::GoalNeedsYou);
        }
    }

    // What the session does.

    /// A turn begins. `false` when it is one that Servo started for a goal that has stopped
    /// since.
    pub(crate) fn turn_started(&self, id: &TurnId) -> bool {
        let goes_on = self.update(|state| {
            let own = state.pending.take_if(|pending| pending == id).is_some();
            state.turn = Some(Running {
                id: id.clone(),
                own,
                worked: false,
            });
            let goal = state.goal.as_mut().filter(|goal| goal.stands.is_live());
            let Some(goal) = goal else {
                return !own;
            };
            if own {
                goal.started += 1;
            }
            goal.stand(Stands::Working, now_ms());
            goal.begin_turn(id.to_string());
            true
        });
        self.show(false);
        goes_on
    }

    /// Keep that the model ran a command.
    pub(crate) fn ran(&self, what: (String, String), how: String, output: &str) {
        let (says, command) = what;
        let command = self.ctx.redact(&command);
        let says = self.ctx.redact(&says);
        let output = self.ctx.redact(output);
        let mut state = self.state();
        if let Some(turn) = &mut state.turn {
            turn.worked = true;
        }
        let goal = state.goal.as_mut().filter(|goal| !goal.stands.is_over());
        if let Some(goal) = goal {
            goal.ran(&says, &how);
            goal.evidence.add(&command, how, &output);
        }
        drop(state);
        self.changed.send_modify(|count| *count += 1);
    }

    /// Keep what the model said last in the turn, which is what the turn is called.
    pub(crate) fn said(&self, text: &str) {
        let first = text.lines().find(|line| !line.trim().is_empty());
        let Some(first) = first else {
            return;
        };
        let first = self
            .ctx
            .redact(first.trim_start_matches(['#', '-', '*', ' ']));
        if let Some(turn) = self.state().goal.as_mut().and_then(Goal::turn) {
            turn.says = line(&first, 160);
        }
    }

    /// Whether a request may be sent, by what the goal has cost.
    pub(crate) fn may_ask(&self) -> Result<(), String> {
        self.count_cost();
        let state = self.state();
        let goal = state.goal.as_ref().filter(|goal| goal.stands.is_live());
        match goal {
            Some(goal) if goal.priced && goal.spent >= goal.most_cost => Err(format!(
                "The goal has used {}, its limit",
                dollars(goal.most_cost)
            )),
            _ => Ok(()),
        }
    }

    /// A turn is over, and the session does nothing more unless something here starts it.
    pub(crate) async fn turn_ended(self: &Arc<Self>, id: &TurnId, reason: TurnReason) {
        self.say_what_waits();
        self.count_cost();
        let idle = self.update(|state| {
            let begun = state.turn.take_if(|turn| turn.id == *id);
            // One that was stopped before it began ends without a word of its start.
            let own = state.pending.take_if(|pending| pending == id);
            let ended = begun.or_else(|| {
                own.map(|id| Running {
                    id,
                    own: true,
                    worked: false,
                })
            })?;
            state.calls.clear();
            let goal = state.goal.as_mut()?;
            if let Some(turn) = goal.turn() {
                turn.over = true;
            }
            if !goal.stands.is_live() {
                return None;
            }
            goal.idle = match ended.worked {
                true => 0,
                false => goal.idle + u32::from(ended.own),
            };
            Some(goal.idle)
        });
        let Some(idle) = idle else {
            return;
        };
        let paused = |why: &str| {
            self.stop(
                Stands::Paused,
                GoalNote::Paused,
                &format!("Goal paused, because {why}. /goal resume goes on"),
            );
        };
        match reason {
            TurnReason::Interrupted => return paused("you interrupted it"),
            TurnReason::Error => return paused("its last turn failed"),
            // By another plugin, unless the goal is at its limit.
            TurnReason::Stopped if self.may_ask().is_ok() => {
                return paused("its last turn was stopped");
            }
            _ => {}
        }
        let waits = self.waits();
        if idle >= IDLE && !waits {
            return self.needs_input(&format!(
                "{IDLE} turns in a row did nothing for it. How should it go on?"
            ));
        }
        self.next(waits).await;
        self.show(false);
    }

    /// Whether something else will start the next turn. In plan mode that is the owner's answer.
    fn waits(&self) -> bool {
        let id = self.ctx.session_id();
        if self.plans().is_some_and(|plans| plans.waits(id)) {
            return true;
        }
        self.ctx.session().is_some_and(|session| session.goes_on())
    }

    /// See to it that the goal goes on.
    async fn next(self: &Arc<Self>, waits: bool) {
        let at_limit = self
            .open()
            .is_some_and(|goal| goal.stands.is_live() && goal.limit().is_some());
        if at_limit {
            self.ask_at_limit();
        } else if waits {
            self.update(|state| {
                if let Some(goal) = &mut state.goal {
                    goal.stand(Stands::Waiting, now_ms());
                }
            });
        } else {
            self.push().await;
        }
    }

    /// Start a turn for the goal.
    async fn push(&self) {
        let Some(session) = self.ctx.session() else {
            return;
        };
        let next = self.open().and_then(|goal| self.progress(&goal));
        let next = next.and_then(|plan| plan.next);
        let text = {
            let state = self.state();
            let goal = state.goal.as_ref().filter(|goal| goal.stands.is_live());
            match goal {
                Some(goal) if state.pending.is_none() => words::push(goal, next.as_deref()),
                _ => return,
            }
        };
        // Without an answer the session is over, and the goal with it until it is opened again.
        if let Ok(turn) = session.start_turn(OwnTurn::new(ID, CAUSE, text)).await {
            self.update(|state| {
                // It can have begun already, and then nobody knew whose it is.
                let begun = state.turn.as_mut().filter(|running| running.id == turn);
                let has_begun = begun.is_some();
                match begun {
                    Some(running) => running.own = true,
                    None => state.pending = Some(turn),
                }
                if let Some(goal) = state.goal.as_mut().filter(|goal| goal.stands.is_live()) {
                    goal.explained = true;
                    goal.started += u32::from(has_begun);
                    goal.stand(Stands::Working, now_ms());
                }
            });
        }
    }

    /// Look from now on whether the goal waits for something that is gone.
    fn look_after(self: &Arc<Self>) {
        let mut state = self.state();
        if state.looks.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let track = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let mut quiet = false;
            loop {
                tokio::time::sleep(LOOK).await;
                let Some(track) = track.upgrade() else {
                    return;
                };
                let (live, still) = {
                    let state = track.state();
                    let goal = state.goal.as_ref();
                    (
                        goal.is_some_and(|goal| goal.stands.is_live()),
                        state.turn.is_none() && state.pending.is_none(),
                    )
                };
                if !live {
                    return;
                }
                // Twice, because a turn can be about to begin.
                let was = std::mem::replace(&mut quiet, still && !track.waits());
                if quiet && was {
                    track.next(false).await;
                    quiet = false;
                }
            }
        });
        state.looks = Some(task.abort_handle());
    }

    /// Ask the owner whether the goal may go further.
    fn ask_at_limit(self: &Arc<Self>) {
        let (Some(goal), Some(session)) = (self.open(), self.ctx.session()) else {
            return;
        };
        let more = match goal.priced && goal.spent >= goal.most_cost {
            true => More::Cost(goal.most_cost),
            false => More::Turns(goal.most_turns),
        };
        let used = goal.limit().unwrap_or_default();
        let choices = vec![
            "Leave it paused".to_owned(),
            match more {
                More::Cost(cost) => format!("Go on with {} more", dollars(cost)),
                More::Turns(count) => format!("Go on for {} more", words::turns(count)),
            },
            "End the goal".to_owned(),
        ];
        let mut text = format!("The goal has used {used}, its limit");
        if !goal.missing.is_empty() {
            text.push_str(&format!("\n\nStill missing: {}", goal.missing));
        }
        let request = QuestionRequest::new(text)
            .with_title("Goal".to_owned())
            .with_choices(choices.clone(), false)
            .with_only_choices();
        self.update(|state| {
            state.drop_question();
            if let Some(goal) = &mut state.goal {
                goal.stand(Stands::AtLimit, now_ms());
            }
        });
        self.show(false);
        let track = Arc::clone(self);
        // Held until the question is known, since its answer looks for it.
        let mut state = self.state();
        let task = tokio::spawn(async move {
            let answer = session.ask_owner(request).await;
            // The session is over. The goal says so when it is opened again.
            if answer.is_err() {
                track.state().question = None;
                return;
            }
            let chosen = match answer {
                Ok(Some(QuestionReply::AnsweredChoices { choices, .. })) => {
                    choices.into_iter().next()
                }
                _ => None,
            };
            let chosen = chosen.and_then(|one| choices.iter().position(|choice| *choice == one));
            // Taken, so that what follows does not stop this task.
            let mine = track.state().question.take().is_some();
            if !mine {
                return;
            }
            match chosen {
                Some(1) => track.go_further(more).await,
                Some(2) => {
                    let _ = track.give_up();
                }
                _ => track.stop(
                    Stands::Paused,
                    GoalNote::Paused,
                    "Goal paused at its limit. /goal resume goes on",
                ),
            }
        });
        state.question = Some(task.abort_handle());
    }

    async fn go_further(self: &Arc<Self>, more: More) {
        let most = self.update(|state| {
            let goal = state.goal.as_mut()?;
            match more {
                More::Cost(cost) => goal.most_cost = goal.spent.max(goal.most_cost) + cost,
                More::Turns(count) => goal.most_turns += count,
            }
            Some(match more {
                More::Cost(_) => dollars(goal.most_cost),
                More::Turns(_) => words::turns(goal.most_turns),
            })
        });
        let says = format!("Goal goes on, for at most {}", most.unwrap_or_default());
        self.go_on(&says).await;
    }

    // What it costs.

    /// What the session cost so far, with everything before this process.
    async fn cost_now(&self) -> Option<u64> {
        let spending = self.ctx.spending()?;
        // What can't be read is not counted, and then the goal starts at less than it should,
        // which only has it stop later than what was spent before it.
        let _ = spending.restore().await;
        spending.cost_micros()
    }

    /// Put what the session cost since the last look on the goal.
    fn count_cost(&self) {
        let now = self
            .ctx
            .spending()
            .and_then(|spending| spending.cost_micros());
        let mut state = self.state();
        let before = state.cost;
        let Some(goal) = state.goal.as_mut().filter(|goal| !goal.stands.is_over()) else {
            return;
        };
        match (now, before) {
            (Some(now), before) => {
                goal.spent += now.saturating_sub(before.unwrap_or(now));
                goal.priced = true;
                state.cost = Some(now);
            }
            // Nothing was asked yet, or some of it has no price.
            (None, _) => goal.priced = goal.turns.iter().all(|turn| turn.says.is_empty()),
        }
    }

    fn end(&self) {
        let mut state = self.state();
        state.drop_question();
        if let Some(task) = state.looks.take() {
            task.abort();
        }
        if let Some(goal) = &mut state.goal {
            let stands = goal.stands;
            goal.stand(stands, now_ms());
        }
        drop(state);
        // Nobody is left to read that it failed.
        let _ = self.keep();
    }
}

impl State {
    fn drop_question(&mut self) {
        if let Some(task) = self.question.take() {
            task.abort();
        }
    }
}

/// What a goal needs more of.
#[derive(Clone, Copy, Debug)]
enum More {
    Cost(u64),
    Turns(u32),
}

fn read(path: &Path) -> io::Result<Option<Kept>> {
    files::read_json(path, MOST)
}

/// What the file at `path` holds. One that cannot be read is moved aside and the owner is told.
/// `true` when it could not be moved.
fn read_or_move(ctx: &SessionCtx, path: &Path) -> (Option<Kept>, bool) {
    let error = match read(path) {
        Ok(kept) => return (kept, false),
        Err(error) => error,
    };
    let (hint, stuck) = match files::set_aside(path) {
        Ok(aside) => (
            format!("it was moved to {}. /goal sets a goal", aside.display()),
            false,
        ),
        Err(_) => (
            "check the permissions of the session's folder. No goal is written over the file"
                .to_owned(),
            true,
        ),
    };
    ctx.warn(
        &format!("The session's goal couldn't be read: {error}"),
        &hint,
    );
    (None, stuck)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests;
