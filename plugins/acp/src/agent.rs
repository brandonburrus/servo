//! What an editor asks for, and the two pipes it and the sessions speak through.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::changes::{ChangeView, FileDiff};
use servo_agent_plugin_sdk::framing::FrameError;
use servo_agent_plugin_sdk::protocol::connection::{
    Attach, AttachmentId, Call, GiveServers, GivenServer, INVALID_PARAMS, INVALID_REQUEST,
    PARSE_ERROR, ReadChanges, ReadContextUse, ReadFileChanges, ReadModels, Tell, UNKNOWN_METHOD,
    ViewOpen,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    Answers, App, CloseSession, Hello, IN_SESSION, InSession, LIST_LIMIT, ListSessions, Need,
    OpenSession, OpenedSession, Opening, SessionEnded, SessionMoved, StartSession, TrustAnswer,
    TrustNeed, Which,
};
use servo_agent_plugin_sdk::view::{Block, BlocksFrom, ReadBlocks, VIEW_LIMIT, ViewMoment};
use servo_agent_plugin_sdk::{
    AskParams, AskResult, ErrorCode, RpcError, SessionId, TurnId, WorktreeChoice,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;

use crate::acp::{self, FormAnswer, StopReason};
use crate::asking::{self, Choosing, Form};
use crate::chat::{Chat, answer};
use crate::draw::Output;
use crate::peer::{Listener, Peer, Said, given};
use crate::{changes, prompt, servers, text};

/// How much may wait for the editor before no more is read from the sessions, which then
/// leave out what the log has anyway.
const UNREAD_MOST: usize = 8 * 1024 * 1024;

/// How much of a stored conversation an editor gets.
const REPLAYED_MOST: usize = 1000;

/// How long the answer to a new session waits for its menus.
const MENUS_WAIT: Duration = Duration::from_secs(5);

/// How long the answer to a prompt waits for what the turn changed.
const CHANGES_WAIT: Duration = Duration::from_secs(10);

/// How many sessions one answer lists.
const LISTED: usize = 50;

/// How long an editor has to read what is left when Servo stops.
const LETS_GO: Duration = Duration::from_secs(5);

/// Which side could not be understood, and why, so that nothing more was read from it.
#[derive(Debug)]
pub struct Unreadable {
    /// `the editor` or `servo rpc`.
    who: &'static str,
    why: FrameError,
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} could not be understood: {}", self.who, self.why)
    }
}

impl std::error::Error for Unreadable {}

/// Be the agent of the editor at `editor` until its input ends. `servo` is the two ends of a
/// connection to `servo rpc`, whose `version` the editor is told.
///
/// # Errors
///
/// One side said something that cannot be read. The editor was told so when that was it.
pub async fn serve(
    version: &str,
    editor: (impl AsyncRead + Unpin, impl AsyncWrite + Unpin),
    servo: (impl AsyncRead + Unpin, impl AsyncWrite + Unpin),
) -> Result<(), Unreadable> {
    let agent = Arc::new(Agent {
        editor: Peer::editor(),
        servo: Peer::servo(),
        version: version.to_owned(),
        client: Mutex::default(),
        chats: Mutex::default(),
    });
    let hello = Hello::new(App::new("servo acp", version));
    agent.servo.call_then(Hello::METHOD, &hello, |_| {});
    let (from_editor, to_editor) = editor;
    let (from_servo, to_servo) = servo;
    let mut writing = std::pin::pin!(agent.editor.write_to(to_editor));
    let ended = tokio::select! {
        ended = hear_editor(&agent, Listener::to_editor(from_editor)) => ended,
        // Either side is gone, and there is nobody left to translate for.
        ended = hear_servo(&agent, Listener::to_servo(from_servo)) => ended,
        _ = agent.servo.write_to(to_servo) => Ok(()),
        _ = &mut writing => return Ok(()),
    };
    // Nothing is said to the sessions, so they take the editor for a lost terminal.
    agent.editor.lost();
    agent.servo.lost();
    agent.editor.close();
    let _ = tokio::time::timeout(LETS_GO, writing).await;
    ended
}

async fn hear_editor(
    agent: &Arc<Agent>,
    mut editor: Listener<impl AsyncRead + Unpin>,
) -> Result<(), Unreadable> {
    loop {
        match editor.next().await {
            Ok(Some(Said::Call { id, method, params })) => {
                if let Err(error) = agent.called(&id, &method, &params) {
                    agent.editor.answer(&id, Err::<(), _>(error));
                }
            }
            Ok(Some(Said::Tell { method, params })) => agent.told(&method, &params),
            Ok(Some(Said::Reply { id, result })) => agent.editor.heard(id, result),
            Ok(Some(Said::Malformed { id })) => {
                if let Some(id) = id {
                    let error = RpcError::with_code(INVALID_REQUEST, "it is not a message");
                    agent.editor.answer(&id, Err::<(), _>(error));
                }
            }
            Ok(None) => return Ok(()),
            Err(why) => {
                let error = RpcError::with_code(PARSE_ERROR, why.to_string());
                agent.editor.answer(&Value::Null, Err::<(), _>(error));
                let who = "the editor";
                return Err(Unreadable { who, why });
            }
        }
    }
}

