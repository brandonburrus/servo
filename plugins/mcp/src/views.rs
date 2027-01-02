//! The pages that tools bring, which an app shows in the conversation, and what they ask.
//!
//! The contract is `spec/tech/canvases.md#views-of-mcp-servers`.

mod allowed;
pub(crate) mod apps;
mod store;

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher as _, RandomState};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::model::{CallToolResult, Tool};
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::connection::{
    AllowMcpViewSites, CallFromMcpView, McpViewAnswered, McpViewFacts, McpViewPage, McpViewSites,
    McpViews, PinMcpView, ReadForMcpView, ReadMcpView,
};
use servo_agent_plugin_sdk::protocol::{AskingView, SessionId};
use servo_agent_plugin_sdk::view::McpViewNews;
use servo_agent_plugin_sdk::{
    CanvasLink, Error, Invocation, LineOutcome, PluginLine, Result, SessionCtx, SessionMcpViews,
    Told, WorkOrigin,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::command::Called;
use crate::connection::Server;
use crate::error::McpError;
use crate::escape::escape_line;
use crate::plugin::Hub;
use allowed::Allowed;
use store::{Given, Store};

/// How long a server has to send a page while the model waits for the answer.
const PAGE_WITHIN: Duration = Duration::from_secs(5);

/// How many calls a view has at once, and in a minute.
const CALLS_AT_ONCE: usize = 4;
const CALLS_A_MINUTE: usize = 60;

/// The same for what it reads, which asks nobody.
const READS_AT_ONCE: usize = 16;
const READS_A_MINUTE: usize = 240;

/// The most bytes that a view gives one call. They are on a command line.
const ARGUMENTS_MOST: usize = 100 * 1024;

/// How much longer than the call itself its command may take.
const AROUND_A_CALL: Duration = Duration::from_secs(30);

/// Names the call of a view to the command that makes it.
const CALL_ENV: &str = "SERVO_MCP_VIEW_CALL";

/// The most characters of a title, which is the server's own text.
const TITLE_MOST: usize = 60;

/// A call of a view that is on its way through the owner's rules.
struct Waiting {
    server: String,
    tool: String,
    /// Its command has begun. No other one is taken for it.
    is_taken: bool,
    result: Option<CallToolResult>,
}

/// The command that makes the call of a view.
pub(crate) struct OfView {
    token: String,
    pub(crate) tool: String,
}

/// What a view asks for, each at its own pace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ask {
    Call,
    Read,
}

/// Which view of which session asks.
type Asker = (SessionId, String, Ask);

#[derive(Default)]
struct Calls {
    waiting: HashMap<String, Waiting>,
    /// When each view asked in the last minute, and how much of it is not answered yet.
    paces: HashMap<Asker, (VecDeque<Instant>, usize)>,
}

