//! What an app does with stored sessions beside opening them: search, names, marks, deletion,
//! exports, and forks. Most of it is what the terminal asks of a [`SessionLibrary`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures::StreamExt as _;
use servo_agent_core::host::Teller;
use servo_agent_core::{SessionStore, storage};
use servo_agent_plugin_sdk::protocol::rpc::{
    ArchiveSession, DeleteSession, ExportSession, ForkAnswer, ForkSession, ForkTaken, FoundRow,
    FoundSessions, KeepSession, NewFork, PinSession, ReadDeletion, ReadEvents, ReadForkChanges,
    ReadForkFile, RenameSession, SearchSessions, SeeSession, SessionExported, SessionMarked,
    SessionRenamed, StartFromPull, TakeFork, TellOwner, UntakeFork,
};
use servo_agent_plugin_sdk::{
    Deleted, Deletion, EmptyResult, Error, ErrorCode, ExportRequest, FileDiff, ForkChanges,
    ForkOpts, ForkedFiles, FoundSession, HistoryPage, RpcError, SearchItem, SessionId,
    SessionLibrary as _, SessionQuery, Taken,
};
use tokio::sync::oneshot;

use super::workspaces::{Result, beside};
use super::{App, failure, listing, refusal};
use crate::forks::Asked;
use crate::forks::take::{self, Fork};
use crate::storage as stored;

/// The search that runs, which the next one ends.
#[derive(Default)]
pub(super) struct Searching(Mutex<Option<oneshot::Sender<()>>>);

impl Searching {
    /// End the one before, and give back what says that this one is to end.
    pub(super) fn next(&self) -> oneshot::Receiver<()> {
        let (end, ended) = oneshot::channel();
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Dropped, the one before is told of it.
        *running = Some(end);
        ended
    }

