use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::json;
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::protocol::connection::{
    AllowCanvasSite, CallCanvas, CanvasData, CanvasDrawn, Canvases, DrawCanvas, KeepDrawing,
    KeepForCanvas, LookAtCanvas, ReadCanvas, SetCanvasIcon,
};
use servo_agent_plugin_sdk::{
    BrowserAllowed, CallId, CancellationToken, Canvas, CanvasAction, CanvasLink, CanvasOpened,
    CanvasSurface, ChildSpec, FileHost, GrantDecision, GrantRequest, PluginConfig, SessionOps,
    SessionRef, SessionState, Spawned,
};

use super::*;
use crate::sites::Sites;
use crate::tests::Capture;

/// A session with a folder, and everything that was recorded in it.
struct Session {
    ctx: SessionCtx,
    origin: WorkOrigin,
    /// What the owner was asked to let a page load from, as `page: site`.
    asked: Mutex<Vec<String>>,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.ctx.session_id().clone()
    }

    fn model(&self) -> String {
        "a/b".to_owned()
    }

    fn depth(&self) -> u8 {
        0
    }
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

    /// The owner lets a page have whatever is called a CDN.
    async fn ask_browser(
        &self,
        wants: GrantRequest,
        _: Option<&CallId>,
        _: &CancellationToken,
    ) -> Result<BrowserAllowed> {
        let GrantRequest::PageSite { page, site, .. } = wants else {
            unreachable!("it has no browser")
        };
        locked(&self.asked).push(format!("{page}: {site}"));
        Ok(match site.starts_with("cdn.") {
            true => BrowserAllowed::for_long(GrantDecision::Once),
            false => BrowserAllowed::refused(format!("the user did not allow {site}")),
        })
    }
}

/// Reads what is below a folder, and nothing else.
struct Files(PathBuf);

#[async_trait]
impl FileHost for Files {
    async fn read_file(&self, cwd: &Path, path: &str, most: usize) -> Result<Vec<u8>> {
        let path = cwd.join(path);
        assert!(path.starts_with(&self.0), "{} is asked for", path.display());
        let bytes = std::fs::read(&path).map_err(|error| Error::Invalid(error.to_string()))?;
        match bytes.len() > most {
            true => Err(Error::Invalid("too large".to_owned())),
            false => Ok(bytes),
        }
    }
}

/// An app that has the session in view, or not.
#[derive(Default)]
struct App {
    is_in_view: bool,
    told: Mutex<Vec<String>>,
}

#[async_trait]
impl CanvasSurface for App {
    async fn draw(&self, draw: DrawCanvas) -> Result<CanvasDrawn> {
        let mut drawn = CanvasDrawn::default();
        drawn.is_shown = self.is_in_view;
        drawn.errors = (1..=7).map(|it| format!("error {it}\nsecret")).collect();
        locked(&self.told).push(format!("draw {} {}", draw.name, draw.version));
        Ok(drawn)
    }

    async fn look(&self, _: LookAtCanvas) -> Result<CanvasSeen> {
        let mut seen = CanvasSeen::default();
        if self.is_in_view {
            seen.text = Some("é".repeat(TEXT_MOST));
            seen.log = vec!["a line".to_owned()];
        }
        Ok(seen)
    }

    fn changed(&self, canvases: &Canvases) {
        let open = canvases.canvases.iter().filter(|it| it.is_open);
        let names: Vec<&str> = open.map(|it| it.name.as_str()).collect();
        locked(&self.told).push(format!("open: {}", names.join(" ")));
    }

    fn data(&self, data: &CanvasData) {
        locked(&self.told).push(format!("{} {}", data.name, data.data));
    }
}

/// A plugin's canvas, which counts.
struct Board;

fn number() -> Map<String, Value> {
    let schema =
        json!({"type": "object", "properties": {"by": {"type": "integer"}}, "required": ["by"]});
    schema.as_object().unwrap().clone()
}

