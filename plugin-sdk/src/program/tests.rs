use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, Lines, duplex};

use super::*;

#[derive(Deserialize, JsonSchema)]
struct Asked {
    /// Which one
    service: String,
    #[serde(default)]
    replicas: u32,
}

async fn look_up(asked: Asked, context: ToolContext) -> Result<Value> {
    if asked.service == "gone" {
        return Err(Error::Invalid("there is no service gone".to_owned()));
    }
    let store = context.session.store(StoreScope::Project);
    let count = store.get::<u32>("count").await?.unwrap_or_default() + 1;
    store.set("count", count).await?;
    Ok(json!({ "service": asked.service, "replicas": asked.replicas, "count": count }))
}

async fn nothing(_: (), _: ToolContext) -> std::result::Result<(), Infallible> {
    Ok(())
}

async fn before(call: ToolCall, context: HookContext) -> std::result::Result<Before, String> {
    Ok(match &*call.line {
        "no" => Before::Refuse(format!("never, {}", context.subagent)),
        "old" => Before::Change("new".to_owned()),
        "broken" => return Err("no idea".to_owned()),
        _ => Before::Run,
    })
}

fn plugin() -> PluginBuilder {
    let waits = Tool::new("waits", "Until it is stopped", |(): (), _| async {
        std::future::pending::<()>().await;
        Ok::<_, Infallible>(())
    });
    let falls = Tool::new("falls", "Over", |(): (), _| async {
        assert!(std::env::var_os("NOT_THERE").is_some(), "on purpose");
        Ok::<_, Infallible>(())
    });
    PluginBuilder::new("What is deployed")
        .prompt("On Fridays.")
        .tool(Tool::new("deploys", "Show what runs where", look_up).reads_only())
        .tool(Tool::group(
            "many",
            "Some",
            [Tool::new("one", "One", nothing).asks()],
        ))
        .tool(waits)
        .tool(falls)
        .tool_before(before)
        .tool_after(|result, _| async move {
            let is_secret = result.text.contains("hunter2");
            Ok::<_, Infallible>(is_secret.then(|| "hidden".to_owned()))
        })
        .model_before(|request, _| async move {
            let too_many = request.messages > 9;
            Ok::<_, Infallible>(too_many.then(|| format!("{} is full", request.model)))
        })
        .command(
            SlashCommand::new("deploy", "Deploy it", |args, context| async move {
                let rows = vec![PickRow::new("api", None), PickRow::new("web", None)];
                let at = context.pick("Which?", rows).await?;
                context.session.set_status(Some("deploying")).await?;
                Ok::<_, Error>(format!("{args} {at:?}"))
            })
            .usage("[service]"),
        )
        .canvas(
            Canvas::with_page("board", "A board", "board", |asked: Asked, _| async move {
                Ok::<_, Infallible>(json!([asked.service]))
            })
            .title("Board")
            .icon("rocket")
            .reading_action("double", "Twice", |asked: Asked, context| async move {
                context.update(json!(asked.replicas)).await?;
                Ok::<_, Error>(asked.replicas * 2)
            })
            .on_close(|context| async move { context.close().await.unwrap_or_default() }),
        )
        .canvas(Canvas::with_server("live", "Live", |(): (), _| async {
            let address = Address::new("http://127.0.0.1:1/").with_title("Now");
            Ok::<_, Infallible>(address)
        }))
        .provider(
            Provider::new("acme", |request, at, answer| async move {
                if at.api_key.is_none() {
                    return Err(ProviderProblem::new("no key").with_status(401));
                }
                if request.model == "broken" {
                    return Err(std::io::Error::other("it broke").into());
                }
                answer.text("Hello");
                let mut said = ProviderSaid::default();
                said.usage.input = 3;
                Ok(said)
            })
            .models(|_| async { Ok::<_, Infallible>(vec![ProviderModel::new("m1")]) }),
        )
        .provider(
            Provider::speaking("corp", "messages").connect(|at| async move {
                let mut there = ProviderAt::default();
                there.headers.insert("x-team".to_owned(), "blue".to_owned());
                at.base_url.map(|_| there).ok_or("where?")
            }),
        )
        .provider(Provider::speaking("plain", "messages"))
        .sandbox(Sandbox::new("box", "A box", |at| async move {
            if at.workspace.is_empty() {
                return Err("where?");
            }
            let place = OpenSandbox::new(["docker", "exec", "{env}", "box"]);
            let stop = |run, signal| async move { Err::<(), _>(format!("{run} {signal}")) };
            let close = || async { Err::<(), _>("still busy") };
            Ok(place.on_stop(stop).on_close(close))
        }))
}

