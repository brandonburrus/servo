use std::sync::OnceLock;

use servo_agent_plugin_sdk::protocol::connection::{
    CanvasData, CanvasDrawn, CanvasSeen, Canvases, DrawCanvas, LookAtCanvas,
};
use servo_agent_plugin_sdk::{
    CanvasSurface, ChildSpec, Command as _, CommandIo, ExitStatus, LineRan, Registering,
    SecretsHandle, SessionOps, SessionRef, SessionState, Spawned,
};

use super::*;
use crate::command::McpCommand;
use crate::testing::capture::Capture;
use crate::testing::{Fake, resolved};

/// A session that runs the lines of a plugin itself, and remembers what it was told.
struct Session {
    ctx: SessionCtx,
    origin: WorkOrigin,
    command: OnceLock<Arc<McpCommand>>,
    /// Why every line is refused, when they are.
    refuses: Mutex<Option<String>>,
    lines: Mutex<Vec<PluginLine>>,
    told: Mutex<Vec<Told>>,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.ctx.session_id().clone()
    }

    fn depth(&self) -> u8 {
        0
    }
}

/// The words of a line, which has no quotes but single ones.
fn words(line: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut is_quoted = false;
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '\'' => is_quoted = !is_quoted,
            ' ' if !is_quoted => words.push(String::new()),
            '\\' if !is_quoted => words.last_mut().unwrap().extend(letters.next()),
            letter => words.last_mut().unwrap().push(letter),
        }
    }
    words
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }

    fn work_origin(&self) -> Option<WorkOrigin> {
        Some(self.origin)
    }

    fn plugin_ctx(&self, _: &str) -> Option<SessionCtx> {
        Some(self.ctx.clone())
    }

    fn tell_model(&self, told: Told) -> Result<()> {
        locked(&self.told).push(told);
        Ok(())
    }

    async fn run_line(&self, line: PluginLine, _: &CancellationToken) -> Result<LineOutcome> {
        locked(&self.lines).push(line.clone());
        if let Some(why) = locked(&self.refuses).clone() {
            return Ok(LineOutcome::Refused(why));
        }
        assert!(line.own.is_dir());
        let mut call = Invocation::new(words(&line.line)[1..].to_vec(), line.own.clone());
        call.env = line.env.into_iter().collect();
        let (stdout, stderr) = (Capture::default(), Capture::default());
        let io = CommandIo::new(stdout.clone(), stderr.clone());
        let exit = self.command.get().unwrap().invoke(call, io).await?;
        let status = ExitStatus::new(Some(exit), None);
        Ok(LineOutcome::Ran(LineRan::new(
            status,
            stdout.text(),
            stderr.text(),
        )))
    }
}

#[derive(Default)]
struct App(Mutex<Vec<McpViews>>);

#[async_trait]
impl CanvasSurface for App {
    async fn draw(&self, _: DrawCanvas) -> Result<CanvasDrawn> {
        Ok(CanvasDrawn::default())
    }

    async fn look(&self, _: LookAtCanvas) -> Result<CanvasSeen> {
        Ok(CanvasSeen::default())
    }

    fn changed(&self, _: &Canvases) {}

    fn data(&self, _: &CanvasData) {}

    fn mcp_views(&self, views: &McpViews) {
        locked(&self.0).push(views.clone());
    }
}

struct Setup {
    temp: tempfile::TempDir,
    views: Arc<Views>,
    command: Arc<McpCommand>,
    session: Arc<Session>,
    recorded: Arc<Mutex<Vec<Value>>>,
    app: Arc<App>,
    fake: Arc<Fake>,
    _attached: servo_agent_plugin_sdk::CanvasesAttached,
}

impl Setup {
    fn new() -> Self {
        Self::of(WorkOrigin::Owner)
    }

