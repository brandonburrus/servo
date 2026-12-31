use super::*;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt as _;

fn executor() -> ProcessExecutor {
    ProcessExecutor::new("none", ExecutorInfo::new(false, "no sandbox"))
}

/// Whether the group still has a live member, the same question `reap` asks.
fn group_is_running(pid: u32) -> bool {
    group_members().is_some_and(|members| {
        members
            .iter()
            .any(|process| process.pgid == pid && process.is_alive())
    })
}

/// Whether the process is still doing anything. `ps` keeps listing a killed
/// child as a zombie until its parent reaps it, and the parent here is the test,
/// which never waits, so a stopped group has to be recognized by its state.
fn still_running(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .env("LC_ALL", "C")
        .args(["-p", &pid.to_string(), "-o", "stat="])
        .output()
        .expect("ps runs");
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// The signal lands asynchronously, so give it a moment before believing it.
fn wait_until_stopped(pid: u32) {
    for _ in 0..100 {
        if !still_running(pid) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the group is still running after two seconds");
}

/// Wait until the group has at least `count` live members, so a test that kills
/// the leader does so after it has started the children that keep the group
/// alive.
fn wait_for_members(pid: u32, count: usize) {
    for _ in 0..100 {
        let live = group_members().map_or(0, |members| {
            members
                .iter()
                .filter(|process| process.pgid == pid && process.is_alive())
                .count()
        });
        if live >= count {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the group never had {count} members");
}

/// The spec the shell manager builds for a `bash -c` call.
fn bash(cwd: &Path, command: &str) -> SpawnSpec {
    let mut spec = SpawnSpec::new("bash", cwd);
    spec.args = vec!["-c".to_owned(), command.to_owned()];
    spec
}

#[test]
fn elapsed_times_are_read_in_every_shape_ps_uses() {
    assert_eq!(elapsed_ms("05"), Some(5_000));
    assert_eq!(elapsed_ms("02:05"), Some(125_000));
    assert_eq!(elapsed_ms("01:02:05"), Some(3_725_000));
    assert_eq!(elapsed_ms("1-01:02:05"), Some(86_400_000 + 3_725_000));
    assert_eq!(elapsed_ms("soon"), None);
    assert_eq!(elapsed_ms("1:2:3:4"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_lists_processes_without_ps() {
    let before = now_ms().cast_signed();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let members = proc_members(Path::new("/proc")).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();

    let found = members.iter().find(|one| one.pid == child.id()).unwrap();
    assert_eq!(found.pgid, child.id());
    assert!(found.is_alive());
    assert!(
        within_window(found.started_ms, before),
        "{before} {}",
        found.started_ms
    );

    let folder = tempfile::tempdir().unwrap();
    assert!(proc_members(folder.path()).is_none(), "no table to read");
}

#[cfg(target_os = "linux")]
#[test]
fn a_program_name_does_not_shift_the_fields_of_a_process() {
    let stat = "7 (a) S (b) Z 1 5 5 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 250 0 0";
    let read = parse_stat(7, stat, 1_000).unwrap();
    assert_eq!((read.pgid, read.started_ms), (5, 3_500));
    assert!(!read.is_alive());
    assert!(parse_stat(7, "7 (cut off) S 1", 0).is_none());

    let leaving = "7 (true) X 0 -1 -1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 250 0 0";
    let read = parse_stat(7, leaving, 0).expect("it does not spoil the table");
    assert_eq!(read.pgid, 0);
    assert!(!read.is_alive());
}

#[test]
fn a_record_is_read_as_the_executor_that_wrote_it() {
    assert_eq!(
        parse_guard("none\t4711\t1700000000000\n"),
        Some(("none", 4711, 1_700_000_000_000))
    );
    assert_eq!(parse_guard("nonsense"), None);
    assert_eq!(parse_guard("none\tnot-a-pid\t0"), None);
}

#[test]
fn a_start_time_is_trusted_only_inside_an_asymmetric_window() {
    let recorded = 1_700_000_000_000;
    assert!(within_window(recorded, recorded));
    assert!(within_window(recorded - START_TOLERANCE_MS, recorded));
    assert!(!within_window(recorded - START_TOLERANCE_MS - 1, recorded));
    assert!(within_window(recorded + START_LATE_TOLERANCE_MS, recorded));
    assert!(
        !within_window(recorded + START_LATE_TOLERANCE_MS + 1, recorded),
        "a leader that started after the record is a reused number"
    );
}

#[test]
fn a_zombie_is_not_a_member_that_keeps_its_group_alive() {
    let listing = "  100   100 S+   00:04\n  101   100 Z    00:06\n  102   102 S    00:01\n";
    let members = parse_members(listing, 1_700_000_000_000).expect("a table");
    assert_eq!(members.len(), 3);
    assert!(members[0].is_alive());
    assert!(!members[1].is_alive(), "a reaped-in-waiting leader is gone");
    assert_eq!(members[1].started_ms, 1_700_000_000_000 - 6_000);
    assert_eq!(members[0].pgid, 100);
    assert!(
        parse_members("  100   100 S+\n", 1_700_000_000_000).is_none(),
        "a partial row makes the table unreadable, not empty"
    );
    assert!(
        parse_members("  \n", 1_700_000_000_000).is_none(),
        "an empty table cannot decide whether a group is gone"
    );
}

#[tokio::test]
async fn a_group_a_dead_servo_left_behind_is_stopped() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let running = executor()
        .spawn(bash(dir.path(), "sleep 30"))
        .expect("the command starts");
    running.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    assert!(group_is_running(pid), "the command is running");

    // Dropping the handle is what a killed servo does: nothing is signalled,
    // so the command keeps going.
    drop(running);
    assert_eq!(
        executor().reap(&guard).expect("the group is reaped"),
        Reaped::Stopped { pid }
    );
    wait_until_stopped(pid);
    assert!(!guard.exists(), "the record is deleted once it is used");
}

#[tokio::test]
async fn a_record_is_written_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "exec sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let mode = std::fs::metadata(&guard)
        .expect("the record")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "another user must not be able to aim the signal"
    );

    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the test cleans up after itself");
}

#[tokio::test]
async fn a_group_whose_leader_exited_is_reported_and_kept() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "sleep 30 & sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    wait_for_members(pid, 2);
    nix::sys::signal::kill(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the leader is killed");
    wait_until_stopped(pid);
    assert!(group_is_running(pid), "a child keeps the group alive");

    let reaped = executor().reap(&guard).expect("the record is read");
    match reaped {
        Reaped::Unverified { pid: found, reason } => {
            assert_eq!(found, pid);
            assert!(reason.contains("leader"), "{reason}");
        }
        other => panic!("a group without its leader is reported, not killed: {other:?}"),
    }
    assert!(group_is_running(pid), "nothing was signalled");
    assert!(guard.exists(), "the record is kept for a later attempt");

    nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the test cleans up after itself");
}

#[tokio::test]
async fn a_group_that_started_after_the_record_is_reported_and_kept() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "exec sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    // The record claims a start four seconds ago, but the group started at or
    // after the rewrite, which is later than the one-second allowance.
    let earlier = now_ms() - 4_000;
    std::fs::write(&guard, format!("none\t{pid}\t{earlier}\n")).expect("a rewritten record");

    let reaped = executor().reap(&guard).expect("the record is read");
    match reaped {
        Reaped::Unverified { pid: found, reason } => {
            assert_eq!(found, pid);
            assert!(reason.contains("started"), "{reason}");
        }
        other => panic!("a group that started later is reported, not killed: {other:?}"),
    }
    assert!(group_is_running(pid), "nothing was signalled");
    assert!(guard.exists(), "the record is kept for a later attempt");

    nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the test cleans up after itself");
}

#[tokio::test]
async fn a_group_left_as_a_zombie_is_gone() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "exec sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    nix::sys::signal::kill(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the leader is killed");
    wait_until_stopped(pid);
    assert!(!group_is_running(pid), "a zombie is not a live member");

    assert_eq!(
        executor().reap(&guard).expect("the record is read"),
        Reaped::Gone
    );
    assert!(!guard.exists(), "a gone group's record is deleted");
}

#[tokio::test]
async fn a_record_for_a_command_that_finished_is_dropped() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let mut child = executor()
        .spawn(bash(dir.path(), "exit 0"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let status = child.wait().await.expect("the command exits");
    assert!(status.success());

    assert_eq!(
        executor().reap(&guard).expect("nothing to reap"),
        Reaped::Gone
    );
    assert!(!guard.exists(), "a record is never read twice");
}

#[tokio::test]
async fn a_group_that_does_not_match_the_record_is_left_alone() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    // A record that is hours away from what `ps` reports is the shape a reused
    // process number takes, and it must not be signalled.
    let earlier = now_ms() - 3_600_000;
    std::fs::write(&guard, format!("none\t{pid}\t{earlier}\n")).expect("a rewritten record");

    let reaped = executor().reap(&guard).expect("the record is read");
    match reaped {
        Reaped::Unverified { pid: found, reason } => {
            assert_eq!(found, pid);
            assert!(reason.contains("started"), "{reason}");
        }
        other => panic!("a mismatched group is reported, not killed: {other:?}"),
    }
    assert!(group_is_running(pid), "the command is still running");
    assert!(guard.exists(), "the record is kept for a later attempt");

    nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the test cleans up after itself");
}

#[tokio::test]
async fn an_unverifiable_record_is_dropped_without_claiming_the_group_ended() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let child = executor()
        .spawn(bash(dir.path(), "sleep 30"))
        .expect("the command starts");
    child.guard(&guard).expect("the group is recorded");
    let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
        .expect("a record")
        .1;
    // Old enough to be past the window, and far enough from the live start
    // time that the identity check cannot hold either.
    let stale = now_ms() - (UNVERIFIED_MAX_AGE_MS.cast_unsigned() + 60_000);
    std::fs::write(&guard, format!("none\t{pid}\t{stale}\n")).expect("a rewritten record");

    let reaped = executor().reap(&guard).expect("the record is read");
    match reaped {
        Reaped::Unverified { pid: found, reason } => {
            assert_eq!(found, pid);
            assert!(reason.contains("dropped"), "{reason}");
        }
        other => panic!("a dropped record is not a group that ended: {other:?}"),
    }
    assert!(!guard.exists(), "a dropped record is not retried");
    assert!(group_is_running(pid), "nothing was signalled");

    nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
        .expect("the test cleans up after itself");
}

