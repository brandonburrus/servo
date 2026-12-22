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
use futures::{FutureExt, StreamExt};
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, EventStream, Frontend, FrontendServices, FrontendStart, Opened,
    Placed, PromptAdornment, Result, ResumeOpts, SessionHandle, SessionManager, SlashCommand,
    StartupQuestion, StatusContribution, StreamItem, TurnOutcome,
};
use servo_agent_sdk::{EventPayload, SessionId, SessionInfo, TurnId, TurnReason};

use crate::app::{Action, App, Block};
use crate::commands;
use crate::editor::Edited;
use crate::history::{self, History};
use crate::keymap::Keymap;
use crate::keymap_file;
use crate::notice;
use crate::surface::{Shared, Tty, terminal_error, tty};
use crate::terminal::Screen;
use crate::trace;

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
pub(crate) const TICK: Duration = Duration::from_millis(60);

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
    commands: OnceLock<Vec<Arc<dyn SlashCommand>>>,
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

    fn install(&self, commands: Vec<Arc<dyn SlashCommand>>) {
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

    async fn run(&self, manager: Arc<dyn SessionManager>, mut start: FrontendStart) -> Result<u8> {
        // Read before anything is drawn: the startup question is answered with these
        // keys too. What is wrong with the file is said once the surface is up.
        let (keymap, key_warnings) = keymap_file::load(history::home().as_deref());
        let keymap = Arc::new(keymap);
        let mut refreshed = None;
        let mut refreshed_adornments = None;
        let mut refreshed_statuses = None;
        let mut startup_warnings = Vec::new();
        let mut kept_terminal = None;
        if let Some(question) = manager.startup_question() {
            let (accept, kept) = self
                .startup(Arc::clone(&manager), &start, question, &keymap)
                .await?;
            kept_terminal = Some(kept);
            let answer = manager.answer_startup(accept).await?;
            if !answer.proceed {
                return Ok(0);
            }
            startup_warnings.extend(answer.warnings);
            if let Some(level) = answer.command_level {
                start.commands = level;
            }
            if let Some(transcript) = answer.transcript {
                start.transcript = transcript;
            }
            if let Some(mode) = answer.submit_while_running {
                start.submit_while_running = mode;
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
        } = open(&*manager, &start, &here).await?;
        warnings.extend(startup_warnings);
        warnings.extend(key_warnings);
        // A failure once the session is open still gives it back: the manager
        // holds the closer, so a session returned without one keeps its teardown,
        // and whatever runs at the end of a session, from happening.
        let mut kept = opened;
        match self
            .attend(
                Arc::clone(&manager),
                start,
                warnings,
                &mut kept,
                Handoff {
                    commands,
                    prompt_adornments,
                    statuses,
                    terminal: kept_terminal,
                    keymap,
                },
            )
            .await
        {
            Ok(code) => Ok(code),
            Err(error) => {
                // The session that failed is the one being shown, which a `/new` or
                // `/resume` may have replaced since this began. Keeping the handle
                // rather than the session it first named is what closes the right
                // one, and the one a switch closed stays closed.
                let _ = manager.close(kept, EndReason::Error).await;
                Err(error)
            }
        }
    }
}

/// The Ctrl-Cs the process is sent, one message per signal.
///
/// A typed Ctrl-C is a keypress here, so what arrives on this channel is a signal:
/// without a handler for it the process would end by the default one, with the
/// terminal in raw mode and the session still open. A process that cannot watch
/// for the signal is one the default handler already ends, which is where it was.
fn watch_interrupt() -> tokio::sync::mpsc::UnboundedReceiver<()> {
    let (sent, received) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        #[cfg(unix)]
        let mut signals = {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::interrupt()) {
                Ok(signals) => signals,
                Err(_) => return,
            }
        };
        loop {
            #[cfg(unix)]
            let arrived = signals.recv().await.is_some();
            #[cfg(not(unix))]
            let arrived = tokio::signal::ctrl_c().await.is_ok();
            if !arrived || sent.send(()).is_err() {
                return;
            }
        }
    });
    received
}

/// What a signal the process was sent asks the surface to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// Stop the turn it landed in.
    Interrupt,
    /// Leave, because the turn did not stop.
    Quit,
}

/// The signals sent to stop a turn, counted within the turn they land in.
///
/// The first one a turn is sent stops that turn; a second is a turn that will not
/// stop, and the surface leaves rather than waiting on it. The count belongs to
/// one turn: it starts again where a turn does, or the first signal of the next
/// turn would quit instead of stopping it.
#[derive(Default)]
struct Stops(u8);

impl Stops {
    /// The turn the surface is showing, before and after an event was folded: a
    /// turn the surface has moved on to is where the count starts again. A prompt
    /// typed while a turn runs only queues, so it is that turn's own start and not
    /// the keypress that puts it in line.
    fn reached(&mut self, was: Option<&TurnId>, now: Option<&TurnId>) {
        if was != now {
            self.0 = 0;
        }
    }

