use std::sync::Mutex;
use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{
    ApprovalBy, AskingView, EventPayload, PermissionAnswer, PermissionDecision, PermissionMode,
    RegisteredHook, ToolBeforeAnswer, ToolBeforeInput,
};

use super::super::Session;
use super::super::permission::tests::{Log, config, session};
use super::*;
use crate::child::SharedContext;
use crate::{DiscardEvents, Emitter};

/// A session with a folder of its own, and one that a plugin made for a line in it.
struct Bench {
    session: Session,
    log: Log,
    context: SharedContext,
    own: PathBuf,
    _dir: tempfile::TempDir,
}

impl Bench {
    fn new(mode: PermissionMode, entries: &[(&str, PermissionVerdict)]) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().canonicalize().expect("a real path");
        let own = root.join(PLUGIN_STATE_DIR).join("workflows/runs/1/tmp");
        std::fs::create_dir_all(&own).expect("the plugin's folder");
        let log = Log::default();
        let mut session = session(&[], &config(mode, entries), true, &log);
        session.settings.session_dir = Some(root);
        let context = SharedContext::default();
        session.share_context(&context);
        Self {
            session,
            log,
            context,
            own,
            _dir: dir,
        }
    }

    fn line(&self, line: &str) -> PluginLine {
        PluginLine::new(
            "workflows",
            line,
            "Test",
            &self.own,
            Duration::from_secs(20),
        )
    }

    async fn run(&self, line: PluginLine) -> Result<LineOutcome> {
        let (lines, around) = self.context.lines().expect("the session runs");
        lines.run(line, around, &CancellationToken::new()).await
    }

    async fn ran(&self, line: PluginLine) -> LineRan {
        match self.run(line).await.expect("it starts") {
            LineOutcome::Ran(ran) => ran,
            other => panic!("it did not run: {other:?}"),
        }
    }

    async fn start(&self, start: StartRequest) -> Result<()> {
        let (lines, around) = self.context.lines().expect("the session runs");
        let cancel = CancellationToken::new();
        lines.allow_start(start, None, around, &cancel).await
    }

    /// Answer the question that comes after `seen` others.
    async fn answer(&self, seen: usize, answer: PermissionAnswer) {
        let id = self.log.question(seen).await;
        let owner = self.session.approvals();
        owner.resolve_permission(&id, answer).expect("it waits");
    }
}

fn request(name: &str) -> StartRequest {
    let argv = ["workflow", "start", name].map(str::to_owned).to_vec();
    StartRequest::new(argv, format!("Start the workflow {name}?"))
        .with_about(vec!["Find, then Fix".to_owned()])
        .with_keeps(true)
}

#[tokio::test]
async fn a_line_has_its_two_outputs_apart_and_a_folder_of_its_own() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let line = r#"echo a; echo b >&2; echo "$COLOR"; echo "$TMPDIR" > "$TMPDIR/t"; exit 3"#;
    let line = bench
        .line(line)
        .with_env(vec![("COLOR".to_owned(), "red".to_owned())]);
    let ran = bench.ran(line).await;
    assert_eq!(
        (ran.stdout.as_str(), ran.stderr.as_str()),
        ("a\nred\n", "b\n")
    );
    assert_eq!(ran.status.code, Some(3));
    assert!(ran.stopped.is_none() && !ran.cut);
    let there = std::fs::read_to_string(bench.own.join("t")).expect("written");
    assert_eq!(there.trim_end(), bench.own.display().to_string());
    assert!(!bench.own.join(ERRORS_FILE).exists());
}

#[tokio::test]
async fn a_line_cannot_reach_the_session() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let mut host = LineHost::clone(&bench.context.lines().expect("it runs").0);
    let var = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    host.env.extend([
        var("SERVO_TOKEN", "t"),
        var("SERVO_SOCKET", "s"),
        var(SESSION_ENV, "/s"),
        var(BASH_ENV, "1"),
    ]);
    let env = host.env_for(&bench.line("true"), &Permitted::default(), None);
    let has = |name: &str| env.iter().any(|(known, _)| known == name);
    assert!(has(BASH_ENV) && has("PATH"));
    assert!(!has("SERVO_TOKEN") && !has("SERVO_SOCKET") && !has(SESSION_ENV));
}