async fn hear_servo(
    agent: &Arc<Agent>,
    mut servo: Listener<impl AsyncRead + Unpin>,
) -> Result<(), Unreadable> {
    loop {
        agent.editor.below(UNREAD_MOST).await;
        match servo.next().await {
            Ok(Some(Said::Call { id, method, params })) => agent.asked(id, &method, &params),
            Ok(Some(Said::Tell { method, params })) => agent.heard(&method, &params),
            Ok(Some(Said::Reply { id, result })) => agent.servo.heard(id, result),
            Ok(Some(Said::Malformed { .. })) => {}
            Ok(None) => return Ok(()),
            Err(why) => {
                let who = "servo rpc";
                return Err(Unreadable { who, why });
            }
        }
    }
}

pub(crate) struct Agent {
    pub(crate) editor: Peer,
    servo: Peer,
    version: String,
    client: Mutex<Option<Client>>,
    chats: Mutex<Chats>,
}

/// What the editor can do.
#[derive(Clone, Copy)]
struct Client {
    forms: bool,
    output: Output,
}

#[derive(Default)]
struct Chats {
    /// By the ID that the editor has.
    open: HashMap<String, Chat>,
    /// That ID, by the handle that `servo rpc` has.
    handles: HashMap<String, String>,
}

/// How a session is opened.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    New,
    /// With what was said in it.
    Loaded,
    Resumed,
}

/// Where the messages of a session come in once it is open.
enum Into {
    /// A chat that the editor hears of with the answer.
    New { how: How, cwd: PathBuf },
    /// The chat with this ID, whose host was lost.
    Again(String),
}

impl Agent {
    // ---- The editor ----

    /// Do what the editor calls for. A call that is begun here is answered later.
    fn called(
        self: &Arc<Self>,
        id: &Value,
        method: &str,
        params: &RawValue,
    ) -> Result<(), RpcError> {
        if method == "initialize" {
            let answer = self.initialize(&given(params)?);
            self.editor.answer(id, Ok(answer));
            return Ok(());
        }
        if self.client().is_none() {
            let problem = "initialize has to come first";
            return Err(RpcError::with_code(INVALID_REQUEST, problem));
        }
        match method {
            // Whether there is a provider is seen when a session is opened.
            "authenticate" => self.editor.answer(id, Ok(json!({}))),
            "session/new" => {
                let asked: acp::NewSession = given(params)?;
                let new = StartSession::new(asked.cwd.clone()).with_worktree(WorktreeChoice::Off);
                self.open(id, How::New, Which::New(new), asked.cwd, asked.mcp_servers);
            }
            "session/load" | "session/resume" => {
                let asked: acp::StoredSession = given(params)?;
                let how = match method {
                    "session/load" => How::Loaded,
                    _ => How::Resumed,
                };
                let which = Which::Id(SessionId::from(asked.session_id.as_str()));
                self.open(id, how, which, asked.cwd, asked.mcp_servers);
            }
            "session/list" => {
                let asked = given(params)?;
                self.answer_with(id, |agent| async move { agent.list(asked).await });
            }
            "session/close" => {
                let asked: acp::AboutSession = given(params)?;
                let chat = self.let_go(&asked.session_id);
                let mut chat = chat.ok_or_else(|| unknown(&asked.session_id))?;
                chat.finish_all(self, &Ok(StopReason::Cancelled));
                self.answer_with(id, |agent| async move {
                    if let Some(handle) = chat.handle {
                        agent
                            .servo
                            .ask(&CloseSession::new(handle).with_end(true))
                            .await?;
                    }
                    Ok(json!({}))
                });
            }
            "session/set_config_option" => {
                let asked: acp::SetOption = given(params)?;
                let set = self.on_open(&asked.session_id, |chat, handle| {
                    let set = chat.menus.set(&asked.config_id, &asked.value)?;
                    Ok((handle.to_owned(), set))
                });
                let (handle, set) = set??;
                self.answer_with(id, |agent| async move {
                    agent.ask_in(&handle, &set).await?;
                    let options = agent.with(&asked.session_id, |chat| {
                        chat.menus.was_set(set);
                        chat.options()
                    });
                    Ok(acp::OptionsSet {
                        config_options: options.unwrap_or_default(),
                    })
                });
            }
            "session/prompt" => self.prompt(id, given(params)?)?,
            _ => {
                let problem = format!("Servo has no method {method}");
                return Err(RpcError::with_code(UNKNOWN_METHOD, problem));
            }
        }
        Ok(())
    }

