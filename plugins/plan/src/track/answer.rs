//! What the owner is asked about a plan, and what their answer does.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::{PlanAnswered, PlanState};
use servo_agent_plugin_sdk::{
    OwnerNews, PlanGoal, PlanNote, QuestionPage, QuestionReply, QuestionRequest, ReviewReply,
    SessionOps, Told as Message,
};

use super::keep::Owed;
use super::{Model, Said, Track};
use crate::ID;
use crate::folder::{self, session_dir};
use crate::plan::{self, Answered, Copy, Plan};
use crate::review::{self, APPROVE, CANCEL, GOAL, HAND_OFF, KEEP, Offers, SEND_BACK};
use crate::words::{self, Whole};

/// How much of the model's window a plan may take, at about four bytes a token.
const QUARTER: u64 = 4;
const BYTES: u64 = 4;

/// What a plan that waits asks.
enum Asks {
    Leave(String),
    Review(Box<QuestionRequest>, u32),
}

impl Track {
    /// The folder of the plugin, which a session with a plan has.
    pub(crate) fn home(&self) -> Said<PathBuf> {
        let home = self.ctx.plugin_dir();
        home.ok_or_else(|| "a plan needs a session that is kept".to_owned())
    }

    // Proposing.

    /// Show the owner what is in the plan's folder now. Says what the model reads.
    pub(crate) async fn propose(self: &Arc<Self>, why: &str) -> Said<String> {
        let _one = self.one.lock().await;
        let session = self.session()?;
        if session.automation().is_some() {
            return Err(
                "an automation can't propose a plan, since nobody is there to answer it".to_owned(),
            );
        }
        let (id, number, approved) = {
            let mut state = self.state();
            let plan = state
                .taken_up()
                .ok_or("there is no plan. `plan start WHY` starts one")?;
            (plan.id, plan.copies + 1, plan.approved.is_some())
        };
        if approved && why.trim().is_empty() {
            return Err("say why the plan changed: plan propose WHY".to_owned());
        }
        let home = self.home()?;
        let from = session_dir(&self.ctx)
            .ok_or("a plan needs a session that is kept")?
            .join(servo_agent_plugin_sdk::SESSION_PLAN_DIR)
            .join(id.to_string());
        let to = plan::copies(&home, id).join(number.to_string());
        // One that a process left behind when it ended.
        let _ = std::fs::remove_dir_all(&to);
        let taken = folder::take(&self.ctx, id, &from, &to)
            .await
            .map_err(|problem| format!("not proposed. {problem}"))?;
        if approved {
            let held = session.hold_project(super::held_for(id)).await;
            held.map_err(|error| format!("the project can't be held: {error}"))?;
        }
        let copy = Copy {
            number,
            title: taken.draft.title.clone(),
            why: approved.then(|| words::line(why, 500)),
            files: taken.files,
        };
        let says = self.update(|state| {
            state.drop_question();
            let plan = state.taken_up()?;
            let tasks = plan.with(&taken.draft);
            let says = review::line(&copy, &tasks);
            plan.copies = number;
            plan.proposed = Some(copy);
            plan.leave = None;
            plan.state = PlanState::Waiting;
            Some(says)
        });
        let says = says.ok_or("there is no plan any more")?;
        let head = if approved { "Changed plan" } else { "Plan" };
        self.say(PlanNote::Proposed, &format!("{head} {says}"));
        self.ask().await?;
        session.tell_owner(OwnerNews::PlanNeedsYou);
        Ok(match approved {
            true => words::CHANGE_PROPOSED,
            false => words::PROPOSED,
        }
        .to_owned())
    }

    // Asking.

