use std::os::unix::process::ExitStatusExt as _;

use servo_agent_plugin_sdk::SessionControl as _;
use servo_agent_plugin_sdk::protocol::rpc::PROTOCOL;

use super::*;
use crate::far::opening::tests::far;
use crate::far::tests::{There, welcome};
use crate::host::tests::at_home_with;

/// What `script` comes to in place of `ssh`.
async fn runs(script: &str) -> Result<Welcome, Fail> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    let started = started("mini", command, false).await;
    started.map(|(_, welcome)| welcome).map_err(|why| why.fail)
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

#[tokio::test]
async fn a_machine_that_answered_before_is_tried_again_or_asked_about() {
    let again = async |script: &str| {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        match started("mini", command, false).await {
            Ok(_) => panic!("nobody answers"),
            Err(why) => why.goes_on(),
        }
    };
    for asks in [
        "echo 'me@mini: Permission denied (publickey).' >&2; exit 255",
        "echo 'Host key verification failed.' >&2; exit 255",
    ] {
        assert!(matches!(again(asks).await, Ok(Again::Asks)), "{asks}");
    }
    for later in [
        "echo 'ssh: connect to host mini port 22: Operation timed out' >&2; exit 255",
        "kill -9 $$",
    ] {
        assert!(matches!(again(later).await, Ok(Again::NotYet)), "{later}");
    }
    let Err(fail) = again("exit 127").await else {
        panic!("it is not there any more");
    };
    assert_eq!(fail.problem(), "Servo was not found on mini");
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

#[test]
fn it_is_the_ssh_of_the_path_that_connects() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = std::env::var("PATH").expect("a path");
    let path = format!("{}:{path}", folder.path().display());
    at_home_with(
        "far::ssh::tests::it_is_the_ssh_of_the_path_that_connects",
        &[("PATH", &path)],
        |_| async {
            // This runs in a process of its own, with the folder first in its path.
            let path = std::env::var("PATH").expect("a path");
            let (folder, _) = path.split_once(':').expect("the folder is first");
            let answer = serde_json::json!({"jsonrpc": "2.0", "id": 1, "result": welcome()});
            let script = format!(
                "#!/bin/sh\ncase \"$*\" in *' -- mini exec '*) ;; *) exit 255 ;; esac\n\
                 echo 'Enter passphrase' >&2\nread hello\nprintf '%s\\n' '{answer}'\n\
                 cat >/dev/null\n"
            );
            let ssh = std::path::Path::new(folder).join("ssh");
            std::fs::write(&ssh, script).expect("written");
            let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&ssh, runs).expect("it can be run");

            let (_, welcome) = connect("mini").await.expect("it answered");
            assert_eq!(welcome.version, "1.2.3");
            let fail = connect("other").await.expect_err("nobody answered");
            assert_eq!(fail.problem(), "other could not be reached");

            for may_ask in [true, false] {
                let again = connect_again("mini", may_ask).await;
                assert!(matches!(again, Ok(Again::Connected(_))));
                let again = connect_again("other", may_ask).await;
                assert!(matches!(again, Ok(Again::NotYet)));
            }

            // The list of the sessions there does so by itself.
            let (link, mini) = There::greeted("").await;
            let far = far(link);
            drop(mini);
            while !far.is_cut_off() {
                tokio::task::yield_now().await;
            }
            far.connects_quietly().await.expect("it answered");
            assert!(!far.is_cut_off());
        },
    );
}

#[tokio::test]
async fn an_ssh_that_is_not_there_is_named() {
    let missing = Command::new("/no/such/folder/ssh");
    let started = started("mini", missing, true).await;
    let fail = started.expect_err("nothing starts").fail;
    assert!(
        fail.problem().starts_with("ssh could not be started: "),
        "{}",
        fail.problem()
    );
}
