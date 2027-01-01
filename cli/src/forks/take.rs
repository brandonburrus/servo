//! `servo session take <id>` and `/fork take`: bring what is new in a fork into the files of
//! the checkout it was forked from, and reverse that again.
//!
//! The git work is that of [`Ground`]. What was taken is in the log of the fork, and the
//! model of the source is told of it with the owner's next message.

use std::io::{self, IsTerminal as _};
use std::path::Path;
use std::sync::Arc;

use servo_agent_core::host::HostFiles;
use servo_agent_core::{OpenSession, SessionStore, StoreError, TurnLock};
use servo_agent_plugin_sdk::protocol::EventPayload;
use servo_agent_plugin_sdk::{
    ChangeStatus, ChangedFile, Error, Event, FileDiff, ForkChanges, ForkTake, JOBS_DIR,
    SESSION_RUN_DIR, SessionHandle, SessionId, Taken,
};
use servo_agent_plugin_worktree::git::take::{self, Changes, Since};
use servo_agent_plugin_worktree::taken::{self, Note};

use super::{Own, state};
use crate::agent::Ground;
use crate::app::Given;
use crate::args::{Fail, TakeHow};
use crate::manager::failed;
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
    let id = store.resolve(id).map_err(sessions::fail)?;
    let (fork, log) = Fork::closed(&store, &id, given)?;
    match how {
        TakeHow::Undo => told_back(&fork.untake(log)?, &mut say)?,
        TakeHow::Yes => fork.take_unasked(log, &mut say)?,
        TakeHow::Ask => {
            let ask = ask.ok_or_else(|| {
                Fail::new(
                    "there is no terminal to ask on",
                    "pass --yes to take the changes",
                )
            })?;
            fork.take_asked(log, ask, &mut say)?;
        }
    }
    Ok(0)
}

/// Where what is said goes.
type Say<'a> = &'a mut dyn FnMut(String) -> Result<(), Fail>;

/// A take that still stands.
struct Standing {
    /// When it was, which orders the takes of several forks.
    at: String,
    snapshot: String,
    to: String,
    files: Vec<String>,
}