/// Servo, as a plugin sees it.
struct Servo {
    lines: Lines<BufReader<DuplexStream>>,
    out: DuplexStream,
    last: u64,
}

impl Servo {
    /// What the plugin joins with, and the session it gets.
    async fn joined() -> (Self, Value, Session) {
        let (out, input) = duplex(1 << 16);
        let (output, lines) = duplex(1 << 16);
        let joining = tokio::spawn(join(plugin(), input, output));
        let lines = BufReader::new(lines).lines();
        let last = 0;
        let mut servo = Self { lines, out, last };
        let join = servo.hear().await;
        assert_eq!(join["method"], "join");
        servo
            .answer(
                &join,
                json!({ "session": { "id": "s", "cwd": "/w" }, "servo": "1.0" }),
            )
            .await;
        let session = joining.await.unwrap().unwrap();
        (servo, join["params"].clone(), session)
    }

    async fn hear(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line());
        let line = line.await.unwrap().unwrap().expect("a line");
        serde_json::from_str(&line).unwrap()
    }

    async fn say(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.out.write_all(line.as_bytes()).await.unwrap();
    }

    async fn answer(&mut self, asked: &Value, result: Value) {
        self.say(json!({ "id": asked["id"], "result": result }))
            .await;
    }

    async fn ask(&mut self, method: &str, params: Value) {
        self.last += 1;
        let id = self.last;
        self.say(json!({ "id": id, "method": method, "params": params }))
            .await;
    }

    /// Ask, and hear the answer to it.
    async fn gets(&mut self, method: &str, params: Value) -> Value {
        self.ask(method, params).await;
        let mut heard = self.hear().await;
        assert_eq!(heard["id"], self.last, "{heard}");
        match heard.get("error") {
            Some(error) => error["message"].clone(),
            None => heard["result"].take(),
        }
    }

    async fn hook(&mut self, at: Value) -> Value {
        self.gets("hook.run", json!({ "call": 50, "at": at })).await
    }
}

fn tool(command: &str, arguments: Value) -> Value {
    json!({ "call": 1, "command": command, "arguments": arguments })
}

#[tokio::test]
async fn it_says_what_it_adds_and_knows_its_session() {
    let (_servo, join, session) = Servo::joined().await;
    assert_eq!(join["protocol"], PROTOCOL);
    assert_eq!(
        join["hooks"],
        json!(["tool_before", "tool_after", "model_before"])
    );
    let deploys = &join["tools"][0];
    assert_eq!(deploys["reads"], true);
    let service = &deploys["input"]["properties"]["service"];
    assert_eq!(service["description"], "Which one");
    assert_eq!(join["tools"][1]["subtools"][0]["asks"], true);
    assert_eq!(join["commands"][0]["usage"], "[service]");
    assert_eq!(join["canvases"][0]["title"], "Board");
    assert_eq!(join["canvases"][0]["icon"], "rocket");
    assert_eq!(join["canvases"][0]["actions"][0]["reads"], true);
    assert_eq!((session.id(), session.cwd()), ("s", "/w"));
    assert_eq!((session.servo(), session.model()), ("1.0", None));
}

#[tokio::test]
async fn a_tool_runs_and_asks_its_session() {
    let (mut servo, _, _session) = Servo::joined().await;
    let given = json!({ "service": "api", "replicas": 2 });
    servo.ask("tool.run", tool("deploys", given)).await;
    let asked = servo.hear().await;
    assert_eq!(
        asked["params"],
        json!({ "scope": "project", "key": "count" })
    );
    servo.answer(&asked, json!({ "value": 4 })).await;
    let asked = servo.hear().await;
    assert_eq!(asked["params"]["value"], 5);
    servo.answer(&asked, json!({})).await;
    let said = servo.hear().await;
    let text = said["result"]["text"].as_str().unwrap();
    assert!(text.contains("\"count\": 5"), "{text}");

    for (asked, why) in [
        (
            tool("deploys", json!({ "service": "gone" })),
            "there is no service gone",
        ),
        (tool("deploys", json!({})), "the arguments do not fit"),
        (tool("many", json!({})), "needs a subcommand"),
    ] {
        let said = servo.gets("tool.run", asked).await;
        assert_eq!(said["is_error"], true);
        assert!(said["text"].as_str().unwrap().contains(why), "{said}");
    }
    let below = json!({ "call": 1, "command": "many", "subcommand": "one", "arguments": {} });
    assert_eq!(servo.gets("tool.run", below).await, json!({}));
    let said = servo.gets("tool.run", tool("other", json!({}))).await;
    assert_eq!(said, "the plugin has no other");
    let said = servo.gets("tool.run", tool("falls", json!({}))).await;
    assert_eq!(said, "the plugin failed");
    let said = servo.gets("other.thing", json!({})).await;
    assert_eq!(said, "the plugin has no other.thing");
}

