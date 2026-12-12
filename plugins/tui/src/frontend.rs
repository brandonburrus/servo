//! The interactive surface: a session, a transcript, and a prompt.
//!
//! The loop is one `select` over three things that can happen — the session wrote
//! an event, a key was pressed, time passed — and one draw after each. Drawing on a
//! timer rather than on every delta is what keeps a fast reply from spending the
//! turn redrawing: the deltas fold in as they arrive, and the screen catches up at
//! the next tick or at the next keystroke.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{Event as Input, EventStream};
use futures::{FutureExt, StreamExt};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use servo_plugin_api::{
    CreateOpts, EndReason, Error, EventStream as Items, Frontend, FrontendStart, Opened, Result,
    ResumeOpts, ResumeTarget, SessionManager, TurnOutcome,
};
use servo_protocol::{EventPayload, SessionId, TurnId, TurnReason};

use crate::app::{Action, App};
use crate::history::History;
use crate::terminal::Screen;
use crate::view::{self, View};

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
const TICK: Duration = Duration::from_millis(60);

/// How long the events of a finished turn are still collected before the outcome
/// settles what the turn did. The stream can answer that nothing is ready while
/// events are still queued, so a drain that stops at the first quiet read would
/// leave the turn's last events behind the outcome.
const SETTLE: Duration = Duration::from_secs(2);

/// How long a read waits for the next event of a finished turn. The turn is over,
/// so this is not a wait for work: it is how long the queue is given to be read.
const QUIET: Duration = Duration::from_millis(250);

/// The terminal frontend.
#[derive(Debug)]
pub(crate) struct Interactive;

#[async_trait]
impl Frontend for Interactive {
    fn id(&self) -> &str {
        "tui"
    }

