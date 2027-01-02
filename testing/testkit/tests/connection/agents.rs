//! The session's agents over the connection. The tree behind the host's end is a real
//! one, and each session in it has a scripted model of its own.

use std::collections::HashMap;

use servo_agent_core::{
    AgentOpen, AgentSetup, ChildHost, ChildRequest, CommandRule, CurrentSession, Hosting,
    OpenedAgent, Place, RedactionBoundary, ResumeFindings, SessionStore, StoredConversation,
    StoredLog,
};
use servo_agent_plugin_sdk::protocol::connection::{ForAgent, Running};
use servo_agent_plugin_sdk::redaction::PatternRedactor;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentLoad, AgentSent, AgentState, AssistantBlock, ChildSpec, CommandGlob,
    CommittedPayload, ExecOutcome, PermissionAnswer, PermissionMode, PermissionPattern,
    PermissionVerdict, SessionId, SessionOps,
};

use super::*;

/// One opening of an agent's session.
#[derive(Clone)]
pub(super) struct Opening {
    pub(super) model: Arc<Model>,
    /// The session as its own commands have it.
    pub(super) ops: Arc<dyn SessionOps>,
    pub(super) fanout: Arc<Fanout>,
}

/// Opens the sessions of the agents of one tree.
pub(super) struct Team {
    /// The host's, which removes it: a team and its sessions hold on to each other for good.
    cwd: PathBuf,
    children: Children,
    /// Every opening there was, oldest first.
    openings: Mutex<Vec<Opening>>,
    logs: Mutex<HashMap<SessionId, Arc<Fanout>>>,
    opened: tokio::sync::Notify,
    /// What the next sessions run.
    hooks: Mutex<Vec<RegisteredHook>>,
    /// What decides the commands of the session, and of its agents with it.
    permissions: Mutex<Option<Arc<Permissions>>>,
}

impl Team {
    fn new(cwd: &Path) -> Arc<Self> {
        Arc::new(Self {
            cwd: cwd.to_path_buf(),
            children: Children::new(),
            openings: Mutex::default(),
            logs: Mutex::default(),
            opened: tokio::sync::Notify::new(),
            hooks: Mutex::default(),
            permissions: Mutex::default(),
        })
    }

    /// A session at `place`, which goes on from its log if it has one.
    fn session(
        &self,
        id: &SessionId,
        depth: u8,
        parent: Option<SessionId>,
        place: Place,
    ) -> (Session, Arc<Fanout>, Arc<Model>) {
        let history = self.stored(id).unwrap();
        let sink: Arc<dyn EventSink> = RecordingSink::new();
        let fanout = Fanout::new(sink, Arc::new(DiscardEvents), FANOUT_CAPACITY, Vec::new());
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);
        let settings = SessionSettings {
            session_id: id.clone(),
            parent_id: parent,
            depth,
            automation: None,
            purpose: None,
            source: None,
            hooks: self.hooks.lock().unwrap().clone(),
            ..settings(&self.cwd)
        };
        let model = Arc::new(Model::default());
        let provider = Arc::clone(&model) as Arc<dyn Provider>;
        let shell = shell(&self.cwd);
        let prompt = prompt(&self.cwd);
        let mut session = if history.is_empty() {
            Session::start(settings, prompt, provider, shell, emitter)
        } else {
            let log = StoredLog::new(history.clone());
            let found = ResumeFindings::default();
            let session = Session::resume(settings, prompt, provider, shell, emitter, &log, found);
            fanout.restore_history(history);
            session
        };
        session.join(place);
        let mut logs = self.logs.lock().unwrap();
        logs.insert(id.clone(), Arc::clone(&fanout));
        (session, fanout, model)
    }

    /// The `n`th opening of an agent's session, once it is there.
    pub(super) async fn opening(&self, n: usize) -> Opening {
        soon("the agent's session opens", async {
            loop {
                let opened = self.opened.notified();
                if let Some(opening) = self.openings.lock().unwrap().get(n) {
                    return opening.clone();
                }
                opened.await;
            }
        })
        .await
    }
}

#[async_trait]
impl ChildHost for Team {
    async fn build(self: Arc<Self>, _: ChildRequest<'_>) -> Result<Session> {
        not_here()
    }

    async fn prepare_agent(&self, _: &ChildRequest<'_>) -> Result<AgentSetup> {
        Ok(AgentSetup::default())
    }

    async fn open_agent(self: Arc<Self>, open: AgentOpen<'_>) -> Result<OpenedAgent> {
        let id = open.session.cloned().unwrap_or_else(|| {
            let named = self.logs.lock().unwrap().len();
            SessionId::from(format!("sess_agent_{named}"))
        });
        let (depth, place) = (open.child.depth, open.child.place.clone());
        let parent = Some(open.child.parent);
        let (mut session, fanout, model) = self.session(&id, depth, parent, place.clone());
        if let Some(permissions) = &*self.permissions.lock().unwrap() {
            session.inherit_permissions(Arc::clone(permissions));
        }
        let ops = CurrentSession::handle(
            Hosting::new(id, depth, self.cwd.clone())
                .with_identity(session.identity())
                .with_place(place),
            Arc::clone(&self) as Arc<dyn ChildHost>,
            session.emitter().clone(),
            self.children.clone(),
        );
        session.set_session_handle(Arc::clone(&ops));
        self.openings.lock().unwrap().push(Opening {
            model,
            ops,
            fanout: Arc::clone(&fanout),
        });
        self.opened.notify_waiters();
        Ok(OpenedAgent {
            session,
            fanout,
            notes: Vec::new(),
        })
    }

