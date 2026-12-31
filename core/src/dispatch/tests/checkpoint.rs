//! What a Servo command may do when it is invoked, by who invoked it.

use crate::session::Reviews;
use servo_agent_sdk::{
    ApprovalPolicy, ApprovalReport, CommandEffect, CommandGlob, PermissionAnswer, PermissionId,
    PermissionMode, PermissionPattern, PermissionVerdict,
};

use super::*;
use crate::ask_user::AskUser;
use crate::background::Passes as _;
use crate::child::Reach;
use crate::config::{CommandRule, PermissionsConfig};
use crate::external_command::ExternalCommand;
use crate::permissions::{LineInput, ModelOnlyPlace, Permissions, Surroundings};
use crate::plugins::RedactionBoundary;
use crate::session::{Desk, Gate, JobPasses};
use crate::wake::Wake;

/// Says it only touches the session when its first argument is `look`, and that
/// `start -- <command>` starts one.
struct Tool;

#[async_trait]
impl Command for Tool {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("tool", "a tool", "tool")
    }

    fn starts(&self, argv: &[String]) -> Option<usize> {
        argv.iter().position(|word| word == "--").map(|at| at + 1)
    }

    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match argv.first().map(String::as_str) {
            Some("look") => CommandEffect::Session,
            _ => CommandEffect::Acts,
        }
    }

    fn model_only(&self, argv: &[Option<String>]) -> bool {
        argv.first().and_then(Option::as_deref) == Some("port")
    }

    fn has_model_only(&self) -> bool {
        true
    }

    fn always_asks(&self, argv: &[String]) -> bool {
        argv.first().is_some_and(|word| word == "pay")
    }

    fn has_network(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let said = format!(
            "ran {} for {}",
            invocation.argv.join(" "),
            invocation
                .call_id
                .map_or_else(|| "nobody".to_owned(), |call| call.to_string())
        );
        io.stdout().write_all(said.as_bytes()).await.unwrap();
        Ok(0)
    }
}

/// A program that a plugin brings along as a command.
fn probe() -> Arc<dyn Command> {
    Arc::new(ExternalCommand::new(
        CommandSpec::new("probe", "a program", "probe"),
        "/bin/sh",
        Arc::new(crate::LocalExecutor::new()),
        None,
    ))
}

struct World {
    _home: tempfile::TempDir,
    dispatcher: Arc<Dispatcher>,
    permissions: Arc<Permissions>,
    owner: Arc<OwnerRequests>,
    clocks: Arc<CallClocks>,
    offline: Arc<AtomicBool>,
    gate: Gate,
    around: Surroundings,
    log: QuestionLog,
}

impl World {
    fn new(config: &PermissionsConfig, asks: bool) -> Self {
        Self::with_only(config, asks, None)
    }