#[tokio::test]
async fn a_call_that_is_stopped_ends() {
    let (mut servo, _, _session) = Servo::joined().await;
    servo.ask("tool.run", tool("waits", json!({}))).await;
    servo
        .say(json!({ "method": "cancel", "params": { "call": 1 } }))
        .await;
    let said = servo.hear().await;
    assert_eq!(said["error"]["message"], "it was stopped");
}

#[tokio::test]
async fn hooks_answer_for_what_they_guard() {
    let (mut servo, _, _session) = Servo::joined().await;
    let line = |line| json!({ "point": "tool_before", "line": line, "about": "" });
    for (at, answer) in [
        (line("fine"), json!({ "answer": "continue" })),
        (
            line("no"),
            json!({ "answer": "refuse", "reason": "never, false" }),
        ),
        (line("old"), json!({ "answer": "change", "text": "new" })),
        (line("broken"), json!("no idea")),
        (
            json!({ "point": "tool_after", "line": "", "text": "hunter2" }),
            json!({ "answer": "change", "text": "hidden" }),
        ),
        (
            json!({ "point": "tool_after", "line": "", "text": "fine" }),
            json!({ "answer": "continue" }),
        ),
        (
            json!({ "point": "model_before", "model": "a/b", "messages": 10 }),
            json!({ "answer": "refuse", "reason": "a/b is full" }),
        ),
        (
            json!({ "point": "model_before", "model": "a/b", "messages": 1 }),
            json!({ "answer": "continue" }),
        ),
    ] {
        assert_eq!(servo.hook(at).await, answer);
    }
}

#[tokio::test]
async fn a_slash_command_asks_where_it_was_typed() {
    let (mut servo, _, _session) = Servo::joined().await;
    let typed = json!({ "call": 7, "name": "deploy", "args": "now" });
    servo.ask("command.run", typed).await;
    let asked = servo.hear().await;
    assert_eq!(asked["params"]["items"][1]["label"], "web");
    servo.answer(&asked, json!({ "index": 1 })).await;
    let asked = servo.hear().await;
    assert_eq!(asked["params"], json!({ "text": "deploying" }));
    servo.answer(&asked, json!({})).await;
    let asked = servo.hear().await;
    let printed = json!({ "call": 7, "text": "now Some(1)" });
    assert_eq!(asked["params"], printed);
    servo.answer(&asked, json!({})).await;
    assert_eq!(servo.hear().await["result"], json!({}));
}

#[tokio::test]
async fn a_canvas_has_a_page_or_a_server() {
    let (mut servo, _, _session) = Servo::joined().await;
    let board = json!({ "name": "board", "input": { "service": "api" } });
    let opened = servo.gets("canvas.start", board).await;
    assert_eq!(opened, json!({ "result": ["api"] }));
    let live = json!({ "name": "live", "input": null });
    let opened = servo.gets("canvas.start", live).await;
    let address = json!({ "address": "http://127.0.0.1:1/", "title": "Now" });
    assert_eq!(opened, address);

    let input = json!({ "service": "", "replicas": 4 });
    let act = json!({ "name": "board", "action": "double", "input": input });
    servo.ask("canvas.act", act).await;
    let asked = servo.hear().await;
    assert_eq!(asked["params"], json!({ "name": "board", "data": 4 }));
    servo.answer(&asked, json!({})).await;
    assert_eq!(servo.hear().await["result"], json!({ "result": 8 }));

    servo.ask("canvas.stop", json!({ "name": "board" })).await;
    let asked = servo.hear().await;
    assert_eq!(asked["method"], "canvas.close");
    servo.answer(&asked, json!({})).await;
    assert_eq!(servo.hear().await["result"], json!({}));
}

/// What `doing` gets for `answer`, with what it asked.
async fn asks<T: Send + 'static>(
    servo: &mut Servo,
    doing: impl Future<Output = Result<T>> + Send + 'static,
    answer: Value,
) -> (Value, T) {
    let doing = tokio::spawn(doing);
    let mut asked = servo.hear().await;
    servo.answer(&asked, answer).await;
    let got = doing.await.unwrap().unwrap();
    let method = asked["method"].take();
    (json!([method, asked["params"]]), got)
}

