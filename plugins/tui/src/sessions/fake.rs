//! A library of sessions that a test has written down.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_sdk::{
    AttentionKind, CreateOpts, Deleted, Deletion, EndReason, Ended, Error, Event, ExportFormat,
    ExportRequest, ForkOpts, Forked, FoundKind, FoundLine, FoundSession, HistoryPage, Input,
    ListFilter, Listing, NewSession, Opened, Preview, Result, ResumeOpts, RunningSession,
    RunningState, SearchItem, SearchStream, SessionHandle, SessionId, SessionLibrary, SessionMeta,
    SessionQuery, SessionStatus, Sessions, Skipped, StorageAdmin, StorageReport, StoredList,
    TrimReport, TrimRequest, UsageNews, UsageQuery, UsageStream,
};

use crate::agents::fake::FakeTree;

/// What there is, and what was asked of it, in order.
#[derive(Default)]
pub(crate) struct FakeLibrary {
    pub(crate) running: Mutex<Vec<RunningSession>>,
    pub(crate) stored: Mutex<Vec<SessionMeta>>,
    pub(crate) ended: Mutex<Vec<(SessionId, Ended)>>,
    pub(crate) unread: Mutex<usize>,
    pub(crate) archived: Mutex<Vec<SessionId>>,
    pub(crate) kept: Mutex<Vec<SessionId>>,
    /// The project of each, when they are on another machine.
    pub(crate) roots: Mutex<Option<BTreeMap<SessionId, PathBuf>>>,
    /// What is said to go with a session, and what is left of it once it is deleted.
    pub(crate) goes: Mutex<Option<Deletion>>,
    pub(crate) left: Mutex<Vec<String>>,
    /// The worktrees a hook keeps.
    pub(crate) hooked: Mutex<Vec<servo_agent_sdk::Kept>>,
    /// The ones that run and can be looked at, and the logs of the ones that do not.
    pub(crate) trees: Mutex<HashMap<SessionId, Arc<FakeTree>>>,
    pub(crate) logs: Mutex<HashMap<SessionId, Vec<Event>>>,
    /// What each search finds in turn, and the log around it.
    pub(crate) finds: Mutex<Vec<FoundSession>>,
    /// What is said while the use of sessions is added up. Nothing follows the last.
    pub(crate) used: Mutex<Vec<UsageNews>>,
    pub(crate) did: Mutex<Vec<String>>,
    /// Why the next thing that is asked for is refused, when it is.
    pub(crate) refusal: Mutex<Option<String>>,
}

impl FakeLibrary {
    pub(crate) fn of(
        running: impl IntoIterator<Item = RunningSession>,
        stored: impl IntoIterator<Item = SessionMeta>,
    ) -> Arc<Self> {
        Arc::new(Self {
            running: Mutex::new(running.into_iter().collect()),
            stored: Mutex::new(stored.into_iter().collect()),
            ..Self::default()
        })
    }

    pub(crate) fn refuses(&self, why: &str) {
        *self.refusal.lock().expect("not poisoned") = Some(why.to_owned());
    }

    /// What it was asked to do, reading aside.
    pub(crate) fn did(&self) -> Vec<String> {
        self.did.lock().expect("not poisoned").clone()
    }

    fn does(&self, what: String) -> Result<()> {
        if let Some(why) = self.refusal.lock().expect("not poisoned").take() {
            return Err(Error::Invalid(why));
        }
        self.did.lock().expect("not poisoned").push(what);
        Ok(())
    }
}

#[async_trait]
impl SessionLibrary for FakeLibrary {
    async fn running(&self) -> Result<Vec<RunningSession>> {
        Ok(self.running.lock().expect("not poisoned").clone())
    }