    /// What the signal that just arrived asks for.
    fn asked(&mut self) -> Ask {
        if self.0 == 0 {
            self.0 = 1;
            Ask::Interrupt
        } else {
            Ask::Quit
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
    commands: Vec<Arc<dyn SlashCommand>>,
    prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    terminal: Option<KeptTerminal>,
    keymap: Arc<Keymap>,
}

/// Prefer what the opened session's manager reports over the bootstrap handoff,
/// keeping the handoff for a manager that cannot say.
fn adopt(
    handoff: Handoff,
    manager: &dyn SessionManager,
    session: &Arc<dyn SessionHandle>,
) -> Handoff {
    let Handoff {
        commands,
        prompt_adornments,
        statuses,
        terminal,
        keymap,
    } = handoff;
    Handoff {
        commands: manager.slash_commands(session).unwrap_or(commands),
        prompt_adornments: manager
            .prompt_adornments(session)
            .unwrap_or(prompt_adornments),
        statuses: manager.statuses(session).unwrap_or(statuses),
        terminal,
        keymap,
    }
}

impl Interactive {
    /// Ask the manager's startup question in the prompt slot, before a session
    /// is opened. `true` takes the first choice; Esc and Ctrl-C decline.
    async fn startup(
        &self,
        manager: Arc<dyn SessionManager>,
        start: &FrontendStart,
        question: StartupQuestion,
        keymap: &Arc<Keymap>,
    ) -> Result<(bool, KeptTerminal)> {
        trace::install();
        let screen = Screen::enter().map_err(terminal_error)?;
        let terminal = tty().map_err(terminal_error)?;
        let mut app = App::new(start.model.clone().unwrap_or_default(), History::load());
        app.keymap = Arc::clone(keymap);
        app.set_theme(start.theme.clone());
        app.asking(question);
        let shared = Shared::new(app, screen, terminal, None, Vec::new(), Vec::new(), manager);
        shared.set_statuses(self.statuses.get().cloned().unwrap_or_default());
        let accept = shared.startup().await?;
        let (screen, terminal, keys) = shared.into_terminal();
        Ok((
            accept,
            KeptTerminal {
                screen,
                terminal,
                keys,
            },
        ))
    }

    /// Draw, fold, and answer keys until the surface quits.
    async fn attend(
        &self,
        manager: Arc<dyn SessionManager>,
        start: FrontendStart,
        warnings: Vec<String>,
        session: &mut Arc<dyn SessionHandle>,
        handoff: Handoff,
    ) -> Result<u8> {
        // The bootstrap handoff was built before the session opened; the opened
        // session's own plugins are what its first frame must show.
        let handoff = adopt(handoff, &*manager, session);

        // One read of the session says both what model it is on and where it
        // runs, and the second is the one a resume of another project's session
        // needs: the title belongs to the session, not to the directory `servo`
        // was typed in.
        let info = info_of(&**session).await;
        let model = asked(&**session, start.model.as_deref());

        // The view is rebuilt from the committed events, because the transcript
        // says what was said but not how each command ended or where its output
        // went. The replay `subscribe(Some(0))` starts with is already in hand, so
        // it is drained before the first frame; what follows arrives live.
        let mut stream = session.subscribe(Some(0)).await?;
        let mut app = App::new(model, History::load());
        app.keymap = Arc::clone(&handoff.keymap);
        app.set_theme(start.theme.clone());
        match &info {
            Some(info) => app.opened(&info.cwd),
            None => app.rooted(),
        }
        app.protected = protected(&**session);
        app.commands = start.commands;
        app.transcript = start.transcript;
        app.submit_while_running = start.submit_while_running;
        let folded = Instant::now();
        app.replay(drain(&mut stream), &warnings);
        app.effort = session.reasoning().effort;
        app.set_background_jobs(
            session
                .background()
                .map_or(0, |background| background.active_ids().len()),
        );
        // A task the command line named is the session's first turn, sent the way a
        // typed prompt is, so the surface opens on a turn already running rather than
        // on an empty transcript nobody asked it to wait for. It is sent before the
        // terminal is taken so the model starts working while it is being set up.
        if let Some(task) = start.task.as_deref() {
            // Sent without asking where the session belongs, so it is placed: a
            // session that has run a turn must not be moved to a worktree after it.
            app.placed = true;
            app.sent(task.to_owned());
            session.send(task).await?;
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
            Arc::clone(&manager),
        );
        shared.set_statuses(handoff.statuses);
        // The replay was folded before the surface existed, so the first frame
        // says how long that batch waited for a terminal to draw it in.
        shared.folded_at(folded);

        let mut signals = watch_interrupt();
        let mut stops = Stops::default();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut dirty = true;
        // Watching the session go idle is what lets the surface leave a turn whose
        // finish event it will never see: a log write that fails once is latched,
        // and the actor stays silent about the turn it could not record. The probe
        // is polled rather than awaited so the fold keeps draining while a turn runs.
        let mut monitor = Monitor::default();
        // The answer a floated box is waiting on, polled here rather than inside the
        // command that floated it: that command is awaited by this loop, so the
        // session's events would not be read for as long as the answer took.
        let mut reply = Reply::default();

        // A failure from here on is a failure of a surface that is up, not of the
        // start: the session is open and has a log, so this is held until the
        // session is closed and its id printed rather than returned as a session
        // that never began, which would drop the only pointer to what the run kept.
        let failure = async {
            loop {
                if dirty {
                    // Taking the terminal back from a hook that panicked belongs to
                    // the draw rather than to the loop: a command prints and asks on
                    // its own, and those frames would otherwise land on the shell's
                    // screen in cooked mode.
                    shared.draw()?;
                    dirty = false;
                }
                if shared.app().quit {
                    break;
                }
                // A command the person ran is busy and is no turn: the session has
                // no outcome to report for it, so watching for one would end the
                // run as a turn that could not be reported on.
                //
                // Asked under one lock: the mutex is not reentrant, so a second
                // `shared.app()` in the same condition would wait for the first.
                let turn_running = {
                    let app = shared.app();
                    app.status.busy() && !app.person_running()
                };
                if turn_running && monitor.watching.is_none() {
                    monitor.watch(Arc::clone(session));
                }
                if monitor.watching.is_some() {
                    match monitor.settled() {
                        Some(Ok(outcome)) => {
                            // A turn whose closing event has already been folded is
                            // over: the surface saw it go idle, and draining for the
                            // quiet gap would hold the frame open for events it
                            // already has.
                            if shared.app().status.busy() {
                                absorb(&mut stream, &shared, Some(&outcome.turn_id)).await;
                            }
                            refresh_reasoning(&shared, &**session);
                            refresh_branch(&shared, &**session);
                            shared.app().finished(&outcome);
                            dirty = true;
                        }
                        Some(Err(_)) => {
                            // A turn the session cannot report an outcome for names no
                            // turn to stop at, so only what has already arrived is read.
                            absorb(&mut stream, &shared, None).await;
                            refresh_reasoning(&shared, &**session);
                            refresh_branch(&shared, &**session);
                            shared.app().unreported();
                            dirty = true;
                        }
                        None => {}
                    }
                }
                // A prompt a locked send left owed is stored on any pass that finds
                // the surface idle, not only the pass that saw a turn end: the flush
                // takes the lock without waiting, so a send that met another
                // session's write has to be tried again, and a command that ran
                // with no turn behind it has no turn ending to be tried on.
                if !shared.app().status.busy() {
                    shared.app().history.flush();
                }
                reply.follow(&shared);
                tokio::select! {
                    // Folded without a draw: a burst of deltas is one redraw on the
                    // next tick, not one redraw each.
                    item = stream.next() => match item {
                        Some(item) => {
                            // Read either side of the fold: a prompt typed while a
                            // turn runs queues, so only the turn the surface moved
                            // on to starts the signals over.
                            let was = shared.app().turn();
                            let refresh = touches_reasoning(&item);
                            shared.fold(item);
                            if refresh {
                                refresh_reasoning(&shared, &**session);
                            }
                            stops.reached(was.as_ref(), shared.app().turn().as_ref());
                        }
                        None => break,
                    },
                    event = shared.next_key() => match event {
                        Some(Input::Key(key)) => match pressed(&shared, key) {
                            Action::None => dirty = true,
                            Action::Send(line) => {
                                match deliver(&shared, &mut *session, &*manager, line).await? {
                                    Delivered::Sent => monitor.watch(Arc::clone(session)),
                                    Delivered::Moved(next) => {
                                        stream = next;
                                        // The turn being watched belonged to the
                                        // session that was just put away; the one
                                        // watched now is the replacement's.
                                        monitor = Monitor::default();
                                        monitor.watch(Arc::clone(session));
                                    }
                                    // No turn was started, so there is none to watch.
                                    Delivered::Held => {}
                                }
                                dirty = true;
                            }
                            Action::Steer(line) => {
                                // Booked after the answer rather than before it, as
                                // a send is: the answer says which dock the line
                                // waits in, because a turn that had already decided
                                // its last reply cannot take it.
                                let wire = shared.app().wire(&line);
                                let delivery = session.steer(&wire).await?;
                                shared.app().delivered(line, &delivery);
                                monitor.watch(Arc::clone(session));
                                dirty = true;
                            }
                            Action::Edit => {
                                let draft = shared.app().input.draft().text;
                                match shared.edit(&draft).await {
                                    Ok(Edited::Saved(text)) => shared.app().edited(text),
                                    // The draft is as it was, and the person is told
                                    // why, because the editor closing would otherwise
                                    // look like the keypress did nothing.
                                    Ok(Edited::Failed(why)) => shared
                                        .app()
                                        .warning(format!("{why}, so the line is as it was")),
                                    Err((problem, hint)) => shared.app().report(problem, hint),
                                }
                                dirty = true;
                            }
                            Action::Shell(command) => {
                                // Its block comes from the events the session commits
                                // for it, and there is no turn to watch: the command
                                // ending is what returns the surface to idle.
                                //
                                // Where the session belongs is settled first, as a
                                // first prompt would: a command run in the checkout
                                // the surface started in, before a first prompt moved
                                // the session into a worktree, would leave its output
                                // in a session the prompt is not sent to.
                                let placed = match settle_placement(&shared, session, &*manager)
                                    .await?
                                {
                                    Settled::Held(problem) => {
                                        shared.app().unsent(format!("!{command}"), problem);
                                        false
                                    }
                                    Settled::Moved(next) => {
                                        stream = next;
                                        monitor = Monitor::default();
                                        true
                                    }
                                    Settled::Kept | Settled::AlreadyPlaced => true,
                                };
                                if placed && let Err(error) = session.run_shell(&command).await {
                                    shared.app().report(error.to_string(), None);
                                }
                                dirty = true;
                            }
                            Action::Slash(line) => {
                                echo(&shared, &line);
                                let ran = if slash_is_cancellable(&shared, &line) {
                                    slash_cancellable(&shared, session, &line, &mut signals).await
                                } else {
                                    slash_while_running(&shared, session, &line).await
                                };
                                if let Some((next, said)) = ran {
                                    stream =
                                        switch(&shared, &mut *session, next, said, &*manager).await?;
                                    // The turn being watched belonged to the session
                                    // that was just put away.
                                    monitor = Monitor::default();
                                }
                                // A `/reload` can change what the sandbox protects, and a
                                // mention is kept from what it protects.
                                shared.app().protected = protected(&**session);
                                // What the command asked to send goes to the session
                                // now on screen, the way a typed line would, placement
                                // included: a skill submitted as the first thing typed
                                // must settle where the session belongs too, or the
                                // next typed prompt would ask again and could move the
                                // session out from under the turn just sent.
                                let submitted = shared.take_submitted();
                                if let Some(next) = send_command_turns(
                                    &shared,
                                    session,
                                    &*manager,
                                    &mut monitor,
                                    submitted,
                                    &line,
                                )
                                .await?
                                {
                                    stream = next;
                                }
                                dirty = true;
                            }
                            Action::InlineSkills {
                                line,
                                skills,
                                steer,
                            } => {
                                // The line is what was typed, with any files it named
                                // shown beside it, and what the session receives is the
                                // loaded skills with the line as their arguments.
                                let wired = shared.app().wire(&line);
                                let suffix = wired
                                    .strip_prefix(&line)
                                    .unwrap_or_default()
                                    .to_owned();
                                let files = crate::mention::split(&wired)
                                    .map(|(_, files)| files)
                                    .unwrap_or_default();
                                shared.app().slashed_with(&line, files.clone());
                                let loaded =
                                    inline_skills_loaded(&shared, session, &skills).await;
                                let sent = match loaded {
                                    Some(turns) if !turns.is_empty() => {
                                        let turn = format!(
                                            "{}{suffix}",
                                            crate::app::inline_skill_turn(&turns, &line)
                                        );
                                        send_inline_skill_turn(
                                            &shared,
                                            session,
                                            &*manager,
                                            &mut monitor,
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
                                        shared.app().discard_mention_notes(&line);
                                        None
                                    }
                                };
                                if let Some(next) = sent {
                                    stream = next;
                                }
                                dirty = true;
                            }
                            Action::Interrupt => {
                                session.interrupt().await?;
                                dirty = true;
                            }
                            Action::Quit => {
                                shared.app().quit = true;
                            }
                            Action::Resolve(id, decision) => {
                                // Refused only when the request is no longer
                                // pending, which the reader should know.
                                if let Err(error) = session.resolve_approval(&id, decision).await {
                                    shared.app().failed(error.to_string(), None);
                                }
                                dirty = true;
                            }
                            Action::ResolveQuestion(id, reply) => {
                                if let Err(error) = session.resolve_question(&id, reply).await {
                                    shared.app().failed(error.to_string(), None);
                                }
                                dirty = true;
                            }
                            Action::ForceStop => {
                                let background = session.background();
                                if let Some(background) = background
                                    && let Err(error) = background.stop_all().await
                                {
                                    shared.app().report(
                                        format!("could not force-stop background jobs: {error}"),
                                        None,
                                    );
                                }
                                refresh_background(&shared, &**session);
                                dirty = true;
                            }
                        },
                        Some(Input::Paste(text)) => {
                            shared.app().paste(&text);
                            dirty = true;
                        }
                        // The wheel moves the transcript, and only that: a click
                        // is not a thing this surface has a target for.
                        Some(Input::Mouse(mouse)) => {
                            shared.app().wheel(&mouse);
                            dirty = true;
                        }
                        // A different size is a different transcript: the terminal
                        // keeps nothing and the next draw lays it out again.
                        Some(Input::Resize(_, _)) => dirty = true,
                        // The stream is over: there is no key left to route, and a
                        // redraw on a stream that stays ready would spin.
                        None => break,
                        Some(_) => dirty = true,
                    },
                    // The answer to a box a command floated. The turn behind it is
                    // still being read and drawn by the arms around this one.
                    landed = reply.landed(), if reply.is_waiting() => {
                        shared.app().landed(landed);
                        dirty = true;
                    }
                    // A Ctrl-C the process was sent rather than typed: raw mode
                    // turns a typed one into a keypress, so this is a supervisor's or
                    // a `kill`. Stopping the turn is what a typed one does; a second
                    // ends the surface on the ordinary path, so a turn that will not
                    // stop is still something the user can leave with the terminal
                    // given back.
                    arrived = signals.recv() => {
                        if arrived.is_none() {
                            break;
                        }
                        if stops.asked() == Ask::Interrupt {
                            session.interrupt().await?;
                            dirty = true;
                        } else {
                            shared.app().quit = true;
                        }
                    }
                    _ = tick.tick() => {
                        refresh_background(&shared, &**session);
                        shared.app().spin();
                        dirty = true;
                    }
                }
            }
            Ok::<(), Error>(())
        }
        .await
        .err();

        // A turn that ended while the loop was busy elsewhere — a command being
        // awaited, a `/resume` picker open — landed in the stream and not in the
        // app, because nothing was reading. Folded before the close reason is
        // chosen: `/quit` straight after such a turn must not close the turn
        // before it, and a turn that failed must not exit 0.
        for item in drain(&mut stream) {
            shared.app().apply(item);
        }

        // Only a turn still running has an outcome to wait for; waiting on an idle
        // session would wait for a turn that nobody is going to start. Leaving on
        // `/quit` waits for nothing either: closing the session cancels the turn, so
        // waiting here would hold the screen for as long as the reply takes.
        //
        // A session that cannot be asked leaves the turn unreported rather than
        // reading as one that went well: the surface is about to exit on that answer.
        let left = shared.app().quit;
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
        let busy = failure.is_none()
            && match session.wait_idle().now_or_never() {
                Some(Ok(outcome)) => {
                    shared.app().finished(&outcome);
                    false
                }
                Some(Err(_)) => false,
                None => true,
            };
        if !left && busy {
            let outcome = match monitor.watching.take() {
                Some(watching) => watching.await,
                None => session.wait_idle().await,
            };
            match outcome {
                Ok(outcome) => {
                    absorb(&mut stream, &shared, Some(&outcome.turn_id)).await;
                    refresh_reasoning(&shared, &**session);
                    shared.app().finished(&outcome);
                }
                Err(_) => {
                    absorb(&mut stream, &shared, None).await;
                    refresh_reasoning(&shared, &**session);
                    shared.app().unreported();
                }
            }
        }
        // The prompt a locked send left owed is stored now if it can be: this is
        // the last moment the session exists to recall it.
        shared.app().history.flush();
        // A surface that failed has no turn it can report as well run, whatever the
        // fold thought of the last one before it went.
        let reason = match failure {
            Some(_) => TurnReason::Error,
            None => last_turn(left, busy, shared.app().last),
        };
        let id = session.id();
        let closed = manager
            .close(Arc::clone(session), end_reason(reason))
            .await
            .err();
        // Closing can write the record the run was waiting on: a send followed
        // straight by `/quit` reaches the close before the surface has folded
        // `session.created`, and a run that kept a session has to say where it is.
        for item in drain(&mut stream) {
            shared.app().apply(item);
        }
        let committed = shared.app().committed;
        // The terminal is the user's again before anything is said, because what is
        // said is printed under the surface rather than into it: a diagnostic printed
        // while the alternate screen is up is drawn over and then wiped by the drop.
        drop(shared);
        if let Some(error) = &failure {
            eprintln!("{}", notice::error(error));
        }
        Ok(finish(&id, committed, reason, closed.as_ref()))
    }
}

/// What a surface that has stopped drawing reports, and what the build exits with.
///
/// A close that failed left the log without the `session.ended` a resume reads, so
/// this run's record is short. That is a failure of this run, not of the process
/// starting, so it is said and counted rather than raised: an error out of here
/// reads as a surface that never appeared, and drops the resume line that is the
/// only pointer to what the session did keep.
fn finish(id: &SessionId, committed: bool, reason: TurnReason, closed: Option<&Error>) -> u8 {
    if let Some(error) = closed {
        eprintln!(
            "{}",
            notice::error(format_args!("the session could not be closed: {error}"))
        );
        eprintln!(
            "{}",
            notice::hint("check that the session directory is writable, then run it again")
        );
    }
    // A session that committed nothing is one the store discards as it closes, so
    // the command that would bring it back names a directory that is already gone:
    // a parting line that cannot be followed is worse than none.
    if committed {
        eprintln!("{}", notice::resume(id));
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

/// Where a typed prompt went.
enum Delivered {
    /// To the session being shown.
    Sent,
    /// To the replacement the manager moved the session to, which is shown now
    /// and whose stream the loop reads from here on.
    Moved(EventStream),
    /// Nowhere: where the session belongs could not be settled.
    Held,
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
    Held(String),
}

/// Ask the manager where the session belongs, the one time a session's first
/// send must: switches `*session` in place on a move, and marks the app
/// placed either way except when it could not be settled, so a held send is
/// retried rather than silently abandoned.
async fn settle_placement(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    manager: &dyn SessionManager,
) -> Result<Settled> {
    if shared.app().placed {
        return Ok(Settled::AlreadyPlaced);
    }
    let settled = match manager.before_first_send(session).await {
        Err(error) => return Ok(Settled::Held(error.to_string())),
        Ok(Placed::Kept { note }) => {
            if let Some(note) = note {
                shared.app().said(&note);
            }
            Settled::Kept
        }
        Ok(Placed::Moved { opened, note }) => {
            // Printed, as `/new` prints what the manager said about opening a
            // session.
            let said = std::iter::once(note)
                .chain(opened.warnings)
                .map(Block::Output)
                .collect();
            Settled::Moved(switch(shared, session, opened.session, said, manager).await?)
        }
    };
    shared.app().placed = true;
    Ok(settled)
}

/// Send a typed prompt to the session being shown, asking the manager first
/// where the session belongs when it is the first prompt that session is sent.
async fn deliver(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    manager: &dyn SessionManager,
    line: String,
) -> Result<Delivered> {
    let moved = match settle_placement(shared, session, manager).await? {
        Settled::Held(problem) => {
            shared.app().unsent(line, problem);
            return Ok(Delivered::Held);
        }
        Settled::Moved(stream) => Some(stream),
        Settled::Kept | Settled::AlreadyPlaced => None,
    };
    // Recorded on the app the prompt is shown in, which a move has just replaced;
    // a fresh app from a move has none of its own, so clearing them is a no-op.
    shared.app().clear_startup_warnings();
    shared.app().sent(line.clone());
    let wire = shared.app().wire(&line);
    session.send(&wire).await?;
    Ok(moved.map_or(Delivered::Sent, Delivered::Moved))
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
                format!("there is no `/{name}`"),
                Some("/help lists what this build has".to_owned()),
            );
            let _ = shared.draw();
            return None;
        };
        if let Some(said) = caught(name, command.run("", shared, Arc::clone(session))).await {
            shared.app().failed(said, None);
            shared.take_submitted();
            let _ = shared.draw();
            return None;
        }
        let submitted = shared.take_submitted();
        if submitted.is_empty() {
            shared
                .app()
                .failed(format!("`/{name}` loaded but sent nothing to answer"), None);
            let _ = shared.draw();
            return None;
        }
        turns.extend(submitted);
    }
    if turns.is_empty() {
        shared
            .app()
            .failed("the skills loaded sent nothing to answer", None);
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
    manager: &dyn SessionManager,
    monitor: &mut Monitor,
    submitted: Vec<String>,
    line: &str,
) -> Result<Option<EventStream>> {
    if submitted.is_empty() {
        return Ok(None);
    }
    let moved = match settle_placement(shared, session, manager).await {
        Ok(Settled::Moved(next)) => {
            *monitor = Monitor::default();
            Some(next)
        }
        Ok(Settled::Held(problem)) => {
            shared.app().discard_mention_notes(line);
            shared.app().failed(problem, None);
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
        if let Err(error) = session.send(&turn).await {
            shared.app().discard_mention_notes(line);
            return Err(error);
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
    manager: &dyn SessionManager,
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
    let moved = match settle_placement(shared, session, manager).await {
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
        Ok(Settled::Held(problem)) => {
            shared.app().discard_mention_notes(line);
            shared.app().failed(problem, None);
            return Ok(None);
        }
        Err(error) => {
            shared.app().discard_mention_notes(line);
            return Err(error);
        }
    };
    if steer {
        let delivery = match session.steer(&turn).await {
            Ok(delivery) => delivery,
            Err(error) => {
                shared.app().discard_mention_notes(line);
                return Err(error);
            }
        };
        shared.app().delivered(line.to_owned(), &delivery);
    } else {
        shared.app().clear_startup_warnings();
        shared.app().sent_by_command(line.to_owned());
        if let Err(error) = session.send(&turn).await {
            shared.app().discard_mention_notes(line);
            return Err(error);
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
    let Some(command) = shared.find(&name) else {
        shared.app().failed(
            format!("there is no `/{name}`"),
            Some("/help lists what this build has".to_owned()),
        );
        let _ = shared.draw();
        return None;
    };
    // The keybinds screen is the surface's own, so the surface runs it: a command
    // reaches the terminal only through `FrontendServices`, which has no screen to
    // open, and adding one would put this surface's view in the plugin contract.
    if name == commands::KEYBINDS {
        if let Err(error) = shared.keybinds(args).await {
            shared.app().failed(error.to_string(), None);
        }
        let _ = shared.draw();
        return None;
    }
    let before = shared.app().blocks.len();
    if let Some(said) = caught(&name, command.run(args, shared, Arc::clone(session))).await {
        shared.app().failed(said, None);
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
    let (name, _) = route(line);
    // A line that names no command is shown, so the refusal under it has
    // something to refer to.
    let shown = shared.find(&name).is_none_or(|command| command.echoed());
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

/// [`slash`] for a command that cannot be cancelled.
///
/// The screen keeps its clock and redraws while the command runs, so a command
/// blocked on the keychain shows that wait and keeps its mark turning. Keys are
/// left alone: a command that asks may read them through the surface itself.
async fn slash_while_running(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let ticking = async {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            shared.app().spin();
            let _ = shared.draw();
        }
    };
    race(slash(shared, session, line), ticking)
        .await
        .expect("the tick loop never ends")
}

/// [`slash`] for a command that says it can be cancelled.
///
/// The command is not the only thing the surface waits on any more: the loop that
/// would read keys is not running while it is awaited, so this one does, and redraws
/// on the tick so the screen does not freeze. Esc or Ctrl-C (or the process being sent
/// an interrupt) drops the command and says nothing changed. Every other key typed
/// meanwhile is ignored, not queued and not applied: the prompt is not being edited,
/// and replaying keys afterwards would act on a line the person typed blind. A cancellable
/// command does not read keys of its own, so nothing competes for them.
async fn slash_cancellable(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
    signals: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, _) = route(line);
    shared
        .app()
        .remark(format!("`/{name}` is running; Esc cancels it"));
    let _ = shared.draw();
    let waiting = async {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                event = shared.next_key() => match event {
                    Some(input) if cancels(&input) => return,
                    Some(Input::Resize(_, _)) => {
                        let _ = shared.draw();
                    }
                    Some(_) => {}
                    // The terminal is gone: nothing will ever answer, so stop waiting.
                    None => return,
                },
                arrived = signals.recv() => {
                    // A signal is an interrupt, which is what Ctrl-C asks for here;
                    // a closed channel never wakes again, so it must not spin.
                    if arrived.is_some() {
                        return;
                    }
                    std::future::pending::<()>().await;
                }
                _ = tick.tick() => {
                    shared.app().spin();
                    let _ = shared.draw();
                }
            }
        }
    };
    if let Some(ran) = race(slash(shared, session, line), waiting).await {
        return ran;
    }
    shared
        .app()
        .remark(format!("`/{name}` was cancelled; nothing was changed"));
    let _ = shared.draw();
    None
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
) -> Option<String> {
    match std::panic::AssertUnwindSafe(ran).catch_unwind().await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(payload) => Some(format!("`/{name}` panicked: {}", panicked(&*payload))),
    }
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

/// Read how many background jobs the session has running and show it.
fn refresh_background(shared: &Shared, session: &dyn SessionHandle) {
    let count = session
        .background()
        .map_or(0, |background| background.active_ids().len());
    shared.app().set_background_jobs(count);
}

/// Put `next` up in place of the session the surface was showing, and give back
/// the stream that continues where its log already got to.
async fn switch(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    next: Arc<dyn SessionHandle>,
    said: Vec<Block>,
    manager: &dyn SessionManager,
) -> Result<EventStream> {
    let info = info_of(&*next).await;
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
    // A session that has run no turn has no log to say where it works, and one
    // made in a new worktree does not work where the surface was started.
    let cwd = info
        .as_ref()
        .map(|info| info.cwd.clone())
        .or_else(|| next.cwd().map(|dir| dir.display().to_string()));
    match &cwd {
        Some(cwd) => app.opened(cwd),
        None => app.rooted(),
    }
    app.protected = protected(&*next);
    apply_presentation(&mut app, manager, cwd.as_deref());
    app.replay(drain(&mut stream), &[]);
    app.effort = next.reasoning().effort;
    app.set_background_jobs(
        next.background()
            .map_or(0, |background| background.active_ids().len()),
    );
    app.blocks.extend(said);
    // Installed before the app goes up, which takes its completion list from
    // whatever is installed.
    if let Some(commands) = manager.slash_commands(&next) {
        shared.replace_slash_commands(commands);
    }
    if let Some(adornments) = manager.prompt_adornments(&next) {
        shared.replace_prompt_adornments(adornments);
    }
    if let Some(statuses) = manager.statuses(&next) {
        shared.replace_statuses(statuses);
    }
    let old = std::mem::replace(session, next);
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
    let reason = ended_as(&*old).await;
    // A switch that served something is not undone by failing to close what it
    // left, but the replacement is where anyone would look for the failure: the
    // old session's hooks or its log did not finish, and the new one is running.
    if let Err(error) = manager.close(old, reason).await {
        shared
            .app()
            .warning(format!("the previous session could not be closed: {error}"));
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

/// Apply the destination workspace's presentation settings to a switched session.
fn apply_presentation(app: &mut App, manager: &dyn SessionManager, cwd: Option<&str>) {
    let presentation =
        cwd.map_or_else(Default::default, |cwd| manager.presentation(Path::new(cwd)));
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

/// What the session's log says about the session itself: its model, and the
/// workspace it runs in.
async fn info_of(session: &dyn SessionHandle) -> Option<SessionInfo> {
    session.snapshot().await.ok()?.session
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

/// How a session being left ended, for the hooks it still has to run.
async fn ended_as(session: &dyn SessionHandle) -> EndReason {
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
        Err(_) => {
            let reason = session
                .snapshot()
                .await
                .ok()
                .and_then(|snapshot| snapshot.turns.last().and_then(|turn| turn.reason));
            reason.map_or(EndReason::Completed, end_reason)
        }
    }
}

/// How a turn ended, as the session it ended is closed.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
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
    }
}

/// Open the session the start describes, resuming when it named one.
async fn open(manager: &dyn SessionManager, start: &FrontendStart, here: &Path) -> Result<Opened> {
    match &start.resume {
        Some(target) => {
            // The model goes in the resume rather than after it: it is applied
            // before the stored provider is set up, so a session whose provider
            // was removed still opens on the model that was named.
            let mut opts = ResumeOpts::new(target.clone(), here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            // The manager's own answer goes on unchanged: a resume that found
            // nothing says so, and a session another process holds or a stored
            // provider that will not load is a different problem that calling
            // either of them "no session to resume" would point away from. The
            // phrase itself lives in the manager, which this crate cannot name
            // across the plugin boundary, so nothing here may reword it.
            manager.resume(opts).await
        }
        None => {
            let mut opts = CreateOpts::none().with_cwd(here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            manager.create(opts).await
        }
    }
}

/// The directory a session is opened in, which is the one the process runs in.
pub(crate) fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row and files of an inline-skill line, in order, with the files it named.
    fn inline_rows(shared: &Shared, line: &str) -> Vec<Vec<String>> {
        shared
            .app()
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::User { text, files, .. } if text == line => Some(
                    files
                        .iter()
                        .map(|file| format!("{}:{}", file.path, file.lines))
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }

    /// A move keeps the line an inline skill loaded from with its files and
    /// mention notes on the replacement app, and sends the turn to the replacement.
    #[tokio::test]
    async fn an_inline_skill_turn_moved_to_a_new_session_keeps_its_row_files_and_notes() {
        let original = Taking::named("original");
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(
            Arc::clone(&replacement),
            "working in a new worktree",
            &[],
        )]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = original.clone();
        let line = "use /okf on @notes.txt";
        let files = vec![crate::mention::Mentioned {
            path: "notes.txt".to_owned(),
            lines: 3,
        }];
        shared.app().slashed_with(line, files.clone());
        shared
            .app()
            .restore_mention_notes(line, vec!["read as text".to_owned()]);
        let mut monitor = Monitor::default();

        let next = send_inline_skill_turn(
            &shared,
            &mut session,
            &*manager,
            &mut monitor,
            InlineSkillTurn {
                turn: "<skill name=\"okf\">\nfollow the format\n</skill>".to_owned(),
                line,
                files,
                steer: false,
            },
        )
        .await
        .expect("the inline skill turn is sent");

        assert!(next.is_some(), "the replacement's stream is returned");
        assert_eq!(session.id(), replacement.id(), "the replacement is shown");
        assert_eq!(
            replacement.sent(),
            ["<skill name=\"okf\">\nfollow the format\n</skill>"]
        );
        assert!(original.sent().is_empty(), "the original was sent nothing");
        assert_eq!(
            inline_rows(&shared, line),
            [vec!["notes.txt:3".to_owned()]],
            "the line is shown once on the replacement with its file"
        );
        assert_eq!(
            shared.app().take_mention_notes(line),
            ["read as text"],
            "what was said about the line's mentions follows it"
        );
    }

    /// A kept or already placed inline-skill turn sends and keeps its notes
    /// without showing its row a second time.
    #[tokio::test]
    async fn a_kept_inline_skill_turn_keeps_its_row_once_and_its_notes() {
        for already_placed in [false, true] {
            let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
            let shared = surface(&manager, None);
            shared.app().placed = already_placed;
            let original = Taking::named("original");
            let mut session: Arc<dyn SessionHandle> = original.clone();
            let line = "use /okf on @notes.txt";
            let files = vec![crate::mention::Mentioned {
                path: "notes.txt".to_owned(),
                lines: 3,
            }];
            shared.app().slashed_with(line, files.clone());
            shared
                .app()
                .restore_mention_notes(line, vec!["read as text".to_owned()]);
            let mut monitor = Monitor::default();

            send_inline_skill_turn(
                &shared,
                &mut session,
                &*manager,
                &mut monitor,
                InlineSkillTurn {
                    turn: "turn".to_owned(),
                    line,
                    files,
                    steer: false,
                },
            )
            .await
            .expect("the inline skill turn is sent");

            assert_eq!(
                original.sent(),
                ["turn"],
                "already placed: {already_placed}"
            );
            assert_eq!(
                inline_rows(&shared, line),
                [vec!["notes.txt:3".to_owned()]],
                "already placed: {already_placed}"
            );
            assert_eq!(
                shared.app().take_mention_notes(line),
                ["read as text"],
                "already placed: {already_placed}"
            );
        }
    }

    /// A placement that could not be settled discards the mention notes and
    /// sends nothing.
    #[tokio::test]
    async fn a_held_inline_skill_turn_discards_its_notes_and_sends_nothing() {
        let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();
        let line = "use /okf on @notes.txt";
        shared.app().slashed_with(line, Vec::new());
        shared
            .app()
            .restore_mention_notes(line, vec!["read as text".to_owned()]);
        let mut monitor = Monitor::default();

        let next = send_inline_skill_turn(
            &shared,
            &mut session,
            &*manager,
            &mut monitor,
            InlineSkillTurn {
                turn: "turn".to_owned(),
                line,
                files: Vec::new(),
                steer: false,
            },
        )
        .await
        .expect("a held placement is reported on the surface");

        assert!(next.is_none());
        assert!(original.sent().is_empty(), "nothing was sent");
        assert!(
            shared.app().take_mention_notes(line).is_empty(),
            "what was said about a line that never became a turn is dropped"
        );
        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. } if problem == "git failed"
            )),
            "the placement failure is shown"
        );
    }

    /// A steered inline-skill turn goes through steer, and a session that queues
    /// it as a turn of its own puts the line in the queue.
    #[tokio::test]
    async fn a_steered_inline_skill_turn_uses_steer_and_shows_where_it_was_delivered() {
        let turn = TurnId::new("t1");
        let session = Taking::delivering("original", Delivery::Steered(turn.clone()));
        let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
        let shared = surface(&manager, None);
        let mut handle: Arc<dyn SessionHandle> = session.clone();
        let line = "use /okf on @notes.txt";
        shared.app().slashed_with(line, Vec::new());
        shared
            .app()
            .restore_mention_notes(line, vec!["read as text".to_owned()]);
        let mut monitor = Monitor::default();

        send_inline_skill_turn(
            &shared,
            &mut handle,
            &*manager,
            &mut monitor,
            InlineSkillTurn {
                turn: "turn".to_owned(),
                line,
                files: Vec::new(),
                steer: true,
            },
        )
        .await
        .expect("the inline skill turn is steered");

        assert_eq!(session.steered(), ["turn"]);
        assert!(session.sent().is_empty(), "steer does not send a turn");
        assert_eq!(shared.app().steering.len(), 1);
        assert_eq!(shared.app().steering[0].text, line);
        assert_eq!(shared.app().steering[0].turn, turn);
        assert_eq!(shared.app().take_mention_notes(line), ["read as text"]);

        let queued = Taking::delivering("queued", Delivery::Queued(TurnId::new("t2")));
        let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
        let shared = surface(&manager, None);
        let mut handle: Arc<dyn SessionHandle> = queued.clone();
        shared.app().slashed_with(line, Vec::new());
        shared
            .app()
            .restore_mention_notes(line, vec!["read as text".to_owned()]);

        send_inline_skill_turn(
            &shared,
            &mut handle,
            &*manager,
            &mut monitor,
            InlineSkillTurn {
                turn: "turn".to_owned(),
                line,
                files: Vec::new(),
                steer: true,
            },
        )
        .await
        .expect("a queued inline skill turn is accepted");

        assert_eq!(queued.steered(), ["turn"]);
        assert!(
            queued.sent().is_empty(),
            "the queued turn is shown, not sent"
        );
        assert_eq!(shared.app().queued, [line], "the line waits in the dock");
        assert!(shared.app().steering.is_empty());
        assert_eq!(shared.app().take_mention_notes(line), ["read as text"]);
    }

    /// A command that panics is a line in the transcript, not an unwind through
    /// the loop that closes the session: the surface is still there to say so.
    #[tokio::test]
    async fn a_command_that_panics_is_said_rather_than_unwound() {
        let said = caught("boom", async { panic!("it fell over") }).await;
        assert_eq!(
            said.as_deref(),
            Some("`/boom` panicked: it fell over"),
            "the surface says what the command did"
        );
        let said = caught("quiet", async { Ok(()) }).await;
        assert_eq!(said, None, "a command that worked says nothing of its own");
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Input {
        Input::Key(KeyEvent::new(code, modifiers))
    }

    /// Esc and Ctrl-C end the wait for a cancellable command, and nothing else does:
    /// not another key, not Ctrl-C's neighbours, not a key going back up.
    #[test]
    fn only_escape_and_ctrl_c_cancel_a_command() {
        assert!(cancels(&key(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(cancels(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)));

        for other in [
            key(KeyCode::Char('c'), KeyModifiers::NONE),
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            key(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ),
            key(KeyCode::Enter, KeyModifiers::NONE),
            key(KeyCode::Esc, KeyModifiers::SHIFT),
            Input::Resize(80, 24),
            Input::Paste("c".to_owned()),
        ] {
            assert!(!cancels(&other), "{other:?}");
        }
        let mut released = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        released.kind = KeyEventKind::Release;
        assert!(
            !cancels(&Input::Key(released)),
            "a key going up is not a press"
        );
    }

    /// Flags that the future holding it was dropped.
    struct Dropped(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A cancel drops the command where it waits: nothing after its `await` runs, and
    /// whatever it held is released, which is how the summarizer behind it is stopped.
    #[tokio::test]
    async fn a_cancel_drops_the_command_mid_wait() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (held, ran) = (Dropped(Arc::clone(&dropped)), Arc::clone(&finished));
        let command = async move {
            let _held = held;
            std::future::pending::<()>().await;
            ran.store(true, std::sync::atomic::Ordering::SeqCst);
        };

        let outcome = race(command, async {}).await;

        assert!(outcome.is_none(), "a cancel gives no outcome");
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!finished.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// A command that finishes first returns what it returned, and the cancel that
    /// was never heard is simply dropped.
    #[tokio::test]
    async fn a_command_that_finishes_first_returns_its_outcome() {
        let outcome = race(async { 7 }, std::future::pending::<()>()).await;
        assert_eq!(outcome, Some(7));
    }

    /// A signal stops the turn it lands in, and only a second one in the same turn
    /// quits: a prompt sent after one was stopped gets its own first signal.
    #[test]
    fn a_signal_stops_the_turn_it_lands_in_and_not_the_next() {
        let mut stops = Stops::default();
        let first = TurnId::from("t1".to_owned());
        let next = TurnId::from("t2".to_owned());
        stops.reached(None, Some(&first));
        assert_eq!(stops.asked(), Ask::Interrupt);
        assert_eq!(stops.asked(), Ask::Quit);
        stops.reached(Some(&first), Some(&next));
        assert_eq!(stops.asked(), Ask::Interrupt);
    }
    use servo_agent_sdk::{
        ChildSpec, Delivery, FrontendServices, ListFilter, Listing, ModelInfo, Placed,
        ResumeTarget, Spawned,
    };
    use servo_agent_sdk::{
        SessionId, SessionInfo, SessionSnapshot, Sha256Hex, TurnId, TurnReason, TurnRecord,
    };

    /// The name is matched without the case it was typed in, so `/Help` finds
    /// `/help`, and the rest of the line arrives as an argument with its own
    /// whitespace already trimmed.
    #[test]
    fn a_line_splits_into_a_name_and_its_arguments() {
        assert_eq!(route("/help"), ("help".to_owned(), ""));
        assert_eq!(route("  /Help  "), ("help".to_owned(), ""));
        assert_eq!(route("/model gpt-5"), ("model".to_owned(), "gpt-5"));
        assert_eq!(route("/resume   abc  "), ("resume".to_owned(), "abc"));
        assert_eq!(route("/"), ("".to_owned(), ""));
    }

    /// A prompt typed while a turn runs is queued, not started: folding events of
    /// the turn already running keeps its count, and only the queued prompt's own
    /// turn starts it again. Otherwise its first signal would quit the surface.
    #[test]
    fn a_queued_prompt_starts_the_count_at_its_own_turn() {
        let mut stops = Stops::default();
        let running = TurnId::from("t1".to_owned());
        let queued = TurnId::from("t2".to_owned());
        stops.reached(None, Some(&running));
        assert_eq!(stops.asked(), Ask::Interrupt);
        // The prompt was typed here, and the running turn goes on saying things.
        stops.reached(Some(&running), Some(&running));
        assert_eq!(stops.asked(), Ask::Quit);
        // The queued turn's own start is where a signal stops it instead.
        stops.reached(Some(&running), Some(&queued));
        assert_eq!(stops.asked(), Ask::Interrupt);
        assert_eq!(stops.asked(), Ask::Quit);
    }

    /// Leaving mid-turn is leaving, not waiting: the turn is abandoned, and the
    /// session is closed as interrupted rather than as completed.
    #[test]
    fn a_quit_mid_turn_is_an_interrupted_turn() {
        assert_eq!(
            last_turn(true, true, None),
            TurnReason::Interrupted,
            "the turn was abandoned"
        );
        assert_eq!(
            last_turn(true, false, None),
            TurnReason::Completed,
            "an idle session has no turn to abandon"
        );
        assert_eq!(
            last_turn(false, true, Some(TurnReason::Stopped)),
            TurnReason::Stopped,
            "a turn that ended says how"
        );
        assert_eq!(
            last_turn(true, true, Some(TurnReason::Completed)),
            TurnReason::Interrupted,
            "a second turn left running is not the first turn's success"
        );
        assert_eq!(
            last_turn(false, true, Some(TurnReason::Error)),
            TurnReason::Error
        );
    }

    /// A turn that ended is closed on the outcome the session reports, not on the
    /// log: a finish that never reached the log leaves the folded log behind, and
    /// a session switched away from after that is not a success. A session that
    /// has ended no turn here answers with nothing to close on, so the log it was
    /// resumed from answers instead.
    #[tokio::test]
    async fn a_switch_closes_on_the_turn_that_ended_not_the_log() {
        let ended = |outcome: Option<TurnReason>, logged: Option<TurnReason>| {
            Finished::ended(outcome, logged)
        };
        assert_eq!(
            ended_as(&ended(Some(TurnReason::Error), Some(TurnReason::Completed))).await,
            EndReason::Error,
            "the log did not get the finish, and the turn still failed"
        );
        assert_eq!(
            ended_as(&ended(None, Some(TurnReason::Stopped))).await,
            EndReason::Completed,
            "a resume that ran no turn closes on the last one it had"
        );
        assert_eq!(
            ended_as(&ended(None, None)).await,
            EndReason::Completed,
            "a session with no turn at all has nothing to call a failure"
        );
    }

    /// The row that shows the model reads the session's own answer, which exists
    /// before any turn is committed: a session that has sent none has no
    /// `session.created` in its log, and the model it would use is still a fact.
    /// A handle that cannot answer falls back to the one the command line named.
    #[test]
    fn the_model_a_session_would_ask_outlives_its_empty_log() {
        let fresh = Finished::ended_with(None, None, "anthropic/claude-sonnet-5");
        assert_eq!(
            asked(&fresh, Some("gpt-5")),
            "anthropic/claude-sonnet-5",
            "the session's own answer beats the command line's"
        );
        let muted = Finished::ended(None, None);
        assert_eq!(asked(&muted, Some("gpt-5")), "gpt-5");
        assert_eq!(asked(&muted, None), "", "nothing is named by either");
    }

    /// A session that answers about the last turn it ran and the last turn its log
    /// records, which a real session keeps in step until a write fails.
    struct Finished {
        outcome: Option<TurnReason>,
        logged: Option<TurnReason>,
        /// The model it would ask, which no committed turn has named yet.
        model: &'static str,
        /// What the log says the session itself is, when it says anything.
        info: Option<SessionInfo>,
    }

    impl Finished {
        /// A session whose log records the last turn it ran and the one it ended,
        /// and whose own answer about its model is `model`.
        fn ended_with(
            outcome: Option<TurnReason>,
            logged: Option<TurnReason>,
            model: &'static str,
        ) -> Self {
            Self {
                outcome,
                logged,
                model,
                info: None,
            }
        }

        /// A session whose log records the last turn it ran and the one it ended.
        fn ended(outcome: Option<TurnReason>, logged: Option<TurnReason>) -> Self {
            Self::ended_with(outcome, logged, "")
        }

        /// A session whose log says what it is on and where it runs.
        fn on(model: &str) -> Self {
            Self {
                info: Some(SessionInfo {
                    session_id: SessionId::new("finished"),
                    cwd: "/work".to_owned(),
                    model: model.to_owned(),
                    provider: "a".to_owned(),
                    api: "chat".to_owned(),
                    executor: "local".to_owned(),
                    servo_version: "0.0.0".to_owned(),
                    system_prompt_sha256: Sha256Hex::new("0".repeat(64)),
                    reasoning_effort: None,
                }),
                ..Self::ended(None, None)
            }
        }

        /// A session whose log says nothing about itself.
        fn quiet() -> Self {
            Self::ended(None, None)
        }
    }

    #[async_trait]
    impl SessionHandle for Finished {
        fn id(&self) -> SessionId {
            SessionId::new("finished")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("this session starts no children".into()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Other("this session takes no tasks".into()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Other("this session takes no input".into()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("this session streams nothing".into()))
        }

        fn model(&self) -> String {
            self.model.to_owned()
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot {
                session: self.info.clone(),
                turns: self
                    .logged
                    .map(|reason| TurnRecord {
                        turn_id: TurnId::new("turn"),
                        reason: Some(reason),
                    })
                    .into_iter()
                    .collect(),
                ..SessionSnapshot::default()
            })
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            self.outcome.map_or_else(
                || Err(Error::Invalid("no turn has ended here".into())),
                |reason| Ok(TurnOutcome::new(TurnId::new("turn"), reason, "")),
            )
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Other("this session stays on its model".into()))
        }
    }

    /// The surface exits with what `servo run` exits with for the same turn, so a
    /// script that checks the code does not have to know which surface ran.
    #[test]
    fn a_finished_turn_is_a_successful_exit() {
        assert_eq!(exit_code(TurnReason::Completed), 0);
        assert_eq!(exit_code(TurnReason::Stopped), 0);
        assert_eq!(exit_code(TurnReason::Interrupted), 3);
        assert_eq!(exit_code(TurnReason::Error), 1);
    }

    /// A stream answers that nothing is ready between its own events, so a drain
    /// that reads once, or stops at the first read that had to wait, leaves the
    /// rest of the turn behind — and the outcome settles what those events said.
    #[tokio::test]
    async fn a_turn_is_drained_past_the_reads_that_had_to_wait() {
        let items = vec![closing("t1"), closing("t2")];
        let mut stream: EventStream =
            Box::pin(futures::stream::iter(items).then(|item| async move {
                tokio::task::yield_now().await;
                item
            }));
        let deadline = tokio::time::Instant::now() + SETTLE;
        let mut read = 0;
        while next_before(&mut stream, deadline).await.is_some() {
            read += 1;
        }
        assert_eq!(read, 2, "both events were read, each one a wait later");
    }

    /// The drain ends at the event that closes the turn being settled: another
    /// turn's end, and anything else, is not the boundary.
    #[test]
    fn only_the_turn_that_ended_closes_the_drain() {
        assert!(closes_turn(&closing("t1"), Some(&turn("t1"))));
        assert!(!closes_turn(&closing("t2"), Some(&turn("t1"))));
        assert!(!closes_turn(&closing("t1"), None), "no turn to stop at");
    }

    /// A turn whose last events never arrive is given up on, so the surface
    /// leaves instead of waiting on a writer that cannot finish the turn.
    #[tokio::test]
    async fn a_turn_with_no_events_left_stops_the_drain() {
        let mut stream: EventStream = Box::pin(futures::stream::pending());
        let deadline = tokio::time::Instant::now() + SETTLE;
        assert!(next_before(&mut stream, deadline).await.is_none());
    }

    /// The events that can change the effective effort are the ones the loop
    /// refreshes from the session after folding; a delta or a tool finish is not
    /// one, and no refresh is spent on it.
    #[test]
    fn only_events_that_can_change_the_effort_ask_for_a_refresh() {
        let event = |payload| StreamItem::Event {
            event: Box::new(servo_agent_sdk::Event::committed(
                1,
                "1970-01-01T00:00:00.000Z",
                payload,
            )),
            queued_at: None,
        };
        assert!(touches_reasoning(&event(EventPayload::ReasoningChanged {
            reasoning_effort: None,
        })));
        assert!(touches_reasoning(&event(EventPayload::ModelChanged {
            provider: "a".to_owned(),
            model: "b".to_owned(),
            api: "chat".to_owned(),
        })));
        // A reload can move the model's default level without any override.
        assert!(touches_reasoning(&event(EventPayload::SessionReloaded {
            system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
            plugins: Vec::new(),
            api: None,
            executor: None,
            reasoning_effort_cleared: false,
        })));
        assert!(!touches_reasoning(&closing("t1")));
    }

    /// The end of a turn, as the stream writes it.
    fn closing(id: &str) -> StreamItem {
        StreamItem::Event {
            event: Box::new(servo_agent_sdk::Event::committed(
                1,
                "1970-01-01T00:00:00.000Z",
                EventPayload::TurnFinished {
                    turn_id: turn(id),
                    reason: TurnReason::Completed,
                    stopped_by: None,
                },
            )),
            queued_at: None,
        }
    }

    /// A turn, named the way the events name it.
    fn turn(id: &str) -> TurnId {
        TurnId::from(id.to_owned())
    }

    /// A close that failed is this run's failure, not the process's: the surface
    /// did appear, it ran, and the resume line it prints is the only pointer to
    /// what the log kept. A run that exits clean is reported as clean.
    #[test]
    fn a_close_that_failed_fails_the_run_rather_than_the_start() {
        let id = SessionId::from("s1".to_owned());
        let failed = servo_agent_sdk::Error::Other("the log is not writable".to_owned());
        assert_eq!(finish(&id, true, TurnReason::Completed, Some(&failed)), 1);
        assert_eq!(
            finish(&id, true, TurnReason::Completed, None),
            0,
            "a session that closed cleanly exits clean"
        );
        assert_eq!(
            finish(&id, true, TurnReason::Interrupted, Some(&failed)),
            3,
            "the turn's own reason still decides the code when it says more"
        );
    }

    /// A turn is closed as the reason it ended with, and a stopped turn is a turn
    /// that ran to a stop rather than a failure: what the session's end hooks are
    /// told is the difference between a `/stop` and a crash.
    #[test]
    fn a_turn_is_closed_as_the_reason_it_ended_with() {
        assert_eq!(end_reason(TurnReason::Completed), EndReason::Completed);
        assert_eq!(
            end_reason(TurnReason::Stopped),
            EndReason::Completed,
            "stopping a turn is not failing it"
        );
        assert_eq!(
            end_reason(TurnReason::Interrupted),
            EndReason::Interrupted,
            "a turn cut short is not one that finished"
        );
        assert_eq!(end_reason(TurnReason::Error), EndReason::Error);
    }

    /// A command that fails is a line in the transcript in its own words, so a
    /// `/model` that could not be taken says why rather than being swallowed.
    #[tokio::test]
    async fn a_command_that_fails_says_what_it_failed_with() {
        let said = caught("model", async {
            Err(Error::Other("no model is named `x/y`".to_owned()))
        })
        .await;
        assert_eq!(
            said.as_deref(),
            Some("no model is named `x/y`"),
            "the command's own words reach the transcript"
        );
        assert_eq!(
            caught("model", async {
                Err(Error::Invalid("the name is empty".to_owned()))
            })
            .await
            .as_deref(),
            Some("Invalid: the name is empty"),
            "the kind of failure is part of what it says"
        );
    }

    /// A panic carries whatever it was given, and one that carried nothing says so
    /// rather than reporting an empty reason: a line that reads `panicked:` with
    /// nothing after it tells a reader nothing.
    #[test]
    fn a_panic_with_no_message_still_says_something() {
        assert_eq!(
            panicked(&42_u8),
            "it gave no reason",
            "a panic that carried no message is said to have carried none"
        );
        assert_eq!(panicked(&"a borrowed reason"), "a borrowed reason");
        assert_eq!(
            panicked(&String::from("an owned reason")),
            "an owned reason",
            "a formatted panic is read out of the string it carried"
        );
    }

    /// A lag notice and an event that is not the turn's end leave the drain
    /// running: a reader that fell behind is not a turn that finished, and only the
    /// event written last closes it.
    #[test]
    fn a_lag_notice_does_not_close_the_drain() {
        assert!(
            !closes_turn(&StreamItem::Lagged { dropped: 3 }, Some(&turn("t1"))),
            "dropped events are not a turn ending"
        );
        assert!(
            !closes_turn(&started("t1"), Some(&turn("t1"))),
            "a turn starting is not the same turn finishing"
        );
        assert!(
            !closes_turn(&started("t2"), Some(&turn("t1"))),
            "another turn starting is no boundary either"
        );
    }

    /// The start of a turn, as the stream writes it.
    fn started(id: &str) -> StreamItem {
        StreamItem::Event {
            event: Box::new(servo_agent_sdk::Event::committed(
                1,
                "1970-01-01T00:00:00.000Z",
                EventPayload::TurnStarted { turn_id: turn(id) },
            )),
            queued_at: None,
        }
    }

    /// A fresh subscription answers with what the log already had before the first
    /// frame is drawn, and it is read out rather than waited on: a surface that
    /// awaited its own replay would open on an empty transcript.
    #[tokio::test]
    async fn a_subscription_is_drained_of_what_it_already_has() {
        let mut ready: EventStream =
            Box::pin(futures::stream::iter(vec![closing("t1"), closing("t2")]));
        assert_eq!(
            drain(&mut ready).len(),
            2,
            "everything the log had is taken before the first frame"
        );
        assert!(
            drain(&mut ready).is_empty(),
            "a drained stream has nothing left to give"
        );
        let mut quiet: EventStream = Box::pin(futures::stream::pending());
        assert!(
            drain(&mut quiet).is_empty(),
            "an empty replay is read as empty rather than waited on"
        );
    }

    /// The surface asks the session what it is on rather than assuming the start:
    /// a resume opens on the model its log records, in the workspace the session
    /// runs in. A session that cannot say leaves the start's own answer in place,
    /// which is why the ask gives back nothing instead of guessing.
    #[tokio::test]
    async fn a_session_is_asked_what_it_is_on_before_anything_else() {
        let info = info_of(&Finished::on("a/model"))
            .await
            .expect("a session whose log says what it is on answers with it");
        assert_eq!(info.model, "a/model");
        assert_eq!(
            info.cwd, "/work",
            "the workspace is the session's, not the caller's"
        );
        assert!(
            info_of(&Finished::quiet()).await.is_none(),
            "a log with nothing to say is not guessed at"
        );
    }

    /// Switching sessions adopts the destination workspace's presentation settings
    /// instead of keeping the settings of the session being replaced.
    #[test]
    fn a_switch_adopts_the_destination_workspaces_presentation() {
        let manager = Where::default();
        *manager
            .presentation
            .lock()
            .expect("the record is not poisoned") = Some(servo_agent_sdk::Presentation {
            commands: servo_agent_sdk::CommandLevel::Output,
            transcript: servo_agent_sdk::TranscriptVerbosity::Full,
            submit_while_running: servo_agent_sdk::SubmitWhileRunning::Queue,
        });
        let info = Finished::on("a/model").info.expect("the session has info");
        let mut app = App::new(String::new(), History::at(None));
        app.commands = servo_agent_sdk::CommandLevel::Description;
        app.transcript = servo_agent_sdk::TranscriptVerbosity::Condensed;
        apply_presentation(&mut app, &manager, Some(&info.cwd));
        assert_eq!(app.commands, servo_agent_sdk::CommandLevel::Output);
        assert_eq!(app.transcript, servo_agent_sdk::TranscriptVerbosity::Full);
        assert_eq!(
            app.submit_while_running,
            servo_agent_sdk::SubmitWhileRunning::Queue,
            "what Enter does is the destination workspace's too"
        );
    }

    /// A manager that only writes down what it was asked to open, so the request a
    /// surface makes can be read back without a store behind it.
    #[derive(Default)]
    struct Where {
        created: std::sync::Mutex<Vec<CreateOpts>>,
        resumed: std::sync::Mutex<Vec<ResumeOpts>>,
        presentation: std::sync::Mutex<Option<servo_agent_sdk::Presentation>>,
        /// What being asked where a session belongs answers, oldest first. Asked
        /// past the end, it keeps the session where it is.
        placements: std::sync::Mutex<std::collections::VecDeque<Result<Placed>>>,
        /// How many times it was asked where a session belongs.
        asked: std::sync::Mutex<usize>,
        closed: std::sync::Mutex<Vec<SessionId>>,
        /// The prompt adornments the destination session reports, if any.
        adornments: std::sync::Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
        /// The slash commands the opened session reports, if any.
        commands: std::sync::Mutex<Option<Vec<Arc<dyn SlashCommand>>>>,
        /// The live statuses the opened session reports, if any.
        statuses: std::sync::Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
    }

    impl Where {
        /// A manager whose answers to where a session belongs are `answers`.
        fn placing(answers: Vec<Result<Placed>>) -> Arc<Self> {
            let manager = Self::default();
            *manager
                .placements
                .lock()
                .expect("the record is not poisoned") = answers.into();
            Arc::new(manager)
        }

        fn asked(&self) -> usize {
            *self.asked.lock().expect("the record is not poisoned")
        }

        fn closed(&self) -> Vec<SessionId> {
            self.closed
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn created(&self) -> Vec<CreateOpts> {
            self.created
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn resumed(&self) -> Vec<ResumeOpts> {
            self.resumed
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl SessionManager for Where {
        async fn create(&self, opts: CreateOpts) -> Result<Opened> {
            self.created
                .lock()
                .expect("the record is not poisoned")
                .push(opts);
            Ok(Opened {
                session: Arc::new(Finished::quiet()),
                warnings: Vec::new(),
            })
        }

        async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
            self.resumed
                .lock()
                .expect("the record is not poisoned")
                .push(opts);
            Ok(Opened {
                session: Arc::new(Finished::quiet()),
                warnings: vec!["the session was started by a newer build".to_owned()],
            })
        }

        async fn list(&self, _filter: ListFilter) -> Result<Listing> {
            Ok(Listing {
                entries: Vec::new(),
                warnings: Vec::new(),
            })
        }

        fn presentation(&self, _cwd: &Path) -> servo_agent_sdk::Presentation {
            self.presentation
                .lock()
                .expect("the record is not poisoned")
                .unwrap_or_default()
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            self.closed
                .lock()
                .expect("the record is not poisoned")
                .push(session.id());
            Ok(())
        }

        fn prompt_adornments(
            &self,
            _session: &Arc<dyn SessionHandle>,
        ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
            self.adornments
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn slash_commands(
            &self,
            _session: &Arc<dyn SessionHandle>,
        ) -> Option<Vec<Arc<dyn SlashCommand>>> {
            self.commands
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn statuses(
            &self,
            _session: &Arc<dyn SessionHandle>,
        ) -> Option<Vec<Arc<dyn StatusContribution>>> {
            self.statuses
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        async fn before_first_send(&self, _session: &Arc<dyn SessionHandle>) -> Result<Placed> {
            *self.asked.lock().expect("the record is not poisoned") += 1;
            self.placements
                .lock()
                .expect("the record is not poisoned")
                .pop_front()
                .unwrap_or(Ok(Placed::Kept { note: None }))
        }
    }

    /// A status with a fixed label, so a test can tell whose status won.
    struct Fixed(&'static str);

    impl StatusContribution for Fixed {
        fn id(&self) -> &'static str {
            self.0
        }

        fn status(&self) -> Option<String> {
            Some(self.0.to_owned())
        }
    }

    fn handed_off(command: &'static str, adornment: &'static str, status: &'static str) -> Handoff {
        let (adornment, _) = counting(adornment);
        Handoff {
            commands: vec![Arc::new(Quiet(command))],
            prompt_adornments: vec![adornment],
            statuses: vec![Arc::new(Fixed(status))],
            terminal: None,
            keymap: Arc::new(Keymap::default()),
        }
    }

    /// The bootstrap handoff was built before the session opened, so the opened
    /// session's manager answers what the first frame shows; a manager that
    /// cannot say keeps the handoff.
    #[test]
    fn an_opened_session_replaces_the_handoff_surface_data() {
        let manager = Where::default();
        *manager.commands.lock().expect("not poisoned") = Some(vec![Arc::new(Quiet("session"))]);
        let (session_adornment, _) = counting("session");
        *manager.adornments.lock().expect("not poisoned") = Some(vec![session_adornment]);
        *manager.statuses.lock().expect("not poisoned") = Some(vec![Arc::new(Fixed("session"))]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        let adopted = adopt(
            handed_off("bootstrap", "bootstrap", "bootstrap"),
            &manager,
            &session,
        );
        assert_eq!(
            adopted
                .commands
                .iter()
                .map(|command| command.name())
                .collect::<Vec<_>>(),
            vec!["session"],
            "the opened session's commands replace the bootstrap ones"
        );
        assert_eq!(
            adopted
                .prompt_adornments
                .iter()
                .map(|adornment| adornment.id())
                .collect::<Vec<_>>(),
            vec!["session"],
            "the opened session's adornments replace the bootstrap ones"
        );
        assert_eq!(
            adopted
                .statuses
                .iter()
                .map(|status| status.id())
                .collect::<Vec<_>>(),
            vec!["session"],
            "the opened session's statuses replace the bootstrap ones"
        );

        *manager.commands.lock().expect("not poisoned") = None;
        *manager.adornments.lock().expect("not poisoned") = None;
        *manager.statuses.lock().expect("not poisoned") = None;
        let kept = adopt(
            handed_off("bootstrap", "bootstrap", "bootstrap"),
            &manager,
            &session,
        );
        assert_eq!(kept.commands[0].name(), "bootstrap");
        assert_eq!(kept.prompt_adornments[0].id(), "bootstrap");
        assert_eq!(kept.statuses[0].id(), "bootstrap");
    }

    /// The manager's answer that the session was rebuilt as `session`, in a new
    /// worktree, with `note` to show and `warnings` to say.
    fn moved(session: Arc<Taking>, note: &str, warnings: &[&str]) -> Result<Placed> {
        Ok(Placed::Moved {
            opened: Opened {
                session,
                warnings: warnings.iter().map(|said| (*said).to_owned()).collect(),
            },
            note: note.to_owned(),
        })
    }

    /// The first prompt of a session the manager moved goes to the replacement,
    /// and the session it was typed into is never sent it.
    #[tokio::test]
    async fn a_first_prompt_goes_to_the_session_the_manager_moved_it_to() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(
            Arc::clone(&replacement),
            "working in a new worktree",
            &[],
        )]);
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert_eq!(replacement.sent(), ["fix it"]);
        assert!(original.sent().is_empty(), "the original was sent nothing");
        assert_eq!(session.id(), replacement.id(), "the replacement is shown");
    }

    /// The session a first prompt was moved away from committed nothing and is
    /// closed, so nothing it opened outlives the move.
    #[tokio::test]
    async fn the_session_a_first_prompt_moved_away_from_is_closed() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(replacement, "working in a new worktree", &[])]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert_eq!(manager.closed(), [SessionId::new("original")]);
    }

    /// A turn a command submits before any prompt has been typed (a skill
    /// loaded as the very first thing, say) must settle placement the same
    /// way a typed first prompt does: skipping it would leave the session
    /// unplaced for the next typed prompt to ask the manager again, and
    /// possibly move the session out from under the turn this one just sent.
    #[tokio::test]
    async fn settling_placement_for_a_submitted_turn_moves_the_session_like_a_typed_prompt_does() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(
            Arc::clone(&replacement),
            "working in a new worktree",
            &[],
        )]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        let settled = settle_placement(&shared, &mut session, &*manager)
            .await
            .expect("placement settles");
        assert!(matches!(settled, Settled::Moved(_)), "a move is reported");
        assert_eq!(session.id(), replacement.id(), "the replacement is shown");
        assert!(shared.app().placed, "placed is set either way");

        // Settled once, a second call (as a second submitted turn would make)
        // does nothing further.
        let again = settle_placement(&shared, &mut session, &*manager)
            .await
            .expect("still settled");
        assert!(matches!(again, Settled::AlreadyPlaced));
    }

    /// The manager's word on where the replacement works is in the transcript
    /// the replacement is shown with, not the one the move put away.
    #[tokio::test]
    async fn the_note_of_a_move_is_in_the_replacements_transcript() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(
            replacement,
            "working in worktree `fix` on branch `servo/fix`",
            &[],
        )]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Output(said) if said == "working in worktree `fix` on branch `servo/fix`"
            )),
            "the note is shown"
        );
    }

    /// A session the manager keeps in place, for a reason worth saying, says it
    /// where a command's printing goes, and the prompt goes to that same session.
    #[tokio::test]
    async fn a_kept_session_shows_why_and_takes_the_prompt_itself() {
        let manager = Where::placing(vec![Ok(Placed::Kept {
            note: Some("not a git checkout; working in place".to_owned()),
        })]);
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Output(said) if said == "not a git checkout; working in place"
            )),
            "the note is shown"
        );
        assert_eq!(original.sent(), ["fix it"]);
        assert!(manager.closed().is_empty(), "nothing was closed");
    }