    /// One whose model can run only the command `only`, when there is one.
    fn with_only(config: &PermissionsConfig, asks: bool, only: Option<&str>) -> Self {
        let home = tempfile::tempdir().expect("temp dir");
        let log = QuestionLog::default();
        let emitter = Emitter::new(Arc::new(log.clone()));
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000D")),
                Some(home.path().join("bin")),
                &registered(vec![
                    Arc::new(Tool),
                    Arc::new(AskUser),
                    Arc::new(Wake),
                    probe(),
                ]),
                emitter.clone(),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let permissions = Arc::new(Permissions::new(config));
        let owner = Arc::new(OwnerRequests::new(
            ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks),
        ));
        let clocks = Arc::new(CallClocks::default());
        let offline = Arc::new(AtomicBool::new(false));
        let gate = Gate {
            permissions: Arc::clone(&permissions),
            desk: Desk {
                owner: Arc::clone(&owner),
                emitter: emitter.clone(),
                redaction: RedactionBoundary::default(),
                ids: Ids::new(),
            },
            agent: None,
            only: only.map(Into::into),
            reach: Reach::default(),
            seat: None,
            hooks: crate::HookChain::new(
                &[],
                &BTreeMap::new(),
                SessionId::from("01J0000000000000000000000D"),
                home.path().to_path_buf(),
                emitter,
            ),
            read_only: false,
            reviews: Reviews {
                session: SessionId::from("01J0000000000000000000000D"),
                tree: crate::tree::Tree::new(),
                posture: servo_agent_sdk::SandboxPosture::from_executor(
                    &crate::LocalExecutor::new(),
                    true,
                ),
                session_dir: None,
            },
        };
        let around = Surroundings {
            checkout: home.path().to_path_buf(),
            hosted: Arc::new(dispatcher.hosted()),
            ..Surroundings::default()
        };
        dispatcher.install_checkpoint(Checkpoint {
            gate: gate.clone(),
            around: around.clone(),
            clocks: Arc::clone(&clocks),
            offline: Arc::clone(&offline),
            confinement: crate::dispatch::Confinement {
                executor: Arc::new(crate::LocalExecutor::new()),
                env: Vec::new(),
                guard_dir: None,
            },
        });
        Self {
            _home: home,
            dispatcher,
            permissions,
            owner,
            clocks,
            offline,
            gate,
            around,
            log,
        }
    }

    fn model_call(&self, settled: &[&str]) -> CallScope {
        self.model_call_with(settled, Vec::new())
    }

    fn model_call_with(&self, settled: &[&str], model_only: Vec<ModelOnlyPlace>) -> CallScope {
        let scope = CallScope::for_model(
            &self.dispatcher,
            &CallId::from("call_1"),
            &CancellationToken::new(),
            any_clock(),
            settled
                .iter()
                .map(|line| line.split(' ').map(|word| Some(word.to_owned())).collect())
                .collect(),
            model_only,
            Vec::new(),
        );
        scope.root().started(None);
        scope
    }

    /// What the shim is told: the command's output, or the refusal.
    async fn invoke(&self, line: &str, token: &str) -> std::result::Result<String, String> {
        let words: Vec<&str> = line.split(' ').collect();
        let frames = call(&self.dispatcher, words[0], &words[1..], token).await;
        said(&frames)
    }

    async fn question(&self) -> PermissionId {
        let asked = async {
            loop {
                let found = events(&self.log).into_iter().find_map(|event| match event {
                    EventPayload::PermissionRequested { permission_id, .. } => Some(permission_id),
                    _ => None,
                });
                match found {
                    Some(id) => return id,
                    None => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), asked)
            .await
            .expect("a question is asked")
    }

    fn questions(&self) -> usize {
        events(&self.log)
            .iter()
            .filter(|event| matches!(event, EventPayload::PermissionRequested { .. }))
            .count()
    }
}

fn said(frames: &[serde_json::Value]) -> std::result::Result<String, String> {
    if let Some(message) = frames
        .last()
        .and_then(|frame| frame["error"]["message"].as_str())
    {
        return Err(message.to_owned());
    }
    let output = frames
        .iter()
        .filter_map(|frame| frame["params"]["data_b64"].as_str())
        .map(|data| String::from_utf8(BASE64.decode(data).expect("base64")).expect("text"))
        .collect();
    Ok(output)
}

fn token(env: &[(String, String)]) -> String {
    env.iter()
        .find(|(name, _)| name == TOKEN_ENV)
        .map(|(_, token)| token.clone())
        .expect("a token")
}

fn config(mode: PermissionMode, entries: &[(&str, PermissionVerdict)]) -> PermissionsConfig {
    PermissionsConfig {
        mode,
        commands: entries
            .iter()
            .map(|(glob, verdict)| CommandRule {
                glob: CommandGlob::parse(glob).expect("a glob"),
                verdict: *verdict,
                source: None,
                from_project: false,
            })
            .collect(),
        ..PermissionsConfig::default()
    }
}

#[tokio::test]
async fn a_command_the_line_was_allowed_to_run_is_not_asked_about_again() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let scope = world.model_call(&["tool act"]);

    let ran = world.invoke("tool act", &token(scope.env())).await;

    assert_eq!(ran.as_deref(), Ok("ran act for call_1"));
    assert_eq!(world.questions(), 0);
}