#[tokio::test]
async fn the_session_can_be_asked_for_all_of_it() {
    let (mut servo, _, session) = Servo::joined().await;
    macro_rules! asks {
        ($it:ident => $doing:expr, $answer:tt) => {{
            let $it = session.clone();
            asks(&mut servo, async move { $doing.await }, json!($answer)).await
        }};
    }
    let (asked, ()) = asks!(it => it.send("go", "a check"), {});
    assert_eq!(
        asked,
        json!(["session.send", { "text": "go", "cause": "a check" }])
    );
    let (asked, ()) = asks!(it => it.tell("psst"), {});
    assert_eq!(asked, json!(["session.tell", { "text": "psst" }]));
    let (_, read) = asks!(it => it.context(), { "messages": [{ "text": "hi" }], "tokens": 3 });
    assert_eq!((&*read.messages[0].text, read.tokens), ("hi", Some(3)));
    let (asked, ()) = asks!(it => it.rename("New"), {});
    assert_eq!(asked[1]["title"], "New");
    let (asked, ()) = asks!(it => it.log("well"), {});
    assert_eq!(asked[1], json!({ "message": "well" }));
    let (asked, ()) = asks!(it => it.warn("oh", "do this"), {});
    assert_eq!(asked[1]["hint"], "do this");
    let (_, said) = asks!(it => it.ask("Why?"), { "answered": true, "text": "So" });
    assert_eq!(said.as_deref(), Some("So"));
    let (asked, said) = asks!(it => it.confirm("Sure?"), { "choices": ["Yes"] });
    assert!(said, "{asked}");
    let (asked, said) = asks!(it => it.choose_several("Any?", &["a", "b"]), { "choices": ["b"] });
    assert_eq!(
        (asked[1]["multiple"].as_bool(), said.len()),
        (Some(true), 1)
    );

    let question = AskModel::new("2 + 2").with_model(Some("a/b".to_owned()));
    let (asked, said) = asks!(it => it.ask_model(question), { "text": "4", "complete": true });
    assert_eq!((&asked[1]["model"], &*said.text), (&json!("a/b"), "4"));
    let line = RunLine::new("pwd", "see where it is").with_timeout_s(Some(5));
    let (asked, ran) = asks!(it => it.run(line), { "exit_code": 0, "stdout": "/w" });
    assert_eq!(
        (&asked[1]["timeout_s"], ran.exit_code),
        (&json!(5), Some(0))
    );

    let task = StartAgent::new("look").with_read_only(true);
    let (asked, agent) = asks!(it => it.start_agent(task), { "id": "a1" });
    assert_eq!((&asked[1]["read_only"], agent.id()), (&json!(true), "a1"));
    let same = agent.clone();
    let (_, ()) = asks!(_it => same.send("more"), {});
    let same = agent.clone();
    let (_, ended) = asks!(_it => same.wait(), { "state": "done", "answer": "42" });
    assert_eq!(ended.answer.as_deref(), Some("42"));
    let (asked, ()) = asks!(_it => agent.stop(), {});
    assert_eq!(asked, json!(["agents.stop", { "id": "a1" }]));
    let (asked, ()) = asks!(it => it.open_canvas("board", json!({ "a": 1 })), {});
    assert_eq!(asked[1]["input"]["a"], 1);
    let (asked, ()) = asks!(it => it.store(StoreScope::User).delete("k"), {});
    assert_eq!(asked[1], json!({ "scope": "user", "key": "k" }));
}

#[tokio::test]
async fn events_come_in_order_and_end_with_the_session() {
    let (mut servo, _, session) = Servo::joined().await;
    for event in ["turn.started", "session.ended"] {
        let message = json!({ "method": "event", "params": { "event": event } });
        servo.say(message).await;
    }
    // The answer comes after both.
    servo.gets("other", json!({})).await;
    let mut events = session.events();
    assert!(matches!(
        events.next().await,
        Some(Happened::TurnStarted {})
    ));
    assert!(matches!(
        events.next().await,
        Some(Happened::SessionEnded {})
    ));
    let waits = {
        let session = session.clone();
        tokio::spawn(async move { session.ask("Anybody?").await })
    };
    servo.hear().await;
    drop(servo);
    session.closed().await;
    assert!(events.next().await.is_none());
    assert!(session.events().next().await.is_none());
    assert!(waits.await.unwrap().is_err());
    assert!(session.tell("late").await.is_err());
}

#[tokio::test]
async fn a_program_that_servo_did_not_start_is_told_so() {
    let error = join_session(PluginBuilder::new("")).await.unwrap_err();
    assert!(error.message().contains("servo --plugin"), "{error}");
}

