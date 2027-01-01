//! The one session that a preview shows, as the surface's loop holds it: read once, and then
//! followed for as long as it is shown.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use servo_agent_plugin_sdk::{
    Completions, EventStream, HistoryPage, Machine, Moment, Result, SessionHandle, SessionId,
    SessionLibrary, StreamItem,
};
use tokio::task::JoinSet;

use super::Place;
use super::preview::Preview;
use crate::app::App;
use crate::files::Asking;
use crate::history::History;

/// How long after a session is gone it is read again, which is when its process has ended.
const GONE: Duration = Duration::from_secs(1);

/// How long after one could not be read it is tried again.
const FAILED: Duration = Duration::from_secs(5);

/// A session as it was read.
pub(crate) enum Seen {
    Runs(Box<App>, Arc<dyn SessionHandle>, EventStream),
    Stored(Box<App>),
}

/// Something the loop waited for on the preview's behalf.
pub(crate) enum Look {
    Read(Result<Seen>),
    Item(Box<StreamItem>),
    /// It says nothing more.
    Gone,
    Older(u64, Option<HistoryPage>),
    Files(Completions),
    Numbers(Completions),
    Sessions(Completions),
}

/// What a preview is waiting for. Dropping it lets go of the session.
#[derive(Default)]
pub(super) struct Looking {
    of: Option<SessionId>,
    /// On a task of its own, because a long log takes a while to be laid out. It ends when
    /// this is dropped.
    reading: JoinSet<Result<Seen>>,
    /// How long until it is read, or read again.
    wait: Option<Duration>,
    running: Option<(Arc<dyn SessionHandle>, EventStream)>,
    older: Option<BoxFuture<'static, (u64, Option<HistoryPage>)>>,
    files: Asking,
    numbers: Asking,
    sessions: Asking,
}

impl Looking {
    /// Start what `preview` needs next. Says whether there is something new to draw.
    pub(super) fn follow(
        &mut self,
        preview: Option<&mut Preview>,
        library: &Arc<dyn SessionLibrary>,
    ) -> bool {
        let Some(preview) = preview else {
            *self = Self::default();
            return false;
        };
        // One that was left and is shown again at once is another preview of the same session.
        let forgotten = preview.is_unread() && self.reading.is_empty() && self.wait.is_none();
        if self.of.as_ref() != Some(&preview.id) || forgotten {
            *self = Self {
                of: Some(preview.id.clone()),
                wait: Some(Duration::ZERO),
                ..Self::default()
            };
        }
        if let Some(wait) = self.wait.take() {
            let (library, id) = (Arc::clone(library), preview.id.clone());
            let found = preview.found.clone();
            let machine = preview.machine().cloned();
            self.reading.abort_all();
            self.reading = JoinSet::new();
            self.reading.spawn(async move {
                tokio::time::sleep(wait).await;
                read(&*library, &id, found, machine).await
            });
        }
        let Some((session, _)) = &self.running else {
            return false;
        };
        let app = preview.app_mut();
        if self.older.is_none()
            && let Some((before, limit)) = app.older_wanted()
        {
            app.older_asked(before);
            let session = Arc::clone(session);
            self.older = Some(Box::pin(async move {
                (before, session.history(before, limit).await.ok())
            }));
        }
        let typed = app.wants_names();
        let offered = self.files.follow(typed.as_deref(), |typed| {
            let session = Arc::clone(session);
            async move { session.complete(&typed).await.unwrap_or_default() }.boxed()
        });
        let files = match offered {
            Some(offered) => app.files.offer(self.files.typed(), offered),
            None => self.files.is_waiting() && app.files.asked(),
        };
        let typed = app.wants_numbers();
        let ask = |typed| crate::numbers::ask(session, typed);
        let offered = self.numbers.follow(typed.as_deref(), ask);
        let numbers =
            offered.is_some_and(|offered| app.numbers.offer(self.numbers.typed(), offered));
        let question = app.wants_sessions();
        let ask = |question| crate::naming::ask(session, question);
        let offered = self.sessions.follow(question.as_deref(), ask);
        let sessions =
            offered.is_some_and(|offered| app.others.offer(self.sessions.typed(), offered));
        files || numbers || sessions
    }

    pub(super) fn runs(&self) -> bool {
        self.running.is_some()
    }

    /// The session `id`, if it runs and is what is looked at.
    pub(super) fn session(&self, id: &SessionId) -> Option<Arc<dyn SessionHandle>> {
        let (session, _) = self.running.as_ref()?;
        (self.of.as_ref() == Some(id)).then(|| Arc::clone(session))
    }