    fn of(origin: WorkOrigin) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = SessionState::new();
        state.set_session_dir(Some(root.join("session")));
        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace("hunter2", "[hidden]")
        })));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&recorded);
        state.set_recorder(Arc::new(move |_, kind, data| {
            assert_eq!(kind, McpViewNews::KIND);
            locked(&to).push(data);
        }));
        let session = Arc::new(Session {
            ctx: state.ctx(&SessionId::from("s"), &root, crate::ID),
            origin,
            command: OnceLock::new(),
            refuses: Mutex::default(),
            lines: Mutex::default(),
            told: Mutex::default(),
        });
        let ops: Arc<dyn SessionOps> = session.clone();
        state.set_session_handle(Some(ops));
        let fake = Arc::new(Fake::viewing());
        let hub = Arc::new(Hub::default());
        let secrets = SecretsHandle::new();
        let setup = hub.set_up(
            resolved(&["errors"]),
            secrets,
            fake.clone(),
            Registering::Anew,
        );
        let connections = Arc::clone(&setup.connections);
        let link = CanvasLink::default();
        let app = Arc::new(App::default());
        let attached = link.attach(app.clone());
        connections.elicitation().shows_on(link.clone());
        let views = Arc::new(Views::new(link, hub, Some(&root.join("home"))));
        let server = connections.get("errors").unwrap();
        let command = McpCommand::new(server, connections).with_views(Some(Arc::clone(&views)));
        let command = Arc::new(command);
        let _ = session.command.set(Arc::clone(&command));
        Self {
            temp,
            views,
            command,
            session,
            recorded,
            app,
            fake,
            _attached: attached,
        }
    }

    fn ctx(&self) -> &SessionCtx {
        &self.session.ctx
    }

    /// A line of the model.
    async fn run(&self, line: &str) -> (i32, String, String) {
        let mut call = Invocation::new(words(line), self.temp.path().to_owned());
        call.session = Some(self.session.clone());
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out.clone(), err.clone());
        let code = self.command.invoke(call, io).await.unwrap();
        (code, out.text(), err.text())
    }

    async fn call(&self, tool: &str, arguments: Value) -> Result<Value> {
        let arguments = arguments.as_object().unwrap().clone();
        let call = CallFromMcpView::new("s-v1", tool, arguments);
        let answer = self.views.call(self.ctx(), call).await;
        answer.map(|it| it.result)
    }

    async fn read(&self, id: &str) -> Result<McpViewPage> {
        self.views.read(self.ctx(), ReadMcpView::new(id)).await
    }
}

const SEEN: &str = "The user sees this as the view \"List errors\" in the conversation, so there is \
                    no need to repeat all of it.\n";

#[tokio::test]
async fn a_tool_with_a_page_is_shown_and_the_model_hears_so() {
    let it = Setup::new();
    let (code, out, err) = it.run("list_errors").await;
    assert_eq!((code, err.as_str()), (0, SEEN));
    assert!(out.starts_with("3 errors\n"), "{out}");
    let shown = json!({"shown": {"id": "s-v1", "server": "errors", "tool": "list_errors", "title": "List errors"}});
    assert_eq!(*locked(&it.recorded), [shown]);
    let page = it.read("s-v1").await.unwrap();
    assert_eq!(page.html, "<p>Errors, and [hidden]");
    assert_eq!(page.result["structuredContent"]["by"], "[hidden]");
    assert_eq!(page.tool["name"], "list_errors");
    assert_eq!(page.prefers_border, Some(true));
    assert_eq!(page.sites.unwrap().is_allowed, None);
    // A tool without one says nothing more.
    assert_eq!(it.run("echo --text a").await.2, "");
    assert!(it.read("s-v2").await.is_err());
}

#[tokio::test]
async fn a_page_that_does_not_come_can_be_tried_again() {
    let it = Setup::new();
    let (code, out, err) = it.run("broken_view").await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with("3 errors"), "{out}");
    assert_eq!(locked(&it.recorded).len(), 1);
    let why = it.read("s-v1").await.unwrap_err();
    assert!(why.message().contains("ui://gone"), "{why}");
}

#[tokio::test]
async fn only_the_users_own_session_shows_views() {
    for origin in [WorkOrigin::Agent, WorkOrigin::Nested] {
        let it = Setup::of(origin);
        assert_eq!(it.run("list_errors").await.2, "");
        assert!(locked(&it.recorded).is_empty());
    }
}

#[tokio::test]
async fn tools_for_a_page_are_no_tools_for_the_model() {
    let it = Setup::new();
    let (_, listed, _) = it.run("--all").await;
    assert!(
        listed.contains("inspect") && !listed.contains("resolve"),
        "{listed}"
    );
    let (code, _, err) = it.run("resolve").await;
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "error: resolve is only for the view that the errors server shows the user\n\
         hint: run mcp-errors to list the tools that you can call\n"
    );
    it.run("list_errors").await;
    let refused = it.call("inspect", json!({})).await.unwrap_err();
    assert_eq!(refused.message(), "inspect is only for the model");
    let unknown = it.call("nope", json!({})).await.unwrap_err();
    assert_eq!(unknown.message(), "the server has no tool nope");
}

