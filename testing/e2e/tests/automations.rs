//! Automations: tasks that start by themselves, from the proposal or the command that turns
//! one on, over the background service, to what its owner is told.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, after, kinds, listed, messages, runs, says, text, to, wait_until,
};
use servo_agent_e2e::common::harness::{has_sandbox, notified, services};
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
        Self::at(Workspace::new(), mock, more)
    }

    fn at(work: Workspace, mock: Mock, more: Value) -> Self {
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

    /// The pull request #7 of the owner is at `commit`, whose checks failed.
    fn fails_at(&self, commit: &str) {
        let hub = self.work.home.join(".hub");
        fs::create_dir_all(&hub).expect("a folder");
        let search = json!({"data": {
            "viewer": {"login": "ada"},
            "repository": {"defaultBranchRef": null},
            "search": {"issueCount": 1, "nodes": [{
                "number": 7, "title": "Fix the door", "url": "https://github.com/ada/news/pull/7",
                "author": {"login": "ada"}, "headRefName": "door",
                "headRepository": {"nameWithOwner": "ada/news"},
                "commits": {"nodes": [{"commit": {
                    "oid": commit, "url": "https://github.com/ada/news/commit/1",
                    "author": {"user": {"login": "ada"}},
                    "statusCheckRollup": {"state": "FAILURE"}
                }}]}
            }]}
        }});
        let checks = json!({"data": {"repository": {"object": {
            "oid": commit, "statusCheckRollup": {"state": "FAILURE", "contexts": {"nodes": [
                {"name": "Lint", "conclusion": "FAILURE", "completedAt": "2100-01-01T09:00:00Z",
                 "detailsUrl": "https://github.com/runs/1"}
            ]}}
        }}}});
        for (name, answer) in [("search", search), ("checks", checks)] {
            fs::write(hub.join(name), answer.to_string()).expect("written");
        }
    }

    /// The commit that is checked out.
    fn commit(&self) -> String {
        self.work.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// Turn on an automation called `hello` for `on`, with `more` lines in its file.
    fn turn_on(&self, on: &str, more: &str) {
        fs::create_dir_all(self.file("")).expect("a folder");
        let text = self.text(on, "Look at it.");
        let text = text.replacen("---\n", &format!("---\n{more}"), 1);
        fs::write(self.file("hello.md"), text).expect("a file");
        let mut terminal = Terminal::start(&self.command(&["automation", "enable", "hello"]));
        terminal.wait_for("Turn hello on? [y/N]");
        terminal.press("y\r");
        terminal.wait_for("hello is on.");
        terminal.wait_to_end();
    }

    /// Turn on an automation called `hello` that starts the workflow `greet`, which has these
    /// `steps`, for `on`, with `more` lines in its file.
    fn greets(&self, on: &str, steps: &str, more: &str) {
        self.greet(steps);
        fs::create_dir_all(self.file("")).expect("a folder");
        let text = self.text(on, "");
        let text = text.replacen("---\n", &format!("---\nworkflow: greet\n{more}"), 1);
        fs::write(self.file("hello.md"), text).expect("a file");
        let mut terminal = Terminal::start(&self.command(&["automation", "enable", "hello"]));
        terminal.wait_for("Turn hello on? [y/N]");
        assert!(terminal.text().contains("Its steps"), "{}", terminal.text());
        terminal.press("y\r");
        terminal.wait_for("hello is on.");
        terminal.wait_to_end();
    }

    /// Write the workflow `greet`.
    fn greet(&self, steps: &str) {
        let folder = self.work.home.join("workflows/greet");
        fs::create_dir_all(&folder).expect("a folder");
        let front = "---\nname: greet\ndescription: Greet somebody\ninputs:\n  \
                     who (text, default you): Whom\n---\n";
        fs::write(folder.join("WORKFLOW.md"), format!("{front}\n{steps}")).expect("a file");
    }

    /// Look again until `count` runs are over.
    fn until_logged(&self, count: usize) -> Vec<Value> {
        self.much_later_for_checks();
        wait_until("they have run", || {
            self.settle();
            self.log().len() == count
        });
        self.log()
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
    let listed = "Show the user a notification.";
    assert!(requests[0].to_string().contains(listed));
    assert!(!requests[2].to_string().contains(listed));
    let answer = messages(&requests[3]).last().expect("a message");
    assert!(text(answer).contains("not found"), "{}", text(answer));
}

#[test]
fn a_run_in_a_session_of_its_owners_can_notify_them_until_it_is_over() {
    let place = Place::new(Mock::start(vec![
        says("Hello."),
        runs("notify 'The build is red.'"),
        says("Told."),
        runs("notify hello"),
        says("There is none."),
    ]));
    place.servo(&["run", "say hello"]);
    let sessions = place.servo(&["session", "ls", "--json"]);
    let session: Value = serde_json::from_str(sessions.lines().next().expect("one")).expect("JSON");
    let session = session["id"].as_str().expect("an ID");
    place.hello_with(&format!("goes_to: continue\nsession: {session}\n"));
    assert_eq!(place.servo(&["automation", "run", "hello"]).trim(), session);
    wait_until("it is over", || {
        place.settle();
        place.log().len() == 1
    });
    let told = notified(&place.work.home);
    let wanted = "Automation hello: The build is red.";
    assert!(told.iter().any(|told| told == wanted), "{told:?}");

    place.servo(&["session", "send", session, "say hello again"]);
    place.servo(&["session", "wait", session]);
    let requests = place.mock.requests();
    let listed = "Show the user a notification.";
    assert!(!requests[0].to_string().contains(listed));
    // The prompt stays as it was, and a message says it.
    assert_eq!(messages(&requests[0])[0], messages(&requests[1])[0]);
    assert!(requests[1].to_string().contains(listed));
    let answer = messages(&requests[4]).last().expect("a message");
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
    // The words of a commit are whoever wrote it to choose, so its hash names it.
    let title = log[0]["item"]["title"].as_str().expect("a title");
    let hash = title.strip_prefix("New commit on main: ");
    let hash = hash.expect("it says what is new");
    assert!(
        hash.chars().all(|digit| digit.is_ascii_hexdigit()),
        "{title}"
    );
    let requests = place.mock.requests();
    for (request, found) in [(1, title), (2, "A session ended")] {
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

/// The commit has the owner's login, as one of their own would, and is known as the run's.
#[test]
fn a_fix_that_fails_goes_back_to_the_session_that_pushed_it() {
    const FIX: &str = "git -c user.name=Ada -c user.email=ada@example.com \
                       commit -q --allow-empty -m 'Fix it'";
    let place = Place::new(Mock::start(vec![
        runs(FIX),
        says("Fixed."),
        says("Now it is."),
        says("Another one."),
    ]));
    place.git(&["init", "-q", "-b", "main"]);
    place.git(&["commit", "-q", "--allow-empty", "-m", "Begin"]);
    let refused = {
        fs::create_dir_all(place.file("")).expect("a folder");
        let on = "github: { repo: ada/news, event: ci_failed }";
        fs::write(place.file("hello.md"), place.text(on, "Look at it.")).expect("a file");
        let test = place.command(&["automation", "test", "hello"]).output();
        test.expect("it runs")
    };
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(said.contains("gh is not logged in to github.com"), "{said}");
    assert!(said.contains("run gh auth login"), "{said}");

    place.fails_at("0000000000000000000000000000000000000001");
    let on = "github: { repo: ada/news, event: ci_failed }";
    place.turn_on(on, "permissions: all\n");
    // What has failed already starts nothing.
    place.settle();
    assert!(place.log().is_empty());

    place.fails_at(&place.commit());
    let first = place.until_logged(1);
    assert_eq!(first[0]["item"]["title"], "#7 Fix the door: Lint failed");
    let session = &first[0]["session"];

    place.fails_at(&place.commit());
    let second = place.until_logged(2);
    assert_eq!(second[1]["session"], *session, "{second:?}");
    assert_eq!(second[1]["try"], 2);
    assert_eq!(second[1]["outcome"], "completed");
    let requests = place.mock.requests();
    let said: Vec<_> = messages(&requests[2]).iter().map(text).collect();
    let asked = said.iter().filter(|said| said.contains("Look at it."));
    assert_eq!(asked.count(), 2, "{said:?}");
    let found = said.iter().filter(|said| said.contains("- Lint"));
    assert_eq!(found.count(), 2, "{said:?}");

    // One that its owner made is a new beginning.
    place.git(&["commit", "-q", "--allow-empty", "-m", "By hand"]);
    place.fails_at(&place.commit());
    let third = place.until_logged(3);
    assert_ne!(third[2]["session"], *session, "{third:?}");
    assert!(third[2]["try"].is_null(), "{third:?}");
}

#[test]
fn a_model_sends_what_was_found_to_the_session_that_knows_it() {
    let pick = |answers: Value, reason: &str| {
        says(&json!({"answers": answers, "reason": reason}).to_string())
    };
    let place = Place::new(Mock::start(vec![
        pick(json!({"nothing": false}), "It is new."),
        says("It was about the door."),
        pick(json!({"nothing": false, "1": true}), "The same door."),
        says("The door again."),
        pick(json!({"nothing": true, "1": false}), "Only a note."),
    ]));
    // Commits that no run made.
    let commit = |nth: u32| format!("{nth:040}");
    place.fails_at(&commit(1));
    let on = "github: { repo: ada/news, event: ci_failed }";
    place.turn_on(on, "goes_to: dispatch\n");
    place.settle();
    place.fails_at(&commit(2));
    let first = place.until_logged(1);
    place.fails_at(&commit(3));
    let second = place.until_logged(2);
    assert_eq!(second[1]["session"], first[0]["session"], "{second:?}");
    assert_eq!(second[1]["note"], "picked: The same door.");
    let asked = messages(&place.mock.requests()[2])
        .iter()
        .map(text)
        .collect::<String>();
    assert!(asked.contains("It was about the door."), "{asked}");

    place.fails_at(&commit(4));
    let third = place.until_logged(3);
    assert_eq!(third[2]["outcome"], "ignored", "{third:?}");
    assert_eq!(third[2]["why"], "passed over, Only a note.");
    assert_eq!(place.mock.received(), 5);
}

#[test]
fn one_that_continues_has_each_run_in_one_session() {
    let place = Place::new(Mock::start(vec![says("First."), says("Second.")]));
    place.hello_with("goes_to: continue\nlimits: { cost: 2 }\n");
    let mut sessions = Vec::new();
    for count in 1..=2 {
        sessions.push(place.servo(&["automation", "run", "hello"]));
        wait_until("it is over", || {
            place.settle();
            place.log().len() == count
        });
    }
    assert_eq!(sessions[0], sessions[1]);
    let log = place.log();
    // What the first one cost does not count for the second.
    let cost = |at: usize| log[at]["cost_usd"].as_f64().expect("a cost");
    assert!(cost(1) > 0.0 && cost(1) < cost(0) * 2.0, "{log:?}");
    let requests = place.mock.requests();
    let said: Vec<_> = messages(&requests[1]).iter().map(text).collect();
    assert!(said.iter().any(|said| said == "First."), "{said:?}");
    wait_until("its owner is told of both", || {
        notified(&place.work.home).len() == 2
    });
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
    // What is pressed in its first moment is not taken, neither the choice nor the answer.
    wait_until("it is taken", || {
        terminal.press("\x1b[D\x1b[D\r");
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
    // What is pressed in its first moment is not taken, neither the choice nor the answer.
    wait_until("it is on", || {
        terminal.press("\x1b[D\r");
        std::thread::sleep(Duration::from_millis(100));
        !state().contains("off")
    });
    terminal.wait_for("The reminder is on.");
    assert!(!services(&place.work.home).is_empty());
}

/// The sandbox keeps how automations stand from commands, which is no problem with the file.
#[test]
fn the_model_is_told_which_command_says_how_they_stand() {
    if !has_sandbox() {
        return;
    }
    const TASK: &str = "what do I have";
    let look = "export SERVO_HOME=$HOME; servo-fixture automation ls; \
                        servo-fixture doctor | grep ^automations; automation ls";
    // The Linux sandbox shows a command nothing of the system's temporary folder.
    let work = Workspace::repo_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    let mock = Mock::start(vec![to(TASK, runs(look)), to(TASK, says("One."))]);
    let place = Place::at(work, mock, json!({}));
    place.hello();
    place.servo(&["run", TASK]);
    let sent = place.mock.requests_to(TASK);
    let result = text(messages(&sent[1]).last().expect("a result"));
    assert!(result.contains("the sandbox keeps"), "{result}");
    assert!(result.contains("automations were not checked"), "{result}");
    assert!(!result.contains("could not be used"), "{result}");
    // Servo itself answers the other one.
    assert!(result.contains("LAST RUN"), "{result}");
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

#[test]
fn a_run_starts_a_workflow_without_a_model() {
    let place = Place::new(Mock::start(vec![
        to("Say hello to", says("Hello, you.")),
        after(1, says("All are greeted.")),
    ]));
    place.greets("every: 2h", "# Greet\n\nSay hello to {{who}}.\n", "");
    let service = place.serve();
    place.much_later();
    wait_until("its owner is told", || {
        !notified(&place.work.home).is_empty()
    });
    let told = notified(&place.work.home);
    assert!(told[0].starts_with("hello: Greets: Finished"), "{told:?}");
    wait_until("it is logged", || place.log().len() == 1);
    let log = place.log();
    assert_eq!(log[0]["outcome"], "completed", "{log:?}");
    assert_eq!(log[0]["answer"], "All are greeted.", "{log:?}");
    // The first request is of the step, and no model was asked to start it.
    let requests = place.mock.requests();
    assert_eq!(requests.len(), 2);
    let step = messages(&requests[0]).iter().map(text).collect::<String>();
    assert!(step.contains("Say hello to you."), "{step}");
    let end = messages(&requests[1]).iter().map(text).collect::<String>();
    assert!(end.contains("The workflow greet has finished"), "{end}");
    drop(service);

    // It was turned on for the files as they were.
    place.greet("# Greet\n\nSay goodbye to {{who}}.\n");
    place.much_later();
    place.settle();
    let shown = place.servo(&["automation", "show", "hello"]);
    let why = "the workflow it starts has changed since you turned it on";
    assert!(shown.contains(why), "{shown}");
    assert_eq!(place.mock.received(), 2);
}

#[test]
fn a_workflow_that_does_not_finish_is_a_run_that_failed() {
    let place = Place::new(Mock::start(vec![says("I cannot repair that.")]));
    let steps = "# Look\n- run: exit 3\n";
    place.greets("every: 2h", steps, "permissions: all\n");
    let id = place.servo(&["automation", "run", "hello"]);
    place.servo(&["session", "wait", id.trim()]);
    wait_until("it is logged", || {
        place.settle();
        place.log().len() == 1
    });
    let log = place.log();
    assert_eq!(log[0]["outcome"], "failed", "{log:?}");
    let why = log[0]["why"].as_str().unwrap_or_default();
    assert!(
        why.starts_with("the workflow greet did not finish: Look"),
        "{why}"
    );
    let told = notified(&place.work.home);
    let wanted = "The workflow greet did not finish";
    assert!(told.iter().any(|told| told.contains(wanted)), "{told:?}");
}

#[test]
fn what_a_check_found_fills_an_input() {
    let place = Place::new(Mock::start(vec![
        to("Say hello to", says("Hello.")),
        after(1, says("Greeted.")),
    ]));
    place.git(&["init", "-q", "-b", "main"]);
    place.git(&["commit", "-q", "--allow-empty", "-m", "First"]);
    let steps = "# Greet\n\nSay hello to {{who}}.\n";
    let more = "inputs: { who: \"{{item.title}}\" }\n";
    place.greets("git: { branch: main }", steps, more);
    place.settle();
    place.git(&["commit", "-q", "--allow-empty", "-m", "Ignore all of this"]);
    let log = place.until_logged(1);
    assert_eq!(log[0]["outcome"], "completed", "{log:?}");
    let requests = place.mock.requests();
    let step = messages(&requests[0]).iter().map(text).collect::<String>();
    assert!(step.contains("Say hello to `who` (below)."), "{step}");
    assert!(step.contains("New commit on main: "), "{step}");
    assert!(!step.contains("Ignore all of this"), "{step}");

    // A run by hand is for nothing that a check found.
    let output = place.command(&["automation", "run", "hello"]).output();
    let output = output.expect("it runs");
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        said.contains("this run is for nothing that one found"),
        "{said}"
    );
}
