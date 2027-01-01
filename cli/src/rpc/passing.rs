//! What an app and the host of a session say to each other, passed on unread.
//!
//! Every host counts its calls from 1, and so does an app, so each message gets a new number
//! on the way. Three things are read all the same, because they say that a session is over or
//! goes on as another: `state`, the answer to `place`, and `ui.switch`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::value::RawValue;
use servo_agent_core::connection::{
    GREETING, Incoming, Lane, Outbound, RawHost, Reader, encode_refusal, encode_reply, lane_named,
    pass_call, pass_reply, pass_tell,
};
use servo_agent_core::host::HostRecord;
use servo_agent_plugin_sdk::protocol::connection::{
    Answer, Call, CancelSlash, ClientKind, Hello, INVALID_REQUEST, Interrupt, Leave, OnLost, Phase,
    Piece, Place, Present, RunSlash, Settled, State, Stop, Tell, UNKNOWN_METHOD,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    Ending, IN_SESSION, InSession, SessionEnded, SessionMoved, Shown,
};
use servo_agent_plugin_sdk::{
    ErrorCode, Result, RpcError, SessionId, SessionLibrary, StoredSession, SwitchTo, Switched,
    WarnParams, Warning,
};
use tokio::io::ReadHalf;
use tokio::net::UnixStream;
use tokio::sync::oneshot;

use super::{App, ENDS, Gone, LETS_GO, UNREAD_MOST};
use crate::host::{Hosts, Joining, Start};

/// How many calls to one session can wait for their answers.
const CALLS_MOST: usize = 16;

/// Calls that are passed on however many others wait, since they end the wait.
const ALWAYS: [&str; 3] = [Interrupt::METHOD, Answer::METHOD, CancelSlash::METHOD];

/// A connection to a host as [`Hosts`] opens it for an app.
pub(super) struct Raw(pub(super) RawHost<UnixStream>);

impl Joining for Raw {
    async fn greet(stream: UnixStream, hello: Hello, _: &SessionId) -> Result<Result<Self>> {
        Ok(RawHost::greet(stream, &hello).await.map(Self))
    }

    /// A new session has its model and mode from its start, and a stored one keeps its own.
    async fn tell(&self, _: &Hosts, _: &HostRecord, _: &Start) -> Result<Result<Vec<Warning>>> {
        Ok(Ok(Vec::new()))
    }
}

/// A session that the app has open, whichever that is by now.
pub(super) struct Link {
    handle: String,
    /// How much it counts that the app has it open. Held while a host is told, so that the
    /// last word is what holds.
    stance: Mutex<Stance>,
    now: Mutex<Arc<Joint>>,
    /// Whether its session is only closed to be opened again somewhere else.
    waits: AtomicBool,
}

/// How much it counts that an app has a session open.
#[derive(Clone, Copy)]
pub(super) struct Stance {
    pub(super) shown: Shown,
    pub(super) in_view: bool,
    pub(super) on_lost: Option<OnLost>,
    pub(super) reopens: bool,
}

impl Stance {
    /// That of a session just opened, as its host takes it when it is only greeted.
    pub(super) fn of(shown: Shown) -> Self {
        Self {
            shown,
            in_view: true,
            on_lost: None,
            reopens: false,
        }
    }

    fn present(self) -> Present {
        let (client, env) = match self.shown {
            Shown::Preview => (ClientKind::Preview, None),
            _ => (ClientKind::Surface, Some(crate::host::surface_env())),
        };
        Present::new(client, self.in_view)
            .with_on_lost(self.on_lost)
            .with_reopens(self.reopens)
            .with_env(env)
    }

    /// Whether a host has to be told more than how it was greeted.
    fn says_more(self) -> bool {
        self.on_lost.is_some() || self.reopens || !self.in_view
    }
}

/// The connection to one session's host.
pub(super) struct Joint {
    session: SessionId,
    pub(super) to_host: Outbound,
    calls: Mutex<Calls>,
}

