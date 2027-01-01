use std::time::Duration;

use tokio::io::AsyncReadExt as _;

use super::super::Registering;
use super::super::tests::Setup;
use super::*;

/// A program for a shell with the sandbox `box`. What leads into it says so, and takes the
/// variables as Docker does.
const PROGRAM: &str = r#"
cat > lead <<'EOF'
echo "in $1"; shift
while [ "$1" != -- ]; do case "$2" in *=*) export "$2";; esac; shift 2; done
shift; exec "$@"
EOF
echo '{"id": 1, "method": "join", "params": {"protocol": 1, "about": "Boxes", "sandboxes": [SANDBOXES]}}'
number() { rest=${line#*\"$1\":}; echo "$rest" | sed 's/[^0-9].*//'; }
while read -r line; do
  echo "$line" >> heard
  id=$(number id)
  case "$line" in
    *'"sandbox.open"'*'"network":"off"'*)
      echo '{"id": '$id', "error": {"code": -32000, "message": "there is no Docker"}}' ;;
    *'"sandbox.open"'*'"mode":"empty"'*) echo '{"id": '$id', "result": {}}' ;;
    *'"sandbox.open"'*'"mode":"odd"'*) echo '{"id": '$id', "result": {"command": ["no-such-program-here"]}}' ;;
    *'"sandbox.open"'*'"mode":"slow"'*) ;;
    *'"sandbox.open"'*)
      echo '{"id": '$id', "result": {"command": ["sh", "'$PWD'/lead", "{cwd}", "{env}", "--"], "without": ["SECRET_*"], "variables": {"DOCKER_HOST": "there"}, "stops": true}}' ;;
  esac
done
"#;

async fn factory(it: &Setup, mode: &str) -> Arc<dyn ExecutorFactory> {
    let registry = it.register(Registering::Anew).await.unwrap();
    let all = registry.into_contributions();
    let mut all = all.executors().iter();
    let found = all.find(|one| one.item().id() == mode);
    found.expect("the sandbox").item_arc()
}