    async fn run(&self, manager: Arc<dyn SessionManager>, start: FrontendStart) -> Result<u8> {
        let here = here()?;
        let opened = open(&*manager, &start, &here).await?;
        // A failure once the session is open still gives it back: the manager
        // holds the closer, so a session returned without one keeps its teardown,
        // and whatever runs at the end of a session, from happening.
        let session = Arc::clone(&opened.session);
        match attend(&*manager, &start, opened).await {
            Ok(code) => Ok(code),
            Err(error) => {
                let _ = manager.close(session, EndReason::Error).await;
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

/// Draw, fold, and answer keys until the surface quits.
async fn attend(manager: &dyn SessionManager, start: &FrontendStart, opened: Opened) -> Result<u8> {
    let Opened { session, warnings } = opened;
    // The snapshot is the whole transcript, and the replay below holds the same
    // events: it is dropped as soon as the model it carries is out of it, rather
    // than staying alive beside the log and the blocks for the whole session.
    let model = {
        let snapshot = session.snapshot().await?;
        snapshot
            .session
            .as_ref()
            .map(|info| info.model.clone())
            .or_else(|| start.model.clone())
            .unwrap_or_default()
    };
    let mut app = App::new(Arc::clone(&session), model, History::load());
    // The view is rebuilt from the committed events, because the transcript
    // says what was said but not how each command ended or where its output
    // went. The replay `subscribe(Some(0))` starts with is already in hand, so
    // it is drained before the first frame; what follows arrives live.
    let mut stream = session.subscribe(Some(0)).await?;
    let mut replayed = Vec::new();
    while let Some(item) = stream.next().now_or_never().flatten() {
        replayed.push(item);
    }
    app.replay(replayed, &warnings);
    // A task the command line named is the session's first turn, sent the way a
    // typed prompt is, so the surface opens on a turn already running rather than
    // on an empty transcript nobody asked it to wait for. It is sent before the
    // terminal is taken so the model starts working while it is being set up.
    if let Some(task) = start.task.as_deref() {
        app.sent(task.to_owned());
        session.send(task).await?;
    }

    let mut screen = Screen::enter().map_err(terminal_error)?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).map_err(terminal_error)?;
    let mut keys = EventStream::new();
    let mut signals = watch_interrupt();
    let mut stops = Stops::default();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = true;
    // Watching the session go idle is what lets the surface leave a turn whose
    // finish event it will never see: a log write that fails once is latched, and
    // the actor stays silent about the turn it could not record. The monitor is
    // polled rather than awaited so that the fold keeps draining while a turn runs.
    // A task sent before the loop started is already running, so its monitor is
    // armed here rather than waiting for the first frame to notice it is busy.
    let mut monitor: Option<Pin<Box<dyn Future<Output = Result<TurnOutcome>> + Send + '_>>> = app
        .status
        .busy()
        .then(|| Box::pin(session.wait_idle()) as _);

    // A failure from here on is a failure of a surface that is up, not of the
    // start: the session is open and has a log, so this is held until the session
    // is closed and its id printed rather than returned as a session that never
    // began, which would drop the only pointer to what the run kept.
    let failure = async {
        loop {
            if dirty {
                // A panic a plugin's hook raised was caught by the loop, and the hook
                // it ran gave the terminal back while it was at it: the surface is
                // still here, drawing on the shell's screen in cooked mode. Taking it
                // back starts on an empty alternate screen, so the frame is drawn in
                // full rather than inked over what is not there.
                if screen.reclaim() {
                    terminal.clear().map_err(terminal_error)?;
                }
                let mut settled = view::Settled {
                    top: app.scroll,
                    follow: app.follow,
                };
                terminal
                    .draw(|frame| settled = view::draw(frame, &View::from(&app)))
                    .map_err(terminal_error)?;
                // The draw is the only place that measures the transcript, so the
                // row it settled on and whether it stayed at the bottom come back
                // here rather than being guessed at from a keypress.
                app.settle(settled);
                dirty = false;
            }
            if app.quit {
                break;
            }
            if app.status.busy() && monitor.is_none() {
                monitor = Some(Box::pin(session.wait_idle()));
            }
            if monitor.is_some() {
                // A monitor whose session is no longer busy has an outcome in hand:
                // take it, and drop the probe so the next turn gets its own.
                let settled = monitor
                    .as_mut()
                    .map(|future| future.as_mut().now_or_never());
                match settled {
                    Some(Some(Ok(outcome))) => {
                        // A turn whose closing event has already been folded is over:
                        // the surface saw it go idle, and draining for the quiet gap
                        // would hold the frame open for events it already has.
                        if app.status.busy() {
                            absorb(&mut stream, &mut app, Some(&outcome.turn_id)).await;
                        }
                        app.finished(&outcome);
                        monitor = None;
                        dirty = true;
                    }
                    Some(Some(Err(_))) => {
                        absorb(&mut stream, &mut app, None).await;
                        app.unreported();
                        monitor = None;
                        dirty = true;
                    }
                    _ => {}
                }
                if !app.status.busy() {
                    // The turn is over, and so is any reason to make the surface wait
                    // before it may store the prompt a locked send left owed.
                    app.history.flush();
                }
            }
            tokio::select! {
                // Folded without a draw: a burst of deltas is one redraw on the
                // next tick, not one redraw each.
                item = stream.next() => match item {
                    Some(item) => {
                        let was = app.turn();
                        app.apply(item);
                        stops.reached(was.as_ref(), app.turn().as_ref());
                    }
                    None => break,
                },
                event = keys.next() => match event {
                    Some(Ok(Input::Key(key))) => match app.key(key) {
                        Action::None => dirty = true,
                        Action::Send(line) => {
                            app.sent(line.clone());
                            session.send(&line).await?;
                            monitor = Some(Box::pin(session.wait_idle()));
                            dirty = true;
                        }
                        Action::Interrupt => {
                            session.interrupt().await?;
                            dirty = true;
                        }
                        Action::Quit => {
                            app.quit = true;
                        }
                    },
                    Some(Ok(Input::Paste(text))) => {
                        app.input.insert(&text);
                        dirty = true;
                    }
                    Some(Ok(Input::Resize(_, _))) => {
                        terminal.clear().map_err(terminal_error)?;
                        dirty = true;
                    }
                    Some(Ok(_)) | Some(Err(_)) => dirty = true,
                    None => break,
                },
                // A Ctrl-C the process was sent rather than typed: raw mode turns a
                // typed one into a keypress, so this is a supervisor's or a `kill`.
                // Stopping the turn is what a typed one does; a second one ends the
                // surface on the ordinary path, so a turn that will not stop is
                // still something the user can leave with the terminal restored.
                arrived = signals.recv() => {
                    if arrived.is_none() {
                        break;
                    }
                    if stops.asked() == Ask::Interrupt {
                        session.interrupt().await?;
                        dirty = true;
                    } else {
                        app.quit = true;
                    }
                }
                _ = tick.tick() => dirty = true,
            }
        }
        Ok::<(), Error>(())
    }
    .await
    .err();

    // Only a turn still running has an outcome to wait for; waiting on an idle
    // session would wait for a turn that nobody is going to start. A session that
    // cannot be asked leaves the turn unreported rather than reading as one that
    // went well: the surface is about to exit on that answer. A surface that failed
    // has nothing left to watch with, so the turn it was watching is settled as
    // unreported rather than waited on.
    if failure.is_none() && app.status.busy() {
        // The session answers with the moment it is asked, so the turn that ended
        // while this was being decided is read first.
        let outcome = match monitor {
            Some(mut future) => match future.as_mut().now_or_never() {
                Some(outcome) => outcome,
                None => future.await,
            },
            None => session.wait_idle().await,
        };
        match outcome {
            Ok(outcome) => {
                absorb(&mut stream, &mut app, Some(&outcome.turn_id)).await;
                app.finished(&outcome);
            }
            Err(_) => {
                // A turn the session cannot report an outcome for names no turn to
                // stop at, so only what has already arrived is folded.
                absorb(&mut stream, &mut app, None).await;
                app.unreported();
            }
        }
    }
    // The prompt a locked send left owed is stored now if it can be: this is the
    // last moment the session exists to recall it.
    app.history.flush();
    let reason = match failure {
        Some(_) => TurnReason::Error,
        None => app.last.unwrap_or(TurnReason::Completed),
    };
    let id = session.id();
    let closed = manager
        .close(Arc::clone(&session), end_reason(reason))
        .await
        .err();
    // The terminal is the user's again before anything is said, because what is
    // said is printed under the surface rather than into it: a diagnostic printed
    // while the alternate screen is up is drawn over and then wiped by the drop.
    drop(screen);
    if let Some(error) = &failure {
        eprintln!("error: {error}");
    }
    Ok(finish(&id, reason, closed.as_ref()))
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
async fn absorb(stream: &mut Items, app: &mut App, turn: Option<&TurnId>) {
    let deadline = tokio::time::Instant::now() + SETTLE;
    while let Some(item) = next_before(stream, deadline).await {
        let closes = closes_turn(&item, turn);
        app.apply(item);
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
    stream: &mut Items,
    deadline: tokio::time::Instant,
) -> Option<servo_plugin_api::StreamItem> {
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    match tokio::time::timeout(left.min(QUIET), stream.next()).await {
        Ok(Some(item)) => Some(item),
        _ => None,
    }
}

/// Whether `item` is the event that closes the turn being drained.
fn closes_turn(item: &servo_plugin_api::StreamItem, turn: Option<&TurnId>) -> bool {
    let servo_plugin_api::StreamItem::Event(event) = item else {
        return false;
    };
    let EventPayload::TurnFinished { turn_id, .. } = &event.payload else {
        return false;
    };
    turn.is_some_and(|turn| turn == turn_id)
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

fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

/// A terminal that cannot be driven is a surface that cannot run.
fn terminal_error(error: io::Error) -> Error {
    Error::Other(format!("the terminal could not be driven: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{Ask, Stops};
    use futures::StreamExt;
    use servo_plugin_api::{EventStream as Items, StreamItem};
    use servo_protocol::{Event, EventPayload, SessionId, TurnId, TurnReason};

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

    use super::{SETTLE, closes_turn, finish, next_before};

    fn turn(id: &str) -> TurnId {
        TurnId::from(id.to_owned())
    }

    fn closing(id: &str) -> StreamItem {
        StreamItem::Event(Box::new(Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            EventPayload::TurnFinished {
                turn_id: turn(id),
                reason: TurnReason::Completed,
                stopped_by: None,
            },
        )))
    }

    /// A stream answers that nothing is ready between its own events, so a drain
    /// that reads once, or stops at the first read that had to wait, leaves the
    /// rest of the turn behind — and the outcome settles what those events said.
    #[tokio::test]
    async fn a_turn_is_drained_past_the_reads_that_had_to_wait() {
        let items = vec![closing("t1"), closing("t2")];
        let mut stream: Items = Box::pin(futures::stream::iter(items).then(|item| async move {
            tokio::task::yield_now().await;
            item
        }));
        let deadline = tokio::time::Instant::now() + SETTLE;
        let mut read = 0;
        while next_before(&mut stream, deadline).await.is_some() {
            read += 1;
        }
        assert_eq!(read, 2, "both events were read, each one wait later");
    }

    /// The end of a drain is the event that closes the turn being settled: another
    /// turn's end, and anything else, is not the boundary.
    #[test]
    fn only_the_turn_that_ended_closes_the_drain() {
        assert!(closes_turn(&closing("t1"), Some(&turn("t1"))));
        assert!(!closes_turn(&closing("t2"), Some(&turn("t1"))));
        assert!(!closes_turn(&closing("t1"), None), "no turn to stop at");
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

    /// A turn whose last events never arrive is given up on, so the surface
    /// leaves instead of waiting on a writer that cannot finish the turn.
    #[tokio::test]
    async fn a_turn_with_no_events_left_stops_the_drain() {
        let mut stream: Items = Box::pin(futures::stream::pending());
        let deadline = tokio::time::Instant::now() + SETTLE;
        assert!(next_before(&mut stream, deadline).await.is_none());
    }
}
