//! Slash commands, and the skills a prompt names, at work beside the loop.
//!
//! One runs at a time, as a [`Kind::Command`] among the calls, so the lines sent meanwhile
//! wait for it. It has a thread of its own: a command that blocks one holds up nothing. It
//! runs on the blocking pool rather than in a task, because a task that a command wakes is
//! run next by the worker that woke it and no other takes it over, so a command that prints
//! and then blocks would keep the loop from running.
//!
//! What it came to is acted on in the loop ([`Attended::finish`]), between one event and
//! the next, or by whoever leaves ([`Attended::see_command_out`]).

use std::future::{Future, pending, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;

use futures::FutureExt;
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{Error, FrontendServices, Placed, Result, SessionHandle};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::placing::{Next, OPENING, Outgoing, PLACING};
use super::{
    Attended, CLOSING, NOTICE, asked, panicked, protected, refresh_branch, refresh_reasoning, route,
};
use crate::app::{Block, Compactor, ERROR_ABOVE};
use crate::calls::{Came, Kind};
use crate::commands;
use crate::held::{Ahead, Ending, Work};
use crate::mention::Mentioned;
use crate::opening::see_out;
use crate::seen::{self, Seen};
use crate::surface::Shared;

/// The command that is at work, or what takes the place of one.
pub(super) struct Running {
    job: Job,
    since: Instant,
    /// Tells it to stop: the person cancelled it, or left.
    stop: Option<oneshot::Sender<()>>,
    /// What it came to, once it has.
    pub(super) ran: Option<Ran>,
}

/// What was asked for, and what the loop has to know of it at the end.
pub(super) enum Job {
    Command {
        line: String,
        name: String,
        cancellable: bool,
    },
    /// The skills that `line` names, whose turns are sent with it.
    Skills {
        line: String,
        names: String,
        /// The files that `line` names, as they go to the session.
        suffix: String,
        files: Vec<Mentioned>,
        steer: bool,
    },
    /// Asking where the session belongs, for what is to be sent to it. The person can take
    /// that back meanwhile.
    Place(Option<Outgoing>),
    /// Reading the session that is shown next, and what is sent to it then.
    Open {
        next: Arc<dyn SessionHandle>,
        said: Option<Vec<Block>>,
        outgoing: Option<Outgoing>,
    },
}

/// How a command ended.
pub(crate) enum Ran {
    /// `warned` is that it said something had gone wrong.
    Finished {
        failure: Option<Refused>,
        saw: Seen,
        warned: bool,
    },
    /// The skills gave these turns.
    Loaded(std::result::Result<Vec<String>, Refused>),
    /// It was stopped, or told to before it had begun.
    Stopped,
    /// The manager said where the session belongs.
    Placed(Result<Placed>),
    /// The session that is shown next was read.
    Read(Result<Box<Next>>),
}

impl Ran {
    fn died(why: String) -> Self {
        Self::refused(Refused {
            problem: format!("the command did not finish: {why}"),
            hint: "reload the plugin or try the command again".to_owned(),
        })
    }

    fn refused(failure: Refused) -> Self {
        Self::Finished {
            failure: Some(failure),
            saw: Seen::default(),
            warned: false,
        }
    }
}

impl Running {
    /// What it does, for a person.
    fn label(&self) -> String {
        match &self.job {
            Job::Command { name, .. } => format!("Running /{name}"),
            Job::Skills { names, .. } => format!("Running {names}"),
            Job::Place(_) => PLACING.to_owned(),
            Job::Open { .. } => OPENING.to_owned(),
        }
    }

    fn outgoing(&self) -> Option<&Outgoing> {
        match &self.job {
            Job::Place(outgoing) | Job::Open { outgoing, .. } => outgoing.as_ref(),
            Job::Command { .. } | Job::Skills { .. } => None,
        }
    }

    /// The work that starts once the session is where it belongs.
    pub(super) fn sends(&self) -> Option<Work> {
        self.outgoing().map(Outgoing::work)
    }

    /// What a line that is sent now has to wait for.
    pub(super) fn ahead(&self) -> Ahead {
        match (&self.job, self.sends()) {
            (Job::Command { .. } | Job::Skills { .. }, _) => Ahead::Work(Work::Command),
            // Words join a turn that is about to start as they join one that runs.
            (_, Some(Work::Turn)) => Ahead::Answer(Some(Work::Turn)),
            (_, Some(work)) => Ahead::Work(work),
            // It goes to the session that is shown next, whatever this one still does.
            (_, None) => Ahead::Answer(None),
        }
    }

    /// Whether leaving would end it, which is worth asking about: any other is waited for,
    /// and one that was told to stop is stopping.
    pub(super) fn ends_by_leaving(&self) -> bool {
        matches!(
            self.job,
            Job::Command {
                cancellable: true,
                ..
            }
        ) && self.stop.is_some()
    }

    /// Whether it came to something that has not been acted on.
    pub(super) fn is_over(&self) -> bool {
        self.ran.is_some()
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            // One that is over has nobody to hear it.
            let _ = stop.send(());
        }
    }
}