#[tokio::test]
async fn a_script_that_reaches_a_command_no_line_showed_waits_for_the_owner() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let clock = world.clocks.register(&CallId::from("call_1"));
    clock.clock().arm(Duration::from_secs(60));
    let scope = world.model_call(&["python3 x.py"]);
    let held = token(scope.env());

    let answering = async {
        let id = world.question().await;
        let spent = clock.clock().elapsed();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            clock.clock().elapsed(),
            spent,
            "the call's time does not run while the owner decides"
        );
        world
            .owner
            .resolve_permission(&id, PermissionAnswer::Once)
            .expect("pending");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool act", &held), answering);

    assert_eq!(ran.as_deref(), Ok("ran act for call_1"));
    let spent = clock.clock().elapsed();
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(clock.clock().elapsed() > spent, "and runs again after");
}

/// Neither the mode nor an entry answers for the owner, who sees what would run.
#[tokio::test]
async fn the_one_command_of_a_session_asks_before_each_call_that_acts() {
    let allows = config(
        PermissionMode::All,
        &[("tool act", PermissionVerdict::Allow)],
    );
    let world = World::with_only(&allows, true, Some("tool"));
    let scope = world.model_call(&["tool look", "tool act"]);
    let held = token(scope.env());
    let ran = world.invoke("tool look", &held).await;
    assert_eq!(ran.as_deref(), Ok("ran look for call_1"));
    assert_eq!(world.questions(), 0, "it only reads");

    let answering = async {
        let id = world.question().await;
        let once = PermissionAnswer::Once;
        world.owner.resolve_permission(&id, once).expect("pending");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool act", &held), answering);
    assert_eq!(ran.as_deref(), Ok("ran act for call_1"));
    let asked = events(&world.log)
        .into_iter()
        .find_map(|event| match event {
            EventPayload::PermissionRequested { items, .. } => Some(items),
            _ => None,
        });
    let asked = format!("{asked:?}");
    assert!(
        asked.contains("Run it?") && asked.contains("tool act"),
        "{asked}"
    );

    // What no line showed never runs, and neither does one whose call is over.
    let ran = world.invoke("tool other", &held).await;
    assert!(ran.expect_err("refused").contains("own command line"));
    drop(scope);
    assert!(world.invoke("tool act", &held).await.is_err());
    assert_eq!(world.questions(), 1);
}

#[tokio::test]
async fn the_one_command_of_a_session_does_nothing_without_an_answer() {
    let allows = config(PermissionMode::All, &[]);
    let world = World::with_only(&allows, false, Some("tool"));
    let scope = world.model_call(&["tool act"]);
    let ran = world.invoke("tool act", &token(scope.env())).await;
    assert!(ran.is_err(), "{ran:?}");

    let other = World::with_only(&allows, true, Some("mcp-jira"));
    let scope = other.model_call(&["tool act"]);
    let ran = other.invoke("tool act", &token(scope.env())).await;
    assert!(ran.expect_err("refused").contains("cannot run `tool act`"));
    assert_eq!(other.questions(), 0);
}

#[tokio::test]
async fn a_line_that_is_not_the_one_command_of_the_session_is_refused_before_it_runs() {
    let allows = config(PermissionMode::All, &[("*", PermissionVerdict::Allow)]);
    let world = World::with_only(&allows, true, Some("tool"));
    let examined = async |line: &str| {
        let around = world.around.clone();
        let cancel = CancellationToken::new();
        let examined = world.gate.examine(line, around, &cancel).await;
        examined.expect("it can be looked at")
    };
    for line in ["ls", "tool act; ls", "tool $(ls)", "tool act > file"] {
        let refused = examined(line).await;
        assert_eq!(refused.verdict(), PermissionVerdict::Deny, "{line}");
        let why = format!("{:?}", refused.items);
        assert!(why.contains("it can run only `tool`"), "{why}");
    }
    for line in ["tool act", "tool act <<'END'\n$(ls)\nEND"] {
        let runs = examined(line).await;
        assert_eq!(runs.verdict(), PermissionVerdict::Allow, "{line}");
    }

    // The mode asks nothing here. The question comes when the command is invoked.
    let world = World::with_only(&config(PermissionMode::Manual, &[]), true, Some("tool"));
    let (around, cancel) = (world.around.clone(), CancellationToken::new());
    let runs = world.gate.examine("tool act", around, &cancel).await;
    assert_eq!(runs.expect("read").verdict(), PermissionVerdict::Allow);
}

/// Every way a line could start something else, for a session without a shell.
const OTHER_LINES: &[&str] = &[
    "",
    "ls",
    "/bin/ls",
    "./tool",
    "bash -c 'tool act'",
    "env tool act",
    "command tool act",
    "exec tool act",
    "tool act; ls",
    "tool act && ls",
    "tool act || ls",
    "tool act | cat",
    "tool act &",
    "tool act\nls",
    "tool act\\\n; ls",
    "tool act > file",
    "tool act < file",
    "tool act 2>&1",
    "tool $(ls)",
    "tool `ls`",
    "tool \"$(ls)\"",
    "tool $HOME",
    "tool *",
    "tool ~",
    "tool {a,b}",
    "tool <(ls)",
    "A=1 tool act",
    "(tool act)",
    "{ tool act; }",
    "! tool act",
    "time tool act",
    "tool() { ls; }; tool act",
    "alias tool=ls",
    "if true; then tool act; fi",
    "tool act <<END\n$(ls)\nEND",
    "tool act <<<text",
    // It is a command of the session that starts another one.
    "tool start -- ls",
];

#[tokio::test]
async fn without_a_shell_a_line_is_one_command_of_the_session() {
    let allows = config(PermissionMode::All, &[("*", PermissionVerdict::Allow)]);
    let mut world = World::new(&allows, true);
    world.gate.reach = Reach::Commands;
    let cancel = CancellationToken::new();
    for line in OTHER_LINES {
        let refused = world.gate.examine(line, world.around.clone(), &cancel);
        let refused = refused.await.expect("it is read");
        assert_eq!(refused.verdict(), PermissionVerdict::Deny, "{line}");
        let why = format!("{:?}", refused.items);
        assert!(
            why.contains("has no shell") && why.contains("`tool`"),
            "{why}"
        );
    }
}

#[tokio::test]
async fn the_commands_of_a_described_agent_run_without_a_question() {
    for reach in [Reach::Commands, Reach::CommandsAndShell] {
        let mut world = World::new(&config(PermissionMode::Manual, &[]), true);
        world.gate.reach = reach;
        let cancel = CancellationToken::new();
        for line in ["tool act 'a b'", "tool act <<'END'\n$(ls)\nEND"] {
            let runs = world.gate.examine(line, world.around.clone(), &cancel);
            let runs = runs.await.expect("it is read");
            assert_eq!(runs.verdict(), PermissionVerdict::Allow, "{line}");
        }
    }
    // Any other line is for the mode, where there is a shell.
    let mut world = World::new(&config(PermissionMode::Manual, &[]), true);
    world.gate.reach = Reach::CommandsAndShell;
    for line in ["touch file", "tool act; ls", "tool start -- touch file"] {
        let cancel = CancellationToken::new();
        let asks = world.gate.examine(line, world.around.clone(), &cancel);
        let asks = asks.await.expect("it is read");
        assert_eq!(asks.verdict(), PermissionVerdict::Ask, "{line}");
    }
}

#[tokio::test]
async fn a_command_that_always_asks_asks_for_each_call_in_every_mode() {
    let allows = config(PermissionMode::All, &[("*", PermissionVerdict::Allow)]);
    let world = World::new(&allows, true);
    let scope = world.model_call(&["tool pay 5"]);
    let held = token(scope.env());
    let answering = async {
        let id = world.question().await;
        let answered = world.owner.resolve_permission(&id, PermissionAnswer::Once);
        answered.expect("pending");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool pay 5", &held), answering);
    assert!(ran.expect("it ran").contains("ran pay 5"));

    let nobody = World::new(&allows, false);
    let scope = nobody.model_call(&["tool pay 5"]);
    let ran = nobody.invoke("tool pay 5", &token(scope.env())).await;
    assert!(ran.is_err(), "{ran:?}");
    let ran = nobody.invoke("tool other", &token(scope.env())).await;
    assert!(ran.is_ok(), "{ran:?}");
}

#[tokio::test]
async fn an_entry_stops_a_command_that_always_asks_without_a_question() {
    let entries = [("tool pay", PermissionVerdict::Deny)];
    let world = World::new(&config(PermissionMode::All, &entries), true);
    let scope = world.model_call(&[]);
    let ran = world.invoke("tool pay 5", &token(scope.env())).await;
    assert!(ran.expect_err("refused").contains("refused by the entry"));
    assert_eq!(world.questions(), 0);
}

#[tokio::test]
async fn a_job_does_not_ask_twice_for_a_command_that_always_asks() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let job = passes.issue(None);
    let held = token(&job.env);
    let refusing = async {
        let id = world.question().await;
        let no = PermissionAnswer::deny(None);
        let answered = world.owner.resolve_permission(&id, no);
        answered.expect("the question is pending");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool pay 5", &held), refusing);
    assert!(ran.expect_err("refused").contains("the user refused"));
    let again = world.invoke("tool pay 6", &held).await;
    assert!(again.expect_err("refused").contains("refused this job"));
    assert_eq!(world.questions(), 1);
}

#[tokio::test]
async fn a_name_that_a_shell_answers_itself_is_not_the_command_of_the_agent() {
    for (reach, wanted) in [
        (Reach::Commands, PermissionVerdict::Allow),
        (Reach::CommandsAndShell, PermissionVerdict::Ask),
    ] {
        let mut world = World::new(&config(PermissionMode::Manual, &[]), true);
        world.gate.reach = reach;
        let mut around = world.around.clone();
        let mut hosted = (*around.hosted).clone();
        for name in ["command", "time"] {
            hosted.insert(name.to_owned(), Arc::new(Tool));
        }
        around.hosted = hosted.into();
        for line in ["command touch file", "time touch file"] {
            let cancel = CancellationToken::new();
            let read = world.gate.examine(line, around.clone(), &cancel).await;
            let read = read.expect("it is read");
            assert_eq!(read.verdict(), wanted, "{line}");
        }
    }
}

#[tokio::test]
async fn the_owners_no_is_what_the_script_is_told() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let scope = world.model_call(&[]);
    let held = token(scope.env());
    let answering = async {
        let id = world.question().await;
        let no = PermissionAnswer::deny(Some("not today".to_owned()));
        world.owner.resolve_permission(&id, no).expect("pending");
    };

    let (ran, ()) = tokio::join!(world.invoke("tool act", &held), answering);

    let refusal = ran.expect_err("it did not run");
    assert!(refusal.contains("not today"), "{refusal}");
}

#[tokio::test]
async fn an_entry_stops_a_command_a_script_reached_in_every_mode() {
    let denies = config(
        PermissionMode::All,
        &[("tool act", PermissionVerdict::Deny)],
    );
    let world = World::new(&denies, true);
    let scope = world.model_call(&[]);

    let ran = world.invoke("tool act", &token(scope.env())).await;

    assert!(ran.expect_err("refused").contains("refused by the entry"));
    assert_eq!(world.questions(), 0);
    let ran = world.invoke("tool other", &token(scope.env())).await;
    assert_eq!(ran.as_deref(), Ok("ran other for call_1"));
}

/// A loop left in the background keeps the token of the call it came from.
#[tokio::test]
async fn a_caller_whose_call_is_over_cannot_use_a_later_ones_permission() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let first = world.model_call(&["tool act"]);
    let left_behind = token(first.env());
    drop(first);
    let _second = world.model_call(&["tool act"]);

    let ran = world.invoke("tool act", &left_behind).await;

    assert!(
        ran.expect_err("refused")
            .contains("the command that started it is over")
    );
    assert_eq!(world.questions(), 0, "nobody is asked for it");

    // What needs no permission still runs, for no call.
    let ran = world.invoke("tool look", &left_behind).await;
    assert_eq!(ran.as_deref(), Ok("ran look for nobody"));

    // And what the owner allowed for the session covers it.
    world
        .permissions
        .remember(&[PermissionPattern::command("tool act")])
        .expect("remembered");
    let ran = world.invoke("tool act", &left_behind).await;
    assert_eq!(ran.as_deref(), Ok("ran act for nobody"));
}