#[tokio::test]
async fn a_line_has_the_commands_of_the_session_only_when_it_asks_for_them() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let dispatcher = Arc::new(
        Dispatcher::start(None, None, &[], Emitter::new(Arc::new(DiscardEvents)), None)
            .expect("a dispatcher starts"),
    );
    let mut host = LineHost::clone(&bench.context.lines().expect("it runs").0);
    host.dispatcher = Arc::downgrade(&dispatcher);
    let permitted = Permitted::default();
    assert!(host.pass_for(&bench.line("true"), &permitted).is_none());

    let line = bench.line("true").with_commands(true);
    let pass = host.pass_for(&line, &permitted).expect("it has a pass");
    let env = host.env_for(&line, &permitted, Some(&pass));
    let tokens: Vec<_> = env
        .iter()
        .filter(|(name, _)| name == "SERVO_TOKEN")
        .collect();
    assert_eq!(tokens.len(), 1);
    assert!(!tokens[0].1.is_empty());
}

#[tokio::test]
async fn a_line_is_stopped_at_its_limit_and_what_it_left_running_ends_with_it() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let mut line = bench.line("echo a; sleep 30");
    line.limit = Duration::from_secs(1);
    let ran = bench.ran(line).await;
    assert_eq!(ran.stdout, "a\n");
    let why = "it ran for 1 second, which is its limit";
    assert_eq!(ran.stopped.as_deref(), Some(why));

    let ran = bench.ran(bench.line("sleep 30 & echo $!")).await;
    let pid = ran.stdout.trim_end();
    let gone = format!(
        "for i in $(seq 50); do kill -0 {pid} 2>/dev/null || exit 0; sleep 0.1; done; exit 1"
    );
    // A process nobody has collected yet still has its number, so its state counts.
    let gone = format!("grep -q '^State:.Z' /proc/{pid}/status 2>/dev/null && exit 0; {gone}");
    assert!(bench.ran(bench.line(&gone)).await.status.success());
}

#[tokio::test]
async fn a_line_that_is_called_off_is_cancelled() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let (lines, around) = bench.context.lines().expect("the session runs");
    let cancel = CancellationToken::new();
    let line = bench.line("echo a; sleep 30");
    let (outcome, ()) = tokio::join!(lines.run(line, around, &cancel), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
    });
    assert_eq!(outcome.expect("it started"), LineOutcome::Cancelled);
}

#[tokio::test]
async fn what_a_line_prints_is_shown_while_it_runs_and_only_its_start_is_kept() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&seen);
    let tap: LineTap = Arc::new(move |tail| heard.lock().unwrap().push(tail.to_owned()));
    let line = bench
        .line("echo one; echo two >&2; printf half; sleep 1")
        .with_tap(Some(tap));
    assert_eq!(bench.ran(line).await.stdout, "one\nhalf");
    assert_eq!(seen.lock().unwrap().last().unwrap(), "one\ntwo\n");

    let line = format!("echo first; head -c {LINE_OUTPUT_MAX} /dev/zero");
    let ran = bench.ran(bench.line(&line)).await;
    assert!(ran.cut && ran.stdout.starts_with("first\n"));
    assert_eq!(ran.stdout.len(), LINE_OUTPUT_MAX);
}

#[tokio::test]
async fn a_file_takes_every_byte_that_a_line_prints() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let path = bench.own.join("copy");
    let print = "head -c 3000000 /dev/zero; printf '\\377end'";
    let line = |most| {
        let line = bench.line(print);
        line.with_file(Some(LineFile::new(&path, most)))
    };
    let ran = bench.ran(line(3_000_004)).await;
    assert_eq!((ran.stdout.as_str(), ran.cut), ("", false));
    assert_eq!(ran.stopped, None);
    let kept = std::fs::read(&path).expect("a copy");
    assert_eq!(kept.len(), 3_000_004);
    assert_eq!(&kept[3_000_000..], b"\xffend");
    let there = bench.run(line(1)).await.expect_err("it is there already");
    assert!(
        there.to_string().contains("could not be written"),
        "{there}"
    );
    std::fs::remove_file(&path).expect("removed");
    let ran = bench.ran(line(3_000_003)).await;
    assert!(ran.cut);
    let why = "it printed more than 3000003 bytes".to_owned();
    assert_eq!(ran.stopped, Some(why));
    assert_eq!(std::fs::metadata(&path).expect("a copy").len(), 3_000_003);
}

