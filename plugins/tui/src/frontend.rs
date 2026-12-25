//! The interactive surface: a session, a transcript, and a prompt.
//!
//! The loop is one `select` over three things that can happen — the session wrote
//! an event, a key was pressed, time passed — and one draw after each. Drawing on a
//! timer rather than on every delta is what keeps a fast reply from spending the
//! turn redrawing: the deltas fold in as they arrive, and the screen catches up at
//! the next tick or at the next keystroke.
//!
//! A line that opens with `/` does not reach the session. It names a slash command
//! the build registered, which runs here and talks to the person instead: what it
//! says is a block in the transcript, and none of it is logged.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use servo_agent_sdk::palette::Palette;
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, EventStream, Frontend, FrontendHost, FrontendServices,
    FrontendStart, OpenOptions, Opened, Placed, PromptAdornment, Result, ResumeOpts,
    SessionControl, SessionHandle, SessionSurfaces, Sessions, SlashCommandEntry, StartupQuestion,
    StatusContribution, StreamItem, TurnOutcome, Warning,
};
use servo_agent_sdk::{EventPayload, SessionId, TurnId, TurnReason};

use crate::app::{Action, App, Block, Compactor, NoteKind};
use crate::commands;
use crate::editor::Edited;
use crate::history::{self, History};
use crate::keymap::Keymap;
use crate::keymap_file;
use crate::leaving::{Going, Leaving};
use crate::notice;
use crate::offers::Offers;
use crate::surface::{Shared, Signals, Tty, terminal_error, tty};
use crate::terminal::Screen;
use crate::trace;

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
///
/// 33 ms rather than 60 ms so the oldest undrawn delta waits at most about one
/// tick, plus the frame, against the 50 ms p95 target. Marks and spinner wedges
/// turn every fourth tick so the motion on screen still reads at about the same
/// pace as before.
pub(crate) const TICK: Duration = Duration::from_millis(33);

/// How long a command or a switch runs before the surface says it is busy: long
/// enough that one which answers at once does not flash a row.
const NOTICE: Duration = Duration::from_millis(200);

/// How long the events of a finished turn are still collected before the outcome
/// settles what the turn did. The stream can answer that nothing is ready while
/// events are still queued, so a drain that stops at the first quiet read would
/// leave the turn's last events behind the outcome.
const SETTLE: Duration = Duration::from_secs(2);

/// How long a read waits for the next event of a finished turn. The turn is over,
/// so this is not a wait for work: it is how long the queue is given to be read.
const QUIET: Duration = Duration::from_millis(250);

/// The terminal frontend.
#[derive(Default)]
pub(crate) struct Interactive {
    /// The commands the build registered, set once before the surface runs.
    commands: OnceLock<Vec<Arc<SlashCommandEntry>>>,
    adornments: OnceLock<Vec<Arc<dyn PromptAdornment>>>,
    /// The build's live statuses, set once before the surface runs.
    statuses: OnceLock<Vec<Arc<dyn StatusContribution>>>,
}

impl fmt::Debug for Interactive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interactive")
            .field("commands", &self.commands.get().map(Vec::len))
            .field("adornments", &self.adornments.get().map(Vec::len))
            .field("statuses", &self.statuses.get().map(Vec::len))
            .finish()
    }
}

#[async_trait]
impl Frontend for Interactive {
    fn id(&self) -> &str {
        "tui"
    }

    fn install(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        // Once, before `run`: a command set that arrived mid-session would be a
        // second build of the registry, which is a bug in whoever installed it.
        let _ = self.commands.set(commands);
    }

    fn install_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        let _ = self.adornments.set(adornments);
    }

    fn install_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        let _ = self.statuses.set(statuses);
    }

    async fn run(&self, host: FrontendHost, mut start: FrontendStart) -> Result<u8> {
        let caps = Capabilities::of(&host);
        // Build the syntax set off the UI task while the session opens, so the
        // first fenced block in a reply does not pay for it on a frame's path.
        let _warming = tokio::task::spawn_blocking(crate::markdown::warm_syntaxes);
        // Read before anything is drawn: the startup question is answered with these
        // keys too. What is wrong with the file is said once the surface is up.
        let (keymap, key_warnings) = keymap_file::load(history::home().as_deref());
        let keymap = Arc::new(keymap);
        let mut refreshed = None;
        let mut refreshed_adornments = None;
        let mut refreshed_statuses = None;
        let mut startup_warnings = Vec::new();
        let signals = Signals::install();
        let mut kept_terminal = None;
        let control = caps.control.clone();
        if let Some(question) = control
            .as_deref()
            .and_then(SessionControl::startup_question)
        {
            let Some((accept, kept)) = self
                .startup(
                    host.clone(),
                    &start,
                    question,
                    &keymap,
                    Arc::clone(&signals),
                )
                .await?
            else {
                return Ok(3);
            };
            kept_terminal = Some(kept);
            let answer = control
                .as_deref()
                .expect("the question came from a control")
                .answer_startup(accept)
                .await?;
            if signals.shutdown_requested() {
                return Ok(3);
            }
            if !answer.proceed {
                return Ok(0);
            }
            startup_warnings.extend(answer.warnings);
            if let Some(presentation) = answer.presentation {
                start.presentation = presentation;
            }
            refreshed = answer.commands;
            refreshed_adornments = answer.prompt_adornments;
            refreshed_statuses = answer.statuses;
        }
        let commands =
            refreshed.unwrap_or_else(|| self.commands.get().cloned().unwrap_or_default());
        let prompt_adornments = refreshed_adornments
            .or_else(|| self.adornments.get().cloned())
            .unwrap_or_default();
        let statuses =
            refreshed_statuses.unwrap_or_else(|| self.statuses.get().cloned().unwrap_or_default());
        let here = here()?;
        let Opened {
            session: opened,
            mut warnings,
            notes,
            ..
        } = open(&*caps.sessions, &start, &here).await?;
        // Waiting here lets the warm-up overlap the session open without ever
        // leaving the first fenced block to build the set on a frame's path.
        let _ = _warming.await;
        warnings.extend(startup_warnings);
        warnings.extend(key_warnings);
        // A failure once the session is open still gives it back: the manager
        // holds the closer, so a session returned without one keeps its teardown,
        // and whatever runs at the end of a session, from happening.
        let mut kept = opened;
        match self
            .attend(
                host,
                start,
                warnings,
                notes,
                &mut kept,
                Handoff {
                    commands,
                    prompt_adornments,
                    statuses,
                    terminal: kept_terminal,
                    keymap,
                },
                signals,
            )
            .await
        {
            Ok(code) => Ok(code),
            Err(error) => {
                // The session that failed is the one being shown, which a `/new` or
                // `/resume` may have replaced since this began. Keeping the handle
                // rather than the session it first named is what closes the right
                // one, and the one a switch closed stays closed.
                let _ = caps.sessions.close(kept, EndReason::Error).await;
                Err(error)
            }
        }
    }
}

/// The capabilities a surface reads from its host, taken once per run.
#[derive(Clone)]
struct Capabilities {
    sessions: Arc<dyn Sessions>,
    control: Option<Arc<dyn SessionControl>>,
    surfaces: Option<Arc<dyn SessionSurfaces>>,
}

impl Capabilities {
    fn of(host: &FrontendHost) -> Self {
        Self {
            sessions: host.sessions(),
            control: host.control(),
            surfaces: host.surfaces(),
        }
    }
}

/// A screen and terminal already taken by the startup question, with the stream of
/// keys that was reading them (see `Shared::into_terminal` for why it is kept).
struct KeptTerminal {
    screen: Screen,
    terminal: Tty,
    keys: Option<crossterm::event::EventStream>,
}

/// What the startup question leaves for the session surface.
struct Handoff {
    commands: Vec<Arc<SlashCommandEntry>>,
    prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    terminal: Option<KeptTerminal>,
    keymap: Arc<Keymap>,
}

/// Prefer what the opened session's host reports over the bootstrap handoff,
/// keeping the handoff for a host that cannot say.
fn adopt(
    handoff: Handoff,
    surfaces: Option<&dyn SessionSurfaces>,
    session: &Arc<dyn SessionHandle>,
) -> Handoff {
    let Some(surfaces) = surfaces else {
        return handoff;
    };
    let Handoff {
        commands,
        prompt_adornments,
        statuses,
        terminal,
        keymap,
    } = handoff;
    Handoff {
        commands: surfaces.slash_commands(session).unwrap_or(commands),
        prompt_adornments: surfaces
            .prompt_adornments(session)
            .unwrap_or(prompt_adornments),
        statuses: surfaces.statuses(session).unwrap_or(statuses),
        terminal,
        keymap,
    }
}