    /// Take in what the editor tells. Whatever Servo does not know is of no use to it.
    fn told(self: &Arc<Self>, method: &str, params: &RawValue) {
        match method {
            "session/cancel" => {
                if let Ok(about) = given::<acp::AboutSession>(params) {
                    self.with(&about.session_id, |chat| chat.cancel(self));
                }
            }
            "$/cancel_request" => {
                if let Ok(about) = given::<acp::CancelRequest>(params) {
                    let mut chats = self.chats();
                    let mut open = chats.open.values_mut();
                    open.any(|chat| chat.cancel_prompt(self, &about.request_id));
                }
            }
            _ => {}
        }
    }

    fn initialize(&self, asked: &acp::Initialize) -> acp::Initialized {
        let can = &asked.client_capabilities;
        let knows = |key: &str| {
            let meta = can.meta.as_ref();
            meta.and_then(|meta| meta.get(key)) == Some(&Value::Bool(true))
        };
        let forms = can.elicitation.as_ref();
        *self.client.lock().unwrap_or_else(PoisonError::into_inner) = Some(Client {
            forms: forms.is_some_and(|forms| forms.form.is_some()),
            output: ["terminal_output_delta", "terminal_output"]
                .into_iter()
                .find(|key| knows(key))
                .map_or(Output::Text, Output::Terminal),
        });
        let mut auth_methods = Vec::new();
        if can.auth.terminal {
            auth_methods.push(acp::AuthMethod {
                how: "terminal",
                id: "setup",
                name: "Set up a provider",
                description: "Choose who answers, and sign in or give a key",
                args: vec!["--setup"],
            });
        }
        acp::Initialized {
            protocol_version: acp::PROTOCOL,
            agent_capabilities: json!({
                "loadSession": true,
                "promptCapabilities": {"image": true, "embeddedContext": true},
                "mcpCapabilities": {"http": true, "sse": true},
                "sessionCapabilities": {"list": {}, "resume": {}, "close": {}},
            }),
            agent_info: acp::AgentInfo {
                name: "servo",
                title: "Servo",
                version: self.version.clone(),
            },
            auth_methods,
        }
    }

    /// Answer the editor's call `id` with what `work` comes to.
    fn answer_with<T: Serialize, W>(self: &Arc<Self>, id: &Value, work: impl FnOnce(Arc<Self>) -> W)
    where
        W: Future<Output = Result<T, RpcError>> + Send + 'static,
    {
        let (agent, id) = (Arc::clone(self), id.clone());
        let work = work(Arc::clone(self));
        tokio::spawn(async move {
            let answer = work.await;
            let answer = answer.map_err(|error| text::for_editor(&error));
            agent.editor.answer(&id, answer);
        });
    }

    /// Put a form before the owner. It gives back the number of the call.
    pub(crate) fn elicit(
        self: &Arc<Self>,
        about: acp::FormAbout,
        form: Form,
        then: impl FnOnce(&Arc<Self>, Result<FormAnswer, RpcError>) + Send + 'static,
    ) -> u64 {
        let form = acp::Elicit {
            mode: "form",
            about,
            message: form.message,
            requested_schema: form.schema,
        };
        let agent = Arc::clone(self);
        self.editor
            .call_then("elicitation/create", &form, move |answer| {
                then(&agent, answer.and_then(|answer| given(&answer)));
            })
    }

    /// Put a form before the owner and wait for the answer. Nothing when there was none.
    async fn fill_in(self: &Arc<Self>, about: acp::FormAbout, form: Form) -> Option<FormAnswer> {
        let (then, answer) = oneshot::channel();
        self.elicit(about, form, move |_, answer| drop(then.send(answer)));
        answer.await.ok().and_then(Result::ok)
    }

    /// Have the editor put `question` to the owner, as the entry `entry` of the chat `id`. It
    /// gives back the number of the call.
    pub(crate) fn request_permission(
        self: &Arc<Self>,
        id: &str,
        entry: &str,
        question: Choosing,
        then: impl FnOnce(&Arc<Self>, Result<acp::PermissionAnswer, RpcError>) + Send + 'static,
    ) -> u64 {
        let asked = acp::RequestPermission {
            session_id: id.to_owned(),
            tool_call: acp::ToolCall {
                tool_call_id: entry.to_owned(),
                title: Some(question.title),
                kind: Some("other"),
                status: Some(acp::ToolStatus::Pending),
                content: Some(vec![acp::ToolContent::text(question.text)]),
                ..acp::ToolCall::default()
            },
            options: question.choices,
        };
        let agent = Arc::clone(self);
        self.editor
            .call_then("session/request_permission", &asked, move |answer| {
                then(&agent, answer.and_then(|answer| given(&answer)));
            })
    }