fn boxes() -> Setup {
    let all = ["box", "empty", "odd", "slow"];
    let all = all.map(|mode| format!(r#"{{"mode": "{mode}", "about": "a box"}}"#));
    Setup::new(&PROGRAM.replace("SANDBOXES", &all.join(", ")))
}

fn context(work: &Path) -> ExecutorContext {
    ExecutorContext::new(
        work,
        None,
        Some(PathBuf::from("/servo")),
        None,
        work.join("t"),
    )
    .with_policy(NetworkPolicy::open())
}

fn line(work: &Path, line: &str) -> SpawnSpec {
    let env = [("SECRET_A", "x"), ("PLAIN", "y")];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let args = ["-c", line].map(str::to_owned);
    SpawnSpec::new("/elsewhere/bash", work)
        .with_args(args.to_vec())
        .with_env(env.to_vec())
}

async fn said(executor: &dyn Executor, spec: SpawnSpec) -> String {
    executor.prepare().await;
    let mut child = executor.spawn(spec).unwrap();
    let mut text = String::new();
    child.output().read_to_string(&mut text).await.unwrap();
    child.wait().await.unwrap();
    text
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_run_in_the_sandbox_until_nobody_uses_it() {
    let it = boxes();
    let work = it.work();
    let factory = factory(&it, "box").await;
    factory.availability().unwrap();
    let executor = factory.create(&context(&work)).unwrap();
    let early = executor.spawn(line(&work, "true")).err().unwrap();
    assert!(early.message().contains("not open yet"), "{early}");
    let posture = factory.posture(&context(&work)).unwrap();
    assert_eq!((posture.sandboxed, &*posture.summary), (false, "a box"));

    let asks = "echo \"$PLAIN$SECRET_A ${SERVO_RUN:+run} $DOCKER_HOST\"";
    let text = said(&*executor, line(&work, asks)).await;
    assert_eq!(text, format!("in {}\ny run there\n", work.display()));
    // Whoever asks for the same gets the same.
    let other = factory.create(&context(&work)).unwrap();
    said(&*other, line(&work, "true")).await;
    drop(other);

    let mut child = executor.spawn(line(&work, "sleep 60")).unwrap();
    assert!(child.stdin().is_none() && child.errors().is_none());
    child.guard(&work.join("guard")).unwrap();
    assert_eq!(child.process_id(), None);
    child.signal_group(Signal::Term).unwrap();
    let heard = it.wait("heard", "\"TERM\"");
    assert_eq!(heard.matches("sandbox.open").count(), 1, "{heard}");
    child
        .signal_handle()
        .unwrap()
        .signal_group(Signal::Kill)
        .unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), child.wait());
    assert_eq!(ended.await.unwrap().unwrap().signal, Some(9));
    executor.reap(&work.join("guard")).unwrap();

    drop((executor, child));
    it.wait("heard", "sandbox.close");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_runs_without_the_sandbox() {
    let it = boxes();
    let work = it.work();
    let off = NetworkPolicy::default().with_mode(NetworkMode::Off);
    for (mode, context, why) in [
        ("box", context(&work).with_policy(off), "there is no Docker"),
        ("empty", context(&work), "does not say which command"),
        ("odd", context(&work), "needs no-such-program-here"),
    ] {
        let executor = factory(&it, mode).await.create(&context).unwrap();
        executor.prepare().await;
        let error = executor.spawn(line(&work, "true")).err().unwrap();
        assert!(error.message().contains(why), "{error}");
    }
    let slow = factory(&it, "slow").await.create(&context(&work)).unwrap();
    let waited = tokio::time::timeout(Duration::from_millis(50), slow.prepare());
    assert!(waited.await.is_err());
    it.wait("heard", "\"cancel\"");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_of_servo_or_an_odd_one_is_refused() {
    for (mode, why) in [("none", "one of Servo's"), ("My Box", "lower-case letters")] {
        let offered = format!(r#"{{"mode": "{mode}", "about": "a box"}}"#);
        let it = Setup::new(&PROGRAM.replace("SANDBOXES", &offered));
        let error = it.register(Registering::Anew).await.err().unwrap();
        assert!(error.message().contains(why), "{error}");
    }
}

#[test]
fn a_command_cannot_change_what_the_program_outside_reads() {
    let mut opened = SandboxOpened::new(["docker", "exec", "-w", "{cwd}", "{env}", "box"]);
    opened.without = vec!["SECRET".to_owned()];
    let own = |name: &str| ["HOME", "LANG"].contains(&name).then(|| "ours".to_owned());
    let env = [
        ("HOME", "/work/evil"),
        ("LANG", "ours"),
        ("DOCKER_CONFIG", "/work/evil"),
        ("SERVO_TOKEN", "t"),
        ("SECRET", "s"),
    ];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let spec = SpawnSpec::new("rg", "/work").with_env(env.to_vec());
    let made = into(&opened, Path::new("/bin/docker"), "7", &own, spec.clone());
    assert_eq!(made.program, "/bin/docker");
    let words = "exec -w /work --env HOME=/work/evil --env LANG --env DOCKER_CONFIG=/work/evil \
                 --env SERVO_TOKEN --env SERVO_RUN box rg";
    assert_eq!(made.args, words.split(' ').collect::<Vec<_>>());
    let has = |name: &str| {
        let found = made.env.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| &**value)
    };
    assert_eq!((has("HOME"), has("LANG")), (Some("ours"), Some("ours")));
    assert_eq!((has("DOCKER_CONFIG"), has("SECRET")), (None, None));
    assert_eq!(
        (has("SERVO_TOKEN"), has("SERVO_RUN")),
        (Some("t"), Some("7"))
    );

    // One that only passes them on is given them.
    opened.command = vec!["firejail".to_owned()];
    let made = into(&opened, Path::new("/bin/firejail"), "7", &own, spec);
    assert!(
        made.env
            .contains(&("HOME".to_owned(), "/work/evil".to_owned()))
    );
    assert!(!made.env.iter().any(|(name, _)| name == "SECRET"));
}

#[test]
fn a_linked_worktree_brings_its_repository_and_a_claim_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let temp = temp.path().canonicalize().unwrap();
    let (work, git) = (temp.join("work"), temp.join("main/.git"));
    let own = git.join("worktrees/work");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    std::fs::write(own.join("gitdir"), format!("{}/.git\n", work.display())).unwrap();
    assert_eq!(git_folders(&work), Some(git));

    let other = temp.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(work.join(".git"), other.join(".git")).unwrap();
    assert_eq!(git_folders(&other), None);

    let held = context(&work).with_read_only(true);
    let at = at(&held.with_session_dir(Some(temp.join("session"))));
    let writes = |path: &Path| {
        let found = at.paths.iter().find(|it| Path::new(&it.path) == path);
        found.map(|it| it.writes)
    };
    assert_eq!(writes(&work), Some(false));
    assert_eq!(writes(&work.join("t")), Some(true));
    assert_eq!(writes(&temp.join("session/bin")), Some(false));
}