/// The views of the sessions of this plugin. It stays when a reload registers the rest again.
pub(crate) struct Views {
    link: CanvasLink,
    hub: Arc<Hub>,
    allowed: Allowed,
    stores: Mutex<HashMap<SessionId, Arc<Mutex<Store>>>>,
    calls: Mutex<Calls>,
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

fn told(error: &McpError) -> Error {
    Error::Invalid(error.problem().to_owned())
}

/// `text` for one word of a command line.
fn quoted(text: &str) -> String {
    let is_plain = |it: u8| it.is_ascii_alphanumeric() || b"-_./".contains(&it);
    if !text.is_empty() && text.bytes().all(is_plain) {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// A server's title in one short line, without what could pass for the end of a quote in the
/// texts that it stands in.
fn title_of(server: &Server, tool: &Tool, uri: &str) -> String {
    let offers = server.offers();
    let page = offers.resources.iter().find(|it| it.uri == uri);
    let annotated = tool.annotations.as_ref().and_then(|it| it.title.as_deref());
    let named = [
        page.and_then(|it| it.title.as_deref()),
        tool.title.as_deref(),
        annotated,
        page.map(|it| it.name.as_str()),
    ];
    let clean = |text: &str| {
        let text: String = escape_line(text)
            .chars()
            .filter(|it| it.is_alphanumeric() || " -_.,&/()+#%".contains(*it))
            .take(TITLE_MOST)
            .collect();
        text.trim().to_owned()
    };
    let mut titles = named.into_iter().flatten().map(clean);
    titles.find(|it| !it.is_empty()).unwrap_or_else(|| {
        // A tool has at least a name, such as `list_errors`.
        let words = clean(&tool.name.replace(['_', '-'], " "));
        let mut letters = words.chars();
        let first = letters.next().map(|it| it.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    })
}

/// `value` with every text in it redacted.
fn redacted(ctx: &SessionCtx, value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(ctx.redact(&text)),
        Value::Array(all) => all.into_iter().map(|it| redacted(ctx, it)).collect(),
        Value::Object(all) => {
            let all = all.into_iter().map(|(key, it)| (key, redacted(ctx, it)));
            Value::Object(all.collect())
        }
        other => other,
    }
}

/// One thing that a view asked for, until it is answered or nobody waits for it any more.
struct Out<'a> {
    views: &'a Views,
    asker: Asker,
}

impl Drop for Out<'_> {
    fn drop(&mut self) {
        let mut calls = locked(&self.views.calls);
        if let Some((_, out)) = calls.paces.get_mut(&self.asker) {
            *out -= 1;
        }
    }
}

/// What the call of a view holds while it is made.
struct Holds<'a> {
    views: &'a Views,
    token: String,
    own: PathBuf,
}

impl Drop for Holds<'_> {
    fn drop(&mut self) {
        locked(&self.views.calls).waiting.remove(&self.token);
        let _ = std::fs::remove_dir_all(&self.own);
    }
}

impl Views {
    pub(crate) fn new(link: CanvasLink, hub: Arc<Hub>, home: Option<&Path>) -> Self {
        Self {
            link,
            hub,
            allowed: Allowed(home.map(|home| home.join("mcp").join("view-sites.json"))),
            stores: Mutex::default(),
            calls: Mutex::default(),
        }
    }

    fn store(&self, ctx: &SessionCtx) -> Result<Arc<Mutex<Store>>> {
        let mut stores = locked(&self.stores);
        if let Some(store) = stores.get(ctx.session_id()) {
            return Ok(Arc::clone(store));
        }
        let none = || Error::Invalid("this session keeps nothing, so it has no views".to_owned());
        let folder = ctx.plugin_dir().ok_or_else(none)?.join("views");
        let store = Store::open(ctx.session_id(), folder)?;
        let store = Arc::new(Mutex::new(store));
        stores.insert(ctx.session_id().clone(), Arc::clone(&store));
        Ok(store)
    }

    fn changed(&self, store: &Mutex<Store>) {
        let pinned = locked(store).pinned();
        for surface in self.link.surfaces() {
            surface.mcp_views(&pinned);
        }
    }

    fn server(&self, name: &str) -> Result<Arc<Server>> {
        let setup = self.hub.used();
        let server = setup.and_then(|setup| setup.connections.get(name));
        let server = server.filter(|server| server.entry().approved);
        server.ok_or_else(|| Error::Invalid(format!("the MCP server {name} is not there")))
    }

    /// What `invocation` calls of `server` for a view, when it is the one command that does.
    pub(crate) fn taken(&self, invocation: &Invocation, server: &str) -> Option<OfView> {
        let token = invocation.env.get(CALL_ENV)?;
        let mut calls = locked(&self.calls);
        let waiting = calls.waiting.get_mut(token);
        let waiting = waiting.filter(|it| it.server == server && !it.is_taken)?;
        waiting.is_taken = true;
        Some(OfView {
            token: token.clone(),
            tool: waiting.tool.clone(),
        })
    }

    /// Hand `result` to the view that waits for it.
    pub(crate) fn hand(&self, of: &OfView, result: &CallToolResult) {
        if let Some(waiting) = locked(&self.calls).waiting.get_mut(&of.token) {
            waiting.result = Some(result.clone());
        }
    }

