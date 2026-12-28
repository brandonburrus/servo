//! `servo rpc`: one process that an app starts and talks to, for every session it shows.
//!
//! The protocol is `spec/tech/rpc.md`. This process holds no session: each runs in its host,
//! and what the app says to one is passed on unread (`passing.rs`). What this process answers
//! itself is which sessions there are (`listing.rs`), what a stored one says (`reading.rs`),
//! and how one is opened (`opening.rs`).

mod listing;
mod opening;
mod passing;
mod reading;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use servo_agent_core::connection::{
    Incoming, Lane, Outbound, Reader, encode_refusal, encode_reply, encode_tell, pass_reply,
};
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_sdk::protocol::connection::{
    Call, INVALID_PARAMS, INVALID_REQUEST, NOT_GREETED, PARSE_ERROR, Tell, UNKNOWN_METHOD,
};
use servo_agent_sdk::protocol::rpc::{
    Bye, CloseSession, Hello, IN_SESSION, InSession, ListSessions, OpenSession, PROTOCOL,
    ReadSession, StopSession, WatchSessions, Welcome,
};
use servo_agent_sdk::{EmptyResult, Error, ErrorCode, RpcError};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::app::Given;
use crate::args::Fail;
use crate::host::{self, Hosts, Library};
use crate::projects::Projects;
use crate::sessions::{self, stopping};
use crate::version::VERSION as SERVO_VERSION;
use listing::Listing;
use passing::{Joint, Link};
use reading::Reading;

/// The most that one message from an app may hold, as for a host.
const MESSAGE_MOST: usize = 64 * 1024 * 1024;

/// How much may wait for the app before no more is read from the hosts.
const UNREAD_MOST: usize = 8 * 1024 * 1024;

/// How many sessions an app can have open.
const SESSIONS_MOST: usize = 64;

/// How long the hosts have to answer that an app leaves, and an app to read what is left.
const LETS_GO: Duration = Duration::from_secs(5);

/// Serve the app at standard input and output until it goes.
pub(crate) fn run(overrides: Vec<ConfigOverride>) -> Result<u8, Fail> {
    let home = sessions::home()?;
    let hosts = host::hosts()?;
    let runtime = crate::driving_runtime()?;
    let app = Arc::new(App::new(home, hosts, Given::from(overrides)));
    let served = runtime.block_on(app.serve(tokio::io::stdin(), tokio::io::stdout()));
    // An app that is gone can have left its end of the input open, and a read of it never ends.
    runtime.abandon();
    served.map(|()| 0)
}