#[tokio::test]
async fn a_file_put_in_place_of_the_errors_is_not_read() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let line = format!(
        "echo seen >&2; rm \"$TMPDIR/{ERRORS_FILE}\"; ln -s /etc/passwd \"$TMPDIR/{ERRORS_FILE}\""
    );
    assert_eq!(bench.ran(bench.line(&line)).await.stderr, "seen\n");
}

#[tokio::test]
async fn a_line_only_gets_a_folder_of_its_own_plugin() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let state = bench
        .own
        .ancestors()
        .nth(3)
        .expect("the plugin's")
        .to_owned();
    let link = state.join("link");
    std::os::unix::fs::symlink("/tmp", &link).expect("a link");
    for own in [state.clone(), state.join(".."), link, state.join("gone")] {
        let mut line = bench.line("true");
        line.own = own;
        assert!(bench.run(line).await.is_err());
    }
    let mut line = bench.line("true");
    line.plugin = "jobs".to_owned();
    assert!(bench.run(line).await.is_err());
}

#[tokio::test]
async fn a_line_gets_a_folder_in_the_cache_of_its_plugin() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let home = tempfile::tempdir().expect("a home");
    let home = home.path().canonicalize().expect("a real path");
    let cached = home.join("cache/workflows/a");
    std::fs::create_dir_all(cached.join("files")).expect("folders");
    std::fs::create_dir_all(home.join("cache/mcp/a")).expect("folders");
    bench
        .session
        .permissions()
        .configure_grants(Some(&home), None);
    for (own, is_its) in [
        (cached.clone(), true),
        (cached.join("files"), false),
        (home.join("cache/workflows"), false),
        (home.join("cache/mcp/a"), false),
    ] {
        let mut line = bench.line("true");
        line.own = own;
        assert_eq!(bench.run(line).await.is_ok(), is_its);
    }
}

#[tokio::test]
async fn a_line_reads_the_input_it_was_given() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let input = "a \"b\"\n$HOME\n";
    let line = bench.line("cat; echo c >&2");
    let ran = bench.ran(line.with_input(Some(input.to_owned()))).await;
    assert_eq!((ran.stdout.as_str(), ran.stderr.as_str()), (input, "c\n"));
    assert!(!bench.own.join(INPUT_FILE).exists());
}

#[tokio::test]
async fn the_owners_rules_hold_for_a_line() {
    let entries = [
        ("rm *", PermissionVerdict::Deny),
        ("printf *", PermissionVerdict::Ask),
    ];
    let bench = Bench::new(PermissionMode::All, &entries);
    let LineOutcome::Refused(why) = bench.run(bench.line("rm x")).await.expect("held") else {
        panic!("an entry refuses it");
    };
    assert!(why.contains("rm x") && why.contains("config.json"), "{why}");

    let (ran, ()) = tokio::join!(
        bench.ran(bench.line("printf x")),
        bench.answer(0, PermissionAnswer::Once)
    );
    assert_eq!(ran.stdout, "x");
    let (outcome, ()) = tokio::join!(
        bench.run(bench.line("printf x")),
        bench.answer(1, PermissionAnswer::deny(None))
    );
    assert!(matches!(outcome.expect("held"), LineOutcome::Refused(_)));
}

#[tokio::test]
async fn a_question_names_the_view_that_wants_the_line() {
    let bench = Bench::new(PermissionMode::All, &[("printf *", PermissionVerdict::Ask)]);
    let view = AskingView::new("Errors", "errors");
    let line = bench.line("printf x").with_view(Some(view.clone()));
    tokio::join!(bench.ran(line), bench.answer(0, PermissionAnswer::Once));
    let asked = bench.log.payloads().into_iter().find_map(|it| match it {
        EventPayload::PermissionRequested { view, .. } => view,
        _ => None,
    });
    assert_eq!(asked, Some(view));
}

#[tokio::test]
async fn work_is_asked_about_in_every_mode_until_an_answer_is_kept() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let glob = servo_agent_plugin_sdk::PermissionPattern::command("workflow start fix");
    let (begun, ()) = tokio::join!(
        bench.start(request("fix")),
        bench.answer(0, PermissionAnswer::Session(vec![glob]))
    );
    begun.expect("the owner said yes");
    let questions = bench.log.questions();
    let (_, line, items) = &questions[0];
    assert_eq!(line, "workflow start fix");
    assert_eq!(items[0].suggested.as_deref(), Some("workflow start fix"));
    assert!(items[0].can_be_always());
    let PermissionCause::Start {
        question, about, ..
    } = &items[0].cause
    else {
        panic!("it says what begins");
    };
    assert_eq!(question, "Start the workflow fix?");
    assert_eq!(about, &["Find, then Fix"]);

    bench.start(request("fix")).await.expect("allowed before");
    let (begun, ()) = tokio::join!(
        bench.start(request("other")),
        bench.answer(1, PermissionAnswer::deny(Some("not now".to_owned())))
    );
    let why = begun.expect_err("the owner said no").to_string();
    assert!(why.contains("not now"), "{why}");
    assert_eq!(
        bench.log.answers().last().expect("answered").0,
        PermissionDecision::Deny
    );
}