#[tokio::test]
async fn what_the_owner_typed_is_never_checked_while_it_runs() {
    let world = World::new(
        &config(PermissionMode::Manual, &[("tool", PermissionVerdict::Deny)]),
        true,
    );
    let scope = CallScope::for_owner(
        &world.dispatcher,
        &CallId::from("shell_1"),
        &CancellationToken::new(),
    );
    scope.root().started(None);
    let held = token(scope.env());
    assert_eq!(
        world.invoke("tool act", &held).await.as_deref(),
        Ok("ran act for shell_1")
    );

    drop(scope);
    assert!(world.invoke("tool act", &held).await.is_err());
}

/// One process can read another's environment on macOS, so a loop an earlier call
/// left behind could hold the token of a command the owner typed.
#[tokio::test]
async fn a_token_counts_only_for_what_its_call_started() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let scope = CallScope::for_owner(
        &world.dispatcher,
        &CallId::from("shell_1"),
        &CancellationToken::new(),
    );
    let held = token(scope.env());
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("another process");
    scope.root().starting();
    scope.root().started(Some(other.id()));

    let ran = world.invoke("tool act", &held).await;
    assert!(
        ran.expect_err("refused")
            .contains("the command that started it is over")
    );
    let ran = world.invoke("tool look", &held).await;
    assert_eq!(ran.as_deref(), Ok("ran look for nobody"));

    scope.root().started(Some(std::process::id()));
    let ran = world.invoke("tool act", &held).await;
    assert_eq!(ran.as_deref(), Ok("ran act for shell_1"));
    let _ = other.kill();
    let _ = other.wait();
}