    /// Show the page that came with a call of `tool`, and say what the model is told of it.
    pub(crate) async fn came(
        &self,
        invocation: &Invocation,
        server: &Server,
        called: &Called,
    ) -> Option<String> {
        let Called {
            tool,
            arguments,
            result,
        } = called;
        let uri = apps::page_of(tool)?;
        if !self.link.is_offered() || result.is_error == Some(true) {
            return None;
        }
        let session = invocation.session.as_ref()?;
        let is_owners = !matches!(
            session.work_origin(),
            Some(WorkOrigin::Agent | WorkOrigin::Nested)
        );
        if !is_owners || session.only_command().is_some() {
            return None;
        }
        let ctx = session.plugin_ctx(crate::ID)?;
        let title = title_of(server, tool, uri);
        let facts = McpViewFacts::new("", server.name(), tool.name.as_ref(), title);
        let json = |value| redacted(&ctx, value);
        let given = Given {
            arguments: match json(Value::Object(arguments.clone())) {
                Value::Object(arguments) => arguments,
                _ => Map::new(),
            },
            result: json(serde_json::to_value(result).ok()?),
            tool: json(serde_json::to_value(tool).ok()?),
        };
        let kept = self.store(&ctx).and_then(|store| {
            let facts = locked(&store).add(facts, uri, &given)?;
            Ok((store, facts))
        });
        let (store, facts) = match kept {
            Ok(kept) => kept,
            Err(error) => {
                tracing::warn!(target: "servo_mcp", "a view was not kept: {}", error.message());
                return None;
            }
        };
        let page = self.fetched(&ctx, &store, &facts.id, server);
        let is_there = tokio::time::timeout(PAGE_WITHIN, page).await;
        let title = facts.title.clone();
        let is_pinned = locked(&store).is_pinned(&facts.server, &facts.tool);
        ctx.record(McpViewNews::KIND, json!(McpViewNews::Shown(facts)));
        if is_pinned {
            self.changed(&store);
        }
        // Without a page there is a line that the owner can try it again from, and nothing to see.
        matches!(is_there, Ok(Ok(()))).then(|| {
            format!(
                "The user sees this as the view \"{title}\" in the conversation, so there is no \
                 need to repeat all of it.\n"
            )
        })
    }

    /// Have the page of the view `id` from `server`.
    async fn fetched(
        &self,
        ctx: &SessionCtx,
        store: &Mutex<Store>,
        id: &str,
        server: &Server,
    ) -> Result<()> {
        let uri = locked(store).get(id)?.uri.clone();
        let answer = server.read(&uri).await.map_err(|error| told(&error))?;
        let mut page = apps::read(&answer.contents).map_err(Error::Invalid)?;
        page.html = ctx.redact(&page.html);
        locked(store).paged(id, page)
    }

    /// What the owner said of `sites`, when they need to say it at all.
    fn asked_for(&self, store: &Store, server: &str, mut sites: McpViewSites) -> McpViewSites {
        let all = every(&sites);
        let digest = self.server(server).ok().map(|it| digest_of(&it));
        sites.is_allowed = match digest {
            Some(digest) if self.allowed.has(&digest, &all) => Some(true),
            _ if store.is_refused(server, &all) => Some(false),
            _ => None,
        };
        sites
    }