#[async_trait]
impl Canvas for Board {
    fn spec(&self) -> CanvasSpec {
        CanvasSpec::new("board", "Board")
            .with_about("Counts".to_owned())
            .with_icon(Some("rocket".to_owned()))
            .with_actions(vec![
                CanvasAction::new("add", "Add to it").with_input(number()),
                CanvasAction::new("get", "Read it").with_reads(true),
            ])
    }

    async fn page(&self) -> Result<String> {
        Ok("<p>board".to_owned())
    }

    async fn open(&self, _: &SessionCtx, _: Value) -> Result<CanvasOpened> {
        Ok(CanvasOpened::with(json!({"count": 0})))
    }

    async fn act(&self, _: &SessionCtx, action: &str, input: Value) -> Result<Value> {
        Ok(match action {
            "get" => json!("a secret"),
            _ => input,
        })
    }
}

/// One that has its page on a server, which is another one each time.
#[derive(Default)]
struct Live {
    heard: Mutex<Vec<String>>,
}

#[async_trait]
impl Canvas for Live {
    fn spec(&self) -> CanvasSpec {
        CanvasSpec::new("live", "Live")
    }

    async fn page(&self) -> Result<String> {
        unreachable!("it has none")
    }

    async fn open(&self, _: &SessionCtx, input: Value) -> Result<CanvasOpened> {
        let mut heard = locked(&self.heard);
        heard.push(format!("open {input}"));
        if input == json!({"fails": true}) {
            return Err(Error::Invalid("no".to_owned()));
        }
        let address = format!("http://127.0.0.1:4000/{}", heard.len());
        Ok(CanvasOpened::at(address).with_title(Some("Now".to_owned())))
    }

    async fn act(&self, _: &SessionCtx, _: &str, _: Value) -> Result<Value> {
        unreachable!("it has no actions")
    }

    fn closed(&self, _: &SessionCtx) {
        locked(&self.heard).push("closed".to_owned());
    }
}

struct Setup {
    temp: tempfile::TempDir,
    command: CanvasCommand,
    link: CanvasLink,
    session: Arc<Session>,
    recorded: Arc<Mutex<Vec<Value>>>,
}

impl Setup {
    fn new() -> Self {
        Self::of(WorkOrigin::Owner)
    }

    fn of(origin: WorkOrigin) -> Self {
        Self::with(origin, Sites::default())
    }

    fn with(origin: WorkOrigin, sites: Sites) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let state = SessionState::new();
        state.set_session_dir(Some(temp.path().join("session")));
        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace("secret", "[hidden]")
        })));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&recorded);
        state.set_recorder(Arc::new(move |_, kind, data| {
            let kinds = [servo_agent_plugin_sdk::view::CanvasNote::KIND, "site"];
            assert!(kinds.contains(&kind), "{kind}");
            locked(&to).push(data);
        }));
        let ctx = state.ctx(&SessionId::from("s"), temp.path(), crate::ID);
        let link = CanvasLink::from(true);
        Self {
            temp,
            command: CanvasCommand(Arc::new(Hub::new(link.clone(), Arc::default(), sites))),
            link,
            session: Arc::new(Session {
                ctx,
                origin,
                asked: Mutex::default(),
            }),
            recorded,
        }
    }

    fn file(&self, name: &str, holds: &str) {
        let path = self.temp.path().join("work").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, holds).unwrap();
    }

    async fn run(&self, line: &str) -> (i32, String, String) {
        let args = line.split_whitespace().map(str::to_owned).collect();
        let work = self.temp.path().join("work");
        let mut invocation = Invocation::new(args, work.clone());
        invocation.session = Some(self.session.clone());
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out.clone(), err.clone()).with_file_host(Arc::new(Files(work)));
        let code = self.command.invoke(invocation, io).await.unwrap();
        (code, out.text(), err.text())
    }

    async fn done(&self, line: &str) -> String {
        let (code, out, err) = self.run(line).await;
        assert_eq!((code, err.as_str()), (0, ""), "{line}");
        out
    }

    async fn refused(&self, line: &str) -> String {
        let (code, out, err) = self.run(line).await;
        assert_eq!((code, out.as_str()), (1, ""), "{line}: {err}");
        err
    }
}

