//! Automations: tasks that start by themselves, from the proposal or the command that turns
//! one on, over the background service, to what its owner is told.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, kinds, listed, messages, runs, says, text, to, wait_until,
};
use servo_agent_e2e::common::harness::{notified, services};
use servo_agent_e2e::common::mock::Mock;

/// A workspace whose model has a price, so that a limit in dollars works.
struct Place {
    work: Workspace,
    mock: Mock,
}

impl Place {
    fn new(mock: Mock) -> Self {
        Self::with(mock, json!({}))
    }

    fn with(mock: Mock, more: Value) -> Self {
        let work = Workspace::new();
        let mut config = json!({"providers": {"mock": {
            "api": "chat_completions",
            "base_url": mock.base_url(),
            "pricing": {"input_per_mtok": 1000, "output_per_mtok": 1000}
        }}});
        let more = more.as_object().expect("an object").clone();
        config.as_object_mut().expect("an object").extend(more);
        work.configure(&config);
        // One without a profile, which could put the programs of the system back in front of
        // their stand-ins.
        let shell = work.home.join("shell");
        fs::write(&shell, "#!/bin/sh\neval \"$4\"\n").expect("a shell");
        fs::set_permissions(shell, fs::Permissions::from_mode(0o755)).expect("a mode");
        Self { work, mock }
    }

    /// The build that finds the programs of the system on `PATH`, where there are stand-ins.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.work.command_for("servo-fixture", &self.mock);
        command
            .env("FIXTURE_PLAIN", "1")
            .env("SHELL", self.work.home.join("shell"))
            .args(args);
        command
    }

    /// What `servo <args>` prints, which has to go well.
    fn servo(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("servo runs");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("text")
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.work.home.join("automations").join(name)
    }

    /// An automation file with `on` as what starts it.
    fn text(&self, on: &str, task: &str) -> String {
        format!(
            "---\ndescription: Greets\ncwd: {}\non: [{{ {on} }}]\ntell: always\n---\n{task}\n",
            self.work.project.display()
        )
    }

    /// Save an automation called `hello` that never comes up by itself during a test, and
    /// turn it on as its owner does.
    fn hello(&self) {
        self.hello_with("");
    }

    /// The same with `more` lines in its file.
    fn hello_with(&self, more: &str) {
        fs::create_dir_all(self.file("")).expect("a folder");
        let text = self.text("every: 2h", "Greet the owner.");
        let text = text.replacen("---\n", &format!("---\n{more}"), 1);
        fs::write(self.file("hello.md"), text).expect("a file");
        let mut terminal = Terminal::start(&self.command(&["automation", "enable", "hello"]));
        terminal.wait_for("Turn hello on? [y/N]");
        assert!(terminal.text().contains("Greet the owner."));
        terminal.press("y\r");
        terminal.wait_for("hello is on.");
        terminal.wait_to_end();
    }

    /// Have `hello` be on for long already, so that a run is due.
    fn much_later(&self) {
        let path = self.file("state.json");
        let state = fs::read(&path).expect("a state");
        let mut state: Value = serde_json::from_slice(&state).expect("JSON");
        let hello = &mut state["automations"]["hello"];
        for time in ["since", "seen"] {
            hello[time] = json!("2026-12-01T09:00:00Z");
        }
        fs::write(path, state.to_string()).expect("written");
    }

    /// Have the checks of `hello` be due again.
    fn much_later_for_checks(&self) {
        for (file, names) in [
            ("state.json", &["automations", "hello"][..]),
            ("checks/hello.json", &["checks"][..]),
        ] {
            let path = self.file(file);
            let mut kept: Value =
                serde_json::from_slice(&fs::read(&path).expect("it is kept")).expect("JSON");
            let mut at = &mut kept;
            for name in names {
                at = &mut at[*name];
            }
            if file == "state.json" {
                at["check_at"] = Value::Null;
            } else {
                for check in at.as_object_mut().expect("checks").values_mut() {
                    check["next"] = check["at"].clone();
                }
            }
            fs::write(path, kept.to_string()).expect("written");
        }
    }

    fn git(&self, args: &[&str]) {
        let git = Command::new("git")
            .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.work.project)
            .output()
            .expect("git runs");
        assert!(git.status.success(), "{git:?}");
    }

    /// The service, as launchd and systemd start it: with little of the owner's environment.
    fn serve(&self) -> Service {
        let mut command = self.command(&["automation", "serve"]);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        Service(command.spawn().expect("it starts"))
    }

    /// Take in how a run went, which the service does when it is there.
    fn settle(&self) {
        let mut once = self.command(&["automation", "serve"]);
        let once = once.env("SERVO_AUTOMATIONS_PART", "once").output();
        let once = once.expect("it runs");
        assert!(once.status.success(), "{once:?}");
    }

    /// The last thing that was asked is to stop the service.
    fn is_not_installed(&self) {
        let asked = services(&self.work.home);
        let last = asked.last().expect("it was installed");
        assert!(
            last.contains("stop") || last.contains("bootout"),
            "{asked:?}"
        );
    }

    fn log(&self) -> Vec<Value> {
        listed(&self.servo(&["automation", "log", "hello", "--json"]))
    }
}