#[tokio::test]
async fn a_provider_answers_lists_and_signs_in() {
    let (mut servo, join, _session) = Servo::joined().await;
    assert_eq!(
        join["providers"],
        json!([
            { "api": "acme", "lists": true },
            { "api": "corp", "speaks": "messages", "lists": false },
            { "api": "plain", "speaks": "messages", "lists": false },
        ])
    );
    let asked = |api: &str, model: &str, at: Value| json!({ "call": 7, "api": api, "at": at, "request": { "model": model } });
    let about = |api: &str, at: Value| json!({ "call": 8, "api": api, "at": at });
    let key = json!({ "api_key": "k", "base_url": "http://here" });
    servo
        .ask("provider.ask", asked("acme", "m1", key.clone()))
        .await;
    let part = servo.hear().await;
    assert_eq!(part["method"], "provider.part");
    assert_eq!(
        part["params"],
        json!({ "call": 7, "part": { "type": "text", "text": "Hello" } })
    );
    let said = servo.hear().await;
    assert_eq!(said["result"]["usage"]["input"], 3);

    let said = servo.gets("provider.ask", asked("acme", "broken", key.clone()));
    assert_eq!(said.await["problem"], json!({ "message": "it broke" }));
    let said = servo.gets("provider.ask", asked("acme", "m1", json!({})));
    assert_eq!(said.await["problem"]["status"], 401);
    let said = servo.gets("provider.ask", asked("corp", "m1", json!({})));
    assert_eq!(said.await, "the provider answers nothing");

    let models = servo.gets("provider.models", about("acme", json!({})));
    assert_eq!(models.await["models"], json!([{ "id": "m1" }]));
    let models = servo.gets("provider.models", about("corp", json!({})));
    assert_eq!(models.await["models"], json!([]));
    let there = servo.gets("provider.connect", about("corp", key));
    assert_eq!(there.await["headers"]["x-team"], "blue");
    let there = servo.gets("provider.connect", about("corp", json!({})));
    assert_eq!(there.await, "where?");
    let there = servo.gets("provider.connect", about("plain", json!({})));
    assert_eq!(there.await, json!({}));
    let said = servo.gets("provider.ask", asked("other", "m1", json!({})));
    assert_eq!(said.await, "the plugin has no other");
}

#[tokio::test]
async fn a_sandbox_is_opened_stops_commands_and_is_taken_down() {
    let (mut servo, join, _session) = Servo::joined().await;
    assert_eq!(
        join["sandboxes"],
        json!([{ "mode": "box", "about": "A box" }])
    );
    let open = |number: u64, work: &str| json!({ "call": number, "sandbox": number, "mode": "box", "at": { "workspace": work } });
    let opened = servo.gets("sandbox.open", open(4, "/w")).await;
    let command = json!(["docker", "exec", "{env}", "box"]);
    assert_eq!(opened, json!({ "command": command, "stops": true }));
    let refused = servo.gets("sandbox.open", open(5, "")).await;
    assert_eq!(refused, "where?");

    // Servo waits for neither of these, so what went wrong is for whoever reads the session.
    let stop = json!({ "sandbox": 4, "run": "7", "signal": "TERM" });
    servo
        .say(json!({ "method": "sandbox.stop", "params": stop }))
        .await;
    let log = servo.hear().await;
    assert_eq!(log["method"], "session.log");
    assert_eq!(log["params"]["message"], "sandbox.stop: 7 TERM");
    servo.answer(&log, json!({})).await;
    for why in ["sandbox.close: still busy", ""] {
        servo
            .say(json!({ "method": "sandbox.close", "params": { "sandbox": 4 } }))
            .await;
        if !why.is_empty() {
            let log = servo.hear().await;
            assert_eq!(log["params"]["message"], why);
            servo.answer(&log, json!({})).await;
        }
    }
}

#[tokio::test]
async fn the_end_of_the_session_takes_down_every_sandbox() {
    let closed = Arc::new(AtomicUsize::new(0));
    let counts = Arc::clone(&closed);
    let inside = sandbox::Inside::default();
    let sandbox = Sandbox::new("box", "A box", move |_| {
        let counts = Arc::clone(&counts);
        async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let close = move || {
                let counts = Arc::clone(&counts);
                async move {
                    counts.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, Infallible>(())
                }
            };
            Ok::<_, Infallible>(OpenSandbox::new(["box"]).on_close(close))
        }
    });
    inside
        .open(1, sandbox.start(SandboxAt::default()))
        .await
        .unwrap();
    // Nobody waits for the second any more when it is ready.
    let late = inside.open(2, sandbox.start(SandboxAt::default()));
    let waited = tokio::time::timeout(Duration::from_millis(5), late).await;
    assert!(waited.is_err());
    inside.close_all().await;
    assert_eq!(closed.load(Ordering::SeqCst), 2);
}
