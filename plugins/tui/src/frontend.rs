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
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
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
    ResumeTarget, SessionHandle, SessionManager, SlashCommand, StreamItem, TurnOutcome,
};
use servo_protocol::{SessionId, TurnReason};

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
        // Watching the session go idle is what lets the surface leave a turn whose
        // finish event it will never see: a log write that fails once is latched,
        // and the actor stays silent about the turn it could not record. The probe
        // is polled rather than awaited so the fold keeps draining while a turn runs.
        let mut monitor = Monitor::default();

        loop {
            if dirty {
                shared.draw()?;
                dirty = false;
            }
            if shared.app().quit {
                break;
            }
            if shared.app().status.busy() && monitor.watching.is_none() {
                monitor.watch(Arc::clone(session));
            }
            if monitor.watching.is_some() {
                let settled = monitor.settled();
                if settled.is_some() {
                    absorb(&mut stream, &shared);
                }
                match settled {
                    Some(Ok(outcome)) => shared.app().finished(&outcome),
                    Some(Err(_)) => shared.app().unreported(),
                    None => {}
                }
                if !shared.app().status.busy() {
                    // The turn is over, and so is any reason to make the surface
                    // wait before it may store the prompt a locked send left owed.
                    shared.app().history.flush();
                    dirty = true;
                }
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
                            monitor.watch(Arc::clone(session));
                            dirty = true;
                        }
                        Action::Slash(line) => {
                            shared.app().slashed(&line);
                            if let Some((next, said)) = slash(&shared, session, &line).await {
                                stream =
                                    switch(&shared, &mut *session, next, said, &*manager).await?;
                                // The turn being watched belonged to the session
                                // that was just put away.
                                monitor = Monitor::default();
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
        let busy = match session.wait_idle().now_or_never() {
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
            absorb(&mut stream, &shared);
            match outcome {
                Ok(outcome) => shared.app().finished(&outcome),
                Err(_) => shared.app().unreported(),
            }
        }
        // The prompt a locked send left owed is stored now if it can be: this is
        // the last moment the session exists to recall it.
        shared.app().history.flush();
        let reason = last_turn(left, busy, shared.app().last);
        let id = session.id();
        let closed = manager
            .close(Arc::clone(&session), end_reason(reason))
            .await
            .err();
        // The terminal is the user's again before anything is said, because what is
        // said is printed under the surface rather than into it.
        drop(_screen);
        Ok(finish(&id, reason, closed.as_ref()))
    }
}

/// What a surface that has stopped drawing reports, and what the build exits with.
///
/// A close that failed left the log without the `session.ended` a resume reads, so
/// this run's record is short. That is a failure of this run, not of the process
/// starting, so it is said and counted rather than raised: an error out of here
/// reads as a surface that never appeared, and drops the resume line that is the
/// only pointer to what the session did keep.
fn finish(id: &SessionId, reason: TurnReason, closed: Option<&Error>) -> u8 {
    if let Some(error) = closed {
        eprintln!("error: the session could not be closed: {error}");
        eprintln!("  hint: check that the session directory is writable, then run it again");
    }
    eprintln!("resume with: servo session resume {id}");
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
    // Taken off the app being replaced rather than loaded: a prompt typed into
    // this session and not yet written to the file is recall the person keeps,
    // and a fresh `History::load()` would drop it.
    let history = std::mem::replace(&mut shared.app().history, History::at(None)).carried();
    let mut app = App::new(Arc::clone(&next), model, history);
    app.replay(drain(&mut stream), &[]);
    app.blocks.extend(said);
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

/// Fold what the stream already holds, without drawing.
///
/// The turn's own events can still be waiting to be read: a turn that finishes
/// before they are folded leaves a `TurnStarted` behind the outcome, and
/// applying the outcome first would have that event make the surface busy again
/// for a turn that is over — the probe re-arms and the surface settles once per
/// outcome instead of once per tick.
fn absorb(stream: &mut EventStream, shared: &Shared) {
    while let Some(item) = stream.next().now_or_never().flatten() {
        shared.app().apply(item);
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
    use servo_plugin_api::{ChildSpec, ModelInfo, Spawned};
    use servo_protocol::{SessionId, SessionSnapshot, TurnId, TurnRecord, TurnReason};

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

    /// A turn that ended is closed on the outcome the session reports, not on the
    /// log: a finish that never reached the log leaves the folded log behind, and
    /// a session switched away from after that is not a success. A session that
    /// has ended no turn here answers with nothing to close on, so the log it was
    /// resumed from answers instead.
    #[tokio::test]
    async fn a_switch_closes_on_the_turn_that_ended_not_the_log() {
        let ended =
            |outcome: Option<TurnReason>, logged: Option<TurnReason>| Finished { outcome, logged };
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

    /// A session that answers about the last turn it ran and the last turn its log
    /// records, which a real session keeps in step until a write fails.
    struct Finished {
        outcome: Option<TurnReason>,
        logged: Option<TurnReason>,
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

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot {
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
                |reason| {
                    Ok(TurnOutcome {
                        turn_id: TurnId::new("turn"),
                        reason,
                        text: String::new(),
                    })
                },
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

    /// A close that failed is this run's failure, not the process's: the surface
    /// did appear, it ran, and the resume line it prints is the only pointer to
    /// what the log kept. A run that exits clean is reported as clean.
    #[test]
    fn a_close_that_failed_fails_the_run_rather_than_the_start() {
        let id = SessionId::from("s1".to_owned());
        let failed = servo_plugin_api::Error::Other("the log is not writable".to_owned());
        assert_eq!(finish(&id, TurnReason::Completed, Some(&failed)), 1);
        assert_eq!(
            finish(&id, TurnReason::Completed, None),
            0,
            "a session that closed cleanly exits clean"
        );
        assert_eq!(
            finish(&id, TurnReason::Interrupted, Some(&failed)),
            3,
            "the turn's own reason still decides the code when it says more"
        );
    }
}