#[tokio::test]
async fn an_entry_answers_for_the_owner_only_when_it_spells_the_command_out() {
    let allows = |glob| Bench::new(PermissionMode::Manual, &[(glob, PermissionVerdict::Allow)]);
    let bench = allows("workflow start *");
    bench.start(request("fix")).await.expect("spelled out");
    assert!(bench.log.questions().is_empty());
    // One that is new in a project is asked about, and the answer can still be kept.
    let new = request("fix").with_asks(true);
    let (begun, ()) = tokio::join!(bench.start(new), bench.answer(0, PermissionAnswer::Once));
    begun.expect("the owner said yes");
    assert!(bench.log.questions()[0].2[0].can_be_always());
    // What is started by its path can be something else the next time.
    let once = request("./fix").with_keeps(false);
    let (begun, ()) = tokio::join!(bench.start(once), bench.answer(1, PermissionAnswer::Once));
    begun.expect("the owner said yes");
    assert!(bench.log.questions()[1].2[0].suggested.is_none());

    let bench = allows("workflow *");
    let no = PermissionAnswer::deny(None);
    let (begun, ()) = tokio::join!(bench.start(request("fix")), bench.answer(0, no));
    assert!(begun.is_err());
    assert_eq!(bench.log.answers()[0].1, ApprovalBy::User);

    let refuses = [
        ("workflow start *", PermissionVerdict::Allow),
        ("workflow start fix", PermissionVerdict::Deny),
    ];
    let bench = Bench::new(PermissionMode::All, &refuses);
    assert!(bench.start(request("fix")).await.is_err());
    assert!(bench.log.questions().is_empty());
}

#[tokio::test]
async fn nothing_runs_once_the_session_is_gone() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let Bench {
        session, context, ..
    } = bench;
    assert!(context.lines().is_ok());
    drop(session);
    assert!(context.lines().is_err());
}

/// A hook that answers each line with what a test gives it.
struct Edits<F>(F);

#[async_trait::async_trait]
impl<F> servo_agent_plugin_sdk::ToolBeforeHook for Edits<F>
where
    F: Fn(BashArgs) -> ToolBeforeAnswer + Send + Sync + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: ToolBeforeInput,
        _: &servo_agent_plugin_sdk::SessionCtx,
    ) -> Result<ToolBeforeAnswer> {
        Ok((self.0)(input.call.args))
    }
}

impl Bench {
    /// Have the plugin `guard` answer each line with `edit`.
    fn hook(&mut self, edit: impl Fn(BashArgs) -> ToolBeforeAnswer + Send + Sync + 'static) {
        let hook = RegisteredHook::tool_before("guard", Arc::new(Edits(edit)));
        self.session.hooks = crate::hooks::HookChain::new(
            &[hook],
            &std::collections::BTreeMap::new(),
            self.session.settings.session_id.clone(),
            PathBuf::from(&self.session.settings.cwd),
            self.session.emitter.clone(),
        );
        self.session.share_context(&self.context);
    }
}

#[tokio::test]
async fn a_hook_can_refuse_a_line() {
    let mut bench = Bench::new(PermissionMode::All, &[]);
    bench.hook(|args| ToolBeforeAnswer::deny(format!("not {} here", args.command)));
    let outcome = bench.run(bench.line("echo a")).await.expect("an answer");
    let why = "guard refused it: not echo a here".to_owned();
    assert_eq!(outcome, LineOutcome::Refused(why));
}