#[tokio::test]
async fn a_page_is_saved_and_then_shown_with_what_it_says() {
    let it = Setup::new();
    it.file(
        "out/Costs.html",
        "<title>The secret</title><script src=js/a.js></script>",
    );
    it.file("out/js/a.js", "1");
    let app = Arc::new(App {
        is_in_view: true,
        ..App::default()
    });
    let attached = it.link.attach(app.clone());
    let out = it.done("show out/Costs.html").await;
    assert!(
        out.starts_with("Shown as \"costs\".\nFrom the page: error 1 [hidden]\n"),
        "{out}"
    );
    assert!(
        out.ends_with("error 5 [hidden]\nFrom the page: 2 more\n"),
        "{out}"
    );
    assert_eq!(*locked(&app.told), ["open: costs", "draw costs 1"]);
    let shown = json!({"name": "costs", "title": "The [hidden]", "version": 1});
    assert_eq!(*locked(&it.recorded), [shown]);
    let page = it
        .command
        .0
        .read(&it.session.ctx, ReadCanvas::new("costs"))
        .await
        .unwrap();
    assert!(page.html.ends_with("<script>1</script>"), "{}", page.html);
    // With nobody there it is kept all the same.
    drop(attached);
    let out = it.done("show out/Costs.html --title=Again").await;
    assert!(out.starts_with("Saved as \"costs\"."), "{out}");
    assert_eq!(it.done("ls").await, "costs  open  Again, version 2\n");
}

#[tokio::test]
async fn a_page_has_a_copy_of_the_styles_unless_it_is_plain() {
    let it = Setup::new();
    it.file("a.html", "<p>a");
    let page = async |name: &str| {
        let asked = ReadCanvas::new(name);
        it.command.0.read(&it.session.ctx, asked).await.unwrap()
    };
    it.done("show a.html").await;
    assert_eq!(page("a").await.styles.as_deref(), Some(styles()));
    assert_eq!(page("a").await.html, "<p>a");
    assert_eq!(it.done("style a").await, it.done("style").await);
    // Later ones change nothing for it.
    let kept = it.temp.path().join("session/plugins/canvas/a/servo.css");
    std::fs::write(&kept, "old").unwrap();
    it.done("show a.html").await;
    assert_eq!(page("a").await.styles.as_deref(), Some("old"));
    it.done("show a.html --plain").await;
    assert_eq!(page("a").await.styles, None);
    it.done("show a.html --plain --name b").await;
    assert!(it.refused("style b").await.contains("no styles"));
    assert!(it.refused("style c").await.contains("no canvas c"));
    // The model does not read them as part of the page.
    assert!(it.done("read a").await.ends_with("last:\n<p>a\n"));
}