    /// Let a view ask once more, or say why not.
    fn pace(&self, asker: Asker) -> Result<Out<'_>> {
        let (at_once, a_minute, what) = match asker.2 {
            Ask::Call => (CALLS_AT_ONCE, CALLS_A_MINUTE, "calls"),
            Ask::Read => (READS_AT_ONCE, READS_A_MINUTE, "reads"),
        };
        let mut calls = locked(&self.calls);
        let (times, out) = calls.paces.entry(asker.clone()).or_default();
        while times
            .front()
            .is_some_and(|it| it.elapsed() > Duration::from_secs(60))
        {
            times.pop_front();
        }
        if *out >= at_once {
            let why = format!("a view has at most {at_once} {what} at once");
            return Err(Error::Invalid(why));
        }
        if times.len() >= a_minute {
            let why = format!("a view has at most {a_minute} {what} in a minute");
            return Err(Error::Invalid(why));
        }
        times.push_back(Instant::now());
        *out += 1;
        Ok(Out { views: self, asker })
    }

    /// Run `line` as the owner's rules let it, and give what the server answered.
    async fn made(
        &self,
        ctx: &SessionCtx,
        view: &McpViewFacts,
        call: &CallFromMcpView,
        line: PluginLine,
        token: &str,
    ) -> Result<CallToolResult> {
        let gone = || Error::Invalid("the session is not there any more".to_owned());
        let session = ctx.session().ok_or_else(gone)?;
        let line = line
            .with_env(vec![(CALL_ENV.to_owned(), token.to_owned())])
            .with_commands(true)
            .with_view(Some(AskingView::new(&view.title, &view.server)));
        let ran = session.run_line(line, &CancellationToken::new()).await?;
        let result = {
            let mut calls = locked(&self.calls);
            let waiting = calls.waiting.get_mut(token);
            waiting.and_then(|it| it.result.take())
        };
        match (result, ran) {
            (_, LineOutcome::Refused(why)) => Err(Error::Invalid(why)),
            (Some(result), _) => Ok(result),
            (None, LineOutcome::Ran(ran)) => {
                let said = ran.stderr.lines().next().unwrap_or_default();
                let said = said.strip_prefix("error: ").unwrap_or(said);
                Err(Error::Invalid(match said {
                    "" => format!("{} did not run", call.tool),
                    said => said.to_owned(),
                }))
            }
            _ => Err(Error::Invalid(format!("{} was called off", call.tool))),
        }
    }
}

fn digest_of(server: &Server) -> String {
    server.entry().def.definition_sha256().to_string()
}

fn every(sites: &McpViewSites) -> Vec<String> {
    let mut all = sites.connect.clone();
    all.extend(sites.resources.iter().cloned());
    all
}

/// 128 bits that nobody can guess.
fn token() -> String {
    let random = || RandomState::new().hash_one(0);
    format!("{:016x}{:016x}", random(), random())
}

#[async_trait]
impl SessionMcpViews for Views {
    fn list(&self, ctx: &SessionCtx) -> Result<McpViews> {
        let store = self.store(ctx)?;
        let pinned = locked(&store).pinned();
        Ok(pinned)
    }

    async fn read(&self, ctx: &SessionCtx, asked: ReadMcpView) -> Result<McpViewPage> {
        let store = self.store(ctx)?;
        let (server, is_there) = {
            let store = locked(&store);
            let kept = store.get(&asked.id)?;
            (kept.facts.server.clone(), kept.page.is_some())
        };
        if !is_there {
            let server = self.server(&server)?;
            self.fetched(ctx, &store, &asked.id, &server).await?;
        }
        let store = locked(&store);
        let kept = store.get(&asked.id)?.clone();
        let given = store.given(&asked.id)?;
        let mut page = McpViewPage::default();
        page.html = store.html(&kept.page.unwrap_or_default())?;
        page.arguments = given.arguments;
        page.result = given.result;
        page.tool = given.tool;
        page.prefers_border = kept.prefers_border;
        if !kept.sites.is_empty() {
            page.sites = Some(self.asked_for(&store, &server, kept.sites));
        }
        Ok(page)
    }

    fn allow_sites(&self, ctx: &SessionCtx, said: &AllowMcpViewSites) -> Result<()> {
        let store = self.store(ctx)?;
        let mut store = locked(&store);
        let kept = store.get(&said.id)?;
        let (server, sites) = (kept.facts.server.clone(), every(&kept.sites));
        if said.is_allowed {
            let digest = digest_of(&*self.server(&server)?);
            self.allowed.add(&digest, &sites)?;
        }
        store.refuse(&server, &sites, !said.is_allowed)
    }