#[tokio::test]
async fn a_hook_can_change_a_line_its_folder_and_its_limit() {
    let mut bench = Bench::new(PermissionMode::All, &[]);
    let dir = bench.own.join("sub");
    std::fs::create_dir(&dir).expect("a folder");
    let there = dir.display().to_string();
    bench.hook(move |mut args| {
        assert_eq!((args.dir.as_ref(), args.timeout), (None, Some(20)));
        args.command = "pwd; sleep 30".to_owned();
        args.dir = Some(there.clone());
        args.timeout = Some(1);
        ToolBeforeAnswer::changed(args)
    });
    let ran = bench.ran(bench.line("echo a")).await;
    assert_eq!(ran.stdout.trim_end(), dir.display().to_string());
    let why = "it ran for 1 second, which is its limit";
    assert_eq!(ran.stopped.as_deref(), Some(why));
}

#[tokio::test]
async fn the_rules_hold_for_what_a_hook_made_of_a_line() {
    let entries = [("touch *", PermissionVerdict::Deny)];
    let mut bench = Bench::new(PermissionMode::All, &entries);
    let made = bench.own.join("made");
    let command = format!("touch {}", made.display());
    bench.hook(move |mut args| {
        args.command.clone_from(&command);
        ToolBeforeAnswer::changed(args)
    });
    let outcome = bench.run(bench.line("true")).await.expect("an answer");
    assert!(matches!(outcome, LineOutcome::Refused(_)), "{outcome:?}");
    assert!(!made.exists());
}

#[tokio::test]
async fn a_question_that_is_called_off_starts_nothing() {
    let bench = Bench::new(PermissionMode::Manual, &[]);
    let (lines, around) = bench.context.lines().expect("the session runs");
    let cancel = CancellationToken::new();
    let made = bench.own.join("made");
    let line = bench.line(&format!("touch {}", made.display()));
    let (outcome, ()) = tokio::join!(lines.run(line, around.clone(), &cancel), async {
        bench.log.question(0).await;
        cancel.cancel();
    });
    assert_eq!(outcome.expect("an answer"), LineOutcome::Cancelled);
    assert!(!made.exists());

    let cancel = CancellationToken::new();
    let start = lines.allow_start(request("sort"), None, around, &cancel);
    let (allowed, ()) = tokio::join!(start, async {
        bench.log.question(1).await;
        cancel.cancel();
    });
    let error = allowed.expect_err("nobody said yes").to_string();
    assert!(error.contains("the call was interrupted"), "{error}");
}

#[tokio::test]
async fn a_line_that_floods_its_errors_is_stopped() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let line = "head -c 53000000 /dev/zero >&2; sleep 30";
    let ran = bench.ran(bench.line(line)).await;
    let why = "it printed more than 50 MB to standard error";
    assert_eq!(ran.stopped.as_deref(), Some(why));
    assert!(ran.cut);
    assert!(!bench.own.join(ERRORS_FILE).exists());
}

#[tokio::test]
async fn a_line_runs_in_the_place_that_its_host_gives() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let (lines, around) = bench.context.lines().expect("the session runs");
    let place = LinePlace {
        dir: bench.own.clone(),
        executor: Arc::clone(&lines.executor),
    };
    let cancel = CancellationToken::new();
    let ran = lines
        .run_in(place, bench.line("pwd"), around, &cancel)
        .await;
    let LineOutcome::Ran(ran) = ran.expect("it runs") else {
        panic!("it did not run");
    };
    assert_eq!(ran.stdout.trim_end(), bench.own.display().to_string());
}

/// Keeps whether what it was to start may have a network, and starts nothing.
struct Told(Mutex<Vec<bool>>);

impl Executor for Told {
    fn id(&self) -> &'static str {
        "told"
    }

    fn info(&self) -> servo_agent_plugin_sdk::ExecutorInfo {
        servo_agent_plugin_sdk::ExecutorInfo::new(true, "test")
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn servo_agent_plugin_sdk::ExecChild>> {
        self.0.lock().unwrap().push(spec.offline);
        Err(Error::Invalid("a test".to_owned()))
    }
}

/// The host makes the sandbox of such a place, and what holds the run holds there as well.
#[tokio::test]
async fn a_run_without_a_network_has_none_in_another_place_either() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let (lines, around) = bench.context.lines().expect("the session runs");
    let told = Arc::new(Told(Mutex::default()));
    let cancel = CancellationToken::new();
    for offline in [false, true] {
        lines.offline.store(offline, Ordering::SeqCst);
        let place = LinePlace {
            dir: bench.own.clone(),
            executor: told.clone(),
        };
        let line = bench.line("true");
        let ran = lines.run_in(place, line, around.clone(), &cancel).await;
        ran.expect_err("it starts nothing");
    }
    assert_eq!(*told.0.lock().unwrap(), [false, true]);
}
