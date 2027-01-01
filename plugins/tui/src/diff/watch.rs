//! What the `/diff` screen waits on, polled by the surface's loop beside the session's
//! own events.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use servo_agent_plugin_sdk::changes::AROUND;
use servo_agent_plugin_sdk::{AgentInfo, ChangeSet, ChangeView, Error, Result, SessionHandle};

use super::comments::{Check, Checked, look_for};
use crate::app::App;
use crate::changed::Body;

/// How long after it was compared a view is compared again, to say that the files have
/// changed since.
const AGAIN: Duration = Duration::from_secs(2);

/// The most questions that are out at once. Each is git at work, and the session's own
/// commands want the machine too.
const AT_ONCE: usize = 4;

/// Something the screen needs from the session.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Want {
    Views,
    Set {
        level: u64,
        view: ChangeView,
    },
    /// The same view once more, to say whether it is still so.
    Look {
        level: u64,
        view: ChangeView,
    },
    File {
        level: u64,
        set: Arc<ChangeSet>,
        file: usize,
    },
    Copies,
    /// Whether the lines that were commented on are still in their files.
    Check(Vec<Check>),
}

/// What came of a [`Want`]. `level` is the comparison it was asked for, which may not be
/// on screen any more.
pub(crate) enum News {
    Views(Result<Vec<ChangeView>>),
    Set {
        level: u64,
        set: Result<ChangeSet>,
    },
    Looked {
        level: u64,
        set: Result<ChangeSet>,
    },
    File {
        level: u64,
        file: usize,
        body: Result<Body>,
    },
    /// The agents that work in their own copy, each with what it changed there.
    Copies(Vec<(AgentInfo, ChangeSet)>),
    Checked(Vec<Checked>),
}

/// The questions that are out.
#[derive(Default)]
pub(crate) struct Watch {
    /// The screen they are for.
    screen: Option<u64>,
    out: FuturesUnordered<BoxFuture<'static, News>>,
    /// Asked apart from the rest: it waits first, and would hold a place from them.
    pub(super) look: Option<BoxFuture<'static, News>>,
}

impl Watch {
    /// Ask for what the screen needs next, and drop what is out for one that closed.
    pub(crate) fn follow(&mut self, app: &mut App, session: &Arc<dyn SessionHandle>) {
        // What is in the files of another machine is not known here.
        let elsewhere = app.machine.is_some();
        let screen = app.diff.as_mut();
        let id = screen.as_ref().map(|screen| screen.id);
        if self.screen != id {
            *self = Self {
                screen: id,
                ..Self::default()
            };
        }
        let Some(screen) = screen else {
            return;
        };
        while self.out.len() < AT_ONCE
            && let Some(mut want) = screen.wants()
        {
            if elsewhere && let Want::Check(checks) = &mut want {
                checks.clear();
            }
            self.out.push(asked(want, Arc::clone(session)));
        }
        if self.look.is_none()
            && let Some(want) = screen.looks()
        {
            let asked = asked(want, Arc::clone(session));
            self.look = Some(Box::pin(async move {
                tokio::time::sleep(AGAIN).await;
                asked.await
            }));
        }
    }

    /// The next thing to happen, which with nothing waited for is never.
    ///
    /// What is waited for is held here while it is polled, so a `select` that drops this
    /// call for another arm loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        tokio::select! {
            Some(news) = self.out.next() => news,
            news = async {
                match &mut self.look {
                    Some(look) => look.await,
                    None => std::future::pending().await,
                }
            } => {
                self.look = None;
                news
            }
        }
    }
}

fn asked(want: Want, session: Arc<dyn SessionHandle>) -> BoxFuture<'static, News> {
    Box::pin(async move {
        match want {
            Want::Views => News::Views(session.change_views().await),
            Want::Set { level, view } => News::Set {
                level,
                set: session.changes(&view).await,
            },
            Want::Look { level, view } => News::Looked {
                level,
                set: session.changes(&view).await,
            },
            Want::File { level, set, file } => News::File {
                level,
                file,
                body: body(&*session, set, file).await,
            },
            Want::Copies => News::Copies(copies(&*session).await),
            Want::Check(checks) => News::Checked(
                tokio::task::spawn_blocking(move || look_for(checks))
                    .await
                    .unwrap_or_default(),
            ),
        }
    })
}

async fn body(session: &dyn SessionHandle, set: Arc<ChangeSet>, file: usize) -> Result<Body> {
    let diff = session.file_changes(&set, file, AROUND).await?;
    tokio::task::spawn_blocking(move || Body::of(&set.files[file].path, diff))
        .await
        .map_err(|error| Error::Other(format!("the file could not be shown: {error}")))
}

/// The agents whose work is in a copy of their own. One whose work cannot be compared is
/// left out: that is so once its branch is gone, which is how its work is taken.
async fn copies(session: &dyn SessionHandle) -> Vec<(AgentInfo, ChangeSet)> {
    let agents = session.agents().await.unwrap_or_default();
    let mut copies = Vec::new();
    for agent in agents {
        if agent.branch.is_none() {
            continue;
        }
        if let Ok(set) = session.changes(&ChangeView::agent(&agent.id)).await
            && !set.files.is_empty()
        {
            copies.push((agent, set));
        }
    }
    copies
}