#[tokio::test]
async fn a_page_loads_from_the_sites_that_the_user_lets_it() {
    let settings = json!({"sites": {"fonts.test": "allow", "ads.test": "deny"}});
    let config = PluginConfig::new(settings.as_object().unwrap().clone());
    let it = Setup::with(WorkOrigin::Owner, Sites::of(&config).unwrap());
    it.file("a.html", "<title>A page</title>");
    let hub = &it.command.0;
    let sites = async |name: &str| {
        let asked = ReadCanvas::new(name);
        hub.read(&it.session.ctx, asked).await.unwrap().sites
    };
    let lines = async |line: &str| {
        let out = it.done(line).await;
        let lines: Vec<String> = out.lines().skip(1).map(str::to_owned).collect();
        lines
    };
    let line =
        "show a.html --site cdn.test --site=https://api.test/ --site ads.test --site fonts.test";
    assert_eq!(
        lines(line).await,
        [
            "It may load from cdn.test.",
            "It may not load from api.test: the user did not allow api.test.",
            "It may not load from ads.test: the user's settings do not allow ads.test.",
            "It may load from fonts.test.",
        ]
    );
    let asked = ["A page: cdn.test", "A page: api.test"];
    assert_eq!(*locked(&it.session.asked), asked);
    assert_eq!(sites("a").await, ["cdn.test", "fonts.test"]);
    assert_eq!(
        hub.list(&it.session.ctx).unwrap().canvases[0].sites,
        ["cdn.test"]
    );
    assert!(locked(&it.recorded).contains(&json!({"name": "a", "site": "cdn.test"})));

    // The next version has them without a question, and a page of another name has not.
    it.done("show a.html --site cdn.test").await;
    it.done("show a.html --name b").await;
    assert_eq!(locked(&it.session.asked).len(), 2);
    assert_eq!(sites("a").await, ["cdn.test", "fonts.test"]);
    assert_eq!(sites("b").await, ["fonts.test"]);

    // The owner can let it have one below the page.
    let allow = |name: &str, site: &str| {
        let asked = AllowCanvasSite::new(name, site);
        hub.allow(&it.session.ctx, asked)
            .map_err(|it| it.message().to_owned())
    };
    allow("b", "api.test").unwrap();
    assert_eq!(sites("b").await, ["api.test", "fonts.test"]);
    for (name, site, why) in [
        ("b", "ads.test", "settings do not allow"),
        ("b", "127.0.0.1", "is no site"),
        ("c", "api.test", "no canvas c"),
    ] {
        assert!(
            allow(name, site).unwrap_err().contains(why),
            "{name} {site}"
        );
    }
    for number in 0..18 {
        allow("b", &format!("a{number}.test")).unwrap();
    }
    allow("b", "a18.test").unwrap();
    assert!(allow("b", "a19.test").unwrap_err().contains("at most 20"));

    let (code, _, err) = it.run("show a.html --site http://a.test").await;
    assert_eq!(code, 2);
    assert!(err.contains("is no site"), "{err}");
}

#[tokio::test]
async fn an_icon_is_the_models_until_the_owner_chooses_one() {
    let it = Setup::new();
    it.link.offer("board", vec![Arc::new(Board)]);
    it.file("a.html", "<p>a");
    let icon = |name: &str| {
        let all = it.command.0.list(&it.session.ctx).unwrap().canvases;
        let found = all.into_iter().find(|it| it.name == name).unwrap();
        (found.icon, found.has_own_icon)
    };
    let sets = |name: &str, icon: Option<&str>| {
        let asked = SetCanvasIcon::new(name, icon.map(str::to_owned));
        it.command.0.set_icon(&it.session.ctx, asked)
    };
    let some = |icon: &str, is_own| (Some(icon.to_owned()), is_own);
    it.done("show a.html").await;
    assert_eq!(icon("a"), (None, false));
    it.done("show a.html --icon chart-line").await;
    it.done("show a.html").await;
    assert_eq!(icon("a"), some("chart-line", false));
    sets("a", Some("star")).unwrap();
    it.done("show a.html --icon table").await;
    assert_eq!(icon("a"), some("star", true));
    sets("a", None).unwrap();
    assert_eq!(icon("a"), some("table", false));
    assert_eq!(icon("board"), some("rocket", false));
    it.done("open board").await;
    assert_eq!(icon("board"), some("rocket", false));
    for (name, icon) in [("none", Some("star")), ("a", Some("../x"))] {
        sets(name, icon).unwrap_err();
    }
    let (code, _, err) = it.run("show a.html --icon No!").await;
    assert_eq!((code, err.contains("chart-line")), (2, true), "{err}");
}

