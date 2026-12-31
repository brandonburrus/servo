//! Telling the owner about a session that no terminal shows: in its host's file, where other
//! terminals find it, and by a notification of the system.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use servo_agent_core::host::{HostNews, NewsKind, Teller};
use servo_agent_sdk::helpers::program;
use servo_agent_sdk::{
    AttentionKind, EventPayload, Notifications, OwnerNotice, OwnerNotices, RunTells, SessionHandle,
    TransientPayload,
};
use tokio::process::Command;
use tokio::task::JoinSet;

use super::keep::now;
use crate::workflows::Begun;

/// How long a program may take to show a notification.
pub(super) const PATIENCE: Duration = Duration::from_secs(10);

/// What the owner of a session is told while no surface shows it.
pub(super) struct Telling {
    /// How it is shown, unless the owner turned that off.
    by: Option<Arc<dyn Notify>>,
    /// What they want to be told of.
    of: Notifications,
    /// Which ends of the run they want to be told of that began with a message, and whether it
    /// still goes on. It counts until somebody says something else.
    run: Option<(RunTells, bool)>,
    /// What came of the workflow that this process began, when it began one.
    begun: Option<Begun>,
    notices: OwnerNotices,
    news: Option<HostNews>,
    /// The notifications that are on their way.
    sending: JoinSet<()>,
    /// Where an app says that it tells the owner in place of the host.
    home: PathBuf,
}

impl Telling {
    pub(super) fn new(by: Option<Arc<dyn Notify>>, of: Notifications, home: &Path) -> Self {
        Self {
            by,
            of,
            run: None,
            begun: None,
            notices: OwnerNotices::default(),
            news: None,
            sending: JoinSet::new(),
            home: home.to_path_buf(),
        }
    }

    /// The same for a session that begins with a workflow, which has failed when that did not
    /// finish.
    pub(super) fn with_workflow(mut self) -> Self {
        self.begun = Some(Begun::known());
        self
    }

    /// Take in what the log of the session has, with or without a surface that shows it.
    pub(super) fn follow(&mut self, event: &EventPayload) {
        if let Some(begun) = &mut self.begun {
            begun.follow(event);
        }
        match event {
            EventPayload::RunStarted { terms } => self.run = terms.tells.map(|tells| (tells, true)),
            EventPayload::RunEnded { .. } => {
                if let Some((_, goes_on)) = &mut self.run {
                    *goes_on = false;
                }
            }
            EventPayload::UserMessage { .. } => self.run = self.run.filter(|(_, goes_on)| *goes_on),
            _ => {}
        }
    }

    /// Take in something that happened in `session` while its owner did not have it in view. A
    /// surface that is `shown` tells them itself.
    pub(super) fn happened(
        &mut self,
        session: &dyn SessionHandle,
        what: &TransientPayload,
        shown: bool,
    ) {
        let of = match self.run {
            Some((tells, _)) => told_of(self.of, tells),
            None => self.of,
        };
        let failed = self.failed(what);
        let Some(notice) = of.notice(failed.as_ref().unwrap_or(what)) else {
            return;
        };
        let kind = match notice.kind {
            AttentionKind::NeedsYou => NewsKind::NeedsYou,
            AttentionKind::Error => NewsKind::Error,
            AttentionKind::Finished => NewsKind::Finished,
            _ => return,
        };
        self.news = Some(HostNews {
            at: now(),
            kind,
            line: notice.line.clone(),
        });
        if !shown {
            let due = self.notices.take_in(notice, Instant::now());
            self.send(session, due);
        }
    }

    /// `what` as an error, when it says that the work is over, and the workflow that it was for
    /// did not finish.
    fn failed(&self, what: &TransientPayload) -> Option<TransientPayload> {
        let TransientPayload::Attention {
            kind: AttentionKind::Finished,
            ..
        } = what
        else {
            return None;
        };
        // Why is in the log. It can hold what a command printed.
        let name = self.begun.as_ref()?.unfinished()?;
        Some(TransientPayload::Attention {
            kind: AttentionKind::Error,
            line: format!("The workflow {name} did not finish"),
            work_ms: None,
            agents: None,
        })
    }

    /// What the host's file has to say of it, until the owner has `session` `in_view`. A
    /// surface that is `shown` tells them itself.
    pub(super) fn news(
        &mut self,
        session: &dyn SessionHandle,
        shown: bool,
        in_view: bool,
    ) -> Option<HostNews> {
        if in_view {
            self.news = None;
        }
        if shown {
            self.notices.seen();
        } else {
            let due = self.notices.due(Instant::now());
            self.send(session, due);
        }
        self.news.clone()
    }