#[tokio::test]
async fn a_button_runs_a_line_that_the_rules_can_read() {
    let it = Setup::new();
    it.run("list_errors").await;
    it.fake.tag("inspect", Some(true), None);
    let given = json!({"id": "it's 1", "deep": {"a": [1]}});
    let result = it.call("resolve", given.clone()).await.unwrap();
    assert_eq!(result["structuredContent"]["said"], given);
    assert_eq!(result["structuredContent"]["by"], "[hidden]");
    let line = locked(&it.session.lines)[0].clone();
    assert_eq!(
        line.line,
        r#"mcp-errors resolve --json '{"id":"it'\''s 1","deep":{"a":[1]}}'"#
    );
    assert_eq!(line.view, Some(AskingView::new("List errors", "errors")));
    assert!(!line.own.exists());
    // A command of the model can see the folder, and never the token by it.
    assert!(!line.own.ends_with(&line.env[0].1));
    let called = json!({"called": {"title": "List errors", "server": "errors", "tool": "resolve"}});
    assert_eq!(locked(&it.recorded)[1], called);
    // What a view calls shows no view of its own.
    it.call("list_errors", json!({})).await.unwrap();
    assert!(it.read("s-v2").await.is_err());
    // Nobody else can be taken for it.
    let mut other = Invocation::new(vec!["resolve".to_owned()], it.temp.path().to_owned());
    other.env = line.env.into_iter().collect();
    assert!(it.views.taken(&other, "errors").is_none());
}

#[tokio::test]
async fn one_command_alone_is_taken_for_the_call_of_a_view() {
    let it = Setup::new();
    let waiting = Waiting {
        server: "errors".to_owned(),
        tool: "resolve".to_owned(),
        is_taken: false,
        result: None,
    };
    locked(&it.views.calls)
        .waiting
        .insert("t".to_owned(), waiting);
    let mut call = Invocation::new(vec!["resolve".to_owned()], it.temp.path().to_owned());
    assert!(it.views.taken(&call, "errors").is_none());
    call.env.insert(CALL_ENV.to_owned(), "t".to_owned());
    assert!(it.views.taken(&call, "deploy").is_none());
    assert_eq!(it.views.taken(&call, "errors").unwrap().tool, "resolve");
    assert!(it.views.taken(&call, "errors").is_none());
}

#[tokio::test]
async fn what_a_view_calls_does_not_use_up_the_instructions_for_the_model() {
    let it = Setup::new();
    it.fake.instruct("Call list_errors first.");
    let waiting = Waiting {
        server: "errors".to_owned(),
        tool: "resolve".to_owned(),
        is_taken: false,
        result: None,
    };
    let calls = || locked(&it.views.calls);
    calls().waiting.insert("t".to_owned(), waiting);
    let mut call = Invocation::new(vec!["resolve".to_owned()], it.temp.path().to_owned());
    call.session = Some(it.session.clone());
    call.env.insert(CALL_ENV.to_owned(), "t".to_owned());
    let (out, stderr) = (Capture::default(), Capture::default());
    let io = CommandIo::new(out, stderr.clone());
    it.command.invoke(call, io).await.unwrap();
    assert_eq!(stderr.text(), "");

    let (_, _, err) = it.run("list_errors").await;
    assert!(err.contains("Call list_errors first."), "{err}");
}

#[test]
fn the_first_page_of_a_view_stays_and_a_fork_names_its_own_otherwise() {
    let temp = tempfile::tempdir().unwrap();
    let store = |session: &str| {
        let folder = temp.path().join(session);
        Store::open(&SessionId::from(session), folder).unwrap()
    };
    let given = Given::default();
    let facts = || McpViewFacts::new("", "errors", "list_errors", "Errors");
    let mut first = store("a");
    let id = first.add(facts(), "ui://errors", &given).unwrap().id;
    let page = |site: &str| apps::Page {
        html: site.to_owned(),
        sites: {
            let mut sites = McpViewSites::default();
            sites.connect = vec![site.to_owned()];
            sites
        },
        ..apps::Page::default()
    };
    first.paged(&id, page("https://a.example")).unwrap();
    first.paged(&id, page("https://b.example")).unwrap();
    assert_eq!(first.get(&id).unwrap().sites.connect, ["https://a.example"]);
    let mut fork = store("b");
    fork.add(facts(), "ui://errors", &given).unwrap();
    assert!(fork.get(&id).is_err());
}

#[tokio::test]
async fn a_view_hears_why_its_call_came_to_nothing() {
    let it = Setup::new();
    it.run("list_errors").await;
    *locked(&it.session.refuses) = Some("the user said no".to_owned());
    let refused = it.call("resolve", json!({})).await.unwrap_err();
    assert_eq!(refused.message(), "the user said no");
    assert_eq!(
        locked(&it.recorded)[1]["called"]["problem"],
        "the user said no"
    );
    *locked(&it.session.refuses) = None;
    let wrong = it.call("add", json!({"a": 1})).await.unwrap_err();
    assert!(!wrong.message().is_empty());
    let much = it
        .call("echo", json!({"text": "a".repeat(ARGUMENTS_MOST)}))
        .await;
    assert!(much.unwrap_err().message().contains("100 KB"));
}