    async fn call(&self, ctx: &SessionCtx, call: CallFromMcpView) -> Result<McpViewAnswered> {
        let view = {
            let store = self.store(ctx)?;
            let store = locked(&store);
            store.get(&call.id)?.facts.clone()
        };
        let server = self.server(&view.server)?;
        let tools = server.tools().await.map_err(|error| told(&error))?;
        let tool = tools.iter().find(|tool| tool.name == call.tool);
        let tool = tool.ok_or_else(|| {
            Error::Invalid(format!(
                "the server has no tool {}",
                escape_line(&call.tool)
            ))
        })?;
        if !apps::is_for_view(tool) {
            let why = format!("{} is only for the model", escape_line(&call.tool));
            return Err(Error::Invalid(why));
        }
        let command = server.entry().def.command_name();
        let mut line = format!("{command} {}", quoted(&call.tool));
        if !call.arguments.is_empty() {
            let arguments = Value::Object(call.arguments.clone()).to_string();
            if arguments.len() > ARGUMENTS_MOST {
                return Err(Error::Invalid("a view gives at most 100 KB".to_owned()));
            }
            line = format!("{line} --json {}", quoted(&arguments));
        }
        let asker = (ctx.session_id().clone(), view.id.clone(), Ask::Call);
        let out = self.pace(asker)?;
        let token = token();
        // Commands can see the name of this folder, so it is not the token.
        let own = ctx
            .plugin_dir()
            .unwrap_or_default()
            .join("calls")
            .join(self::token());
        let holds = Holds {
            views: self,
            token: token.clone(),
            own: own.clone(),
        };
        let waiting = Waiting {
            server: view.server.clone(),
            tool: call.tool.clone(),
            is_taken: false,
            result: None,
        };
        locked(&self.calls).waiting.insert(token.clone(), waiting);
        files::private_dir(&own)
            .and_then(|()| own.canonicalize())
            .map_err(|error| Error::Other(format!("the call cannot be made: {error}")))
            .map(|own| {
                let about = format!("Asked by the view {}", view.title);
                let limit = server.entry().def.call_timeout() + AROUND_A_CALL;
                PluginLine::new(crate::ID, line, about, own, limit)
            })
            .map(|line| (line, holds, out))
            .map(|(line, holds, out)| async move {
                let made = self.made(ctx, &view, &call, line, &token).await;
                drop((holds, out));
                // One that only reads can come every few seconds, and changes nothing.
                if crate::command::may_change(tool) {
                    let problem = made.as_ref().err().map(|it| it.message().to_owned());
                    let called = McpViewNews::Called {
                        title: view.title,
                        server: view.server,
                        tool: call.tool,
                        problem,
                    };
                    ctx.record(McpViewNews::KIND, json!(called));
                }
                let result = serde_json::to_value(made?);
                let result = result.map_err(|error| Error::Other(error.to_string()))?;
                Ok(McpViewAnswered::new(redacted(ctx, result)))
            })?
            .await
    }

    async fn fetch(&self, ctx: &SessionCtx, asked: ReadForMcpView) -> Result<McpViewAnswered> {
        let server = {
            let store = self.store(ctx)?;
            let store = locked(&store);
            store.get(&asked.id)?.facts.server.clone()
        };
        let asker = (ctx.session_id().clone(), asked.id, Ask::Read);
        let _out = self.pace(asker)?;
        let answer = self.server(&server)?.read(&asked.uri).await;
        let answer = serde_json::to_value(answer.map_err(|error| told(&error))?);
        let answer = answer.map_err(|error| Error::Other(error.to_string()))?;
        Ok(McpViewAnswered::new(redacted(ctx, answer)))
    }

    fn pin(&self, ctx: &SessionCtx, asked: &PinMcpView) -> Result<()> {
        let store = self.store(ctx)?;
        let changed = locked(&store).pin(&asked.id, asked.is_pinned)?;
        let Some(view) = changed else {
            return Ok(());
        };
        self.changed(&store);
        let (title, server) = (&view.title, escape_line(&view.server));
        let text = if asked.is_pinned {
            format!(
                "The user pinned the view \"{title}\", from `mcp-{server} {}`, above the message \
                 field, so they always see it. When what it shows has changed, run that command \
                 again: the pinned view updates in place.",
                escape_line(&view.tool)
            )
        } else {
            format!(
                "The user unpinned the view \"{title}\". You no longer need to keep it up to date."
            )
        };
        match ctx.session() {
            Some(session) => session.tell_model(Told::new(crate::ID, text)),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
