//! `servo session take <id>`: bring what is new in a fork into the files of the checkout it
//! was forked from, and reverse that again.
//!
//! The git work is that of [`Ground`]. What was taken is in the log of the fork, and the
//! model of the source is told of it with the owner's next message.

use std::io::{self, IsTerminal as _};
use std::path::Path;

use servo_agent_core::host::HostFiles;
use servo_agent_core::{SessionStore, StoreError, TurnLock};
use servo_agent_plugin_worktree::git::take::{Changes, Since};
use servo_agent_plugin_worktree::taken::{self, Note};
use servo_agent_sdk::protocol::EventPayload;
use servo_agent_sdk::{
    ChangeStatus, ChangedFile, CommittedPayload, Event, JOBS_DIR, SESSION_RUN_DIR, SessionId,
};

use super::{Own, state};
use crate::agent::Ground;
use crate::app::Given;
use crate::args::{Fail, TakeHow};
use crate::out::Out;
use crate::sessions::{self, moving};
use crate::style;
use crate::worktree::refused;
use crate::worktree_cmd::{Ask, on_terminal};

pub(crate) fn run(id: &str, how: TakeHow, given: &Given) -> Result<u8, Fail> {
    let (store, _) = sessions::store()?;
    let mut on_terminal = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
        true => Some(&mut on_terminal),
        false => None,
    };
    let mut out = Out::stdout();
    let mut say = |line: String| out.line(style::stdout(line)).map(drop);
    let fork = Fork::open(&store, id, given)?;
    match how {
        TakeHow::Undo => fork.untake(&mut say)?,
        TakeHow::Yes => fork.take(None, &mut say)?,
        TakeHow::Ask => {
            let ask = ask.ok_or_else(|| {
                Fail::new(
                    "there is no terminal to ask on",
                    "pass --yes to take the changes",
                )
            })?;
            fork.take(Some(ask), &mut say)?;
        }
    }
    Ok(0)
}

/// Where what is said goes.
type Say<'a> = &'a mut dyn FnMut(String) -> Result<(), Fail>;

/// A take that still stands.
struct Taken {
    snapshot: String,
    to: String,
    files: Vec<String>,
}

/// The takes that stand, oldest first, of the fork whose log is `events`. Those of a fork it
/// was itself made from are not among them.
fn standing(events: &[Event]) -> Vec<Taken> {
    let mut standing = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::SessionMoved { fork: Some(_), .. } => standing.clear(),
            EventPayload::ForkTaken {
                snapshot,
                to,
                files,
            } => standing.push(Taken {
                snapshot: snapshot.clone(),
                to: to.clone(),
                files: files.clone(),
            }),
            EventPayload::ForkUntaken { .. } => {
                standing.pop();
            }
            _ => {}
        }
    }
    standing
}

/// A fork with a worktree of its own, which nobody else can open meanwhile.
struct Fork<'a> {
    store: &'a SessionStore,
    given: &'a Given,
    open: servo_agent_core::OpenSession,
    /// The session it was forked from, which may be gone.
    source: SessionId,
    own: Own,
    taken: Vec<Taken>,
}

impl<'a> Fork<'a> {
    fn open(store: &'a SessionStore, id: &str, given: &'a Given) -> Result<Self, Fail> {
        let id = store.resolve(id).map_err(sessions::fail)?;
        let locked = crate::agent::lock(store, &id)?;
        if !moving::settle(&locked) {
            return Err(Fail::new(
                format!("a command session {id} left running could not be settled"),
                "stop what it left running, then take its changes",
            ));
        }
        let open = moving::opened(locked)?;
        let Some(from) = open.meta().forked_from else {
            return Err(Fail::new(
                format!("session {id} is not a fork"),
                "name the fork; servo session ls prints the ids",
            ));
        };
        let Some(own) = from.workspace.and_then(Own::of) else {
            return Err(Fail::new(
                format!("the fork {id} works in its source's folder, so its changes are there"),
                "only a fork with a worktree of its own has changes to take",
            ));
        };
        let taken = standing(open.events());
        Ok(Self {
            store,
            given,
            open,
            source: from.session_id,
            own,
            taken,
        })
    }

    fn branch(&self) -> &str {
        &self.own.held.branch
    }

    /// Keep the source from running a turn, unless it is gone.
    fn hold(&self) -> Result<Option<TurnLock>, Fail> {
        match self.store.hold_turns(&self.source) {
            Ok(Some(lock)) => Ok(Some(lock)),
            Ok(None) => Err(Fail::new(
                format!("session {} is running a turn", self.source),
                "try again when it is finished",
            )),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(error) => Err(sessions::fail(error)),
        }
    }

