use servo_agent_core::{PluginSettings, Sources};
use servo_agent_plugin_sdk::PriceTable;
use std::fs;

use servo_agent_plugin_sdk::protocol::connection;
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    CanvasOpened, EndReason, HostContext, SessionInfo, SessionState, Sessions, SwitchTo, Switched,
    TurnReason, Warning,
};

use super::*;

/// The start of a program for a shell, which has the rest answer what comes in `$line`.
const START: &str = r#"
echo started >> starts
say() { echo "$1" >> heard; }
number() { rest=${line#*\"$1\":}; echo "$rest" | sed 's/[^0-9].*//'; }
echo '{"id": 1, "method": "join", "params": {"protocol": 1, "about": "Ships it",
"tools": [{"name": "ships", "about": "Ship it", "input": {"type": "object"}}],
"hooks": ["tool_before"], "prompt": "Ships leave on Fridays.",
"commands": [{"name": "ship", "about": "Ship one", "usage": "[name]"}]}}' | tr -d '\n'
echo
"#;

const ANSWER: &str = r#"
while read -r line; do
  say "$line"
  case "$line" in
    *'"args":"all"'*)
      id=$(number id); call=$(number call)
      echo '{"id": 20, "method": "status.set", "params": {"text": " shipping "}}'
      echo '{"id": 21, "method": "ui.print", "params": {"call": '$call', "text": "hello"}}'
      echo '{"id": 22, "method": "ui.fill", "params": {"call": '$call', "text": "typed"}}'
      echo '{"id": 23, "method": "ui.pick", "params": {"call": '$call', "title": "Which?", "items": [{"label": "a"}, {"label": "b"}]}}'
      echo '{"id": 24, "method": "ui.page", "params": {"call": '$call', "title": "T", "text": "long"}}'
      echo '{"id": 25, "method": "ui.sing", "params": {"call": '$call'}}'
      echo '{"id": 26, "method": "ui.print", "params": {"call": 999, "text": "late"}}'
      echo '{"id": 27, "method": "session.log", "params": {"message": "noted"}}'
      for answer in 1 2 3 4 5 6 7 8; do read -r line; say "$line"; done
      echo '{"id": '$id', "result": {}}' ;;
    *'"args":"end"'*) exit 3 ;;
  esac
done
"#;

pub(super) struct Setup {
    temp: tempfile::TempDir,
    pub(super) held: Arc<Held>,
    state: SessionState,
    warned: Arc<Mutex<Vec<String>>>,
}

fn folder(temp: &Path, program: &str) -> PathBuf {
    let path = temp.join("ship-it");
    fs::create_dir_all(&path).unwrap();
    fs::create_dir_all(temp.join("work")).unwrap();
    let package = r#"{"name": "ship-it", "servo": {"command": ["sh", "./run.sh"]}}"#;
    fs::write(path.join("package.json"), package).unwrap();
    fs::write(path.join("run.sh"), program).unwrap();
    path
}