impl Interactive {
    /// Ask the manager's startup question in the prompt slot, before a session
    /// is opened. `true` takes the first choice; Esc and Ctrl-C decline.
    async fn startup(
        &self,
        host: FrontendHost,
        start: &FrontendStart,
        question: StartupQuestion,
        keymap: &Arc<Keymap>,
        signals: Arc<Signals>,
    ) -> Result<Option<(bool, KeptTerminal)>> {
        trace::install();
        let screen = Screen::enter().map_err(terminal_error)?;
        let terminal = tty().map_err(terminal_error)?;
        let mut app = App::new(start.model.clone().unwrap_or_default(), History::load());
        app.keymap = Arc::clone(keymap);
        app.set_theme(start.theme.clone());
        app.asking(question);
        let shared = Shared::new(
            app,
            screen,
            terminal,
            None,
            Vec::new(),
            Vec::new(),
            host,
            Arc::clone(&signals),
        );
        shared.set_statuses(self.statuses.get().cloned().unwrap_or_default());
        let Some(accept) = shared.startup().await? else {
            return Ok(None);
        };
        let (screen, terminal, keys) = shared.into_terminal();
        Ok(Some((
            accept,
            KeptTerminal {
                screen,
                terminal,
                keys,
            },
        )))
    }

    /// Draw, fold, and answer keys until the surface quits.
    #[allow(clippy::too_many_arguments)]
    async fn attend(
        &self,
        host: FrontendHost,
        start: FrontendStart,
        warnings: Vec<Warning>,
        notes: Vec<String>,
        session: &mut Arc<dyn SessionHandle>,
        handoff: Handoff,
        signals: Arc<Signals>,
    ) -> Result<u8> {
        let caps = Capabilities::of(&host);
        // The bootstrap handoff was built before the session opened; the opened
        // session's own plugins are what its first frame must show.
        let handoff = adopt(handoff, caps.surfaces.as_deref(), session);

        let model = asked(&**session, start.model.as_deref());

        // The view is rebuilt from the committed events, because the transcript
        // says what was said but not how each command ended or where its output
        // went. The replay `subscribe(Some(0))` starts with is already in hand, so
        // it is drained before the first frame; what follows arrives live.
        let mut stream = session.subscribe(Some(0)).await?;
        let mut app = App::new(model, History::load());
        app.keymap = Arc::clone(&handoff.keymap);
        app.set_theme(start.theme.clone());
        let folded = Instant::now();
        app.replay(drain(&mut stream), &warnings);
        if !notes.is_empty() {
            app.feedback(notes.join("\n"));
        }
        // The replayed log says where the session runs, which a resume of
        // another project's session needs: the title belongs to the session,
        // not to the directory `servo` was typed in.
        match app.canonical.session().map(|info| info.cwd.clone()) {
            Some(cwd) => app.opened(&cwd),
            None => app.rooted(),
        }
        app.protected = protected(&**session);
        app.commands = start.presentation.commands;
        app.transcript = start.presentation.transcript;
        app.submit_while_running = start.presentation.submit_while_running;
        app.effort = session.reasoning().effort;
        if let Ok(report) = session.permissions().await {
            app.permitted(&report);
        }
        let (jobs, agents) = beside(&**session);
        app.set_background_jobs(jobs);
        app.set_live_agents(agents);
        // A task the command line named is the session's first turn, sent the way a
        // typed prompt is, so the surface opens on a turn already running rather than
        // on an empty transcript nobody asked it to wait for. It is sent before the
        // terminal is taken so the model starts working while it is being set up.
        let mut monitor = Monitor::default();
        if let Some(task) = start.task.as_deref() {
            // Sent without asking where the session belongs, so it is placed: a
            // session that has run a turn must not be moved to a worktree after it.
            app.placed = true;
            app.sent(task.to_owned());
            monitor.send(session, task.to_owned(), task)?;
        }

        trace::install();
        let (screen, terminal, keys) = match handoff.terminal {
            Some(kept) => (kept.screen, kept.terminal, kept.keys),
            None => {
                let screen = Screen::enter().map_err(terminal_error)?;
                let terminal = tty().map_err(terminal_error)?;
                (screen, terminal, None)
            }
        };
        let shared = Shared::new(
            app,
            screen,
            terminal,
            keys,
            handoff.commands,
            handoff.prompt_adornments,
            host,
            Arc::clone(&signals),
        );
        shared.set_statuses(handoff.statuses);
        // The replay was folded before the surface existed, so the first frame
        // says how long that batch waited for a terminal to draw it in.
        shared.folded_at(folded);

        let mut attended = Attended {
            shared,
            session,
            caps,
            signals,
            stream,
            monitor,
            reply: Reply::default(),
            agents: crate::agents::Watch::default(),
            offers: Offers::default(),
            dirty: true,
            arrived: false,
            resized: false,
            saving: permission::Saving::default(),
        };
        // A failure from here on is a failure of a surface that is up, not of the
        // start: the session is open and has a log, so this is held until the
        // session is closed and its id printed rather than returned as a session
        // that never began, which would drop the only pointer to what the run kept.
        let failure = attended.run(start.prompt).await.err();
        attended.leave(failure).await
    }
}

/// The surface while it is up: what the loop holds between one event and the next.
struct Attended<'a> {
    shared: Shared,
    session: &'a mut Arc<dyn SessionHandle>,
    caps: Capabilities,
    signals: Arc<Signals>,
    stream: EventStream,
    /// Watching the session go idle is what lets the surface leave a turn whose
    /// finish event it will never see: a log write that fails once is latched,
    /// and the actor stays silent about the turn it could not record. The probe
    /// is polled rather than awaited so the fold keeps draining while a turn runs.
    monitor: Monitor,
    /// The answer a floated box is waiting on, polled by the loop rather than
    /// inside the command that floated it: that command is awaited by the loop,
    /// so the session's events would not be read for as long as the answer took.
    reply: Reply,
    /// What the open `/agents` screen is waiting on, polled here for the same reason.
    agents: crate::agents::Watch,
    /// What the command on the line is being asked about its arguments.
    offers: Offers,
    dirty: bool,
    /// Whether a folded event changed something the screen shows since the last
    /// frame. A burst of deltas folds without drawing; the next tick puts one
    /// frame up for the whole burst.
    arrived: bool,
    /// A resize is another thing that arrives in bursts, one report per step of
    /// a window drag. Deferring it to the same tick coalesces the burst into one
    /// layout instead of laying the whole transcript out per step.
    resized: bool,
    /// The "always" answers being written to config, each on a task of its own.
    saving: permission::Saving,
}