    /// What the source runs besides a turn, which may be writing files.
    fn busy(&self) -> Option<String> {
        let home = self.store.root().parent()?;
        let host = HostFiles::new(home).find(&self.source).ok()??;
        let jobs = self.store.dir(&self.source).ok()?;
        let jobs = std::fs::read_dir(jobs.join(JOBS_DIR).join(SESSION_RUN_DIR));
        let jobs = jobs.map_or(0, |jobs| jobs.flatten().count());
        let counted = |count: usize, one: &str| match count {
            0 => None,
            1 => Some(format!("1 {one}")),
            count => Some(format!("{count} {one}s")),
        };
        let agents = usize::try_from(host.agents).unwrap_or(usize::MAX);
        let running: Vec<String> = [counted(jobs, "job"), counted(agents, "agent")]
            .into_iter()
            .flatten()
            .collect();
        (!running.is_empty()).then(|| {
            format!(
                "Session {} is running {}, which may be writing files.",
                self.source,
                running.join(" and ")
            )
        })
    }

    /// What is new since the last take, or since the start.
    fn untaken(&self, ground: &Ground) -> Result<Changes, Fail> {
        ground.new_in_fork(
            &self.own.path,
            &self.own.source,
            Since {
                start: &self.own.held.start,
                taken: self.taken.last().map(|taken| taken.snapshot.as_str()),
            },
        )
    }

    fn take(self, ask: Option<Ask<'_>>, say: Say<'_>) -> Result<(), Fail> {
        for (folder, what, hint) in [
            (
                &self.own.path,
                "the worktree of the fork",
                "resuming the fork makes its worktree again",
            ),
            (
                &self.own.source,
                "the checkout it was forked from",
                "its work is on its branch; merge that where you need it",
            ),
        ] {
            if !folder.is_dir() {
                return Err(Fail::new(
                    format!("{}, {what}, is gone", folder.display()),
                    hint,
                ));
            }
        }
        let ground = Ground::for_fork(&self.own.source, self.given)?;
        let mut held = self.hold()?;
        let mut changes = self.untaken(&ground)?;
        if changes.files.is_empty() {
            say(format!("Nothing is new in {}.", self.branch()))?;
            return left_out(&changes, say);
        }
        let busy = self.busy();
        match ask {
            None => {
                if let Some(busy) = busy {
                    say(busy)?;
                }
            }
            Some(ask) => {
                self.fitting(ground.apply(&changes, true)?)?;
                // The source can go on while the question is open.
                drop(held.take());
                let to = changes.to().display();
                say(format!("New in {}:", self.branch()))?;
                for file in &changes.files {
                    say(format!("  {}", line(file)))?;
                }
                left_out(&changes, say)?;
                if let Some(busy) = busy {
                    say(busy)?;
                }
                let question = format!("Bring {} into {to}? [y/N] ", count(changes.files.len()));
                let answer = ask(&style::stdout(question).to_string()).map_err(|error| {
                    Fail::new(
                        format!("the answer could not be read: {error}"),
                        "run it in a terminal",
                    )
                })?;
                let answer = answer.trim();
                if !["y", "yes"]
                    .iter()
                    .any(|yes| answer.eq_ignore_ascii_case(yes))
                {
                    return say("Nothing was taken.".to_owned());
                }
                held = self.hold()?;
                let now = self.untaken(&ground)?;
                if now.tree != changes.tree {
                    return Err(Fail::new(
                        "the files of the fork changed after they were shown, so nothing was taken",
                        "run it again to see what is new now",
                    ));
                }
                changes = now;
            }
        }
        self.write(&ground, &changes, say)?;
        drop(held);
        left_out(&changes, say)
    }

    /// Say which files do not fit, if there are any.
    fn fitting(&self, misfits: Vec<String>) -> Result<(), Fail> {
        if misfits.is_empty() {
            return Ok(());
        }
        let what = match misfits.len() {
            1 => "1 file does not fit",
            _ => &format!("{} files do not fit", misfits.len()),
        };
        Err(Fail::new(
            format!("{what}, so nothing was taken: {}", misfits.join(", ")),
            format!(
                "to combine them, commit in the fork, then run git merge {} in {}",
                self.branch(),
                self.own.source.display()
            ),
        ))
    }

