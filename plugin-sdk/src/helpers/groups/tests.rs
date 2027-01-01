use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;

fn spawn_group() -> (u32, std::process::Child) {
    use std::os::unix::process::CommandExt;
    let child = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawns sleep");
    (child.id(), child)
}

fn wait_gone(pid: u32) {
    for _ in 0..50 {
        if probe_identity(pid) == Probe::Absent {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("process {pid} did not end");
}

fn write_test_record(
    dir: &Path,
    server: &str,
    child: u32,
    owner_pid: u32,
    owner_start: &str,
) -> PathBuf {
    let start = match probe_identity(child) {
        Probe::Found(start) => start,
        other => panic!("child identity unavailable: {other:?}"),
    };
    write_record(
        dir,
        server,
        &Record {
            owner_pid,
            owner_start: owner_start.to_owned(),
            pid: child,
            start,
        },
    )
    .expect("writes record")
}

#[test]
fn a_record_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let (pid, mut child) = spawn_group();
    let record = Record {
        owner_pid: 123,
        owner_start: "owner".to_owned(),
        pid,
        start: "child".to_owned(),
    };
    let path = write_record(dir.path(), "demo", &record).unwrap();
    assert_eq!(read_record(&path), Some(record));
    assert_eq!(parse_record("version=other\n"), None);
    let numbered = |pid: &str, pgid: &str| {
        parse_record(&format!(
            "version={VERSION}\nowner_pid=9\nowner_start=o\npid={pid}\npgid={pgid}\nstart=s\n"
        ))
    };
    assert!(numbered("77", "77").is_some());
    // None of these is the number of a group that a child could lead.
    for (pid, pgid) in [
        ("77", "78"),
        ("0", "0"),
        ("1", "1"),
        ("4294967295", "4294967295"),
    ] {
        assert_eq!(numbered(pid, pgid), None, "{pid} {pgid}");
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn an_absent_owner_makes_the_record_stale_and_reaping_stops_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let owner = 4_194_305;
    assert_eq!(probe_identity(owner), Probe::Absent);
    let (pid, mut child) = spawn_group();
    let path = write_test_record(dir.path(), "demo", pid, owner, "dead-owner");

    assert_eq!(reap_stale(dir.path()).unwrap(), 1);
    child.wait().unwrap();
    wait_gone(pid);
    assert!(!path.exists());
}

#[test]
fn an_owner_number_reused_by_another_process_does_not_keep_a_stale_group_alive() {
    let dir = tempfile::tempdir().unwrap();
    let (pid, mut child) = spawn_group();
    let owner = std::process::id();
    let path = write_test_record(dir.path(), "demo", pid, owner, "a previous servo process");

    assert_eq!(reap_stale(dir.path()).unwrap(), 1);
    child.wait().unwrap();
    wait_gone(pid);
    assert!(!path.exists());
}

#[test]
fn a_live_owner_keeps_its_server_running() {
    let dir = tempfile::tempdir().unwrap();
    let (pid, mut child) = spawn_group();
    let owner = std::process::id();
    let owner_start = match probe_identity(owner) {
        Probe::Found(start) => start,
        other => panic!("owner identity unavailable: {other:?}"),
    };
    let path = write_test_record(dir.path(), "demo", pid, owner, &owner_start);

    assert_eq!(reap_stale(dir.path()).unwrap(), 0);
    assert!(path.exists());
    match probe_identity(pid) {
        Probe::Found(_) => {}
        other => panic!("child should still run: {other:?}"),
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let _ = fs::remove_file(path);
}

#[test]
fn a_reused_child_number_is_never_signaled_and_its_record_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (pid, mut child) = spawn_group();
    let owner = std::process::id();
    let owner_start = match probe_identity(owner) {
        Probe::Found(start) => start,
        other => panic!("owner identity unavailable: {other:?}"),
    };
    let record = Record {
        owner_pid: owner,
        owner_start: owner_start.clone(),
        pid,
        start: "a previous incarnation".to_owned(),
    };
    let path = write_record(dir.path(), "demo", &record).unwrap();
    // Simulate a dead owner so only the child's identity protects the group.
    let dead = Command::new("true").spawn().unwrap();
    let dead_pid = dead.id();
    let mut dead = dead;
    dead.wait().unwrap();
    wait_gone(dead_pid);
    let path_dead = write_record(
        dir.path(),
        "demo",
        &Record {
            owner_pid: dead_pid,
            owner_start: "gone".to_owned(),
            ..record.clone()
        },
    )
    .unwrap();
    assert_eq!(reap_stale(dir.path()).unwrap(), 0);
    assert!(!path_dead.exists());
    assert!(!path.exists() || read_record(&path).is_some());
    match probe_identity(pid) {
        Probe::Found(_) => {}
        other => panic!("unrelated group was signaled: {other:?}"),
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let _ = fs::remove_file(path);
}

#[test]
fn recording_prunes_ended_groups_for_the_same_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (dead, mut dead_child) = spawn_group();
    let owner = std::process::id();
    let owner_start = match probe_identity(owner) {
        Probe::Found(start) => start,
        other => panic!("owner identity unavailable: {other:?}"),
    };
    let old = write_test_record(dir.path(), "old", dead, owner, &owner_start);
    dead_child.kill().unwrap();
    dead_child.wait().unwrap();
    wait_gone(dead);

    let (live, mut live_child) = spawn_group();
    let new = record(dir.path(), "new", live)
        .unwrap()
        .expect("the child is alive");
    assert!(!old.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(read_record(&new).unwrap().pid, live);

    live_child.kill().unwrap();
    live_child.wait().unwrap();
    fs::remove_file(new).unwrap();
}

#[test]
fn ps_tells_a_process_that_runs_from_one_that_does_not() {
    let own = ps_probe(std::process::id());
    assert!(
        matches!(&own, Probe::Found(start) if start.starts_with("ps:")),
        "{own:?}"
    );
    assert_eq!(own, ps_probe(std::process::id()));
    assert_eq!(ps_probe(4_194_305), Probe::Absent);
}
