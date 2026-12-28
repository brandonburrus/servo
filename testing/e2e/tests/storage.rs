//! Keeping stored sessions within the space they may take, across real processes.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use serde_json::Value;
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, asks, runs, runs_within, says, wait_until,
};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// `servo <args>`, with `SERVO_BASH` set when a session's own command runs it.
fn servo(work: &Workspace, mock: &Mock, from_bash: bool, args: &[&str]) -> Output {
    let mut command = work.command(mock);
    if from_bash {
        command.env("SERVO_BASH", "1");
    }
    let output = command.args(args).output().expect("servo runs");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    output
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn worked(output: Output) -> Output {
    assert!(output.status.success(), "{output:?}");
    output
}

/// A reply that comes late enough for the cleanup beside the run to be through.
fn slowly(text: &str) -> Reply {
    Reply {
        delay_ms: 3_000,
        ..says(text)
    }
}

/// Make the session in `dir` one last used years ago, and the next cleanup due.
fn age(work: &Workspace, dir: &Path) {
    let log = dir.join("events.jsonl");
    let text = std::fs::read_to_string(&log).expect("the log");
    let mut aged = String::new();
    for line in text.lines() {
        let mut event: Value = serde_json::from_str(line).expect("an event");
        event["ts"] = "2020-01-02T10:00:00.000Z".into();
        aged.push_str(&format!("{event}\n"));
    }
    std::fs::write(&log, aged).expect("the log");
    let _ = std::fs::remove_file(work.home.join("cache/storage.json"));
}

/// Output that is too long to show the model, and a change that `/undo` can take back.
const WORK: &str = "echo new > made.txt; seq 1 60000";

/// Months later, a start removes what an old session can do without and says so. The
/// session still resumes, still forks, and never takes a number for its output that the
/// conversation has used.
#[test]
fn a_start_trims_an_old_session_which_still_resumes_and_forks() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        runs(WORK),
        says("counted"),
        slowly("hello"),
        runs(WORK),
        says("counted again"),
    ]);
    worked(servo(&work, &mock, false, &["run", "count to a lot"]));
    let id = work.session_of("count to a lot");
    let dir = work.home.join("sessions").join(&id);
    let spill = dir.join("outputs/bash-1.txt");
    let undo = dir.join("plugins/checkpoints/repo");
    assert!(undo.is_dir(), "a restore point was kept");
    assert!(std::fs::metadata(&spill).expect("saved output").len() > 100_000);
    age(&work, &dir);

    let next = worked(servo(&work, &mock, false, &["run", "say hello"]));

    assert!(
        err(&next).contains("of old files from 1 stored session"),
        "{next:?}"
    );
    assert!(!undo.exists());
    let left = std::fs::read_to_string(&spill).expect("a note in its place");
    assert!(left.contains("Servo removed this"), "{left}");
    let shown = out(&worked(servo(&work, &mock, false, &["storage"])));
    assert!(shown.contains("2 sessions"), "{shown}");
    assert!(shown.contains("nothing to remove"), "{shown}");

    let forked = worked(servo(&work, &mock, false, &["session", "fork", &id]));
    assert!(out(&forked).contains("Forked"), "{forked:?}");
    let resumed = ["run", "--resume", &id, "again"];
    worked(servo(&work, &mock, false, &resumed));
    assert!(std::fs::metadata(dir.join("outputs/bash-2.txt")).is_ok());
    assert!(undo.is_dir(), "a new history began");
}

/// What commands leave in `$TMPDIR` goes when the session ends, also when the session goes
/// on in the terminal first, and a kept one loses nothing.
#[test]
fn a_session_that_ends_empties_its_temporary_folder() {
    let leaves = |name: &str| runs(&format!("mkdir $TMPDIR/{name} && seq 9 > $TMPDIR/{name}/a"));
    let work = Workspace::new();
    let mock = Mock::start(vec![
        leaves("one"),
        says("done"),
        leaves("two"),
        says("done again"),
        leaves("three"),
        says("left one there"),
    ]);
    let folder = |task: &str| {
        let id = work.session_of(task);
        (id.clone(), work.home.join("sessions").join(id).join("tmp"))
    };
    worked(servo(&work, &mock, false, &["run", "first"]));
    let (id, tmp) = folder("first");
    assert_eq!(std::fs::read_dir(&tmp).expect("the folder").count(), 0);

    worked(servo(&work, &mock, false, &["session", "keep", &id]));
    worked(servo(
        &work,
        &mock,
        false,
        &["run", "--resume", &id, "more"],
    ));
    assert!(tmp.join("two/a").exists());

    let mut terminal = Terminal::start(&work.command(&mock));
    terminal.wait_for("mock/scenario");
    terminal.enter("third");
    terminal.wait_for("left one there");
    let (_, tmp) = folder("third");
    assert!(tmp.join("three/a").exists());
    terminal.enter("/quit");
    wait_until("the folder is empty", || !tmp.join("three").exists());
}