/// The app at the other end, and what it has open.
struct App {
    home: PathBuf,
    /// What is on its way to the app.
    out: Outbound,
    /// For sessions that somebody is at, and for those that are only looked at.
    hosts: Arc<Hosts>,
    previews: Hosts,
    library: Library,
    projects: Projects,
    listing: Listing,
    reading: Reading,
    greeting: Mutex<Greeting>,
    open: Mutex<Open>,
    asked: Mutex<Asked>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Greeting {
    Awaited,
    Given,
    /// The app speaks another protocol.
    Mismatched,
}

/// The sessions that the app has open, by handle.
#[derive(Default)]
struct Open {
    links: BTreeMap<String, Arc<Link>>,
    /// How many are being opened.
    opening: usize,
    /// How many handles were given out.
    given: u64,
}

/// What hosts asked of the app and it has not answered, by the number the app knows it by.
#[derive(Default)]
struct Asked {
    waiting: BTreeMap<u64, (Arc<Joint>, u64)>,
    last: u64,
}

impl App {
    fn new(home: PathBuf, hosts: Hosts, given: Given) -> Self {
        let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given);
        let previews = hosts.for_preview();
        let hosts = Arc::new(hosts);
        Self {
            library: Library::new(Arc::clone(&hosts), projects.clone()),
            listing: Listing::new(home.clone()),
            reading: Reading::new(&home),
            home,
            out: Outbound::new(),
            hosts,
            previews,
            projects,
            greeting: Mutex::new(Greeting::Awaited),
            open: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    /// Answer the app and pass on what it says, until its input ends.
    async fn serve(
        self: &Arc<Self>,
        input: impl AsyncRead + Unpin,
        output: impl AsyncWrite + Unpin,
    ) -> Result<(), Fail> {
        let mut writing = std::pin::pin!(self.out.write_to(output));
        let read = tokio::select! {
            read = self.read(Reader::new(input, MESSAGE_MOST)) => read,
            // It takes nothing any more, so it is gone.
            _ = &mut writing => return Ok(()),
        };
        // Without a word before the end, the hosts see their connections end with this process
        // and take the app for lost.
        if matches!(read, Ok(true)) {
            let links = std::mem::take(&mut self.open().links);
            futures::future::join_all(links.values().map(|link| link.leave())).await;
        }
        self.out.close();
        let _ = tokio::time::timeout(LETS_GO, writing).await;
        read.map(drop)
    }

    /// Take what the app says until its input ends, and say whether it goes on purpose.
    async fn read(
        self: &Arc<Self>,
        mut input: Reader<impl AsyncRead + Unpin>,
    ) -> Result<bool, Fail> {
        let mut bye = false;
        loop {
            match input.next().await {
                Ok(Some(Incoming::Call { id, method, params })) => {
                    self.called(id, &method, &params);
                }
                Ok(Some(Incoming::Tell { method, .. })) => bye |= method == Bye::METHOD,
                Ok(Some(Incoming::Reply { id, result })) => self.answered(id, &result),
                Ok(Some(Incoming::Malformed { id, message })) => {
                    if let Some(id) = id {
                        self.refuse(id, &RpcError::with_code(INVALID_REQUEST, message));
                    }
                }
                Ok(None) => return Ok(bye),
                Err(error) => {
                    let refusal = RpcError::with_code(PARSE_ERROR, error.to_string());
                    self.out.push(Lane::Quick, encode_refusal(None, &refusal));
                    return Err(Fail::new(
                        format!("the app could not be understood: {error}"),
                        "servo rpc is for apps, which write one JSON-RPC message on each line",
                    ));
                }
            }
        }
    }

    /// Do what the app asks for.
    ///
    /// What has to be in order with the messages after it is done before this returns.
    fn called(self: &Arc<Self>, id: u64, method: &str, params: &RawValue) {
        let greeting = *self.greeting.lock().unwrap_or_else(PoisonError::into_inner);
        if (method == Hello::METHOD) != (greeting == Greeting::Awaited)
            || greeting == Greeting::Mismatched
        {
            let problem = match greeting {
                Greeting::Awaited => "say hello first".to_owned(),
                Greeting::Given => "hello was said already".to_owned(),
                Greeting::Mismatched => format!("this servo speaks protocol {PROTOCOL}"),
            };
            return self.refuse(id, &RpcError::with_code(NOT_GREETED, problem));
        }
        if let Some(name) = method.strip_prefix(IN_SESSION) {
            let passed = read::<InSession<Box<RawValue>>>(params)
                .and_then(|asked| self.link(&asked.handle)?.call(id, name, &asked.params));
            if let Err(error) = passed {
                self.refuse(id, &error);
            }
            return;
        }
        match method {
            Hello::METHOD => self.answer(id, self.greet(params)),
            ListSessions::METHOD => self.run(id, params, |app, asked: ListSessions| async move {
                app.listing.page(asked).await.map_err(refusal)
            }),
            WatchSessions::METHOD => self.run(id, params, |app, _: WatchSessions| async move {
                app.listing.watch(&app.out).await.map_err(refusal)
            }),
            ReadSession::METHOD => self.run(id, params, |app, asked: ReadSession| async move {
                app.reading.page(asked).await.map_err(refusal)
            }),
            OpenSession::METHOD => match read::<OpenSession>(params) {
                Ok(asked) => drop(tokio::spawn(Arc::clone(self).open_session(id, asked))),
                Err(error) => self.refuse(id, &error),
            },
            CloseSession::METHOD => {
                let link = read::<CloseSession>(params).and_then(|asked| self.close(&asked.handle));
                match link {
                    Ok(link) => self.begin(id, async move {
                        link.leave().await;
                        Ok(EmptyResult::new())
                    }),
                    Err(error) => self.refuse(id, &error),
                }
            }
            StopSession::METHOD => self.run(id, params, |_, asked: StopSession| async move {
                let stopped = stopping::stop(&asked.id).await;
                stopped.map_err(|fail| failure(&fail))?;
                Ok(EmptyResult::new())
            }),
            _ => {
                let problem = format!("servo rpc has no method {method}");
                self.refuse(id, &RpcError::with_code(UNKNOWN_METHOD, problem));
            }
        }
    }

    fn greet(&self, params: &RawValue) -> Result<Welcome, RpcError> {
        let hello: Hello = read(params)?;
        let greeting = match hello.protocol == PROTOCOL {
            true => Greeting::Given,
            false => Greeting::Mismatched,
        };
        *self.greeting.lock().unwrap_or_else(PoisonError::into_inner) = greeting;
        Ok(Welcome::new(SERVO_VERSION, self.home.clone()))
    }

    /// Read what a call is given, and have `work` answer it in a task of its own.
    fn run<C: Call + Send + 'static, W>(
        self: &Arc<Self>,
        id: u64,
        params: &RawValue,
        work: impl FnOnce(Arc<Self>, C) -> W,
    ) where
        W: Future<Output = Result<C::Reply, RpcError>> + Send + 'static,
        C::Reply: Send,
    {
        match read(params) {
            Ok(asked) => self.begin(id, work(Arc::clone(self), asked)),
            Err(error) => self.refuse(id, &error),
        }
    }