impl Attended<'_> {
    /// Run the command a `/name` line names.
    pub(super) fn run_slash(&mut self, line: String) {
        self.dirty = true;
        echo(&self.shared, &line);
        let (name, args) = route(&line);
        // The agents of a session are its own, with or without the plugin that starts
        // them, so the screen that shows them does not wait on its command.
        if name == commands::AGENTS && args.is_empty() {
            let mut app = self.shared.app();
            app.agents = Some(crate::agents::Screen::new(&app));
            app.ended(Work::Command, Ending::Done);
            return;
        }
        let Some(command) = self.shared.find(&name) else {
            let mut app = self.shared.app();
            app.command_failed(
                format!("there is no /{name}"),
                "/help lists what this build has",
            );
            app.give_back_after(Work::Command, Ending::Failed);
            return;
        };
        let docs = self.shared.slash_docs();
        if let Some(path) = commands::help_path(&docs, &name, args) {
            let page = commands::help_page(&docs, &path);
            let mut app = self.shared.app();
            app.said(&page);
            app.ended(Work::Command, Ending::Done);
            return;
        }
        let args = args.to_owned();
        // The screen is the surface's own, so the surface shows it: a command reaches the
        // terminal only through `FrontendServices`, which has none to open, and adding one
        // would put this surface's view in the plugin contract.
        if name == commands::KEYBINDS {
            self.begins(Job::command(line, name, false), None);
            let shared = Arc::clone(&self.shared);
            self.call(Kind::Command, |_| async move {
                let ((), saw) = seen::watch(shared.keybinds(&args)).await;
                Came::Ran(Ran::Finished {
                    failure: None,
                    saw,
                    warned: false,
                })
            });
            return;
        }
        // A command can want back what a session put away holds until it is closed: its log,
        // or the worktree it works in.
        let closed = (!commands::leaves(&line)).then(|| self.monitor.calls.all_closed());
        let cancellable = command.cancellable();
        let (stop, stopped) = oneshot::channel();
        self.begins(Job::command(line, name.clone(), cancellable), Some(stop));
        self.on_a_thread(Ran::died, move |shared, session| async move {
            let mut stopped = pin!(told(stopped));
            if let Some(closed) = closed
                && race(closed, stopped.as_mut()).await.is_none()
            {
                return Ran::Stopped;
            }
            shared.take_warned();
            let running = seen::watch(caught(&name, command.run(&args, &*shared, session)));
            let ran = match cancellable {
                true => race(running, unless_opening(&shared, stopped)).await,
                false => Some(running.await),
            };
            match ran {
                Some((failure, saw)) => Ran::Finished {
                    failure,
                    saw,
                    // A command that can be cancelled does work of its own, as a compaction
                    // does, and says as a warning that the work failed.
                    warned: shared.take_warned() && cancellable,
                },
                None => Ran::Stopped,
            }
        });
    }

    /// Load the skills a line names, to send them with it.
    pub(super) fn send_skills(&mut self, line: String, skills: Vec<String>, steer: bool) {
        self.dirty = true;
        // The line is what was typed, with any files it named
        // shown beside it, and what the session receives is the
        // loaded skills with the line as their arguments.
        let wired = self.shared.app().wire(&line);
        let suffix = wired.strip_prefix(&line).unwrap_or_default().to_owned();
        let files = crate::mention::split(&wired)
            .map(|(_, files)| files)
            .unwrap_or_default();
        {
            let mut app = self.shared.app();
            app.slashed_with(&line, files.clone());
            let row = app.blocks.len() - 1;
            app.begin_command(Some(row));
        }
        let names: Vec<String> = skills.iter().map(|name| format!("/{name}")).collect();
        let job = Job::Skills {
            line,
            names: names.join(", "),
            suffix,
            files,
            steer,
        };
        self.begins(job, None);
        self.on_a_thread(Ran::died, |shared, session| async move {
            Ran::Loaded(skills_loaded(&shared, &session, &skills).await)
        });
    }

    pub(super) fn begins(&mut self, job: Job, stop: Option<oneshot::Sender<()>>) {
        let mut app = self.shared.app();
        app.running = true;
        app.placing = match &job {
            Job::Place(outgoing) | Job::Open { outgoing, .. } => {
                outgoing.as_ref().map(Outgoing::typed)
            }
            Job::Command { .. } | Job::Skills { .. } => None,
        };
        app.cancellable = matches!(
            job,
            Job::Command {
                cancellable: true,
                ..
            }
        );
        drop(app);
        self.fell = None;
        if !matches!(job, Job::Open { .. } | Job::Place(_)) {
            self.chosen = None;
        }
        self.running = Some(Running {
            job,
            since: Instant::now(),
            stop,
            ran: None,
        });
    }

    /// Do `work` on a thread of its own. `died` is what it comes to when it panics.
    pub(super) fn on_a_thread<F>(
        &mut self,
        died: impl FnOnce(String) -> Ran + Send + 'static,
        work: impl FnOnce(Arc<Shared>, Arc<dyn SessionHandle>) -> F + Send + 'static,
    ) where
        F: Future<Output = Ran>,
    {
        let shared = Arc::clone(&self.shared);
        self.call(Kind::Command, |session| {
            let ran = tokio::task::spawn_blocking(move || {
                Handle::current().block_on(work(shared, session))
            });
            // What a command does is caught where it is called. This is for what it is
            // asked before and after, and for the rest.
            async { Came::Ran(ran.await.unwrap_or_else(|error| died(error.to_string()))) }
        });
    }

    /// Stop the command, which the person cancelled, or take back what waits for the
    /// session: placing goes on, because the manager may be making a worktree.
    pub(super) fn cancel(&mut self) {
        let Some(running) = &mut self.running else {
            return;
        };
        running.stop();
        if let Job::Command { .. } = running.job {
            // It can be done all the same by the time that it is told.
            let mut app = self.shared.app();
            app.by_command(|app| app.give_back_after(Work::Command, Ending::Cancelled));
        }
        let (Job::Place(outgoing) | Job::Open { outgoing, .. }) = &mut running.job else {
            return;
        };
        if let Some(outgoing) = outgoing.take() {
            let mut app = self.shared.app();
            // Said again in the session that is shown next, if there is one.
            app.by_command(|app| app.taken_back(outgoing.typed(), "you asked to stop"));
            self.dirty = true;
        }
    }

    /// Say what a wait is for once it has been long enough to notice: a command, or a
    /// session put away that is still being closed while the one on screen has nothing to
    /// say itself. Says whether that changed what is shown.
    pub(super) fn say_what_is_going_on(&self) -> bool {
        let closing = self.monitor.calls.closing();
        let mut app = self.shared.app();
        let label = match &self.running {
            Some(running) if running.since.elapsed() < NOTICE => None,
            // It waits for that before it begins.
            Some(Running {
                job: Job::Command { .. },
                ..
            }) if closing.is_some() => Some(CLOSING.to_owned()),
            // The hint says how to cancel it, and it says itself what it does.
            Some(running) if running.ends_by_leaving() => None,
            Some(running) => Some(running.label()),
            None => closing
                .is_some_and(|since| since.elapsed() >= NOTICE && !app.status.busy())
                .then(|| CLOSING.to_owned()),
        };
        let changed = app.activity != label;
        app.activity = label;
        changed
    }

    /// Act on what a command came to, once it has ended.
    pub(super) fn finish(&mut self) -> Result<()> {
        // What one comes to can start the next, which can be over at once.
        loop {
            // Whoever leaves takes in what is left, and shows nothing any more.
            if self.shared.app().quit || self.signals.shutdown_requested() {
                return Ok(());
            }
            let Some(mut running) = self.running.take_if(|running| running.ran.is_some()) else {
                return Ok(());
            };
            if let Some(ran) = running.ran.take() {
                self.act_on(running.job, ran)?;
            }
        }
    }

    fn act_on(&mut self, job: Job, ran: Ran) -> Result<()> {
        {
            let mut app = self.shared.app();
            app.running = false;
            app.cancellable = false;
            app.placing = None;
            app.activity = None;
        }
        self.dirty = true;
        match (job, ran) {
            (Job::Command { line, name, .. }, ran) => self.command_ended(line, &name, ran),
            (
                Job::Skills {
                    line,
                    suffix,
                    files,
                    steer,
                    ..
                },
                ran,
            ) => {
                if let Some(turns) = self.skills_ended(&line, ran) {
                    let turn = crate::app::inline_skill_turn(&turns, &line);
                    self.send_placed(Outgoing::Skills {
                        turn: format!("{turn}{suffix}"),
                        line,
                        files,
                        steer,
                    });
                }
            }
            (Job::Place(outgoing), Ran::Placed(placed)) => self.is_placed(outgoing, placed),
            (
                Job::Open {
                    next,
                    said,
                    outgoing,
                },
                Ran::Read(read),
            ) => self.is_read(next, said, outgoing, read)?,
            // Each comes to its own.
            (Job::Place(_) | Job::Open { .. }, _) => {}
        }
        Ok(())
    }

    /// Show what `/name` came to, and send what it asked to send.
    fn command_ended(&mut self, line: String, name: &str, ran: Ran) {
        let opened = self.shared.take_switch();
        match ran {
            Ran::Finished {
                failure,
                saw,
                warned,
            } => {
                let mut app = self.shared.app();
                app.compaction_abandoned();
                let failed = failure.is_some() || warned;
                if let Some(said) = failure {
                    self.fell = opened.is_none().then(|| said.clone());
                    app.command_failed(said.problem, said.hint);
                    // A command that failed has sent nothing, whatever it asked for first.
                    self.shared.take_submitted();
                }
                if failed {
                    // The command's own, to go with the lines to the session it opened.
                    app.by_command(|app| app.give_back_after(Work::Command, Ending::Failed));
                } else if !saw.waits_for_an_answer() {
                    let ending = match saw.did_its_work() {
                        true => Ending::Done,
                        false => Ending::Unsaid,
                    };
                    app.ended(Work::Command, ending);
                }
            }
            _ => self.cancelled(name, opened.is_some()),
        }
        self.refresh_after_command();
        // What the command asked to send goes to the session that is shown after it, the way
        // a typed line would.
        let turns = self.shared.take_submitted();
        let outgoing = (!turns.is_empty()).then(|| {
            self.shared.app().waiting.sends_a_turn();
            Outgoing::Turns { turns, line }
        });
        if let Some(next) = opened {
            return self.open(next, None, outgoing);
        }
        self.refresh_permissions();
        // A `/reload` can change what the sandbox protects, and a mention is kept from what
        // it protects.
        self.shared.app().protected = protected(&**self.session);
        if let Some(outgoing) = outgoing {
            self.send_placed(outgoing);
        }
    }

    /// Say that `/name` was cancelled. A session it had opened is shown: it is stored, and
    /// may hold a new worktree that closing it would leave behind with nothing pointing at
    /// it.
    fn cancelled(&self, name: &str, opened: bool) {
        let mut app = self.shared.app();
        if !app.compaction_cancelled(Compactor::Command) {
            let outcome = match () {
                () if opened => "the session it had opened is shown",
                // It said what it did and was waiting on something after that.
                () if app.said_something() => "what it had already said stands",
                () => "nothing was changed",
            };
            app.by_command(|app| app.feedback(format!("/{name} was cancelled; {outcome}")));
        }
        app.by_command(|app| app.give_back_after(Work::Command, Ending::Cancelled));
    }

    /// Ask the session what a command can have changed.
    ///
    /// A command can be the thing that changed the model, and the session is asked
    /// rather than the log: a switch made before the first turn commits no
    /// `model.changed`, and the row and `/model` must not disagree with the model
    /// the next turn will ask. A handle that cannot say leaves what is shown alone.
    ///
    /// It can also have loaded the plugins again, and the lines behind it are read with the
    /// commands that there are now.
    fn refresh_after_command(&mut self) {
        self.refresh_contributed();
        let model = asked(&**self.session, None);
        if !model.is_empty() {
            self.shared.app().model = model;
        }
        refresh_reasoning(&self.shared, &**self.session);
        refresh_branch(&self.shared, &**self.session);
    }

    /// The turns the skills of `line` gave, or nothing to send when they gave none.
    fn skills_ended(&self, line: &str, ran: Ran) -> Option<Vec<String>> {
        let failure = match ran {
            Ran::Loaded(Ok(turns)) => {
                // What waits for the skills waits for the turn from here on.
                self.shared.app().waiting.sends_a_turn();
                return Some(turns);
            }
            Ran::Loaded(Err(failure)) => Some(failure),
            Ran::Finished { failure, .. } => failure,
            _ => None,
        };
        let mut app = self.shared.app();
        if let Some(said) = failure {
            app.command_failed(said.problem, said.hint);
        }
        app.discard_mention_notes(line);
        app.give_back_because(None, ERROR_ABOVE);
        None
    }

    /// Wait for a command that is still at work, once the terminal is the person's again,
    /// and answer with why it failed when it did: there is no screen left to say it on.
    ///
    /// One that can be cancelled is, and one that has not begun does not.
    pub(super) async fn see_command_out(
        &mut self,
        again: &mut Option<SignalWatcher>,
        unclosed: &mut Vec<Error>,
    ) -> Option<Refused> {
        let running = self.running.as_mut()?;
        running.stop();
        let what = running.label();
        let ran = see_out(&lowered(&what), again, async {
            while running.ran.is_none() {
                match self.monitor.calls.next().await?.came {
                    Came::Ran(ran) => running.ran = Some(ran),
                    Came::Closed(Err(error)) => unclosed.push(error),
                    _ => {}
                }
            }
            running.ran.take()
        })
        .await;
        let running = self.running.take()?;
        if let Some(Outgoing::Prompt { line, .. }) = running.outgoing() {
            self.shared.app().recall(line);
        }
        // A session that nobody will see is closed with the rest.
        match running.job {
            Job::Open { next, .. } => self.shared.keep_unshown(next),
            Job::Place(_) => {
                if let Some(Ran::Placed(Ok(Placed::Moved { opened, .. }))) = &ran {
                    self.shared.keep_unshown(Arc::clone(&opened.session));
                }
            }
            Job::Command { .. } | Job::Skills { .. } => {}
        }
        match ran {
            Some(Ran::Finished { failure, .. }) => failure,
            Some(Ran::Loaded(loaded)) => loaded.err(),
            _ => None,
        }
    }
}