impl Setup {
    pub(super) fn new(program: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = folder(temp.path(), program);
        let state = SessionState::new();
        let warned = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&warned);
        state.set_warner(Arc::new(move |_, warning| {
            locked(&to).push(warning.message);
        }));
        Self {
            held: Arc::new(Held::of(Folder::read(&path).unwrap())),
            temp,
            state,
            warned,
        }
    }

    fn ctx(&self) -> SessionCtx {
        let id = servo_agent_plugin_sdk::SessionId::from("ses_1");
        self.state
            .ctx(&id, &self.temp.path().join("work"), "ship_it")
    }

    pub(super) async fn register(&self, how: Registering) -> Result<Registry> {
        let host = HostContext::new()
            .with_cwd(self.temp.path().join("work"))
            .with_extension(how);
        let mut registry = Registry::new("ship_it");
        let config = PluginConfig::default().with_host(host);
        let plugin = Outside(Arc::clone(&self.held));
        plugin.register(&mut registry, &config).await?;
        Ok(registry)
    }

    /// Where the program was started.
    pub(super) fn work(&self) -> PathBuf {
        self.temp.path().join("work").canonicalize().unwrap()
    }

    /// What the program wrote into `name` once it has `text`.
    pub(super) fn wait(&self, name: &str, text: &str) -> String {
        let file = self.temp.path().join("work").join(name);
        for _ in 0..400 {
            let held = fs::read_to_string(&file).unwrap_or_default();
            if held.contains(text) {
                return held;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{text} is not in {:?}", fs::read_to_string(&file));
    }

    fn starts(&self) -> usize {
        self.wait("starts", "started").lines().count()
    }

    async fn warning(&self) -> String {
        for _ in 0..400 {
            if let Some(first) = locked(&self.warned).first() {
                return first.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("nobody was warned");
    }
}

fn watch(held: &Arc<Held>, number: u64) -> Watch {
    Watch {
        held: Arc::clone(held),
        number,
        servo_home: None,
        project: PathBuf::from("/work"),
    }
}

fn info() -> SessionInfo {
    let text = String::new;
    let id = servo_agent_plugin_sdk::SessionId::from("ses_1");
    let digest = Sha256Hex::new("");
    SessionInfo::new(
        id,
        text(),
        text(),
        text(),
        text(),
        text(),
        text(),
        digest,
        None,
    )
}

fn slash(held: &Arc<Held>) -> Slash {
    let mut command = OfferedCommand::default();
    command.name = "ship".to_owned();
    Slash {
        held: Arc::clone(held),
        watch: Arc::new(watch(held, 1)),
        command,
    }
}

fn session() -> Arc<dyn SessionHandle> {
    Arc::new(FakeSession::new(servo_agent_core::fold))
}

/// The surface that a slash command runs in.
#[derive(Default)]
struct Surface(Mutex<Vec<String>>);

impl Surface {
    fn hear(&self, what: String) {
        locked(&self.0).push(what);
    }
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, text: &str) {
        self.hear(text.to_owned());
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("no command here asks for them")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        unreachable!("no command here goes to another")
    }

    fn slash_docs(&self) -> Vec<servo_agent_plugin_sdk::CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}

    fn warn(&self, _: &Warning) {}

    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!("no command here asks")
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        self.hear(format!("{title} {}", items.len()));
        Ok(Some(1))
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        self.hear(format!("fill {text}"));
        Ok(())
    }

    async fn page(&self, page: Page) -> Result<()> {
        self.hear(format!("page {}", page.title));
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_program_says_is_registered_and_it_hears_of_its_session() {
    let it = Setup::new(&format!("{START}{ANSWER}"));
    let registry = it.register(Registering::Anew).await.unwrap();
    let all = registry.into_contributions();
    assert_eq!(all.commands()[0].spec().name, "ships");
    assert_eq!(all.slash_commands().len(), 1);
    assert_eq!((all.prompts().len(), all.statuses().len()), (1, 1));
    for used in all.on_used() {
        used.call();
    }
    let manifest = Outside(Arc::clone(&it.held)).manifest();
    assert_eq!(
        (&*manifest.id, &*manifest.description),
        ("ship_it", "Ships it")
    );

    // An agent of the session takes the same program.
    it.register(Registering::Changed).await.unwrap();
    assert_eq!(it.starts(), 1);

    let (watch, ctx) = (watch(&it.held, u64::MAX), it.ctx());
    SessionStartHook::call(&watch, SessionStartInput::new(info()), &ctx)
        .await
        .unwrap();
    let joined = it.wait("heard", "ses_1");
    assert!(joined.contains(env!("CARGO_PKG_VERSION")), "{joined}");
    let turn = servo_agent_plugin_sdk::TurnId::from("t1");
    TurnStartHook::call(&watch, TurnStartInput::new(turn.clone(), vec![]), &ctx)
        .await
        .unwrap();
    UserMessageHook::call(&watch, UserMessageInput::new("go on"), &ctx)
        .await
        .unwrap();
    TurnEndHook::call(&watch, TurnEndInput::new(turn, TurnReason::Completed), &ctx)
        .await
        .unwrap();
    it.wait("heard", "turn.started");
    it.wait("heard", "go on");
    it.wait("heard", "completed");
    let end = SessionEndInput::new(info(), EndReason::Completed);
    SessionEndHook::call(&watch, end, &ctx).await.unwrap();
    it.wait("heard", "session.ended");
    assert!(it.held.running().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slash_command_asks_the_surface_that_it_was_run_in() {
    let it = Setup::new(&format!("{START}{ANSWER}"));
    it.register(Registering::Anew).await.unwrap();
    it.held.open(it.ctx(), None, Path::new("/work"));
    let (slash, surface) = (slash(&it.held), Surface::default());
    slash.run(" all ", &surface, session()).await.unwrap();
    assert_eq!(
        *locked(&surface.0),
        ["hello", "fill typed", "Which? 2", "page T"]
    );
    assert_eq!(
        Status(Arc::clone(&it.held)).status().as_deref(),
        Some("shipping")
    );
    let heard = it.wait("heard", "\"id\":27");
    assert!(heard.contains("\"index\":1"), "{heard}");
    assert!(heard.contains("Servo has no ui.sing"), "{heard}");
    assert!(heard.contains("that this belongs to is over"), "{heard}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_ends_is_started_again_while_it_is_the_same() {
    let it = Setup::new(&format!("{START}{ANSWER}"));
    it.register(Registering::Anew).await.unwrap();
    it.held.open(it.ctx(), None, Path::new("/work"));
    let surface = Surface::default();
    for starts in 2..=3 {
        let ended = slash(&it.held).run("end", &surface, session()).await;
        assert!(ended.unwrap_err().message().contains("ended"));
        for _ in 0..400 {
            if it.starts() == starts && it.held.running().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(it.starts(), starts);
    }
    let _ = slash(&it.held).run("end", &surface, session()).await;
    let why = it.warning().await;
    assert!(why.contains("It has ended 3 times"), "{why}");
    let gone = slash(&it.held).run("all", &surface, session()).await;
    assert!(gone.unwrap_err().message().contains("is not running"));

    // Only a reload starts it again, once the session goes by it.
    it.register(Registering::Changed).await.unwrap();
    assert!(it.held.running().is_none());
    let all = it.register(Registering::Anew).await.unwrap();
    assert!(it.held.running().is_none());
    for used in all.into_contributions().on_used() {
        used.call();
    }
    assert!(it.held.running().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_whose_files_changed_is_not_started_again() {
    let it = Setup::new(&format!("{START}{ANSWER}"));
    it.register(Registering::Anew).await.unwrap();
    it.held.open(it.ctx(), None, Path::new("/work"));
    fs::write(it.held.folder.path.join("more.sh"), "").unwrap();
    let _ = slash(&it.held)
        .run("end", &Surface::default(), session())
        .await;
    let why = it.warning().await;
    assert!(why.contains("Its files changed since"), "{why}");
    assert_eq!(it.starts(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_that_does_not_join_is_refused() {
    let why = async |program: &str| {
        let it = Setup::new(program);
        let refused = it.register(Registering::Anew).await;
        let Err(error) = refused else {
            panic!("it is registered")
        };
        error.message().to_owned()
    };
    let ended = why("echo 'no idea' >&2; exit 1").await;
    assert!(
        ended.contains("no idea (before it called joinSession)"),
        "{ended}"
    );
    let other = r#"echo '{"id": 1, "method": "join", "params": {"protocol": 99}}'; cat"#;
    assert!(why(other).await.contains("speaks version 99"));
    let odd = r#"echo '{"id": 1, "method": "join", "params": {"protocol": "x"}}'; cat"#;
    assert!(why(odd).await.contains("join cannot be read"));
}

#[test]
fn two_plugins_cannot_have_one_name() {
    let temp = tempfile::tempdir().unwrap();
    let path = folder(temp.path(), "");
    let given = GivenPlugins::from(vec![path.clone()]);
    assert!(!given.is_empty() && given == GivenPlugins::from(vec![path.clone()]));
    let text = serde_json::to_string(&given).unwrap();
    assert_eq!(serde_json::from_str::<GivenPlugins>(&text).unwrap(), given);
    let (sources, settings) = (Sources::new(temp.path()), PluginSettings::default());
    let prices = PriceTable::default();
    let reading = Reading {
        sources: &sources,
        settings: &settings,
        prices: &prices,
    };
    let mut all = Vec::new();
    given.add_to(&mut all, &reading).unwrap();
    // The same one for an agent, and not another program.
    let mut agents = Vec::new();
    given.add_to(&mut agents, &reading).unwrap();
    assert!(Arc::ptr_eq(&all[0], &agents[0]));
    let about = all[0].manifest().description.into_owned();
    assert!(about.starts_with("A plugin of yours, in "), "{about}");
    let twice = GivenPlugins::from(vec![path.clone(), path]);
    let refused = twice.add_to(&mut Vec::new(), &reading).unwrap_err();
    assert!(refused.message().contains("a plugin named ship_it already"));
}

/// Keeps what it is asked, in place of the plugin for canvases.
#[derive(Default)]
struct Keeps {
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl SessionCanvases for Keeps {
    fn list(&self, _: &SessionCtx) -> Result<connection::Canvases> {
        Ok(connection::Canvases::default())
    }
    async fn read(
        &self,
        _: &SessionCtx,
        _: connection::ReadCanvas,
    ) -> Result<connection::CanvasPage> {
        Ok(connection::CanvasPage::default())
    }
    async fn started_again(&self, _: &SessionCtx, names: &[String]) {
        locked(&self.asked).push(format!("again {}", names.join(" ")));
    }
    fn keep(&self, _: &SessionCtx, _: connection::KeepForCanvas) -> Result<()> {
        Ok(())
    }
    fn set_icon(&self, _: &SessionCtx, _: connection::SetCanvasIcon) -> Result<()> {
        Ok(())
    }
    fn allow(&self, _: &SessionCtx, _: connection::AllowCanvasSite) -> Result<()> {
        Ok(())
    }
    fn keep_drawing(&self, _: &SessionCtx, _: connection::KeepDrawing) -> Result<()> {
        Ok(())
    }
    async fn call(
        &self,
        _: &SessionCtx,
        _: connection::CallCanvas,
    ) -> Result<connection::CanvasCalled> {
        Ok(connection::CanvasCalled::new(Value::Null))
    }
    async fn open(&self, _: &SessionCtx, name: &str, input: Value) -> Result<()> {
        locked(&self.asked).push(format!("open {name} {input}"));
        Ok(())
    }
    fn close(&self, _: &SessionCtx, name: &str) -> Result<()> {
        locked(&self.asked).push(format!("close {name}"));
        Ok(())
    }
    fn update(&self, _: &SessionCtx, name: &str, data: Value) -> Result<()> {
        locked(&self.asked).push(format!("update {name} {data}"));
        Ok(())
    }
}

const BOARD: &str = r#"
say() { echo "$1" >> heard; }
number() { rest=${line#*\"$1\":}; echo "$rest" | sed 's/[^0-9].*//'; }
echo '{"id": 1, "method": "join", "params": {"protocol": 1, "canvases": [{"name": "board", "title": "Board", "icon": "rocket", "about": "Look", "page": "board.html", "input": {"type": "object", "properties": {"env": {"type": "string"}}}, "actions": [{"name": "merge", "about": "Merge it", "reads": true}]}]}}'
while read -r line; do
  say "$line"
  case "$line" in
    *canvas.start*) echo '{"id": '$(number id)', "result": {"result": [1]}}' ;;
    *canvas.act*) echo '{"id": '$(number id)', "result": {}}' ;;
  esac
done
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_canvases_of_a_plugin_are_offered_and_lead_to_its_program() {
    let it = Setup::new(BOARD);
    let page = it.held.folder.path.join("board.html");
    fs::write(&page, "<p>as it was started</p>").unwrap();
    let (keeps, link) = (Arc::new(Keeps::default()), CanvasLink::default());
    let host = HostContext::new()
        .with_cwd(it.temp.path().join("work"))
        .with_extension(Registering::Anew)
        .with_extension(link.clone())
        .with_service::<dyn SessionCanvases>(keeps.clone());
    let mut registry = Registry::new("ship_it");
    let config = PluginConfig::default().with_host(host);
    let plugin = Outside(Arc::clone(&it.held));
    plugin.register(&mut registry, &config).await.unwrap();
    let board = Arc::clone(&link.offered()[0]);
    let spec = board.spec();
    assert_eq!(
        (&*spec.name, &*spec.title, &*spec.about),
        ("board", "Board", "Look")
    );
    assert!(spec.actions[0].reads);
    assert_eq!(spec.icon.as_deref(), Some("rocket"));
    // What a command writes there later is not shown.
    fs::write(&page, "other").unwrap();
    assert_eq!(board.page().await.unwrap(), "<p>as it was started</p>");

    let ctx = it.ctx();
    let opened = board.open(&ctx, Value::Null).await.unwrap();
    assert_eq!(opened, CanvasOpened::with(json!([1])));
    assert_eq!(
        board.act(&ctx, "merge", json!({"n": 1})).await.unwrap(),
        Value::Null
    );
    it.wait("heard", r#""input":{"n":1}"#);
    let odd = board.open(&ctx, json!({"env": 1})).await.unwrap_err();
    assert!(odd.message().contains("does not fit"), "{odd:?}");
    assert!(board.act(&ctx, "none", Value::Null).await.is_err());
}

const LIVE: &str = r#"
number() { rest=${line#*\"$1\":}; echo "$rest" | sed 's/[^0-9].*//'; }
echo '{"id": 1, "method": "join", "params": {"protocol": 1, "canvases": [{"name": "live"}, {"name": "page", "page": "board.html"}]}}'
while read -r line; do
  echo "$line" >> heard
  case "$line" in
    *canvas.start*'"n":1'*) echo '{"id": '$(number id)', "result": {"address": "http://127.0.0.1:4000/", "title": "Now"}}' ;;
    *canvas.start*'"n":2'*) echo '{"id": '$(number id)', "result": {}}' ;;
    *canvas.start*) echo '{"id": '$(number id)', "result": {"address": "http://127.0.0.1:4000/"}}' ;;
    *canvas.stop*) echo '{"id": '$(number id)', "result": {}}' ;;
  esac
done
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canvas_without_a_page_says_where_its_server_is() {
    let it = Setup::new(LIVE);
    fs::write(it.held.folder.path.join("board.html"), "").unwrap();
    it.register(Registering::Anew).await.unwrap();
    let ctx = it.ctx();
    it.held.open(it.ctx(), None, it.temp.path());
    let joined = locked(&it.held.joined).clone().unwrap();
    let boards = joined.canvases.into_iter().map(|offered| canvases::Board {
        held: Arc::downgrade(&it.held),
        offered,
    });
    let boards: Vec<_> = boards.collect();
    let opened = boards[0].open(&ctx, json!({"n": 1})).await.unwrap();
    let at = CanvasOpened::at("http://127.0.0.1:4000/").with_title(Some("Now".to_owned()));
    assert_eq!(opened, at);
    let none = boards[0].open(&ctx, json!({"n": 2})).await.unwrap_err();
    assert!(none.message().contains("return the url"), "{none:?}");
    let both = boards[1].open(&ctx, Value::Null).await.unwrap_err();
    assert!(both.message().contains("only one"), "{both:?}");
    boards[0].closed(&ctx);
    it.wait("heard", "canvas.stop");
}

#[test]
fn a_canvas_that_cannot_be_shown_is_refused_at_the_start() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a.html"), "a").unwrap();
    let canvas = |name: &str, page: &str, input: Value| {
        serde_json::from_value(json!({"name": name, "page": page, "input": input})).unwrap()
    };
    let fine = canvas("a", "a.html", json!({}));
    let all: Vec<servo_agent_plugin_sdk::protocol::plugins::OfferedCanvas> = vec![fine];
    assert_eq!(canvases::pages(temp.path(), &all).unwrap()["a"], "a");
    for (canvas, why) in [
        (canvas("A b", "a.html", json!({})), "lower-case"),
        (canvas("b", "b.html", json!({})), "cannot be shown"),
        (
            canvas("b", "a.html", json!({"type": "string"})),
            "schema of an object",
        ),
        (canvas("a", "a.html", json!({})), "is there twice"),
    ] {
        let all = [all.clone(), vec![canvas]].concat();
        let refused = canvases::pages(temp.path(), &all).unwrap_err();
        assert!(refused.message().contains(why), "{refused:?}");
    }
}