impl Attended<'_> {
    /// Submit `prompt` as a typed line, then draw and answer whatever comes next
    /// until the surface is left.
    async fn run(&mut self, prompt: Option<String>) -> Result<()> {
        if let Some(line) = prompt {
            // Drawn first: the line may ask something, or take a while to place.
            self.shared.draw()?;
            let action = self.shared.app().typed(&line);
            self.act(action).await?;
        }
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            self.answer_leaving().await;
            if self.dirty {
                // Taking the terminal back from a hook that panicked belongs to
                // the draw rather than to the loop: a command prints and asks on
                // its own, and those frames would otherwise land on the shell's
                // screen in cooked mode.
                self.shared.draw()?;
                self.dirty = false;
                self.resized = false;
            }
            if self.shared.app().quit {
                break;
            }
            self.follow_turn().await;
            self.reply.follow(&self.shared);
            self.agents.follow(&self.shared.app(), self.session);
            self.follow_offers();
            tokio::select! {
                // Folded without a draw: a burst of deltas is one redraw on the
                // next tick, not one redraw each.
                item = self.stream.next() => match item {
                    Some(item) => self.fold(item).await,
                    None => break,
                },
                event = self.shared.next_key() => match event {
                    Some(Input::Key(key)) => {
                        let action = pressed(&self.shared, key);
                        self.act(action).await?;
                    }
                    Some(Input::Paste(text)) => {
                        self.shared.app().paste(&text);
                        self.dirty = true;
                    }
                    // The wheel moves the transcript, and only that: a click
                    // is not a thing this surface has a target for, so it
                    // asks for no frame.
                    Some(Input::Mouse(mouse)) => {
                        if self.shared.app().wheel(&mouse) {
                            self.dirty = true;
                        }
                    }
                    // A different size is a different transcript: the terminal
                    // keeps nothing and the next draw lays it out again. The
                    // tick schedules that draw so a drag's resize reports
                    // become one frame.
                    Some(Input::Resize(_, _)) => self.resized = true,
                    // The stream is over: there is no key left to route, and a
                    // redraw on a stream that stays ready would spin.
                    None => break,
                    // Focus changes and other terminal-only reports are
                    // dropped by the surface; they draw nothing.
                    Some(_) => {}
                },
                // The answer to a box a command floated. The turn behind it is
                // still being read and drawn by the arms around this one.
                landed = self.reply.landed(), if self.reply.is_waiting() => {
                    self.shared.app().landed(landed);
                    self.dirty = true;
                }
                offered = self.offers.landed(), if self.offers.is_waiting() => {
                    self.shared.app().offered = offered;
                    self.dirty = true;
                }
                Some(saved) = self.saving.join_next() => self.saved(saved),
                // A turn that could not start, heard here because waiting for it
                // where it was sent would hold the frame and the keys for as long
                // as an OS keychain prompt stays up.
                Some(sent) = self.monitor.sending.next() => {
                    if let Err(unsent) = sent {
                        unsent.report(&self.shared);
                        self.dirty = true;
                    }
                }
                news = self.agents.next() => {
                    self.arrived |= self.agents.heard(&mut self.shared.app(), news);
                }
                // A termination signal the process was sent rather than
                // typed: raw mode turns a typed Ctrl-C into a keypress. A
                // supervisor's or a `kill` stops the surface on the ordinary
                // path, so the turn is interrupted and closed and the
                // terminal is given back.
                _ = self.signals.shutdown() => {
                    self.shared.app().quit = true;
                    self.dirty = true;
                }
                _ = tick.tick() => self.tick(),
            }
        }
        Ok(())
    }

    /// Ask the command on the line what finishes its arguments.
    fn follow_offers(&mut self) {
        let typed = self
            .shared
            .app()
            .completing()
            .map(|(name, args)| (name.to_owned(), args.to_owned()));
        let line = typed.as_ref().map(|(name, args)| (&**name, &**args));
        self.offers.follow(line, |name, args| {
            let command = self.shared.find(name)?;
            Some(crate::offers::ask(
                command,
                args.to_owned(),
                self.shared.reading(),
                Arc::clone(self.session),
            ))
        });
    }

    /// Fold one event in without drawing it.
    async fn fold(&mut self, item: servo_agent_sdk::StreamItem) {
        let refresh = touches_reasoning(&item);
        let mode = permission::touches_mode(&item);
        let changed = self.shared.fold(item);
        if refresh {
            refresh_reasoning(&self.shared, &**self.session);
        }
        if mode {
            permission::refresh(&self.shared, &**self.session).await;
        }
        self.arrived |= changed || refresh || mode;
    }

    /// Move the clocks, and draw when something on screen changed.
    fn tick(&mut self) {
        let background =
            refresh_background(&self.shared, &**self.session) | self.recount_before_leaving();
        let spinned = self.shared.app().spin();
        if self.arrived
            || background
            || spinned
            || self.resized
            || self.shared.plugin_adornments()
            || self.shared.plugin_status_changed()
        {
            self.arrived = false;
            self.resized = false;
            self.dirty = true;
        }
    }

    /// Watch the running turn, and take in how it ended.
    async fn follow_turn(&mut self) {
        // A command the person ran is busy and is no turn: the session has
        // no outcome to report for it, so watching for one would end the
        // run as a turn that could not be reported on.
        //
        // Asked under one lock: the mutex is not reentrant, so a second
        // `shared.app()` in the same condition would wait for the first.
        let turn_running = {
            let app = self.shared.app();
            app.status.busy() && !app.person_running()
        };
        if turn_running && self.monitor.watching.is_none() {
            self.monitor.watch(Arc::clone(self.session));
        }
        if self.monitor.watching.is_some() {
            match self.monitor.settled() {
                Some(Ok(outcome)) => {
                    // A turn whose closing event has already been folded is
                    // over: the surface saw it go idle, and draining for the
                    // quiet gap would hold the frame open for events it
                    // already has.
                    if self.shared.app().status.busy() {
                        absorb(&mut self.stream, &self.shared, Some(&outcome.turn_id)).await;
                    }
                    refresh_reasoning(&self.shared, &**self.session);
                    refresh_branch(&self.shared, &**self.session);
                    permission::refresh(&self.shared, &**self.session).await;
                    self.shared.app().finished(&outcome);
                    self.dirty = true;
                }
                Some(Err(_)) => {
                    // A turn the session cannot report an outcome for names no
                    // turn to stop at, so only what has already arrived is read.
                    absorb(&mut self.stream, &self.shared, None).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    refresh_branch(&self.shared, &**self.session);
                    permission::refresh(&self.shared, &**self.session).await;
                    self.shared.app().unreported();
                    self.dirty = true;
                }
                None => {}
            }
        }
        // A prompt a locked send left owed is stored on any pass that finds
        // the surface idle, not only the pass that saw a turn end: the flush
        // takes the lock without waiting, so a send that met another
        // session's write has to be tried again, and a command that ran
        // with no turn behind it has no turn ending to be tried on.
        if !self.shared.app().status.busy() {
            self.shared.app().history.flush();
        }
    }

    /// Do what a key asked for.
    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::None => self.dirty = true,
            Action::Send(line) => {
                if let Some(next) = deliver(
                    &self.shared,
                    &mut *self.session,
                    &self.caps,
                    &mut self.monitor,
                    line,
                )
                .await?
                {
                    self.stream = next;
                }
                self.dirty = true;
            }
            Action::Steer(line) => {
                // Booked after the answer rather than before it, as
                // a send is: the answer says which dock the line
                // waits in, because a turn that had already decided
                // its last reply cannot take it.
                let wire = self.shared.app().wire(&line);
                match self.session.steer(servo_agent_sdk::Input::new(wire)).await {
                    Ok(delivery) => {
                        self.shared.app().delivered(line, &delivery);
                        self.monitor.watch(Arc::clone(self.session));
                    }
                    Err(error) => failed(
                        &self.shared,
                        &error,
                        "retry the steer once the turn is running, or send the message after it finishes",
                    ),
                }
                self.dirty = true;
            }
            Action::Edit => self.edit_line().await,
            Action::Shell(command) => self.run_line(command).await?,
            Action::Slash(line) => self.run_slash(line).await?,
            Action::InlineSkills {
                line,
                skills,
                steer,
            } => self.send_skills(line, skills, steer).await?,
            Action::Interrupt => {
                if let Err(error) = self.session.interrupt().await {
                    failed(
                        &self.shared,
                        &error,
                        "try stopping the turn again; /quit closes the session if it will not stop",
                    );
                }
                self.dirty = true;
            }
            Action::Quit => self.shared.app().leave = true,
            Action::Agents(ask) => {
                self.agents.ask(ask, self.session);
                self.dirty = true;
            }
            Action::Resolve(id, decision) => {
                // Refused only when the request is no longer
                // pending, which the reader should know.
                if let Err(error) = self.session.resolve_approval(&id, decision).await {
                    failed(
                        &self.shared,
                        &error,
                        "the request is no longer pending; answer the prompt that is on screen",
                    );
                }
                self.dirty = true;
            }
            Action::ResolveQuestion(id, reply) => {
                if let Err(error) = self.session.resolve_question(&id, reply).await {
                    failed(
                        &self.shared,
                        &error,
                        "the question is no longer pending; answer the prompt that is on screen",
                    );
                }
                self.dirty = true;
            }
            Action::ResolvePermission(id, answer) => {
                self.answer_permission(id, answer).await;
                self.dirty = true;
            }
            Action::CyclePermissions => {
                permission::cycle(&self.shared, &**self.session).await;
                self.dirty = true;
            }
            Action::ForceStop => {
                let background = self.session.background();
                if let Some(background) = background
                    && let Err(error) = background.stop_all().await
                {
                    let hint = crate::error_hint::hint(
                        &error,
                        "run /jobs to see what is still running, then try force-stop again",
                    );
                    self.shared.app().report(
                        format!("could not force-stop background jobs: {error}"),
                        hint,
                    );
                }
                refresh_background(&self.shared, &**self.session);
                self.dirty = true;
            }
        }
        Ok(())
    }

    /// Leave on a signal, and for a person who asked to when nothing is going;
    /// otherwise ask them whether to end what is.
    ///
    /// A signal and a terminal that is gone never ask: nobody is there to answer.
    async fn answer_leaving(&mut self) {
        if self.signals.shutdown_requested() {
            self.shared.app().quit = true;
            return;
        }
        if !std::mem::take(&mut self.shared.app().leave) {
            return;
        }
        refresh_background(&self.shared, &**self.session);
        let busy = self.shared.app().status.busy();
        let turn = outcome_on_leaving(&**self.session, busy).await.is_none();
        let going = going(&self.shared, turn);
        let mut app = self.shared.app();
        match going.any() {
            true => app.leaving = Some(Leaving::new(going)),
            false => app.quit = true,
        }
        self.dirty = true;
    }

    /// Count again what the question about leaving names, and leave once it is
    /// nothing: the person asked to, and there is nothing left to ask about. Says
    /// whether that changed anything.
    fn recount_before_leaving(&self) -> bool {
        if self.shared.app().leaving.is_none() {
            return false;
        }
        let turn =
            self.shared.app().status.busy() || self.session.wait_idle().now_or_never().is_none();
        let going = going(&self.shared, turn);
        let mut app = self.shared.app();
        app.quit |= !going.any();
        app.quit
            || app
                .leaving
                .as_mut()
                .is_some_and(|leaving| leaving.recount(going))
    }

    /// Load the skills a line names and send them with it.
    async fn send_skills(&mut self, line: String, skills: Vec<String>, steer: bool) -> Result<()> {
        // The line is what was typed, with any files it named
        // shown beside it, and what the session receives is the
        // loaded skills with the line as their arguments.
        let wired = self.shared.app().wire(&line);
        let suffix = wired.strip_prefix(&line).unwrap_or_default().to_owned();
        let files = crate::mention::split(&wired)
            .map(|(_, files)| files)
            .unwrap_or_default();
        self.shared.app().slashed_with(&line, files.clone());
        let loaded = inline_skills_loaded(&self.shared, self.session, &skills).await;
        let sent = match loaded {
            Some(turns) if !turns.is_empty() => {
                let turn = format!("{}{suffix}", crate::app::inline_skill_turn(&turns, &line));
                send_inline_skill_turn(
                    &self.shared,
                    self.session,
                    &self.caps,
                    &mut self.monitor,
                    InlineSkillTurn {
                        turn,
                        line: &line,
                        files,
                        steer,
                    },
                )
                .await?
            }
            _ => {
                self.shared.app().discard_mention_notes(&line);
                None
            }
        };
        if let Some(next) = sent {
            self.stream = next;
        }
        self.dirty = true;
        Ok(())
    }

    /// Run a slash command, and send what it asked to send.
    async fn run_slash(&mut self, line: String) -> Result<()> {
        echo(&self.shared, &line);
        let ran = if slash_is_cancellable(&self.shared, &line) {
            slash_cancellable(&self.shared, self.session, &line, &self.signals).await
        } else {
            slash_while_running(&self.shared, self.session, &line).await
        };
        if self.signals.shutdown_requested() {
            self.shared.app().quit = true;
            self.dirty = true;
            return Ok(());
        }
        if let Some((next, said)) = ran {
            self.stream = switch(&self.shared, &mut *self.session, next, said, &self.caps).await?;
            // The turn being watched belonged to the session
            // that was just put away.
            self.monitor = Monitor::default();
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
        if let Some(next) = send_command_turns(
            &self.shared,
            self.session,
            &self.caps,
            &mut self.monitor,
            submitted,
            &line,
        )
        .await?
        {
            self.stream = next;
        }
        self.dirty = true;
        Ok(())
    }

    /// Run a `!` line the person typed.
    async fn run_line(&mut self, command: String) -> Result<()> {
        // Its block comes from the events the session commits
        // for it, and there is no turn to watch: the command
        // ending is what returns the surface to idle.
        //
        // Where the session belongs is settled first, as a
        // first prompt would: a command run in the checkout
        // the surface started in, before a first prompt moved
        // the session into a worktree, would leave its output
        // in a session the prompt is not sent to.
        let placed = match settle_placement(&self.shared, self.session, &self.caps).await? {
            Settled::Held { problem, hint } => {
                self.shared
                    .app()
                    .unsent(format!("!{command}"), problem, hint);
                false
            }
            Settled::Moved(next) => {
                self.stream = next;
                self.monitor = Monitor::default();
                true
            }
            Settled::Kept | Settled::AlreadyPlaced => true,
        };
        if placed && let Err(error) = self.session.run_shell(&command).await {
            let hint = crate::error_hint::hint(
                &error,
                "check the command and try again; /quit closes the session if commands cannot run",
            );
            self.shared.app().report(error.to_string(), hint);
        }
        self.dirty = true;
        Ok(())
    }

    /// Hand the draft to the editor, and take back what it saved.
    async fn edit_line(&mut self) {
        let draft = self.shared.app().input.draft().text;
        match self.shared.edit(&draft).await {
            Ok(Edited::Saved(text)) => self.shared.app().edited(text),
            // The draft is as it was, and the person is told
            // why, because the editor closing would otherwise
            // look like the keypress did nothing.
            Ok(Edited::Failed(why)) => self.shared.app().warning(
                format!("{why}, so the line is as it was"),
                "check $VISUAL/$EDITOR exits 0 and can save the draft, then try again",
            ),
            Err((problem, hint)) => self.shared.app().report(problem, hint),
        }
        self.dirty = true;
    }

    /// Take in what is still owed, close the session, and give the terminal back.
    async fn leave(mut self, failure: Option<Error>) -> Result<u8> {
        // A turn that ended while the loop was busy elsewhere — a command being
        // awaited, a `/resume` picker open — landed in the stream and not in the
        // app, because nothing was reading. Folded before the close reason is
        // chosen: `/quit` straight after such a turn must not close the turn
        // before it, and a turn that failed must not exit 0.
        for item in drain(&mut self.stream) {
            self.shared.app().apply(item);
        }

        // Only a turn still running has an outcome to wait for; waiting on an idle
        // session would wait for a turn that nobody is going to start. Leaving on
        // `/quit` mid-turn waits for nothing either: closing the session cancels the
        // turn, so waiting here would hold the screen for as long as the reply takes.
        //
        // A session that cannot be asked leaves the turn unreported rather than
        // reading as one that went well: the surface is about to exit on that answer.
        let signalled = self.signals.shutdown_requested();
        let left = self.shared.app().quit;
        // Asked of the session rather than of the screen: the display is a fold of
        // the events drawn so far, so a turn that ended a moment ago still reads as
        // running and a turn whose hooks are still running reads as idle. Either
        // way the exit status would be the wrong one, and `/quit` during a startup
        // hook turn would close it as completed. The answer is kept when it is
        // ready: an idle session that says how its turn ended has said the same
        // thing the stream would have, and it is the last word either way. A wait
        // that fails has nothing to report rather than something bad to report —
        // a session that has run no turn is the ordinary case — so the turn the
        // surface saw folded stands.
        let drawn_busy = self.shared.app().status.busy();
        let busy = failure.is_none()
            && match outcome_on_leaving(&**self.session, drawn_busy).await {
                Some(Ok(outcome)) => {
                    self.shared.app().finished(&outcome);
                    false
                }
                Some(Err(_)) => false,
                None => true,
            };
        if !left && busy {
            let outcome = match self.monitor.watching.take() {
                Some(watching) => watching.await,
                None => self.session.wait_idle().await,
            };
            match outcome {
                Ok(outcome) => {
                    absorb(&mut self.stream, &self.shared, Some(&outcome.turn_id)).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().finished(&outcome);
                }
                Err(_) => {
                    absorb(&mut self.stream, &self.shared, None).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().unreported();
                }
            }
        }
        // The prompt a locked send left owed is stored now if it can be: this is
        // the last moment the session exists to recall it.
        self.shared.app().history.flush();
        // A surface that failed has no turn it can report as well run, whatever the
        // fold thought of the last one before it went.
        let reason = match failure {
            Some(_) => TurnReason::Error,
            None if signalled => TurnReason::Interrupted,
            None => last_turn(left, busy, self.shared.app().last),
        };
        let id = self.session.id();
        let closed = self
            .caps
            .sessions
            .close(Arc::clone(self.session), end_reason(reason))
            .await
            .err();
        // Closing can write the record the run was waiting on: a send followed
        // straight by `/quit` reaches the close before the surface has folded
        // `session.created`, and a run that kept a session has to say where it is.
        for item in drain(&mut self.stream) {
            self.shared.app().apply(item);
        }
        let committed = self.shared.app().committed();
        let palette = self.shared.app().palette.clone();
        // The terminal is the user's again before anything is said, because what is
        // said is printed under the surface rather than into it: a diagnostic printed
        // while the alternate screen is up is drawn over and then wiped by the drop.
        drop(self.shared);
        if let Some(error) = &failure {
            eprintln!("{}", notice::error(&palette, error));
        }
        Ok(finish(&id, committed, reason, closed.as_ref(), &palette))
    }
}