#[tokio::test]
async fn an_interrupted_call_takes_its_question_with_it() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let cancel = CancellationToken::new();
    let scope = CallScope::for_model(
        &world.dispatcher,
        &CallId::from("call_1"),
        &cancel,
        any_clock(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let held = token(scope.env());
    let interrupting = async {
        let id = world.question().await;
        cancel.cancel();
        id
    };

    let (ran, id) = tokio::join!(world.invoke("tool act", &held), interrupting);

    assert_eq!(ran, Err("the call was interrupted".to_owned()));
    assert!(
        world
            .owner
            .resolve_permission(&id, PermissionAnswer::Once)
            .is_err()
    );
    assert!(
        events(&world.log)
            .iter()
            .any(|event| matches!(event, EventPayload::PermissionResolved { .. }))
    );
}

#[tokio::test]
async fn a_job_speaks_for_itself_until_it_ends() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let scope = world.model_call(&["tool act"]);
    let job = passes.issue(Some(&CallId::from("call_1")));
    job.pass.as_ref().expect("a pass").root.started(None);
    let held = token(&job.env);
    assert_ne!(held, token(scope.env()), "it is not the call's token");
    assert!(
        job.env
            .iter()
            .any(|(name, value)| name == "SERVO_PERMISSIONS" && value == "1")
    );
    drop(scope);

    // The call is over, and the job still has what its line was allowed.
    let ran = world.invoke("tool act", &held).await;
    assert_eq!(ran.as_deref(), Ok("ran act for nobody"));

    drop(job);
    assert!(world.invoke("tool act", &held).await.is_err());
}