    async fn stored(&self) -> Result<StoredList> {
        self.did
            .lock()
            .expect("not poisoned")
            .push("read".to_owned());
        let mut listing = Listing::default();
        listing.entries = self.stored.lock().expect("not poisoned").clone();
        for _ in 0..*self.unread.lock().expect("not poisoned") {
            listing.unread.push(Skipped::new(
                "01BAD".to_owned().into(),
                "a log could not be read",
            ));
        }
        let ended = self.ended.lock().expect("not poisoned").clone();
        let archived = self.archived.lock().expect("not poisoned").clone();
        let kept = self.kept.lock().expect("not poisoned").clone();
        Ok(StoredList::new(listing)
            .with_ended(ended)
            .with_archived(archived)
            .with_kept(kept)
            .with_roots(self.roots.lock().expect("not poisoned").clone()))
    }

    async fn mark_seen(&self, id: &SessionId) -> Result<()> {
        self.does(format!("saw {id}"))?;
        let mut ended = self.ended.lock().expect("not poisoned");
        ended.retain(|(of, _)| of != id);
        Ok(())
    }

    async fn rename(&self, id: &SessionId, name: &str) -> Result<String> {
        self.does(format!("called {id} {name}"))?;
        let mut stored = self.stored.lock().expect("not poisoned");
        for meta in stored.iter_mut().filter(|meta| meta.id == *id) {
            meta.title = Some(name.to_owned());
        }
        Ok(name.to_owned())
    }

    async fn archive(&self, id: &SessionId, archived: bool) -> Result<bool> {
        self.does(format!("archived {id} {archived}"))?;
        Ok(marked(&self.archived, id, archived))
    }

    async fn export(&self, id: &SessionId, request: ExportRequest) -> Result<PathBuf> {
        let kind = match request.format {
            ExportFormat::Json => "log",
            _ => "page",
        };
        let thinking = if request.thinking { " thinking" } else { "" };
        self.does(format!("exported {id} {kind}{thinking}"))?;
        let file = request.file.unwrap_or_else(|| "a-title.md".into());
        Ok(PathBuf::from("/exports").join(file))
    }

    async fn deletion(&self, id: &SessionId) -> Result<Deletion> {
        self.does(format!("looked what goes with {id}"))?;
        let goes = self.goes.lock().expect("not poisoned").clone();
        Ok(goes.unwrap_or_else(|| Deletion::new(id.clone(), "2026-12-26T09:00:00.000Z")))
    }

    async fn delete(&self, deletion: &Deletion) -> Result<Deleted> {
        self.does(format!("deleted {}", deletion.id))?;
        let mut stored = self.stored.lock().expect("not poisoned");
        stored.retain(|meta| meta.id != deletion.id);
        let left = self.left.lock().expect("not poisoned").clone();
        let kept = self.hooked.lock().expect("not poisoned").clone();
        Ok(Deleted::new(left).with_kept(kept))
    }

    async fn stop(&self, id: &SessionId) -> Result<()> {
        self.does(format!("stopped {id}"))?;
        let mut running = self.running.lock().expect("not poisoned");
        running.retain(|session| session.id != *id);
        Ok(())
    }

    async fn start(&self, new: NewSession, task: &str) -> Result<SessionId> {
        let cwd = new.cwd.unwrap_or_default();
        self.does(format!("started in {}: {task}", cwd.display()))?;
        let mut running = self.running.lock().expect("not poisoned");
        let id = SessionId::new(format!("fresh-{}", running.len()));
        let since = "2026-12-26T12:00:00.000Z";
        running.push(runs(
            id.as_str(),
            task,
            cwd.to_str().expect("a name"),
            RunningState::Working,
            since,
            "",
        ));
        Ok(id)
    }

    async fn preview(&self, id: &SessionId) -> Result<Preview> {
        if let Some(tree) = self.trees.lock().expect("not poisoned").get(id) {
            return Ok(Preview::Running(Arc::clone(tree) as Arc<_>));
        }
        match self.logs.lock().expect("not poisoned").get(id) {
            Some(log) => Ok(Preview::Stored(HistoryPage::new(log.clone(), true))),
            None => Err(Error::Invalid("the session did not answer".to_owned())),
        }
    }

    async fn search(&self, query: SessionQuery) -> Result<SearchStream> {
        let only = if query.project.is_some() { " here" } else { "" };
        self.does(format!("searched {}{only}", query.text))?;
        let found = self.finds.lock().expect("not poisoned").clone();
        let items = found.into_iter().map(|found| Ok(SearchItem::Found(found)));
        Ok(Box::pin(futures::stream::iter(items)))
    }