/// How the session's last turn ended as the surface leaves it, or `None` while it
/// still has one going.
///
/// A turn's finish is on the stream before the session counts itself idle, and the
/// surface runs on another thread than the session, so it can fold the finish and
/// leave inside that gap, reporting a completed turn as interrupted. With nothing
/// in flight on screen the session is given [`QUIET`] to agree. With a turn in
/// flight it is asked once: the person is leaving mid-turn.
async fn outcome_on_leaving(
    session: &dyn SessionHandle,
    drawn_busy: bool,
) -> Option<Result<TurnOutcome>> {
    if drawn_busy {
        return session.wait_idle().now_or_never();
    }
    tokio::time::timeout(QUIET, session.wait_idle()).await.ok()
}

/// What a surface that has stopped drawing reports, and what the build exits with.
///
/// A close that failed left the log without the `session.ended` a resume reads, so
/// this run's record is short. That is a failure of this run, not of the process
/// starting, so it is said and counted rather than raised: an error out of here
/// reads as a surface that never appeared, and drops the resume line that is the
/// only pointer to what the session did keep.
fn finish(
    id: &SessionId,
    committed: bool,
    reason: TurnReason,
    closed: Option<&Error>,
    palette: &Palette,
) -> u8 {
    if let Some(error) = closed {
        eprintln!(
            "{}",
            notice::error(
                palette,
                format_args!("the session could not be closed: {error}")
            )
        );
        eprintln!(
            "{}",
            notice::hint(
                palette,
                "check that the session directory is writable, then run it again"
            )
        );
    }
    // A session that committed nothing is one the store discards as it closes, so
    // the command that would bring it back names a directory that is already gone:
    // a parting line that cannot be followed is worse than none.
    if committed {
        eprintln!("{}", notice::resume(palette, id));
    }
    match closed {
        Some(_) => exit_code(reason).max(1),
        None => exit_code(reason),
    }
}

