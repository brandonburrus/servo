use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::json;
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::protocol::connection::{
    CallCanvas, CanvasData, CanvasDrawn, Canvases, DrawCanvas, KeepForCanvas, LookAtCanvas,
    ReadCanvas,
};
use servo_agent_plugin_sdk::{
    Canvas, CanvasAction, CanvasLink, CanvasSurface, ChildSpec, FileHost, SessionOps, SessionRef,
    SessionState, Spawned,
};

use super::*;
use crate::tests::Capture;

/// A session with a folder, and everything that was recorded in it.
struct Session {
    ctx: SessionCtx,
    origin: WorkOrigin,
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
            .with_actions(vec![
                CanvasAction::new("add", "Add to it").with_input(number()),
                CanvasAction::new("get", "Read it").with_reads(true),
            ])
    }

    async fn page(&self) -> Result<String> {
        Ok("<p>board".to_owned())
    }

    async fn open(&self, _: &SessionCtx, _: Value) -> Result<Value> {
        Ok(json!({"count": 0}))
    }

    async fn act(&self, _: &SessionCtx, action: &str, input: Value) -> Result<Value> {
        Ok(match action {
            "get" => json!("a secret"),
            _ => input,
        })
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
        let temp = tempfile::tempdir().unwrap();
        let state = SessionState::new();
        state.set_session_dir(Some(temp.path().join("session")));
        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace("secret", "[hidden]")
        })));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&recorded);
        state.set_recorder(Arc::new(move |_, kind, data| {
            assert_eq!(kind, servo_agent_plugin_sdk::view::CanvasNote::KIND);
            locked(&to).push(data);
        }));
        let ctx = state.ctx(&SessionId::from("s"), temp.path(), crate::ID);
        let link = CanvasLink::from(true);
        Self {
            temp,
            command: CanvasCommand(Arc::new(Hub::new(link.clone()))),
            link,
            session: Arc::new(Session { ctx, origin }),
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
    let later = CanvasCommand(Arc::new(Hub::new(CanvasLink::from(true))));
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