/// `label` as it goes into the middle of a sentence.
fn lowered(label: &str) -> String {
    let mut rest = label.chars();
    let first = rest.next().into_iter().flat_map(char::to_lowercase);
    first.chain(rest).collect()
}

impl Job {
    fn command(line: String, name: String, cancellable: bool) -> Self {
        Self::Command {
            line,
            name,
            cancellable,
        }
    }
}

/// What `stopped` waits to be told, and nothing when nobody is left to tell it.
async fn told(stopped: oneshot::Receiver<()>) {
    if stopped.await.is_err() {
        pending::<()>().await;
    }
}

/// `stopped`, once no session is being opened: the manager may be creating a worktree on
/// another thread, which would go on with nothing pointing at what it makes.
///
/// The opening is part of what this is raced with, so its end is looked at again.
async fn unless_opening(shared: &Shared, mut stopped: Pin<&mut impl Future<Output = ()>>) {
    poll_fn(|cx| match shared.opening() {
        true => Poll::Pending,
        false => stopped.as_mut().poll(cx),
    })
    .await;
}

/// `running` until it finishes or `cancel` does, whichever is first: the loser is
/// dropped where it stands, so a command that is cancelled stops at its `await` and
/// lets go of whatever it held.
async fn race<T>(running: impl Future<Output = T>, cancel: impl Future<Output = ()>) -> Option<T> {
    tokio::select! {
        biased;
        out = running => Some(out),
        () = cancel => None,
    }
}

