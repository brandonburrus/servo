use std::path::Path;
use std::time::Instant;

use super::*;
use crate::{Executor as _, ProcessExecutor};

fn child(line: &str, dir: &Path, apart: bool) -> Box<dyn ExecChild> {
    let spec = SpawnSpec::new("bash", dir)
        .with_args(vec!["-c".to_owned(), line.to_owned()])
        .with_errors_apart(apart);
    let executor = ProcessExecutor::new("host", crate::ExecutorInfo::new(false, "no sandbox"));
    executor.spawn(spec).expect("it starts")
}

fn limits(output: usize) -> RunLimits {
    RunLimits::new(Duration::from_secs(20), output)
}

#[tokio::test]
async fn what_it_prints_is_kept_up_to_the_limit_from_either_end() {
    let dir = tempfile::tempdir().unwrap();
    let line = "printf 'first'; head -c 300000 /dev/zero; printf 'last'; exit 3";
    let start = finish(child(line, dir.path(), false), limits(5)).await;
    let start = start.unwrap();
    assert_eq!((&start.output[..], start.cut), (&b"first"[..], true));
    assert_eq!(start.status.map(|status| status.code_or_signal()), Some(3));
    assert!(!start.success());
    let end = limits(4).with_keep(Keep::End);
    let end = finish(child(line, dir.path(), false), end).await;
    let end = end.unwrap();
    assert_eq!((&end.output[..], end.cut), (&b"last"[..], true));
}

#[tokio::test]
async fn errors_that_are_apart_are_not_part_of_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let line = "head -c 300000 /dev/zero >&2; echo yes";
    let ran = finish(child(line, dir.path(), true), limits(100)).await;
    let ran = ran.unwrap();
    assert!(ran.success());
    assert_eq!((&ran.output[..], ran.cut), (&b"yes\n"[..], false));
}

/// A process in the background keeps the pipe open, and is stopped with the command.
#[tokio::test]
async fn what_a_command_leaves_running_does_not_hold_it_up() {
    let dir = tempfile::tempdir().unwrap();
    let began = Instant::now();
    let line = "(sleep 30; touch late) & echo done";
    let ran = finish(child(line, dir.path(), false), limits(100)).await;
    let ran = ran.unwrap();
    assert!(ran.success());
    assert_eq!(ran.output, b"done\n");
    assert!(began.elapsed() < Duration::from_secs(15));
}

#[tokio::test]
async fn one_that_takes_too_long_is_stopped_and_what_it_printed_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut short = limits(100);
    short.time = Duration::from_millis(500);
    let ran = finish(child("echo begun; sleep 30", dir.path(), false), short).await;
    let ran = ran.unwrap();
    assert_eq!((ran.status, &ran.output[..]), (None, &b"begun\n"[..]));
}

#[tokio::test]
async fn one_that_nobody_waits_for_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let child = child("sleep 1; touch late", dir.path(), false);
    let ran = tokio::time::timeout(Duration::from_millis(100), finish(child, limits(1))).await;
    assert!(ran.is_err());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!dir.path().join("late").exists());
}