    fn begin<T: Serialize + Send>(
        self: &Arc<Self>,
        id: u64,
        work: impl Future<Output = Result<T, RpcError>> + Send + 'static,
    ) {
        let app = Arc::clone(self);
        tokio::spawn(async move {
            let answer = work.await;
            app.answer(id, answer);
        });
    }

    fn answer(&self, id: u64, answer: Result<impl Serialize, RpcError>) {
        match answer {
            Ok(answer) => drop(self.out.push(Lane::Ordered, encode_reply(id, &answer))),
            Err(error) => self.refuse(id, &error),
        }
    }

    fn refuse(&self, id: u64, error: &RpcError) {
        self.out
            .push(Lane::Ordered, encode_refusal(Some(id), error));
    }

    fn tell<T: Tell>(&self, told: &T) {
        // Only a path that is not UTF-8 cannot be written, and those are left out before this.
        if let Ok(line) = encode_tell(told) {
            self.out.push(Lane::Ordered, line);
        }
    }

    /// Give the host that asked call `id` of the app its answer. A host that is gone has no
    /// use for it.
    fn answered(&self, id: u64, result: &Result<Box<RawValue>, RpcError>) {
        let asked = self.asked().waiting.remove(&id);
        if let Some((joint, id)) = asked {
            joint.to_host.push(Lane::Quick, pass_reply(id, result));
        }
    }

    /// The open session that `handle` names.
    fn link(&self, handle: &str) -> Result<Arc<Link>, RpcError> {
        let open = self.open();
        open.links
            .get(handle)
            .cloned()
            .ok_or_else(|| not_open(handle))
    }

    /// Take the session that `handle` names out of those that are open.
    fn close(&self, handle: &str) -> Result<Arc<Link>, RpcError> {
        let closed = self.open().links.remove(handle);
        closed.ok_or_else(|| not_open(handle))
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn read<T: DeserializeOwned>(params: &RawValue) -> Result<T, RpcError> {
    serde_json::from_str(params.get()).map_err(|error| {
        let problem = format!("the parameters could not be read: {error}");
        RpcError::with_code(INVALID_PARAMS, problem)
    })
}

fn not_open(handle: &str) -> RpcError {
    RpcError::of(
        ErrorCode::NotOpen,
        format!("no session is open as {handle}"),
        "open it with sessions.open",
    )
}

fn refusal(error: Error) -> RpcError {
    RpcError::failed(&error)
}

/// `fail` with its hint, which an [`Error`] would lose.
fn failure(fail: &Fail) -> RpcError {
    RpcError::of(ErrorCode::Other, fail.message(), fail.hint())
}

#[cfg(test)]
mod tests;