/// The calls that wait for the host's answer, by the number the host knows them by.
struct Calls {
    waiting: BTreeMap<u64, Waiting>,
    last: u64,
    /// How the session stands to this process.
    stands: Stands,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stands {
    Open,
    /// Another took its place, and only answers are still due.
    Moved,
    Leaving,
    /// The connection is gone.
    Lost,
}

struct Waiting {
    method: String,
    who: Who,
}

enum Who {
    /// The app, which knows it by this number.
    App(u64),
    Us(oneshot::Sender<std::result::Result<(), RpcError>>),
}

impl Link {
    /// Pass on what the app calls the session with.
    pub(super) fn call(
        &self,
        id: u64,
        method: &str,
        params: &RawValue,
    ) -> std::result::Result<(), RpcError> {
        let instead = match method {
            Hello::METHOD | Piece::METHOD => Some("nothing: servo rpc does it itself"),
            Present::METHOD => Some("sessions.present"),
            Leave::METHOD => Some("sessions.close"),
            Stop::METHOD => Some("sessions.stop"),
            _ => None,
        };
        if let Some(instead) = instead {
            let problem = format!("{IN_SESSION}{method} is not passed on; use {instead}");
            return Err(RpcError::with_code(UNKNOWN_METHOD, problem));
        }
        self.now().call(method, params, Who::App(id))
    }

    /// Tell the host how much it counts from here on that the app has the session open.
    pub(super) async fn present(
        &self,
        shown: Shown,
        in_view: bool,
    ) -> std::result::Result<(), RpcError> {
        let (heard, hears) = oneshot::channel();
        {
            let mut stance = self.stance();
            (stance.shown, stance.in_view) = (shown, in_view);
            let who = Who::Us(heard);
            self.now().call(Present::METHOD, &stance.present(), who)?;
        }
        hears.await.unwrap_or_else(|_| Err(lost()))
    }

    fn stance(&self) -> MutexGuard<'_, Stance> {
        self.stance.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Let go of the session, and wait until its host has heard it. The session goes on,
    /// unless it is to `end` and nobody else has it open.
    pub(super) async fn leave(&self, end: bool) {
        let now = self.now();
        let (heard, hears) = oneshot::channel();
        if now.begin_leaving(end, heard) {
            let patience = if end { ENDS } else { LETS_GO };
            let _ = tokio::time::timeout(patience, hears).await;
        }
        now.to_host.close();
    }

    /// Let go of the session as the app that is `gone` does.
    pub(super) async fn end(&self, gone: Gone) {
        match gone {
            Gone::OnPurpose => self.leave(false).await,
            Gone::Lost => self.now().to_host.close(),
        }
    }

    /// The session it is on now.
    pub(super) fn session(&self) -> SessionId {
        self.now().session.clone()
    }