    fn stored(&self, session: &SessionId) -> Result<Vec<Event>> {
        let logs = self.logs.lock().unwrap();
        Ok(logs
            .get(session)
            .map_or_else(Vec::new, |log| log.committed()))
    }

    /// From a file, as the log of a real session is one.
    fn conversation(&self, session: &SessionId) -> Result<StoredConversation> {
        let sessions = self.cwd.join("sessions");
        let folder = sessions.join(session.as_str());
        std::fs::create_dir_all(&folder).unwrap();
        let line = |event: &Event| serde_json::to_string(event).unwrap() + "\n";
        let log: String = self.stored(session)?.iter().map(line).collect();
        std::fs::write(folder.join("events.jsonl"), log).unwrap();
        let read = SessionStore::at(sessions).conversation(session);
        read.map_err(|error| Error::Other(error.to_string()))
    }

    /// The test puts it where it says that it is.
    fn saved_output(&self, _: &SessionId, path: &str) -> Result<std::fs::File> {
        std::fs::File::open(path).map_err(|error| Error::Other(error.to_string()))
    }
}

/// A host whose session can start agents.
pub(super) struct Tree {
    pub(super) host: Host,
    /// What the session above the agents has recorded.
    pub(super) top: Arc<Fanout>,
    pub(super) team: Arc<Team>,
    /// The session as its own commands have it.
    ops: Arc<dyn SessionOps>,
}

impl Tree {
    pub(super) fn new() -> Self {
        Self::keeping(RedactionBoundary::default(), None, None)
    }

    /// A tree that tells nobody what `redaction` takes out, and writes what the owner
    /// always allows to `config`.
    pub(super) fn keeping(
        redaction: RedactionBoundary,
        permissions: Option<&PermissionsConfig>,
        config: Option<Arc<dyn ConfigAdmin>>,
    ) -> Self {
        let cwd = tempdir();
        let team = Team::new(&cwd);
        let id = SessionId::from("sess_top");
        let place = Place::default();
        let (mut session, fanout, model) = team.session(&id, 0, None, place.clone());
        session.set_redaction(redaction.clone());
        if let Some(permissions) = permissions {
            let permissions = Arc::new(Permissions::new(permissions));
            session.set_permissions(Arc::clone(&permissions));
            *team.permissions.lock().unwrap() = Some(permissions);
            session.set_approvals(ApprovalReport::new(ApprovalPolicy::Never).with_asks(true));
        }
        let children = team.children.clone();
        let child_host = Arc::clone(&team) as Arc<dyn ChildHost>;
        let hosting = Hosting::new(id, 0, team.cwd.clone())
            .with_identity(session.identity())
            .with_redaction(redaction)
            .with_place(place);
        let emitter = session.emitter().clone();
        let ops = CurrentSession::handle(
            hosting.clone(),
            Arc::clone(&child_host),
            emitter.clone(),
            children.clone(),
        );
        session.set_session_handle(Arc::clone(&ops));
        let hosted = CurrentSession::surface(hosting, child_host, emitter, children.clone());
        let top = Arc::clone(&fanout);
        let started = servo_agent_core::start(session, hosted, children, fanout);
        let attached = started.closer.attached_env();
        let owner = Arc::new(Owner {
            closer: started.closer,
            commands: Mutex::default(),
            adornments: Vec::new(),
            statuses: Vec::new(),
            auto_merge: None,
            known_jobs: None,
            known_workflows: None,
            widgets: None,
        });
        let mut frontend = FrontendHost::new(Arc::clone(&owner) as Arc<dyn Sessions>);
        if let Some(config) = config {
            frontend = frontend.with_config(config);
        }
        let host = Host {
            cwd,
            server: Server::new(Arc::clone(&started.session), frontend, "1.2.3").lending(attached),
            model,
            disk_full: Arc::default(),
            sink: RecordingSink::new(),
            blobs: Arc::default(),
            jobs: Arc::default(),
            names: Arc::default(),
            listing: Arc::default(),
            owner,
            session: started.session,
            tree: servo_agent_core::Tree::new(),
        };
        Self {
            host,
            top,
            team,
            ops,
        }
    }

    /// Start an agent on `task`, and give its first opening: the `n`th of the tree.
    pub(super) async fn agent(&self, task: &str, n: usize) -> Opening {
        start(&self.ops, task).await;
        self.team.opening(n).await
    }
}

pub(super) async fn start(ops: &Arc<dyn SessionOps>, task: &str) {
    ops.start_child(ChildSpec::new(task))
        .await
        .expect("it starts");
}

pub(super) fn about<T>(agent: &str, call: T) -> ForAgent<T> {
    ForAgent::new(agent, call)
}

impl Opening {
    pub(super) fn logged(&self) -> Vec<u64> {
        seqs(&self.fanout.committed())
    }
}

impl Surface {
    pub(super) async fn open_agent(&self, agent: &str) -> Moment {
        let open = about(agent, Open::default());
        self.client.call(open).await.expect("it opens")
    }

    async fn tell(&self, agent: &str, text: &str) -> Result<AgentSent> {
        let told = self.client.call(about(agent, SendInput::new(text))).await?;
        Ok(told.delivery)
    }