#[tokio::test]
async fn diagrams_come_back_with_the_page() {
    let it = Setup::new();
    it.file("a.html", "<p>a");
    it.done("show a.html").await;
    let hub = &it.command.0;
    let keep = |name: &str| {
        let kept = KeepDrawing::new(name, "pie", "<svg/>");
        hub.keep_drawing(&it.session.ctx, kept)
    };
    keep("a").unwrap();
    assert!(keep("b").unwrap_err().message().contains("no canvas b"));
    it.done("show a.html").await;
    let page = hub.read(&it.session.ctx, ReadCanvas::new("a")).await;
    assert_eq!(page.unwrap().drawings["pie"], "<svg/>");
}

#[tokio::test]
async fn a_page_that_cannot_be_shown_is_not_kept() {
    let it = Setup::new();
    it.file("a.html", "<img src=../out.png>");
    it.file("b.html", "<img src=gone.png>");
    assert!(
        it.refused("show a.html")
            .await
            .contains("outside of its folder")
    );
    assert!(it.refused("show b.html").await.contains("names gone.png"));
    it.link.offer("board", vec![Arc::new(Board)]);
    it.file("board.html", "");
    assert!(
        it.refused("show board.html")
            .await
            .contains("another --name")
    );
    assert!(it.done("ls").await.starts_with("board  closed"));
    for line in [
        "show",
        "show a b",
        "show a --name ../x",
        "show a --name",
        "show a --at x",
        "nothing",
        "read",
        "do board",
        "do board fly",
        "do board add --by x",
    ] {
        let (code, _, err) = it.run(line).await;
        assert_eq!(code, 2, "{line}: {err}");
    }
}

#[tokio::test]
async fn a_page_is_read_as_the_user_sees_it_or_from_its_file() {
    let it = Setup::new();
    it.file("a.html", "<p>secret");
    it.done("show a.html").await;
    it.command
        .0
        .keep(
            &it.session.ctx,
            KeepForCanvas::new("a", Some(json!({"n": 1}))),
        )
        .unwrap();
    let out = it.done("read a").await;
    assert!(
        out.contains("as it was shown last:\n<p>[hidden]\nIt keeps: {\"n\":1}"),
        "{out}"
    );
    let _app = it.link.attach(Arc::new(App {
        is_in_view: true,
        ..App::default()
    }));
    let out = it.done("read a").await;
    assert!(out.contains(&format!("é\n[{TEXT_MOST} more bytes were left out]\n")));
    assert!(out.contains("Its console: a line"));
    assert!(it.refused("read b").await.contains("no canvas b"));
}

#[tokio::test]
async fn a_closed_one_can_be_opened_again() {
    let it = Setup::new();
    let app = Arc::new(App::default());
    let _app = it.link.attach(app.clone());
    it.file("a.html", "a");
    it.done("show a.html").await;
    it.done("close a").await;
    assert!(it.done("ls").await.starts_with("a  closed"));
    assert!(
        it.done("open a")
            .await
            .contains("not have this session in view")
    );
    assert_eq!(
        *locked(&app.told),
        ["open: a", "draw a 1", "open: ", "open: a", "draw a 1"]
    );
}

