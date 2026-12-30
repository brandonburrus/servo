use std::os::unix::process::ExitStatusExt as _;

use servo_agent_sdk::protocol::rpc::PROTOCOL;

use super::*;
use crate::far::tests::welcome;

/// What `script` comes to in place of `ssh`.
async fn runs(script: &str) -> Result<Welcome, Fail> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    started("mini", command).await.map(|(_, welcome)| welcome)
}

#[test]
fn ssh_is_told_the_machine_as_a_name_and_nothing_else_as_one() {
    let given = arguments("mini");
    assert_eq!(given[given.len() - 3..], ["--", "mini", THERE]);
}

#[tokio::test]
async fn it_answers_after_what_the_shell_prints() {
    let answer = serde_json::json!({"jsonrpc": "2.0", "id": 1, "result": welcome()});
    let script = format!("echo Welcome; read hello; printf '%s\\n' '{answer}'; cat >/dev/null");
    let welcome = runs(&script).await.expect("it answered");
    assert_eq!(welcome.version, "1.2.3");
}

#[tokio::test]
async fn how_ssh_ends_says_why_nobody_answered() {
    for (script, problem, hint) in [
        (
            "exit 127",
            "Servo was not found on mini",
            "install it there",
        ),
        ("exit 255", "mini could not be reached", "ssh mini shows"),
        ("exit 2", "Servo on mini did not answer", "update it there"),
        // What a shell prints is no answer.
        (
            "echo Welcome; exit 2",
            "Servo on mini did not answer",
            "update",
        ),
    ] {
        let fail = runs(script).await.expect_err("nobody answered");
        assert_eq!(fail.problem(), problem, "{script}");
        assert!(fail.hint().starts_with(hint), "{}", fail.hint());
        assert_eq!(fail.code(), 1);
    }
    let killed = unreached("mini", Some(ExitStatus::from_raw(9)));
    assert_eq!(killed.problem(), "mini could not be reached");
}

#[test]
fn a_servo_that_speaks_otherwise_is_refused_with_which_to_update() {
    let says = |protocol: u32, session: Option<u32>| {
        let mut welcome = welcome();
        welcome["protocol"] = protocol.into();
        welcome["session_protocol"] = session.into();
        let welcome = serde_json::from_value(welcome).expect("a welcome");
        speaks_as_we_do("mini", &welcome).map_err(|fail| fail.hint().to_owned())
    };
    assert_eq!(says(PROTOCOL, Some(SESSION_PROTOCOL)), Ok(()));
    let here = Err("update this one: servo update".to_owned());
    let there = Err("update it there: ssh mini, then servo update".to_owned());
    assert_eq!(says(PROTOCOL + 1, Some(SESSION_PROTOCOL)), here);
    assert_eq!(says(PROTOCOL, Some(SESSION_PROTOCOL + 1)), here);
    assert_eq!(says(PROTOCOL, Some(SESSION_PROTOCOL - 1)), there);
    // One from before it said which.
    assert_eq!(says(PROTOCOL, None), there);
}