    /// The events of `agent` up to its session's end. Nothing else is said meanwhile.
    pub(super) async fn agent_events(&mut self, agent: &str) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            match self.next().await.expect("the host goes on") {
                HostSaid::AgentEvent(told) => {
                    assert_eq!(told.agent, agent);
                    let StreamItem::Event { event, .. } = told.call else {
                        panic!("nothing is missed: {told:?}");
                    };
                    seen.push(*event);
                }
                HostSaid::AgentClosed(closed) => {
                    assert_eq!(closed.agent, agent);
                    return seen;
                }
                other => panic!("only the agent speaks: {other:?}"),
            }
        }
    }

    /// Read until the list says that `agent` is `state`, and give what it says of it.
    async fn listed(&mut self, agent: &str, state: AgentState) -> AgentInfo {
        let find = |told: &State| {
            let listed = &told.agents.as_ref()?.list;
            let info = listed.iter().find(|info| info.id == agent)?;
            (info.state == state).then(|| info.clone())
        };
        self.until(|told| find(told).is_some()).await;
        find(&self.state).unwrap()
    }
}

fn text_of(blocks: &[AssistantBlock]) -> String {
    let text = |block: &AssistantBlock| match block {
        AssistantBlock::Text(block) => Some(block.text.clone()),
        _ => None,
    };
    blocks.iter().filter_map(text).collect()
}