    /// Tell the editor that call `call` needs no answer any more. Whether it had none yet.
    pub(crate) fn withdraw(&self, call: u64) -> bool {
        let waited = self.editor.forget(call);
        if waited {
            let withdrawn = acp::Withdraw { request_id: call };
            self.editor.tell("$/cancel_request", &withdrawn);
        }
        waited
    }

    pub(crate) fn has_forms(&self) -> bool {
        self.client().is_some_and(|client| client.forms)
    }

    fn output(&self) -> Output {
        self.client()
            .map(|client| client.output)
            .unwrap_or_default()
    }

    fn client(&self) -> Option<Client> {
        *self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ---- The sessions ----

    /// Have `work` done with the chat that the editor calls `id`, when it is open.
    pub(crate) fn with<T>(&self, id: &str, work: impl FnOnce(&mut Chat) -> T) -> Option<T> {
        self.chats().open.get_mut(id).map(work)
    }

    /// [`with`](Self::with) a session that a host has.
    fn on_open<T>(&self, id: &str, work: impl FnOnce(&mut Chat, &str) -> T) -> Result<T, RpcError> {
        let done = self.with(id, |chat| {
            let handle = chat.handle.clone();
            handle.map(|handle| work(chat, &handle))
        });
        done.ok_or_else(|| unknown(id))?.ok_or_else(|| {
            let problem = "The session has ended. The next message opens it again.";
            RpcError::with_code(INVALID_REQUEST, problem)
        })
    }

    fn chats(&self) -> MutexGuard<'_, Chats> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forget the chat `id`. Its session is still open.
    fn let_go(&self, id: &str) -> Option<Chat> {
        let mut chats = self.chats();
        let chat = chats.open.remove(id);
        chats.handles.retain(|_, of| of != id);
        chat
    }

    /// Call the session `handle`, and have `then` take the answer in its place among what the
    /// session tells.
    pub(crate) fn call_in<C: Call>(
        self: &Arc<Self>,
        handle: &str,
        call: &C,
        then: impl FnOnce(&Arc<Self>, Result<C::Reply, RpcError>) + Send + 'static,
    ) {
        let method = format!("{IN_SESSION}{}", C::METHOD);
        let agent = Arc::clone(self);
        self.servo
            .call_then(&method, &InSession::new(handle, call), move |answer| {
                then(&agent, answer.and_then(|answer| given(&answer)));
            });
    }

    async fn ask_in<C: Call>(&self, handle: &str, call: &C) -> Result<C::Reply, RpcError> {
        let method = format!("{IN_SESSION}{}", C::METHOD);
        let answer = self
            .servo
            .call(&method, &InSession::new(handle, call))
            .await;
        answer.and_then(|answer| given(&answer))
    }

    /// Take in what `servo rpc` tells.
    fn heard(self: &Arc<Self>, method: &str, params: &RawValue) {
        if let Some(name) = method.strip_prefix(IN_SESSION) {
            let Ok(told) = given::<InSession<Box<RawValue>>>(params) else {
                return;
            };
            self.with_handle(&told.handle, |chat| chat.told(self, name, &told.params));
            return;
        }
        match method {
            SessionMoved::METHOD => {
                if let Ok(moved) = given::<SessionMoved>(params) {
                    let output = self.output();
                    self.with_handle(&moved.handle, |chat| chat.start_over(output));
                    self.view(moved.handle, false);
                }
            }
            SessionEnded::METHOD => {
                if let Ok(ended) = given::<SessionEnded>(params) {
                    let problem = match &ended.problem {
                        Some(problem) => text::with_hint(&problem.message, Some(&problem.hint)),
                        None => "The session ended before this was answered. \
                                 The next message opens it again."
                            .to_owned(),
                    };
                    let problem = RpcError::with_code(acp::INTERNAL, problem);
                    self.with_handle(&ended.handle, |chat| chat.lost(self, problem));
                    self.chats().handles.remove(&ended.handle);
                }
            }
            _ => {}
        }
    }

    fn with_handle<T>(&self, handle: &str, work: impl FnOnce(&mut Chat) -> T) -> Option<T> {
        let mut chats = self.chats();
        let id = chats.handles.get(handle)?.clone();
        chats.open.get_mut(&id).map(work)
    }

    /// Answer what a session asks of its surface. Only a line of text can be asked for here.
    fn asked(self: &Arc<Self>, id: Value, method: &str, params: &RawValue) {
        let asked = given::<InSession<Box<RawValue>>>(params).ok();
        let chat = asked.as_ref().and_then(|asked| {
            let runs = |chat: &mut Chat| chat.runs_a_command().then(|| chat.id.clone());
            self.with_handle(&asked.handle, runs).flatten()
        });
        let line = asked
            .filter(|_| method.strip_prefix(IN_SESSION) == Some(AskParams::METHOD))
            .and_then(|asked| given::<AskParams>(&asked.params).ok());
        let refused =
            |problem: &str| Err::<AskResult, _>(RpcError::with_code(INVALID_REQUEST, problem));
        match (chat, line) {
            (Some(session_id), Some(line)) if self.has_forms() => {
                let agent = Arc::clone(self);
                tokio::spawn(async move {
                    let about = acp::FormAbout::Session { session_id };
                    let answer = agent.fill_in(about, asking::line(&line.question)).await;
                    let answer = match asking::typed(answer) {
                        Some(typed) => Ok(AskResult::new(typed)),
                        None => refused("nobody answered"),
                    };
                    agent.servo.answer(&id, answer);
                });
            }
            unmet => {
                if let (Some(id), None) = &unmet {
                    self.with(id, |chat| chat.has_no_screen(self));
                }
                let problem = "an editor has no page, list, or question for this: use the terminal";
                self.servo.answer(&id, refused(problem));
            }
        }
    }

    // ---- Opening one ----

    fn open(
        self: &Arc<Self>,
        id: &Value,
        how: How,
        which: Which,
        cwd: PathBuf,
        given: Vec<acp::McpServer>,
    ) {
        let request = id.clone();
        self.answer_later(id, |agent| async move {
            if !cwd.is_absolute() {
                let problem = format!("{} is not a whole path", cwd.display());
                return Err(RpcError::with_code(INVALID_PARAMS, problem));
            }
            if let Which::Id(id) = &which {
                // The editor asks for one that it has open already, so it starts over.
                agent.leave(id.as_str()).await;
            }
            let into = Into::New { how, cwd };
            let given = servers::given(given);
            let (id, opened) = agent.reach(&request, which, Some(given), into).await?;
            agent.greet(&id, how, &opened).await
        });
    }

    /// Answer the call that opens a session, and then tell what the editor could not have
    /// understood before.
    fn answer_later<W>(self: &Arc<Self>, id: &Value, work: impl FnOnce(Arc<Self>) -> W)
    where
        W: Future<Output = Result<(String, acp::SessionReady), RpcError>> + Send + 'static,
    {
        let (agent, id) = (Arc::clone(self), id.clone());
        let work = work(Arc::clone(self));
        tokio::spawn(async move {
            match work.await {
                Ok((session, ready)) => {
                    agent.editor.answer(&id, Ok(ready));
                    agent.with(&session, |chat| chat.announce(&agent));
                }
                Err(error) => agent.editor.answer(&id, Err::<(), _>(for_opening(&error))),
            }
        });
    }

    /// Let go of the session `id` when it is open here, which goes on.
    async fn leave(&self, id: &str) {
        let Some(mut chat) = self.let_go(id) else {
            return;
        };
        chat.finish_all(self, &Ok(StopReason::Cancelled));
        if let Some(handle) = chat.handle {
            let _ = self.servo.ask(&CloseSession::new(handle)).await;
        }
    }

    /// Open a session, with whatever the owner is asked for first, and have its messages go
    /// `into` a chat. `request` is the editor's call that this is for.
    async fn reach(
        self: &Arc<Self>,
        request: &Value,
        which: Which,
        servers: Option<Vec<GivenServer>>,
        into: Into,
    ) -> Result<(String, OpenedSession), RpcError> {
        let into = Arc::new(into);
        let mut answers = Answers::default();
        loop {
            let open = OpenSession::new(which.clone())
                .with_answers(std::mem::take(&mut answers))
                .with_mcp_servers(servers.clone());
            let (then, opened) = oneshot::channel();
            let (agent, into) = (Arc::clone(self), Arc::clone(&into));
            let line = open.clone();
            self.servo
                .call_then(OpenSession::METHOD, &line, move |answer| {
                    let opening = answer.and_then(|answer| given::<Opening>(&answer));
                    let opening = opening.map(|opening| match opening {
                        Opening::Opened(opened) => {
                            let id = agent.take_in(&opened, &into, &open.mcp_servers);
                            Ok((id, opened))
                        }
                        Opening::Needs(need) => Err(Some(Box::new(need))),
                        _ => Err(None),
                    });
                    let _ = then.send(opening);
                });
            let lost = || RpcError::with_code(acp::INTERNAL, "Servo stopped");
            let need = match opened.await.map_err(|_| lost())?? {
                Ok(opened) => return Ok(opened),
                Err(need) => need.map(|need| *need),
            };
            match need {
                Some(Need::Trust(need)) => {
                    let accept = self.is_trusted(request, &need).await?;
                    answers =
                        Answers::default().with_trust(Some(TrustAnswer::new(accept, need.digest)));
                }
                Some(Need::StopOld(old)) => {
                    let runs = &old.running;
                    if runs.turn || runs.queued + runs.jobs + runs.agents + runs.slash > 0 {
                        let id = match &which {
                            Which::Id(id) => id.to_string(),
                            _ => "<id>".to_owned(),
                        };
                        return Err(RpcError::with_code(
                            acp::INTERNAL,
                            format!(
                                "This session is at work in Servo {}, which this version cannot \
                                 talk to. Wait until it is done, or run `servo session stop {id}`.",
                                old.version
                            ),
                        ));
                    }
                    answers = Answers::default().with_stop_old(true);
                }
                Some(Need::Provider) => {
                    return Err(RpcError::with_code(
                        acp::AUTH_REQUIRED,
                        "Servo has no provider yet. Run `servo` once in a terminal to set one up.",
                    ));
                }
                Some(Need::Locked(holder)) => {
                    let who = holder.pid.map_or_else(
                        || "Another process".to_owned(),
                        |pid| format!("Process {pid}"),
                    );
                    return Err(RpcError::with_code(
                        acp::INTERNAL,
                        format!(
                            "{who} has this session, such as a `servo run`. Try again once it ended."
                        ),
                    ));
                }
                _ => {
                    let problem = "The session needs something that an editor cannot ask for. \
                                   Open it in a terminal first.";
                    return Err(RpcError::with_code(acp::INTERNAL, problem));
                }
            }
        }
    }

    /// Ask the owner whether they trust a project. Only they can say so.
    async fn is_trusted(
        self: &Arc<Self>,
        request: &Value,
        need: &TrustNeed,
    ) -> Result<bool, RpcError> {
        if !self.has_forms() {
            return Err(RpcError::with_code(
                acp::INTERNAL,
                format!(
                    "The project {} is not trusted yet, and this editor cannot ask you. Look at \
                     what it brings, run `servo trust grant` in its folder, and try again.",
                    text::spelled(&need.root.display().to_string())
                ),
            ));
        }
        let about = acp::FormAbout::Request {
            request_id: request.clone(),
        };
        let answer = self.fill_in(about, asking::trust(need)).await;
        Ok(asking::trusted(answer))
    }

    /// Have what the session `opened` tells go `into` a chat. It gives the chat's ID back.
    fn take_in(
        self: &Arc<Self>,
        opened: &OpenedSession,
        into: &Into,
        servers: &Option<Vec<GivenServer>>,
    ) -> String {
        let handle = opened.handle.clone();
        let (id, whole) = {
            let mut chats = self.chats();
            let id = match into {
                Into::New { .. } => opened.id.to_string(),
                Into::Again(id) => id.clone(),
            };
            chats.handles.insert(handle.clone(), id.clone());
            let chat = match into {
                Into::Again(_) => chats.open.get_mut(&id),
                Into::New { how, cwd } => {
                    let mut chat = Chat::new(id.clone(), cwd.clone(), self.output());
                    if *how != How::Loaded {
                        chat.hold();
                    }
                    chats.open.insert(id.clone(), chat);
                    chats.open.get_mut(&id)
                }
            };
            if let Some(chat) = chat {
                chat.handle = Some(handle.clone());
                chat.servers.clone_from(servers);
            }
            (id, matches!(into, Into::Again(_)))
        };
        // One that is loaded is read whole first, which `greet` does.
        if !matches!(
            into,
            Into::New {
                how: How::Loaded,
                ..
            }
        ) {
            self.view(handle.clone(), whole);
        }
        let of = id.clone();
        self.call_in(&handle, &ReadModels::new(false), move |agent, offers| {
            agent.with(&of, |chat| {
                chat.menus.offers = offers.ok();
                chat.tell_options(agent);
            });
        });
        self.give(&handle, &id, servers);
        id
    }

    /// Give the session `handle` the MCP servers of this editor, in place of what it has from
    /// another, and say in the chat `id` what came of them.
    fn give(self: &Arc<Self>, handle: &str, id: &str, servers: &Option<Vec<GivenServer>>) {
        let Some(servers) = servers.clone() else {
            return;
        };
        let of = id.to_owned();
        self.call_in(handle, &GiveServers::new(servers), move |agent, given| {
            let said = match given {
                Ok(given) => servers::said(&given),
                Err(error) => {
                    let problem = text::for_editor(&error).message;
                    let problem = text::plain(&problem);
                    Some(format!(
                        "The editor's MCP servers cannot be used. {problem}"
                    ))
                }
            };
            if let Some(said) = said {
                agent.with(&of, |chat| chat.line(agent, &said));
            }
        });
    }

    /// Follow the conversation of the session `handle` from now on. What was said before is
    /// shown `whole`, or taken for known.
    fn view(self: &Arc<Self>, handle: String, whole: bool) {
        let open = ViewOpen::default();
        let of = handle.clone();
        self.call_in(&handle, &open, move |agent, moment| {
            agent.with_handle(&of, |chat| match moment {
                Ok(moment) => {
                    chat.show(agent, &moment.page.blocks, whole);
                    chat.go_on(agent, moment.queue);
                }
                Err(error) => {
                    let problem = text::for_editor(&error).message;
                    let problem = text::plain(&problem);
                    chat.line(
                        agent,
                        &format!("The conversation cannot be shown. {problem}"),
                    );
                }
            });
        });
    }

    /// Say what there is to say of a session that was opened, and answer the editor.
    async fn greet(
        self: &Arc<Self>,
        id: &str,
        how: How,
        opened: &OpenedSession,
    ) -> Result<(String, acp::SessionReady), RpcError> {
        if how == How::Loaded {
            self.replay(id, &opened.handle).await?;
        }
        let knows = self.with(id, Chat::once_known);
        if let Some(knows) = knows {
            let _ = tokio::time::timeout(MENUS_WAIT, knows).await;
        }
        let options = self.with(id, |chat| {
            if how != How::New {
                chat.name_folder(self);
            }
            for note in &opened.notes {
                chat.line(self, &text::plain(note));
            }
            for warning in &opened.warnings {
                let said = text::with_hint(&warning.message, Some(&warning.hint));
                chat.line(self, &text::plain(&said));
            }
            chat.options()
        });
        let ready = acp::SessionReady {
            session_id: (how == How::New).then(|| id.to_owned()),
            config_options: options.ok_or_else(|| unknown(id))?,
        };
        Ok((id.to_owned(), ready))
    }

    /// Tell the editor what was said in a session, before anything that is said now.
    async fn replay(self: &Arc<Self>, id: &str, handle: &str) -> Result<(), RpcError> {
        let ViewMoment { page, queue, .. } = self.ask_in(handle, &ViewOpen::default()).await?;
        let mut older = page.older;
        let waiting = page.waiting;
        let plan = page.plan;
        let mut pages: Vec<Vec<Block>> = vec![page.blocks];
        while older && pages.iter().map(Vec::len).sum::<usize>() < REPLAYED_MOST {
            let Some(first) = pages.last().and_then(|page| page.first()) else {
                break;
            };
            let read = ReadBlocks::new(BlocksFrom::Before(first.id)).with_limit(Some(VIEW_LIMIT));
            let page = self.ask_in(handle, &read).await?;
            if page.blocks.is_empty() {
                break;
            }
            older = page.older;
            pages.push(page.blocks);
        }
        self.with(id, |chat| {
            if older {
                let command = text::code(&format!("servo session resume {id}"));
                let line = format!("_Older messages are not shown here. {command} has them._");
                chat.line(self, &line);
            }
            // What still waits for the user is asked again, however long ago it was.
            let first = pages.last().and_then(|page| page.first());
            let first = first.map(|block| block.id.order());
            let before = |block: &Block| first.is_some_and(|first| block.id.order() < first);
            let waiting: Vec<_> = waiting.into_iter().filter(before).collect();
            chat.show(self, &waiting, true);
            for page in pages.iter().rev() {
                chat.show(self, page, true);
            }
            if let Some(plan) = plan {
                chat.plan(self, &plan);
            }
            chat.go_on(self, queue);
        });
        Ok(())
    }

    async fn list(&self, asked: acp::ListSessions) -> Result<acp::SessionList, RpcError> {
        let whole = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let cwd = asked.cwd.as_deref().map(whole);
        let mut after = asked.cursor.map(|cursor| SessionId::from(cursor.as_str()));
        let mut sessions = Vec::new();
        loop {
            let list = ListSessions::default()
                .with_cwd(asked.cwd.clone())
                .with_after(after.take())
                .with_limit(Some(LISTED.min(LIST_LIMIT)));
            let page = self.servo.ask(&list).await?;
            let last = page.sessions.last().map(|row| row.meta.id.clone());
            // Servo lists all of a checkout, and the editor shows one folder.
            let rows = page.sessions.into_iter().filter(|row| match &cwd {
                Some(cwd) => whole(Path::new(&row.meta.cwd)) == *cwd,
                None => true,
            });
            sessions.extend(rows.map(|row| acp::SessionInfo {
                session_id: row.meta.id.to_string(),
                cwd: row.meta.cwd,
                title: row.meta.title,
                updated_at: row.meta.updated_at,
            }));
            after = last.filter(|_| page.more);
            if after.is_none() || sessions.len() >= LISTED {
                break;
            }
        }
        Ok(acp::SessionList {
            sessions,
            next_cursor: after.map(|id| id.to_string()),
        })
    }

    // ---- A message ----

    fn prompt(self: &Arc<Self>, id: &Value, asked: acp::Prompt) -> Result<(), RpcError> {
        let message = prompt::message(asked.prompt);
        let session = asked.session_id;
        let later = self.with(&session, |chat| {
            for left_out in &message.left_out {
                chat.line(self, &format!("Not sent: {}.", text::plain(left_out)));
            }
            let number = chat.prompted(id.clone(), message.text.clone());
            let is_ready = chat.handle.is_some() && message.images.is_empty();
            if !is_ready {
                return Some((number, message));
            }
            chat.begin(self, number, message, Vec::new());
            None
        });
        let Some((number, message)) = later.ok_or_else(|| unknown(&session))? else {
            return Ok(());
        };
        let (agent, id) = (Arc::clone(self), id.clone());
        tokio::spawn(async move {
            let made = agent.make_ready(&id, &session, &message).await;
            agent.with(&session, |chat| match made {
                Ok(attachments) => chat.begin(&agent, number, message, attachments),
                Err(error) => chat.finish(&agent, number, Err(error)),
            });
        });
        Ok(())
    }

    /// Open the session `session` again if its host is gone, and give it the images of
    /// `message`.
    async fn make_ready(
        self: &Arc<Self>,
        request: &Value,
        session: &str,
        message: &prompt::Message,
    ) -> Result<Vec<AttachmentId>, RpcError> {
        let door = self.with(session, |chat| Arc::clone(&chat.door));
        let door = door.ok_or_else(|| unknown(session))?;
        let handle = {
            // Of two messages, only one opens the session.
            let _alone = door.lock().await;
            let state = self.with(session, |chat| (chat.handle.clone(), chat.servers.clone()));
            let (handle, servers) = state.ok_or_else(|| unknown(session))?;
            match handle {
                Some(handle) => handle,
                None => {
                    let which = Which::Id(SessionId::from(session));
                    let into = Into::Again(session.to_owned());
                    let reached = self.reach(request, which, servers, into).await;
                    reached.map_err(|error| for_opening(&error))?.1.handle
                }
            }
        };
        let mut attachments = Vec::new();
        for image in &message.images {
            let image = Attach::new(&image.name, &image.data_b64);
            attachments.push(self.ask_in(&handle, &image).await?.attachment_id);
        }
        Ok(attachments)
    }

    /// Show what `turn` changed when it `ran` a command, and how full the context is. Then
    /// give the prompts their `answers`.
    pub(crate) async fn after_turn(
        self: Arc<Self>,
        id: String,
        turn: TurnId,
        ran: bool,
        answers: Vec<(Value, Result<StopReason, RpcError>)>,
    ) {
        let handle = self.with(&id, |chat| chat.handle.clone()).flatten();
        if let Some(handle) = handle {
            let shown = async {
                if ran && let Some(entry) = self.changed(&handle, &turn).await {
                    self.with(&id, |chat| chat.entry(&self, entry));
                }
                if let Ok(context) = self.ask_in(&handle, &ReadContextUse::default()).await
                    && let (Some(used), Some(size)) = (context.used, context.window)
                {
                    let usage = acp::SessionUpdate::UsageUpdate { used, size };
                    self.with(&id, |chat| chat.emit(&self, vec![usage]));
                }
            };
            let _ = tokio::time::timeout(CHANGES_WAIT, shown).await;
        }
        for (id, outcome) in answers {
            answer(&self, &id, outcome);
        }
    }

    /// What `turn` changed, or nothing when that is nothing or not kept.
    async fn changed(&self, handle: &str, turn: &TurnId) -> Option<acp::ToolCall> {
        let view = ChangeView::OneTurn {
            turn_id: turn.clone(),
        };
        let set = self.ask_in(handle, &ReadChanges::new(view)).await.ok()?;
        if set.files.is_empty() {
            return None;
        }
        let mut diffs: Vec<Option<FileDiff>> = Vec::new();
        for file in 0..set.files.len().min(changes::FILES_MOST) {
            diffs.push(match set.only(file) {
                Some(one) => self.ask_in(handle, &ReadFileChanges::new(one)).await.ok(),
                None => None,
            });
        }
        Some(changes::entry(turn.as_str(), &set, &diffs))
    }
}

fn unknown(id: &str) -> RpcError {
    let problem = format!("no session {id} is open: load it first");
    RpcError::with_code(acp::NOT_FOUND, problem)
}

/// Why a session could not be opened, with the numbers that the protocol gives a meaning.
fn for_opening(error: &RpcError) -> RpcError {
    let own = [acp::AUTH_REQUIRED, INVALID_PARAMS].contains(&error.code) && error.data.is_none();
    if own {
        return error.clone();
    }
    let said = text::for_editor(error);
    match error.data.as_ref().map(|data| data.code) {
        Some(ErrorCode::NotFound) => RpcError::with_code(acp::NOT_FOUND, said.message),
        _ => said,
    }
}
