//! What a plugin asks of its session.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use servo_agent_core::sha256_hex;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::plugins::{
    AgentEnded, AgentStarted, Ask, AskModel, AskOwner, ContextMessage, ContextRead, Done,
    EditContext, LineRan, Log, ModelSaid, OwnerSaid, ReadContext, ReadStore, Rename, RunLine,
    SetStatus, StartAgent, StartTurn, StopAgent, StoreScope, Stored, TellAgent, TellModel,
    WaitForAgent, WriteStore,
};
use servo_agent_plugin_sdk::{
    ChildHandle, ChildSpec, ContextEdit, ContextOp, Error, LineOutcome, MsgId, NoticeKind,
    OwnChoice, OwnRequest, OwnTurn, PluginLine, QuestionReply, QuestionRequest, ReplyEnd, Result,
    SessionCtx, SessionOps, Told, Warning,
};
use tokio_util::sync::CancellationToken;

/// How long a line may take for which nothing is said, and the longest that can be said.
const LINE_TIME: Duration = Duration::from_secs(120);
const LINE_TIME_MOST: Duration = Duration::from_secs(60 * 60);

/// The most that a plugin keeps in one place.
const STORE_MOST: u64 = 16 * 1024 * 1024;

static LAST_LINE: AtomicU64 = AtomicU64::new(0);

/// Where the calls of one plugin go.
pub(super) struct Calls {
    pub(super) plugin: String,
    pub(super) ctx: SessionCtx,
    pub(super) servo_home: Option<PathBuf>,
    pub(super) project: PathBuf,
    /// Whether its lines have the commands of the session.
    pub(super) commands: bool,
}

/// Read `params` as what `A` carries.
pub(super) fn read<A: Ask>(params: Value) -> Result<A> {
    let params = match params {
        Value::Null => json!({}),
        params => params,
    };
    serde_json::from_value(params)
        .map_err(|error| Error::Invalid(format!("{} cannot be read: {error}", A::METHOD)))
}

macro_rules! answer {
    ($calls:ident, $method:expr, $params:expr, { $($ask:ty => $do:ident,)+ }) => {
        match $method {
            $(<$ask>::METHOD => {
                let asked = read::<$ask>($params)?;
                let reply: <$ask as Ask>::Reply = $calls.$do(asked).await?;
                Ok(json!(reply))
            })+
            other => Err(Error::Invalid(format!("Servo has no {other}"))),
        }
    };
}

impl Calls {
    /// Do what `method` says, and answer it. `status.set` and the calls that belong to a slash
    /// command are not answered here.
    pub(super) async fn answer(&self, method: &str, params: Value) -> Result<Value> {
        answer!(self, method, params, {
            StartTurn => start_turn,
            TellModel => tell_model,
            ReadContext => context,
            EditContext => edit_context,
            Rename => rename,
            Log => log,
            AskOwner => ask_owner,
            AskModel => ask_model,
            RunLine => run_line,
            StartAgent => start_agent,
            WaitForAgent => wait_for_agent,
            TellAgent => tell_agent,
            StopAgent => stop_agent,
            ReadStore => read_store,
            WriteStore => write_store,
        })
    }

    fn session(&self) -> Result<Arc<dyn SessionOps>> {
        let session = self.ctx.session();
        session.ok_or_else(|| Error::Invalid("the session is over".to_owned()))
    }

    async fn start_turn(&self, asked: StartTurn) -> Result<Done> {
        let cause = match asked.cause.trim() {
            "" => format!("the plugin {}", self.plugin),
            cause => cause.to_owned(),
        };
        let turn = OwnTurn::new(&self.plugin, cause, asked.text);
        self.session()?.start_turn(turn).await?;
        Ok(Done::default())
    }

    async fn tell_model(&self, asked: TellModel) -> Result<Done> {
        self.session()?
            .tell_model(Told::new(&self.plugin, asked.text))?;
        Ok(Done::default())
    }

    async fn context(&self, _asked: ReadContext) -> Result<ContextRead> {
        let session = self.session()?;
        let info = session.context().await?;
        let mut read = ContextRead::default();
        for entry in info.entries {
            let mut message = ContextMessage::default();
            message.text = session
                .context_text(std::slice::from_ref(&entry.id))
                .await?;
            message.id = entry.id.to_string();
            message.role = entry.role.into_owned();
            read.messages.push(message);
        }
        read.tokens = info.last_input_tokens;
        read.limit = info.limit;
        Ok(read)
    }

