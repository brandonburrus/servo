use servo_agent_plugin_sdk::protocol::plugins::RunSlashCommand;

use super::*;

/// A program that `script` is, and what it says that is no answer.
fn started(script: &str) -> (Arc<Running>, mpsc::Receiver<Option<Said>>) {
    let (tell, heard) = mpsc::channel();
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    let running = Running::start("shop", command, move |said| {
        let _ = tell.send(said);
    });
    (running.expect("it starts"), heard)
}

fn next(heard: &mpsc::Receiver<Option<Said>>) -> Option<Said> {
    heard
        .recv_timeout(Duration::from_secs(20))
        .expect("it says something")
}

#[tokio::test]
async fn a_call_is_answered_and_what_it_asks_is_heard() {
    let (running, heard) = started(
        r#"echo '{"id": 7, "method": "join", "params": {"about": "x"}}'
           read answer; echo "$answer" >&2
           read call; echo '{"id": 1, "result": null}'; read call
           echo '{"id": 2, "error": {"code": 1, "message": "no such thing"}}'; cat"#,
    );
    let asked = next(&heard).expect("a request");
    assert_eq!(asked.method.as_deref(), Some("join"));
    running.answer(&asked.id.expect("its number"), Ok(json!({})));
    running
        .call(&RunSlashCommand::default())
        .await
        .expect("it is done");
    let refused = running.call(&RunSlashCommand::default()).await;
    assert_eq!(refused.expect_err("it refuses").message(), "no such thing");
}

#[tokio::test]
async fn a_call_to_one_that_ends_says_what_it_said_last() {
    let (running, heard) = started("read call; echo 'out of ideas' >&2; exit 3");
    let call = running.call(&RunSlashCommand::default()).await;
    let why = call.expect_err("nobody answers").message().to_owned();
    assert_eq!(why, "the plugin shop ended: out of ideas");
    assert!(next(&heard).is_none());
    let call = running.call(&RunSlashCommand::default()).await;
    assert_eq!(call.expect_err("it is over").message(), why);
}

#[test]
fn a_line_that_is_no_message_ends_it() {
    let (running, heard) = started("echo hello; sleep 100");
    assert!(next(&heard).is_none());
    let why = running.over().expect("it is over");
    assert!(why.contains("sent a line that is no message"), "{why}");
}

/// One that does not end by itself is stopped, with what it started.
#[test]
fn nothing_is_left_of_one_that_is_dropped() {
    let scratch = tempfile::tempdir().expect("a folder");
    let file = scratch.path().join("pid");
    let script = format!(
        "sleep 300 & echo $! > '{}'; echo '{{\"method\": \"up\"}}'; wait",
        file.display()
    );
    let (running, heard) = started(&script);
    next(&heard);
    let pid = std::fs::read_to_string(file).expect("its number");
    let pid = Pid::from_raw(pid.trim().parse().expect("a number"));
    drop(running);
    let give_up = Instant::now() + Duration::from_secs(20);
    while nix::sys::signal::kill(pid, None).is_ok() {
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if state.contains(") Z ") {
            break;
        }
        assert!(Instant::now() < give_up, "{pid} still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}