/// The takes that stand, oldest first, of the fork whose log is `events`. Those of a fork it
/// was itself made from are not among them.
fn standing(events: &[Event]) -> Vec<Standing> {
    let mut standing = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::SessionMoved { fork: Some(_), .. } => standing.clear(),
            EventPayload::ForkTaken {
                snapshot,
                to,
                files,
            } => standing.push(Standing {
                at: event
                    .stamp
                    .as_ref()
                    .map(|stamp| stamp.ts.clone())
                    .unwrap_or_default(),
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

/// The log of a fork whose changes are taken, which nothing else is added to meanwhile.
pub(crate) enum Log<'a> {
    /// Nobody else can open the fork.
    Closed(Box<OpenSession>),
    /// It is open, and `write` has whoever holds it write its log.
    Running {
        write: &'a dyn Fn(ForkTake) -> Result<(), Fail>,
        _turns: TurnLock,
    },
}

impl<'a> Log<'a> {
    /// That of the fork `id`, which is open. No turn starts in it for as long as this is held.
    pub(crate) fn running(
        store: &SessionStore,
        id: &SessionId,
        write: &'a dyn Fn(ForkTake) -> Result<(), Fail>,
    ) -> Result<Self, Fail> {
        match store.hold_turns(id).map_err(sessions::fail)? {
            Some(turns) => Ok(Self::Running {
                write,
                _turns: turns,
            }),
            None => Err(in_a_turn(id)),
        }
    }

    /// Add `take`, and give back what keeps the fork as it is.
    fn write(self, store: &SessionStore, take: ForkTake) -> Result<(), Fail> {
        match self {
            Self::Closed(open) => {
                let payload = servo_agent_core::taken(take)
                    .map_err(|error| Fail::new(error.message(), "update Servo"))?;
                store.record(*open, payload).map_err(sessions::fail)
            }
            Self::Running { write, _turns } => write(take),
        }
    }
}

/// Why `changes`, which were just made, could not be written down: `fail`. The files are made
/// as they were, so that they are what the log says.
fn unwritten(ground: &Ground, changes: &Changes, fail: Fail) -> Fail {
    match ground.apply(&changes.reversed(), false) {
        Ok(misfits) if misfits.is_empty() => fail,
        _ => Fail::new(
            format!(
                "{}. The files stay changed in {}",
                fail.problem(),
                changes.to().display()
            ),
            fail.hint().to_owned(),
        ),
    }
}

fn in_a_turn(id: &SessionId) -> Fail {
    Fail::new(
        format!("session {id} is running a turn"),
        "try again when it is finished",
    )
}

/// What is new in a fork, for the person to look at.
struct Shown {
    changes: Changes,
    misfits: Vec<String>,
}

/// A fork with a worktree of its own.
pub(crate) struct Fork<'a> {
    store: &'a SessionStore,
    given: &'a Given,
    id: SessionId,
    /// The session it was forked from, which may be gone.
    source: SessionId,
    own: Own,
    taken: Vec<Standing>,
}

impl<'a> Fork<'a> {
    /// The fork `id`, as its log is now. It can be open.
    pub(crate) fn stored(
        store: &'a SessionStore,
        id: &SessionId,
        given: &'a Given,
    ) -> Result<Self, Fail> {
        let events = store.committed(id).map_err(sessions::fail)?;
        Self::of(store, id, &events, given)
    }

    /// The fork `id`, which nobody has open, and its log.
    pub(crate) fn closed(
        store: &'a SessionStore,
        id: &SessionId,
        given: &'a Given,
    ) -> Result<(Self, Log<'static>), Fail> {
        let locked = crate::agent::lock(store, id)?;
        if !moving::settle(&locked) {
            return Err(Fail::new(
                format!("a command session {id} left running could not be settled"),
                "stop what it left running, then take its changes",
            ));
        }
        let open = moving::opened(locked)?;
        let fork = Self::of(store, id, open.events(), given)?;
        Ok((fork, Log::Closed(Box::new(open))))
    }

    /// The fork of `source` whose changes were taken last and still stand. `None` when there
    /// is none, or when something taken from `source` itself still stands.
    pub(crate) fn taken_last(
        store: &SessionStore,
        source: &SessionId,
    ) -> Result<Option<SessionId>, Fail> {
        let own = store.committed(source).map_err(sessions::fail)?;
        if !standing(&own).is_empty() {
            return Ok(None);
        }
        let stored = store.list(None).map_err(sessions::fail)?.entries;
        let forks = stored.into_iter().filter(|meta| {
            let from = meta.forked_from.as_ref();
            from.is_some_and(|from| from.session_id == *source && from.workspace.is_some())
        });
        let mut last = None;
        for fork in forks {
            // One that cannot be read is no reason to leave the others.
            let Ok(events) = store.committed(&fork.id) else {
                continue;
            };
            let taken = standing(&events).pop();
            last = last.max(taken.map(|taken| (taken.at, fork.id)));
        }
        Ok(last.map(|(_, fork)| fork))
    }

    fn of(
        store: &'a SessionStore,
        id: &SessionId,
        events: &[Event],
        given: &'a Given,
    ) -> Result<Self, Fail> {
        let from = events.iter().find_map(|event| match &event.payload {
            EventPayload::SessionCreated { forked_from, .. } => forked_from.clone(),
            _ => None,
        });
        let Some(from) = from else {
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
        Ok(Self {
            store,
            given,
            id: id.clone(),
            source: from.session_id,
            own,
            taken: standing(events),
        })
    }

    fn branch(&self) -> &str {
        &self.own.held.branch
    }

    /// Keep the source from running a turn, unless it is gone.
    fn hold(&self) -> Result<Option<TurnLock>, Fail> {
        match self.store.hold_turns(&self.source) {
            Ok(Some(lock)) => Ok(Some(lock)),
            Ok(None) => Err(in_a_turn(&self.source)),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(error) => Err(sessions::fail(error)),
        }
    }

    /// What the two sessions run besides a turn, which may be writing files.
    fn busy(&self) -> Option<String> {
        let running = [&self.id, &self.source].into_iter().filter_map(|id| {
            let running = running(self.store, id)?;
            Some(format!("session {id} is running {running}"))
        });
        let running: Vec<String> = running.collect();
        let mut said = running.join(", and ");
        said.get_mut(..1)?.make_ascii_uppercase();
        Some(format!("{said}, which may be writing files."))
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

    /// What a take is made with, while both folders are there.
    fn ground(&self) -> Result<Ground, Fail> {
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
        Ground::for_fork(&self.own.source, self.given)
    }

    fn look(&self) -> Result<Shown, Fail> {
        let ground = self.ground()?;
        let changes = self.untaken(&ground)?;
        let misfits = ground.apply(&changes, true)?;
        Ok(Shown { changes, misfits })
    }

    /// What is new in it, for a surface to show.
    pub(crate) fn changes(&self) -> Result<ForkChanges, Fail> {
        let Shown { changes, misfits } = self.look()?;
        let to = changes.to().to_string_lossy();
        Ok(
            ForkChanges::new(self.id.clone(), self.branch(), to, changes.tree.clone())
                .with_files(changes.files)
                .with_left_out(changes.left_out)
                .with_misfits(misfits)
                .with_busy(self.busy()),
        )
    }

    /// How one of the files that [`changes`](Self::changes) gave differs.
    pub(crate) fn file(&self, file: &ChangedFile) -> Result<FileDiff, Fail> {
        take::hunks(&self.own.path, file).map_err(refused)
    }

    /// Bring what is new into the source's files. With `seen`, only if it still is what
    /// [`ForkChanges::seen`] said. No files are given back when nothing is new.
    pub(crate) fn take(&self, log: Log<'_>, seen: Option<&str>) -> Result<Taken, Fail> {
        let ground = self.ground()?;
        let _held = self.hold()?;
        let changes = self.untaken(&ground)?;
        if seen.is_some_and(|seen| seen != changes.tree) {
            return Err(Fail::new(
                "the files of the fork changed after they were shown, so nothing was taken",
                "look at what is new now, and take that",
            ));
        }
        let mut notes = Vec::new();
        if !changes.files.is_empty() {
            self.write(&ground, &changes, log)?;
            notes.extend(self.tell(&changes, changes.to(), false));
        }
        notes.extend(left_out(&changes.left_out));
        let files = changes.files.iter().map(|file| file.path.clone()).collect();
        Ok(Taken::new(self.branch(), changes.to().to_string_lossy(), files).with_notes(notes))
    }

    /// Say which files do not fit, if there are any.
    fn fitting(&self, misfits: &[String]) -> Result<(), Fail> {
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

    fn write(&self, ground: &Ground, changes: &Changes, log: Log<'_>) -> Result<(), Fail> {
        // Before the files are written: git may clean up a commit that nothing names.
        ground.note(changes, &self.id)?;
        self.fitting(&ground.apply(changes, false)?)?;
        let to = changes.to().to_string_lossy();
        let recorded = log.write(
            self.store,
            ForkTake::Taken {
                snapshot: changes.snapshot.clone(),
                to: to.clone().into_owned(),
                files: changes.files.iter().map(|file| file.path.clone()).collect(),
            },
        );
        let Err(fail) = recorded else {
            return Ok(());
        };
        // Not known, it could neither be reversed nor left out of the next take.
        Err(unwritten(ground, changes, fail))
    }

    /// Reverse the last take that stands.
    pub(crate) fn untake(&self, log: Log<'_>) -> Result<Taken, Fail> {
        let Some((last, before)) = self.taken.split_last() else {
            return Err(Fail::new(
                format!(
                    "nothing that was taken from {} is left to put back",
                    self.branch()
                ),
                "take its changes first",
            ));
        };
        let _held = self.hold()?;
        let to = Path::new(&last.to);
        let before = before.last().map(|taken| taken.snapshot.as_str());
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
        if let Err(fail) = log.write(self.store, ForkTake::Untaken { snapshot }) {
            // By the log the files still have the take, and the next one goes by the log.
            return Err(unwritten(&ground, &changes, fail));
        }
        // One that stays holds a commit and nothing else.
        let _ = ground.note(&changes, &self.id);
        let notes = self.tell(&changes, to, true).into_iter().collect();
        Ok(Taken::new(self.branch(), &last.to, last.files.clone()).with_notes(notes))
    }

    /// Have the model of the source told what became of `changes`, if there still is such a
    /// session. What is given back says that it could not be.
    fn tell(&self, changes: &Changes, to: &Path, undone: bool) -> Option<String> {
        let (store, source) = (self.store, &self.source);
        if !store.dir(source).is_ok_and(|dir| dir.is_dir()) {
            return None;
        }
        let note = Note {
            branch: self.branch().to_owned(),
            to: to.to_string_lossy().into_owned(),
            files: changes.files.iter().map(|file| file.path.clone()).collect(),
            snapshot: changes.snapshot.clone(),
            undone,
        };
        let left = state(store, source)
            .map_err(|error| error.to_string())
            .and_then(|state| taken::leave(&state, note).map_err(|error| error.to_string()));
        let why = left.err()?;
        Some(format!(
            "The model of session {source} could not be told: {why}."
        ))
    }

    /// Take without a question.
    fn take_unasked(&self, log: Log<'_>, say: Say<'_>) -> Result<(), Fail> {
        let busy = self.busy();
        let taken = self.take(log, None)?;
        if let Some(busy) = busy.filter(|_| !taken.files.is_empty()) {
            say(busy)?;
        }
        told(&taken, say)
    }

    /// Show what is new, and take it once `ask` was answered with a yes.
    fn take_asked(&self, log: Log<'_>, ask: Ask<'_>, say: Say<'_>) -> Result<(), Fail> {
        drop(self.hold()?);
        let Shown { changes, misfits } = self.look()?;
        if changes.files.is_empty() {
            say(format!("Nothing is new in {}.", self.branch()))?;
            return left_out(&changes.left_out).map_or(Ok(()), say);
        }
        self.fitting(&misfits)?;
        let to = changes.to().display();
        say(format!("New in {}:", self.branch()))?;
        for file in &changes.files {
            say(format!("  {}", line(file)))?;
        }
        for more in [left_out(&changes.left_out), self.busy()] {
            more.map_or(Ok(()), &mut *say)?;
        }
        let question = format!("Bring {} into {to}? [y/N] ", count(changes.files.len()));
        // The source can go on while the question is open.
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
        told(&self.take(log, Some(&changes.tree))?, say)
    }
}

/// Do `work` with the fork `id`, whose log it adds to. The fork can be open as `here`, in
/// another process, or nowhere.
pub(crate) async fn with(
    given: &Given,
    id: &SessionId,
    here: Option<Arc<dyn SessionHandle>>,
    work: impl FnOnce(&Fork<'_>, Log<'_>) -> Result<Taken, Fail> + Send + 'static,
) -> servo_agent_plugin_sdk::Result<Taken> {
    let (given, id) = (given.clone(), id.clone());
    let mut away = None;
    if here.is_none() {
        let hosts = crate::host::for_script().map_err(failed)?;
        away = hosts.running(&id).await?;
    }
    let open = here.or_else(|| away.clone().map(|away| away as Arc<dyn SessionHandle>));
    let runtime = tokio::runtime::Handle::current();
    let done = tokio::task::spawn_blocking(move || {
        let (store, _) = sessions::store()?;
        let Some(open) = open else {
            let (fork, log) = Fork::closed(&store, &id, &given)?;
            return work(&fork, log);
        };
        let write = |take| {
            let written = runtime.block_on(open.record_take(take));
            written.map_err(|error| Fail::new(error.message(), "try again"))
        };
        // No turn can add to what is read from here on.
        let log = Log::running(&store, &id, &write)?;
        let fork = Fork::stored(&store, &id, &given)?;
        work(&fork, log)
    });
    let done = done.await;
    if let Some(away) = away {
        let _ = away.leave().await;
    }
    done.map_err(|error| Error::Other(format!("the files of the fork: {error}")))?
        .map_err(failed)
}

/// What session `id` runs besides a turn, when it is open.
fn running(store: &SessionStore, id: &SessionId) -> Option<String> {
    let home = store.root().parent()?;
    let host = HostFiles::new(home).find(id).ok()??;
    let jobs = store.dir(id).ok()?.join(JOBS_DIR).join(SESSION_RUN_DIR);
    let jobs = std::fs::read_dir(jobs).map_or(0, |jobs| jobs.flatten().count());
    let agents = usize::try_from(host.agents).unwrap_or(usize::MAX);
    let counted = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {one}s")),
    };
    let running: Vec<String> = [counted(jobs, "job"), counted(agents, "agent")]
        .into_iter()
        .flatten()
        .collect();
    (!running.is_empty()).then(|| running.join(" and "))
}

/// Say what was taken, and what there is to know about it.
fn told(taken: &Taken, say: Say<'_>) -> Result<(), Fail> {
    let Taken { branch, to, .. } = taken;
    say(match taken.files.len() {
        0 => format!("Nothing is new in {branch}."),
        files => format!(
            "Took {} from {branch} into {to}, uncommitted.",
            count(files)
        ),
    })?;
    taken.notes.iter().cloned().try_for_each(say)
}

/// Say what was put back.
fn told_back(taken: &Taken, say: Say<'_>) -> Result<(), Fail> {
    let Taken { branch, to, .. } = taken;
    say(format!(
        "Put back {} in {to} that came from {branch}. They can be taken again.",
        count(taken.files.len())
    ))?;
    taken.notes.iter().cloned().try_for_each(say)
}

/// Name what is new and stays in the fork.
fn left_out(files: &[String]) -> Option<String> {
    (!files.is_empty()).then(|| {
        format!(
            "Not taken, because submodules and files that configure Servo are yours to change: {}.",
            files.join(", ")
        )
    })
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
