use super::*;
use servo_agent_plugin_sdk::CallId;

fn output(code: Option<i32>, signal: Option<i32>, timed: bool, stopped: bool) -> BashOutput {
    let id = CallId::from("c1");
    let text = String::new();
    BashOutput::new(
        id, code, signal, timed, stopped, 1, text, false, None, 0, 0, false,
    )
}

#[test]
fn how_a_command_ended_is_said() {
    for (output, says) in [
        (output(Some(0), None, false, false), "exit code 0"),
        (output(None, Some(9), false, false), "ended by signal 9"),
        (
            output(None, Some(9), true, false),
            "stopped at its time limit",
        ),
        (output(None, Some(2), false, true), "interrupted"),
        (output(None, None, false, false), "no exit code"),
        (
            output(None, None, false, false).with_job(Some("3".to_owned())),
            "still running, as background job 3",
        ),
    ] {
        assert_eq!(ended(&output), says);
    }
}

#[test]
fn the_newest_commands_stay() {
    let mut evidence = Evidence::default();
    for at in 0..40 {
        evidence.add(
            &format!("c{at}"),
            "exit code 0".to_owned(),
            &"x".repeat(5_000),
        );
    }
    let size: usize = evidence.ran.iter().map(Ran::size).sum();
    assert!(size <= ALL);
    assert_eq!(evidence.ran.last().map(|ran| &*ran.command), Some("c39"));
    assert_eq!(evidence.left_out as usize + evidence.ran.len(), 40);
    assert_eq!(evidence.ran[0].output.len(), OUTPUT);
}

#[test]
fn what_the_model_says_with_goal_is_no_evidence() {
    assert!(is_ours("goal done 'x'"));
    assert!(!is_ours("goals"));
    assert!(!is_ours("cargo test && goal done x"));
}
