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
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{Event as Input, KeyEvent};
use futures::{FutureExt, StreamExt};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use servo_plugin_api::{
    CreateOpts, EndReason, Error, EventStream, Frontend, FrontendStart, Opened, Result, ResumeOpts,
    ResumeTarget, SessionHandle, SessionManager, SlashCommand, StreamItem,
};
use servo_protocol::TurnReason;

use crate::app::{Action, App, Block};
use crate::commands;
use crate::history::History;
use crate::surface::{Shared, terminal_error};
use crate::terminal::Screen;

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
const TICK: Duration = Duration::from_millis(60);

/// The terminal frontend.
#[derive(Default)]
pub(crate) struct Interactive {
    /// The commands the build registered, set once before the surface runs.
    commands: OnceLock<Vec<Arc<dyn SlashCommand>>>,
}

impl fmt::Debug for Interactive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interactive")
            .field("commands", &self.commands.get().map(Vec::len))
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

    async fn run(&self, manager: Arc<dyn SessionManager>, start: FrontendStart) -> Result<u8> {
        let here = here()?;
        let Opened {
            session: opened,
            warnings,
        } = open(&*manager, &start, &here).await?;
        // A failure once the session is open still gives it back: the manager
        // holds the closer, so a session returned without one keeps its teardown,
        // and whatever runs at the end of a session, from happening.
        let mut kept = opened;
        match self
            .attend(Arc::clone(&manager), start, warnings, &mut kept)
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

impl Interactive {
    /// Draw, fold, and answer keys until the surface quits.
    async fn attend(
        &self,
        manager: Arc<dyn SessionManager>,
        start: FrontendStart,
        warnings: Vec<String>,
        session: &mut Arc<dyn SessionHandle>,
    ) -> Result<u8> {
        let model = model_of(&**session)
            .await
            .or_else(|| start.model.clone())
            .unwrap_or_default();

        // The view is rebuilt from the committed events, because the transcript
        // says what was said but not how each command ended or where its output
        // went. The replay `subscribe(Some(0))` starts with is already in hand, so
        // it is drained before the first frame; what follows arrives live.
        let mut stream = session.subscribe(Some(0)).await?;
        let mut app = App::new(Arc::clone(session), model, History::load());
        app.replay(drain(&mut stream), &warnings);

        let _screen = Screen::enter().map_err(terminal_error)?;
        let terminal =
            Terminal::new(CrosstermBackend::new(io::stdout())).map_err(terminal_error)?;
        let commands = self.commands.get().cloned().unwrap_or_default();
        let shared = Shared::new(app, terminal, commands, Arc::clone(&manager));

        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut dirty = true;

        loop {
            if dirty {
                shared.draw()?;
                dirty = false;
            }
            if shared.app().quit {
                break;
            }
            tokio::select! {
                // Folded without a draw: a burst of deltas is one redraw on the
                // next tick, not one redraw each.
                item = stream.next() => match item {
                    Some(item) => {
                        shared.app().apply(item);
                    }
                    None => break,
                },
                event = shared.next_key() => match event {
                    Some(Input::Key(key)) => match pressed(&shared, key) {
                        Action::None => dirty = true,
                        Action::Send(line) => {
                            shared.app().sent(line.clone());
                            session.send(&line).await?;
                            dirty = true;
                        }
                        Action::Slash(line) => {
                            shared.app().slashed(&line);
                            if let Some((next, said)) = slash(&shared, session, &line).await {
                                stream =
                                    switch(&shared, &mut *session, next, said, &*manager).await?;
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
                    },
                    Some(Input::Paste(text)) => {
                        shared.app().input.insert(&text);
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
                _ = tick.tick() => dirty = true,
            }
        }

        // Only a turn still running has an outcome to wait for; waiting on an idle
        // session would wait for a turn that nobody is going to start. Leaving on
        // `/quit` waits for nothing: closing the session cancels the turn, so
        // waiting here would hold the screen for as long as the reply takes.
        let left = shared.app().quit;
        // Asked of the session rather than of the screen: the display is a fold of
        // the events drawn so far, so a turn that ended a moment ago still reads as
        // running and a turn whose hooks are still running reads as idle. Either
        // way the exit status would be the wrong one, and `/quit` during a startup
        // hook turn would close it as completed.
        let busy = commands::running(&**session).await;
        if !left
            && busy
            && let Ok(outcome) = session.wait_idle().await
        {
            shared.app().finished(&outcome);
        }
        let reason = last_turn(left, busy, shared.app().last);
        let id = session.id();
        manager
            .close(Arc::clone(session), end_reason(reason))
            .await?;
        drop(_screen);
        eprintln!("resume with: servo session resume {id}");
        Ok(exit_code(reason))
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

/// Run the command a `/name` line names, and give back the session it asked to be
/// shown instead, with what it said on the way.
async fn slash(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, args) = route(line);
    let Some(command) = shared.find(&name).cloned() else {
        shared.app().note(format!(
            "there is no `/{name}`: /help lists what this build has"
        ));
        let _ = shared.draw();
        return None;
    };
    let before = shared.app().blocks.len();
    if let Err(error) = command.run(args, shared, Arc::clone(session)).await {
        shared.app().note(error.to_string());
    }
    let switched = shared.take_switch();
    // The app is about to be replaced, so what the command said in it goes with
    // it unless it is taken off here and put up again in the new one.
    let said = switched.map(|next| (next, shared.take_since(before)));
    let _ = shared.draw();
    said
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
    let model = model_of(&*next).await.unwrap_or_default();
    let mut stream = next.subscribe(Some(0)).await?;
    let mut app = App::new(Arc::clone(&next), model, History::load());
    app.replay(drain(&mut stream), &[]);
    app.blocks.extend(said);
    let old = std::mem::replace(session, next);
    shared.replace(app);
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
            .note(format!("the previous session could not be closed: {error}"));
    }
    Ok(stream)
}

/// The name and the arguments of a `/name args` line.
fn route(line: &str) -> (String, &str) {
    let rest = line.trim_start().trim_start_matches('/');
    match rest.split_once(char::is_whitespace) {
        Some((name, args)) => (name.to_lowercase(), args.trim()),
        None => (rest.to_lowercase(), ""),
    }
}

/// What a fresh subscription already has in hand.
fn drain(stream: &mut EventStream) -> Vec<StreamItem> {
    let mut items = Vec::new();
    while let Some(item) = stream.next().now_or_never().flatten() {
        items.push(item);
    }
    items
}

/// The model a session is on, when it says.
async fn model_of(session: &dyn SessionHandle) -> Option<String> {
    session
        .snapshot()
        .await
        .ok()?
        .session
        .map(|info| info.model)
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
    let reason = session
        .snapshot()
        .await
        .ok()
        .and_then(|snapshot| snapshot.turns.last().and_then(|turn| turn.reason));
    reason.map_or(EndReason::Completed, end_reason)
}

/// How a turn ended, as the session it ended is closed.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
    }
}

/// What the build exits with, which is `servo run`'s answer for the same reason.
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
            manager
                .resume(opts)
                .await
                .map_err(|error| refused(target, here, error))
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

/// A resume that found nothing to resume, said the way the target reads.
fn refused(target: &ResumeTarget, here: &Path, error: Error) -> Error {
    match target {
        ResumeTarget::Latest => Error::Invalid(format!(
            "no session to resume in {}: {error}",
            here.display()
        )),
        ResumeTarget::Id(_) => error,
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

    /// The surface exits with what `servo run` exits with for the same turn, so a
    /// script that checks the code does not have to know which surface ran.
    #[test]
    fn a_finished_turn_is_a_successful_exit() {
        assert_eq!(exit_code(TurnReason::Completed), 0);
        assert_eq!(exit_code(TurnReason::Stopped), 0);
        assert_eq!(exit_code(TurnReason::Interrupted), 3);
        assert_eq!(exit_code(TurnReason::Error), 1);
    }
}