    pub(super) fn end(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub(super) async fn search(app: Arc<App>, asked: SearchSessions) -> Result<FoundSessions> {
    let mut ended = app.searching.next();
    let mut query = SessionQuery::new(asked.text)
        .with_project(asked.project)
        .with_since(asked.since);
    if let Some(limit) = asked.limit {
        query = query.with_limit(limit);
    }
    let mut stream = app.library.search(query).await.map_err(refusal)?;
    let (mut found, mut skipped) = (Vec::new(), Vec::new());
    let cut = loop {
        tokio::select! {
            biased;
            _ = &mut ended => break true,
            item = stream.next() => match item {
                Some(Ok(SearchItem::Found(session))) => found.push(session),
                Some(Ok(SearchItem::Unread(session))) => skipped.push(session),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(refusal(error)),
                None => break false,
            },
        }
    };
    let home = app.home.clone();
    let rows = beside(move || rows(&home, found).map_err(refusal)).await?;
    Ok(FoundSessions::new(rows).with_skipped(skipped).with_cut(cut))
}

/// `found` as an app has it.
fn rows(home: &Path, found: Vec<FoundSession>) -> servo_agent_plugin_sdk::Result<Vec<FoundRow>> {
    let metas = found.iter().map(|found| found.meta.clone()).collect();
    let rows = listing::rows_of(home, &SessionStore::new(home), metas)?;
    let found = found.into_iter().zip(rows);
    Ok(found
        .map(|(found, row)| FoundRow::new(row, found.matches, found.more))
        .collect())
}

pub(super) async fn events(app: Arc<App>, asked: ReadEvents) -> Result<HistoryPage> {
    let read = match asked.around {
        Some(seq) => app.library.around(&asked.id, seq).await,
        None => app.library.newest(&asked.id).await,
    };
    read.map_err(refusal)
}

pub(super) async fn rename(app: Arc<App>, asked: RenameSession) -> Result<SessionRenamed> {
    let renamed = app.library.rename(&asked.id, &asked.name).await;
    renamed.map(SessionRenamed::new).map_err(refusal)
}

pub(super) async fn seen(app: Arc<App>, asked: SeeSession) -> Result<EmptyResult> {
    done(app.library.mark_seen(&asked.id).await)
}

pub(super) async fn tell(app: Arc<App>, asked: TellOwner) -> Result<EmptyResult> {
    beside(move || {
        // Held over the wait for the disk, so that two calls are done in turn.
        let mut teller = app.teller.lock().unwrap_or_else(PoisonError::into_inner);
        if !asked.on {
            *teller = None;
        } else if teller.is_none() {
            let begun = Teller::begin(&app.home);
            *teller = Some(begun.map_err(|error| {
                refusal(Error::Other(format!(
                    "the sessions could not be told that an app is there: {error}"
                )))
            })?);
        }
        Ok(EmptyResult::new())
    })
    .await
}

pub(super) async fn keep(app: Arc<App>, asked: KeepSession) -> Result<SessionMarked> {
    beside(move || {
        let store = SessionStore::new(&app.home);
        let kept = storage::keep(&store, &asked.id, asked.kept);
        marked(kept.map_err(stored::refused))
    })
    .await
}

pub(super) async fn pin(app: Arc<App>, asked: PinSession) -> Result<EmptyResult> {
    beside(move || {
        let store = SessionStore::new(&app.home);
        done(storage::pin(&store, &asked.id, asked.pinned).map_err(stored::refused))
    })
    .await
}

pub(super) async fn started_from(app: Arc<App>, asked: StartFromPull) -> Result<EmptyResult> {
    beside(move || {
        let store = SessionStore::new(&app.home);
        let said = storage::start_from(&store, &asked.id, &asked.branch);
        done(said.map_err(stored::refused))
    })
    .await
}

pub(super) async fn archive(app: Arc<App>, asked: ArchiveSession) -> Result<SessionMarked> {
    let archived = app.library.archive(&asked.id, asked.archived).await;
    marked(archived)
}

fn marked(changed: servo_agent_plugin_sdk::Result<bool>) -> Result<SessionMarked> {
    changed.map(SessionMarked::new).map_err(refusal)
}

fn done(done: servo_agent_plugin_sdk::Result<()>) -> Result<EmptyResult> {
    done.map(|()| EmptyResult::new()).map_err(refusal)
}

pub(super) async fn deletion(app: Arc<App>, asked: ReadDeletion) -> Result<Deletion> {
    app.library.deletion(&asked.id).await.map_err(refusal)
}

pub(super) async fn delete(app: Arc<App>, asked: DeleteSession) -> Result<Deleted> {
    let agreed = asked.agreed;
    let mut now = app.library.deletion(&agreed.id).await.map_err(refusal)?;
    // As for the deletion itself, which looks again: what a cache takes is nothing to ask of.
    now.bytes = agreed.bytes;
    if now != agreed {
        return Err(RpcError::of(
            ErrorCode::Changed,
            format!("session {} has changed since you were asked", agreed.id),
            "ask again with sessions.deletion",
        ));
    }
    app.library.delete(&agreed).await.map_err(refusal)
}

pub(super) async fn export(app: Arc<App>, asked: ExportSession) -> Result<SessionExported> {
    // One that is not absolute is in the exports, which the library knows.
    if let Some(out) = asked.out.as_ref().filter(|out| out.is_absolute())
        && out.symlink_metadata().is_ok()
    {
        return Err(RpcError::of(
            ErrorCode::Exists,
            format!("{} exists already", out.display()),
            "name a file that is not there yet",
        ));
    }
    let request = ExportRequest::new()
        .with_format(asked.format)
        .with_thinking(asked.thinking)
        .with_file(asked.out);
    let path = app.library.export(&asked.id, request).await;
    let path = path.map_err(refusal)?;
    let bytes = tokio::fs::metadata(&path)
        .await
        .map_or(0, |written| written.len());
    Ok(SessionExported::new(path, bytes))
}

pub(super) async fn fork(app: Arc<App>, asked: ForkSession) -> Result<ForkAnswer> {
    beside(move || {
        let store = SessionStore::new(&app.home);
        let mut opts = ForkOpts::new(asked.id.to_string()).with_files(asked.files);
        opts.turn = asked.turn;
        opts.here = asked.here;
        let fork = Asked::of(&store, &asked.id, &opts, app.projects.given());
        let start = fork.start().map_err(|fail| failure(&fail))?;
        if start.is_choice() {
            return Ok(ForkAnswer::Choose(start));
        }
        let made = fork.fork().map_err(|fail| failure(&fail))?;
        let (worktree, branch, files) = made
            .from
            .workspace
            .map_or((None, None, ForkedFiles::Here), |place| {
                (place.worktree, place.branch, place.files)
            });
        Ok(ForkAnswer::Made(
            NewFork::new(made.id, made.from.turn, files)
                .with_worktree(worktree.map(PathBuf::from))
                .with_branch(branch)
                .with_notes(made.notes),
        ))
    })
    .await
}

impl App {
    /// What is new in the fork `id`, and that as the app saw it, if it says that it did.
    fn fork_changes(&self, id: &SessionId, seen: Option<&str>) -> Result<ForkChanges> {
        let store = SessionStore::new(&self.home);
        let changes = Fork::stored(&store, id, self.projects.given())
            .and_then(|fork| fork.changes())
            .map_err(|fail| failure(&fail))?;
        match seen.is_none_or(|seen| seen == changes.seen) {
            true => Ok(changes),
            false => Err(RpcError::of(
                ErrorCode::Changed,
                "the files of the fork changed after they were shown",
                "ask again with sessions.fork_changes",
            )),
        }
    }
}

pub(super) async fn fork_changes(app: Arc<App>, asked: ReadForkChanges) -> Result<ForkChanges> {
    beside(move || app.fork_changes(&asked.id, None)).await
}

pub(super) async fn fork_file(app: Arc<App>, asked: ReadForkFile) -> Result<FileDiff> {
    beside(move || {
        let changes = app.fork_changes(&asked.id, Some(&asked.seen))?;
        let file = changes.files.iter().find(|file| file.path == asked.path);
        let file = file.ok_or_else(|| {
            RpcError::of(
                ErrorCode::NotFound,
                format!("{} is not among the changes of the fork", asked.path),
                "name one of the files of sessions.fork_changes",
            )
        })?;
        let store = SessionStore::new(&app.home);
        Fork::stored(&store, &asked.id, app.projects.given())
            .and_then(|fork| fork.file(file))
            .map_err(|fail| failure(&fail))
    })
    .await
}

pub(super) async fn take(app: Arc<App>, asked: TakeFork) -> Result<ForkTaken> {
    let (looking, id, seen) = (Arc::clone(&app), asked.id.clone(), asked.seen.clone());
    beside(move || looking.fork_changes(&id, Some(&seen))).await?;
    // It looks again itself, once no turn can change the files.
    let taken = take::with(app.projects.given(), &asked.id, None, move |fork, log| {
        fork.take(log, Some(&asked.seen))
    });
    taken.await.map(told).map_err(refusal)
}

pub(super) async fn untake(app: Arc<App>, asked: UntakeFork) -> Result<ForkTaken> {
    let back = take::with(app.projects.given(), &asked.id, None, |fork, log| {
        fork.untake(log)
    });
    back.await.map(told).map_err(refusal)
}

fn told(taken: Taken) -> ForkTaken {
    ForkTaken::new(taken.branch, taken.to, taken.files).with_notes(taken.notes)
}