    /// Say what is left to say of a session that has ended, and wait until it is said.
    pub(super) async fn finish(mut self, session: &dyn SessionHandle) {
        let due = self.notices.due(Instant::now() + OwnerNotices::APART);
        self.send(session, due);
        while self.sending.join_next().await.is_some() {}
    }

    fn send(&mut self, session: &dyn SessionHandle, due: Option<OwnerNotice>) {
        let (Some(by), Some(notice)) = (&self.by, due) else {
            return;
        };
        let title = session.title().map(|title| session.redact_text(&title));
        let (by, title) = (Arc::clone(by), OwnerNotice::heading(title.as_deref()));
        let home = self.home.clone();
        self.sending.spawn(async move {
            let by_app = tokio::task::spawn_blocking(move || Teller::is_there(&home)).await;
            if !by_app.unwrap_or(false) {
                by.notify(&title, &notice.line).await;
            }
        });
    }
}

/// What of `all` the owner is told of a run of which they want to hear these ends.
pub(super) fn told_of(all: Notifications, tells: RunTells) -> Notifications {
    let (error, finished) = match tells {
        RunTells::Problems => (true, false),
        RunTells::Never => (false, false),
        _ => (true, true),
    };
    let mut told = all;
    told.error &= error;
    told.finished &= finished;
    // The owner waits for a turn of their own, and here they asked to be told of each.
    told.min_work_s = 0;
    told
}

/// Shows a notification outside of any terminal.
#[async_trait]
pub(super) trait Notify: Send + Sync {
    /// Show `line` under `title`. One that cannot be shown is lost: nobody is there to be
    /// told of that either.
    async fn notify(&self, title: &str, line: &str);
}

/// Whether the program of the system is found on `PATH`.
static BY_NAME: AtomicBool = AtomicBool::new(cfg!(test));

/// Find what shows a notification on `PATH`, also where the system has one place for it.
pub(crate) fn by_name() {
    BY_NAME.store(true, Ordering::Relaxed);
}

/// A program that comes with the system, or with its desktop.
#[derive(Clone, Copy, Debug)]
pub(super) enum Program {
    Osascript,
    NotifySend,
}

/// Whether what comes with the system is found on `PATH`, as tests have it.
pub(crate) fn is_by_name() -> bool {
    BY_NAME.load(Ordering::Relaxed)
}

/// Show `line` under `title`, where no session has something to say.
pub(crate) async fn notify(title: &str, line: &str) {
    Program::HERE.notify(title, line).await;
}

impl Program {
    /// The one this system has, if it has any.
    pub(super) const HERE: Self = if cfg!(target_os = "macos") {
        Self::Osascript
    } else {
        Self::NotifySend
    };

    /// `None` when there is no program that may be run, and the notification is lost.
    fn command(self, title: &str, line: &str) -> Option<Command> {
        self.named(BY_NAME.load(Ordering::Relaxed), title, line)
    }

    /// The command, whose program is found on `PATH` when it is run `by_name`.
    fn named(self, by_name: bool, title: &str, line: &str) -> Option<Command> {
        let (name, how): (_, &[&str]) = match self {
            // The text is what the script is given and never a part of it.
            Self::Osascript => (
                // A folder of the project can come first on `PATH`, and a sandboxed command
                // could put a program of its own there for this process to run.
                if by_name {
                    "osascript"
                } else {
                    "/usr/bin/osascript"
                },
                &[
                    "-e",
                    "on run argv",
                    "-e",
                    "display notification (item 2 of argv) with title (item 1 of argv)",
                    "-e",
                    "end run",
                ],
            ),
            Self::NotifySend => ("notify-send", &["--app-name=Servo"]),
        };
        // A session's folders are kept out of the search for every host.
        let mut command = match self {
            Self::NotifySend if !by_name => {
                Command::from(program::command(name, Path::new("/")).ok()?)
            }
            _ => Command::new(name),
        };
        command
            .args(how)
            // A title can start as an option does, and `-e` would be another script.
            .arg("--")
            .args([title, line])
            // The folder of the session may be gone, and holds what a model wrote: no
            // program is to be found by a relative entry of `PATH` in it.
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        Some(command)
    }
}

#[async_trait]
impl Notify for Program {
    async fn notify(&self, title: &str, line: &str) {
        if let Some(command) = self.command(title, line) {
            run(command, PATIENCE).await;
        }
    }
}

/// Run `command` for at most `patience`, whatever comes of it.
async fn run(mut command: Command, patience: Duration) {
    if let Ok(mut program) = command.spawn() {
        let _ = tokio::time::timeout(patience, program.wait()).await;
    }
}

#[cfg(test)]
mod tests;