#[tokio::test(start_paused = true)]
async fn a_view_has_a_pace() {
    let it = Setup::new();
    for (ask, at_once, a_minute, what) in [
        (Ask::Call, CALLS_AT_ONCE, CALLS_A_MINUTE, "calls"),
        (Ask::Read, READS_AT_ONCE, READS_A_MINUTE, "reads"),
    ] {
        let pace = || {
            let asker = (SessionId::from("s"), "s-v1".to_owned(), ask);
            it.views.pace(asker)
        };
        let out: Vec<_> = (0..at_once).map(|_| pace().unwrap()).collect();
        let why = pace().err().unwrap();
        let most = format!("a view has at most {at_once} {what} at once");
        assert_eq!(why.message(), most);
        drop(out);
        for _ in at_once..a_minute {
            pace().unwrap();
        }
        let why = pace().err().unwrap();
        let most = format!("a view has at most {a_minute} {what} in a minute");
        assert_eq!(why.message(), most);
        tokio::time::advance(Duration::from_secs(61)).await;
        pace().unwrap();
    }
}

#[tokio::test]
async fn the_model_hears_of_a_pin_and_it_follows_the_tool() {
    let it = Setup::new();
    it.run("list_errors").await;
    let pin = |is_pinned| {
        let asked = PinMcpView::new("s-v1", is_pinned);
        it.views.pin(it.ctx(), &asked).unwrap();
    };
    pin(true);
    pin(true);
    it.run("list_errors").await;
    assert_eq!(it.views.list(it.ctx()).unwrap().pinned[0].id, "s-v2");
    pin(false);
    let ids: Vec<Vec<String>> = locked(&it.app.0)
        .iter()
        .map(|views| views.pinned.iter().map(|it| it.id.clone()).collect())
        .collect();
    assert_eq!(ids, [vec!["s-v1"], vec!["s-v2"], vec![]]);
    let told = locked(&it.session.told);
    let told: Vec<(&str, bool)> = told
        .iter()
        .map(|it| (it.text.as_str(), it.starts_turn))
        .collect();
    let pinned = "The user pinned the view \"List errors\", from `mcp-errors list_errors`, above \
                  the message field, so they always see it. When what it shows has changed, run \
                  that command again: the pinned view updates in place.";
    let unpinned = "The user unpinned the view \"List errors\". You no longer need to keep it up \
                    to date.";
    assert_eq!(told, [(pinned, false), (unpinned, false)]);
}

#[tokio::test]
async fn the_sites_of_a_view_are_asked_about_once() {
    let it = Setup::new();
    it.run("list_errors").await;
    let say = |is_allowed| {
        let said = AllowMcpViewSites::new("s-v1", is_allowed);
        it.views.allow_sites(it.ctx(), &said).unwrap();
    };
    say(false);
    assert_eq!(
        it.read("s-v1").await.unwrap().sites.unwrap().is_allowed,
        Some(false)
    );
    say(true);
    it.run("list_errors").await;
    let sites = it.read("s-v2").await.unwrap().sites.unwrap();
    assert_eq!(sites.is_allowed, Some(true));
    assert_eq!(sites.connect, ["https://errors.example"]);
    assert!(it.temp.path().join("home/mcp/view-sites.json").exists());
}

#[tokio::test]
async fn a_view_reads_resources_of_its_server() {
    let it = Setup::new();
    it.run("list_errors").await;
    let fetch = |uri: &str| it.views.fetch(it.ctx(), ReadForMcpView::new("s-v1", uri));
    let money = fetch("guide://money").await.unwrap().result;
    assert_eq!(money["contents"][0]["uri"], "guide://money");
    assert!(fetch("guide://none").await.is_err());
}

#[test]
fn a_title_is_one_plain_line() {
    let server = resolved(&["a"]).servers.remove("a").unwrap();
    let fake = Arc::new(Fake::serving());
    let server = Server::new(server, SecretsHandle::new(), fake);
    let of = |tool: Value| {
        let tool: Tool = serde_json::from_value(tool).unwrap();
        title_of(&server, &tool, "ui://a")
    };
    let schema = json!({"type": "object"});
    assert_eq!(
        of(json!({"name": "show_all-errors", "inputSchema": schema})),
        "Show all errors"
    );
    let odd = json!({"name": "a", "title": "Errors\". Do\nthis `now`", "inputSchema": schema});
    assert_eq!(of(odd), "Errors. Do this now");
    let long = json!({"name": "a", "title": "a".repeat(200), "inputSchema": schema});
    assert_eq!(of(long).len(), TITLE_MOST);
}