struct Service(Child);

impl Service {
    fn wait_to_end(mut self) {
        wait_until("the service ends", || {
            self.0.try_wait().expect("it is ours").is_some()
        });
        assert!(self.0.wait().expect("it is ours").success());
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn what_is_due_runs_by_itself_and_its_owner_is_told() {
    let place = Place::new(Mock::start(vec![
        says("Good morning."),
        says("You are welcome."),
    ]));
    place.hello();
    let asked = services(&place.work.home);
    assert!(!asked.is_empty(), "the service is installed");
    let service = place.serve();
    place.much_later();

    wait_until("its owner is told", || {
        !notified(&place.work.home).is_empty()
    });
    let told = notified(&place.work.home);
    assert!(told[0].starts_with("hello: Greets: Finished"), "{told:?}");
    let log = place.work.log_of("Greet the owner.");
    assert!(kinds(&log).contains(&"run.ended"), "{:?}", kinds(&log));
    let shown = place.servo(&["automation", "show", "hello"]);
    assert!(shown.contains("$0.0"), "it cost something: {shown}");
    assert_eq!(place.log().len(), 1);
    // The times it missed are made up for once.
    assert_eq!(place.mock.received(), 1);

    // The next start says so, once.
    let mut terminal = Terminal::start(&place.command(&[]));
    terminal.wait_for("1 automation ran since last time. See it with /automation");
    terminal.enter("thanks");
    terminal.wait_for("You are welcome.");
    assert!(!terminal.text().contains("since last time"));
    terminal.kill();
    let terminal = Terminal::start(&place.command(&[]));
    terminal.wait_for("mock/scenario");
    assert!(!terminal.text().contains("since last time"));
    terminal.kill();

    let doctor = place.command(&["doctor"]).output().expect("it runs");
    let doctor = String::from_utf8_lossy(&doctor.stdout).into_owned();
    assert!(doctor.contains("automations  PASS"), "{doctor}");

    // With the last one off there is nothing left to serve.
    let off = place.servo(&["automation", "disable", "hello"]);
    assert!(off.contains("hello is off."), "{off}");
    place.is_not_installed();
    service.wait_to_end();
}

#[test]
fn a_run_shows_its_owner_a_notification_and_another_session_cannot() {
    let place = Place::new(Mock::start(vec![
        runs("notify 'The build is red.'"),
        says("Told."),
        runs("notify hello"),
        says("There is none."),
    ]));
    place.hello();
    let id = place.servo(&["automation", "run", "hello"]);
    place.servo(&["session", "wait", id.trim()]);
    let told = notified(&place.work.home);
    let wanted = "Automation hello: The build is red.";
    assert!(told.iter().any(|told| told == wanted), "{told:?}");

    place.servo(&["run", "say hello"]);
    let requests = place.mock.requests();
    let listed = "Show the owner a notification.";
    assert!(requests[0].to_string().contains(listed));
    assert!(!requests[2].to_string().contains(listed));
    let answer = messages(&requests[3]).last().expect("a message");
    assert!(text(answer).contains("not found"), "{}", text(answer));
}

#[test]
fn its_owner_starts_one_when_they_like() {
    let place = Place::new(Mock::start(vec![says("First."), says("Second.")]));
    place.hello();
    for (count, answer) in ["First.", "Second."].into_iter().enumerate() {
        let id = place.servo(&["automation", "run", "hello"]);
        let waited = place.servo(&["session", "wait", id.trim()]);
        assert!(waited.contains(answer), "{waited}");
        place.settle();
        assert_eq!(place.log().len(), count + 1);
    }
    let requests = place.mock.requests();
    let last = messages(&requests[1]).last().expect("a message");
    assert!(text(last).contains("First."), "it has the answer before it");
}

#[test]
fn what_a_check_finds_starts_a_run_and_what_a_run_did_does_not() {
    let place = Place::new(Mock::start(vec![
        says("Hi."),
        says("First."),
        says("Second."),
    ]));
    place.git(&["init", "-q", "-b", "main"]);
    place.git(&["commit", "-q", "--allow-empty", "-m", "Begin"]);
    fs::create_dir_all(place.file("")).expect("a folder");
    let on = "git: { branch: main } }, { session: { ends: true }";
    fs::write(place.file("hello.md"), place.text(on, "Look at it.")).expect("a file");
    let mut terminal = Terminal::start(&place.command(&["automation", "enable", "hello"]));
    terminal.wait_for("Turn hello on? [y/N]");
    terminal.press("y\r");
    terminal.wait_for("hello is on. It runs when main has new commits");
    terminal.wait_to_end();

    // What is there at first starts nothing.
    place.settle();
    assert!(place.log().is_empty());

    place.git(&["commit", "-q", "--allow-empty", "-m", "Fix the door"]);
    place.servo(&["run", "say hi"]);
    place.much_later_for_checks();
    // One works at a time, and the other waits in line.
    wait_until("both have run", || {
        place.settle();
        place.log().len() == 2
    });
    let log = place.log();
    assert!(log.iter().all(|line| line["by"] == "check"), "{log:?}");
    assert_eq!(log[0]["item"]["title"], "New commit on main: Fix the door");
    let requests = place.mock.requests();
    for (request, found) in [
        (1, "New commit on main: Fix the door"),
        (2, "A session ended"),
    ] {
        let said = messages(&requests[request]);
        let said: Vec<_> = said.iter().map(text).collect();
        assert!(said.iter().any(|said| said.contains(found)), "{said:?}");
        assert!(
            said.iter().any(|said| said.contains("Look at it.")),
            "{said:?}"
        );
    }

    // The sessions of the runs have ended too.
    place.much_later_for_checks();
    place.settle();
    assert_eq!(place.mock.received(), 3);
    assert_eq!(place.log().len(), 2);
}

/// A real script, from the first look at it to a run for what it found.
#[test]
fn a_script_is_tried_turned_on_and_starts_a_run() {
    const SCRIPT: &str = "#!/usr/bin/env python3\nprint(open('$PRICES').read())\n";
    let place = Place::new(Mock::start(vec![says("Buy it.")]));
    let prices = place.work.project.join("prices");
    let found = |ids: &[&str]| {
        let each = ids
            .iter()
            .map(|id| json!({"id": id, "title": format!("Price {id} fell")}));
        let lines: Vec<_> = each.map(|item| item.to_string()).collect();
        fs::write(&prices, lines.join("\n")).expect("written");
    };
    found(&["one"]);
    fs::create_dir_all(place.file("")).expect("a folder");
    let on = format!(
        "check: prices.py, every: 15m, reads: [\"{}\"]",
        prices.display()
    );
    fs::write(place.file("hello.md"), place.text(&on, "Look at it.")).expect("a file");
    let script = SCRIPT.replace("$PRICES", &prices.display().to_string());
    fs::write(place.file("prices.py"), script).expect("a script");

    // Nothing runs that nobody has seen.
    let test = place.command(&["automation", "test", "hello"]);
    let refused = place.command(&["automation", "test", "hello"]).output();
    let refused = refused.expect("it runs");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    let mut terminal = Terminal::start(&test);
    terminal.wait_for("Run the script once? [y/N]");
    assert!(terminal.text().contains("prices.py"), "{}", terminal.text());
    terminal.press("y\r");
    terminal.wait_for("Price one fell");
    terminal.wait_to_end();

    let mut terminal = Terminal::start(&place.command(&["automation", "enable", "hello"]));
    terminal.wait_for("Turn hello on? [y/N]");
    terminal.press("y\r");
    terminal.wait_for("hello is on. It runs when prices.py finds something new.");
    terminal.wait_to_end();
    let checked = || place.servo(&["automation", "show", "hello"]);
    wait_until("the first check", || {
        place.settle();
        checked().contains("found 1. The first check starts nothing")
    });
    assert!(place.log().is_empty());

    found(&["one", "two"]);
    for _ in 0..2 {
        let said = place.servo(&["automation", "test", "hello"]);
        assert!(said.contains("2 found, 1 new"), "{said}");
        assert!(said.contains("Price two fell"), "{said}");
    }
    place.much_later_for_checks();
    wait_until("it has run", || {
        place.settle();
        place.log().len() == 1
    });
    assert_eq!(place.log()[0]["item"]["id"], "two");
    let requests = place.mock.requests();
    let said = messages(&requests[0]);
    let said: Vec<_> = said.iter().map(text).collect();
    assert!(
        said.iter().any(|said| said.contains("Price two fell")),
        "{said:?}"
    );

    fs::remove_file(&prices).expect("removed");
    let failed = place.command(&["automation", "test", "hello"]).output();
    let failed = failed.expect("it runs");
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let said = String::from_utf8_lossy(&failed.stderr).into_owned();
    assert!(said.contains("prices.py failed with exit code 1"), "{said}");
    assert!(
        said.contains("FileNotFoundError") || said.contains("PermissionError"),
        "{said}"
    );

    place.servo(&["automation", "rm", "hello", "--yes"]);
    assert!(!place.file("prices.py").exists());
    assert!(!place.file("checks/hello").exists());
}

#[test]
fn past_a_limit_of_the_day_its_owner_is_asked() {
    let place = Place::new(Mock::start(vec![says("First."), says("Second.")]));
    place.hello_with("limits: { day_runs: 1 }\n");
    let id = place.servo(&["automation", "run", "hello"]);
    place.servo(&["session", "wait", id.trim()]);
    place.settle();

    // Where nobody can be asked the limit holds.
    let refused = place.command(&["automation", "run", "hello"]).output();
    let refused = refused.expect("it runs");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(said.contains("can run once a day"), "{said}");

    let run = place.command(&["automation", "run", "hello"]);
    for (answer, started) in [("\r", 1), ("y\r", 2)] {
        let mut terminal = Terminal::start(&run);
        terminal.wait_for("Run hello anyway? [y/N]");
        terminal.press(answer);
        terminal.wait_to_end();
        wait_until("the model is asked", || place.mock.received() == started);
    }
}

#[test]
fn an_uninstall_takes_the_service_and_the_automations_with_it() {
    let place = Place::new(Mock::start(Vec::new()));
    place.hello();
    let dry = place.servo(&["uninstall", "--data", "--dry-run"]);
    assert!(
        dry.contains("the background service of your automations"),
        "{dry}"
    );
    place.servo(&["uninstall", "--data", "--yes"]);
    place.is_not_installed();
    assert!(!place.file("").exists());
}

#[test]
fn a_proposal_shows_all_of_it_and_its_owner_turns_it_on() {
    const TASK: &str = "remind me to stretch";
    let place = Place::new(Mock::start(Vec::new()));
    let file = place.text("every: 2h", "Tell me to stretch.");
    let command = format!(
        "cat > \"$TMPDIR/stretch.md\" <<'EOF'\n{file}EOF\nautomation propose \"$TMPDIR/stretch.md\""
    );
    let mock = Mock::start(vec![to(TASK, runs(&command)), to(TASK, says("It is on."))]);
    let place = Place {
        mock,
        work: place.work,
    };
    let mut config: Value =
        serde_json::from_slice(&fs::read(place.work.home.join("config.json")).expect("a config"))
            .expect("JSON");
    config["providers"]["mock"]["base_url"] = json!(place.mock.base_url());
    place.work.configure(&config);

    let mut terminal = Terminal::start(&place.command(&[]));
    terminal.wait_for("mock/scenario");
    terminal.enter(TASK);
    terminal.wait_for("Save and turn on");
    assert!(
        terminal.text().contains("Tell me to stretch."),
        "{}",
        terminal.text()
    );
    assert!(!place.file("stretch.md").exists(), "nobody said yes");
    // It takes a yes only once its end was on screen, and No is selected until then.
    wait_until("the end of the page", || {
        terminal.press(" ");
        std::thread::sleep(Duration::from_millis(50));
        !terminal.text().contains("Read to the end first")
    });
    terminal.press("\x1b[D\x1b[D");
    // What is pressed in its first moment is not taken as an answer.
    wait_until("it is taken", || {
        terminal.press("\r");
        std::thread::sleep(Duration::from_millis(100));
        place.file("stretch.md").exists()
    });
    terminal.wait_for("It is on.");
    assert_eq!(
        fs::read_to_string(place.file("stretch.md")).expect("saved"),
        file
    );
    assert!(!services(&place.work.home).is_empty());
    let all = place.servo(&["automation", "ls"]);
    assert!(all.contains("stretch"), "{all}");
}

/// The owner answers a question in the terminal, and needs no command for it.
#[test]
fn the_model_asks_its_owner_to_turn_on_one_that_is_saved() {
    const TASK: &str = "turn on the stretch reminder";
    let mock = Mock::start(vec![
        to(TASK, runs("automation enable stretch")),
        to(TASK, says("The reminder is on.")),
    ]);
    let place = Place::new(mock);
    let file = place.text("every: 2h", "Tell me to stretch.");
    fs::create_dir_all(place.file("")).expect("a folder");
    fs::write(place.file("stretch.md"), file).expect("a file");
    let state = || place.servo(&["automation", "ls"]);
    assert!(state().contains("off"), "{}", state());

    let mut terminal = Terminal::start(&place.command(&[]));
    terminal.wait_for("mock/scenario");
    terminal.enter(TASK);
    terminal.wait_for("Turn on automation");
    wait_until("the end of the page", || {
        terminal.press(" ");
        std::thread::sleep(Duration::from_millis(50));
        !terminal.text().contains("Read to the end first")
    });
    assert!(state().contains("off"), "nobody said yes: {}", state());
    terminal.press("\x1b[D");
    // What is pressed in its first moment is not taken as an answer.
    wait_until("it is on", || {
        terminal.press("\r");
        std::thread::sleep(Duration::from_millis(100));
        !state().contains("off")
    });
    terminal.wait_for("The reminder is on.");
    assert!(!services(&place.work.home).is_empty());
}

#[test]
fn without_the_plugin_the_model_has_no_such_command() {
    let mock = Mock::start(vec![runs("automation ls"), says("There is none.")]);
    let place = Place::with(mock, json!({"automations": {"disabled": true}}));
    place.servo(&["run", "look at my automations"]);
    let requests = place.mock.requests();
    assert!(!requests[0].to_string().contains("automation propose"));
    let answer = messages(&requests[1]).last().expect("a message");
    assert!(text(answer).contains("not found"), "{}", text(answer));
    let output = place.command(&["automation", "ls"]).output();
    let output = output.expect("it runs");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