    async fn usage(&self, query: UsageQuery) -> Result<UsageStream> {
        let what = query.project.map_or_else(
            || "everything".to_owned(),
            |project| project.display().to_string(),
        );
        self.does(format!("added up {what}"))?;
        let news = self.used.lock().expect("not poisoned").clone();
        // What is not there yet is waited for.
        let news = futures::stream::iter(news.into_iter().map(Ok::<_, Error>));
        Ok(Box::pin(futures::StreamExt::chain(
            news,
            futures::stream::pending(),
        )))
    }

    async fn around(&self, id: &SessionId, seq: u64) -> Result<HistoryPage> {
        self.does(format!("looked at {id} {seq}"))?;
        match self.logs.lock().expect("not poisoned").get(id) {
            Some(log) => Ok(HistoryPage::new(log.clone(), true)),
            None => Err(Error::Invalid("the session is gone".to_owned())),
        }
    }

    async fn send(&self, id: &SessionId, input: Input) -> Result<()> {
        self.does(format!("sent {id} {}", input.text))
    }
}

/// Put `id` among `marked`, or take it out. Whether that changed anything.
fn marked(marked: &Mutex<Vec<SessionId>>, id: &SessionId, is: bool) -> bool {
    let mut marked = marked.lock().expect("not poisoned");
    let was = marked.contains(id);
    marked.retain(|other| other != id);
    marked.extend(is.then(|| id.clone()));
    was != is
}

#[async_trait]
impl StorageAdmin for FakeLibrary {
    async fn storage(&self) -> Result<StorageReport> {
        Err(Error::Invalid("nothing is measured here".to_owned()))
    }

    async fn trim(&self, _: TrimRequest) -> Result<TrimReport> {
        Err(Error::Invalid("nothing is trimmed here".to_owned()))
    }

    async fn keep(&self, id: &SessionId, kept: bool) -> Result<bool> {
        self.does(format!("kept {id} {kept}"))?;
        Ok(marked(&self.kept, id, kept))
    }
}

/// It opens nothing.
#[async_trait]
impl Sessions for FakeLibrary {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        Err(Error::Invalid("nothing is opened here".to_owned()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        Err(Error::Invalid("nothing is opened here".to_owned()))
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        let mut listing = Listing::default();
        listing.entries = self.stored.lock().expect("not poisoned").clone();
        Ok(listing)
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        Err(Error::Invalid("nothing is opened here".to_owned()))
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }
}

/// A session that runs in `cwd` since `since`.
pub(crate) fn runs(
    id: &str,
    title: &str,
    cwd: &str,
    state: RunningState,
    since: &str,
    line: &str,
) -> RunningSession {
    RunningSession::new(SessionId::new(id), cwd, state, since)
        .with_title(Some(title.to_owned()))
        .with_line((!line.is_empty()).then(|| line.to_owned()))
}

/// A stored session of `cwd` that was last used at `used`.
pub(crate) fn saved(id: &str, title: &str, cwd: &str, used: &str) -> SessionMeta {
    SessionMeta::new(
        SessionId::new(id),
        cwd.to_owned(),
        Some(title.to_owned()),
        used.to_owned(),
        used.to_owned(),
        "a/model".to_owned(),
        "a".to_owned(),
        "test".to_owned(),
        None,
        0,
        None,
        SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

pub(crate) fn finished(at: &str, line: &str) -> Ended {
    Ended::new(at, AttentionKind::Finished, line)
}

pub(crate) fn failed(at: &str, line: &str) -> Ended {
    Ended::new(at, AttentionKind::Error, line)
}

/// That `text` was found in `meta`, as its event `seq`, with `more` lines besides.
pub(crate) fn found(
    meta: SessionMeta,
    seq: u64,
    kind: FoundKind,
    text: &str,
    more: usize,
) -> FoundSession {
    let line = FoundLine::new(meta.id.clone(), seq, meta.updated_at.clone(), kind, text);
    FoundSession::new(meta, vec![line], more)
}