/// The person can look, keep a session, and trim one. A session's own command can look.
#[test]
fn storage_is_shown_to_anyone_and_changed_only_by_the_person() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![runs(WORK), says("counted")]);
    worked(servo(&work, &mock, false, &["run", "count to a lot"]));
    let id = work.session_of("count to a lot");
    let spill = work
        .home
        .join("sessions")
        .join(&id)
        .join("outputs/bash-1.txt");
    let full = std::fs::metadata(&spill).expect("saved output").len();
    let trim = ["storage", "trim", "--session", &id, "--yes", "outputs"];

    for refused in [&trim[..], &["session", "keep", &id]] {
        let output = servo(&work, &mock, true, refused);
        assert_eq!(output.status.code(), Some(2), "{refused:?}");
        assert!(
            err(&output).contains("not available from a bash tool call"),
            "{output:?}"
        );
    }
    let json = worked(servo(&work, &mock, true, &["storage", "--json"]));
    let json: Value = serde_json::from_str(&out(&json)).expect("one object");
    assert_eq!(json["sessions"], 1);
    assert_eq!(json["largest"][0]["id"], id);

    worked(servo(&work, &mock, false, &["session", "keep", &id]));
    let kept = servo(&work, &mock, false, &trim);
    assert_eq!(kept.status.code(), Some(1));
    assert!(err(&kept).contains("is kept"), "{kept:?}");
    let let_go = ["session", "keep", &id, "--off"];
    worked(servo(&work, &mock, false, &let_go));
    let asked = servo(&work, &mock, false, &["storage", "trim", "--session", &id]);
    assert_eq!(asked.status.code(), Some(2), "nobody is there to ask");
    assert_eq!(std::fs::metadata(&spill).expect("untouched").len(), full);

    let done = worked(servo(&work, &mock, false, &trim));
    assert!(out(&done).contains("from 1 session"), "{done:?}");
    assert!(std::fs::metadata(&spill).expect("a note").len() < 100);
}

