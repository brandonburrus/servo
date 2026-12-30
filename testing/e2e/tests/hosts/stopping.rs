//! `servo session stop` ends sessions that run, and nothing else.

use std::os::unix::net::UnixListener;
use std::process::Child;

use serde_json::Value;
use servo_agent_core::host::HostState;

use super::terminal::Terminal;
use super::*;

/// What a command said on standard error, once it is known that it failed.
pub(crate) fn refusal(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    String::from_utf8(output.stderr.clone()).expect("text")
}

/// Open a session in `folder` and wait until it has answered its first message.
pub(crate) fn answered(home: &Home, mock: &Mock, folder: &Path) -> (Terminal, HostRecord) {
    let before: Vec<u32> = home.hosts().iter().map(|host| host.pid).collect();
    let program = harness::binary("servo-fixture");
    let args = ["-p", "say something"];
    let mut terminal = Terminal::of(&program, home.path(), mock, &args, |command| {
        command.cwd(folder);
    });
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    let mut hosts = home.hosts();
    hosts.retain(|host| !before.contains(&host.pid));
    assert_eq!(hosts.len(), 1, "{hosts:?}");
    (terminal, hosts.remove(0))
}

/// A model that has a job, an agent, and the session itself each run a command that ends
/// only when it is stopped, and tells `folder` who they are.
pub(crate) fn all_at_work() -> Mock {
    let busy = |name: &str| format!("sh -c 'echo $$ > {name}.pid; exec sleep 300'");
    let command = format!(
        "job start --name wait -- {}; agent start --name helper 'dig here'; {}",
        busy("job"),
        busy("own")
    );
    let to = |task: &str, command: &str| Reply {
        to: Some(task.to_owned()),
        ..calls(command)
    };
    Mock::start(vec![
        to("lead the work", &command),
        to("dig here", &busy("agent")),
    ])
}

/// The processes of [`all_at_work`], once each of them runs.
pub(crate) fn workers(folder: &Path) -> Vec<u32> {
    let read = |name: &str| {
        let said = std::fs::read_to_string(folder.join(format!("{name}.pid"))).ok()?;
        said.trim().parse().ok()
    };
    let all = || {
        let read: Option<Vec<u32>> = ["job", "own", "agent"].into_iter().map(read).collect();
        read
    };
    eventually("all of them work", || all().is_some());
    all().expect("they do")
}

#[test]
fn a_session_at_work_ends_with_its_job_and_its_agent() {
    let home = Home::new();
    let mock = all_at_work();
    let servo = |args: &[&str]| home.servo_at(home.path(), &mock, args);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "lead the work"]);
    let workers = workers(home.path());
    let host = home.host();
    let id = host.session.as_str();
    eventually("the agent is counted", || home.host().agents == 1);
    // The agent has a session as well, which runs in no process of its own.
    let listed = printed(&servo(&["session", "ls", "--running", "--json"]));
    let listed: Value = serde_json::from_str(&listed).expect("JSON");
    assert_eq!(listed["running"]["state"], "working", "{listed}");
    assert_eq!(listed["running"]["agents"], 1, "{listed}");

    let stopped = servo(&["session", "stop", id]);
    assert_eq!(printed_out(&stopped), format!("Stopped {id}.\n"));
    terminal.wait_for_exit();
    eventually("nothing of it runs", || {
        !runs(host.pid) && !workers.iter().any(|pid| runs(*pid))
    });
    assert!(home.nothing_runs());

    // It is saved, and says that it was interrupted.
    let log = home.servo().join("sessions").join(id).join("events.jsonl");
    let log = std::fs::read_to_string(log).expect("a log");
    let last = log
        .lines()
        .rfind(|line| line.contains("\"turn.finished\""))
        .expect("the turn ended");
    assert!(last.contains("interrupted"), "{last}");
    let again = servo(&["session", "stop", id]);
    assert_eq!(printed_out(&again), format!("{id} is not running.\n"));
}

/// Servo asks at the limit of a goal in no turn, so the session is what takes the question
/// back, and the log has that before it closes.
#[test]
fn a_session_that_asks_about_its_goal_ends_with_a_whole_log() {
    let home = Home::new();
    let mock = Mock::start(vec![says("I looked."), says("I looked again.")]);
    let servo = harness::binary("servo");
    let args = ["-c", "goals.limits.turns=1"];
    let mut terminal = Terminal::of(&servo, home.path(), &mock, &args, |_| {});
    terminal.wait_until_ready();
    terminal.type_at("/goal note.txt says yes\r");
    terminal.wait_for("The goal has used 1 turn, its limit");
    let id = home.host().session.to_string();

    let stopped = home.servo_at(home.path(), &mock, &["session", "stop", "--all"]);
    assert_eq!(printed_out(&stopped), format!("Stopped {id}.\n"));
    terminal.wait_for_exit();
    let log = home.servo().join("sessions").join(&id).join("events.jsonl");
    let log = std::fs::read_to_string(log).expect("a log");
    let count = |kind: &str| log.matches(kind).count();
    assert_eq!(count("\"question.requested\""), 1, "{log}");
    assert_eq!(count("\"question.resolved\""), 1, "{log}");
    assert_eq!(count("Goal paused"), 0, "it is said when it opens again");
}

/// What a command printed. A wait of more than a second is told of on standard error.
fn printed_out(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout.clone()).expect("text")
}

