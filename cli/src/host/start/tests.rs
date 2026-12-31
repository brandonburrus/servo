use std::time::Instant;

use servo_agent_core::ConfigOverride;

use super::*;

const SOON: Duration = Duration::from_secs(20);

fn start() -> Start {
    Start {
        session: Asked::New {
            cwd: Some("/work".into()),
            model: None,
            worktree: WorktreeChoice::Auto,
            unsaved: false,
        },
        given: Given {
            simple: true,
            ..vec![ConfigOverride::parse("tui.theme=dark").expect("an override")].into()
        },
        project: ProjectConfigPolicy::IgnoreUntrusted,
        walk: ProjectWalk::default(),
        read_only: true,
        purpose: Some("review".to_owned()),
        handed_off_from: None,
        read_only_if_held: true,
        only_command: Some("mcp-jira".to_owned()),
        name: Some("Login page".to_owned()),
        base: Some("origin/main".to_owned()),
        agent: Some("reviewer".to_owned()),
        permissions: Some(PermissionMode::Manual),
        effort: Some(ReasoningEffort::parse("high").expect("a level")),
        run: None,
        source: None,
        program: Some("/opt/servo".into()),
    }
}

/// A process that does what `script` says in the place of a host.
fn host(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

fn runs(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill runs")
        .success()
}

/// Wait for the process whose ID is in `file` to be gone.
async fn gone(file: &std::path::Path) {
    let pid = std::fs::read_to_string(file).expect("it wrote its process ID");
    let give_up = Instant::now() + SOON;
    while runs(pid.trim()) {
        assert!(Instant::now() < give_up, "process {pid} is left");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const READY: &str = r#"{"ready":{"session":"01ABC","socket":"/s","warnings":[],"notes":["n"]}}"#;

#[tokio::test]
async fn a_host_is_told_what_to_open_and_says_where_it_is() {
    let dir = tempfile::tempdir().expect("a folder");
    let (told, pid) = (dir.path().join("told"), dir.path().join("pid"));
    let script = format!(
        "echo $$ > {}; echo running; cat > {}; echo '{READY}'; exec sleep 1000",
        pid.display(),
        told.display()
    );
    let launched = launch(host(&script), &start(), SOON).await;
    let Ok(Launched::Ready(starting, ready)) = launched else {
        panic!("it is ready: {launched:?}");
    };
    assert_eq!(ready.session, SessionId::new("01ABC"));
    assert_eq!(ready.socket, PathBuf::from("/s"));
    assert_eq!(ready.notes, ["n"]);
    let told: Start = serde_json::from_slice(&std::fs::read(&told).expect("it was told"))
        .expect("what a host reads");
    assert_eq!(told.given, start().given);
    assert!(told.read_only);
    assert_eq!(told.name.as_deref(), Some("Login page"));
    assert_eq!(told.base.as_deref(), Some("origin/main"));
    assert_eq!(told.agent.as_deref(), Some("reviewer"));
    assert_eq!(told.project, ProjectConfigPolicy::IgnoreUntrusted);
    assert_eq!(told.permissions, Some(PermissionMode::Manual));
    assert_eq!(told.effort, start().effort);
    assert!(matches!(
        told.session,
        Asked::New { cwd: Some(cwd), .. } if cwd == std::path::Path::new("/work")
    ));

    // One that nobody goes on to use is not left running.
    let id = std::fs::read_to_string(&pid).expect("it wrote its process ID");
    assert!(runs(id.trim()));
    drop(starting);
    gone(&pid).await;
}

#[tokio::test]
async fn a_host_that_is_let_go_outlives_who_started_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let pid = dir.path().join("pid");
    let script = format!(
        "echo $$ > {}; echo running; echo '{READY}'; exec sleep 3",
        pid.display()
    );
    let launched = launch(host(&script), &start(), SOON).await;
    let Ok(Launched::Ready(starting, _)) = launched else {
        panic!("it is ready: {launched:?}");
    };
    starting.let_go();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let id = std::fs::read_to_string(&pid).expect("it wrote its process ID");
    assert!(runs(id.trim()));
    // It is still a child of this process, which clears it away once it has ended.
    gone(&pid).await;
}

#[tokio::test]
async fn a_host_can_find_the_session_taken_or_fail_in_its_own_words() {
    let locked = launch(host(r#"echo running; echo '"locked"'"#), &start(), SOON).await;
    assert!(matches!(locked, Ok(Launched::Locked)), "{locked:?}");

    let failed = r#"echo running; echo '{"failed":{"problem":"no such model","hint":"name another","code":1}}'"#;
    let failed = launch(host(failed), &start(), SOON).await.unwrap_err();
    assert_eq!(failed.message(), "no such model (name another)");
    assert_eq!(failed.code(), 1);
}

/// It has nothing left to do but to end, and is not cut off at that.
#[tokio::test]
async fn a_host_that_has_said_why_there_is_no_session_ends_by_itself() {
    for last_words in [
        r#""locked""#,
        r#"{"failed":{"problem":"no such model","hint":"name another","code":2}}"#,
    ] {
        let dir = tempfile::tempdir().expect("a folder");
        let ended = dir.path().join("ended");
        let script = format!(
            "echo running; echo '{last_words}'; sleep 0.3; : > {}",
            ended.display()
        );
        drop(launch(host(&script), &start(), SOON).await);
        let give_up = Instant::now() + SOON;
        while !ended.exists() {
            assert!(Instant::now() < give_up, "it was ended after {last_words}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// Whatever goes wrong before a host is ready, the caller hears of it in time and no
/// process is left.
#[tokio::test]
async fn a_host_that_never_says_it_is_ready_is_ended() {
    let limit = Duration::from_millis(1500);
    for (script, said) in [
        (
            "echo running; exec sleep 1000",
            "did not answer within 1.5 seconds",
        ),
        (
            "echo running; echo ready; exec sleep 1000",
            "could not be understood",
        ),
        (
            "echo running; printf '{\"ready\":{\"sess'",
            "could not be understood",
        ),
        (
            "echo running; echo oh no >&2; exit 1",
            "ended before it was ready: oh no",
        ),
        ("echo oh no >&2; exit 1", "ended before it was ready: oh no"),
        ("exit 1", "ended before it was ready"),
    ] {
        let dir = tempfile::tempdir().expect("a folder");
        let pid = dir.path().join("pid");
        let script = format!("echo $$ > {}; {script}", pid.display());
        let began = Instant::now();
        let failed = launch(host(&script), &start(), limit).await.unwrap_err();
        assert!(failed.to_string().contains(said), "{script}: {failed}");
        assert!(began.elapsed() < SOON);
        gone(&pid).await;
    }
}

/// The system can take seconds to look at a program that it has not run before.
#[tokio::test]
async fn the_time_until_a_host_runs_is_not_its_own() {
    let limit = Duration::from_millis(500);
    let script = format!("sleep 1.2; echo running; cat > /dev/null; echo '{READY}'");
    let launched = launch(host(&script), &start(), limit).await;
    assert!(matches!(launched, Ok(Launched::Ready(..))), "{launched:?}");

    // It is not waited for without an end either.
    tokio::time::pause();
    let began = Instant::now();
    let failed = launch(host("exec sleep 1000"), &start(), limit).await;
    let failed = failed.unwrap_err().to_string();
    assert!(
        failed.contains("did not start within 60 seconds"),
        "{failed}"
    );
    assert!(began.elapsed() < SOON);
}

#[tokio::test]
async fn a_program_that_cannot_be_run_is_named() {
    let start = start();
    let failed = launch(Command::new("/no/such/servo"), &start, SOON).await;
    let failed = failed.unwrap_err();
    assert!(failed.to_string().contains("/no/such/servo"), "{failed}");
}