    fn now(&self) -> Arc<Joint> {
        Arc::clone(&self.now.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn is_on(&self, joint: &Arc<Joint>) -> bool {
        Arc::ptr_eq(&self.now(), joint)
    }

    /// Whether the app hears what `joint` says.
    fn hears(&self, joint: &Arc<Joint>) -> bool {
        self.is_on(joint) && !self.waits.load(Ordering::Acquire)
    }
}

impl Joint {
    fn new(session: SessionId, to_host: Outbound) -> Self {
        Self {
            session,
            to_host,
            calls: Mutex::new(Calls {
                waiting: BTreeMap::new(),
                last: GREETING,
                stands: Stands::Open,
            }),
        }
    }

    fn call(
        &self,
        method: &str,
        params: &(impl serde::Serialize + ?Sized),
        who: Who,
    ) -> std::result::Result<(), RpcError> {
        let mut calls = self.calls();
        if calls.stands == Stands::Lost {
            return Err(lost());
        }
        if matches!(who, Who::App(_)) && !ALWAYS.contains(&method) {
            let waiting = calls.waiting.values().filter(|call| {
                matches!(call.who, Who::App(_)) && !ALWAYS.contains(&call.method.as_str())
            });
            if waiting.count() >= CALLS_MOST {
                return Err(RpcError::of(
                    ErrorCode::TooMany,
                    format!("{CALLS_MOST} calls to this session still wait for their answers"),
                    "wait for one of them",
                ));
            }
        }
        let id = calls.last + 1;
        let line = pass_call(id, method, params).map_err(|error| {
            RpcError::with_code(INVALID_REQUEST, format!("it could not be written: {error}"))
        })?;
        calls.last = id;
        let method = method.to_owned();
        let lane = lane_named(&method);
        calls.waiting.insert(id, Waiting { method, who });
        // While the calls are held, so that they arrive in the order of their numbers.
        self.to_host.push(lane, line);
        Ok(())
    }

    /// Tell the host that the app leaves, and `heard` once it has answered. `false` when there
    /// is nobody to tell.
    fn begin_leaving(
        &self,
        end: bool,
        heard: oneshot::Sender<std::result::Result<(), RpcError>>,
    ) -> bool {
        let told = self.call(
            Leave::METHOD,
            &Leave::default().with_end(end),
            Who::Us(heard),
        );
        let mut calls = self.calls();
        if calls.stands != Stands::Lost {
            calls.stands = Stands::Leaving;
        }
        told.is_ok()
    }

    /// Leave a session that another took the place of, once no answer is due any more.
    fn leave_if_done(&self) {
        let done = {
            let calls = self.calls();
            calls.stands == Stands::Moved && calls.waiting.is_empty()
        };
        if done {
            self.begin_leaving(false, oneshot::channel().0);
        }
    }

    fn runs_a_command(&self) -> bool {
        let calls = self.calls();
        let mut waiting = calls.waiting.values();
        waiting.any(|call| call.method == RunSlash::METHOD)
    }

    fn calls(&self) -> MutexGuard<'_, Calls> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl App {
    /// Have the session of `host` open as `handle` from here on, and pass on what it says once
    /// `tell` has told the app of the handle.
    pub(super) fn opened(
        self: &Arc<Self>,
        handle: String,
        stance: Stance,
        host: Raw,
        tell: impl FnOnce(),
    ) {
        let Raw(RawHost {
            welcome,
            from_host,
            to_host,
            ..
        }) = host;
        let joint = Arc::new(Joint::new(welcome.session_id, to_host));
        let link = Arc::new(Link {
            handle: handle.clone(),
            stance: Mutex::new(stance),
            now: Mutex::new(Arc::clone(&joint)),
            waits: AtomicBool::new(false),
        });
        if stance.says_more() {
            // One that does not know this takes the app for what it was greeted as.
            let _ = joint.call(
                Present::METHOD,
                &stance.present(),
                Who::Us(oneshot::channel().0),
            );
        }
        let gone = {
            let mut open = self.open();
            if open.gone.is_none() {
                open.links.insert(handle, Arc::clone(&link));
            }
            open.gone
        };
        if let Some(gone) = gone {
            // It went while this was opened. Nobody reads the answer of the host.
            if gone == Gone::OnPurpose {
                joint.begin_leaving(false, oneshot::channel().0);
            }
            joint.to_host.close();
            return;
        }
        tell();
        self.follow(link, joint, from_host);
    }

    /// Pass on what a host says for as long as it says anything.
    fn follow(
        self: &Arc<Self>,
        link: Arc<Link>,
        joint: Arc<Joint>,
        from_host: Reader<ReadHalf<UnixStream>>,
    ) {
        let app = Arc::clone(self);
        tokio::spawn(async move { app.pass_on(&link, &joint, from_host).await });
    }

    async fn pass_on(
        self: &Arc<Self>,
        link: &Arc<Link>,
        joint: &Arc<Joint>,
        mut from_host: Reader<ReadHalf<UnixStream>>,
    ) {
        let (mut how, mut problem) = (Ending::Crashed, None);
        loop {
            // A host that is not read holds back, and drops pieces that the log has whole.
            self.out.below(UNREAD_MOST).await;
            let said = tokio::select! {
                biased;
                // One that hangs would keep this app for as long as it does.
                () = self.over.cancelled() => break,
                said = from_host.next() => said,
            };
            let Ok(Some(said)) = said else { break };
            match said {
                Incoming::Reply { id, result } => {
                    self.host_answers(link, joint, id, result).await;
                }
                Incoming::Call { id, method, params } => {
                    self.host_asks(link, joint, id, &method, &params).await;
                }
                Incoming::Tell { method, params } => {
                    if method == State::METHOD {
                        if is_over(&params) {
                            how = Ending::Ended;
                        }
                    } else {
                        // The last word before the end says why it was not in order.
                        problem = (method == WarnParams::METHOD)
                            .then(|| serde_json::from_str::<WarnParams>(params.get()).ok())
                            .flatten();
                    }
                    if link.hears(joint) {
                        let method = format!("{IN_SESSION}{method}");
                        if let Ok(line) = pass_tell(&method, &InSession::new(&link.handle, &params))
                        {
                            self.out.push(Lane::Ordered, line);
                        }
                    }
                }
                Incoming::Malformed {
                    id: Some(id),
                    message,
                } => {
                    let error = RpcError::with_code(INVALID_REQUEST, message);
                    let line = encode_refusal(Some(id), &error);
                    joint.to_host.push(Lane::Quick, line);
                }
                Incoming::Malformed { id: None, .. } => {}
            }
            joint.leave_if_done();
        }
        self.host_is_gone(joint);
        if link.hears(joint) {
            let problem = problem.map(|warned| Warning::new(warned.message, warned.hint));
            self.ended(link, how, problem);
        }
    }

    /// The app hears of the end of a session that it has not closed itself.
    fn ended(&self, link: &Link, how: Ending, problem: Option<Warning>) {
        if self.close(&link.handle).is_ok() {
            self.tell(&SessionEnded::new(&link.handle, how).with_problem(problem));
        }
    }

    /// Refuse what still waits for the host of `joint`, and forget what that asked.
    fn host_is_gone(&self, joint: &Arc<Joint>) {
        let waiting = {
            let mut calls = joint.calls();
            calls.stands = Stands::Lost;
            std::mem::take(&mut calls.waiting)
        };
        joint.to_host.close();
        for call in waiting.into_values() {
            if let Who::App(id) = call.who {
                self.refuse(id, &lost());
            }
        }
        let mut asked = self.asked();
        asked.waiting.retain(|_, (by, _)| !Arc::ptr_eq(by, joint));
    }

    async fn host_answers(
        self: &Arc<Self>,
        link: &Arc<Link>,
        joint: &Arc<Joint>,
        id: u64,
        result: std::result::Result<Box<RawValue>, RpcError>,
    ) {
        let Some(call) = joint.calls().waiting.remove(&id) else {
            return;
        };
        let id = match call.who {
            Who::App(id) => id,
            Who::Us(heard) => {
                let _ = heard.send(result.map(drop));
                return;
            }
        };
        if call.method == Place::METHOD
            && let Ok(settled) = &result
            && let Ok(settled) = serde_json::from_str::<Settled>(settled.get())
            && let Some(moved) = settled.moved
        {
            // Before the answer: the message that the app sends after it is for the other one.
            self.move_to(link, joint, moved.session_id, true).await;
        }
        self.out.push(Lane::Ordered, pass_reply(id, &result));
    }

    async fn host_asks(
        self: &Arc<Self>,
        link: &Arc<Link>,
        joint: &Arc<Joint>,
        id: u64,
        method: &str,
        params: &RawValue,
    ) {
        if !link.is_on(joint) {
            let error = RpcError::with_code(INVALID_REQUEST, "the app shows another session");
            let line = encode_refusal(Some(id), &error);
            joint.to_host.push(Lane::Quick, line);
            return;
        }
        // Asked outside any command of this app, it says where the session goes on.
        if method == SwitchTo::METHOD
            && !joint.runs_a_command()
            && let Ok(SwitchTo::Stored(StoredSession { id: next, .. })) =
                serde_json::from_str(params.get())
        {
            let next = SessionId::from(next.as_str());
            let answer = encode_reply(id, &Switched::new(next.clone()));
            joint.to_host.push(Lane::Quick, answer);
            self.move_to(link, joint, next, false).await;
            return;
        }
        // The app shows nothing for it but a row, which the list has by itself.
        if method == SwitchTo::METHOD
            && let Ok(SwitchTo::Aside(aside)) = serde_json::from_str(params.get())
        {
            let (app, joint) = (Arc::clone(self), Arc::clone(joint));
            tokio::spawn(async move {
                let cwd = aside.session.cwd.clone();
                let answer = match app.library.start(aside.session, &aside.task).await {
                    Ok(started) => encode_reply(id, &Switched::new(started).with_cwd(cwd)),
                    Err(error) => encode_refusal(Some(id), &RpcError::failed(&error)),
                };
                joint.to_host.push(Lane::Quick, answer);
            });
            return;
        }
        let mut asked = self.asked();
        asked.last += 1;
        let number = asked.last;
        let method = format!("{IN_SESSION}{method}");
        let Ok(line) = pass_call(number, &method, &InSession::new(&link.handle, params)) else {
            return;
        };
        asked.waiting.insert(number, (Arc::clone(joint), id));
        self.out.push(Lane::Ordered, line);
    }

    /// The links that have the session `id` open, which the app hears nothing of until
    /// [`Self::go_on`] is done with them.
    pub(super) fn hold(&self, id: &SessionId) -> Vec<Arc<Link>> {
        let open = self.open();
        let links = open.links.values().filter(|link| link.session() == *id);
        let links: Vec<_> = links.cloned().collect();
        for link in &links {
            link.waits.store(true, Ordering::Release);
        }
        links
    }

    /// Have `links` go on with the session `id`, whose host ended, in the one that `start`
    /// starts for it.
    pub(super) async fn go_on(
        self: &Arc<Self>,
        links: Vec<Arc<Link>>,
        id: SessionId,
        start: Start,
    ) {
        if links.is_empty() {
            return;
        }
        let reached = self.hosts.open_as::<Raw>(&start, false).await;
        for link in &links {
            match &reached {
                Ok(_) => {
                    let joint = link.now();
                    self.move_to(link, &joint, id.clone(), false).await;
                }
                Err(error) => {
                    let problem = Warning::new(error.message(), format!("open session {id} again"));
                    self.ended(link, Ending::Crashed, Some(problem));
                }
            }
            link.waits.store(false, Ordering::Release);
        }
        // Let go only now, or the host would have ended with nobody there.
        if let Ok(reached) = reached {
            reached.session.0.leave();
        }
    }

    /// Have `link` go on with the session `id`, which took the place of that of `joint`.
    ///
    /// `typed` is whether the app is about to send a message that was typed in the old one:
    /// the files it names are read there.
    async fn move_to(
        self: &Arc<Self>,
        link: &Arc<Link>,
        joint: &Arc<Joint>,
        id: SessionId,
        typed: bool,
    ) {
        if !link.is_on(joint) {
            return;
        }
        let greeted = link.stance().shown;
        let hosts = match greeted {
            Shown::Preview => &self.previews,
            _ => &*self.hosts,
        };
        let Raw(host) = match hosts.join_as_is::<Raw>(&id).await {
            Ok(raw) => raw,
            Err(error) => {
                let hint = format!("open session {id}, which it goes on as");
                let problem = Warning::new(error.message(), hint);
                return self.ended(link, Ending::Crashed, Some(problem));
            }
        };
        let next = Arc::new(Joint::new(id.clone(), host.to_host));
        if typed {
            let from = Place::default().with_from(Some(joint.session.clone()));
            let _ = next.call(Place::METHOD, &from, Who::Us(oneshot::channel().0));
        }
        {
            let stance = link.stance();
            *link.now.lock().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&next);
            if stance.says_more() || stance.shown != greeted {
                let us = Who::Us(oneshot::channel().0);
                let _ = next.call(Present::METHOD, &stance.present(), us);
            }
        }
        {
            let mut calls = joint.calls();
            if calls.stands == Stands::Open {
                calls.stands = Stands::Moved;
            }
        }
        let open = self.link(&link.handle).is_ok();
        if open {
            let host = hosts.host_of(&id).await.unwrap_or_default();
            let cwd = host.map(|host| host.cwd);
            let cwd = cwd.filter(|cwd| cwd.to_str().is_some());
            self.tell(&SessionMoved::new(&link.handle, id, cwd));
        }
        self.follow(Arc::clone(link), next, host.from_host);
        if !open {
            // The app closed it meanwhile, or went, and left only the old one.
            let gone = self.open().gone;
            link.end(gone.unwrap_or(Gone::OnPurpose)).await;
        }
    }
}

/// Whether this `state` says that the session is over.
fn is_over(state: &RawValue) -> bool {
    // Most of what a state says is not of interest here, so the whole is read only then.
    state.get().contains("ended")
        && serde_json::from_str::<State>(state.get())
            .is_ok_and(|state| state.activity.is_some_and(|it| it.phase == Phase::Ended))
}

fn lost() -> RpcError {
    RpcError::of(
        ErrorCode::Connect,
        "the connection to the session's host was lost",
        "open the session again",
    )
}