/// The probe that says a turn is over when the transcript does not.
///
/// A turn's finish event is the transcript's only evidence that it ended, so a log
/// write that fails — which latches — leaves a surface waiting on a prompt that
/// will never move. The session's own idle state is the second source, and it is
/// polled here rather than awaited so the fold keeps draining while the turn runs.
#[derive(Default)]
struct Monitor {
    watching: Option<Pin<Box<dyn Future<Output = Result<TurnOutcome>> + Send>>>,
    /// The sends whose turn has not started yet. Dropping one leaves its turn
    /// running, so a session that was put away takes its sends with it.
    sending: FuturesUnordered<BoxFuture<'static, std::result::Result<(), Unsent>>>,
}

/// A send the session took and could not start a turn for.
struct Unsent {
    /// The line it is shown as.
    line: String,
    error: Error,
}

impl Unsent {
    /// Say why the turn did not start, and drop what was said about its line.
    fn report(&self, shared: &Shared) {
        shared.app().discard_mention_notes(&self.line);
        failed(
            shared,
            &self.error,
            "check the session is still running, then send it again",
        );
    }
}

impl Monitor {
    /// Start watching `session` for the turn that is running now.
    ///
    /// The probe holds its own handle rather than borrowing the one the loop
    /// switches from session to session, so what is being watched cannot be read
    /// as a borrow of what the loop is about to replace.
    fn watch(&mut self, session: Arc<dyn SessionHandle>) {
        self.watching = Some(Box::pin(async move { session.wait_idle().await }));
    }

    /// Hand `turn`, shown as `line`, to `session` without waiting for it to start.
    ///
    /// The session answers a send once the turn's start is in its log, and what a
    /// turn needs first can take minutes: a keychain-backed key waits for the person
    /// to unlock the keychain. The loop draws that wait and reads the key that stops
    /// it, so it is the loop that hears the answer.
    ///
    /// The send is polled once here, which puts it in the session's mailbox and
    /// counts the session as busy before anything after it asks either. A refusal
    /// already in hand is returned.
    fn send(&mut self, session: &Arc<dyn SessionHandle>, turn: String, line: &str) -> Result<()> {
        let session = Arc::clone(session);
        let mut sending =
            async move { session.send(servo_agent_sdk::Input::new(turn)).await }.boxed();
        if let Some(sent) = sending.as_mut().now_or_never() {
            return sent.map(drop);
        }
        let line = line.to_owned();
        self.sending.push(
            async move {
                sending
                    .await
                    .map(drop)
                    .map_err(|error| Unsent { line, error })
            }
            .boxed(),
        );
        Ok(())
    }

    /// The turn's outcome if it is in hand, and the probe let go of either way: a
    /// turn that has ended has nothing left to watch.
    fn settled(&mut self) -> Option<Result<TurnOutcome>> {
        let outcome = self.watching.as_mut()?.as_mut().now_or_never();
        if outcome.is_some() {
            self.watching = None;
        }
        outcome
    }
}

/// The reply a floated box is waiting on, owned by the loop.
///
/// A command floats the box and returns; the reply it handed over is parked on the
/// surface, and the loop takes it from there so that it is polled beside the
/// session's stream, the keys and the tick rather than inside the command's own
/// wait. Whoever holds it decides whether the work behind it is still wanted:
/// dropping it is how a box that was closed cancels what it was waiting for.
#[derive(Default)]
struct Reply {
    waiting: Option<futures::future::BoxFuture<'static, Result<String>>>,
}

impl Reply {
    /// Take what a command parked, and let go of what no box is waiting for.
    ///
    /// Asked of the app rather than told by whatever closed the box: a key, a
    /// session switch and a second box each end one in a different place, and a
    /// reply kept for a box that is gone would go on spending what it was asked to.
    /// A reply that replaces another drops it as it is put in its place.
    fn follow(&mut self, shared: &Shared) {
        if let Some(parked) = shared.take_aside() {
            self.waiting = Some(parked);
        }
        if !shared.app().aside_open() {
            self.waiting = None;
        }
    }

    /// Whether a reply is out.
    fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// What the reply came to, once it has. With none out this never resolves, so
    /// an arm that polls it asks nothing of the loop until there is something to
    /// wait for.
    async fn landed(&mut self) -> Result<String> {
        let Some(waiting) = self.waiting.as_mut() else {
            return std::future::pending().await;
        };
        // Held in `self` while it is polled, so a `select` that drops this call for
        // another arm leaves the reply where it was rather than losing it.
        let landed = waiting.await;
        self.waiting = None;
        landed
    }
}

/// What a keypress asks for, with the app let go of before anything is awaited.
///
/// The lock is taken and released inside this call: a guard that outlived it would
/// be held across the `await` a send or an interrupt does, and the surface would
/// deadlock itself on the next draw.
fn pressed(shared: &Shared, key: KeyEvent) -> Action {
    shared.app().key(key)
}

/// Report a session or provider failure with the hint for its cause.
fn failed(shared: &Shared, error: &Error, fallback: &str) {
    let hint = crate::error_hint::hint(error, fallback);
    shared.app().failed(error.to_string(), hint);
}

/// What asking the manager where a session belongs settled on, the one time a
/// session's first send does it: a typed prompt (`deliver`) or a turn a
/// command submitted on the model's behalf (such as a skill loaded as the
/// very first thing typed). Both must run this before sending anything, or
/// whichever one skips it leaves `app.placed` false for the other to find:
/// the next typed prompt would then ask the manager again and could move the
/// session out from under a turn this one already sent.
enum Settled {
    /// Already placed before this call; nothing to do.
    AlreadyPlaced,
    /// Placed now, staying in the session shown.
    Kept,
    /// Placed now, moved to a replacement session, whose stream the loop must
    /// read from here on.
    Moved(EventStream),
    /// Could not be settled; nothing was sent, and the next send asks again.
    Held { problem: String, hint: String },
}

/// Ask the manager where the session belongs, the one time a session's first
/// send must: switches `*session` in place on a move, and marks the app
/// placed either way except when it could not be settled, so a held send is
/// retried rather than silently abandoned.
async fn settle_placement(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
) -> Result<Settled> {
    if shared.app().placed {
        return Ok(Settled::AlreadyPlaced);
    }
    let Some(control) = caps.control.as_deref() else {
        shared.app().placed = true;
        return Ok(Settled::Kept);
    };
    let placing = control.before_first_send(session);
    let settled = match attending(shared, "Preparing the session", placing).await {
        Err(error) => {
            let hint = crate::error_hint::hint(
                &error,
                "nothing was sent; press Enter to try placing the session again",
            );
            return Ok(Settled::Held {
                problem: error.to_string(),
                hint,
            });
        }
        Ok(Placed::Kept { note }) => {
            if let Some(note) = note {
                shared.app().feedback(note);
            }
            Settled::Kept
        }
        Ok(Placed::Moved { opened, note }) => {
            // Said, as `/new` says what the manager had to say about opening a
            // session.
            let mut said = vec![Block::Note {
                kind: NoteKind::Feedback,
                text: note,
            }];
            said.extend(opened.warnings.into_iter().map(|warning| Block::Warning {
                message: warning.message,
                hint: warning.hint,
            }));
            Settled::Moved(switch(shared, session, opened.session, said, caps).await?)
        }
        Ok(_) => Settled::Kept,
    };
    shared.app().placed = true;
    Ok(settled)
}

