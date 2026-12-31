//! Every session of the other machine, for the terminal's list of them, `/usage`, and `/storage`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream;
use servo_agent_core::connection::{Client, RemoteSession};
use servo_agent_sdk::protocol::connection::{ClientKind, Hello, OnLost};
use servo_agent_sdk::protocol::rpc::{
    ArchiveSession, DeleteSession, ExportSession, KeepSession, LastEvent, LastEventKind,
    ListSessions, OpenSession, ReadDeletion, ReadEvents, ReadStorage, ReadUsage, RenameSession,
    RunState, RunningRow, SearchSessions, SeeSession, SessionRow, Shown, StartSession, StopSession,
    WatchSessions, Which,
};
use servo_agent_sdk::{
    AttentionKind, Deleted, Deletion, Ended, Error, ExportRequest, FoundSession, HistoryPage,
    Input, Listing, NewSession, Preview, Result, RunningSession, RunningState, SearchItem,
    SearchStream, SessionControl as _, SessionDriver as _, SessionId, SessionLibrary, SessionQuery,
    SessionRef as _, StorageAdmin, StorageReport, StoredList, TrimReport, TrimRequest, UsageNews,
    UsageQuery, UsageStream,
};

use super::PAGE;
use super::link::Came;
use super::opening::Far;
use crate::version::VERSION as SERVO_VERSION;

fn ended(event: LastEvent) -> Ended {
    let kind = match event.kind {
        LastEventKind::Error => AttentionKind::Error,
        LastEventKind::NeedsYou => AttentionKind::NeedsYou,
        _ => AttentionKind::Finished,
    };
    Ended::new(event.at, kind, event.line)
}

fn runs(row: RunningRow) -> RunningSession {
    let now = row.running;
    let state = match now.state {
        RunState::NeedsYou => RunningState::NeedsYou,
        RunState::Working => RunningState::Working,
        _ => RunningState::Idle,
    };
    RunningSession::new(row.id, row.cwd, state, now.since)
        .with_title(row.title)
        .with_line(now.line)
        .with_agents(now.agents)
        .with_surfaces(now.surfaces)
        .with_ended(row.ended.map(ended))
}

#[async_trait]
impl SessionLibrary for Far {
    /// The list asks this all the time, so with nothing but the list on screen it is also what
    /// connects again.
    async fn running(&self) -> Result<Vec<RunningSession>> {
        if self.is_cut_off() && self.folder().is_none() {
            self.connects_quietly().await?;
        }
        let running = self.link().call(&WatchSessions::default()).await?;
        Ok(running.sessions.into_iter().map(runs).collect())
    }

    async fn stored(&self) -> Result<StoredList> {
        let mut rows = self.rows(false).await?;
        rows.extend(self.rows(true).await?);
        // The two are apart there, and one list here.
        rows.sort_by(|one, other| other.meta.updated_at.cmp(&one.meta.updated_at));
        let (mut entries, mut seen) = (Vec::new(), StoredList::default());
        let mut roots = BTreeMap::new();
        for row in rows {
            let id = row.meta.id.clone();
            if let Some(event) = row.ended {
                seen.ended.push((id.clone(), ended(event)));
            }
            if row.archived {
                seen.archived.push(id.clone());
            }
            if row.kept {
                seen.kept.push(id.clone());
            }
            if let Some(root) = row.root {
                roots.insert(id, root);
            }
            entries.push(row.meta);
        }
        seen.listing = Listing::default().with_entries(entries);
        Ok(seen.with_roots(Some(roots)))
    }

    async fn mark_seen(&self, id: &SessionId) -> Result<()> {
        let seen = SeeSession::new(id.clone());
        self.link().call(&seen).await.map(drop)
    }

    async fn rename(&self, id: &SessionId, name: &str) -> Result<String> {
        let rename = RenameSession::new(id.clone(), name);
        Ok(self.link().call(&rename).await?.title)
    }

    async fn archive(&self, id: &SessionId, archived: bool) -> Result<bool> {
        let archive = ArchiveSession::new(id.clone(), archived);
        self.link().call(&archive).await.map(|_| true)
    }

    /// The file is on the other machine, where no path of this one says anything.
    async fn export(&self, id: &SessionId, request: ExportRequest) -> Result<PathBuf> {
        // A name is that of a file beside what the session on screen works on.
        let folder = self.folder();
        let file = request
            .file
            .map(|file| folder.unwrap_or_default().join(file));
        let export = ExportSession::new(id.clone(), request.format)
            .with_thinking(request.thinking)
            .with_out(file);
        Ok(self.link().call(&export).await?.path)
    }

    async fn deletion(&self, id: &SessionId) -> Result<Deletion> {
        self.link().call(&ReadDeletion::new(id.clone())).await
    }

    async fn delete(&self, deletion: &Deletion) -> Result<Deleted> {
        let delete = DeleteSession::new(deletion.clone());
        self.link().call(&delete).await
    }