/// The owner is not asked again by a job they refused, and that is only a job they
/// refused: an entry that stops one command says nothing about the next.
#[tokio::test]
async fn a_job_is_not_asked_for_again_once_the_owner_refused_it() {
    let world = World::new(
        &config(
            PermissionMode::Manual,
            &[("tool stopped", PermissionVerdict::Deny)],
        ),
        true,
    );
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let scope = world.model_call(&[]);
    let job = passes.issue(Some(&CallId::from("call_1")));
    let held = token(&job.env);
    drop(scope);

    let ran = world.invoke("tool stopped", &held).await;
    assert!(ran.expect_err("refused").contains("refused by the entry"));

    let refusing = async {
        let id = world.question().await;
        world
            .owner
            .resolve_permission(&id, PermissionAnswer::deny(None))
            .expect("the question is pending");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool act", &held), refusing);
    assert!(ran.expect_err("refused").contains("the user refused"));

    let ran = world.invoke("tool other", &held).await;
    assert!(
        ran.expect_err("refused")
            .contains("the user refused this job already")
    );
    assert_eq!(world.questions(), 1);
}

/// Nor did the owner refuse a job when they were not there. They can be by the time it asks
/// again.
#[tokio::test]
async fn a_job_is_asked_for_again_when_nobody_was_there() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let there = nobody_at(&world.owner, OnAskDetached::Refuse);
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let job = passes.issue(None);
    let held = token(&job.env);
    let ran = world.invoke("tool act", &held);
    let ran = tokio::time::timeout(Duration::from_secs(20), ran).await;
    let refused = ran.expect("nobody is waited for");
    assert_eq!(
        refused.expect_err("refused"),
        "Not run: `tool act` needs the user's permission (permission mode manual), and nobody \
         is there to give it."
    );

    there.send_modify(|now| now.surfaces = 1);
    let answering = async {
        while world.questions() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut ids = events(&world.log)
            .into_iter()
            .filter_map(|event| match event {
                EventPayload::PermissionRequested { permission_id, .. } => Some(permission_id),
                _ => None,
            });
        let id = ids.next_back().expect("it is asked");
        let answered = world.owner.resolve_permission(&id, PermissionAnswer::Once);
        answered.expect("somebody is there");
    };
    let (ran, ()) = tokio::join!(world.invoke("tool act", &held), answering);
    ran.expect("it runs");
}

