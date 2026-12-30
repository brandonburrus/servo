//! One pass: a session is read, and what it teaches becomes changes to memories.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{
    Memories, MemoryEdit, MemoryHandle, MemoryMade, MemoryNeed, MemoryProblem, MemoryStore,
    ModelRef, OwnChoice, OwnModel, OwnRequest, PastSession, ReplyEnd, SessionCtx, SessionId,
    SessionMemory, SessionOps,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::kept::{About, Did, Kept, Outcome, Pass, now};
use crate::observe::{self, Lesson};
use crate::settings::Settings;
use crate::text::Text;
use crate::write::{self, Kind};

/// What the requests are for, in the reports of what was used.
const PURPOSE: &str = "reflection";
/// The most tokens of an answer, with what the model thinks before it.
const ANSWER: u64 = 8_192;
/// The bytes of evidence that a second call has at most, but for a rare session.
const EVIDENCE: usize = 16 * 1024;
/// The most tokens of a session that are read. More would cost much and is read badly.
const SESSION: u64 = 200_000;
/// The same for a model whose window is not known.
const SESSION_UNKNOWN: u64 = 80_000;
/// The most memories that a pass changes, as for a session.
const MOST_CHANGES: usize = 20;

/// What the sessions of this process share.
#[derive(Debug, Default)]
pub(crate) struct Hub {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct Inner {
    running: Option<Running>,
    /// Why the last round read less than there was.
    pub(crate) held: Option<String>,
    /// The plugin as it was set up last.
    pub(crate) latest: Option<Arc<Reflection>>,
    /// The plugin as each open session has it now, which a reload replaces.
    pub(crate) open: HashMap<SessionId, Arc<Reflection>>,
    /// The sessions that rounds are timed for, each as it was opened last.
    pub(crate) timed: HashMap<SessionId, SessionCtx>,
    /// When a session could not be read, so that it does not stand in the way of others.
    pub(crate) failed: HashMap<SessionId, Instant>,
}

/// The pass that runs in this process.
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub(crate) session: SessionId,
    pub(crate) title: String,
    pub(crate) doing: &'static str,
}

impl Hub {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn running(&self) -> Option<Running> {
        self.lock().running.clone()
    }

    pub(crate) fn show(&self, running: Running) {
        self.change(|now| *now = Some(running));
    }

    /// Hears when a pass gets on or ends.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Have the rounds go by what `reflection` says now.
    pub(crate) fn put(&self, session: SessionId, reflection: Arc<Reflection>) {
        self.lock().open.insert(session, reflection);
        self.changed.send_modify(|count| *count += 1);
    }

    /// The session has ended, or the plugin is off in it.
    pub(crate) fn gone(&self, session: &SessionId) {
        self.lock().open.remove(session);
        self.changed.send_modify(|count| *count += 1);
    }

    fn change(&self, change: impl FnOnce(&mut Option<Running>)) {
        change(&mut self.lock().running);
        self.changed.send_modify(|count| *count += 1);
    }
}

/// Shows a pass as running until it is dropped, also when the pass is cut off.
struct Shows<'a>(&'a Hub);

impl<'a> Shows<'a> {
    fn new(hub: &'a Hub, session: &PastSession) -> Self {
        let running = Running {
            session: session.id.clone(),
            title: title(session),
            doing: "looks for lessons",
        };
        hub.show(running);
        Self(hub)
    }

    fn doing(&self, doing: &'static str) {
        self.0.change(|running| {
            if let Some(running) = running {
                running.doing = doing;
            }
        });
    }
}

impl Drop for Shows<'_> {
    fn drop(&mut self) {
        self.0.change(|running| *running = None);
    }
}

/// The plugin in one session.
#[derive(Debug)]
pub(crate) struct Reflection {
    pub(crate) kept: Kept,
    /// What the project is known as, whichever of its folders is open.
    pub(crate) project: String,
    pub(crate) settings: Settings,
    pub(crate) memories: MemoryHandle,
    pub(crate) hub: Arc<Hub>,
}

/// Why a session was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotRead {
    /// It holds nothing that could teach something.
    Nothing,
    /// The model has no known price, so the day's limit could not hold.
    NoPrice(String),
    /// What is left for today is not enough.
    Limit,
    /// The model answered, and with nothing that could be used.
    NoUse,
    Failed(String),
}

