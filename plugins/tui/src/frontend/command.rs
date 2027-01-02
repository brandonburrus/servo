//! Slash commands, at work beside the loop.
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
use servo_agent_plugin_sdk::{FrontendServices, Placed, Result, SessionHandle};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::attaching::{Named, READING};
use super::placing::{Next, OPENING, Outgoing, PLACING};
use super::{
    Attended, CLOSING, NOTICE, SETTLE, Unclosed, apply_presentation, asked, panicked,
    refresh_branch, refresh_reasoning, route,
};
use crate::app::{App, Block, Compactor};
use crate::calls::{Came, Kind};
use crate::commands;
use crate::held::{Ahead, Ending, Line, Work};
use crate::leaving::Parting;
use crate::mention::Mention;
use crate::opening::{Again, see_out};
use crate::seen::{self, Seen};
use crate::surface::{Filled, Shared};

/// The commands that have the session read its config again.
const READ_THE_CONFIG: [&str; 3] = ["reload", "config", "plugin"];

/// Names one job, so that what it comes to is not taken for what another did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct JobId(u64);

impl JobId {
    fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// The command that is at work, or what takes the place of one.
pub(super) struct Running {
    id: JobId,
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
        /// What it does, for a person.
        doing: String,
        cancellable: bool,
    },
    /// Reading the files that what is to be sent names at `mentions`. The person can take it
    /// back meanwhile.
    Attach {
        outgoing: Option<Outgoing>,
        mentions: Vec<Mention>,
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
    /// It was stopped, or told to before it had begun.
    Stopped,
    /// The files that a line names were read.
    Attached(Named),
    /// The manager said where the session belongs.
    Placed(Result<Placed>),
    /// The session that is shown next was read.
    Read(Result<Box<Next>>),
}

impl Ran {
    pub(super) fn died(why: String) -> Self {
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
            Job::Command { doing, .. } => doing.clone(),
            Job::Attach { mentions, .. } => match mentions.len() {
                0 => READING.to_owned(),
                1 => "Reading the file".to_owned(),
                files => format!("Reading {files} files"),
            },
            Job::Place(_) => PLACING.to_owned(),
            Job::Open { next, .. } => about("Opening", next.title(), OPENING),
        }
    }

    fn outgoing(&self) -> Option<&Outgoing> {
        match &self.job {
            Job::Attach { outgoing, .. } | Job::Place(outgoing) | Job::Open { outgoing, .. } => {
                outgoing.as_ref()
            }
            Job::Command { .. } => None,
        }
    }

    /// The work that starts once the session is where it belongs.
    pub(super) fn sends(&self) -> Option<Work> {
        self.outgoing().map(Outgoing::work)
    }