/// Send a typed prompt to the session being shown, asking the manager first
/// where the session belongs when it is the first prompt that session is sent.
/// Returns the stream when placement moved the session.
async fn deliver(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    line: String,
) -> Result<Option<EventStream>> {
    let moved = match settle_placement(shared, session, caps).await? {
        Settled::Held { problem, hint } => {
            shared.app().unsent(line, problem, hint);
            return Ok(None);
        }
        // The turn being watched belonged to the session that was just put away.
        Settled::Moved(stream) => {
            *monitor = Monitor::default();
            Some(stream)
        }
        Settled::Kept | Settled::AlreadyPlaced => None,
    };
    // Recorded on the app the prompt is shown in, which a move has just replaced;
    // a fresh app from a move has none of its own, so clearing them is a no-op.
    shared.app().clear_startup_warnings();
    shared.app().sent(line.clone());
    let wire = shared.app().wire(&line);
    match monitor.send(session, wire, &line) {
        Ok(()) => monitor.watch(Arc::clone(session)),
        Err(error) => failed(
            shared,
            &error,
            "check the session is still running, then send the prompt again",
        ),
    }
    Ok(moved)
}

/// Load each skill named mid-prompt and give back the turns its command sent.
///
/// One that cannot be loaded sends nothing: what an earlier skill loaded is
/// dropped with it, rather than sending half a prompt under a line that failed.
async fn inline_skills_loaded(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    skills: &[String],
) -> Option<Vec<String>> {
    let mut turns = Vec::new();
    for name in skills {
        let Some(command) = shared.find(name) else {
            shared.app().failed(
                format!("there is no /{name}"),
                "/help lists what this build has",
            );
            let _ = shared.draw();
            return None;
        };
        if let Some(said) = caught(name, command.run("", shared, Arc::clone(session))).await {
            shared.app().failed(said.problem, said.hint);
            shared.take_submitted();
            let _ = shared.draw();
            return None;
        }
        let submitted = shared.take_submitted();
        if submitted.is_empty() {
            shared.app().failed(
                format!("/{name} loaded but sent nothing to answer"),
                "check the skill sends a turn when loaded, or type the prompt yourself",
            );
            let _ = shared.draw();
            return None;
        }
        turns.extend(submitted);
    }
    if turns.is_empty() {
        shared.app().failed(
            "the skills loaded sent nothing to answer",
            "check the skills send a turn when loaded, or type the prompt yourself",
        );
        let _ = shared.draw();
        return None;
    }
    Some(turns)
}

/// Place the session and send the turns a command submitted, the way a typed
/// line is placed and sent. Returns the stream when placement moved the session.
async fn send_command_turns(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    submitted: Vec<String>,
    line: &str,
) -> Result<Option<EventStream>> {
    if submitted.is_empty() {
        return Ok(None);
    }
    let moved = match settle_placement(shared, session, caps).await {
        Ok(Settled::Moved(next)) => {
            *monitor = Monitor::default();
            Some(next)
        }
        Ok(Settled::Held { problem, hint }) => {
            shared.app().discard_mention_notes(line);
            shared.app().failed(problem, hint);
            return Ok(None);
        }
        Ok(Settled::Kept | Settled::AlreadyPlaced) => None,
        Err(error) => {
            shared.app().discard_mention_notes(line);
            return Err(error);
        }
    };
    for turn in submitted {
        shared.app().clear_startup_warnings();
        shared.app().sent_by_command(line.to_owned());
        if let Err(error) = monitor.send(session, turn, line) {
            shared.app().discard_mention_notes(line);
            failed(
                shared,
                &error,
                "check the session is still running, then send the turn again",
            );
            break;
        }
        monitor.watch(Arc::clone(session));
    }
    Ok(moved)
}

/// The turn an inline skill loaded, with what the typed line showed for it.
struct InlineSkillTurn<'a> {
    turn: String,
    line: &'a str,
    files: Vec<crate::mention::Mentioned>,
    steer: bool,
}

/// Send the turn an inline skill loaded in place of the typed line, settling
/// placement and keeping the line, its files, and what was said about its
/// mentions with the app that ends up showing it.
async fn send_inline_skill_turn(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    inline: InlineSkillTurn<'_>,
) -> Result<Option<EventStream>> {
    let InlineSkillTurn {
        turn,
        line,
        files,
        steer,
    } = inline;
    let notes = shared.app().take_mention_notes(line);
    let moved = match settle_placement(shared, session, caps).await {
        Ok(Settled::Moved(next)) => {
            *monitor = Monitor::default();
            // A move shows a fresh app, which never saw the line: show it and
            // what it named there, as the app it came from did.
            shared.app().slashed_with(line, files);
            shared.app().restore_mention_notes(line, notes);
            Some(next)
        }
        Ok(Settled::Kept | Settled::AlreadyPlaced) => {
            shared.app().restore_mention_notes(line, notes);
            None
        }
        Ok(Settled::Held { problem, hint }) => {
            shared.app().discard_mention_notes(line);
            shared.app().failed(problem, hint);
            return Ok(None);
        }
        Err(error) => {
            shared.app().discard_mention_notes(line);
            return Err(error);
        }
    };
    if steer {
        match session.steer(servo_agent_sdk::Input::new(turn)).await {
            Ok(delivery) => shared.app().delivered(line.to_owned(), &delivery),
            Err(error) => {
                shared.app().discard_mention_notes(line);
                failed(
                    shared,
                    &error,
                    "retry the steer once the turn is running, or send the message after it finishes",
                );
                return Ok(moved);
            }
        }
    } else {
        shared.app().clear_startup_warnings();
        shared.app().sent_by_command(line.to_owned());
        if let Err(error) = monitor.send(session, turn, line) {
            shared.app().discard_mention_notes(line);
            failed(
                shared,
                &error,
                "check the session is still running, then send the turn again",
            );
            return Ok(moved);
        }
    }
    monitor.watch(Arc::clone(session));
    Ok(moved)
}

/// Run the command a `/name` line names, and give back the session it asked to be
/// shown instead, with what it said on the way.
async fn slash(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, args) = route(line);
    // The agents of a session are its own, with or without the plugin that starts
    // them, so the screen that shows them does not wait on its command. It is up when
    // this returns, and the loop keeps it.
    if name == commands::AGENTS && args.is_empty() {
        let mut app = shared.app();
        app.agents = Some(crate::agents::Screen::new(&app));
        return None;
    }
    let Some(command) = shared.find(&name) else {
        shared.app().failed(
            format!("there is no /{name}"),
            "/help lists what this build has",
        );
        let _ = shared.draw();
        return None;
    };
    let docs = shared.slash_docs();
    if let Some(path) = commands::help_path(&docs, &name, args) {
        shared.print(&commands::help_page(&docs, &path));
        return None;
    }
    // The keybinds screen is the surface's own, so the surface runs it: a command
    // reaches the terminal only through `FrontendServices`, which has no screen to
    // open, and adding one would put this surface's view in the plugin contract.
    if name == commands::KEYBINDS {
        if let Err(error) = shared.keybinds(args).await {
            failed(
                shared,
                &error,
                "check the keybindings file it names, fix the reported entry, then run /reload",
            );
        }
        let _ = shared.draw();
        return None;
    }
    let before = shared.app().blocks.len();
    let failure = caught(&name, command.run(args, shared, Arc::clone(session))).await;
    shared.app().compaction_abandoned();
    if let Some(said) = failure {
        shared.app().failed(said.problem, said.hint);
        // A command that failed has sent nothing, whatever it asked for first.
        shared.take_submitted();
    }
    // A command can be the thing that changed the model, and the session is asked
    // rather than the log: a switch made before the first turn commits no
    // `model.changed`, and the row and `/model` must not disagree with the model
    // the next turn will ask. A handle that cannot say leaves what is shown alone.
    let model = asked(&**session, None);
    if !model.is_empty() {
        shared.app().model = model;
    }
    refresh_reasoning(shared, &**session);
    refresh_branch(shared, &**session);
    permission::refresh(shared, &**session).await;
    let switched = shared.take_switch();
    // The app is about to be replaced, so what the command said in it goes with
    // it unless it is taken off here and put up again in the new one.
    let said = switched.map(|next| (next, shared.take_since(before)));
    let _ = shared.draw();
    said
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
}

/// Whether the command a `/name` line names says a person may cancel it.
fn slash_is_cancellable(shared: &Shared, line: &str) -> bool {
    let (name, _) = route(line);
    shared
        .find(&name)
        .is_some_and(|command| command.cancellable())
}