    async fn edit_context(&self, asked: EditContext) -> Result<Done> {
        let ids = asked.messages.into_iter().map(MsgId::new).collect();
        let no_op = || Error::Invalid("op is drop, summarize, pin, or unpin".to_owned());
        let op = asked.op.ok_or_else(no_op)?;
        // A pin with a text is one that a built-in plugin keeps.
        let text = asked.text.filter(|_| op == ContextOp::Summarize);
        let edit = ContextEdit::new(op, ids, text);
        self.session()?.edit_context(edit).await?;
        Ok(Done::default())
    }

    async fn rename(&self, asked: Rename) -> Result<Done> {
        self.session()?.rename(&asked.title).await?;
        Ok(Done::default())
    }

    async fn log(&self, asked: Log) -> Result<Done> {
        match asked.hint {
            Some(hint) => {
                let warning = Warning::new(self.ctx.redact(&asked.message), self.ctx.redact(&hint));
                self.session()?.warn_owner(&self.plugin, &warning).await?;
            }
            None => self.ctx.notice(NoticeKind::Feedback, &asked.message),
        }
        Ok(Done::default())
    }

    async fn ask_owner(&self, asked: AskOwner) -> Result<OwnerSaid> {
        let mut question = QuestionRequest::new(asked.question);
        question.title = Some(format!("The plugin {} asks", self.plugin));
        question = question.with_choices(asked.choices, asked.multiple);
        let mut said = OwnerSaid::default();
        match self.session()?.ask_owner(question).await? {
            Some(QuestionReply::Answered(text)) => {
                said.answered = true;
                said.text = Some(text);
            }
            Some(QuestionReply::AnsweredChoices { choices, context }) => {
                said.answered = true;
                said.choices = choices;
                said.text = context;
            }
            _ => {}
        }
        Ok(said)
    }

    async fn ask_model(&self, asked: AskModel) -> Result<ModelSaid> {
        let choice = match asked.model {
            Some(model) => OwnChoice::Named(model),
            None => {
                let model = self.ctx.info().model;
                let none = || Error::Invalid("the session has no model yet".to_owned());
                OwnChoice::Beside(model.ok_or_else(none)?)
            }
        };
        let model = self.session()?.own_model(&choice)?;
        let mut request = OwnRequest::new(&self.plugin, asked.instructions, asked.input)
            .with_schema(asked.schema);
        if let Some(most) = asked.max_output_tokens {
            request = request.with_max_output_tokens(most);
        }
        let reply = model.ask(request).await?;
        let asked = model.model();
        let mut said = ModelSaid::default();
        said.text = reply.text;
        said.complete = reply.end == ReplyEnd::Complete;
        said.model = format!("{}/{}", asked.provider, asked.model);
        said.cost_micros = reply.cost_micros;
        Ok(said)
    }

    async fn run_line(&self, asked: RunLine) -> Result<LineRan> {
        let none = || Error::Invalid("this session has no folder for the plugin".to_owned());
        let own = self.ctx.plugin_dir().ok_or_else(none)?;
        let number = LAST_LINE.fetch_add(1, Ordering::Relaxed);
        let own = own.join(format!("line-{}-{number}", std::process::id()));
        let cannot = |error: std::io::Error| Error::Other(format!("no folder for a line: {error}"));
        files::private_dir(&own).map_err(cannot)?;
        let own = std::fs::canonicalize(&own).map_err(cannot)?;
        let limit = asked.timeout_s.map_or(LINE_TIME, Duration::from_secs);
        let line = PluginLine::new(
            &self.plugin,
            asked.line,
            asked.about,
            &own,
            limit.min(LINE_TIME_MOST),
        )
        .with_input(asked.input)
        .with_commands(self.commands);
        let cancel = CancellationToken::new();
        let _stops = cancel.clone().drop_guard();
        let outcome = self.session()?.run_line(line, &cancel).await;
        let _ = std::fs::remove_dir_all(&own);
        let mut ran = LineRan::default();
        match outcome? {
            LineOutcome::Ran(done) => {
                ran.exit_code = done.status.code;
                ran.stdout = done.stdout;
                ran.stderr = done.stderr;
                ran.cut = done.cut;
                ran.problem = done.stopped;
            }
            LineOutcome::Refused(why) => ran.problem = Some(why),
            _ => ran.problem = Some("it was called off".to_owned()),
        }
        Ok(ran)
    }

