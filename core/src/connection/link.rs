//! What the host says to one client, from wherever in the host it is said.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::value::RawValue;
use servo_agent_plugin_sdk::protocol::connection::{
    ActOnPage, Call, DetailText, FindInPage, FoundRows, PreviewAnswer, ReadDetail, Tell,
};
use servo_agent_plugin_sdk::{
    BrowserSheets, Error, Page, PageAct, PageContent, PageDetail, PagePreview, Result, RpcError,
    SessionId, Sheet,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::wire::{Lane, Outbound, encode_call, encode_tell};

type Answered = std::result::Result<Box<RawValue>, RpcError>;

/// One client, as a slash command it started reaches it.
///
/// It outlives the connection: a command goes on when its client leaves, and is then
/// told that nobody answered.
pub(super) struct Link {
    out: Outbound,
    session: SessionId,
    next: AtomicU64,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    /// Set once the client has left: nothing more is asked of it.
    left: bool,
    /// Calls the client has not answered.
    asked: HashMap<u64, oneshot::Sender<Answered>>,
    /// Pages the client is showing, for the details behind their rows.
    pages: HashMap<u64, Shown>,
    /// The work behind each aside the client is showing.
    asides: HashMap<u64, AbortHandle>,
}

/// A page the client is showing.
struct Shown {
    page: Page,
    /// Where the command hears what is done on it, if it goes on while the page is up.
    acts: Option<mpsc::UnboundedSender<Act>>,
    /// What says what a text comes to that is typed in answer to a question on it.
    preview: Option<PagePreview>,
}

/// Something the person did on a page. Dropping it tells the client that the command is
/// done with it.
pub(super) struct Act {
    pub(super) act: PageAct,
    _done: oneshot::Sender<()>,
}

/// What is behind a row.
enum Behind {
    Text(PageDetail),
    Sheet(BrowserSheets, Sheet),
}

/// Why the client gave no answer.
pub(super) enum Unanswered {
    /// It left, or never could be asked.
    Left,
    /// It said why it would not.
    Refused(Error),
}

impl Link {
    pub(super) fn new(out: Outbound, session: SessionId) -> Self {
        Self {
            out,
            session,
            next: AtomicU64::new(1),
            open: Mutex::default(),
        }
    }

    pub(super) fn session(&self) -> SessionId {
        self.session.clone()
    }

    /// A number nothing else on this connection has.
    pub(super) fn number(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Tell the client something. What cannot be written is not told.
    pub(super) fn tell(&self, told: &impl Tell) {
        if let Ok(message) = encode_tell(told) {
            self.out.push(Lane::Ordered, message);
        }
    }

    /// Ask the client, and wait for as long as the person takes.
    pub(super) async fn ask<C: Call>(&self, call: &C) -> std::result::Result<C::Reply, Unanswered> {
        let id = self.number();
        let message = encode_call(id, call).map_err(|error| {
            Unanswered::Refused(Error::Other(format!(
                "{} could not be written: {error}",
                C::METHOD
            )))
        })?;
        let (answer, answered) = oneshot::channel();
        {
            let mut open = self.open();
            if open.left {
                return Err(Unanswered::Left);
            }
            open.asked.insert(id, answer);
        }
        self.out.push(Lane::Ordered, message);
        match answered.await {
            Ok(Ok(reply)) => serde_json::from_str(reply.get()).map_err(|error| {
                Unanswered::Refused(Error::Decode(format!(
                    "the answer to {} could not be read: {error}",
                    C::METHOD
                )))
            }),
            Ok(Err(refused)) => Err(Unanswered::Refused(refused.into())),
            Err(_) => Err(Unanswered::Left),
        }
    }

    /// The client's answer to call `id`. One nobody waits for is dropped.
    pub(super) fn answered(&self, id: u64, answer: Answered) {
        let waiting = self.open().asked.remove(&id);
        if let Some(waiting) = waiting {
            let _ = waiting.send(answer);
        }
    }

    /// Keep `page` for as long as the client shows it. What is done on it goes to `acts`.
    pub(super) fn show(&self, page_id: u64, page: Page, acts: Option<mpsc::UnboundedSender<Act>>) {
        let shown = Shown {
            page,
            acts,
            preview: None,
        };
        self.open().pages.insert(page_id, shown);
    }

    /// Have `page` in place of what the page is. Says whether the client still shows it.
    pub(super) fn change(&self, page_id: u64, page: Page) -> bool {
        let mut open = self.open();
        let Some(shown) = open.pages.get_mut(&page_id) else {
            return false;
        };
        shown.page = page;
        true
    }

    /// Have `preview` answer for what is typed on the page.
    pub(super) fn previews(&self, page_id: u64, preview: Option<PagePreview>) {
        if let Some(shown) = self.open().pages.get_mut(&page_id) {
            shown.preview = preview;
        }
    }

    /// Give the command what the person did on a page, and wait until it has done it.
    pub(super) async fn act(&self, asked: ActOnPage) -> Result<()> {
        let (done, until) = oneshot::channel();
        let act = Act {
            act: asked.act,
            _done: done,
        };
        let sent = {
            let open = self.open();
            let shown = open.pages.get(&asked.page_id);
            let acts = shown.and_then(|shown| shown.acts.as_ref());
            acts.is_some_and(|acts| acts.send(act).is_ok())
        };
        if !sent {
            return Err(Error::Invalid(format!(
                "page {} takes no action",
                asked.page_id
            )));
        }
        // It is only ever dropped, which is what says that the act is done.
        let _ = until.await;
        Ok(())
    }

    /// What a text comes to that is typed in answer to a question on a page.
    pub(super) fn preview(&self, asked: &PreviewAnswer) -> Result<DetailText> {
        let preview = {
            let open = self.open();
            let shown = open.pages.get(&asked.page_id);
            shown.and_then(|shown| shown.preview.clone())
        };
        let preview = preview.ok_or_else(|| {
            Error::Invalid(format!("page {} asks for no such text", asked.page_id))
        })?;
        Ok(DetailText::parts(preview.read(&asked.text)))
    }

    /// Forget a page. Says whether the client still showed it.
    pub(super) fn hide(&self, page_id: u64) -> bool {
        let shown = self.open().pages.remove(&page_id);
        shown.is_some()
    }

    /// What opening a row of a page the client is showing says.
    pub(super) fn detail(&self, asked: ReadDetail) -> Result<DetailText> {
        let detail = {
            let open = self.open();
            let shown = open
                .pages
                .get(&asked.page_id)
                .ok_or_else(|| Error::Invalid(format!("page {} is not open", asked.page_id)))?;
            let nothing = || Error::Invalid(format!("row {} has nothing behind it", asked.row));
            match &shown.page.content {
                PageContent::Table { rows, .. } => Behind::Text(
                    rows.get(asked.row)
                        .and_then(|row| row.detail.clone())
                        .ok_or_else(nothing)?,
                ),
                PageContent::Browser { browser, sheets } => {
                    let sheet = asked.sheet.unwrap_or_default();
                    browser
                        .rows
                        .get(asked.row)
                        .filter(|row| row.sheets.contains(&sheet))
                        .ok_or_else(nothing)?;
                    Behind::Sheet(sheets.clone(), sheet)
                }
                _ => return Err(Error::Invalid("a page of text has no rows".to_owned())),
            }
        };
        // Made after the lock is let go: a detail can take as long as reading a file.
        Ok(match detail {
            Behind::Text(detail) => DetailText::new(detail.text()),
            Behind::Sheet(sheets, sheet) => DetailText::parts(sheets.read(asked.row, sheet)),
        })
    }

    /// The rows of a page the client is showing that say something.
    pub(super) fn find(&self, asked: &FindInPage) -> Result<FoundRows> {
        let sheets = match self
            .open()
            .pages
            .get(&asked.page_id)
            .map(|shown| &shown.page.content)
        {
            Some(PageContent::Browser { sheets, .. }) => sheets.clone(),
            Some(_) => return Err(Error::Invalid("this page cannot be searched".to_owned())),
            None => {
                return Err(Error::Invalid(format!(
                    "page {} is not open",
                    asked.page_id
                )));
            }
        };
        Ok(FoundRows::new(sheets.find(&asked.text)))
    }

    /// Remember the work behind an aside, so closing it stops the work.
    pub(super) fn float(&self, aside_id: u64, work: AbortHandle) {
        let mut open = self.open();
        if open.left {
            work.abort();
        } else {
            open.asides.insert(aside_id, work);
        }
    }

    /// Stop the work behind an aside. One that is done, or closed, is no error.
    pub(super) fn sink(&self, aside_id: u64) {
        let work = self.open().asides.remove(&aside_id);
        if let Some(work) = work {
            work.abort();
        }
    }

    /// The client has left: whatever waits for its answer is let go, and what only it
    /// would have seen stops.
    pub(super) fn close(&self) {
        let open = {
            let mut open = self.open();
            std::mem::replace(
                &mut *open,
                Open {
                    left: true,
                    ..Open::default()
                },
            )
        };
        for work in open.asides.into_values() {
            work.abort();
        }
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