/// Whether an input asks to cancel a command that is running: Esc or Ctrl-C pressed,
/// and nothing else. A key going back up, a paste, and a resize are not asks.
fn cancels(input: &Input) -> bool {
    let Input::Key(key) = input else {
        return false;
    };
    if key.kind == KeyEventKind::Release {
        return false;
    }
    match key.code {
        KeyCode::Esc => key.modifiers.is_empty(),
        KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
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

/// Await `work` while the surface keeps its clock and redraws, saying `label`
/// once the wait is long enough to notice. Keys are left alone: a command that
/// asks reads them through the surface itself.
///
/// The session's [`Status`](crate::app::Status) is not touched, because it
/// decides what a key does, and nothing here is a turn.
async fn attending<T>(shared: &Shared, label: &str, work: impl Future<Output = T>) -> T {
    let ticking = async {
        let began = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            {
                let mut app = shared.app();
                if began.elapsed() >= NOTICE && !shared.asking() {
                    app.activity.get_or_insert_with(|| label.to_owned());
                }
                app.spin();
            }
            let _ = shared.draw();
        }
    };
    let done = race(work, ticking).await.expect("the tick loop never ends");
    if shared.app().activity.take().is_some() {
        let _ = shared.draw();
    }
    done
}

/// [`slash`] for a command that cannot be cancelled. The screen redraws while the
/// command runs, so a command blocked on the keychain shows that wait and keeps
/// its mark turning.
async fn slash_while_running(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, _) = route(line);
    attending(
        shared,
        &format!("Running /{name}"),
        slash(shared, session, line),
    )
    .await
}

/// [`slash`] for a command that says it can be cancelled.
///
/// The command is not the only thing the surface waits on any more: the loop that
/// would read keys is not running while it is awaited, so this one does, and redraws
/// on the tick so the screen does not freeze. Esc or Ctrl-C (or a termination
/// signal the process was sent) drops the command and says nothing changed. Every other key typed
/// meanwhile is ignored, not queued and not applied: the prompt is not being edited,
/// and replaying keys afterwards would act on a line the person typed blind. A cancellable
/// command does not read keys of its own, so nothing competes for them.
async fn slash_cancellable(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
    signals: &Signals,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, _) = route(line);
    shared.app().cancellable = true;
    let _ = shared.draw();
    let before = shared.app().blocks.len();
    let waiting = async {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut resized = false;
        loop {
            tokio::select! {
                // A signal already raised is answered without opening the
                // keyboard, which there may be none of.
                biased;
                _ = signals.shutdown() => return,
                event = shared.next_key() => match event {
                    Some(input) if cancels(&input) && !shared.opening() => return,
                    Some(Input::Resize(_, _)) => resized = true,
                    Some(_) => {}
                    // The terminal is gone: nothing will ever answer, so stop waiting.
                    None => return,
                },
                _ = tick.tick() => {
                    if shared.app().spin()
                        || resized
                        || shared.plugin_adornments()
                        || shared.plugin_status_changed()
                    {
                        resized = false;
                        let _ = shared.draw();
                    }
                }
            }
        }
    };
    let ran = race(slash(shared, session, line), waiting).await;
    shared.app().cancellable = false;
    if let Some(ran) = ran {
        let _ = shared.draw();
        return ran;
    }
    cancelled(shared, &name, before, signals.shutdown_requested()).await
}

/// Say a command was cancelled, and settle what it had already opened.
///
/// A session it opened is shown: it is stored, and may hold a new worktree that
/// closing it would leave behind with nothing pointing at it. A surface that is
/// leaving shows nothing, so it closes the session instead.
async fn cancelled(
    shared: &Shared,
    name: &str,
    before: usize,
    leaving: bool,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let opened = shared.take_switch();
    {
        let mut app = shared.app();
        if !app.compaction_cancelled(Compactor::Command) {
            let outcome = match (&opened, leaving) {
                (Some(_), false) => "the session it had opened is shown",
                // It said what it did and was waiting on something after that.
                _ if app.blocks.len() > before => "what it had already said stands",
                _ => "nothing was changed",
            };
            app.feedback(format!("/{name} was cancelled; {outcome}"));
        }
    }
    let moved = match opened {
        Some(unshown) if leaving => {
            shared.discard(unshown).await;
            None
        }
        Some(next) => Some((next, shared.take_since(before))),
        None => None,
    };
    let _ = shared.draw();
    moved
}