impl fmt::Display for NotRead {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => out.write_str("there is nothing new in it"),
            Self::NoPrice(model) => write!(
                out,
                "the price of {model} is not known, so the daily limit could not hold"
            ),
            Self::Limit => out.write_str("the rest of the daily limit is not enough"),
            Self::NoUse => out.write_str("the model gave no clear answer"),
            Self::Failed(why) => out.write_str(why),
        }
    }
}

fn failed(error: impl fmt::Display) -> NotRead {
    NotRead::Failed(error.to_string())
}

/// What a session is called where it has no better name.
pub(crate) fn title(session: &PastSession) -> String {
    let title = session.title.as_deref().map(|title| crate::line(title, 80));
    title
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| match session.is_this {
            true => "This session".to_owned(),
            false => session.id.to_string(),
        })
}

fn named(model: &ModelRef) -> String {
    format!("{}/{}", model.provider, model.model)
}

fn room(model: &dyn OwnModel) -> u64 {
    match model.context_window() {
        // A count of tokens is a guess, so not to the brim.
        Some(window) => (window * 7 / 10).saturating_sub(ANSWER).min(SESSION),
        None => SESSION_UNKNOWN,
    }
}

fn observing(text: &Text, memories: &Memories, start: &[SessionMemory]) -> OwnRequest {
    let input = observe::input(text, memories, start);
    OwnRequest::new(PURPOSE, observe::INSTRUCTIONS, input)
        .with_schema(Some(observe::schema()))
        .with_max_output_tokens(ANSWER)
}

fn writing(kind: Kind, input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, kind.instructions(), input)
        .with_schema(Some(kind.schema()))
        .with_max_output_tokens(ANSWER)
}

/// The most that a whole pass costs that starts with `first`. `None` without a known price.
fn most(model: &dyn OwnModel, first: &OwnRequest) -> Option<u64> {
    let evidence = "x".repeat(EVIDENCE);
    let later = Kind::ALL.map(|kind| model.most(&writing(kind, evidence.clone())));
    let later: Option<u64> = later.into_iter().sum();
    Some(model.most(first)? + later?)
}

impl Reflection {
    /// The model that reads `past`. Its provider has had the text already, unless the owner
    /// named another.
    fn model(
        &self,
        session: &dyn SessionOps,
        past: &PastSession,
    ) -> Result<Arc<dyn OwnModel>, NotRead> {
        let choice = match (&self.settings.model, &past.model) {
            (Some(named), _) => OwnChoice::Named(named.clone()),
            (None, Some(model)) => OwnChoice::Beside(model.clone()),
            (None, None) => return Err(NotRead::Nothing),
        };
        session.own_model(&choice).map_err(failed)
    }

    /// Read `past` and make what it teaches into changes to memories. Says whether a model was
    /// asked. Who calls this holds the lock.
    pub(crate) async fn read(
        &self,
        store: &dyn MemoryStore,
        session: &dyn SessionOps,
        past: &PastSession,
    ) -> Result<bool, NotRead> {
        let mut about = self.kept.about(&past.id);
        if about.seen != past.updated_at {
            (about.seen, about.tries) = (past.updated_at.clone(), 0);
        }
        let done = self.pass(store, session, past, &about).await;
        let was_asked = done != Err(NotRead::Nothing);
        match done {
            Ok((pass, until)) => {
                about.tries = 0;
                about.until = until;
                about.passes.push(pass);
            }
            Err(NotRead::Nothing) => about.tries = 0,
            Err(NotRead::NoUse) => {
                about.tries += 1;
            }
            Err(why) => return Err(why),
        }
        let kept = self.kept.keep(&past.id, &mut about);
        kept.map_err(|error| {
            failed(format!(
                "what came of it could not be written down: {error}"
            ))
        })?;
        Ok(was_asked)
    }

