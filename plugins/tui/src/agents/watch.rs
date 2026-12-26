//! What the `/agents` screen waits on, polled by the surface's loop beside the
//! session's own events.
//!
//! Nothing here is awaited in place: stopping an agent takes as long as its command
//! takes to die, and a message to one that is closing waits until it has. What was
//! asked goes on when the screen closes, and only a refusal is still worth saying
//! then.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use servo_agent_sdk::{
    AgentInfo, AgentSent, AgentState, ChildHandle, Error, Event, EventStream, Result,
    SessionHandle, StreamItem,
};

use super::Ask;
use crate::app::App;

/// How often the list is read while it is up. No event says that an agent below an
/// agent did something, so the tree is asked.
const REFRESH: Duration = Duration::from_millis(500);

/// What was asked of an agent, once it is done or refused.
#[derive(Debug)]
pub(crate) enum Told {
    Sent {
        id: String,
        text: String,
        sent: Result<AgentSent>,
    },
    Stopped {
        id: String,
        /// What it ended as, which is something else when it ended first.
        stopped: Result<AgentState>,
    },
    Started {
        name: String,
        /// What the command that started it said.
        started: Result<String>,
    },
}

/// Something the loop waited for on the screen's behalf.
pub(crate) enum News {
    Listed(Result<Vec<AgentInfo>>),
    Read(Result<Log>),
    /// An event of the open agent's session, or `None` when it closed.
    Arrived(Option<StreamItem>),
    /// The log of an agent that has ended, for what it said last.
    Answered(String, Result<Vec<Event>>),
    Told(Told),
}

/// What an agent's session has committed, and what it goes on to say while it has one
/// open.
pub(crate) struct Log {
    events: Vec<Event>,
    stream: Option<EventStream>,
}

/// What the screen is waiting for.
#[derive(Default)]
pub(crate) struct Watch {
    listing: Option<BoxFuture<'static, Result<Vec<AgentInfo>>>>,
    /// Whether the list has been asked for since the screen opened.
    listed: bool,
    /// The agent the two below belong to.
    id: Option<String>,
    reading: Option<BoxFuture<'static, Result<Log>>>,
    stream: Option<EventStream>,
    answering: Option<BoxFuture<'static, (String, Result<Vec<Event>>)>>,
    asked: FuturesUnordered<BoxFuture<'static, Told>>,
}

impl Watch {
    /// Start what the screen needs next, and let go of what it no longer shows.
    ///
    /// Asked of the app on every pass rather than told by whatever changed the screen,
    /// as a floated box's reply is.
    pub(crate) fn follow(&mut self, app: &App, session: &Arc<dyn SessionHandle>) {
        let Some(screen) = &app.agents else {
            self.listing = None;
            self.listed = false;
            self.answering = None;
            self.leave();
            return;
        };
        if self.listing.is_none() {
            let wait = match std::mem::replace(&mut self.listed, true) {
                true => REFRESH,
                false => Duration::ZERO,
            };
            let session = Arc::clone(session);
            self.listing = Some(Box::pin(async move {
                tokio::time::sleep(wait).await;
                session.agents().await
            }));
        }
        if self.answering.is_none()
            && let Some(id) = screen.unanswered()
        {
            let (session, id) = (Arc::clone(session), id.to_owned());
            self.answering = Some(Box::pin(async move {
                let events = match handle(&session, &id).await {
                    Ok(agent) => agent.events().await,
                    Err(error) => Err(error),
                };
                (id, events)
            }));
        }
        let Some((id, seen, behind)) = screen.wanted() else {
            self.leave();
            return;
        };
        if self.id.as_deref() != Some(id) {
            self.leave();
            self.id = Some(id.to_owned());
        }
        if behind && self.reading.is_none() && self.stream.is_none() {
            let (session, id) = (Arc::clone(session), id.to_owned());
            self.reading = Some(Box::pin(async move { log(&session, &id, seen).await }));
        }
    }

    fn leave(&mut self) {
        self.id = None;
        self.reading = None;
        self.stream = None;
    }