    /// Put what waits for the owner in front of them, again if they put it off.
    ///
    /// An answer can lead to asking again, so it says by itself that it can be sent.
    pub(crate) fn ask(self: &Arc<Self>) -> Pin<Box<dyn Future<Output = Said<()>> + Send + '_>> {
        Box::pin(self.asks())
    }

    async fn asks(self: &Arc<Self>) -> Said<()> {
        let session = self.session()?;
        let offers = Offers {
            goal: self.goal_offer(),
            hand: self.hand_offer(&session).await,
        };
        let models = offers.hand.as_ref().map(|hand| hand.models.clone());
        let (request, asks) = match self.waits(&offers)? {
            Asks::Leave(why) => (leaving(&why), None),
            Asks::Review(request, number) => (*request, Some(number)),
        };
        let track = Arc::clone(self);
        self.put(&session, request, move |reply| async move {
            match asks {
                Some(number) => {
                    let models = models.unwrap_or_default();
                    track.reviewed(number, reply, &offers, &models).await;
                }
                None => track.left(reply).await,
            }
        });
        Ok(())
    }

    fn waits(&self, offers: &Offers) -> Said<Asks> {
        let home = self.home()?;
        let state = self.state();
        let plan = state.plan().ok_or("there is no plan")?;
        if let Some(why) = &plan.leave {
            return Ok(Asks::Leave(why.clone()));
        }
        let copy = plan.proposed.as_ref().ok_or("no plan waits")?;
        let review = review::of_proposed(
            &home,
            plan,
            &state.kept.notes,
            offers,
            state.problem.as_deref(),
        )?;
        let labels = review.answers.iter().map(|answer| answer.label.clone());
        let labels: Vec<String> = labels.collect();
        let title = match plan.approved {
            Some(_) => "Changed plan",
            None => "Plan",
        };
        let draft = plan::read(&home, plan.id, copy.number)?;
        // For a surface that shows no review.
        let question = format!("{}\n\n{}", copy.title, plan.with(&draft).list());
        // The first tab is called `Plan` already.
        let mut path = vec![copy.title.clone()];
        if plan.approved.is_some() {
            path.insert(0, title.to_owned());
        }
        let page = QuestionPage::new(path, copy.title.clone(), Vec::new())
            .with_review(Some(Box::new(review)));
        let request = QuestionRequest::new(question)
            .with_title(title.to_owned())
            .with_choices(labels, false)
            .with_only_choices()
            .with_page(page);
        Ok(Asks::Review(Box::new(request), copy.number))
    }

    /// Ask `request` in place of what is up, and have `then` go on with the reply.
    fn put<F>(
        self: &Arc<Self>,
        session: &Arc<dyn SessionOps>,
        request: QuestionRequest,
        then: impl FnOnce(QuestionReply) -> F + Send + 'static,
    ) where
        F: Future<Output = ()> + Send,
    {
        let session = Arc::clone(session);
        let track = Arc::clone(self);
        // Held until the question is known, since its answer looks for it.
        let mut state = self.state();
        state.drop_question();
        let task = tokio::spawn(async move {
            let answer = session.ask_owner(request).await;
            // Taken, so that what follows does not stop this task.
            if track.state().question.take().is_none() {
                return;
            }
            // Without a reply nobody was there, or the session is over. The plan waits.
            if let Ok(Some(reply)) = answer {
                then(reply).await;
            }
        });
        state.question = Some(task.abort_handle());
    }

    /// Ask whether the model may plan first.
    pub(super) fn ask_to_start(self: &Arc<Self>, session: &Arc<dyn SessionOps>, why: &str) {
        let why = words::line(why, 500);
        let why = why.trim_end_matches('.');
        let request = QuestionRequest::new(format!(
            "Servo would like to plan this before it changes anything: {why}."
        ))
        .with_title("Plan first?".to_owned())
        .with_choices(
            vec!["Plan first".to_owned(), "Go on without a plan".to_owned()],
            false,
        )
        .with_only_choices();
        let track = Arc::clone(self);
        self.put(session, request, move |reply| async move {
            let _one = track.one.lock().await;
            if chosen(&reply) == Some("Plan first") {
                match track.start(false).await {
                    Ok((says, notes)) => {
                        notes.iter().for_each(|(note, says)| track.say(*note, says));
                        track.tell(says, Some(words::PIN_MODE), true);
                    }
                    Err(problem) => track.ctx.warn(
                        &format!("Plan mode can't start: {problem}"),
                        "type /plan to try it again",
                    ),
                }
                return;
            }
            track.state().unwanted = true;
            track.say(PlanNote::Off, "You chose to go on without a plan");
            track.tell(words::NO_PLAN.to_owned(), None, true);
        });
        session.tell_owner(OwnerNews::PlanNeedsYou);
    }

    // Answers.

    /// The owner said whether the model may go on without the plan.
    async fn left(self: &Arc<Self>, reply: QuestionReply) {
        let _one = self.one.lock().await;
        let leaves = chosen(&reply) == Some("Leave plan mode");
        let waits = self.update(|state| {
            let plan = state.plan_mut()?;
            plan.leave.take()?;
            let waits = plan.state == PlanState::Waiting;
            match leaves {
                true => plan.end(),
                false => plan.stays = true,
            }
            Some((plan.id, waits))
        });
        let Some((id, waits)) = waits else {
            return;
        };
        if leaves {
            self.let_go().await;
            self.goal_ends(Some(id));
            self.say(PlanNote::Off, "Plan mode is off");
            self.tell(words::MAY_LEAVE.to_owned(), None, true);
            return;
        }
        self.say(PlanNote::Kept, "You chose to keep planning");
        // The plan that waits is what the owner is asked next.
        self.tell(self.keeps_planning().to_owned(), None, !waits);
        if waits {
            let _ = self.ask().await;
        }
    }

    /// The owner closed or answered the review of copy `number`.
    async fn reviewed(
        self: &Arc<Self>,
        number: u32,
        reply: QuestionReply,
        offers: &Offers,
        models: &[Model],
    ) {
        let reply = match reply {
            QuestionReply::Reviewed(reply) => reply,
            // From a surface that shows no review.
            QuestionReply::AnsweredChoices { choices, context } => {
                let changed = self
                    .state()
                    .plan()
                    .is_some_and(|plan| plan.approved.is_some());
                let answers = review::answers(changed, true, offers);
                let answer = answers
                    .iter()
                    .find(|answer| choices.contains(&answer.label));
                match answer {
                    Some(answer) => {
                        ReviewReply::new(answer.id.clone(), context.unwrap_or_default())
                    }
                    None => return,
                }
            }
            _ => return,
        };
        let _one = self.one.lock().await;
        let is_it = self.state().plan().is_some_and(|plan| {
            let waits = plan.proposed.as_ref().map(|copy| copy.number);
            waits == Some(number)
        });
        if !is_it {
            // The model proposed another one meanwhile, and they still want to say it.
            if self.state().plan().is_some_and(Plan::holds) {
                self.update(|state| state.kept.notes = reply.notes);
            }
            return;
        }
        let notes = reply.notes.trim_end().to_owned();
        let answer = match reply.answer.as_deref() {
            Some(SEND_BACK) if notes.trim().is_empty() => None,
            answer => answer,
        };
        let done = match answer {
            None => {
                self.update(|state| state.kept.notes = notes);
                return;
            }
            Some(APPROVE) => self.approve(&notes, None).await,
            Some(GOAL) => match self.goal(&reply.given) {
                Ok(goal) => self.approve(&notes, Some(goal)).await,
                Err(problem) => Err(problem),
            },
            Some(HAND_OFF) => {
                self.hand(number, &notes, &reply.given, models);
                return;
            }
            Some(SEND_BACK) => self.send_back(&notes).await,
            Some(KEEP) => self.keep_old().await,
            Some(CANCEL) => {
                self.answered(CANCEL, "");
                self.end_for_owner().await
            }
            Some(_) => return,
        };
        if let Err(problem) = done {
            self.keep_notes(&notes);
            self.ctx.warn(
                &format!("Your answer to the plan couldn't be carried out: {problem}"),
                "type /plan to answer it again",
            );
        }
    }

    /// Write the answer into the log. Its notes are the owner's words.
    pub(super) fn answered(&self, answer: &str, notes: &str) {
        let Some(id) = self.state().plan().map(|plan| plan.id) else {
            return;
        };
        let answered = PlanAnswered::new(id, answer, notes);
        if let Ok(data) = serde_json::to_value(answered) {
            self.ctx.record(PlanAnswered::KIND, data);
        }
    }

    async fn approve(&self, notes: &str, goal: Option<PlanGoal>) -> Said<()> {
        let home = self.home()?;
        let (id, copy) = {
            let state = self.state();
            let plan = state.plan().ok_or("there is no plan")?;
            (plan.id, plan.proposed.clone().ok_or("no plan waits")?)
        };
        let draft = plan::read(&home, id, copy.number)?;
        self.answered(if goal.is_some() { GOAL } else { APPROVE }, notes);
        let only_at = (!self.fits(draft.text.len()).await)
            .then(|| format!("{}/{}", words::folder(id), folder::PLAN));
        let done = self.update(|state| {
            state.kept.notes.clear();
            // It is carried out here, so no other session takes it over.
            state.kept.handing = None;
            let plan = state.plan_mut()?;
            let changed = plan.approved.is_some();
            let tasks = plan.with(&draft);
            let line = review::line(&copy, &tasks);
            plan.tasks = tasks.settled();
            plan.proposed = None;
            plan.approved = Some(copy.clone());
            plan.answered = Some(Answered {
                copy: copy.clone(),
                notes: notes.to_owned(),
            });
            plan.state = PlanState::Working;
            let tasks = plan.tasks.clone();
            // The one that was set aside for it has no tasks any more.
            let mut replaced = Vec::new();
            for other in &mut state.kept.plans {
                if other.id != id && other.is_open() {
                    replaced.push(other.id);
                    other.tasks.give_up(&format!("replaced by plan {id}"));
                    other.end();
                }
            }
            state.requests = 0;
            let whole = Whole {
                title: &draft.title,
                text: &draft.text,
                tasks: &tasks,
                only_at,
            };
            let says = match changed {
                true => words::change_approved(notes, &whole),
                false => words::approved(notes, &whole),
            };
            // With the approval, so that a process that ends now tells the model later.
            state.kept.owed = Some(Owed {
                text: says.clone(),
                pin: Some(words::PIN_PLAN.to_owned()),
            });
            state.handed = true;
            Some((changed, line, says, replaced))
        });
        let (changed, line, mut owed, replaced) = done.ok_or("there is no plan any more")?;
        self.release();
        replaced.into_iter().for_each(|id| self.goal_ends(Some(id)));
        let head = if changed {
            "Changed plan approved"
        } else {
            "Plan approved"
        };
        let says = match notes.trim() {
            "" => format!("{head} {line}"),
            notes => format!("{head} with notes {line}\n{notes}"),
        };
        self.say(PlanNote::Approved, &says);
        if let Some(goal) = goal {
            match self.set_goal(goal).await {
                Ok(ways) => owed.push_str(&format!("\n\n{ways}")),
                Err(problem) => self.ctx.warn(
                    &format!("The plan is approved, but it is no goal: {problem}"),
                    "/goal sets one",
                ),
            }
        }
        self.answer(owed, Some(words::PIN_PLAN));
        self.finish_if_over().await;
        Ok(())
    }

    /// Whether a text of `bytes` leaves the model enough of its window.
    pub(super) async fn fits(&self, bytes: usize) -> bool {
        let Ok(session) = self.session() else {
            return true;
        };
        let limit = session.context().await.ok().and_then(|now| now.limit);
        limit.is_none_or(|limit| bytes as u64 / BYTES <= limit / QUARTER)
    }

    async fn send_back(&self, notes: &str) -> Said<()> {
        self.answered(SEND_BACK, notes);
        let changed = self.update(|state| {
            state.kept.notes.clear();
            let plan = state.plan_mut()?;
            plan.answered = Some(Answered {
                copy: plan.proposed.take()?,
                notes: notes.to_owned(),
            });
            plan.state = PlanState::Planning;
            Some(plan.approved.is_some())
        });
        let changed = changed.ok_or("no plan waits")?;
        let head = if changed { "Changed plan" } else { "Plan" };
        self.say(PlanNote::Kept, &format!("{head} sent back\n{notes}"));
        self.answer(words::sent_back(changed, notes), None);
        Ok(())
    }

    async fn keep_old(&self) -> Said<()> {
        self.answered(KEEP, "");
        self.update(|state| {
            state.kept.notes.clear();
            if let Some(plan) = state.plan_mut() {
                plan.proposed = None;
                plan.answered = plan.approved.clone().map(|copy| Answered {
                    copy,
                    notes: String::new(),
                });
                plan.state = PlanState::Working;
            }
        });
        self.release();
        self.say(PlanNote::Kept, "You kept the old plan");
        self.answer(words::KEPT.to_owned(), None);
        self.finish_if_over().await;
        Ok(())
    }

    // Telling the model.

    /// Tell the model what the owner answered, also when the process ends before it read it.
    fn answer(&self, text: String, pin: Option<&str>) {
        self.update(|state| {
            state.kept.owed = Some(Owed {
                text: text.clone(),
                pin: pin.map(str::to_owned),
            });
            state.handed = false;
        });
        if self.tell(text, pin, true) {
            self.state().handed = true;
        }
    }

    /// Have the model read `text` before its next request, and take a turn for it if that
    /// `starts` one.
    pub(super) fn tell(&self, text: String, pin: Option<&str>, starts: bool) -> bool {
        let Ok(session) = self.session() else {
            return false;
        };
        let message = Message::new(ID, text)
            .with_starts_turn(starts)
            .with_pin(pin.map(str::to_owned));
        match session.tell_model(message) {
            Ok(()) => true,
            Err(error) => {
                self.ctx.warn(
                    &format!("The model couldn't be told about the plan: {error}"),
                    "write a message to go on",
                );
                false
            }
        }
    }

    /// Tell the model an answer that it never read, because the process ended.
    pub(crate) fn tell_what_is_owed(&self) {
        let owed = {
            let mut state = self.state();
            if state.handed {
                return;
            }
            let owed = state.kept.owed.clone();
            state.handed = owed.is_some();
            owed
        };
        if let Some(owed) = owed {
            self.tell(owed.text, owed.pin.as_deref(), true);
        }
    }
}

/// The choice that was made.
fn chosen(reply: &QuestionReply) -> Option<&str> {
    match reply {
        QuestionReply::AnsweredChoices { choices, .. } => choices.first().map(String::as_str),
        _ => None,
    }
}

fn leaving(why: &str) -> QuestionRequest {
    let why = why.trim_end_matches('.');
    QuestionRequest::new(format!("Servo would like to go on without a plan: {why}."))
        .with_title("Leave plan mode?".to_owned())
        .with_choices(
            vec!["Leave plan mode".to_owned(), "Keep planning".to_owned()],
            false,
        )
        .with_only_choices()
}