    /// A placement that failed, as `git worktree add` can, is the prompt's
    /// failure and not the surface's: nothing is sent, and the reason is shown.
    #[tokio::test]
    async fn a_prompt_whose_placement_failed_is_not_sent() {
        let manager = Where::placing(vec![Err(Error::Other(
            "git worktree add failed: disk full".to_owned(),
        ))]);
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the surface carries on");

        assert!(original.sent().is_empty(), "nothing was sent");
        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. } if problem == "git worktree add failed: disk full"
            )),
            "the reason is shown"
        );
    }

    /// The prompt that was held never became a turn, so the failure belongs to
    /// no line on screen: the command typed before it still reads as one that ran.
    #[tokio::test]
    async fn a_held_prompt_leaves_the_line_before_it_marked_as_run() {
        let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
        let shared = surface(&manager, None);
        shared.app().slashed("/model a/b");
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the surface carries on");

        assert!(
            matches!(
                shared.app().blocks.first(),
                Some(Block::User { text, ran: true, .. }) if text == "/model a/b"
            ),
            "the command before it keeps its mark"
        );
    }

    /// The held prompt goes back in the field, so Enter tries it again rather
    /// than the person typing it out a second time.
    #[tokio::test]
    async fn a_held_prompt_is_put_back_in_the_field() {
        let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the surface carries on");

        assert_eq!(shared.app().input.text(), "fix it");
        assert!(shared.app().queued.is_empty(), "nothing waits to be sent");
    }

    /// Only the first prompt a session is sent is a question of where it belongs:
    /// the ones after it go straight to it.
    #[tokio::test]
    async fn a_second_prompt_is_sent_without_asking_again() {
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();

        for line in ["one", "two"] {
            deliver(&shared, &mut session, &*manager, line.to_owned())
                .await
                .expect("the prompt is delivered");
        }

        assert_eq!(manager.asked(), 1);
        assert_eq!(original.sent(), ["one", "two"]);
    }

    /// A placement that failed settled nothing, so the next prompt asks again:
    /// the manager keeps the session waiting for a worktree it could not make.
    #[tokio::test]
    async fn a_prompt_after_a_failed_placement_asks_again() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![
            Err(Error::Other("git failed".to_owned())),
            moved(Arc::clone(&replacement), "working in a new worktree", &[]),
        ]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        for _ in 0..2 {
            deliver(&shared, &mut session, &*manager, "fix it".to_owned())
                .await
                .expect("the surface carries on");
        }

        assert_eq!(manager.asked(), 2);
        assert_eq!(replacement.sent(), ["fix it"]);
    }

    /// A switch shows another session, whose first prompt is its own question of
    /// where it belongs, however many the session before it was sent.
    #[tokio::test]
    async fn a_switched_to_sessions_first_prompt_asks_again() {
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");
        deliver(&shared, &mut session, &*manager, "one".to_owned())
            .await
            .expect("the prompt is delivered");
        let next = Taking::named("next");
        let _stream = switch(&shared, &mut session, next.clone(), Vec::new(), &*manager)
            .await
            .expect("the switch is made");

        deliver(&shared, &mut session, &*manager, "two".to_owned())
            .await
            .expect("the prompt is delivered");

        assert_eq!(manager.asked(), 2);
        assert_eq!(next.sent(), ["two"]);
    }

    /// A theme chosen with `/theme` belongs to the process and not to the session
    /// it was chosen in: the session a switch puts up is drawn in it, rather than
    /// in the colours a new surface starts with.
    #[tokio::test]
    async fn a_switch_keeps_the_theme_in_force() {
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        shared.app().set_theme(
            servo_agent_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in"),
        );
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");
        let _stream = switch(
            &shared,
            &mut session,
            Taking::named("next"),
            Vec::new(),
            &*manager,
        )
        .await
        .expect("the switch is made");
        assert_eq!(shared.app().palette.theme().name(), "light-high-contrast");
    }

    /// A session kept in place with nothing to say adds nothing to the transcript.
    #[tokio::test]
    async fn a_quietly_kept_session_says_nothing_and_takes_the_prompt() {
        let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
        let shared = surface(&manager, None);
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert!(shared.app().blocks.is_empty(), "nothing was said");
        assert_eq!(original.sent(), ["fix it"]);
    }

    /// The prompt is the replacement's turn on screen: it waits in the
    /// replacement's queue and status, not in the app the move put away.
    #[tokio::test]
    async fn a_moved_first_prompt_is_the_replacements_turn_on_screen() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(replacement, "working in a new worktree", &[])]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        assert_eq!(shared.app().queued, ["fix it"]);
        assert!(shared.app().status.busy(), "the replacement owes a turn");
    }

    /// What the manager said about opening the replacement is shown the way
    /// `/new` shows it, after the note on where the replacement works.
    #[tokio::test]
    async fn the_warnings_of_a_moved_session_follow_its_note() {
        let replacement = Taking::named("replacement");
        let manager = Where::placing(vec![moved(
            replacement,
            "working in a new worktree",
            &["the sandbox executor changed from `macos` to `none`"],
        )]);
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");

        deliver(&shared, &mut session, &*manager, "fix it".to_owned())
            .await
            .expect("the prompt is delivered");

        let said: Vec<String> = shared
            .app()
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Output(said) => Some(said.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            said,
            [
                "working in a new worktree",
                "the sandbox executor changed from `macos` to `none`"
            ]
        );
    }

    /// A start with nothing asked of it opens a new session in the directory the
    /// process runs in, and one that named a session to resume asks for that
    /// session instead. The model goes in with the request either way, because a
    /// resume applies it before the stored provider is set up: a session whose
    /// provider was removed still opens on the model that was named.
    #[tokio::test]
    async fn a_session_is_created_here_or_resumed_by_the_name_it_was_given() {
        let manager = Where::default();
        let fresh = FrontendStart::default();
        let opened = open(&manager, &fresh, Path::new("/work"))
            .await
            .expect("a new session opens");
        assert!(
            opened.warnings.is_empty(),
            "a new session warns about nothing"
        );
        let created = manager.created();
        assert_eq!(created.len(), 1, "a start that resumed nothing created one");
        assert_eq!(created[0].cwd.as_deref(), Some(Path::new("/work")));
        assert_eq!(
            created[0].model, None,
            "the default model was not overridden"
        );
        assert!(manager.resumed().is_empty(), "nothing was resumed");

        let named = FrontendStart {
            resume: Some(ResumeTarget::Id("5a1b".to_owned())),
            model: Some("a/model".to_owned()),
            ..FrontendStart::default()
        };
        let opened = open(&manager, &named, Path::new("/work"))
            .await
            .expect("the named session resumes");
        assert_eq!(
            opened.warnings,
            vec!["the session was started by a newer build".to_owned()],
            "what the manager said about the resume is kept for the surface to show"
        );
        let resumed = manager.resumed();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].target, ResumeTarget::Id("5a1b".to_owned()));
        assert_eq!(resumed[0].cwd, PathBuf::from("/work"));
        assert_eq!(resumed[0].model.as_deref(), Some("a/model"));
        assert_eq!(manager.created().len(), 1, "a resume creates nothing");

        let unset = FrontendStart {
            resume: Some(ResumeTarget::Latest),
            ..FrontendStart::default()
        };
        open(&manager, &unset, Path::new("/work"))
            .await
            .expect("the newest session resumes");
        assert_eq!(
            manager.resumed()[1].model,
            None,
            "a resume that named no model keeps the one it was stored with"
        );
    }

    /// A session that keeps the prompts it is sent and has no log behind it, as a
    /// session that has not run a turn has none: its snapshot says nothing about
    /// it, and only the handle can name the directory it works in.
    struct Taking {
        id: &'static str,
        dir: Option<PathBuf>,
        sent: std::sync::Mutex<Vec<String>>,
        steered: std::sync::Mutex<Vec<String>>,
        delivery: std::sync::Mutex<Option<Delivery>>,
    }

    impl Taking {
        fn named(id: &'static str) -> Arc<Self> {
            Self::working_in(id, None)
        }

        fn working_in(id: &'static str, dir: Option<PathBuf>) -> Arc<Self> {
            Arc::new(Self {
                id,
                dir,
                sent: std::sync::Mutex::new(Vec::new()),
                steered: std::sync::Mutex::new(Vec::new()),
                delivery: std::sync::Mutex::new(None),
            })
        }

        /// A session that says a steered input was delivered as `delivery`.
        fn delivering(id: &'static str, delivery: Delivery) -> Arc<Self> {
            let session = Self::named(id);
            *session.delivery.lock().expect("the record is not poisoned") = Some(delivery);
            session
        }

        fn sent(&self) -> Vec<String> {
            self.sent
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn steered(&self) -> Vec<String> {
            self.steered
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl SessionHandle for Taking {
        fn id(&self) -> SessionId {
            SessionId::new(self.id)
        }

        fn depth(&self) -> u8 {
            0
        }

        fn cwd(&self) -> Option<PathBuf> {
            self.dir.clone()
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("this session starts no children".into()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Other("this session takes no tasks".into()))
        }

        async fn send(&self, input: &str) -> Result<TurnId> {
            self.sent
                .lock()
                .expect("the record is not poisoned")
                .push(input.to_owned());
            Ok(TurnId::new("turn"))
        }

        async fn steer(&self, input: &str) -> Result<Delivery> {
            self.steered
                .lock()
                .expect("the record is not poisoned")
                .push(input.to_owned());
            Ok(self
                .delivery
                .lock()
                .expect("the record is not poisoned")
                .clone()
                .unwrap_or_else(|| Delivery::Queued(TurnId::new("turn"))))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Ok(Box::pin(futures::stream::pending()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Invalid("no turn has ended here".into()))
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Other("this session stays on its model".into()))
        }
    }

    /// A checkout in a scratch directory whose `HEAD` is on `branch`.
    fn checkout(name: &str, branch: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "servo-agent-tui-frontend-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join(".git")).expect("mkdir");
        std::fs::write(dir.join(".git/HEAD"), format!("ref: refs/heads/{branch}\n"))
            .expect("write");
        dir
    }

    /// A surface on `manager` with nothing drawn yet, titled on `dir` when given.
    fn surface(manager: &Arc<Where>, dir: Option<&Path>) -> Shared {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        if let Some(dir) = dir {
            app.opened(&dir.display().to_string());
        }
        Shared::detached(app, Arc::clone(manager) as Arc<dyn SessionManager>)
    }

    /// The branch is read from where the session says it works, which is the
    /// only place a worktree session's own branch is recorded.
    #[test]
    fn a_refresh_reads_the_branch_where_the_session_works() {
        let main = checkout("refresh-main", "main");
        let worktree = checkout("refresh-worktree", "servo/fix");
        let shared = surface(&Arc::new(Where::default()), Some(&main));
        let session = Taking::working_in("s", Some(worktree.clone()));

        refresh_branch(&shared, &*session);

        assert_eq!(shared.app().branch.as_deref(), Some("servo/fix"));
        let _ = std::fs::remove_dir_all(&main);
        let _ = std::fs::remove_dir_all(&worktree);
    }

    /// A handle that cannot name its directory leaves the title's own to read,
    /// so a `git switch` there still shows.
    #[test]
    fn a_refresh_falls_back_to_the_directory_the_title_was_opened_on() {
        let dir = checkout("refresh-fallback", "main");
        let shared = surface(&Arc::new(Where::default()), Some(&dir));
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/feature\n").expect("write");

        refresh_branch(&shared, &*Taking::named("s"));

        assert_eq!(shared.app().branch.as_deref(), Some("feature"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A session that has run no turn has no log to say where it works, so the
    /// title is opened on what the handle says: a session just made in a worktree
    /// is titled with the worktree and its branch, not the checkout it left.
    #[tokio::test]
    async fn a_switch_to_a_fresh_session_titles_the_directory_it_works_in() {
        let main = checkout("switch-main", "main");
        let worktree = checkout("switch-worktree", "servo/fix");
        let manager = Arc::new(Where::default());
        *manager
            .presentation
            .lock()
            .expect("the record is not poisoned") = Some(servo_agent_sdk::Presentation {
            commands: servo_agent_sdk::CommandLevel::Output,
            transcript: servo_agent_sdk::TranscriptVerbosity::Full,
            submit_while_running: servo_agent_sdk::SubmitWhileRunning::default(),
        });
        let shared = surface(&manager, Some(&main));
        let mut session: Arc<dyn SessionHandle> = Taking::named("original");
        let fresh = Taking::working_in("fresh", Some(worktree.clone()));

        let _stream = switch(&shared, &mut session, fresh, Vec::new(), &*manager)
            .await
            .expect("the switch is made");

        assert_eq!(shared.app().cwd, worktree.display().to_string());
        assert_eq!(shared.app().branch.as_deref(), Some("servo/fix"));
        // The workspace's presentation applies too, read from where it works.
        assert_eq!(
            shared.app().transcript,
            servo_agent_sdk::TranscriptVerbosity::Full
        );
        let _ = std::fs::remove_dir_all(&main);
        let _ = std::fs::remove_dir_all(&worktree);
    }

    /// A prompt adornment that counts how many frames drew it.
    struct Counting {
        id: &'static str,
        renders: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PromptAdornment for Counting {
        fn id(&self) -> &str {
            self.id
        }

        fn slot(&self) -> servo_agent_sdk::PromptAdornmentSlot {
            servo_agent_sdk::PromptAdornmentSlot::AboveLeft
        }

        fn render(
            &self,
            _: &servo_agent_sdk::PromptAdornmentEnv<'_>,
        ) -> Option<Vec<servo_agent_sdk::PromptAdornmentSpan>> {
            self.renders
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(vec![servo_agent_sdk::PromptAdornmentSpan::new(
                "counting",
                servo_agent_sdk::palette::Role::Accent,
            )])
        }
    }

    fn counting(
        id: &'static str,
    ) -> (
        Arc<dyn PromptAdornment>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let renders = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let adornment = Arc::new(Counting {
            id,
            renders: Arc::clone(&renders),
        });
        (adornment, renders)
    }

    /// A manager that cannot say what a switched-to session should draw leaves
    /// the adornments already installed in place rather than clearing them.
    #[tokio::test]
    async fn a_switch_keeps_prompt_adornments_the_manager_cannot_replace() {
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let (original, original_renders) = counting("original");
        shared.replace_prompt_adornments(vec![original]);
        shared.draw().expect("the surface draws");
        assert_eq!(
            original_renders.load(std::sync::atomic::Ordering::SeqCst),
            1
        );

        let mut session: Arc<dyn SessionHandle> = Taking::named("original");
        let next = Taking::named("next");
        let _stream = switch(&shared, &mut session, next, Vec::new(), &*manager)
            .await
            .expect("the switch is made");
        assert_eq!(
            original_renders.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "the installed adornment is still drawn after a switch that reports none"
        );

        let (replacement, replacement_renders) = counting("replacement");
        *manager
            .adornments
            .lock()
            .expect("the record is not poisoned") = Some(vec![replacement]);
        let mut session: Arc<dyn SessionHandle> = Taking::named("second");
        let last = Taking::named("last");
        let _stream = switch(&shared, &mut session, last, Vec::new(), &*manager)
            .await
            .expect("the switch is made");
        assert_eq!(
            original_renders.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "the replacement is drawn instead of the old adornment"
        );
        assert_eq!(
            replacement_renders.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "an answer replaces what was installed"
        );
    }

    /// A command that moves the checkout at `dir` to `feature`, as `/branch` does.
    struct Switches {
        dir: PathBuf,
    }

    #[async_trait]
    impl SlashCommand for Switches {
        fn name(&self) -> &str {
            "switch"
        }

        fn summary(&self) -> &str {
            "moves the branch"
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            std::fs::write(self.dir.join(".git/HEAD"), "ref: refs/heads/feature\n")
                .map_err(|error| Error::Other(error.to_string()))
        }
    }

    /// A command that switched the branch is on the title as soon as it finishes,
    /// not after the next turn.
    #[tokio::test]
    async fn a_command_that_moved_the_branch_shows_the_new_one() {
        let dir = checkout("slash", "main");
        let shared = surface(&Arc::new(Where::default()), Some(&dir));
        shared.replace_slash_commands(vec![Arc::new(Switches { dir: dir.clone() })]);
        let session: Arc<dyn SessionHandle> = Taking::working_in("s", Some(dir.clone()));

        let switched = slash(&shared, &session, "/switch").await;

        assert!(switched.is_none(), "the command opened no other session");
        assert_eq!(shared.app().branch.as_deref(), Some("feature"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command that does nothing, named for what it is: the surface only has to
    /// keep the registry it was handed.
    struct Quiet(&'static str);

    #[async_trait]
    impl SlashCommand for Quiet {
        fn name(&self) -> &str {
            self.0
        }

        fn summary(&self) -> &str {
            "says nothing"
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            Ok(())
        }
    }

    /// A skill command that submits its loaded instructions, as `/okf` does.
    struct Loads(&'static str, &'static str);

    #[async_trait]
    impl SlashCommand for Loads {
        fn name(&self) -> &str {
            self.0
        }

        fn summary(&self) -> &str {
            "loads a skill"
        }

        fn kind(&self) -> Option<&str> {
            Some("Skill")
        }

        fn yields(&self) -> bool {
            true
        }

        async fn run(
            &self,
            args: &str,
            services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            assert!(
                args.is_empty(),
                "an inline skill is loaded without arguments"
            );
            services.submit(format!("<skill name=\"{}\">\n{}\n</skill>", self.0, self.1))
        }
    }

    /// A skill command that cannot load its file.
    struct Unloadable(&'static str);

    #[async_trait]
    impl SlashCommand for Unloadable {
        fn name(&self) -> &str {
            self.0
        }

        fn summary(&self) -> &str {
            "fails to load"
        }

        fn kind(&self) -> Option<&str> {
            Some("Skill")
        }

        fn yields(&self) -> bool {
            true
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            Err(Error::Other("the skill file is missing".to_owned()))
        }
    }

    /// Every inline skill is loaded in the order it was typed, each keeping the
    /// instructions its command submitted for the turn built around them.
    #[tokio::test]
    async fn inline_skills_load_every_skill_in_order() {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![
            Arc::new(Loads("okf", "follow the format")),
            Arc::new(Loads("review", "check it twice")),
        ]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        let turns =
            inline_skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()])
                .await
                .expect("both skills load");

        assert_eq!(
            turns,
            [
                "<skill name=\"okf\">\nfollow the format\n</skill>",
                "<skill name=\"review\">\ncheck it twice\n</skill>",
            ]
        );
        assert!(shared.take_submitted().is_empty(), "the turns were taken");
    }

    /// A skill that fails to load sends nothing, and what an earlier skill had
    /// submitted is dropped rather than sent as half a prompt.
    #[tokio::test]
    async fn an_inline_skill_failure_drops_what_earlier_skills_submitted() {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![
            Arc::new(Loads("okf", "follow the format")),
            Arc::new(Unloadable("review")),
        ]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        let turns =
            inline_skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()]).await;

        assert!(turns.is_none(), "the prompt sends nothing");
        assert!(
            shared.take_submitted().is_empty(),
            "the first skill's turn is dropped too"
        );
        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. }
                    if problem == "the skill file is missing"
            )),
            "the failing skill says why"
        );
    }

    /// Naming a skill this build does not have is refused where the line was
    /// typed, with no turn sent.
    #[tokio::test]
    async fn an_inline_unknown_skill_sends_nothing() {
        let shared = surface(&Arc::new(Where::default()), None);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        let turns = inline_skills_loaded(&shared, &session, &["missing".to_owned()]).await;

        assert!(turns.is_none());
        assert!(shared.take_submitted().is_empty());
        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. } if problem == "there is no `/missing`"
            )),
            "the missing skill is named"
        );
    }

    /// A skill command that submits nothing cannot answer the prompt, so it is
    /// reported rather than sending an empty turn.
    #[tokio::test]
    async fn an_inline_skill_that_submits_nothing_is_refused() {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![Arc::new(Quiet("empty"))]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        let turns = inline_skills_loaded(&shared, &session, &["empty".to_owned()]).await;

        assert!(turns.is_none());
        assert!(
            shared.app().blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. }
                    if problem == "`/empty` loaded but sent nothing to answer"
            )),
            "the empty skill is named"
        );
    }

    /// The surface names itself for the build that registered it, and the commands
    /// it was handed are the registry it keeps: a second install is a second build
    /// of the registry, which is a bug in whoever installed it.
    #[test]
    fn the_surface_names_itself_and_keeps_the_first_commands_it_was_given() {
        let frontend = Interactive::default();
        assert_eq!(frontend.id(), "tui", "the build names the surface it shows");
        assert!(
            format!("{frontend:?}").contains("commands: None"),
            "a surface that has been handed nothing says so"
        );
        frontend.install(vec![Arc::new(Quiet("one"))]);
        assert!(
            format!("{frontend:?}").contains("commands: Some(1)"),
            "what it was handed is what it reports"
        );
        frontend.install(vec![Arc::new(Quiet("two")), Arc::new(Quiet("three"))]);
        assert_eq!(
            frontend.commands.get().map(Vec::len),
            Some(1),
            "the first registry is the one it keeps, because a session may already be running against it"
        );
    }

    /// A command that keeps its line off the screen, as `/btw` does.
    struct Unseen;

    #[async_trait]
    impl SlashCommand for Unseen {
        fn name(&self) -> &str {
            "unseen"
        }

        fn summary(&self) -> &str {
            "keeps its line off the screen"
        }

        fn echoed(&self) -> bool {
            false
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            Ok(())
        }
    }

    /// The line of a command that keeps it off the screen is remembered and not
    /// shown; every other line, one that names no command included, is shown as it
    /// always was.
    #[test]
    fn a_command_line_is_echoed_unless_its_command_keeps_it_off_the_screen() {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![Arc::new(Unseen), Arc::new(Quiet("seen"))]);

        echo(&shared, "/unseen what was that");
        assert!(shared.app().blocks.is_empty(), "nothing is shown");
        echo(&shared, "/seen");
        echo(&shared, "/nonesuch");

        let shown: Vec<String> = shared
            .app()
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(shown, ["/seen", "/nonesuch"]);
        assert_eq!(
            shared.app().history.entries(),
            ["/unseen what was that", "/seen", "/nonesuch"]
        );
    }

    /// A command that floats a box and returns, as `/btw` does.
    struct Floats {
        reply: std::sync::Mutex<Option<futures::future::BoxFuture<'static, Result<String>>>>,
    }

    impl Floats {
        fn with(reply: futures::future::BoxFuture<'static, Result<String>>) -> Arc<Self> {
            Arc::new(Self {
                reply: std::sync::Mutex::new(Some(reply)),
            })
        }
    }

    #[async_trait]
    impl SlashCommand for Floats {
        fn name(&self) -> &str {
            "float"
        }

        fn summary(&self) -> &str {
            "floats a box"
        }

        async fn run(
            &self,
            _args: &str,
            services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            let reply = self
                .reply
                .lock()
                .expect("the record is not poisoned")
                .take()
                .expect("run once");
            services.aside("btw", reply).await
        }
    }

    /// `what`, failing the test rather than hanging it when the loop would have
    /// waited for something that is not coming.
    async fn within<T>(what: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(2), what)
            .await
            .expect("the loop would have waited for ever")
    }

    /// A reply that lands when the test says so.
    fn arriving() -> (
        tokio::sync::oneshot::Sender<Result<String>>,
        futures::future::BoxFuture<'static, Result<String>>,
    ) {
        let (send, receive) = tokio::sync::oneshot::channel();
        let reply = Box::pin(async move {
            receive
                .await
                .unwrap_or_else(|_| Err(Error::Other("nothing was sent".to_owned())))
        });
        (send, reply)
    }

    /// A surface with the `/float` command installed, and a session to run it on.
    fn floating(
        reply: futures::future::BoxFuture<'static, Result<String>>,
    ) -> (Shared, Arc<dyn SessionHandle>) {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![Floats::with(reply)]);
        (shared, Taking::named("s"))
    }

    /// A command that cannot be cancelled still lets the screen tick: the loop is
    /// not reading keys, but the frame keeps moving while the command blocks.
    #[tokio::test]
    async fn a_non_cancellable_command_keeps_the_screen_ticking() {
        struct Holding {
            release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
            started: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl SlashCommand for Holding {
            fn name(&self) -> &str {
                "hold"
            }

            fn summary(&self) -> &str {
                "holds the screen for a tick"
            }

            async fn run(
                &self,
                _args: &str,
                _services: &dyn FrontendServices,
                _session: Arc<dyn SessionHandle>,
            ) -> Result<()> {
                let release = self
                    .release
                    .lock()
                    .expect("the record is not poisoned")
                    .take()
                    .expect("run once");
                self.started.notify_one();
                release.await.expect("the test lets go");
                Ok(())
            }
        }

        struct Blocked(Arc<std::sync::atomic::AtomicBool>);

        impl servo_agent_sdk::StatusContribution for Blocked {
            fn id(&self) -> &'static str {
                "blocked"
            }

            fn status(&self) -> Option<String> {
                self.0
                    .load(std::sync::atomic::Ordering::SeqCst)
                    .then(|| "Waiting for OS Keychain...".to_owned())
            }
        }

        let waiting = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let shared = surface(&Arc::new(Where::default()), None);
        shared.set_statuses(vec![Arc::new(Blocked(Arc::clone(&waiting)))]);
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, held) = tokio::sync::oneshot::channel();
        shared.replace_slash_commands(vec![Arc::new(Holding {
            release: std::sync::Mutex::new(Some(held)),
            started: Arc::clone(&started),
        })]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");
        let before = shared.app().ticks;
        let run = slash_while_running(&shared, &session, "/hold");
        let probe = async {
            started.notified().await;
            tokio::time::sleep(Duration::from_millis(190)).await;
            let ticks = shared.app().ticks;
            let blocked = shared.app().plugin_status.is_some();
            waiting.store(false, std::sync::atomic::Ordering::SeqCst);
            release.send(()).expect("the command is waiting");
            (ticks, blocked)
        };
        let (finished, (ticks, blocked)) = tokio::join!(run, probe);
        assert!(finished.is_none(), "it asked for no session switch");
        assert!(blocked, "the keychain wait was sampled onto the frame");
        assert!(
            shared.app().plugin_status.is_none(),
            "the frame drops the wait once the store answers"
        );
        assert!(
            ticks >= before.wrapping_add(2),
            "the clock advanced while the command blocked: before={before}, ticks={ticks}"
        );
    }

    /// A command that floats a box is back in the loop at once, with the box up and
    /// pending: the loop's `select` is awaiting it, so a command that waited for its
    /// reply would stop the session's events being read.
    #[tokio::test]
    async fn a_command_that_floats_a_box_returns_to_the_loop_at_once() {
        let (shared, session) = floating(Box::pin(std::future::pending()));

        let ran = tokio::time::timeout(
            Duration::from_secs(2),
            slash(&shared, &session, "/float what is a mutex"),
        )
        .await
        .expect("the command did not wait for its reply");

        assert!(ran.is_none(), "it opened no other session");
        let app = shared.app();
        assert_eq!(
            app.aside.as_ref().map(|open| open.title.as_str()),
            Some("btw")
        );
        assert!(
            app.blocks
                .iter()
                .all(|block| !matches!(block, Block::Output(_))),
            "the box is not a block"
        );
    }

    /// The loop takes the parked reply into its own hands, once, and holds it while
    /// a box is waiting on it.
    #[tokio::test]
    async fn the_loop_takes_the_reply_a_command_floated() {
        let (shared, session) = floating(Box::pin(std::future::pending()));
        let mut reply = Reply::default();
        assert!(
            !reply.is_waiting(),
            "nothing is out before a command floats one"
        );

        slash(&shared, &session, "/float").await;
        reply.follow(&shared);

        assert!(reply.is_waiting());
        assert!(
            shared.take_aside().is_none(),
            "it is the loop's, not the slot's"
        );
    }

    /// While the reply is out, the session's events are still read, folded and
    /// drawn, with the box over them: the one thing the box exists to allow.
    #[tokio::test]
    async fn a_turn_keeps_drawing_behind_a_pending_box() {
        let (send, reply) = arriving();
        let (shared, session) = floating(reply);
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);
        let mut stream: EventStream =
            Box::pin(futures::stream::iter(vec![started("t1")]).chain(futures::stream::pending()));

        // The loop's two arms, as it polls them: the session's stream and the reply.
        within(async {
            tokio::select! {
                item = stream.next() => shared.fold(item.expect("the session wrote an event")),
                _ = waiting.landed(), if waiting.is_waiting() => panic!("the reply had not landed"),
            }
        })
        .await;

        assert!(shared.app().status.busy(), "the turn was folded");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("a buffer");
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &crate::view::View::from(&*shared.app()));
            })
            .expect("the frame renders");
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("btw"), "the box is over the turn");
        assert!(
            screen.contains("Working") || screen.contains("Thinking"),
            "{screen}"
        );
        assert!(waiting.is_waiting(), "and the reply is still out");
        drop(send);
    }

    /// The reply that lands is shown in the box, and the loop has nothing more to
    /// wait for.
    #[tokio::test]
    async fn the_reply_that_lands_is_shown_in_the_box() {
        let (send, reply) = arriving();
        let (shared, session) = floating(reply);
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);
        let mut stream: EventStream = Box::pin(futures::stream::pending());

        send.send(Ok("because it is lazy".to_owned()))
            .expect("the loop is waiting");
        within(async {
            tokio::select! {
                _ = stream.next() => panic!("the session had nothing to say"),
                landed = waiting.landed(), if waiting.is_waiting() => shared.app().landed(landed),
            }
        })
        .await;

        assert_eq!(
            shared.app().aside.as_ref().map(|open| open.state.clone()),
            Some(crate::aside::State::Answered(
                "because it is lazy".to_owned()
            ))
        );
        assert!(
            !waiting.is_waiting(),
            "a reply that landed is not waited on again"
        );
    }

    /// A reply that fails is shown as the failure in the box, and the surface
    /// carries on.
    #[tokio::test]
    async fn a_reply_that_fails_is_shown_as_the_failure() {
        let (send, reply) = arriving();
        let (shared, session) = floating(reply);
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);

        send.send(Err(Error::Other("no route".to_owned())))
            .expect("the loop is waiting");
        let landed = within(waiting.landed()).await;
        shared.app().landed(landed);

        assert!(matches!(
            shared.app().aside.as_ref().map(|open| open.state.clone()),
            Some(crate::aside::State::Failed { problem, .. }) if problem == "no route"
        ));
    }

    /// Closing the box before the reply lands drops the reply, which is what stops
    /// the work behind it.
    #[tokio::test]
    async fn closing_the_box_drops_the_reply() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = Dropped(Arc::clone(&dropped));
        let (shared, session) = floating(Box::pin(async move {
            let _held = held;
            std::future::pending().await
        }));
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);
        let was = || dropped.load(std::sync::atomic::Ordering::SeqCst);
        assert!(!was(), "the reply is out while the box is up");

        shared
            .app()
            .key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        waiting.follow(&shared);

        assert!(was(), "the work behind the box was dropped with it");
        assert!(!waiting.is_waiting());
    }

    /// A second box replaces the first, and the first one's reply is dropped as the
    /// loop takes the second's.
    #[tokio::test]
    async fn a_second_box_takes_over_from_the_first_reply() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = Dropped(Arc::clone(&dropped));
        let (shared, session) = floating(Box::pin(async move {
            let _held = held;
            std::future::pending().await
        }));
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);

        shared.replace_slash_commands(vec![Floats::with(Box::pin(std::future::pending()))]);
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);

        assert!(
            dropped.load(std::sync::atomic::Ordering::SeqCst),
            "the old reply is gone"
        );
        assert!(waiting.is_waiting(), "the new one is out");
    }

    /// Showing another session drops the box with the app it was in, and the reply
    /// it was waiting on goes with it.
    #[tokio::test]
    async fn a_session_switch_drops_the_reply() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = Dropped(Arc::clone(&dropped));
        let (shared, session) = floating(Box::pin(async move {
            let _held = held;
            std::future::pending().await
        }));
        let mut waiting = Reply::default();
        slash(&shared, &session, "/float").await;
        waiting.follow(&shared);

        shared.replace(App::new("b/model".to_owned(), History::at(None)));
        waiting.follow(&shared);

        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!waiting.is_waiting());
    }

    /// With no reply out there is nothing to wait for, so the arm that polls the
    /// reply stays out of the loop's way.
    #[tokio::test]
    async fn a_loop_with_no_reply_out_waits_on_nothing() {
        let mut waiting = Reply::default();
        assert!(!waiting.is_waiting());
        assert!(
            waiting.landed().now_or_never().is_none(),
            "it never resolves"
        );
    }
}