    /// Set about what a key asked for.
    pub(crate) fn ask(&mut self, ask: Ask, session: &Arc<dyn SessionHandle>) {
        let session = Arc::clone(session);
        self.asked.push(match ask {
            Ask::Send { id, text } => Box::pin(async move {
                let sent = match handle(&session, &id).await {
                    Ok(agent) => agent.send(&text).await,
                    Err(error) => Err(error),
                };
                Told::Sent { id, text, sent }
            }),
            Ask::Stop(id) => Box::pin(async move {
                let stopped = match handle(&session, &id).await {
                    Ok(agent) => agent.stop().await.map(|agent| agent.state),
                    Err(error) => Err(error),
                };
                Told::Stopped { id, stopped }
            }),
            // It takes the command, which the surface has: see `starts`.
            Ask::Start { .. } => return,
        });
    }

    /// Wait for a command that starts one of the agents called `name`.
    pub(crate) fn starts(&mut self, name: String, started: BoxFuture<'static, Result<String>>) {
        let told = async move {
            let started = started.await;
            Told::Started { name, started }
        };
        self.asked.push(Box::pin(told));
    }

    /// The next thing to happen, which with nothing waited for is never.
    ///
    /// What is waited for is held here while it is polled, so a `select` that drops
    /// this call for another arm loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        tokio::select! {
            listed = due(&mut self.listing) => News::Listed(listed),
            read = due(&mut self.reading) => News::Read(read),
            item = async {
                match &mut self.stream {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            } => News::Arrived(item),
            (id, events) = due(&mut self.answering) => News::Answered(id, events),
            Some(told) = self.asked.next() => News::Told(told),
        }
    }

    /// Put what happened on the screen, or in the transcript when the screen is gone.
    /// Says whether there is something new to draw.
    pub(crate) fn heard(&mut self, app: &mut App, news: News) -> bool {
        let Some(screen) = &mut app.agents else {
            let News::Told(told) = news else {
                return false;
            };
            let (what, error) = match told {
                // The words are nowhere else once the screen is closed.
                Told::Sent {
                    id,
                    text,
                    sent: Err(error),
                } => (
                    format!("the message to agent {id} was not sent (\"{text}\")"),
                    error,
                ),
                Told::Stopped {
                    id,
                    stopped: Err(error),
                } => (format!("agent {id} could not be stopped"), error),
                Told::Started {
                    name,
                    started: Err(error),
                } => (format!("the {name} was not started"), error),
                _ => return false,
            };
            let hint = crate::error_hint::hint(&error, "open /agents to see how it stands");
            app.report(format!("{what}: {}", super::why(&error)), hint);
            return true;
        };
        match news {
            News::Listed(listed) => return screen.listed(listed),
            News::Read(Ok(log)) => {
                screen.read(log.events, log.stream.is_some());
                self.stream = log.stream;
            }
            News::Read(Err(error)) => screen.unread(&error),
            News::Arrived(item) => {
                if item.is_none() {
                    self.stream = None;
                }
                return screen.arrived(item);
            }
            News::Answered(id, events) => return screen.heard_answer(id, events),
            News::Told(told) => {
                // An agent that was started is not on the list yet.
                if matches!(told, Told::Started { .. }) {
                    self.listing = None;
                    self.listed = false;
                }
                screen.told(told);
            }
        }
        true
    }
}

/// `slot`'s answer once it has one, taken out of it.
pub(crate) async fn due<T>(slot: &mut Option<BoxFuture<'static, T>>) -> T {
    let Some(waiting) = slot else {
        return std::future::pending().await;
    };
    let landed = waiting.await;
    *slot = None;
    landed
}

async fn handle(session: &Arc<dyn SessionHandle>, id: &str) -> Result<Arc<dyn ChildHandle>> {
    session
        .agent(id)
        .await?
        .ok_or_else(|| Error::Invalid(format!("this session has no agent {id}")))
}

/// Everything agent `id` has committed, and the events that follow it while its
/// session is open. `seen` is where the reader already is.
async fn log(session: &Arc<dyn SessionHandle>, id: &str, seen: u64) -> Result<Log> {
    let agent = handle(session, id).await?;
    let events = agent.events().await?;
    let last = events.iter().filter_map(Event::seq).max().unwrap_or(seen);
    // Refused for one that has ended or has not started, whose log is all there is.
    let stream = agent.subscribe(Some(last)).await.ok();
    Ok(Log { events, stream })
}