    async fn stop(&self, id: &SessionId) -> Result<()> {
        self.link()
            .call(&StopSession::new(id.clone()))
            .await
            .map(drop)
    }

    async fn preview(&self, id: &SessionId) -> Result<Preview> {
        // Opening one that does not run would start it.
        let running = self.running().await?;
        if running.iter().any(|session| session.id == *id) {
            let session = self.look_at(Which::Id(id.clone())).await?;
            return Ok(Preview::Running(session));
        }
        let page = self.link().call(&ReadEvents::new(id.clone())).await?;
        Ok(Preview::Stored(page))
    }

    async fn send(&self, id: &SessionId, input: Input) -> Result<()> {
        let session = self.look_at(Which::Id(id.clone())).await?;
        let sent = session.send(input).await;
        let _ = session.leave().await;
        sent.map(drop)
    }

    async fn search(&self, query: SessionQuery) -> Result<SearchStream> {
        let search = SearchSessions::new(query.text)
            .with_project(query.project)
            .with_since(query.since)
            .with_limit(Some(query.limit));
        let found = self.link().call(&search).await?;
        let sessions = found.sessions.into_iter().map(|found| {
            let archived = found.session.archived;
            let session = FoundSession::new(found.session.meta, found.matches, found.more);
            Ok(SearchItem::Found(session.with_archived(archived)))
        });
        let unread = found.skipped.into_iter();
        let unread = unread.map(|skipped| Ok(SearchItem::Unread(skipped)));
        let items: Vec<_> = sessions.chain(unread).collect();
        Ok(Box::pin(stream::iter(items)))
    }

    async fn usage(&self, query: UsageQuery) -> Result<UsageStream> {
        let report = self.link().call(&ReadUsage::new(query.project)).await?;
        let last = async { Ok(UsageNews::Report(report)) };
        Ok(Box::pin(stream::once(last)))
    }

    async fn around(&self, id: &SessionId, seq: u64) -> Result<HistoryPage> {
        let around = ReadEvents::new(id.clone()).with_around(Some(seq));
        self.link().call(&around).await
    }

    async fn start(&self, new: NewSession, task: &str) -> Result<SessionId> {
        if new.only_command.is_some() {
            // A Servo there that does not know of this would leave the limit out.
            let why = "a session with one command starts only on its own machine";
            return Err(Error::Invalid(why.to_owned()));
        }
        let start = StartSession::new(new.cwd.unwrap_or_default())
            .with_worktree(new.worktree)
            .with_purpose(new.purpose)
            .with_read_only(new.read_only);
        let mut session = self.look_at(Which::New(start)).await?;
        // It may get a worktree of its own, and then goes on there as another.
        if let Some(moved) = session.place().await?.moved {
            session = self.look_at(Which::Id(moved.session_id)).await?;
        }
        let sent = session.send(Input::new(task)).await;
        let id = session.id();
        let _ = session.leave().await;
        sent.map(|_| id)
    }
}

#[async_trait]
impl StorageAdmin for Far {
    async fn storage(&self) -> Result<StorageReport> {
        self.link().call(&ReadStorage::default()).await
    }

    async fn trim(&self, request: TrimRequest) -> Result<TrimReport> {
        self.link().call(&request).await
    }

    async fn keep(&self, session: &SessionId, kept: bool) -> Result<bool> {
        let keep = KeepSession::new(session.clone(), kept);
        self.link().call(&keep).await.map(|_| true)
    }
}

impl Far {
    /// Every session there that is `archived`, or that is not.
    async fn rows(&self, archived: bool) -> Result<Vec<SessionRow>> {
        let mut rows: Vec<SessionRow> = Vec::new();
        loop {
            let asked = ListSessions::default()
                .with_archived(archived)
                .with_after(rows.last().map(|row| row.meta.id.clone()))
                .with_limit(Some(PAGE));
            let page = self.link().call(&asked).await?;
            let is_last = !page.more || page.sessions.is_empty();
            rows.extend(page.sessions);
            if is_last {
                return Ok(rows);
            }
        }
    }

    /// `which` with nobody said to be there. It is not among the sessions that are open in this
    /// terminal, so it can still be opened.
    async fn look_at(&self, which: Which) -> Result<Arc<RemoteSession>> {
        let asked = OpenSession::new(which)
            .with_shown(Shown::Preview)
            .with_on_lost(Some(OnLost::Detach))
            .with_answers(self.answers());
        match self.link().open(&asked).await? {
            Came::Opened { stream, .. } => {
                let hello = Hello::new(ClientKind::Preview, SERVO_VERSION);
                RemoteSession::join(Client::over(stream, hello).await?).await
            }
            Came::Needs(need) => Err(self.refused(&need, &asked.which)),
        }
    }
}

#[cfg(test)]
mod tests;