    /// What a line that is sent now has to wait for.
    pub(super) fn ahead(&self) -> Ahead {
        match (&self.job, self.sends()) {
            (Job::Command { .. }, _) => Ahead::Work(Work::Command),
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

    /// Take in what the job `id` came to, which is no other than this one's.
    pub(super) fn came_to(&mut self, id: JobId, ran: Ran) {
        if self.id == id {
            self.ran = Some(ran);
        }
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
    ///
    /// One goes on at a time, so a line that comes while another is at work waits for it.
    pub(super) fn run_slash(&mut self, line: String) {
        if let Some(running) = &self.running {
            let mut app = self.shared.app();
            app.waiting.bar(running.ahead());
            app.waiting.push(Line::plain(line));
            self.dirty = true;
            return;
        }
        echo(&self.shared, &line);
        self.run_named(line);
    }

    /// Show `what` in `/inspect`, over the screen that asked for it. The person typed no
    /// line for that, so none is shown or kept to recall.
    pub(super) fn run_inspect(&mut self, what: &str) {
        // The screens say so themselves.
        if self.running.is_some() {
            return;
        }
        self.shared.app().begin_command(None);
        self.run_named(format!("/inspect {what}"));
    }

    fn run_named(&mut self, line: String) {
        self.dirty = true;
        let (name, args) = route(&line);
        // Ahead of every case below, for it holds for each command there is.
        let docs = self.shared.slash_docs();
        if let Some(path) = commands::help_path(&docs, &name, args) {
            let page = commands::help_page(&docs, &path);
            let mut app = self.shared.app();
            app.said(&page);
            app.ended(Work::Command, Ending::Done);
            return;
        }
        // The agents of a session are its own, with or without the plugin that starts
        // them, so the screen that shows them does not wait on its command.
        if name == commands::AGENTS && args.is_empty() {
            let starts = crate::agents::start::offered(&self.shared);
            let mut app = self.shared.app();
            app.agents = Some(crate::agents::Screen::new(&app, starts));
            app.ended(Work::Command, Ending::Done);
            return;
        }
        if name == commands::DIFF
            && let Some(view) = crate::diff::view_named(args)
        {
            let app = &mut *self.shared.app();
            app.diff = Some(crate::diff::Screen::new(app, view));
            app.ended(Work::Command, Ending::Done);
            return;
        }
        if name == commands::COST && args.is_empty() {
            let mut app = self.shared.app();
            let names = app.names.clone();
            app.cost = Some(crate::cost::Screen::new(names));
            app.ended(Work::Command, Ending::Done);
            return;
        }
        if name == commands::USAGE
            && let Some(since) = crate::usage::since_named(args)
        {
            let session = &self.session;
            let project = super::choosing::works_in(&self.shared, &***session);
            let app = &mut *self.shared.app();
            let screen = crate::usage::Screen::new(app.names.clone(), session.title(), project);
            app.used = Some(match since {
                Some(day) => screen.since(day),
                None => screen,
            });
            app.ended(Work::Command, Ending::Done);
            return;
        }
        let searched = match args.trim().split_once(char::is_whitespace) {
            Some(("search", text)) => Some(text.trim()),
            None if args.trim() == "search" => Some(""),
            _ => None,
        };
        let lists = args.is_empty() || searched.is_some();
        if commands::SESSIONS.contains(&&*name) && lists && self.show_sessions() {
            if let (Some(text), Some(screen)) = (searched, &mut self.shared.app().sessions) {
                screen.search_for(text);
            }
            // What was sent behind it was meant for the session that is picked, and it cannot
            // go to the one that is still here.
            let mut app = self.shared.app();
            app.give_back_because(None, "no session has been picked yet");
            app.ended(Work::Command, Ending::Done);
            return;
        }
        let Some(command) = self.shared.find(&name) else {
            let mut app = self.shared.app();
            let hint = match crate::menu::meant(&app.candidates, &name) {
                Some(meant) => format!("did you mean /{meant}?"),
                None => "/help lists what this build has".to_owned(),
            };
            app.command_failed(format!("there is no /{name}"), hint);
            app.give_back_after(Work::Command, Ending::Failed);
            return;
        };
        let doing = command.activity().of(args);
        if commands::SESSIONS.contains(&&*name)
            && self.shared.library().is_some()
            && let Some(act) = commands::stored::Act::of(args)
        {
            self.begins(Job::command(line, name.clone(), doing, false), None);
            self.on_a_thread(Ran::died, move |shared, session| async move {
                let acting = seen::acting_on(Arc::clone(&session), act.run(&shared, session));
                let (failure, saw) = seen::watch(caught(&name, acting)).await;
                Ran::Finished {
                    failure,
                    saw,
                    warned: false,
                }
            });
            return;
        }
        if name == commands::DETACH {
            self.detach();
            return;
        }
        // The answer it gave last is the surface's, and in no other place.
        if name == commands::SIDE_QUESTION && args.is_empty() {
            let mut app = self.shared.app();
            if app.reopen() {
                app.ended(Work::Command, Ending::Done);
                return;
            }
        }
        let args = args.to_owned();
        // The screen is the surface's own, so the surface shows it: a command reaches the
        // terminal only through `FrontendServices`, which has none to open, and adding one
        // would put this surface's view in the plugin contract.
        if name == commands::KEYBINDS {
            self.begins(Job::command(line, name, doing, false), None);
            let shared = Arc::clone(&self.shared);
            self.runs(|_| async move {
                let ((), saw) = seen::watch(shared.keybinds(&args)).await;
                Ran::Finished {
                    failure: None,
                    saw,
                    warned: false,
                }
            });
            return;
        }
        // So is the help, which reads every command and runs none.
        if name == commands::HELP && args.is_empty() {
            self.begins(Job::command(line, name, doing, false), None);
            let shared = Arc::clone(&self.shared);
            self.runs(|session| async move {
                let shown = shared.help(|text| session.redact_text(text));
                let ((), saw) = seen::watch(shown).await;
                Ran::Finished {
                    failure: None,
                    saw,
                    warned: false,
                }
            });
            return;
        }
        // A command can want back what a session put away holds until it is closed: its log,
        // or the worktree it works in.
        let handoff = (name == commands::HANDOFF).then(|| {
            let keyed = self.shared.app().keyed(&line);
            (line.clone(), keyed)
        });
        let closed = (!commands::leaves(&line)).then(|| self.monitor.calls.all_closed());
        let cancellable = command.cancellable();
        let (stop, stopped) = oneshot::channel();
        self.begins(
            Job::command(line, name.clone(), doing, cancellable),
            Some(stop),
        );
        self.on_a_thread(Ran::died, move |shared, session| async move {
            let mut stopped = pin!(told(stopped));
            if let Some(closed) = closed
                && race(closed, stopped.as_mut()).await.is_none()
            {
                return Ran::Stopped;
            }
            shared.take_warned();
            let running = seen::watch(seen::acting_on(
                Arc::clone(&session),
                caught(&name, async {
                    match &handoff {
                        // Its screen is the surface's own, as that of the keybindings is.
                        Some((line, keyed)) => shared.hand_off(line, keyed, &session).await,
                        None => command.run(&args, &*shared, session).await,
                    }
                }),
            ));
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

    /// Leave the session running, or say why it cannot be.
    pub(super) fn detach(&mut self) {
        self.dirty = true;
        let goes_on = self.session.activity().surfaces.is_some();
        let mut app = self.shared.app();
        if goes_on {
            app.parts(Parting::Detached);
            return;
        }
        app.command_failed(
            "this session cannot be left running: it runs in this terminal and ends with it",
            "/quit ends and saves it, and servo session resume opens it again",
        );
        app.give_back_after(Work::Command, Ending::Failed);
    }

    /// Have `job` be the one that is at work, which nothing may be while it begins: whoever
    /// starts one looks first.
    pub(super) fn begins(&mut self, job: Job, stop: Option<oneshot::Sender<()>>) {
        debug_assert!(self.running.is_none(), "one job goes on at a time");
        let mut app = self.shared.app();
        app.running = true;
        app.placing = match &job {
            Job::Attach { outgoing, .. } | Job::Place(outgoing) | Job::Open { outgoing, .. } => {
                let outgoing = outgoing.as_ref();
                outgoing.filter(|it| it.comes_back()).map(Outgoing::typed)
            }
            Job::Command { .. } => None,
        };
        app.asking = match &job {
            Job::Command { line, .. } => Some(line.clone()),
            Job::Place(_) | Job::Open { .. } | Job::Attach { .. } => None,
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
        if let Job::Command { .. } = job {
            self.chosen = None;
        }
        self.jobs = self.jobs.next();
        self.running = Some(Running {
            id: self.jobs,
            job,
            since: Instant::now(),
            stop,
            ran: None,
        });
    }

    /// Do `work` for the job that has just begun.
    fn runs<F>(&mut self, work: impl FnOnce(Arc<dyn SessionHandle>) -> F)
    where
        F: Future<Output = Ran> + Send + 'static,
    {
        let id = self.jobs;
        self.call(Kind::Command, |session| {
            let ran = work(session);
            async move { Came::Ran(id, ran.await) }
        });
    }

    /// Do `work` for the job that has just begun, on a thread of its own. `died` is what it comes to when it panics.
    pub(super) fn on_a_thread<F>(
        &mut self,
        died: impl FnOnce(String) -> Ran + Send + 'static,
        work: impl FnOnce(Arc<Shared>, Arc<dyn SessionHandle>) -> F + Send + 'static,
    ) where
        F: Future<Output = Ran>,
    {
        let shared = Arc::clone(&self.shared);
        self.runs(|session| {
            let ran = tokio::task::spawn_blocking(move || {
                Handle::current().block_on(work(shared, session))
            });
            // What a command does is caught where it is called. This is for what it is
            // asked before and after, and for the rest.
            async { ran.await.unwrap_or_else(|error| died(error.to_string())) }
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
        let (Job::Attach { outgoing, .. } | Job::Place(outgoing) | Job::Open { outgoing, .. }) =
            &mut running.job
        else {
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
    pub(super) fn say_what_is_going_on(&mut self) -> bool {
        let closing = self.monitor.calls.closing();
        let mut app = self.shared.app();
        self.resolving = app.resolving().map(|said| match self.resolving.take() {
            Some((before, since)) if before == said => (said, since),
            _ => (said, Instant::now()),
        });
        let label = match &self.running {
            Some(running) if running.since.elapsed() < NOTICE => None,
            // It waits for that before it begins.
            Some(Running {
                job: Job::Command { .. },
                ..
            }) if closing.is_some() => {
                let title = closing.and_then(|(_, title)| title);
                Some(about("Closing", title, CLOSING))
            }
            Some(running) => Some(running.label()),
            None => closing
                .filter(|(since, _)| since.elapsed() >= NOTICE && !app.status.busy())
                .map(|(_, title)| about("Closing", title, CLOSING))
                .or_else(|| {
                    let (said, since) = self.resolving.as_ref()?;
                    (since.elapsed() >= NOTICE).then(|| said.clone())
                }),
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
            (Job::Attach { outgoing, mentions }, Ran::Attached(read)) => {
                self.is_attached(outgoing, &mentions, read);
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
            (Job::Attach { .. } | Job::Place(_) | Job::Open { .. }, _) => {}
        }
        Ok(())
    }

    /// Show what `/name` came to, and send what it asked to send.
    fn command_ended(&mut self, line: String, name: &str, ran: Ran) {
        let opened = self.shared.take_switch();
        let reread =
            READ_THE_CONFIG.contains(&name) && matches!(ran, Ran::Finished { failure: None, .. });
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
                    self.fell = opened.is_none().then(|| Fell::now(said.clone()));
                    app.command_failed(said.problem, said.hint);
                    // A command that failed has sent nothing, whatever it asked for first.
                    self.shared.take_submitted();
                    self.shared.take_submitted_line();
                    self.shared.take_dictate();
                    self.shared.take_fill();
                    self.shared.take_handed();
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
        // Before the first message there is no log, so no event says that the config was
        // read again.
        if reread {
            let mut app = self.shared.app();
            let workspace = app.workspace.clone();
            apply_presentation(&mut app, self.caps.surfaces.as_deref(), &workspace);
        }
        if self.shared.take_dictate() {
            self.dictate(false);
        }
        match self.shared.take_fill() {
            Some(Filled::Written(text)) => self.shared.app().fill(&text),
            Some(Filled::Pasted(text)) => {
                let mut app = self.shared.app();
                app.beneath_modal(|app| app.pastes_words(&text));
            }
            None => {}
        }
        // What the command asked to send goes to the session that is shown after it, the way
        // a typed line would.
        let turns = self.shared.take_submitted();
        let line = self.shared.take_submitted_line().unwrap_or(line);
        let outgoing = (!turns.is_empty()).then(|| {
            self.shared.app().waiting.sends_a_turn();
            Outgoing::Turns { turns, line }
        });
        let handed = self.shared.take_handed().filter(|_| opened.is_some());
        let outgoing = outgoing.or_else(|| handed.map(Outgoing::Prompt));
        if let Some(next) = opened {
            return self.open(next, None, outgoing);
        }
        self.refresh_permissions();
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

    /// Show the model, the effort, and the permission mode that were set in another
    /// terminal, which the log need not say before the next turn. Says whether one changed.
    pub(super) fn follow_settings(&self) -> bool {
        // Nothing sets them from elsewhere in a session that this process runs.
        if self.shared.app().surfaces.is_none() {
            return false;
        }
        // Not while one is being set here: the row moves on once that is answered.
        let report = match self.monitor.modes.try_lock() {
            Ok(_settled) => self.session.permissions().now_or_never(),
            Err(_) => None,
        };
        let (model, effort) = (
            asked(&**self.session, None),
            self.session.reasoning().effort,
        );
        let mut app = self.shared.app();
        let shown = |app: &App| {
            (
                app.model.clone(),
                app.effort.clone(),
                app.mode,
                app.project_mode,
            )
        };
        let before = shown(&app);
        if !model.is_empty() {
            app.model = model;
        }
        app.effort = effort;
        if let Some(Ok(report)) = report {
            app.permitted(&report);
        }
        shown(&app) != before
    }

    /// Wait for a command that is still at work, once the terminal is the person's again,
    /// and answer with why it failed when it did: there is no screen left to say it on.
    ///
    /// One that can be cancelled is, and one that has not begun does not.
    pub(super) async fn see_command_out(
        &mut self,
        again: &mut Again,
        unclosed: &mut Vec<Unclosed>,
    ) -> Option<Refused> {
        let running = self.running.as_mut()?;
        running.stop();
        let what = running.label();
        let ran = see_out(&lowered(&what), again, async {
            while running.ran.is_none() {
                let landed = self.monitor.calls.next().await?;
                match landed.came {
                    Came::Ran(id, ran) => running.came_to(id, ran),
                    Came::Closed(Err(error)) => unclosed.push((landed.session, error)),
                    _ => {}
                }
            }
            running.ran.take()
        })
        .await;
        let running = self.running.take()?;
        if let Some(outgoing) = running.outgoing()
            && let Some(words) = outgoing.unsaid()
        {
            self.shared.app().recall(words);
        }
        // A session that nobody will see is closed with the rest.
        match running.job {
            Job::Open { next, .. } => self.shared.keep_unshown(next),
            Job::Place(_) => {
                if let Some(Ran::Placed(Ok(Placed::Moved { opened, .. }))) = &ran {
                    self.shared.keep_unshown(Arc::clone(&opened.session));
                }
            }
            Job::Command { .. } | Job::Attach { .. } => {}
        }
        match ran {
            Some(Ran::Finished { failure, .. }) => failure,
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
    pub(super) fn command(line: String, name: String, doing: String, cancellable: bool) -> Self {
        Self::Command {
            line,
            name,
            doing,
            cancellable,
        }
    }
}

/// What is done to the session called `title`, or `unnamed` while it has no title.
fn about(does: &str, title: Option<String>, unnamed: &str) -> String {
    let title = title.map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "));
    let named = title.filter(|title| !title.is_empty());
    named.map_or_else(|| unnamed.to_owned(), |title| format!("{does} {title}"))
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

/// Keep a `/name` line to recall, and to be shown where a typed line goes as soon as its
/// command says something, unless the command keeps it off the screen.
fn echo(shared: &Shared, line: &str) {
    let (name, args) = route(line);
    // A line that names no command is shown, so the refusal under it has
    // something to refer to, and so is one that asks for a help page.
    let shown = shared.find(&name).is_none_or(|command| command.echoed())
        || commands::help_path(&shared.slash_docs(), &name, args).is_some();
    let mut app = shared.app();
    app.recall(line);
    app.begin_command(shown.then(|| line.to_owned()));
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

/// Why a command failed, for as long as the session can have gone with it.
pub(super) struct Fell {
    pub(super) refused: Refused,
    at: Instant,
}

impl Fell {
    pub(super) fn now(refused: Refused) -> Self {
        Self {
            refused,
            at: Instant::now(),
        }
    }

    /// Whether a session that ends now can have been ended by that command. One in another
    /// process says so a moment after.
    pub(super) fn explains_an_end(&self) -> bool {
        self.at.elapsed() < SETTLE
    }
}

#[cfg(test)]
mod tests;