/// Nobody refused a job when nobody could be asked, so each command it goes without
/// is on record.
#[tokio::test]
async fn a_job_nobody_can_answer_for_leaves_every_question_on_record() {
    let world = World::new(&config(PermissionMode::Manual, &[]), false);
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let job = passes.issue(None);
    for (at, line) in ["tool act", "tool other"].into_iter().enumerate() {
        let ran = world.invoke(line, &token(&job.env)).await;
        assert!(ran.expect_err("refused").contains("nobody can give it"));
        assert_eq!(world.questions(), at + 1);
    }
}

/// A job is let past the files its line was allowed to touch.
#[tokio::test]
async fn a_job_is_given_the_files_its_line_was_allowed() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let passes = JobPasses {
        read_only: false,
        permissions: Arc::clone(&world.permissions),
        dispatcher: Arc::downgrade(&world.dispatcher),
    };
    let allowed = servo_agent_sdk::FileRule::new(
        servo_agent_sdk::PathGlob::literal(Path::new("/work/a.sql")),
        servo_agent_sdk::PermissionAccess::Write,
        PermissionVerdict::Allow,
    );
    let scope = CallScope::for_model(
        &world.dispatcher,
        &CallId::from("call_1"),
        &CancellationToken::new(),
        any_clock(),
        Vec::new(),
        Vec::new(),
        vec![allowed.clone()],
    );

    let job = passes.issue(Some(&CallId::from("call_1")));

    assert_eq!(
        job.files,
        servo_agent_sdk::FileAccess::enforced(vec![allowed])
    );
    drop(scope);
}

#[tokio::test]
async fn a_nested_run_is_told_what_its_caller_may_do_and_nobody_else_is() {
    let world = World::new(
        &config(PermissionMode::Manual, &[("rm", PermissionVerdict::Deny)]),
        true,
    );
    let scope = world.model_call(&[]);
    let socket = world.dispatcher.socket().to_path_buf();
    let ask = |token: String| {
        let socket = socket.clone();
        tokio::task::spawn_blocking(move || {
            crate::permissions::Inherited::from_session(&socket, &token)
        })
    };

    let handed = ask(token(scope.env()))
        .await
        .expect("task")
        .expect("it is told");
    assert_eq!(handed.mode(), PermissionMode::Manual);
    let nested = Permissions::under(handed, &PermissionsConfig::default(), Path::new("/work"))
        .expect("a policy");
    assert_eq!(nested.policy().commands.len(), 1);

    let refused = ask("forged".to_owned()).await.expect("task");
    assert!(refused.is_err());
    let gone = crate::permissions::Inherited::from_session(Path::new("/nowhere"), "x");
    assert!(
        gone.expect_err("no session")
            .to_string()
            .contains("did not say")
    );
}