#[tokio::test]
async fn a_plugin_s_canvas_is_opened_and_used() {
    let it = Setup::new();
    it.link.offer("board", vec![Arc::new(Board)]);
    let app = Arc::new(App {
        is_in_view: true,
        ..App::default()
    });
    let _app = it.link.attach(app.clone());
    let about = it.done("ls board").await;
    assert!(
        about.contains("canvas do board add  Add to it") && about.contains("--by"),
        "{about}"
    );
    let ctx = &it.session.ctx;
    assert!(
        it.command.0.update(ctx, "board", json!(1)).is_err(),
        "it is not open"
    );
    it.done("open board").await;
    let page = it
        .command
        .0
        .read(ctx, ReadCanvas::new("board"))
        .await
        .unwrap();
    assert_eq!(
        (page.html.as_str(), page.data),
        ("<p>board", Some(json!({"count": 0})))
    );
    it.command.0.update(ctx, "board", json!(2)).unwrap();
    assert!(locked(&app.told).contains(&"board 2".to_owned()));
    assert_eq!(it.done("do board add --by 3").await, "{\n  \"by\": 3\n}\n");
    assert_eq!(it.done("do board get").await, "a [hidden]\n");
    let call = CallCanvas::new("board", "fly", Value::Null);
    assert!(it.command.0.call(ctx, call).await.is_err());
    let line = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let effect = async |args: &str| it.command.effect(&line(args)).await;
    assert_eq!(effect("do board add --by 3").await, CommandEffect::Acts);
    assert_eq!(effect("do board get").await, CommandEffect::Session);
    assert_eq!(effect("show a.html b c").await, CommandEffect::Session);
    // Without its plugin there is nothing to show.
    let later = CanvasCommand(Arc::new(Hub::new(
        CanvasLink::from(true),
        Arc::default(),
        Sites::default(),
    )));
    assert!(later.0.list(ctx).unwrap().canvases.is_empty());
}

#[tokio::test]
async fn an_agent_has_none() {
    let it = Setup::of(WorkOrigin::Agent);
    assert!(
        it.refused("ls")
            .await
            .contains("only the session that the user talks to")
    );
}

#[test]
fn every_subcommand_has_a_page_that_starts_with_how_it_is_used() {
    for (name, help) in pages::PAGES {
        assert!(help.starts_with(&format!("usage: canvas {name}")), "{name}");
        assert!(pages::HELP.contains(&format!("canvas {name} ")), "{name}");
    }
}

#[tokio::test]
async fn a_page_from_a_server_keeps_its_address_while_the_server_changes() {
    let it = Setup::new();
    let live = Arc::new(Live::default());
    it.link.offer("a", vec![live.clone() as Arc<dyn Canvas>]);
    let (hub, ctx) = (&it.command.0, &it.session.ctx);
    let open = |input: Value| hub.open(ctx, "live", input);
    open(json!({"a": 1})).await.unwrap();
    let read = || hub.read(ctx, ReadCanvas::new("live"));
    let page = read().await.unwrap();
    let address = page.address.unwrap();
    assert!(address.ends_with("/1"), "{address}");
    assert_eq!((page.version, page.html.as_str()), (1, ""));
    assert_eq!(hub.list(ctx).unwrap().canvases[0].title, "Now");

    // The plugin was started again, and has another server.
    hub.started_again(ctx, &["other".to_owned(), "live".to_owned()])
        .await;
    let page = read().await.unwrap();
    let again = page.address.unwrap();
    assert_eq!(
        (page.version, again.as_str()),
        (2, &*format!("{}/2", &address[..address.len() - 2]))
    );

    // The owner closes it, and opens it again as it was.
    hub.close(ctx, "live").unwrap();
    hub.started_again(ctx, &["live".to_owned()]).await;
    open(Value::Null).await.unwrap();
    let opened = r#"open {"a":1}"#;
    assert_eq!(
        *locked(&live.heard),
        [opened, opened, "closed", opened],
        "nothing is opened that is closed"
    );

    // Another time that the session is there, whoever shows it has it opened.
    let later = Hub::new(it.link.clone(), Arc::default(), Sites::default());
    let (one, two) = tokio::join!(
        later.read(ctx, ReadCanvas::new("live")),
        later.read(ctx, ReadCanvas::new("live"))
    );
    assert_eq!(one.unwrap().address, two.unwrap().address);
    assert_eq!(locked(&live.heard).len(), 5);

    open(json!({"fails": true})).await.unwrap_err();
    it.link.offer("a", Vec::new());
    let gone = Hub::new(it.link.clone(), Arc::default(), Sites::default());
    let gone = gone.read(ctx, ReadCanvas::new("live")).await.unwrap_err();
    assert!(gone.message().contains("is gone"), "{gone}");
}
