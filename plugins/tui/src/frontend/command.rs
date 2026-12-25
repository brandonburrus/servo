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
use servo_agent_sdk::{Error, EventStream, FrontendServices, Result, SessionHandle};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::{
    Attended, CLOSING, InlineSkillTurn, NOTICE, asked, panicked, protected, refresh_branch,
    refresh_reasoning, route, send_command_turns, send_inline_skill_turn, switch,
};
use crate::app::{Compactor, ERROR_ABOVE};
use crate::calls::{Came, Kind};
use crate::commands;
use crate::held::{Ending, Work};
use crate::mention::Mentioned;
use crate::opening::see_out;
use crate::seen::{self, Seen};
use crate::surface::Shared;

/// The command that is at work.
pub(super) struct Running {
    job: Job,
    since: Instant,
    /// Tells it to stop: the person cancelled it, or left.
    stop: Option<oneshot::Sender<()>>,
    /// What it came to, once it has.
    pub(super) ran: Option<Ran>,
}

/// What was asked for, and what the loop has to know of it at the end.
enum Job {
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
}

impl Ran {
    fn refused(failure: Refused) -> Self {
        Self::Finished {
            failure: Some(failure),
            saw: Seen::default(),
            warned: false,
        }
    }
}

impl Running {
    /// What it is, for a person.
    pub(super) fn label(&self) -> String {
        match &self.job {
            Job::Command { name, .. } => format!("/{name}"),
            Job::Skills { names, .. } => names.clone(),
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
            self.under_way(Job::command(line, name, false), None);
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
        self.under_way(Job::command(line, name.clone(), cancellable), Some(stop));
        self.on_a_thread(move |shared, session| async move {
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
        self.under_way(job, None);
        self.on_a_thread(|shared, session| async move {
            Ran::Loaded(skills_loaded(&shared, &session, &skills).await)
        });
    }

    fn under_way(&mut self, job: Job, stop: Option<oneshot::Sender<()>>) {
        let mut app = self.shared.app();
        app.running = true;
        app.cancellable = matches!(
            job,
            Job::Command {
                cancellable: true,
                ..
            }
        );
        drop(app);
        self.running = Some(Running {
            job,
            since: Instant::now(),
            stop,
            ran: None,
        });
    }

    /// Do `work` on a thread of its own.
    fn on_a_thread<F>(
        &mut self,
        work: impl FnOnce(Arc<Shared>, Arc<dyn SessionHandle>) -> F + Send + 'static,
    ) where
        F: Future<Output = Ran>,
    {
        let shared = Arc::clone(&self.shared);
        self.call(Kind::Command, |session| {
            let ran = tokio::task::spawn_blocking(move || {
                Handle::current().block_on(work(shared, session))
            });
            async {
                // What a command does is caught where it is called. This is for what it
                // is asked before and after.
                let ran = ran.await.unwrap_or_else(|died| {
                    Ran::refused(Refused {
                        problem: format!("the command did not finish: {died}"),
                        hint: "reload the plugin or try the command again".to_owned(),
                    })
                });
                Came::Ran(ran)
            }
        });
    }

    /// Stop the command, which the person cancelled.
    pub(super) fn cancel(&mut self) {
        if let Some(running) = &mut self.running {
            running.stop();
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
            Some(running) => Some(format!("Running {}", running.label())),
            None => closing
                .is_some_and(|since| since.elapsed() >= NOTICE && !app.status.busy())
                .then(|| CLOSING.to_owned()),
        };
        let changed = app.activity != label;
        app.activity = label;
        changed
    }

    /// Act on what a command came to, once it has ended.
    pub(super) async fn finish(&mut self) -> Result<()> {
        // Whoever leaves takes in what is left, and shows nothing any more.
        if self.shared.app().quit || self.signals.shutdown_requested() {
            return Ok(());
        }
        let Some(running) = self.running.take_if(|running| running.ran.is_some()) else {
            return Ok(());
        };
        let Some(ran) = running.ran else {
            return Ok(());
        };
        {
            let mut app = self.shared.app();
            app.running = false;
            app.cancellable = false;
            app.activity = None;
        }
        self.dirty = true;
        let ended = match running.job {
            Job::Command { line, name, .. } => self.command_ended(&line, &name, ran).await?,
            Job::Skills {
                line,
                suffix,
                files,
                steer,
                ..
            } => {
                let Some(turns) = self.skills_ended(&line, ran) else {
                    return Ok(());
                };
                let turn = format!("{}{suffix}", crate::app::inline_skill_turn(&turns, &line));
                let inline = InlineSkillTurn {
                    turn,
                    line: &line,
                    files,
                    steer,
                };
                send_inline_skill_turn(
                    &self.shared,
                    self.session,
                    &self.caps,
                    &mut self.monitor,
                    inline,
                )
                .await?
            }
        };
        if let Some(next) = ended {
            self.stream = next;
        }
        Ok(())
    }

    /// Show what `/name` came to, and send what it asked to send. Answers with the stream
    /// when that is another session's now.
    async fn command_ended(
        &mut self,
        line: &str,
        name: &str,
        ran: Ran,
    ) -> Result<Option<EventStream>> {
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
                    app.command_failed(said.problem, said.hint);
                    // A command that failed has sent nothing, whatever it asked for first.
                    self.shared.take_submitted();
                }
                if failed {
                    app.give_back_after(Work::Command, Ending::Failed);
                } else if !saw.waits_for_an_answer() {
                    let ending = match saw.did_its_work() {
                        true => Ending::Done,
                        false => Ending::Unsaid,
                    };
                    app.ended(Work::Command, ending);
                }
            }
            Ran::Stopped | Ran::Loaded(_) => self.cancelled(name, opened.is_some()),
        }
        self.refresh_after_command();
        let mut moved = None;
        if let Some(next) = opened {
            // The app is about to be replaced, so what the command said in it goes with
            // it unless it is taken off here and put up again in the new one.
            let said = self.shared.app().take_own();
            let shown = switch(
                &self.shared,
                &mut *self.session,
                next,
                said,
                &self.caps,
                &mut self.monitor,
            );
            moved = Some(shown.await?);
        } else {
            self.refresh_permissions();
        }
        // A `/reload` can change what the sandbox protects, and a
        // mention is kept from what it protects.
        self.shared.app().protected = protected(&**self.session);
        // What the command asked to send goes to the session
        // now on screen, the way a typed line would, placement
        // included: a skill submitted as the first thing typed
        // must settle where the session belongs too, or the
        // next typed prompt would ask again and could move the
        // session out from under the turn just sent.
        let submitted = self.shared.take_submitted();
        let placed = send_command_turns(
            &self.shared,
            self.session,
            &self.caps,
            &mut self.monitor,
            submitted,
            line,
        );
        Ok(placed.await?.or(moved))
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
        app.give_back_after(Work::Command, Ending::Cancelled);
    }

    /// Ask the session what a command can have changed.
    ///
    /// A command can be the thing that changed the model, and the session is asked
    /// rather than the log: a switch made before the first turn commits no
    /// `model.changed`, and the row and `/model` must not disagree with the model
    /// the next turn will ask. A handle that cannot say leaves what is shown alone.
    fn refresh_after_command(&self) {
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
            Ran::Stopped => None,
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
        let what = format!("running {}", running.label());
        let ran = see_out(&what, again, async {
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
        match ran {
            Some(Ran::Finished { failure, .. }) => failure,
            Some(Ran::Loaded(loaded)) => loaded.err(),
            Some(Ran::Stopped) | None => None,
        }
    }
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
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(super) problem: String,
    pub(super) hint: String,
}

#[cfg(test)]
mod tests;
