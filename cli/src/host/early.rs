//! The host of a terminal's first session, started while the terminal itself still starts.
//!
//! A process takes a while to run at all, and what it is told comes from the terminal only
//! once the project is settled. Started before that, it waits for its orders, and the two
//! starts overlap. One that is never told anything ends by itself when the terminal does,
//! because its standard input closes.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use servo_agent_plugin_sdk::redaction::PatternRedactor;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use super::open::{NO_COPY, command};
use super::start::Waiting;
use super::{Runs, in_use};
use crate::sessions;

struct Early {
    /// What it was started for, which has to be what a session is opened in.
    home: PathBuf,
    program: PathBuf,
    folder: PathBuf,
    /// Nothing when it could not be started, which whoever needs a host then finds out.
    started: JoinHandle<Option<(Waiting, Runs)>>,
}

static EARLY: Mutex<Option<Early>> = Mutex::new(None);

/// Start a host on `runtime` for the first session of this terminal.
pub(crate) fn begin(runtime: &Runtime) {
    if !in_use() {
        return;
    }
    std::thread::spawn(PatternRedactor::prepare);
    super::look_for_program();
    let (Ok(home), Ok(program), Ok(folder)) = (
        sessions::home(),
        std::env::current_exe(),
        std::env::current_dir(),
    ) else {
        return;
    };
    let (of, from) = (home.clone(), program.clone());
    let started = runtime.spawn(async move {
        let runs = Runs::from(&of, from, NO_COPY).await.ok()?;
        let host = Waiting::start(command(&runs.program).ok()?, false).ok()?;
        Some((host, runs))
    });
    let early = Early {
        home,
        program,
        folder,
        started,
    };
    *EARLY.lock().unwrap_or_else(PoisonError::into_inner) = Some(early);
}

/// The host that was started early, once, if it fits a session that is opened now.
pub(super) async fn take(home: &Path, program: &Path) -> Option<(Waiting, Runs)> {
    let early = EARLY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()?;
    let folder = std::env::current_dir().ok()?;
    let fits = early.home == home && early.program == program && early.folder == folder;
    let started = early.started.await.ok()??;
    fits.then_some(started)
}

/// End the host that was started early, if nothing needed it: the session that was asked for
/// runs in one already.
pub(super) fn end() {
    let early = EARLY.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(early) = early {
        tokio::spawn(async move { drop(early.started.await) });
    }
}