    async fn agent(&self, id: &str) -> Result<Arc<dyn ChildHandle>> {
        let agent = self.session()?.agent(id).await?;
        agent.ok_or_else(|| Error::Invalid(format!("there is no agent {id}")))
    }

    async fn start_agent(&self, asked: StartAgent) -> Result<AgentStarted> {
        let mut spec = ChildSpec::new(asked.task);
        spec.label = asked.label;
        spec.model = asked.model;
        spec.instructions = asked.instructions;
        spec.read_only = asked.read_only;
        let agent = self.session()?.start_child(spec).await?;
        let mut started = AgentStarted::default();
        started.id = agent.info().await.id;
        Ok(started)
    }

    async fn wait_for_agent(&self, asked: WaitForAgent) -> Result<AgentEnded> {
        let outcome = self.agent(&asked.id).await?.wait().await?;
        let mut ended = AgentEnded::default();
        ended.state = match json!(outcome.info.state) {
            Value::String(state) => state,
            other => other.to_string(),
        };
        ended.answer = outcome.answer;
        Ok(ended)
    }

    async fn tell_agent(&self, asked: TellAgent) -> Result<Done> {
        self.agent(&asked.id).await?.send(&asked.text).await?;
        Ok(Done::default())
    }

    async fn stop_agent(&self, asked: StopAgent) -> Result<Done> {
        self.agent(&asked.id).await?.stop().await?;
        Ok(Done::default())
    }

    /// The file for `scope`. Commands can write to none of these places.
    fn store(&self, scope: StoreScope) -> Result<PathBuf> {
        let none = || Error::Invalid("there is no place to keep this".to_owned());
        if scope == StoreScope::Session {
            return Ok(self.ctx.plugin_dir().ok_or_else(none)?.join("store.json"));
        }
        let home = self.servo_home.as_deref().ok_or_else(none)?;
        let own = home.join("plugin-data").join(&self.plugin);
        Ok(match scope {
            StoreScope::Project => {
                let project = sha256_hex(project_name(&self.project).as_bytes());
                own.join("projects").join(format!("{project}.json"))
            }
            _ => own.join("user.json"),
        })
    }

    async fn read_store(&self, asked: ReadStore) -> Result<Stored> {
        let file = self.store(asked.scope)?;
        let mut stored = Stored::default();
        stored.value = kept(&file)?.remove(&asked.key);
        Ok(stored)
    }

    async fn write_store(&self, asked: WriteStore) -> Result<Done> {
        let file = self.store(asked.scope)?;
        let cannot = |error: std::io::Error| Error::Other(format!("it cannot be kept: {error}"));
        if let Some(folder) = file.parent() {
            files::private_dir(folder).map_err(cannot)?;
        }
        // Two sessions can write to the same place.
        let _lock =
            files::lock(&file.with_extension("lock"), Duration::from_secs(5)).map_err(cannot)?;
        let mut kept = kept(&file)?;
        match asked.value {
            Some(value) => kept.insert(asked.key, value),
            None => kept.remove(&asked.key),
        };
        let text = Value::Object(kept).to_string();
        if text.len() as u64 > STORE_MOST {
            return Err(Error::Invalid(
                "a plugin keeps at most 16 MiB in one place".to_owned(),
            ));
        }
        files::replace(&file, text.as_bytes()).map_err(cannot)?;
        Ok(Done::default())
    }
}

fn project_name(project: &Path) -> String {
    project.to_string_lossy().into_owned()
}

fn kept(file: &Path) -> Result<Map<String, Value>> {
    let kept = files::read_json(file, STORE_MOST)
        .map_err(|error| Error::Other(format!("what was kept cannot be read: {error}")))?;
    Ok(kept.unwrap_or_default())
}

/// The name of the call that only changes what this process holds.
pub(super) const STATUS: &str = <SetStatus as Ask>::METHOD;

#[cfg(test)]
mod tests;