/// A command that never exits must not hold the capture, and the resume, open.
#[test]
fn a_capture_that_does_not_exit_is_given_up_on() {
    let started = std::time::Instant::now();
    // `exec` makes the shell become the sleep, so killing the child closes the
    // pipe the reader waits on rather than leaving it open in a grandchild.
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "exec sleep 5"]);
    assert!(
        capture(command, started + std::time::Duration::from_millis(200)).is_none(),
        "a command that outlives its deadline is unreadable, not waited on"
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "the capture is bounded by its deadline: {elapsed:?}"
    );
}

/// A child that exits while something it started still holds the pipe must not
/// hold the capture either: the read is bounded, not joined.
#[test]
fn a_capture_whose_pipe_outlives_its_child_is_given_up_on() {
    let started = std::time::Instant::now();
    let mut command = std::process::Command::new("/bin/sh");
    // The backgrounded `sleep` inherits the write end, so the reader never sees
    // the end of the pipe even though the shell itself exits.
    command.args(["-c", "printf 'x\\n'; sleep 0.4 &"]);
    assert!(
        capture(command, started + std::time::Duration::from_millis(200)).is_none(),
        "output that never ends is unreadable, not waited on"
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "the read is bounded by its deadline, not by the pipe: {elapsed:?}"
    );
    // The holder outlives the capture on purpose; outlive it here rather than
    // leave a process behind for the rest of the suite.
    std::thread::sleep(std::time::Duration::from_millis(400));
}