/// A command a plugin supplied, run with a panic caught rather than unwound.
///
/// A panic would unwind through the surface's own loop, which is where the session
/// is closed and its end hooks awaited: it is caught here and answered with what it
/// said, so the transcript carries the failure and the surface carries on. The
/// frame after it takes the terminal back from the hook that gave it away.
async fn caught(
    name: &str,
    ran: impl std::future::Future<Output = servo_agent_sdk::Result<()>>,
) -> Option<Refused> {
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
struct Refused {
    problem: String,
    hint: String,
}

/// What a panic payload said, for the line the surface shows in place of
/// unwinding with the plugin that panicked.
pub(crate) fn panicked(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("it gave no reason")
}

/// Read how many background jobs and agents the session has at work and show it.
/// Says whether a count shown changed.
fn refresh_background(shared: &Shared, session: &dyn SessionHandle) -> bool {
    let (jobs, agents) = beside(session);
    let mut app = shared.app();
    app.set_background_jobs(jobs) | app.set_live_agents(agents)
}

/// How many jobs run beside the session and how many agents work below it, the ones
/// waiting for a slot included.
fn beside(session: &dyn SessionHandle) -> (usize, usize) {
    let jobs = session
        .background()
        .map_or(0, |background| background.active_ids().len());
    let load = session.agent_load();
    (jobs, load.running + load.queued)
}

/// What leaving now would end, `turn` being whether the session is at work.
fn going(shared: &Shared, turn: bool) -> Going {
    let app = shared.app();
    let command = app.person_running();
    Going {
        turns: usize::from(turn && !command),
        commands: usize::from(command),
        agents: app.live_agents,
        jobs: app.background_jobs,
    }
}

/// Put `next` up in place of the session the surface was showing, and give back
/// the stream that continues where its log already got to.
async fn switch(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    next: Arc<dyn SessionHandle>,
    said: Vec<Block>,
    caps: &Capabilities,
) -> Result<EventStream> {
    let model = asked(&*next, None);
    let mut stream = next.subscribe(Some(0)).await?;
    // Taken off the app being replaced rather than loaded: a prompt typed into
    // this session and not yet written to the file is recall the person keeps,
    // and a fresh `History::load()` would drop it.
    let history = std::mem::replace(&mut shared.app().history, History::at(None)).carried();
    let mut app = App::new(model, history);
    // The theme is the person's and the process's, not the workspace's: a `/theme`
    // typed in this session is still in force in the one that replaces it.
    app.palette = shared.app().palette.clone();
    app.replay(drain(&mut stream), &[]);
    // A session that has run no turn has no log to say where it works, and one
    // made in a new worktree does not work where the surface was started.
    let cwd = app
        .canonical
        .session()
        .map(|info| info.cwd.clone())
        .or_else(|| next.cwd().map(|dir| dir.display().to_string()));
    match &cwd {
        Some(cwd) => app.opened(cwd),
        None => app.rooted(),
    }
    app.protected = protected(&*next);
    apply_presentation(&mut app, caps.surfaces.as_deref(), cwd.as_deref());
    app.effort = next.reasoning().effort;
    if let Ok(report) = next.permissions().await {
        app.permitted(&report);
    }
    let (jobs, agents) = beside(&*next);
    app.set_background_jobs(jobs);
    app.set_live_agents(agents);
    app.blocks.extend(said);
    // Installed before the app goes up, which takes its completion list from
    // whatever is installed.
    if let Some(surfaces) = caps.surfaces.as_deref() {
        install_surfaces(shared, surfaces, &next);
    }
    let old = std::mem::replace(session, next);
    let logged = shared
        .app()
        .canonical
        .turns()
        .last()
        .and_then(|turn| turn.reason);
    shared.replace(app);
    // Drawn before the old session is closed: closing it runs its `session.end`
    // hooks and stops its children, and all of that happens while a person who
    // just asked for another session is looking at the screen. Failing to draw is
    // reported by the caller's next frame, and does not skip the close.
    let _ = shared.draw();
    // The session being replaced is closed once the replacement is up, so nothing
    // running is lost to a switch that served nothing. It is closed the way it
    // ended: a `/new` typed after a turn failed is not that session completing,
    // and its `session.end` hooks are told what happened.
    let reason = ended_as(&*old, logged).await;
    // A switch that served something is not undone by failing to close what it
    // left, but the replacement is where anyone would look for the failure: the
    // old session's hooks or its log did not finish, and the new one is running.
    let closing = caps.sessions.close(old, reason);
    if let Err(error) = attending(shared, "Closing the previous session", closing).await {
        let hint = crate::error_hint::hint(
            &error,
            "the replacement session is running; check the session directory is writable and no other servo process holds the old session",
        );
        shared.app().warning(
            format!("the previous session could not be closed: {error}"),
            hint,
        );
    }
    Ok(stream)
}

/// What the session's sandbox keeps from commands, which the surface keeps from
/// a mention as well.
fn protected(session: &dyn SessionHandle) -> Vec<std::path::PathBuf> {
    session
        .sandbox()
        .map(|posture| posture.protected_paths)
        .unwrap_or_default()
}

/// Put what `session`'s plugins contribute on the surface, leaving in place
/// whatever the host cannot say.
pub(crate) fn install_surfaces(
    services: &dyn FrontendServices,
    surfaces: &dyn SessionSurfaces,
    session: &Arc<dyn SessionHandle>,
) {
    if let Some(commands) = surfaces.slash_commands(session) {
        services.replace_slash_commands(commands);
    }
    if let Some(adornments) = surfaces.prompt_adornments(session) {
        services.replace_prompt_adornments(adornments);
    }
    if let Some(statuses) = surfaces.statuses(session) {
        services.replace_statuses(statuses);
    }
}

/// Apply the destination workspace's presentation settings to a switched session.
fn apply_presentation(app: &mut App, surfaces: Option<&dyn SessionSurfaces>, cwd: Option<&str>) {
    let presentation = cwd.map_or_else(Default::default, |cwd| {
        surfaces.map_or_else(Default::default, |surfaces| {
            surfaces.presentation(Path::new(cwd))
        })
    });
    app.commands = presentation.commands;
    app.transcript = presentation.transcript;
    app.submit_while_running = presentation.submit_while_running;
}

/// The name and the arguments of a `/name args` line.
fn route(line: &str) -> (String, &str) {
    let rest = line.trim_start().trim_start_matches('/');
    match rest.split_once(char::is_whitespace) {
        Some((name, args)) => (name.to_lowercase(), args.trim()),
        None => (rest.to_lowercase(), ""),
    }
}

/// Fold the events of the turn that just ended, without drawing.
///
/// The turn's own events are still on their way when the outcome arrives: a turn
/// that finishes before they are folded leaves a `TurnStarted` behind the outcome,
/// and applying the outcome first would have that event make the surface busy
/// again for a turn that is over — the probe re-arms and the surface settles once
/// per outcome instead of once per tick.
///
/// The drain ends at the event that closes the turn, which is written after
/// everything the turn did: folding only what a stream happens to answer with
/// would leave a `ToolFinished` behind, and the outcome settles that command as
/// stopped though it succeeded. A turn whose closing event never arrives — a
/// latched log write drops the rest of its events — is bounded by [`SETTLE`], so
/// the surface still leaves.
async fn absorb(stream: &mut EventStream, shared: &Shared, turn: Option<&TurnId>) {
    let deadline = tokio::time::Instant::now() + SETTLE;
    while let Some(item) = next_before(stream, deadline).await {
        let closes = closes_turn(&item, turn);
        shared.app().apply(item);
        if closes {
            break;
        }
    }
}

/// The next event of a turn that is over, or nothing once they stop arriving.
///
/// One read is not enough to say the turn said everything it will: a stream
/// answers that nothing is ready while its queue is not empty, so the wait is per
/// read and the turn is only quiet when a read waited [`QUIET`] and got nothing,
/// or [`SETTLE`] ran out.
async fn next_before(
    stream: &mut EventStream,
    deadline: tokio::time::Instant,
) -> Option<StreamItem> {
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    match tokio::time::timeout(left.min(QUIET), stream.next()).await {
        Ok(Some(item)) => Some(item),
        _ => None,
    }
}

/// Whether `item` is the event that closes the turn being drained.
fn closes_turn(item: &StreamItem, turn: Option<&TurnId>) -> bool {
    let StreamItem::Event { event, .. } = item else {
        return false;
    };
    let EventPayload::TurnFinished { turn_id, .. } = &event.payload else {
        return false;
    };
    turn.is_some_and(|turn| *turn == *turn_id)
}

/// What a fresh subscription already has in hand.
fn drain(stream: &mut EventStream) -> Vec<StreamItem> {
    let mut items = Vec::new();
    while let Some(item) = stream.next().now_or_never().flatten() {
        items.push(item);
    }
    items
}

/// The model a session would ask, for the row that shows it.
///
/// The session answers for itself rather than the log: a session that has been
/// opened and has not sent a turn has committed no `session.created`, and the
/// model it is about to run with is exactly what a person opening that session
/// wants to see. A handle that cannot say falls back to the one the command line
/// named, and to nothing when neither knows.
fn asked(session: &dyn SessionHandle, named: Option<&str>) -> String {
    let said = session.model();
    match said.is_empty() {
        true => named.unwrap_or_default().to_owned(),
        false => said,
    }
}

/// Keep the status row's reasoning effort in step with the session.
///
/// The event carries an override and not the default it falls back to, so the
/// session is asked what the next turn will actually ask for.
fn refresh_reasoning(shared: &Shared, session: &dyn SessionHandle) {
    shared.app().effort = session.reasoning().effort;
}

/// Keep the title row's branch in step with the checkout the session works in.
///
/// The session names its directory rather than the title: a session moved into a
/// worktree before its first turn has no log to say so, and the branch the main
/// checkout is on is not the one it works on.
fn refresh_branch(shared: &Shared, session: &dyn SessionHandle) {
    shared.app().read_branch(session.cwd().as_deref());
}

/// Whether folding `item` can change the effective reasoning effort, even when
/// the event itself only carries a cleared override or a new model default.
fn touches_reasoning(item: &StreamItem) -> bool {
    matches!(
        item,
        StreamItem::Event { event, .. }
            if matches!(
                &event.payload,
                EventPayload::ReasoningChanged { .. }
                    | EventPayload::ModelChanged { .. }
                    | EventPayload::SessionCreated { .. }
                    | EventPayload::SessionResumed { .. }
                    | EventPayload::SessionReloaded { .. }
            )
    )
}

/// The turn the surface exits on: the last one it saw, or the one it left running.
///
/// A `/quit` landing mid-turn abandons that turn, and the session is closed as
/// interrupted rather than as completed, so the log does not claim a reply that
/// never finished.
fn last_turn(left: bool, busy: bool, last: Option<TurnReason>) -> TurnReason {
    // A turn left running is interrupted whatever the turn before it ended as:
    // the last outcome belongs to a finished turn, not to this one.
    if left && busy {
        return TurnReason::Interrupted;
    }
    last.unwrap_or(TurnReason::Completed)
}

/// How a session being left ended, for the hooks it still has to run. `logged`
/// is the reason of the last turn its log records, as the surface replayed it.
async fn ended_as(session: &dyn SessionHandle, logged: Option<TurnReason>) -> EndReason {
    if commands::running(session).await {
        // A turn still going is abandoned by the switch, so it is not a completion.
        return EndReason::Interrupted;
    }
    // The turn that last ended is reported by the session that ran it, and that
    // answer is the one to close on: a turn whose finish never reached the log (a
    // write that failed) is still ended here, so closing on the folded log would
    // call it a completion. The log answers only when the session has ended no
    // turn yet, which is a resume that has not run one: its last turn is the one
    // the log already had.
    match session.wait_idle().await {
        Ok(outcome) => end_reason(outcome.reason),
        Err(_) => logged.map_or(EndReason::Completed, end_reason),
    }
}

/// How a turn ended, as the session it ended is closed.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
        _ => EndReason::Error,
    }
}

/// What the build exits with: `servo run`'s answer for the same reason, except for
/// a stopped turn.
///
/// `Stopped` is `0` here and `4` for a budget stop in `servo run`, on purpose: the
/// person watched the stop note go by in the transcript, and an interactive session
/// is not a script that needs the code to tell a limit from a clean finish.
fn exit_code(reason: TurnReason) -> u8 {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
        _ => 1,
    }
}

/// Open the session the start describes, resuming when it named one.
async fn open(sessions: &dyn Sessions, start: &FrontendStart, here: &Path) -> Result<Opened> {
    let mut asked = OpenOptions::default();
    asked.effort.clone_from(&start.effort);
    match &start.resume {
        Some(target) => {
            // The model goes in the resume rather than after it: it is applied
            // before the stored provider is set up, so a session whose provider
            // was removed still opens on the model that was named.
            let mut opts = ResumeOpts::new(target.clone(), here).with_open(asked);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            // The manager's own answer goes on unchanged: a resume that found
            // nothing says so, and a session another process holds or a stored
            // provider that will not load is a different problem that calling
            // either of them "no session to resume" would point away from. The
            // phrase itself lives in the manager, which this crate cannot name
            // across the plugin boundary, so nothing here may reword it.
            sessions.resume(opts).await
        }
        None => {
            let mut opts = CreateOpts::none().with_cwd(here).with_open(asked);
            opts.worktree = start.worktree.clone();
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            sessions.create(opts).await
        }
    }
}

/// The directory a session is opened in, which is the one the process runs in.
pub(crate) fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

mod permission;

#[cfg(test)]
mod tests;
