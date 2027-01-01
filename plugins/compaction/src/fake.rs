//! A session that holds a context, to compact against.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    ChildSpec, ContextEdit, ContextEntry, ContextInfo, Error, EventStream, HookOutcome,
    HookPayload, HookPoint, ModelInfo, MsgId, ReplyEnd, Result, SessionDriver, SessionId,
    SessionOps, SessionRef, SessionSnapshot, Spawned, SummarizerReply, SummarizerRequest, TurnId,
    TurnOutcome, Usage, Warning,
};

/// What the summarizer does when it is asked.
#[derive(Clone)]
pub(crate) enum Summarizer {
    Answers(String),
    /// An answer that did not finish: cut off, or interrupted.
    EndsEarly(String, servo_agent_plugin_sdk::ReplyEnd),
    Fails(String),
    /// Fails this many times, then behaves like the next summarizer.
    Failures(usize, String, Box<Summarizer>),
    /// Never answers, to exercise the plugin's own attempt timeout.
    Pending,
    /// Answers after a moment, so requests that may be out together are.
    Slowly(String),
    /// Whatever this says for the text it was given.
    By(Arc<dyn Fn(&str) -> Summarizer + Send + Sync>),
}

pub(crate) struct Fake {
    pub info: Mutex<ContextInfo>,
    pub summarizer: Mutex<Summarizer>,
    pub refuses_edit: Option<String>,
    /// What `fire_hook` answers at `pre_compaction`; other points continue.
    pub pre_verdict: HookOutcome,
    /// The `pre_compaction` hook never ends.
    pub pre_stalls: bool,
    /// The `post_compaction` hook never ends.
    pub post_stalls: bool,
    pub asked: Mutex<Vec<SummarizerRequest>>,
    /// How many requests are out now, and the most that ever were.
    pub out: Mutex<(usize, usize)>,
    pub edits: Mutex<Vec<ContextEdit>>,
    /// What was logged, by its code and its message.
    pub logged: Mutex<Vec<(String, String)>>,
    pub hooks: Mutex<Vec<HookPayload>>,
    /// How many committed edits were present when `post_compaction` fired.
    pub post_edit_counts: Mutex<Vec<usize>>,
}

impl Fake {
    pub(crate) fn new(info: ContextInfo, summarizer: Summarizer) -> Arc<Self> {
        Arc::new(Self {
            info: Mutex::new(info),
            summarizer: Mutex::new(summarizer),
            refuses_edit: None,
            pre_verdict: HookOutcome::Continue,
            pre_stalls: false,
            post_stalls: false,
            asked: Mutex::new(Vec::new()),
            out: Mutex::new((0, 0)),
            edits: Mutex::new(Vec::new()),
            logged: Mutex::new(Vec::new()),
            hooks: Mutex::new(Vec::new()),
            post_edit_counts: Mutex::new(Vec::new()),
        })
    }

    /// Every hook point this fake was asked, in order.
    pub(crate) fn hook_points(&self) -> Vec<servo_agent_plugin_sdk::HookPoint> {
        self.hooks.lock().unwrap().iter().map(|p| p.point).collect()
    }
}

pub(crate) fn entry(id: &str, role: &'static str, bytes: usize) -> ContextEntry {
    ContextEntry::new(id, role, bytes)
}

/// An assistant message that called a tool: part of the work, not an answer.
pub(crate) fn call(id: &str, bytes: usize) -> ContextEntry {
    entry(id, "assistant", bytes).with_tool_calls(true)
}

/// Two finished turns of real work and a last turn:
/// q1 [w w] a1 | q2 [w] a2 | q3 a3.
pub(crate) fn working_conversation() -> ContextInfo {
    conversation().with_entries(vec![
        entry("msg_1", "user", 100),
        call("msg_2", 20_000),
        call("msg_3", 10_000),
        entry("msg_4", "assistant", 200),
        entry("msg_5", "user", 100),
        call("msg_6", 30_000),
        entry("msg_7", "assistant", 200),
        entry("msg_8", "user", 100),
        entry("msg_9", "assistant", 100),
    ])
}