#[test]
fn several_sessions_are_ended_at_once_and_an_unknown_one_is_an_error() {
    let home = Home::new();
    let mock = Mock::start((0..4).map(|_| says("An answer.")).collect());
    let servo = |args: &[&str]| home.servo_at(home.path(), &mock, args);
    let mut open: Vec<_> = (0..4)
        .map(|_| answered(&home, &mock, home.path()))
        .collect();
    let id = |at: usize, open: &[(Terminal, HostRecord)]| open[at].1.session.to_string();

    let (one, two) = (id(0, &open), id(1, &open));
    let stopped = servo(&["session", "stop", "nobody", &one, &two.to_lowercase()]);
    assert!(refusal(&stopped).contains("nobody"), "{stopped:?}");
    let mut said: Vec<String> = String::from_utf8_lossy(&stopped.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    said.sort();
    let mut ended = vec![format!("Stopped {one}."), format!("Stopped {two}.")];
    ended.sort();
    assert_eq!(said, ended);
    assert_eq!(home.hosts().len(), 2);

    let stopped = servo(&["session", "stop", "--all"]);
    assert_eq!(printed_out(&stopped).lines().count(), 2, "{stopped:?}");
    assert!(home.hosts().is_empty());
    for (terminal, host) in &mut open {
        terminal.wait_for_exit();
        eventually("the host ended", || !runs(host.pid));
    }
    let none = servo(&["session", "stop", "--all"]);
    assert_eq!(printed(&none), "No session is running.\n");
}

#[test]
fn a_session_that_hangs_is_killed_with_what_it_had_started() {
    let home = Home::new();
    let mock = all_at_work();
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "lead the work"]);
    let workers = workers(home.path());
    let host = home.host();
    let id = host.session.as_str();
    signal(host.pid, "STOP");

    let started = Instant::now();
    let stopped = home.servo_at(home.path(), &mock, &["session", "stop", id]);
    let took = started.elapsed();
    let killed = format!("Killed {id}, which had not ended after 10 seconds.\n");
    assert_eq!(printed_out(&stopped), killed);
    assert!(took >= Duration::from_secs(10), "{took:?}");
    assert!(took < Duration::from_secs(25), "{took:?}");
    terminal.wait_for_exit();
    eventually("nothing of it runs", || {
        !runs(host.pid) && !workers.iter().any(|pid| runs(*pid))
    });
    assert!(home.hosts().is_empty());
}

#[test]
fn a_session_that_another_command_runs_is_named_and_goes_on() {
    let home = Home::new();
    let mock = Mock::start(vec![Reply {
        delay_ms: 60_000,
        ..says("Too late.")
    }]);
    let mut run: Child = harness::command(home.path(), &mock.base_url())
        .args(["run", "take your time"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it runs");
    eventually("it works", || mock.received() == 1);
    let session = std::fs::read_dir(home.servo().join("sessions"))
        .expect("sessions")
        .next()
        .expect("one")
        .expect("an entry")
        .file_name();
    let id = session.to_str().expect("text");

    let refused = home.servo_at(home.path(), &mock, &["session", "stop", id]);
    let why = refusal(&refused);
    assert!(
        why.contains(id) && why.contains(&run.id().to_string()),
        "{why}"
    );
    let all = home.servo_at(home.path(), &mock, &["session", "stop", "--all"]);
    assert_eq!(printed(&all), "No session is running.\n");
    assert!(run.try_wait().expect("it is ours").is_none(), "it goes on");
    run.kill().expect("it is ours");
    run.wait().expect("it is ours");
}

/// The file of a host can name a process that has its number by now, or that never was one.
#[test]
fn a_process_that_only_has_the_number_of_a_host_is_left_alone() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut terminal, mut host) = answered(&home, &mock, home.path());
    home.stop_all();
    terminal.wait_for_exit();

    let mut bystander = Command::new("sleep").arg("300").spawn().expect("it runs");
    host.pid = bystander.id();
    host.state = HostState::Idle;
    let ran = home.path().join("ran");
    let trap = home.path().join("trap");
    std::fs::write(&trap, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).expect("written");
    host.program = trap;
    let _listener = UnixListener::bind(&host.socket).expect("bound");
    let file = HostFiles::new(&home.servo())
        .publish(&host)
        .expect("published");
    let id = host.session.as_str();
    for args in [["session", "stop", id], ["session", "stop", "--all"]] {
        let refused = home.servo_at(home.path(), &mock, &args);
        let why = refusal(&refused);
        assert!(why.contains(&bystander.id().to_string()), "{why}");
        assert_eq!(refused.stdout, b"", "{refused:?}");
    }
    assert!(runs(bystander.id()));
    assert!(!ran.exists(), "nothing runs the program of a file");
    file.remove().expect("removed");
    std::fs::remove_file(&host.socket).expect("it is ours");
    bystander.kill().expect("it is ours");
    bystander.wait().expect("it is ours");
}

#[test]
fn a_command_of_the_agent_cannot_stop_a_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    let from_bash = |args: &[&str]| {
        harness::command_for("servo-fixture", home.path(), &mock.base_url())
            .env("FIXTURE_COPIES", "1")
            .env("SERVO_BASH", "1")
            .args(args)
            .output()
            .expect("it runs")
    };
    for args in [
        &["session", "stop", host.session.as_str()][..],
        &["session", "stop", "--all"],
        &["session", "stop", "--help"],
    ] {
        let why = refusal(&from_bash(args));
        assert!(
            why.contains("servo session stop is not available from a bash tool call"),
            "{why}"
        );
    }
    let help = printed(&from_bash(&["session", "--help"]));
    assert!(!help.contains("stop"), "{help}");
    let listed: Value = serde_json::from_str(&printed(&from_bash(&[
        "session",
        "ls",
        "--running",
        "--json",
    ])))
    .expect("JSON");
    assert_eq!(listed["id"], host.session.as_str());
    assert!(listed["running"].get("line").is_none(), "{listed}");
    assert!(runs(host.pid));
    home.stop_all();
    terminal.wait_for_exit();
}