fn port_place(all_known: bool) -> ModelOnlyPlace {
    ModelOnlyPlace {
        name: "tool".to_owned(),
        argv: vec![Some("port".to_owned())],
        all_known,
        input: LineInput::Unwritten,
        used: false,
    }
}

#[tokio::test]
async fn a_model_only_command_uses_one_place_on_its_own_line_once() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    let scope = world.model_call_with(&[], vec![port_place(true)]);
    let held = token(scope.env());

    let first = world.invoke("tool port", &held).await;
    assert_eq!(first.as_deref(), Ok("ran port for call_1"));
    let second = world.invoke("tool port", &held).await;
    assert!(second.expect_err("used").contains("already used"));
    assert_eq!(world.questions(), 0);
}

#[tokio::test]
async fn a_model_only_command_reads_only_what_its_line_writes_out() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    let place = ModelOnlyPlace {
        input: LineInput::Written("the words\n".to_owned()),
        ..port_place(true)
    };
    let scope = world.model_call_with(&[], vec![place]);
    let held = token(scope.env());
    let give = async |stdin: &[u8]| {
        said(&call_with(&world.dispatcher, "tool", &["port"], &held, Some(stdin)).await)
    };

    let piped = give(b"other words\n").await.expect_err("piped");
    assert!(piped.contains("here-document"), "{piped}");
    assert_eq!(
        give(b"the words\n").await.as_deref(),
        Ok("ran port for call_1")
    );
}

#[tokio::test]
async fn a_model_only_command_is_refused_for_an_owner_or_a_job_or_unknown_arguments() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    let own = CallScope::for_owner(
        &world.dispatcher,
        &CallId::from("shell_1"),
        &CancellationToken::new(),
    );
    own.root().started(None);
    let refused = world.invoke("tool port", &token(own.env())).await;
    assert!(
        refused
            .expect_err("owner")
            .contains("model's own command line")
    );

    let job = world.model_call_with(&[], vec![port_place(false)]);
    let refused = world.invoke("tool port", &token(job.env())).await;
    assert!(refused.expect_err("unknown").contains("write it out"));
}

#[tokio::test]
async fn a_run_without_a_network_is_refused_a_command_that_has_one() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    let scope = world.model_call(&["tool act"]);
    let given = token(scope.env());
    assert!(world.invoke("tool act", &given).await.is_ok());

    world.offline.store(true, Ordering::SeqCst);
    let refused = world.invoke("tool act", &given).await.expect_err("refused");
    assert!(refused.contains("can use the network"), "{refused}");
    assert_eq!(world.questions(), 0);
}

/// They work inside Servo or its sandbox, so a run without a network keeps them.
#[tokio::test]
async fn a_run_without_a_network_keeps_the_commands_that_have_none() {
    let world = World::new(&config(PermissionMode::All, &[]), true);
    world.offline.store(true, Ordering::SeqCst);
    for line in ["wake --help", "ask-user --help", "probe -c true"] {
        let scope = world.model_call(&[line]);
        let ran = world.invoke(line, &token(scope.env())).await;
        assert!(ran.is_ok(), "{line}: {ran:?}");
    }
}

#[tokio::test]
async fn a_process_of_a_plugin_does_not_speak_for_the_call_that_runs() {
    let world = World::new(&config(PermissionMode::Manual, &[]), true);
    let _scope = world.model_call(&["tool act"]);

    let given = token(&world.dispatcher.shell_env());
    let refused = world.invoke("tool act", &given).await.expect_err("refused");
    assert!(refused.contains("needs the user's permission"), "{refused}");
    assert_eq!(world.questions(), 0);
}