    async fn pass(
        &self,
        store: &dyn MemoryStore,
        session: &dyn SessionOps,
        past: &PastSession,
        about: &About,
    ) -> Result<(Pass, u64), NotRead> {
        // One for each session, however often it is read.
        let may_mark = about.passes.iter().all(|pass| pass.marked.is_none());
        let model = self.model(session, past)?;
        let model = model.as_ref();
        let sessions = session.past_sessions().map_err(failed)?;
        let text = sessions.read(&past.id).await.map_err(failed)?;
        let until = text.until;
        let text = Text::new(text, room(model), about.until);
        if !text.is_worth_it() {
            return Err(NotRead::Nothing);
        }
        let memories = store.read().await.map_err(failed)?;
        let start = store.at_start(&past.id).await.map_err(failed)?;
        let first = observing(&text, &memories, &start);
        let most = most(model, &first).ok_or_else(|| NotRead::NoPrice(named(&model.model())))?;
        if most > self.left() {
            return Err(NotRead::Limit);
        }

        let shows = Shows::new(&self.hub, past);
        let mut cost = Some(0);
        let mut ask = async |request| {
            let (said, micros) = self.ask(model, request).await?;
            cost = cost.zip(micros).map(|(all, more)| all + more);
            Ok::<_, NotRead>(said)
        };
        let said = ask(first).await?;
        let checked = observe::check(&said, &text).ok_or(NotRead::NoUse)?;
        let mut dropped = checked.dropped;
        let needed = Needed::of(checked.lessons, &checked.used, &memories, &start);
        dropped.extend(needed.known.iter().map(|_| write::KNOWN));
        let Needed {
            lessons,
            needs,
            costly,
            ..
        } = needed;
        if !needs.is_empty() {
            store.needed(&past.id, needs).await.map_err(failed)?;
        }
        shows.doing("checks and words them");

        let mut taken: BTreeSet<String> = memories
            .notes
            .iter()
            .map(|note| note.name.clone())
            .chain(memories.waiting.iter().map(|change| change.name.clone()))
            .collect();
        let mut wanted = Vec::new();
        for kind in Kind::ALL {
            let Some(input) = write::input(kind, &lessons, &memories) else {
                continue;
            };
            let said = ask(writing(kind, input)).await?;
            let written = write::read(kind, &said, &lessons, &memories, &mut taken);
            let (outcomes, more) = written.ok_or(NotRead::NoUse)?;
            wanted.extend(outcomes);
            dropped.extend(more);
        }

        let mut outcomes = Vec::new();
        for mut outcome in wanted.into_iter().take(MOST_CHANGES) {
            if outcome.did == Did::Theirs {
                outcomes.push(outcome);
                continue;
            }
            match edit(store, &past.id, &outcome).await {
                Ok(did) => {
                    outcome.did = did;
                    outcomes.push(outcome);
                }
                // What was changed before it is told of all the same.
                Err(MemoryProblem::Unreadable(why)) if outcomes.is_empty() => {
                    return Err(NotRead::Failed(why));
                }
                Err(problem) => dropped.push(why_not(&problem)),
            }
        }
        let made = outcomes
            .iter()
            .filter(|it| it.costly && it.did == Did::Made);
        let made = made.filter(|it| !it.removed).map(|it| it.name.clone());
        let mut marked = None;
        for name in costly.into_iter().chain(made) {
            if may_mark && marked.is_none() && store.mark(&name).await == Ok(true) {
                marked = Some(name);
            }
        }
        let pass = Pass {
            at: now(),
            model: named(&model.model()),
            cost_micros: cost,
            outcomes,
            marked,
            dropped: counted(&dropped),
        };
        Ok((pass, until))
    }

    /// What today's limit has left.
    fn left(&self) -> u64 {
        let limit = self.settings.day_micros;
        limit.saturating_sub(self.kept.spent())
    }

    /// Ask `model`, within what is left for today. Gives the answer and what it cost.
    async fn ask(
        &self,
        model: &dyn OwnModel,
        request: OwnRequest,
    ) -> Result<(String, Option<u64>), NotRead> {
        let unkept = |error| failed(format!("what it costs could not be written down: {error}"));
        let most = model.most(&request);
        let most = most.ok_or_else(|| NotRead::NoPrice(named(&model.model())))?;
        if most > self.left() {
            return Err(NotRead::Limit);
        }
        // Taken before it is sent, so that one that is cut off counts too.
        self.kept.spend(most, 0).map_err(unkept)?;
        let reply = model.ask(request).await.map_err(failed)?;
        if let Some(cost) = reply.cost_micros {
            self.kept.spend(cost, most).map_err(unkept)?;
        }
        match reply.end {
            ReplyEnd::Complete => Ok((reply.text, reply.cost_micros)),
            _ => Err(NotRead::NoUse),
        }
    }