/// Put a `/name` line where a typed line goes, unless its command keeps it off the
/// screen. Either way it is there to recall.
fn echo(shared: &Shared, line: &str) {
    let (name, args) = route(line);
    // A line that names no command is shown, so the refusal under it has
    // something to refer to, and so is one that asks for a help page.
    let shown = shared.find(&name).is_none_or(|command| command.echoed())
        || commands::help_path(&shared.slash_docs(), &name, args).is_some();
    let mut app = shared.app();
    if shown {
        app.slashed(line);
    } else {
        app.recall(line);
    }
    let row = shown.then(|| app.blocks.len() - 1);
    app.begin_command(row);
}

/// Load each skill named mid-prompt and give back the turns its command sent.
///
/// One that cannot be loaded sends nothing: what an earlier skill loaded is
/// dropped with it, rather than sending half a prompt under a line that failed.
async fn skills_loaded(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    skills: &[String],
) -> std::result::Result<Vec<String>, Refused> {
    let mut turns = Vec::new();
    for name in skills {
        let Some(command) = shared.find(name) else {
            return Err(Refused {
                problem: format!("there is no /{name}"),
                hint: "/help lists what this build has".to_owned(),
            });
        };
        let failure = caught(name, command.run("", shared, Arc::clone(session))).await;
        let submitted = shared.take_submitted();
        if let Some(failure) = failure {
            return Err(failure);
        }
        if submitted.is_empty() {
            return Err(Refused {
                problem: format!("/{name} loaded but sent nothing to answer"),
                hint: "check the skill sends a turn when loaded, or type the prompt yourself"
                    .to_owned(),
            });
        }
        turns.extend(submitted);
    }
    if turns.is_empty() {
        return Err(Refused {
            problem: "the skills loaded sent nothing to answer".to_owned(),
            hint: "check the skills send a turn when loaded, or type the prompt yourself"
                .to_owned(),
        });
    }
    Ok(turns)
}

/// A command a plugin supplied, run with a panic caught rather than unwound.
///
/// What it said is answered as the failure it is, so the transcript carries it and the
/// surface carries on. The next frame takes the terminal back from the hook that gave it
/// away.
async fn caught(name: &str, ran: impl Future<Output = Result<()>>) -> Option<Refused> {
    match std::panic::AssertUnwindSafe(ran).catch_unwind().await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(Refused {
            problem: error.to_string(),
            hint: crate::error_hint::hint(&error, "reload the plugin or try the command again"),
        }),
        Err(payload) => Some(Refused {
            problem: format!("/{name} panicked: {}", panicked(&*payload)),
            hint: crate::error_hint::panic_hint(name),
        }),
    }
}

/// A command that failed, with the specific next step for its cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(super) problem: String,
    pub(super) hint: String,
}

#[cfg(test)]
mod tests;
