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
use servo_protocol::TurnReason;

use crate::app::{Action, App};
use crate::history::History;
use crate::terminal::Screen;
use crate::view::{self, View};

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
const TICK: Duration = Duration::from_millis(60);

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

/// Draw, fold, and answer keys until the surface quits.
async fn attend(manager: &dyn SessionManager, start: &FrontendStart, opened: Opened) -> Result<u8> {
    let Opened { session, warnings } = opened;
    let snapshot = session.snapshot().await?;
    let model = snapshot
        .session
        .as_ref()
        .map(|info| info.model.clone())
        .or_else(|| start.model.clone())
        .unwrap_or_default();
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

    let _screen = Screen::enter().map_err(terminal_error)?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).map_err(terminal_error)?;
    let mut keys = EventStream::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = true;
    // Watching the session go idle is what lets the surface leave a turn whose
    // finish event it will never see: a log write that fails once is latched, and
    // the actor stays silent about the turn it could not record. The monitor is
    // polled rather than awaited so that the fold keeps draining while a turn runs.
    let mut monitor: Option<Pin<Box<dyn Future<Output = Result<TurnOutcome>> + Send + '_>>> = None;

    loop {
        if dirty {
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
            if settled.is_some() {
                absorb(&mut stream, &mut app);
            }
            match settled {
                Some(Some(Ok(outcome))) => {
                    app.finished(&outcome);
                    monitor = None;
                    dirty = true;
                }
                Some(Some(Err(_))) => {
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
                    app.apply(item);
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
            _ = tick.tick() => dirty = true,
        }
    }

    // Only a turn still running has an outcome to wait for; waiting on an idle
    // session would wait for a turn that nobody is going to start. A session that
    // cannot be asked leaves the turn unreported rather than reading as one that
    // went well: the surface is about to exit on that answer.
    if app.status.busy() {
        let outcome = match monitor {
            Some(mut future) => match future.as_mut().now_or_never() {
                // The session answers with the moment it is asked, so the turn
                // that ended while this was being decided is read first.
                Some(outcome) => {
                    absorb(&mut stream, &mut app);
                    outcome
                }
                None => {
                    let outcome = future.await;
                    absorb(&mut stream, &mut app);
                    outcome
                }
            },
            None => {
                let outcome = session.wait_idle().await;
                absorb(&mut stream, &mut app);
                outcome
            }
        };
        match outcome {
            Ok(outcome) => app.finished(&outcome),
            Err(_) => app.unreported(),
        }
    }
    // The prompt a locked send left owed is stored now if it can be: this is the
    // last moment the session exists to recall it.
    app.history.flush();
    let reason = app.last.unwrap_or(TurnReason::Completed);
    let id = session.id();
    manager
        .close(Arc::clone(&session), end_reason(reason))
        .await?;
    drop(_screen);
    eprintln!("resume with: servo session resume {id}");
    Ok(exit_code(reason))
}

/// Fold what the stream already holds, without drawing.
///
/// The turn's own events can still be waiting to be read: a turn that finishes
/// before they are folded leaves a `TurnStarted` behind the outcome, and
/// applying the outcome first would have that event make the surface busy again
/// for a turn that is over — the probe re-arms and the surface settles once per
/// outcome instead of once per tick.
fn absorb(stream: &mut Items, app: &mut App) {
    while let Some(item) = stream.next().now_or_never().flatten() {
        app.apply(item);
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

fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

/// A terminal that cannot be driven is a surface that cannot run.
fn terminal_error(error: io::Error) -> Error {
    Error::Other(format!("the terminal could not be driven: {error}"))
}