#[test]
fn a_capture_of_a_command_that_fails_is_unreadable() {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "exit 3"]);
    assert!(
        capture(command, std::time::Instant::now() + PS_CAPTURE_BUDGET).is_none(),
        "a non-zero exit means the table could not be read"
    );
}

#[test]
fn a_capture_returns_what_the_command_printed() {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "printf 'a\\nb\\n'"]);
    let stdout = capture(command, std::time::Instant::now() + PS_CAPTURE_BUDGET)
        .expect("the command prints and succeeds");
    assert_eq!(stdout, b"a\nb\n".to_vec());
}

#[test]
fn a_missing_record_is_nothing_to_own() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");

    assert_eq!(
        executor()
            .reap(&guard)
            .expect("a missing record is not an error"),
        Reaped::Gone
    );
    assert!(!guard.exists());
}

#[test]
fn an_unreadable_record_is_reported_and_kept() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    // A directory at the record's path has the right name and fails to read as
    // a record, the same shape a `PermissionDenied` or an `EIO` takes. The group
    // it might name cannot be shown to be gone, so the record stays.
    std::fs::create_dir(&guard).expect("a directory at the record's path");

    let error = executor()
        .reap(&guard)
        .expect_err("a record that cannot be read is not a group that is gone");
    let message = error.to_string();
    assert!(message.contains("could not read"), "{message}");
    assert!(
        guard.exists(),
        "an unreadable record is kept so a later resume can try again"
    );
}