/// q1 a1 q2 a2 | q3 a3: the last turn is `msg_5` and `msg_6`.
pub(crate) fn conversation() -> ContextInfo {
    ContextInfo::default()
        .with_entries(vec![
            entry("msg_1", "user", 100),
            entry("msg_2", "assistant", 900),
            entry("msg_3", "user", 100),
            entry("msg_4", "assistant", 800),
            entry("msg_5", "user", 50),
            entry("msg_6", "assistant", 60),
        ])
        .with_last_input_tokens(Some(7000))
        .with_limit(Some(8000))
}

#[async_trait]
impl SessionRef for Fake {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Fake {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        panic!("a compaction starts no session")
    }

    async fn ask_summarizer(&self, request: SummarizerRequest) -> Result<SummarizerReply> {
        let input = request.input.clone();
        self.asked.lock().unwrap().push(request);
        {
            let mut out = self.out.lock().unwrap();
            out.0 += 1;
            out.1 = out.1.max(out.0);
        }
        let behaviour = {
            let mut summarizer = self.summarizer.lock().unwrap();
            match &mut *summarizer {
                Summarizer::Failures(remaining, reason, then) if *remaining > 0 => {
                    *remaining -= 1;
                    Summarizer::Fails(reason.clone())
                }
                Summarizer::Failures(_, _, then) => {
                    *summarizer = (**then).clone();
                    summarizer.clone()
                }
                Summarizer::By(answer) => answer(&input),
                other => other.clone(),
            }
        };
        let complete = |reply| {
            Ok(SummarizerReply::new(
                reply,
                ReplyEnd::Complete,
                Usage::default(),
            ))
        };
        let answer = match behaviour {
            Summarizer::Answers(reply) => complete(reply),
            Summarizer::EndsEarly(reply, end) => {
                Ok(SummarizerReply::new(reply, end, Usage::default()))
            }
            Summarizer::Fails(message) => Err(Error::Other(message)),
            Summarizer::Slowly(reply) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                complete(reply)
            }
            Summarizer::Pending => std::future::pending().await,
            Summarizer::Failures(..) | Summarizer::By(_) => unreachable!("resolved above"),
        };
        self.out.lock().unwrap().0 -= 1;
        answer
    }

    async fn context(&self) -> Result<ContextInfo> {
        let mut info = self.info.lock().unwrap().clone();
        info.edits.extend(self.edits.lock().unwrap().clone());
        Ok(info)
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        if let Some(message) = &self.refuses_edit {
            return Err(Error::Invalid(message.clone()));
        }
        self.edits.lock().unwrap().push(edit);
        Ok(())
    }

    async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()> {
        let logged = (code.to_owned(), warning.message.clone());
        self.logged.lock().unwrap().push(logged);
        Ok(())
    }

    async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
        let entries = self.info.lock().unwrap().entries.clone();
        Ok(ids
            .iter()
            .map(|id| match entries.iter().find(|entry| entry.id == *id) {
                Some(entry) if entry.bytes > 1_000 => {
                    format!("[{id}] {} end of {id}\n", "é".repeat(entry.bytes / 2))
                }
                _ => format!("[{id}] text of {id}\n"),
            })
            .collect())
    }

    async fn fire_hook(&self, payload: HookPayload) -> HookOutcome {
        let verdict = match payload.point {
            servo_agent_plugin_sdk::HookPoint::PreCompaction => self.pre_verdict.clone(),
            servo_agent_plugin_sdk::HookPoint::PostCompaction => {
                let committed = self.edits.lock().unwrap().len();
                self.post_edit_counts.lock().unwrap().push(committed);
                HookOutcome::Continue
            }
            _ => HookOutcome::Continue,
        };
        let stalls = self.post_stalls && payload.point == HookPoint::PostCompaction
            || self.pre_stalls && payload.point == HookPoint::PreCompaction;
        self.hooks.lock().unwrap().push(payload);
        if stalls {
            std::future::pending::<()>().await;
        }
        verdict
    }
}

#[async_trait]
impl SessionDriver for Fake {
    async fn ask(&self, _: &str) -> Result<String> {
        Err(Error::Other("no asking".to_owned()))
    }

    async fn send(&self, _: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("no sending".to_owned()))
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Err(Error::Other("no events".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Other("no snapshot".to_owned()))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Other("no turn".to_owned()))
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        Err(Error::Other("no switching".to_owned()))
    }
}