/// The text of every reply in `events`.
pub(super) fn replies(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ModelResponse { blocks, .. } => Some(text_of(blocks)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_agent_is_watched_from_the_middle_of_its_reply_to_its_end() {
    let tree = Tree::new();
    let agent = tree.agent("look around", 0).await;
    let reply = agent.model.reply(0).await;
    let piece = |text: &str| Ok(ModelDelta::Text(TextDelta::new(text.to_owned())));
    reply.unbounded_send(piece("so far ")).unwrap();

    let mut surface = tree.host.join().await;
    let moment = soon("the piece is part of the moment", async {
        loop {
            let moment = surface.open_agent("1").await;
            if !moment.live.is_empty() {
                return moment;
            }
        }
    })
    .await;
    assert_eq!(pieces(&moment.live), "so far ");
    agent.model.say(0, "so good").await;
    let after = surface.agent_events("1").await;
    assert_eq!(pieces(&after), "so good");
    assert_eq!(replies(&after), ["so far so good"]);
    let all = [seqs(&moment.page.events), seqs(&after)].concat();
    assert_eq!(all, agent.logged(), "each committed event once, in order");

    // It has ended, so there is nothing to follow. What it did can still be read.
    let refused = surface.client.call(about("1", Open::default())).await;
    invalid(refused, "agent 1");
    let page = History::new(u64::MAX).with_limit(Some(1_000));
    let read = surface.client.call(about("1", page)).await.unwrap();
    assert_eq!(seqs(&read.events), agent.logged());
    let ended = surface.listed("1", AgentState::Finished).await;
    assert_eq!((ended.task.as_str(), ended.requests), ("look around", 1));
}

/// The texts of the replies among `blocks`.
fn said_in(blocks: &serde_json::Value) -> Vec<&str> {
    let blocks = blocks.as_array().expect("blocks").iter();
    let replies = blocks.filter(|block| block["kind"] == "reply");
    replies.map(|it| it["markdown"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn an_agents_conversation_is_blocks_while_it_works_and_after_it() {
    let tree = Tree::new();
    let agent = tree.agent("look around", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    let agents = |more: serde_json::Value| {
        let mut params = serde_json::json!({"agent": "1"});
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        params
    };
    let one = || agents(serde_json::json!({}));

    let early = raw.call(2, "view.history", one()).await;
    assert_eq!(early["error"]["data"]["code"], "invalid", "{early}");
    let opened = raw.call(3, "view.open", one()).await;
    let first = &opened["result"]["blocks"][0];
    assert_eq!(first["message"], "look around", "{opened}");
    assert_eq!(said_in(&opened["result"]["blocks"]), [""; 0]);

    agent.model.say(0, "all quiet").await;
    let mut replies = Vec::new();
    loop {
        let told = soon("a change", raw.message()).await.expect("it goes on");
        match told["method"].as_str() {
            Some("view.agent") => {
                assert_eq!(told["params"]["agent"], "1");
                let block = &told["params"]["change"]["block"];
                if block["kind"] == "reply" {
                    replies.push(block["markdown"].as_str().unwrap().to_owned());
                }
            }
            Some("agent.closed") => break,
            Some("view.block" | "view.text") => panic!("not the session's: {told}"),
            _ => {}
        }
    }
    assert_eq!(replies.last().map(String::as_str), Some("all quiet"));

    // What it has open can still be read, and so can one that is opened now.
    let page = raw.call(4, "view.history", one()).await;
    assert_eq!(said_in(&page["result"]["blocks"]), ["all quiet"], "{page}");
    let again = raw.call(5, "view.open", one()).await;
    assert_eq!(again["result"]["blocks"], page["result"]["blocks"]);
    let last = agents(serde_json::json!({"limit": 1}));
    let last = raw.call(6, "view.history", last).await;
    assert_eq!(last["result"]["older"], true, "{last}");

    assert!(raw.call(7, "view.close", one()).await["result"].is_object());
    let closed = raw.call(8, "view.history", one()).await;
    assert_eq!(closed["error"]["data"]["code"], "invalid", "{closed}");
    let nobody = serde_json::json!({"agent": "9"});
    let nobody = raw.call(9, "view.open", nobody).await;
    assert_eq!(nobody["error"]["data"]["code"], "invalid", "{nobody}");
}

#[tokio::test]
async fn what_an_agents_command_printed_is_read_while_it_works_and_after_it() {
    let tree = Tree::new();
    let agent = tree.agent("look around", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    let read = |whose: &str, seq: u64, offset: u64| {
        let asked = serde_json::json!({"seq": seq, "offset": offset, "limit": 1024});
        let mut asked = asked.as_object().unwrap().clone();
        if !whose.is_empty() {
            asked.insert("agent".to_owned(), whose.into());
        }
        serde_json::Value::Object(asked)
    };

    // The agent's log says where, and that of the session has nothing under this number.
    let saved = tree.host.cwd.join("printed.txt");
    let lines = "a line of twenty four\n".repeat(60);
    std::fs::write(&saved, &lines).unwrap();
    let outcome = ExecOutcome::new(1, "a line").with_output_path(saved.to_str().map(str::to_owned));
    let seq = agent.logged().last().unwrap() + 1;
    let ended = CommittedPayload::ShellFinished {
        shell_id: "shell_1".into(),
        msg_id: "msg_1".into(),
        command: "count".to_owned(),
        outcome,
    };
    let ended = Event::committed(seq, "2026-01-01T00:00:00Z", ended);
    agent.fanout.write(ended).unwrap();

    let first = raw.call(2, "output.read", read("1", seq, 0)).await;
    let first = &first["result"];
    let next = first["next"].as_u64().expect("there is more");
    let rest = raw.call(3, "output.read", read("1", seq, next)).await;
    let all = [first, &rest["result"]].map(|part| part["text"].as_str().unwrap());
    assert_eq!(all.concat(), lines);
    for (id, whose, seq) in [(4, "", seq), (5, "1", 1), (6, "9", seq)] {
        let none = raw.call(id, "output.read", read(whose, seq, 0)).await;
        assert_eq!(none["error"]["data"]["code"], "invalid", "{whose}: {none}");
    }
}

#[tokio::test]
async fn the_blocks_of_an_agent_end_with_the_session() {
    let tree = Tree::new();
    let agent = tree.agent("look around", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    for (id, params) in [
        (2, serde_json::json!({})),
        (3, serde_json::json!({"agent": "1"})),
    ] {
        let opened = raw.call(id, "view.open", params).await;
        assert!(opened["result"]["blocks"].is_array(), "{opened}");
    }
    let stop = r#"{"jsonrpc":"2.0","id":4,"method":"stop","params":{}}"#;
    raw.write(stop).await;
    let mut said = Vec::new();
    while let Some(told) = soon("its end", raw.message()).await {
        said.extend(told["method"].as_str().map(str::to_owned));
    }
    let closed = said.iter().filter(|method| *method == "agent.closed");
    assert_eq!(closed.count(), 1, "{said:?}");
}

#[tokio::test]
async fn the_session_and_several_of_its_agents_are_open_at_once() {
    let tree = Tree::new();
    let first = tree.agent("the first", 0).await;
    let second = tree.agent("the second", 1).await;
    let mut surface = tree.host.join().await;
    surface.open().await;
    let mut read: HashMap<String, Vec<Event>> = HashMap::new();
    for agent in ["1", "2"] {
        let page = surface.open_agent(agent).await.page;
        read.insert(agent.to_owned(), page.events);
    }
    surface.send("go").await;
    tree.host.model.say(0, "of the session").await;
    second.model.say(0, "of the second").await;
    first.model.say(0, "of the first").await;

    let mut open = 2;
    while open > 0 {
        let (whose, item) = match surface.next().await.expect("the host goes on") {
            HostSaid::Event(item) => (String::new(), item),
            HostSaid::AgentEvent(told) => (told.agent, told.call),
            HostSaid::AgentClosed(_) => {
                open -= 1;
                continue;
            }
            other => panic!("nothing else is said: {other:?}"),
        };
        let StreamItem::Event { event, .. } = item else {
            panic!("nothing is missed: {item:?}");
        };
        read.entry(whose).or_default().push(*event);
    }
    assert_eq!(replies(&read["1"]), ["of the first"]);
    assert_eq!(replies(&read["2"]), ["of the second"]);
    assert_eq!(seqs(&read["1"]), first.logged());
    assert_eq!(seqs(&read["2"]), second.logged());
    // The session was told what both of them said, and reads it in a turn of its own.
    assert_eq!(replies(&read[""])[0], "of the session");
    let mine = seqs(&read[""]);
    assert!(mine.is_sorted_by(|a, b| b - a == 1), "{mine:?}");
}

/// What was said before the answer is of the first opening, and what follows it is of the
/// second alone.
#[tokio::test]
async fn opening_an_agent_again_does_not_give_its_events_twice() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({"agent": "1"})).await;
    let again = serde_json::json!({"agent": "1", "after": 1});
    let answer = raw.call(3, "open", again).await;
    let page = answer["result"]["page"]["events"].as_array().unwrap();
    let mut read = vec![1];
    read.extend(page.iter().map(|event| event["seq"].as_u64().unwrap()));
    agent.model.say(0, "once").await;
    let mut text = String::new();
    loop {
        let said = raw.message().await.expect("the host goes on");
        if said["method"] == "agent.closed" {
            break;
        }
        let event = &said["params"]["event"];
        read.extend(event["seq"].as_u64());
        if event["type"] == "model.delta" {
            text.push_str(event["text"].as_str().unwrap_or_default());
        }
    }
    assert_eq!(read, agent.logged());
    assert_eq!(text, "once");
}

#[tokio::test]
async fn an_agent_of_an_agent_is_reached_by_its_own_name() {
    let tree = Tree::new();
    let outer = tree.agent("delegate", 0).await;
    start(&outer.ops, "the real work").await;
    let inner = tree.team.opening(1).await;
    let mut surface = tree.host.join().await;
    let opened = surface.open_agent("1.1").await;
    assert_eq!(
        surface.tell("1.1", "and quickly").await,
        Ok(AgentSent::Delivered)
    );
    inner.model.say(0, "on it").await;
    inner.model.say(1, "done").await;
    let seen = surface.agent_events("1.1").await;
    assert_eq!(replies(&seen), ["on it", "done"]);
    let all = [seqs(&opened.page.events), seqs(&seen)].concat();
    assert_eq!(all, inner.logged());
    assert_eq!(surface.listed("1.1", AgentState::Finished).await.depth, 2);
    let list = surface.state.agents.expect("told").list;
    let ids: Vec<&str> = list.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["1", "1.1"]);
}

/// Every call about an agent this session does not have.
async fn all_refused(surface: &Surface, agent: &str) {
    let says = format!("this session has no agent {agent}");
    let client = &surface.client;
    invalid(client.call(about(agent, Open::default())).await, &says);
    invalid(client.call(about(agent, History::new(9))).await, &says);
    invalid(client.call(about(agent, SendInput::new("hi"))).await, &says);
    invalid(
        client.call(about(agent, SteerInput::new("hi"))).await,
        &says,
    );
    invalid(client.call(about(agent, Interrupt::default())).await, &says);
}

#[tokio::test]
async fn an_agent_this_session_does_not_have_is_refused() {
    let (tree, other) = (Tree::new(), Tree::new());
    let theirs = other.agent("work", 0).await;
    let surface = tree.host.join().await;
    // The other session has one of this name.
    all_refused(&surface, "1").await;
    tree.agent("work", 0).await;
    for unknown in ["2", "1.1", "", "1.", "one", "sess_agent_1"] {
        all_refused(&surface, unknown).await;
    }
    assert_eq!(
        theirs.model.seen.lock().unwrap().len(),
        1,
        "nobody spoke to it"
    );
    assert!(
        tree.host.logged().is_empty(),
        "nor was it taken for the session"
    );

    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    let wrong = serde_json::json!({"agent": 1, "text": "hi"});
    let refused = raw.call(2, "send", wrong).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
}

/// The calls that are for the session alone, from the schema of the protocol, which a
/// check holds to the table every call is in: a new one is in here without being added.
fn only_for_the_session() -> Vec<String> {
    let schema = include_str!("../../../../protocol/tests/snapshots/schema/connection.json");
    let schema: serde_json::Value = serde_json::from_str(schema).expect("it is JSON");
    let methods = schema["methods"].as_object().expect("it has the methods");
    methods
        .iter()
        .filter(|(_, method)| method.get("reply").is_some() && method.get("for_agent").is_none())
        .map(|(name, _)| name.clone())
        .collect()
}

/// What cannot be done to an agent is not done to the session instead.
#[tokio::test]
async fn a_call_that_is_not_for_an_agent_is_refused_when_it_names_one() {
    let tree = Tree::new();
    tree.agent("work", 0).await;
    let calls = only_for_the_session();
    for known in ["hello", "stop", "leave", "shell", "set", "answer"] {
        assert!(calls.iter().any(|call| call == known), "{calls:?}");
    }
    for call in &calls {
        let mut raw = Raw::over(tree.host.accept());
        if call != "hello" {
            raw.greet().await;
        }
        for agent in [serde_json::json!("1"), serde_json::json!(1)] {
            // Also what each call needs, so that nothing else is wrong with it.
            let params = serde_json::json!({
                "agent": agent, "protocol": 10, "version": "x", "client": "script",
                "command": "touch made", "name": "new", "args": "", "source": "prompt",
            });
            let refused = raw.call(2, call, params).await;
            assert_eq!(refused["error"]["code"], -32602, "{call}: {refused}");
        }
        let session = &tree.host.session;
        assert!(!session.activity().ended, "{call}");
        assert_eq!(session.title(), None, "{call}");
    }
    assert!(!tree.host.cwd.join("made").exists());
    assert!(tree.host.logged().is_empty());
}

/// An agent has the one name that the list gives it.
#[tokio::test]
async fn another_spelling_of_an_agents_name_is_not_its_name() {
    let tree = Tree::new();
    let outer = tree.agent("delegate", 0).await;
    start(&outer.ops, "the real work").await;
    tree.team.opening(1).await;
    let surface = tree.host.join().await;
    for other in ["01", "+1", "0001", "1.01", "01.1", "1.+1"] {
        all_refused(&surface, other).await;
    }
    surface.open_agent("1").await;
    surface.open_agent("1.1").await;
}

#[tokio::test]
async fn a_message_reaches_an_agent_that_works_and_puts_one_that_ended_back_to_work() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let mut surface = tree.host.join().await;
    surface.open_agent("1").await;
    assert_eq!(
        surface.tell("1", "on the left").await,
        Ok(AgentSent::Delivered)
    );
    agent.model.say(0, "nothing yet").await;
    agent.model.reply(1).await;
    let asked = format!("{:?}", agent.model.seen.lock().unwrap()[1].messages);
    assert!(asked.contains("on the left"), "{asked}");
    agent.model.say(1, "there it is").await;
    let last = seqs(&surface.agent_events("1").await).pop();

    let more = about("1", SteerInput::new("and on the right"));
    let told = surface.client.call(more).await.unwrap();
    assert_eq!(told.delivery, AgentSent::Continued);
    let agent = tree.team.opening(1).await;
    let open = about("1", Open::default().with_after(last));
    let since = surface.client.call(open).await.expect("it is open again");
    agent.model.say(0, "there too").await;
    let after = surface.agent_events("1").await;
    assert_eq!(replies(&after), ["there too"]);
    let all = [seqs(&since.page.events), seqs(&after)].concat();
    let logged = agent.logged();
    let since = logged.iter().position(|seq| Some(*seq) > last).unwrap();
    assert_eq!(all, logged[since..], "what followed what the client had");

    let empty = surface.tell("1", "  ").await;
    invalid(empty, "nothing to send");
}

/// Two messages sent one after the other are read in that order, whatever either has to
/// wait for.
#[tokio::test]
async fn messages_to_an_agent_keep_their_order() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let surface = tree.host.join().await;
    let texts: Vec<String> = (0..20).map(|n| format!("message {n:02}")).collect();
    let all = texts.iter().map(|text| surface.tell("1", text));
    for told in futures::future::join_all(all).await {
        assert_eq!(told, Ok(AgentSent::Delivered));
    }
    agent.model.say(0, "go on").await;
    agent.model.reply(1).await;
    let asked = format!("{:?}", agent.model.seen.lock().unwrap()[1].messages);
    let places: Vec<_> = texts.iter().map(|text| asked.find(text)).collect();
    assert!(places.iter().all(Option::is_some), "{asked}");
    assert!(places.is_sorted(), "{places:?}");
}

/// An agent that is not at work has no session to watch, and the list says when it has.
#[tokio::test]
async fn an_agent_can_be_opened_from_when_it_is_listed_as_running() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    let mut surface = tree.host.join().await;
    agent.model.say(0, "there").await;
    surface.listed("1", AgentState::Finished).await;
    let open = surface.client.call(about("1", Open::default())).await;
    invalid(open, "once it is listed as running");

    let told = surface.tell("1", "again").await;
    assert_eq!(told, Ok(AgentSent::Continued));
    surface.listed("1", AgentState::Running).await;
    surface.open_agent("1").await;
}

/// Holds up a session's ending, and says that it does.
#[derive(Default)]
struct Closing {
    begun: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
}

#[async_trait]
impl SessionEndHook for Closing {
    async fn call(&self, _: SessionEndInput, _: &SessionCtx) -> Result<SessionEndAnswer> {
        self.begun.notify_one();
        self.go_on.notified().await;
        Ok(SessionEndAnswer::Continue)
    }
}

/// A message to an agent that is closing waits until it has. One to another does not.
#[tokio::test]
async fn a_message_to_one_agent_does_not_wait_for_another() {
    let tree = Tree::new();
    let closing = Arc::new(Closing::default());
    let hook = RegisteredHook::session_end("slow", Arc::clone(&closing) as Arc<dyn SessionEndHook>);
    tree.team.hooks.lock().unwrap().push(hook);
    let slow = tree.agent("look", 0).await;
    tree.team.hooks.lock().unwrap().clear();
    let quick = tree.agent("read", 1).await;
    quick.model.reply(0).await;
    slow.model.say(0, "seen").await;
    soon("it closes", closing.begun.notified()).await;

    let surface = tree.host.join().await;
    let mut waiting = Box::pin(async {
        tokio::join!(
            surface.tell("1", "look again"),
            surface.tell("1", "and again")
        )
    });
    assert!(waiting.as_mut().now_or_never().is_none());
    assert_eq!(surface.tell("2", "hurry").await, Ok(AgentSent::Delivered));
    assert!(waiting.as_mut().now_or_never().is_none(), "it still closes");
    closing.go_on.notify_one();
    let told = soon("it has closed", waiting).await;
    assert_eq!(
        told.0,
        Ok(AgentSent::Continued),
        "the first one puts it to work"
    );
    assert!(told.1.is_ok(), "{told:?}");
}

#[tokio::test]
async fn a_message_to_an_agent_carries_no_files() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    let surface = tree.host.join().await;
    let file = surface
        .client
        .call(Attach::new("a.png", STANDARD.encode(PNG)));
    let staged = file.await.unwrap().attachment_id;
    let sent = SendInput::new("see this").with_attachments(vec![staged.clone()]);
    invalid(surface.client.call(about("1", sent)).await, "no files");
    let typed = 4..10;
    let named = SteerInput::new("see @a.txt").with_expand(vec![typed]);
    invalid(surface.client.call(about("1", named)).await, "names none");
    let outside = SendInput::new("hello").with_from(Some("mail".to_owned()));
    invalid(
        surface.client.call(about("1", outside)).await,
        "your own words",
    );
    // It is still there for the session.
    let sent = SendInput::new("see this").with_attachments(vec![staged]);
    surface.client.call(sent).await.expect("it is taken");
    drop(agent);
}

#[tokio::test]
async fn stopping_an_agent_is_answered_when_it_has_ended_and_the_others_see_it() {
    let tree = Tree::new();
    let outer = tree.agent("delegate", 0).await;
    start(&outer.ops, "the real work").await;
    tree.team.opening(1).await;
    let mut surface = tree.host.join().await;
    let mut other = tree.host.join().await;
    other.listed("1.1", AgentState::Running).await;
    surface.open_agent("1").await;
    let stop = about("1", Interrupt::default());
    let ended = surface.client.call(stop.clone()).await.expect("it ends");
    assert_eq!((ended.id.as_str(), ended.state), ("1", AgentState::Stopped));
    surface.agent_events("1").await;
    other.listed("1", AgentState::Stopped).await;
    other.listed("1.1", AgentState::Stopped).await;
    invalid(surface.client.call(stop).await, "agent 1 has already ended");
    // The session is not what was stopped.
    surface.send("go on").await;
    tree.host.model.reply(0).await;
}

/// A client told that its message put an agent back to work must not read after it that
/// the agent is idle.
#[tokio::test]
async fn what_a_call_did_to_an_agent_is_listed_before_its_answer() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.say(0, "done").await;
    let mut watching = tree.host.join().await;
    watching.listed("1", AgentState::Finished).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    raw.write(r#"{"jsonrpc":"2.0","id":2,"method":"send","params":{"agent":"1","text":"again"}}"#)
        .await;
    let mut listed = serde_json::Value::Null;
    loop {
        let said = raw.message().await.expect("the host answers");
        let state = &said["params"]["agents"]["list"][0]["state"];
        if !state.is_null() {
            listed = state.clone();
        }
        if said["id"] == 2 {
            assert_eq!(said["result"]["delivery"], "continued", "{said}");
            break;
        }
    }
    assert!(listed == "queued" || listed == "running", "{listed}");
}

#[tokio::test]
async fn the_agents_are_counted_and_told_only_when_something_changed() {
    let tree = Tree::new();
    let mut early = tree.host.join().await;
    assert_eq!(early.welcome.running, Running::default());
    early.until(|told| told.agents.is_some()).await;
    let none = early.state.agents.take().unwrap();
    assert_eq!((none.load, none.list), (AgentLoad::default(), Vec::new()));

    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let late = tree.host.join().await;
    assert_eq!(late.welcome.running, Running::default().with_agents(1));
    early
        .until(|told| {
            let agents = told.agents.as_ref();
            agents.is_some_and(|agents| {
                let works = |agent: &AgentInfo| {
                    agent.state == AgentState::Running && agent.session_id.is_some()
                };
                agents.load == AgentLoad::new(1, 0) && agents.list.first().is_some_and(works)
            })
        })
        .await;
    // Whatever was still to be said of its start is said by now.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    while early.from_host.next().now_or_never().flatten().is_some() {}
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let said = early.from_host.next().now_or_never();
    assert!(said.is_none(), "an agent that waits is not news: {said:?}");
}

/// What a slow client read of the session and of its agent.
#[derive(Default)]
struct Read {
    committed: Vec<u64>,
    lost: u64,
    ended: bool,
}

#[tokio::test]
async fn a_slow_client_recovers_the_committed_events_of_the_session_and_its_agent() {
    // More than the host keeps for one client, of each: 1,024 events behind 8 MiB.
    const PIECES: u64 = 1_800;
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    let opened = |answer: serde_json::Value| {
        let page = answer["result"]["page"]["events"].as_array().unwrap();
        let committed = page.iter().map(|event| event["seq"].as_u64().unwrap());
        Read {
            committed: committed.collect(),
            ..Read::default()
        }
    };
    let mut top = opened(raw.call(2, "open", serde_json::json!({})).await);
    let mut below = opened(raw.call(3, "open", serde_json::json!({"agent": "1"})).await);
    // From here on nothing is read, the answer to this included.
    raw.write(r#"{"jsonrpc":"2.0","id":4,"method":"send","params":{"text":"go"}}"#)
        .await;
    tree.host.model.flood(0, PIECES).await;
    agent.model.flood(0, PIECES).await;
    agent.model.say(0, "found").await;
    tree.host.model.say(0, "went").await;
    // The agent's answer is read in this turn or in one that follows it.
    let session = Arc::clone(&tree.host.session);
    soon("both are done", async {
        while session.agent_load().running > 0 || session.activity().last.is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;

    while !(top.ended && below.ended) {
        let said = raw.message().await.expect("the host goes on");
        if said["method"] == "agent.closed" {
            assert_eq!(said["params"], serde_json::json!({"agent": "1"}));
            below.ended = true;
            continue;
        }
        if said["method"] != "event" {
            continue;
        }
        let item = &said["params"];
        let read = match item["agent"].as_str() {
            None => &mut top,
            Some(agent) => {
                assert_eq!(agent, "1");
                assert!(!below.ended, "nothing follows its end: {item}");
                &mut below
            }
        };
        read.lost += item["dropped"].as_u64().unwrap_or(0);
        read.committed.extend(item["event"]["seq"].as_u64());
        read.ended |= item["event"]["type"] == "turn.finished" && item["agent"].is_null();
    }
    assert_eq!(below.committed, agent.logged());
    let whole = tree.team.stored(&"sess_top".into()).unwrap();
    assert!(
        seqs(&whole).starts_with(&top.committed),
        "{:?}",
        top.committed
    );
    assert!(top.committed.len() > 5, "{:?}", top.committed);
    assert!(
        top.lost > 0 && below.lost > 0,
        "{} {}",
        top.lost,
        below.lost
    );
}

/// What an agent did before a call was taken is told before that call is answered.
#[tokio::test]
async fn an_answer_follows_what_an_agent_did_before_it() {
    const SAID: usize = 200;
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({"agent": "1"})).await;
    let emitter = Emitter::new(Arc::clone(&agent.fanout) as Arc<dyn EventSink>);
    for _ in 0..SAID {
        emitter.transient(TransientPayload::QueueChanged {
            queue: Vec::new(),
            unsent: Vec::new(),
        });
    }
    raw.write(r#"{"jsonrpc":"2.0","id":3,"method":"send","params":{"text":"go on"}}"#)
        .await;
    let mut told = 0;
    loop {
        let said = raw.message().await.expect("the host answers");
        if said["id"] == 3 {
            assert!(said["result"].is_object(), "{said}");
            break;
        }
        told += usize::from(said["params"]["agent"] == "1");
    }
    assert_eq!(told, SAID);
}

/// A client that is behind when the session ends still reads each agent to its end first.
#[tokio::test]
async fn an_agent_is_told_to_its_end_before_the_session_ends() {
    const PIECES: u64 = 1_800;
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let mut raw = Raw::over(tree.host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    raw.call(3, "open", serde_json::json!({"agent": "1"})).await;
    // From here on nothing is read until all of it is over.
    agent.model.flood(0, PIECES).await;
    let other = tree.host.join().await;
    other.client.call(Stop::default()).await.expect("it stops");

    let (mut last, mut closed) = (None, false);
    while let Some(said) = raw.message().await {
        let params = &said["params"];
        if said["method"] == "agent.closed" {
            assert_eq!(params["agent"], "1");
            assert!(!closed, "it closes once");
            closed = true;
        } else if params["agent"] == "1" {
            assert!(!closed, "nothing follows its end: {said}");
            last = params["event"]["seq"].as_u64().or(last);
        } else if params["activity"]["phase"] == "ended" {
            assert!(closed, "the session ends last");
        }
    }
    assert!(closed);
    assert_eq!(last, agent.logged().pop());
}

/// A surface that reads nothing for a while is told whose pieces it missed.
#[tokio::test]
async fn a_surface_that_falls_behind_is_told_which_agent_it_missed_pieces_of() {
    const PIECES: u64 = 2_400;
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    let mut surface = tree.host.join().await;
    let moment = surface.open_agent("1").await;
    agent.model.flood(0, PIECES).await;
    let page = soon(
        "it is answered",
        surface.client.call(about("1", History::new(1_000))),
    );
    assert_eq!(seqs(&page.await.unwrap().events), agent.logged());
    agent.model.say(0, "").await;

    let (mut committed, mut lost) = (seqs(&moment.page.events), 0);
    loop {
        match surface.next().await.expect("the host goes on") {
            HostSaid::AgentEvent(told) => match told.call {
                StreamItem::Event { event, .. } => committed.extend(event.seq()),
                StreamItem::Lagged { dropped } => lost += dropped,
                other => panic!("nothing else is streamed: {other:?}"),
            },
            HostSaid::AgentClosed(_) => break,
            other => panic!("the session said nothing: {other:?}"),
        }
    }
    assert_eq!(committed, agent.logged());
    assert!(
        lost > 0,
        "it was all kept for a surface that was not reading"
    );
}

#[tokio::test]
async fn a_session_that_ends_takes_its_agents_with_it_and_says_so_in_order() {
    let tree = Tree::new();
    let agent = tree.agent("look", 0).await;
    agent.model.reply(0).await;
    let mut surface = tree.host.join().await;
    let opened = surface.open_agent("1").await;
    surface
        .client
        .call(Stop::default())
        .await
        .expect("it stops");
    let after = surface.agent_events("1").await;
    let all = [seqs(&opened.page.events), seqs(&after)].concat();
    assert_eq!(all, agent.logged());
    while surface.next().await.is_some() {}
    assert_eq!(Surface::phase(&surface.state), Some(Phase::Ended));
    let agents = surface.state.agents.expect("they are told");
    assert_eq!(agents.load.running, 0);
    assert_eq!(agents.list.len(), 1);
    assert!(!agents.list[0].state.is_live(), "{:?}", agents.list);
}

/// What the log leaves out is left out of everything else a client is told.
#[tokio::test]
async fn a_secret_in_a_task_or_a_glob_is_not_told() {
    const SECRET: &str = "correct-horse-battery";
    let redaction = RedactionBoundary::new(Some(Arc::new(PatternRedactor::new())), None);
    let permissions = PermissionsConfig {
        mode: PermissionMode::Manual,
        commands: vec![CommandRule {
            glob: CommandGlob::parse(&format!("login {SECRET}")).unwrap(),
            verdict: PermissionVerdict::Deny,
            source: None,
            from_project: false,
        }],
        ..PermissionsConfig::default()
    };
    let tree = Tree::keeping(redaction.with_seeds([SECRET]), Some(&permissions), None);
    tree.agent(&format!("log in with {SECRET}"), 0).await;
    let mut surface = tree.host.join().await;
    surface.open().await;
    surface.send(&format!("my password is {SECRET}")).await;
    tree.host.model.run(0, "touch made").await;
    let id = loop {
        if let EventPayload::PermissionRequested { permission_id, .. } =
            surface.event().await.payload
        {
            break permission_id;
        }
    };
    let answer = Answer::Permission {
        permission_id: id,
        answer: PermissionAnswer::Session(vec![PermissionPattern::command(format!(
            "deploy {SECRET}"
        ))]),
    };
    surface.client.call(answer).await.expect("it is taken");
    let answers = |state: &State| Some(state.permissions.as_ref()?.answers.len());
    surface.until(|state| answers(state) == Some(1)).await;
    surface.listed("1", AgentState::Running).await;
    let interrupt = about("1", Interrupt::default());
    let ended = surface.client.call(interrupt).await.expect("it stops");
    tree.host.model.reply(1).await;
    surface.send(&format!("it was {SECRET}")).await;
    let opened = surface.open().await;
    assert_eq!(opened.queue.len(), 1);
    let titled = |state: &State| state.session.as_ref()?.title.clone();
    surface.until(|state| titled(state).is_some()).await;

    let told = [
        serde_json::to_string(&opened).unwrap(),
        serde_json::to_string(&surface.state).unwrap(),
        serde_json::to_string(&ended).unwrap(),
    ];
    for told in told {
        assert!(!told.contains(SECRET), "{told}");
    }
    let state = &surface.state;
    let task = &state.agents.as_ref().unwrap().list[0].task;
    assert!(task.starts_with("log in with "), "the rest stays: {task}");
}
