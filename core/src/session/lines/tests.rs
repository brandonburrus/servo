use std::sync::Mutex;

use servo_agent_sdk::{ApprovalBy, PermissionAnswer, PermissionDecision, PermissionMode};

use super::super::Session;
use super::super::permission::tests::{Log, config, session};
use super::*;
use crate::child::SharedContext;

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
    let env = host.env_for(&bench.line("true"), &Permitted::default());
    let has = |name: &str| env.iter().any(|(known, _)| known == name);
    assert!(has(BASH_ENV) && has("PATH"));
    assert!(!has("SERVO_TOKEN") && !has("SERVO_SOCKET") && !has(SESSION_ENV));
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
async fn work_is_asked_about_in_every_mode_until_an_answer_is_kept() {
    let bench = Bench::new(PermissionMode::All, &[]);
    let glob = servo_agent_sdk::PermissionPattern::command("workflow start fix");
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
    // What is started by its path can be something else the next time.
    let once = request("./fix").with_keeps(false);
    let (begun, ()) = tokio::join!(bench.start(once), bench.answer(0, PermissionAnswer::Once));
    begun.expect("the owner said yes");
    assert!(bench.log.questions()[0].2[0].suggested.is_none());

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