/// The limits are the person's, whatever a repository says.
#[test]
fn a_project_cannot_set_what_is_removed() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    std::fs::write(
        work.project.join(".servo.json"),
        r#"{"session": {"storage": {"limit": "1KB"}}}"#,
    )
    .expect("a project config");
    let output = servo(&work, &mock, false, &["run", "hello"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(err(&output).contains("session.storage"), "{output:?}");
}

/// Press `key` in a list, once it has been up for the half second in which it takes no
/// answer.
fn choose(terminal: &mut Terminal, key: &str) {
    std::thread::sleep(Duration::from_millis(800));
    terminal.press(key);
}

/// In the terminal, `/storage` only prints, `/storage sessions` trims the session picked
/// from its list once the person says so, and `/sessions keep` protects the one on screen,
/// which is open.
#[test]
fn the_terminal_shows_trims_and_keeps() {
    let work = Workspace::new();
    let mock = Mock::start(vec![runs(WORK), says("counted"), says("hello there")]);
    worked(servo(&work, &mock, false, &["run", "count to a lot"]));
    let old = work.session_of("count to a lot");
    let sessions = work.home.join("sessions");
    let spill = sessions.join(&old).join("outputs/bash-1.txt");
    age(&work, &sessions.join(&old));

    let mut command = work.command(&mock);
    // The cleanup at the start would leave nothing to trim by hand.
    command.args(["-c", "session.storage.over_limit=warn"]);
    let mut terminal = Terminal::start(&command);
    terminal.wait_for("mock/scenario");
    terminal.enter("say hello");
    terminal.wait_for("hello there");
    let here = work.session_of("say hello");

    terminal.enter("/storage");
    terminal.wait_for("Outside the limit");
    terminal.wait_for("keeps or trims one session");
    assert!(!terminal.text().contains("The largest sessions"));
    terminal.enter("/storage sessions");
    terminal.wait_for("The largest sessions");
    let shown = terminal.text();
    assert!(shown.contains("count to a lot"), "{shown}");
    assert!(shown.contains("can be removed"), "{shown}");
    choose(&mut terminal, "\r");
    terminal.wait_for("Trim it");
    choose(&mut terminal, "j");
    choose(&mut terminal, "\r");
    terminal.wait_for("cannot be brought back");
    assert!(text(&spill).lines().count() > 1, "nothing went yet");
    choose(&mut terminal, "j");
    choose(&mut terminal, "\r");
    terminal.wait_for("Freed ");
    assert_eq!(text(&spill), "Servo removed this to free disk space.\n");

    terminal.enter("/sessions keep");
    terminal.wait_for("Kept: nothing is removed from this session");
    let record = sessions.join(&here).join("storage.json");
    let kept = || text(&record).contains("\"kept\":true");
    wait_until("the session is kept", kept);
    terminal.enter("/sessions keep off");
    terminal.wait_for("No longer kept");
    assert!(!kept(), "{}", text(&record));
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The restore points of the session in `dir`, oldest first.
fn restore_points(dir: &Path) -> Vec<String> {
    let refs = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(dir.join("plugins/checkpoints/repo"))
        .args([
            "for-each-ref",
            "--format=%(subject)",
            "refs/servo/checkpoints",
        ])
        .output()
        .expect("git runs");
    out(&refs).lines().map(str::to_owned).collect()
}

/// Files that compress to nothing less than their size.
const DATA: &str = "head -c 600000 /dev/urandom > data.bin";

/// An open session stays within its own limit. Its oldest restore points go, those of the
/// turn that runs stay, and when that is not enough no more are made and it says so.
#[test]
fn an_open_session_drops_its_oldest_restore_points_at_its_limit() {
    let work = Workspace::repo();
    let turn = || [runs(DATA), says("written")];
    let mut replies: Vec<Reply> = (0..6).flat_map(|_| turn()).collect();
    replies.extend([
        runs(DATA),
        runs(DATA),
        runs(DATA),
        runs(DATA),
        says("a lot"),
    ]);
    let mock = Mock::start(replies);
    let limit = "session.storage.session_limit=2MB";
    worked(servo(&work, &mock, false, &["-c", limit, "run", "write"]));
    let id = work.session_of("write");
    let dir = work.home.join("sessions").join(&id);
    let again = ["-c", limit, "run", "--resume", &id, "again"];
    for turns in 2..=6 {
        let run = worked(servo(&work, &mock, false, &again));
        assert!(!err(&run).contains("checkpoints"), "{run:?}");
        let points = restore_points(&dir).len();
        assert!((1..=4).contains(&points), "{points} after {turns}");
    }
    assert!(dir.join("plugins/checkpoints/history-removed").exists());

    let run = worked(servo(&work, &mock, false, &again));
    assert!(
        err(&run).contains("checkpoints have stopped, because this session has reached the limit"),
        "{run:?}"
    );
    assert!(!restore_points(&dir).is_empty());
}

/// In each request a message differs from the log, because the secret in it was not known
/// when it was written.
#[test]
fn a_long_session_that_learns_a_secret_late_stays_small() {
    const SECRET: &str = "wren-harbor-51-kestrel";
    let work = Workspace::repo();
    let source: String = (0..4_000)
        .map(|n| format!("line {n} of a source file\n"))
        .collect();
    work.write("source.txt", &source);
    let mut replies = vec![says("noted")];
    replies.extend((0..39).map(|n| match n % 4 {
        0 => runs(&format!("echo change {n} >> source.txt")),
        _ => runs(&format!("seq {n}000 {n}400")),
    }));
    replies.push(says("all done"));
    let mock = Mock::start(replies);
    let opening = format!("the token is {SECRET}");
    worked(servo(&work, &mock, false, &["run", &opening]));
    let id = work.session_of(&opening);
    let mut later = work.command(&mock);
    later.env("MOCK_API_KEY", SECRET);
    worked(
        later
            .args(["run", "--resume", &id, "go on"])
            .output()
            .expect("servo runs"),
    );

    let dir = work.home.join("sessions").join(&id);
    let log = text(&dir.join("events.jsonl"));
    let requests: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .filter(|event: &Value| event["type"] == "model.request")
        .collect();
    assert_eq!(requests.len(), 41);
    let cited = &requests[1]["messages_blob"];
    assert!(cited.is_string(), "{:?}", requests[1]);
    let all_cite = requests[1..].iter().all(|it| it["messages_blob"] == *cited);
    assert!(all_cite, "each stored the change again");
    let last = requests[40]["seq"].to_string();
    let inspected = worked(servo(
        &work,
        &mock,
        false,
        &["session", "inspect", "request", &id, &last],
    ));
    assert!(out(&inspected).contains("the replayed bytes match the record"));

    assert_eq!(restore_points(&dir).len(), 10);
    let size = |path: &Path| {
        let sizes = std::process::Command::new("du")
            .arg("-sk")
            .arg(path)
            .output();
        let sizes = out(&sizes.expect("du runs"));
        let kib = sizes.split_whitespace().next().expect("a size");
        kib.parse::<u64>().expect("a number") * 1024
    };
    assert!(size(&dir) < 2_000_000, "{} in all", size(&dir));
    let repo = dir.join("plugins/checkpoints/repo");
    assert!(size(&repo) < 1_000_000, "{} of restore points", size(&repo));
}

/// Over the limit, what an agent that has ended saved goes too, and the conversation of
/// both stays.
#[test]
fn an_open_session_drops_the_saved_output_of_agents_that_have_ended() {
    let work = Workspace::new();
    let count = |lines: u32| runs(&format!("seq 1 {lines}"));
    let mock = Mock::start(vec![
        asks("ask 'count one'"),
        count(60_000),
        says("counted one"),
        asks("ask 'count two'"),
        count(60_001),
        says("counted two"),
        runs("true"),
        says("all counted"),
    ]);
    let limit = "session.storage.session_limit=500KB";
    worked(servo(&work, &mock, false, &["-c", limit, "run", "lead"]));
    let output = |task: &str| {
        let dir = work.home.join("sessions").join(work.session_of(task));
        text(&dir.join("outputs/bash-1.txt")).lines().count()
    };
    let left = [output("count one"), output("count two")];
    assert!(left.contains(&1), "one of them made room: {left:?}");
}

/// A file over the size that a checkpoint captures is left alone by an undo, and the run
/// says so.
#[test]
fn a_file_that_is_too_large_is_not_captured() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![runs(DATA), says("written")]);
    let largest = "checkpoints.max_file_size=100KB";
    let run = worked(servo(&work, &mock, false, &["-c", largest, "run", "write"]));
    assert!(
        err(&run).contains("checkpoints leave out files larger than 98 KiB"),
        "{run:?}"
    );
    let dir = work.home.join("sessions").join(work.session_of("write"));
    assert_eq!(restore_points(&dir), Vec::<String>::new());
}