    /// Read the session `id` again, if it is what is looked at.
    pub(super) fn again(&mut self, id: &SessionId) {
        if self.of.as_ref() == Some(id) {
            self.wait = Some(Duration::ZERO);
        }
    }

    /// The next thing to happen, which with nothing looked at is never. What is waited for is
    /// held here while it is polled.
    pub(super) async fn next(&mut self) -> Look {
        let item = async {
            match &mut self.running {
                Some((_, events)) => events.next().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            Some(read) = self.reading.join_next() => match read {
                Ok(read) => Look::Read(read),
                Err(error) => Look::Read(Err(servo_agent_plugin_sdk::Error::Other(error.to_string()))),
            },
            item = item => item.map_or(Look::Gone, |item| Look::Item(Box::new(item))),
            (before, page) = crate::agents::due(&mut self.older) => Look::Older(before, page),
            files = self.files.landed() => Look::Files(files),
            numbers = self.numbers.landed() => Look::Numbers(numbers),
            sessions = self.sessions.landed() => Look::Sessions(sessions),
        }
    }

    /// Put what happened on `preview`. Says whether there is something new to draw.
    pub(super) fn heard(&mut self, preview: Option<&mut Preview>, look: Look) -> bool {
        let Some(preview) = preview.filter(|preview| self.of.as_ref() == Some(&preview.id)) else {
            return false;
        };
        match look {
            Look::Read(Ok(seen)) => {
                self.older = None;
                self.files = Asking::default();
                self.numbers = Asking::default();
                self.sessions = Asking::default();
                match seen {
                    Seen::Runs(app, session, events) => {
                        self.running = Some((session, events));
                        preview.known(app, true);
                    }
                    Seen::Stored(app) => {
                        self.running = None;
                        preview.known(app, false);
                    }
                }
                true
            }
            Look::Read(Err(error)) => {
                self.running = None;
                self.wait = Some(FAILED);
                preview.unknown(super::why(&error));
                true
            }
            Look::Item(item) => preview.arrived(*item),
            Look::Gone => {
                self.running = None;
                self.wait = Some(GONE);
                false
            }
            Look::Older(before, page) => {
                preview.app_mut().older_came(before, page);
                true
            }
            Look::Files(offered) => preview.app_mut().files.offer(self.files.typed(), offered),
            Look::Numbers(offered) => preview
                .app_mut()
                .numbers
                .offer(self.numbers.typed(), offered),
            Look::Sessions(offered) => preview
                .app_mut()
                .others
                .offer(self.sessions.typed(), offered),
        }
    }
}

/// Look at the session `id`, and lay out what it has said, around what was `found` in it if
/// that is why it is looked at.
async fn read(
    library: &dyn SessionLibrary,
    id: &SessionId,
    found: Option<Place>,
    machine: Option<Arc<Machine>>,
) -> Result<Seen> {
    if let Some(Place {
        agent,
        at: Some((seq, _)),
    }) = found
    {
        let of = agent.as_ref().unwrap_or(id);
        let page = library.around(of, seq).await?;
        return Ok(Seen::Stored(Box::new(stored(of, page, machine))));
    }
    Ok(match library.preview(id).await? {
        servo_agent_plugin_sdk::Preview::Running(session) => {
            let (app, events) = crate::joining::join(&*session, None, &[], machine).await?;
            Seen::Runs(Box::new(app), session, events)
        }
        servo_agent_plugin_sdk::Preview::Stored(page) => {
            Seen::Stored(Box::new(stored(id, page, machine)))
        }
        _ => {
            return Err(servo_agent_plugin_sdk::Error::Invalid(
                "this surface does not know how to show the session".to_owned(),
            ));
        }
    })
}

/// A session that nothing runs, from the last of what it has said.
fn stored(id: &SessionId, page: HistoryPage, machine: Option<Arc<Machine>>) -> App {
    let mut app = App::new(String::new(), History::at(None));
    app.machine = machine;
    // The pictures of one on another machine are files there.
    if app.machine.is_none() {
        app.folder = crate::pictures::folder(None, id);
    }
    // Nobody can be asked for what comes before.
    let page = HistoryPage::new(page.events, false);
    app.joins(Moment::new(page, 0), Vec::new(), &[]);
    // A log that ends within a turn is that of one that was cut off.
    app.is_busy(false);
    let cwd = app.canonical.session().map(|info| info.cwd.clone());
    if let Some(cwd) = cwd {
        app.opened(&cwd);
    }
    app
}