    fn write(self, ground: &Ground, changes: &Changes, say: Say<'_>) -> Result<(), Fail> {
        let id = self.open.meta().id;
        // Before the files are written: git may clean up a commit that nothing names.
        ground.note(changes, &id)?;
        self.fitting(ground.apply(changes, false)?)?;
        let to = changes.to().to_string_lossy().into_owned();
        let files: Vec<String> = changes.files.iter().map(|file| file.path.clone()).collect();
        let Self {
            store,
            open,
            source,
            own,
            taken,
            ..
        } = self;
        let branch = own.held.branch;
        let recorded = store.record(
            open,
            CommittedPayload::ForkTaken {
                snapshot: changes.snapshot.clone(),
                to: to.clone(),
                files: files.clone(),
            },
        );
        if let Err(error) = recorded {
            // Not known, it could neither be reversed nor left out of the next take.
            let before = taken.last().map(|taken| taken.snapshot.as_str());
            let back = Changes::of_take(changes.to(), &own.held.start, before, &changes.snapshot)
                .map_err(refused)
                .and_then(|back| ground.apply(&back, false));
            let fail = sessions::fail(error);
            return Err(match back {
                Ok(misfits) if misfits.is_empty() => fail,
                _ => Fail::new(
                    format!("{}. The files stay changed in {to}", fail.problem()),
                    fail.hint().to_owned(),
                ),
            });
        }
        say(format!(
            "Took {} from {branch} into {to}, uncommitted.",
            count(files.len())
        ))?;
        tell(
            store,
            &source,
            Note {
                branch,
                to,
                files,
                snapshot: changes.snapshot.clone(),
                undone: false,
            },
            say,
        )
    }

    fn untake(mut self, say: Say<'_>) -> Result<(), Fail> {
        let Some(last) = self.taken.pop() else {
            return Err(Fail::new(
                format!(
                    "nothing that was taken from {} is left to put back",
                    self.branch()
                ),
                "servo session take brings its changes",
            ));
        };
        let id = self.open.meta().id;
        let _held = self.hold()?;
        let to = Path::new(&last.to);
        let before = self.taken.last().map(|taken| taken.snapshot.as_str());
        let changes =
            Changes::of_take(to, &self.own.held.start, before, &last.snapshot).map_err(refused)?;
        let ground = Ground::for_fork(to, self.given)?;
        let misfits = ground.apply(&changes, false)?;
        if !misfits.is_empty() {
            return Err(Fail::new(
                format!(
                    "these changed since they were taken, so nothing was put back: {}",
                    misfits.join(", ")
                ),
                format!("undo your changes to them in {} first", last.to),
            ));
        }
        let snapshot = last.snapshot.clone();
        self.store
            .record(self.open, CommittedPayload::ForkUntaken { snapshot })
            .map_err(sessions::fail)?;
        // One that stays holds a commit and nothing else.
        let _ = ground.note(&changes, &id);
        let branch = self.own.held.branch;
        say(format!(
            "Put back {} in {} that came from {branch}. They can be taken again.",
            count(last.files.len()),
            last.to
        ))?;
        tell(
            self.store,
            &self.source,
            Note {
                branch,
                to: last.to,
                files: last.files,
                snapshot: last.snapshot,
                undone: true,
            },
            say,
        )
    }
}

/// Have the model of `source` told, if there still is such a session.
fn tell(store: &SessionStore, source: &SessionId, note: Note, say: Say<'_>) -> Result<(), Fail> {
    let there = store.dir(source).is_ok_and(|dir| dir.is_dir());
    if !there {
        return Ok(());
    }
    let left = state(store, source)
        .map_err(|error| error.to_string())
        .and_then(|state| taken::leave(&state, note).map_err(|error| error.to_string()));
    match left {
        Ok(()) => Ok(()),
        Err(why) => say(format!(
            "The model of session {source} could not be told: {why}."
        )),
    }
}

/// Name what is new and stays in the fork.
fn left_out(changes: &Changes, say: Say<'_>) -> Result<(), Fail> {
    if changes.left_out.is_empty() {
        return Ok(());
    }
    say(format!(
        "Not taken, because submodules and files that configure Servo are yours to change: {}.",
        changes.left_out.join(", ")
    ))
}

fn count(files: usize) -> String {
    match files {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    }
}

/// One file on one line: what happened to it, its name, and its lines.
fn line(file: &ChangedFile) -> String {
    let letter = match file.status {
        ChangeStatus::Added => 'A',
        ChangeStatus::Deleted => 'D',
        ChangeStatus::Renamed => 'R',
        _ => 'M',
    };
    let mut line = match &file.renamed_from {
        Some(from) => format!("{letter} {from} -> {}", file.path),
        None => format!("{letter} {}", file.path),
    };
    if let Some(counts) = &file.counts {
        for (sign, lines) in [('+', counts.added), ('-', counts.removed)] {
            if lines > 0 {
                line.push_str(&format!(" {sign}{lines}"));
            }
        }
    }
    line
}

#[cfg(test)]
mod tests;