#[test]
fn a_record_that_does_not_parse_is_reported_and_dropped() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    // The shape a torn or hand-edited record takes: present, readable, and
    // naming no group this executor could signal or look up.
    std::fs::write(&guard, "not a record\n").expect("a malformed record");

    let error = executor()
        .reap(&guard)
        .expect_err("a record that cannot be parsed is not a group that is gone");
    let message = error.to_string();
    assert!(message.contains("could not be parsed"), "{message}");
    assert!(
        !guard.exists(),
        "a record that will never parse is not kept for a later resume"
    );
}

/// A command that cannot be started is reported against the program that was
/// asked for, so the model is told what it got wrong rather than that a pipe
/// broke.
#[tokio::test]
async fn a_command_that_cannot_be_started_names_the_program() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut spec = SpawnSpec::new("not-a-program-this-machine-has", dir.path());
    spec.stdin = Stdin::Piped;
    let error = match executor().spawn(spec) {
        Ok(_) => panic!("nothing on this machine starts that program"),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(
        message.contains("not-a-program-this-machine-has"),
        "{message}"
    );
}

/// A command given a pipe gets a writable one, and one that was not gets none:
/// the pipe is the child's, handed over once, and what is written to it is what
/// the command reads.
#[tokio::test]
async fn a_piped_command_hands_back_its_stdin_and_what_it_reads() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut spec = SpawnSpec::new("cat", dir.path());
    spec.stdin = Stdin::Piped;
    let mut child = executor().spawn(spec).expect("cat is on the path");
    let mut stdin = child.stdin().expect("a piped command has one");
    stdin.write_all(b"from the model\n").await.expect("write");
    drop(stdin);
    let mut output = Vec::new();
    child
        .output()
        .read_to_end(&mut output)
        .await
        .expect("read the echo");
    assert_eq!(
        String::from_utf8_lossy(&output),
        "from the model\n",
        "the pipe carried what was written to it"
    );
    assert_eq!(
        child.wait().await.expect("cat exits").code,
        Some(0),
        "the command exits when its input ends"
    );

    let mut closed = SpawnSpec::new("cat", dir.path());
    closed.stdin = Stdin::Null;
    let mut child = executor().spawn(closed).expect("cat is on the path");
    assert!(
        child.stdin().is_none(),
        "a command given no stdin has none to hand back"
    );
    assert_eq!(child.wait().await.expect("cat exits").code, Some(0));
}

/// A command whose leader could not be identified has no group to signal and
/// nothing to record: it is left alone rather than signalled at a pid that is
/// guessed, and no later resume is told to try.
#[tokio::test]
async fn a_command_without_a_group_is_not_signalled_and_records_nothing() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    // A child started without a group of its own: the shape `spawn` cannot
    // produce, which is why the fallback has to be honest about it.
    let child = tokio::process::Command::new("true")
        .spawn()
        .expect("true is on the path");
    let mut ungrouped = ProcessChild {
        owner: "none",
        child,
        pgid: None,
        started_ms: now_ms(),
        output: None,
    };
    let error = ungrouped
        .signal_group(Signal::Term)
        .expect_err("there is no group to signal");
    assert!(error.to_string().contains("no process group"), "{error}");
    assert!(
        ungrouped.guard(&guard).is_ok() && !guard.exists(),
        "a command with no group leaves no record to reap"
    );
    let _ = ungrouped.wait().await;
}

#[tokio::test]
async fn a_guard_recorded_under_another_executor_is_still_reaped() {
    // A session written by `sandbox.mode = "macos"` and resumed under
    // `"none"` (or the reverse) still shares the guard format and process
    // group, so the record must be acted on rather than silently dropped.
    let dir = tempfile::tempdir().expect("a temporary directory");
    let guard = dir.path().join("1-0.guard");
    let running = executor()
        .spawn(bash(dir.path(), "exec sleep 30"))
        .expect("sleep starts");
    running.guard(&guard).expect("the group is recorded");
    let record = std::fs::read_to_string(&guard).expect("a record");
    let pid = parse_guard(&record).expect("a parsed record").1;
    let rewritten = record.replacen("none\t", "macos\t", 1);
    assert_ne!(record, rewritten, "the record named its owner");
    std::fs::write(&guard, rewritten).expect("a rewritten record");
    let reaped = executor().reap(&guard).expect("the group is reaped");
    assert!(
        matches!(reaped, Reaped::Stopped { pid: stopped } if stopped == pid),
        "{reaped:?}"
    );
    assert!(!guard.exists(), "the record is deleted once it is used");
}