    /// Try again what had no room among the memories that wait, now that there may be some.
    /// Who calls this holds the lock.
    pub(crate) async fn make_room(&self, store: &dyn MemoryStore, sessions: &[PastSession]) {
        for session in sessions {
            let mut about = self.kept.about(&session.id);
            let left = about.passes.iter_mut().flat_map(|pass| &mut pass.outcomes);
            let mut changed = false;
            let mut is_full = false;
            for outcome in left.filter(|outcome| outcome.did == Did::NoRoom) {
                match edit(store, &session.id, outcome).await {
                    Ok(Did::NoRoom) | Err(MemoryProblem::Unreadable(_)) => {
                        is_full = true;
                        break;
                    }
                    // One that no longer fits what the memory says is let go of.
                    done => outcome.did = done.unwrap_or(Did::Waits),
                }
                changed = true;
            }
            if changed && self.kept.keep(&session.id, &mut about).is_err() || is_full {
                return;
            }
        }
    }
}

/// Which notes a session needed, and the lessons that no note says yet.
#[derive(Debug, Default)]
struct Needed {
    lessons: Vec<Lesson>,
    /// The names of the notes that say the others.
    known: Vec<String>,
    needs: Vec<(String, bool, MemoryNeed)>,
    /// Those of `known` that the owner said are costly to forget.
    costly: Vec<String>,
}

impl Needed {
    fn of(
        lessons: Vec<Lesson>,
        used: &[String],
        memories: &Memories,
        start: &[SessionMemory],
    ) -> Self {
        let mut all = Self::default();
        let find = |name: &str| memories.notes.iter().find(|note| note.name == name);
        for lesson in lessons {
            // One that is about a wrong note is not known, whatever else it says.
            let known = lesson.known.as_deref().filter(|_| lesson.memory.is_none());
            let Some(note) = known.and_then(find) else {
                all.lessons.push(lesson);
                continue;
            };
            let started = observe::started(note, start);
            // One that was listed did not help, and no better place would have.
            if started.is_some_and(|started| !started.listed) {
                let missed = (note.name.clone(), note.everywhere, MemoryNeed::Missed);
                all.needs.push(missed);
            }
            if lesson.costly && !note.everywhere {
                all.costly.push(note.name.clone());
            }
            all.known.push(note.name.clone());
        }
        for note in used.iter().filter_map(|name| find(name)) {
            if observe::started(note, start).is_some() {
                let used = (note.name.clone(), note.everywhere, MemoryNeed::Used);
                all.needs.push(used);
            }
        }
        all
    }
}

/// Make the change that `outcome` stands for, or have it wait.
async fn edit(
    store: &dyn MemoryStore,
    session: &SessionId,
    outcome: &Outcome,
) -> Result<Did, MemoryProblem> {
    let edit = MemoryEdit::new(write::change(outcome), session.clone())
        .with_seen(outcome.seen.clone())
        .with_waits(outcome.why.clone());
    match store.edit(edit).await {
        Ok(MemoryMade::Made) => Ok(Did::Made),
        Ok(_) => Ok(Did::Waits),
        Err(MemoryProblem::NoRoomToWait) => Ok(Did::NoRoom),
        Err(problem) => Err(problem),
    }
}

fn why_not(problem: &MemoryProblem) -> &'static str {
    match problem {
        MemoryProblem::Declined => "you declined it before",
        MemoryProblem::Changed => "the memory changed meanwhile, or a change to it waits already",
        MemoryProblem::Owners => "it is about a memory that you wrote",
        MemoryProblem::Full => "there is no room for more memories",
        _ => "it cannot be a memory",
    }
}

/// One line for each reason in `dropped`.
fn counted(dropped: &[&'static str]) -> Vec<String> {
    let mut reasons: Vec<(&str, usize)> = Vec::new();
    for why in dropped {
        match reasons.iter_mut().find(|(reason, _)| reason == why) {
            Some((_, count)) => *count += 1,
            None => reasons.push((why, 1)),
        }
    }
    let said = reasons.into_iter().map(|(why, count)| match count {
        1 => format!("One more was found and dropped: {why}."),
        many => format!("{many} more were found and dropped: {why}."),
    });
    said.collect()
}

#[cfg(test)]
mod tests;