/// Told to delete, a start removes whole sessions and names them, but not the one it goes on
/// in, one that is kept, or one with work in its worktree.
#[test]
fn a_start_deletes_whole_sessions_only_when_told_to() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        says("one"),
        says("two"),
        says("three"),
        runs("echo draft > draft.txt"),
        says("four"),
        slowly("again"),
    ]);
    let run = |args: &[&str]| worked(servo(&work, &mock, false, args));
    run(&["run", "goes on"]);
    run(&["run", "is kept"]);
    run(&["run", "may go"]);
    run(&["run", "--worktree=draft", "has work"]);
    let id = |task: &str| work.session_of(task);
    let there = |id: &str| work.home.join("sessions").join(id).exists();
    let (goes_on, kept, free, busy) = (id("goes on"), id("is kept"), id("may go"), id("has work"));
    run(&["session", "keep", &kept]);
    for id in [&goes_on, &kept, &free, &busy] {
        age(&work, &work.home.join("sessions").join(id));
    }

    let limit = "session.storage.limit=1KB";
    let delete = "session.storage.over_limit=delete";
    let options = ["-c", limit, "-c", delete];
    let resumed = [&options[..], &["run", "--resume", &goes_on, "more"]].concat();
    let said = err(&run(&resumed));

    assert!(
        said.contains("deleted 1 session with its conversation"),
        "{said}"
    );
    assert!(
        said.contains(&free) && said.contains("uncommitted work"),
        "{said}"
    );
    assert!(!there(&free));
    assert!(there(&goes_on) && there(&kept) && there(&busy));
}

/// Whatever a command prints goes to the disk, so it costs the process next to nothing.
/// A build for tests takes minutes over a gigabyte, so this prints less and holds the
/// process to a part of that.
#[cfg(target_os = "linux")]
#[test]
fn what_a_command_prints_is_not_held_in_memory() {
    const PRINTED_KB: u64 = 12 * 1024;
    let work = Workspace::repo();
    let print = |kb: u64| format!("yes 'one of very many lines' | head -c {}", kb * 1024);
    let mock = Mock::start(vec![
        runs_within(60, &print(256)),
        runs_within(60, &print(PRINTED_KB)),
        slowly("printed"),
    ]);
    let running = work.spawn(&mock, &["run", "print a lot"]);
    let peak = || {
        let status = std::fs::read_to_string(format!("/proc/{}/status", running.pid()));
        let status = status.expect("it still runs");
        let most = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
        let most = most.and_then(|most| most.trim().strip_suffix(" kB"));
        let most: u64 = most.and_then(|most| most.parse().ok()).expect("its peak");
        most
    };
    wait_until("a little is printed", || mock.received() == 2);
    let before = peak();
    wait_until("a lot is printed", || mock.received() == 3);
    let grew = peak() - before;
    assert!(grew < PRINTED_KB / 2, "{grew} kB more than {before} kB");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}
