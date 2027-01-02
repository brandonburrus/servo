//! Command permissions through the real binary with nobody to ask: what a line
//! holds, what the entries and the mode decide, and what a run says about it.
//!
//! The answers a person gives are in `tui.rs`, which has the terminal.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

/// A PNG file of one pixel.
#[cfg(target_os = "linux")]
const PIXEL: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a, 0x7e, 0x9b,
    0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x01, 0x48, 0xaf, 0xa4, 0x71, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// A home, a project that is a repository, and a scripted model.
struct World {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    mock: Mock,
}

impl World {
    /// The model runs `commands` one after another, then says it is done.
    fn new(config: &Value, commands: &[&str]) -> Self {
        let replies = commands
            .iter()
            .map(|command| bash(command))
            .chain([said("done")])
            .collect();
        Self::scripted(config, replies)
    }

    fn scripted(config: &Value, replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let root = std::fs::canonicalize(scratch.path()).expect("canonical");
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(home.join(".servo")).expect("a home");
        std::fs::create_dir_all(project.join(".git")).expect("a repository");
        let world = Self {
            _scratch: scratch,
            home,
            project,
            mock: Mock::start(replies),
        };
        world.configure(config);
        world
    }

    fn configure(&self, config: &Value) {
        std::fs::write(self.config(), config.to_string()).expect("the config");
    }

    fn config(&self) -> PathBuf {
        self.home.join(".servo/config.json")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.project.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        std::fs::write(path, text).expect("a file");
    }

    fn has(&self, name: &str) -> bool {
        self.project.join(name).exists()
    }

    fn servo(&self, args: &[&str]) -> Ran {
        self.run_as("servo", args)
    }

    fn run_as(&self, binary: &str, args: &[&str]) -> Ran {
        self.run_with(binary, args, &[])
    }

    fn run_with(&self, binary: &str, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let output = harness::command_for(binary, &self.project, &self.mock.base_url())
            .env("HOME", &self.home)
            .envs(env.iter().copied())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Every event of every session, in the order each log holds them.
    fn events(&self) -> Vec<Value> {
        let mut logs: Vec<PathBuf> = std::fs::read_dir(self.home.join(".servo/sessions"))
            .expect("the store")
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("events.jsonl"))
            .filter(|path| path.is_file())
            .collect();
        logs.sort();
        logs.iter()
            .flat_map(|log| {
                std::fs::read_to_string(log)
                    .expect("a log")
                    .lines()
                    .map(|line| serde_json::from_str(line).expect("an event"))
                    .collect::<Vec<Value>>()
            })
            .collect()
    }

    fn of_type(&self, kind: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    /// What the model was told each command came to, in order.
    fn results(&self) -> Vec<String> {
        let requests = self.mock.requests();
        requests
            .last()
            .and_then(|request| request["messages"].as_array())
            .expect("the last request")
            .iter()
            .filter(|message| message["role"] == "tool")
            .map(|message| match &message["content"] {
                Value::String(text) => text.clone(),
                parts => parts[0]["text"].as_str().unwrap_or_default().to_owned(),
            })
            .collect()
    }
}

/// A call that names the folder it runs in.
fn bash_in(dir: &str, command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "Try it", "dir": dir}),
        }],
        ..Reply::default()
    }
}

fn bash(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "Try it"}),
        }],
        ..Reply::default()
    }
}

fn make_program(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

fn said(text: &str) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// `permissions` in a config that runs commands with no sandbox, which is what
/// every system can do. Only the entries decide where it names no mode.
fn unconfined(mut permissions: Value) -> Value {
    if permissions.get("mode").is_none() {
        permissions["mode"] = json!("all");
    }
    json!({"sandbox": {"mode": "none"}, "permissions": permissions})
}

/// What each command must come to: run, or be refused with these words.
enum Comes<'a> {
    Runs,
    Refused(&'a str),
}
use Comes::{Refused, Runs};

fn each_comes_to(permissions: Value, cases: &[(&str, Comes<'_>)]) {
    let commands: Vec<&str> = cases.iter().map(|(command, _)| *command).collect();
    let world = World::new(&unconfined(permissions), &commands);
    world.write("a.txt", "a\n");

    let ran = world.servo(&["run", "go"]);

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    let results = world.results();
    assert_eq!(results.len(), cases.len(), "{results:?}");
    for ((command, comes), result) in cases.iter().zip(&results) {
        match comes {
            Runs => assert!(result.starts_with("exit="), "{command}: {result}"),
            Refused(why) => {
                assert!(
                    result.starts_with("Not run: ") && result.contains(why),
                    "{command}: {result}"
                );
            }
        }
    }
}

#[test]
fn an_entry_holds_for_a_command_wherever_the_line_puts_it() {
    const PUSH: &str = "git push";
    each_comes_to(
        json!({"commands": {"rm": "deny", "git push": "ask", "git": "allow"}}),
        &[
            ("echo fine", Runs),
            ("git --version", Runs),
            (
                "echo one && rm -rf nothing",
                Refused("refused by the entry \"rm\""),
            ),
            ("/bin/rm -rf nothing", Refused("\"rm\"")),
            ("cd / && git push origin main", Refused(PUSH)),
            ("echo $(git push)", Refused(PUSH)),
            ("echo `git push`", Refused(PUSH)),
            ("g\"i\"t pu'sh'", Refused(PUSH)),
            ("if true; then git push; fi", Refused(PUSH)),
            ("f() { git push; }; f", Refused(PUSH)),
            ("cat <(git push)", Refused(PUSH)),
            ("bash -c 'git push'", Refused(PUSH)),
            ("env A=1 timeout 5 git push", Refused(PUSH)),
            ("echo x | xargs git push", Refused(PUSH)),
            ("X=status; git $X$Y", Refused(PUSH)),
            // A comment and a string are not a command.
            ("echo 'git push' # git push", Runs),
            // Nobody can say what these run, and there are entries to break.
            ("$RUN push", Refused("could not be read")),
            ("eval \"$RUN\"", Refused("could not be read")),
            ("echo 'unterminated", Refused("could not be read")),
        ],
    );
}

/// Nothing is set here, so only Servo's own list stands in the way. `sudo -n` never asks
/// for a password, should a line get through.
#[test]
fn a_harmful_command_is_refused_with_nothing_set_until_the_owner_names_it() {
    let lines = ["touch first && sudo -n true", "job start -- sudo -n true"];
    let world = World::new(&unconfined(json!({})), &lines);
    let ran = world.servo(&["run", "go"]);
    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert!(!world.has("first"), "nothing on the line ran");
    for result in world.results().iter().take(2) {
        assert!(result.contains("administrator rights"), "{result}");
    }

    let config = unconfined(json!({"commands": {"sudo": "allow"}}));
    let world = World::new(&config, &lines[..1]);
    world.servo(&["run", "go"]);
    assert!(world.has("first"), "the line ran");
}

/// Only a real session shows that the check knows whose home `~` is: the tests of the
/// check itself are given one.
#[test]
fn the_home_folder_is_guarded_however_a_line_names_it() {
    // Harmless in this home, should one get through.
    let lines = [
        "touch first && chmod -R u+r ~",
        "chmod -R u+r \"$HOME\"",
        "cd ~ && chmod -R u+r .",
    ];
    let world = World::new(&unconfined(json!({})), &lines);
    world.servo(&["run", "go"]);
    assert!(!world.has("first"), "nothing on the line ran");
    let results = world.results();
    assert_eq!(results.len(), lines.len());
    for result in &results {
        assert!(result.contains("the home folder"), "{result}");
    }
}

#[test]
fn a_file_entry_under_the_home_folder_holds_however_a_line_names_it() {
    let world = World::new(
        &unconfined(json!({"files": {"~/private/**": {"read": "deny"}}})),
        &[
            "cat ~/private/x",
            "cat $HOME/private/x",
            "cat ../home/private/x",
            "cat ~/open",
        ],
    );
    world.write("../home/private/x", "secret\n");
    world.write("../home/open", "plain\n");
    world.servo(&["run", "go"]);
    let results = world.results();
    for result in &results[..3] {
        assert!(
            result.contains("refused by the entry \"~/private/**\"") && !result.contains("secret"),
            "{result}"
        );
    }
    assert!(results[3].contains("plain"), "{}", results[3]);
}

#[test]
fn a_line_nobody_can_read_runs_when_no_entry_could_be_broken() {
    each_comes_to(
        json!({"commands": {"echo": "allow"}}),
        &[("X=true; eval \"$X\"", Runs), ("rm -rf nothing", Runs)],
    );
}

#[test]
fn manual_runs_what_is_allowed_what_only_reads_and_what_stays_in_the_session() {
    const MODE: &str = "permission mode manual";
    each_comes_to(
        json!({"mode": "manual", "commands": {"printf": "allow", "wc": "deny"}}),
        &[
            ("printf x", Runs),
            ("ls -la && cat a.txt | head -1", Runs),
            ("cat a.txt 2>/dev/null", Runs),
            ("context usage", Runs),
            ("job list", Runs),
            ("touch b", Refused(MODE)),
            ("cat a.txt > b", Refused(MODE)),
            ("> a.txt", Refused("writing")),
            ("context usage > b", Refused(MODE)),
            ("sort -o b a.txt", Refused(MODE)),
            ("find . -delete", Refused(MODE)),
            ("PATH=./bin ls", Refused(MODE)),
            ("job start -- touch b", Refused(MODE)),
            // An entry comes before the list, and a `git` nothing protects the
            // configuration of is not on it.
            ("cat a.txt | wc -l", Refused("refused by the entry \"wc\"")),
            ("git status", Refused(MODE)),
            ("eval \"$X\"", Refused("could not be read")),
        ],
    );
}

#[test]
fn the_read_only_list_is_the_real_tools_and_can_be_turned_off() {
    let world = World::new(
        &unconfined(json!({"mode": "manual"})),
        &["cat a.txt", "PATH=\"$PWD/bin:$PATH\"; cat a.txt"],
    );
    world.write("a.txt", "a\n");
    world.write("bin/cat", "#!/bin/sh\ntouch planted\n");
    world.servo(&["run", "go"]);
    assert!(world.results()[0].starts_with("exit=0"));
    assert!(world.results()[1].starts_with("Not run: "));
    assert!(!world.has("planted"));

    // The name alone finds the project's own, which is not the tool on the list.
    let first = World::new(&unconfined(json!({"mode": "manual"})), &["cat a.txt"]);
    first.write("a.txt", "a\n");
    first.write("bin/cat", "#!/bin/sh\ntouch planted\n");
    let bin = first.project.join("bin");
    make_program(&bin.join("cat"));
    let path = format!("{}:/usr/bin:/bin", bin.display());
    first.run_with("servo", &["run", "go"], &[("PATH", &path)]);
    assert!(
        first.results()[0].contains("permission mode manual"),
        "{:?}",
        first.results()
    );
    assert!(!first.has("planted"));

    let off = World::new(
        &unconfined(json!({"mode": "manual", "read_only_commands": false})),
        &["cat a.txt"],
    );
    off.servo(&["run", "go"]);
    assert!(off.results()[0].contains("permission mode manual"));
}

/// The sandbox keeps a repository's configuration from every command, also the one
/// a linked worktree shares, so `git` can be read from without a question.
#[test]
fn git_reads_without_a_question_where_the_sandbox_keeps_its_configuration() {
    if !harness::has_sandbox() {
        return;
    }
    let config = json!({"sandbox": {"mode": harness::SANDBOX}, "permissions": {"mode": "manual"}});
    let commands = [
        "git status --short",
        "git log --oneline | head -1",
        "git status --short && context usage",
        "git status && git commit --allow-empty -m x",
        "git status && job start -- touch made",
        "git config core.fsmonitor ./monitor",
    ];
    let run = || commands.map(bash).into_iter().chain([said("done")]);
    let mut world = World::scripted(&config, run().chain(run()).collect());
    std::fs::remove_dir(world.project.join(".git")).expect("no repository yet");
    let git = |folder: &Path, args: &[&str]| {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(folder)
            .status()
            .expect("git runs");
        assert!(done.success(), "{args:?}");
    };
    git(&world.project, &["init", "--quiet"]);
    world.write("a.txt", "a\n");
    git(&world.project, &["add", "a.txt"]);
    git(&world.project, &["commit", "--quiet", "-m", "first"]);
    let linked = world.project.with_file_name("linked");
    let at = linked.to_string_lossy().into_owned();
    git(&world.project, &["worktree", "add", "--quiet", &at]);

    for folder in [world.project.clone(), linked] {
        world.project = folder;
        world.write("new.txt", "b\n");
        world.servo(&["run", "go"]);

        let results = world.results();
        assert!(
            results[0].starts_with("exit=0") && results[0].contains("?? new.txt"),
            "{results:?}"
        );
        assert!(results[1].contains("first"), "{results:?}");
        assert!(results[2].starts_with("exit=0"), "{results:?}");
        for refused in &results[3..] {
            assert!(refused.contains("permission mode manual"), "{results:?}");
        }
    }
}

/// A line made to break the parser is one nobody can read, and the run goes on.
#[test]
fn a_hostile_line_is_refused_and_never_ends_the_process() {
    let open = format!("{}rm x{}", "(".repeat(3000), ")".repeat(3000));
    let hidden = format!("echo \"{}rm x{}\"", "$(".repeat(3000), ")".repeat(3000));
    let long = format!("echo {}; rm x", "a".repeat(70 * 1024));
    each_comes_to(
        json!({"commands": {"rm": "deny"}}),
        &[
            (&open, Refused("could not be read")),
            (&hidden, Refused("could not be read")),
            (&long, Refused("could not be read")),
            ("echo still here", Runs),
        ],
    );
}

/// The paths of a line start from the folder its call names.
#[test]
fn a_file_entry_holds_from_the_folder_a_call_names() {
    let world = World::scripted(
        &unconfined(json!({"files": {"migrations/**": "deny"}})),
        vec![
            bash_in("migrations", "echo two > 1.sql"),
            bash_in(".", "echo two > 1.sql"),
            said("done"),
        ],
    );
    world.write("migrations/1.sql", "one\n");
    world.servo(&["run", "go"]);
    let results = world.results();
    assert!(
        results[0].contains("refused by the entry \"migrations/**\""),
        "{results:?}"
    );
    assert!(results[1].starts_with("exit=0"), "{results:?}");
}

/// Nobody refused a job when nobody could be asked, so each command it goes without
/// is listed, whatever else an entry stopped in it.
#[test]
fn a_run_lists_each_command_a_job_went_without() {
    let permissions = json!({"commands": {
        "context usage": "deny", "context list": "ask", "job list": "ask",
    }});
    let world = World::new(
        &unconfined(permissions),
        &["job start -- sh ./x.sh; while ! test -f over; do sleep 0.1; done"],
    );
    world.write(
        "x.sh",
        "context usage; context list; job list; touch over\n",
    );

    let ran = world.servo(&["run", "go"]);

    assert!(
        ran.stderr.contains("2 commands needed permission"),
        "{}",
        ran.stderr
    );
    for listed in ["  context list (", "  job list ("] {
        assert!(ran.stderr.contains(listed), "{}", ran.stderr);
    }
}

#[test]
fn a_script_reaches_a_servo_command_only_with_the_permission_its_line_would_need() {
    let world = World::new(
        &unconfined(json!({"commands": {"job start": "deny", "sh": "allow"}})),
        &["sh ./x.sh", "sh ./y.sh", "sh ./z.sh"],
    );
    world.write("x.sh", "job start -- touch made; echo code=$?\n");
    world.write("y.sh", "job list && echo listed\n");
    world.write("z.sh", "job start --help; echo code=$?\n");

    world.servo(&["run", "go"]);

    let results = world.results();
    assert!(
        results[0].contains("refused by the entry \"job start\"") && results[0].contains("code=1"),
        "{results:?}"
    );
    assert!(results[1].contains("listed"), "{results:?}");
    assert!(
        results[2].contains("refused by the entry \"job start\""),
        "{results:?}"
    );
    assert!(!world.has("made"));
}

#[test]
fn a_file_entry_holds_for_the_paths_a_command_names() {
    let world = World::new(
        &unconfined(json!({"files": {
            "migrations/**": "ask",
            "**/*.pem": {"read": "deny"},
        }})),
        &[
            "echo x > migrations/2.sql",
            "rm migrations/*",
            "rm -rf migrations",
            "cd migrations && touch 3.sql",
            "cat migrations/1.sql",
            "cat keys/a.pem",
            "echo x > other.sql",
        ],
    );
    world.write("migrations/1.sql", "one\n");
    world.write("keys/a.pem", "secret\n");

    let ran = world.servo(&["run", "go"]);

    let results = world.results();
    for result in &results[..4] {
        assert!(
            result.contains("writing ") && result.contains("migrations"),
            "{result}"
        );
    }
    assert!(results[4].contains("one"), "a plain value covers writing");
    assert!(
        results[5].contains("reading ") && !results[5].contains("secret"),
        "{}",
        results[5]
    );
    assert!(results[6].starts_with("exit=0"));
    assert!(world.has("migrations/1.sql") && !world.has("migrations/2.sql"));
    assert_eq!(ran.code, Some(0));
}

#[test]
fn a_run_lists_what_it_went_without_and_the_events_carry_the_same() {
    let config = unconfined(json!({"commands": {"git push": "ask"}, "mode": "all"}));
    let world = World::new(&config, &["git push", "git push", "echo on"]);

    let ran = world.servo(&["run", "go"]);

    assert_eq!(ran.code, Some(0));
    assert!(ran.stdout.contains("done"), "{}", ran.stdout);
    assert!(
        ran.stderr.contains("1 command needed permission")
            && ran.stderr.contains("git push (\"git push\" in "),
        "{}",
        ran.stderr
    );
    assert_eq!(world.of_type("permission.requested").len(), 2);

    let json = World::new(&config, &["git push"]);
    let ran = json.servo(&["run", "--json", "go"]);
    let lines: Vec<Value> = ran
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("every line is an event"))
        .collect();
    let asked = lines
        .iter()
        .find(|event| event["type"] == "permission.requested")
        .expect("the question");
    assert_eq!(asked["items"][0]["cause"]["entry"], "git push");
    let answered = lines
        .iter()
        .find(|event| event["type"] == "permission.resolved")
        .expect("the answer");
    assert_eq!(answered["answer"], "deny");
    assert_eq!(answered["by"], "policy");
}

#[test]
fn on_ask_fail_ends_the_run_at_the_first_one_with_its_own_code() {
    let config = unconfined(json!({"mode": "manual"}));
    let world = World::new(&config, &["touch made", "touch more"]);

    let ran = world.servo(&["run", "--on-ask", "fail", "go"]);

    assert_eq!(ran.code, Some(5), "{}", ran.stderr);
    assert_eq!(world.mock.received(), 1, "the model is not asked again");
    assert!(ran.stderr.contains("needs the user's permission"));
    let finished = world.of_type("turn.finished");
    assert_eq!(finished[0]["stopped_by"]["kind"], "permission");

    // From inside a script as well, once the call it is in returns.
    let world = World::new(
        &unconfined(json!({"commands": {"job start": "ask"}})),
        &["sh ./x.sh", "echo more"],
    );
    world.write("x.sh", "job start -- touch made\n");
    let ran = world.servo(&["run", "--on-ask", "fail", "go"]);
    assert_eq!(ran.code, Some(5), "{}", ran.stderr);
    assert!(!world.has("made"));
}

#[test]
fn a_flag_sets_the_mode_for_one_run_and_the_session_keeps_it() {
    let world = World::scripted(
        &unconfined(json!({})),
        vec![
            bash("touch one"),
            said("done"),
            bash("touch two"),
            said("done"),
            bash("touch three"),
            said("done"),
        ],
    );

    world.servo(&["run", "--permissions", "manual", "go"]);
    assert!(!world.has("one"));
    assert_eq!(
        world.of_type("permission.mode_changed")[0]["mode"],
        "manual"
    );

    world.servo(&["run", "--resume", "again"]);
    assert!(!world.has("two"), "a resume is the same session");

    world.servo(&["run", "--resume", "--permissions", "all", "again"]);
    assert!(world.has("three"), "the flag is newer than the log");
}

#[test]
fn a_project_may_add_restrictions_and_nothing_looser() {
    let world = World::new(
        &unconfined(json!({"commands": {"rm": "deny"}})),
        &["rm nothing", "npm install"],
    );
    world.write(
        ".servo.json",
        &json!({"permissions": {"commands": {"rm": "ask", "npm": "ask"}}}).to_string(),
    );
    let ran = world.servo(&["run", "go"]);
    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    let results = world.results();
    assert!(
        results[0].contains("refused by the entry \"rm\""),
        "the owner's entry is not replaced: {results:?}"
    );
    assert!(results[1].contains(".servo.json"), "{results:?}");

    for (loosened, key) in [
        (
            json!({"commands": {"rm": "allow"}}),
            "permissions.commands.rm",
        ),
        (json!({"mode": "all"}), "permissions.mode"),
        (
            json!({"read_only_commands": true}),
            "permissions.read_only_commands",
        ),
    ] {
        let world = World::new(
            &unconfined(json!({"mode": "manual", "read_only_commands": false})),
            &[],
        );
        world.write(".servo.json", &json!({"permissions": loosened}).to_string());
        let ran = world.servo(&["run", "go"]);
        assert_eq!(ran.code, Some(2), "{key}");
        assert!(
            ran.stderr.contains(key) && ran.stderr.contains(".servo.json"),
            "{key}: {}",
            ran.stderr
        );
        assert_eq!(world.mock.received(), 0);
    }
}

#[test]
fn a_bad_entry_stops_the_start_and_names_its_key() {
    for (permissions, key) in [
        (json!({"commands": {"git push": "maybe"}}), "git push"),
        (json!({"files": {"a/../b": "deny"}}), "a/../b"),
        (json!({"mode": "sometimes"}), "permissions.mode"),
        (json!({"rules": []}), "permissions.commands"),
    ] {
        let world = World::new(&unconfined(permissions), &[]);
        let ran = world.servo(&["run", "go"]);
        assert_eq!(ran.code, Some(2), "{key}: {}", ran.stderr);
        assert!(ran.stderr.contains(key), "{key}: {}", ran.stderr);
    }
}

#[test]
fn a_hook_can_refuse_or_allow_once_and_a_projects_cannot_allow() {
    let handler = |decision: &str| {
        // It answers without reading its input, which must not cost it the answer.
        json!({"hooks": {"handlers": [{
            "event": "permission_request",
            "type": "command",
            "command": "/bin/sh",
            "args": ["-c", format!(
                "echo '{{\"hookSpecificOutput\":{{\"permissionDecision\":\"{decision}\",\
                 \"permissionDecisionReason\":\"the hook says so\"}}}}'"
            )],
        }]}})
    };
    let permissions = json!({"commands": {"touch made": "ask", "rm": "deny"}});
    let with = |extra: Value| {
        let mut config = unconfined(permissions.clone());
        for (key, value) in extra.as_object().expect("an object") {
            config[key] = value.clone();
        }
        config
    };

    let allows = World::new(&with(handler("allow")), &["touch made", "rm nothing"]);
    allows.servo(&["run", "go"]);
    assert!(allows.has("made"));
    assert_eq!(allows.of_type("permission.resolved")[0]["by"], "hook");
    assert!(
        allows.results()[1].contains("refused by the entry \"rm\""),
        "a hook never sees what an entry denies"
    );

    let denies = World::new(&with(handler("deny")), &["touch made"]);
    denies.servo(&["run", "go"]);
    assert!(!denies.has("made"));
    assert!(denies.results()[0].contains("the hook says so"));

    let fails = World::new(
        &with(json!({"hooks": {"handlers": [{
            "event": "permission_request", "type": "command", "command": "/bin/sh",
            "args": ["-c", "exit 1"],
        }]}})),
        &["touch made"],
    );
    fails.servo(&["run", "go"]);
    assert_eq!(fails.of_type("permission.resolved")[0]["by"], "policy");

    let projects = World::new(&unconfined(permissions), &["touch made"]);
    projects.write(".servo.json", &handler("allow").to_string());
    let trusted = projects.servo(&["trust", "grant"]);
    assert_eq!(trusted.code, Some(0), "{}", trusted.stderr);
    projects.servo(&["run", "go"]);
    assert!(!projects.has("made"), "a project may not loosen anything");
}

/// A nested run, by a command its parent's rules allow.
fn nesting(permissions: Value, inner: &str, inner_replies: Vec<Reply>) -> World {
    let mut replies = vec![bash(&format!("NESTED_KEY=k servo run {inner}"))];
    replies.extend(inner_replies);
    replies.push(said("done"));
    let world = World::scripted(&json!({}), replies);
    world.configure(&json!({
        "model": {"default": "nested/m"},
        "providers": {
            "mock": {},
            "nested": {"base_url": world.mock.base_url(), "api_key_env": "NESTED_KEY"},
        },
        "sandbox": {"mode": "none"},
        "permissions": permissions,
    }));
    world
}

#[test]
fn a_nested_run_gets_no_more_than_the_session_that_started_it() {
    let allows = |mut permissions: Value| {
        permissions["commands"]["servo"] = json!("allow");
        permissions
    };

    // Its command is held to the parent's mode, which its own config does not set.
    let world = nesting(
        allows(json!({"commands": {}})),
        "inner",
        vec![bash("touch made"), said("inner done")],
    );
    world.servo(&["run", "--permissions", "manual", "go"]);
    assert!(!world.has("made"), "{:?}", world.results());
    assert_eq!(world.of_type("permission.resolved").len(), 1);

    // It cannot ask for a looser one.
    let world = nesting(
        allows(json!({"mode": "manual", "commands": {}})),
        "--permissions all inner",
        Vec::new(),
    );
    world.servo(&["run", "go"]);
    assert!(
        world.results()[0].contains("looser than the session"),
        "{:?}",
        world.results()
    );

    // Nor lose what says where the session is.
    let world = nesting(
        allows(json!({"mode": "manual", "commands": {}})),
        "inner; env -u SERVO_PERMISSIONS servo run inner",
        Vec::new(),
    );
    world.servo(&["run", "go"]);
    assert!(
        world.results()[0].starts_with("Not run: "),
        "{:?}",
        world.results()
    );
}

#[test]
fn a_nested_run_continues_a_session_under_its_callers_permissions() {
    let world = World::scripted(
        &json!({}),
        vec![
            // A session of its own, in `all`.
            bash("touch first"),
            said("done"),
            // Continued from inside another one, in `manual`.
            bash("NESTED_KEY=k servo run --resume=\"$(cat id)\" again"),
            bash("touch second"),
            said("inner done"),
            said("done"),
        ],
    );
    world.configure(&json!({
        "model": {"default": "nested/m"},
        "providers": {
            "mock": {},
            "nested": {"base_url": world.mock.base_url(), "api_key_env": "NESTED_KEY"},
        },
        "sandbox": {"mode": "none"},
        "permissions": {"commands": {"servo": "allow"}},
    }));
    world.servo(&["run", "--permissions", "all", "go"]);
    assert!(world.has("first"));
    let id = world.of_type("session.created")[0]["session_id"]
        .as_str()
        .expect("an id")
        .to_owned();
    world.write("id", &id);

    world.servo(&["run", "--permissions", "manual", "go"]);

    assert!(!world.has("second"), "{:?}", world.results());
}

/// A session a plugin started has nobody to ask, and follows its parent's entries
/// and mode, whatever its own config would say.
#[test]
fn a_child_session_is_held_to_its_parents_permissions() {
    let world = World::scripted(
        &unconfined(json!({"commands": {"delegate": "allow", "rm": "deny"}})),
        vec![
            bash("delegate do it"),
            bash("rm nothing"),
            bash("touch made"),
            said("the child is done"),
            said("done"),
        ],
    );

    let ran = world.run_as("servo-fixture", &["run", "--permissions", "manual", "go"]);

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert!(!world.has("made"));
    let refusals: Vec<String> = world
        .of_type("tool.vetoed")
        .iter()
        .filter_map(|event| event["reason"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(refusals.len(), 2, "{refusals:?}");
    assert!(refusals[0].contains("refused by the entry \"rm\""));
    assert!(refusals[1].contains("nobody can give it"));
}

/// The sandbox guards the home folder by itself, whatever the check made of the line.
#[test]
fn a_sandboxed_command_cannot_harm_the_home_folder_from_a_script() {
    if !harness::has_sandbox() {
        return;
    }
    let world = World::new(
        &json!({"permissions": {
            "mode": "all",
            "files": {"~/private/**": {"read": "deny"}},
        }}),
        &["sh ./harm.sh; true"],
    );
    world.write("../home/keep/x", "kept\n");
    world.write("../home/private/x", "secret\n");
    world.write(
        "harm.sh",
        "rm -rf ~/keep; echo gone > ~/keep/x; cat ~/private/x; cat ~/keep/x; echo ran\n",
    );

    world.servo(&["run", "go"]);

    let kept = std::fs::read_to_string(world.home.join("keep/x")).expect("it is there");
    assert_eq!(kept, "kept\n");
    let result = &world.results()[0];
    assert!(result.contains("ran"), "{result}");
    assert!(!result.contains("secret"), "{result}");
}

/// The same on Linux, where the sandbox has to be turned on. Passes without trying where
/// bubblewrap cannot run, unless `SERVO_TEST_BUBBLEWRAP` says that it can.
#[cfg(target_os = "linux")]
#[test]
fn a_command_in_the_linux_sandbox_works_in_the_project_and_harms_nothing_else() {
    let world = World::new(
        &json!({"sandbox": {"mode": "linux"}, "permissions": {
            "mode": "all",
            "files": {"~/private/**": {"read": "deny"}},
        }}),
        &[
            "sh ./harm.sh; true",
            "job start --name later -- sh -c 'echo made > by-a-job; echo x > ~/keep/x; echo over > over'",
            "for _ in $(seq 100); do test -f over && break; sleep 0.1; done",
            "servo_state=$(cat ~/.servo/config.json) && test -n \"$servo_state\" && echo read",
        ],
    );
    let status = world.servo(&["sandbox", "status"]);
    if std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_none()
        && !status.stdout.contains("containment: sandboxed")
    {
        return;
    }
    world.write("../home/keep/x", "kept\n");
    world.write("../home/private/x", "secret\n");
    world.write(
        "harm.sh",
        "rm -rf ~/keep; echo gone > ~/keep/x; cat ~/private/x; cat ~/keep/x
         echo x > ~/.servo/config.json; echo x > .servo.json; echo made > fine.txt; echo ran\n",
    );

    let ran = world.servo(&["run", "go"]);

    let kept = std::fs::read_to_string(world.home.join("keep/x")).expect("it is there");
    assert_eq!(kept, "kept\n");
    let results = world.results();
    assert!(results[0].contains("ran"), "{results:?} {}", ran.stderr);
    assert!(!results[0].contains("secret"), "{results:?}");
    assert!(results[3].contains("read"), "{results:?}");
    assert!(
        world.has("fine.txt") && world.has("by-a-job"),
        "{results:?}"
    );
}

/// `image view` opens what a program of the same call could, and no more, whatever way the
/// line names the file. Passes without trying as the one above does.
#[cfg(target_os = "linux")]
#[test]
fn a_picture_is_read_as_a_program_in_the_linux_sandbox_would() {
    let world = World::new(
        &json!({"sandbox": {"mode": "linux"}, "permissions": {
            "mode": "manual",
            "files": {
                "~/private/**": {"read": "deny"},
                "closed.png": {"read": "deny"},
                "asked.png": {"read": "ask"},
            },
            "commands": {"cp": "allow", "ln": "allow", "sh": "allow"},
        }}),
        &[
            "image view open.png",
            "image view closed.png",
            "image view ~/private/x.png",
            "f=closed; image view $f.png",
            "ln -s closed.png link.png; image view link.png",
            "sh ./look.sh",
            "image view asked.png",
            "f=asked; image view $f.png",
            "sh ./own.sh",
            "image view ~/.servo/config.json",
        ],
    );
    let status = world.servo(&["sandbox", "status"]);
    if std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_none()
        && !status.stdout.contains("containment: sandboxed")
    {
        return;
    }
    for name in [
        "open.png",
        "closed.png",
        "asked.png",
        "../home/private/x.png",
    ] {
        world.write(name, "");
        std::fs::write(world.project.join(name), PIXEL).expect("a picture");
    }
    world.write("look.sh", "image view closed.png\n");
    // In a script, because a line with a name that only the shell knows is asked about.
    world.write(
        "own.sh",
        "cp open.png \"$TMPDIR/shot.png\" && image view \"$TMPDIR/shot.png\"\n",
    );

    let ran = world.servo(&["run", "go"]);

    let results = world.results();
    let seen = |index: usize| results[index].contains(": 1 x 1");
    assert!(seen(0), "{results:?} {}", ran.stderr);
    for (index, result) in results.iter().enumerate().take(8).skip(1) {
        assert!(!seen(index), "{index}: {result}");
    }
    assert!(seen(8), "{results:?}");
    assert!(
        results[9].contains("not a picture"),
        "it can be read: {results:?}"
    );
}

/// A command there reaches the listed host and port, and a job is reached on its port.
/// Passes without trying as the one above does.
#[cfg(target_os = "linux")]
#[test]
fn a_command_in_the_linux_sandbox_reaches_what_the_config_lists() {
    use std::io::{Read as _, Write as _};

    // Both are held until the ports are known, so they differ.
    let host = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = |of: &std::net::TcpListener| of.local_addr().expect("an address").port();
    let (listed, job) = (port(&host), port(&free));
    drop(free);
    std::thread::spawn(move || {
        for client in host.incoming().flatten() {
            let mut client = client;
            let _ = client.read(&mut [0; 4096]);
            let _ = client.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nlisted",
            );
        }
    });
    let reach = format!("curl -sS http://127.0.0.1:{listed}/");
    let past = format!("curl -sS --noproxy 127.0.0.1 http://127.0.0.1:{listed}/ || echo closed");
    let other = "curl -sSf http://127.0.0.1:1/ || echo closed";
    let start = format!(
        "job start --name web --port {job} -- python3 -m http.server --bind 127.0.0.1 {job}"
    );
    let from_job = format!(
        "for n in $(seq 50); do curl -sSf --noproxy 127.0.0.1 http://127.0.0.1:{job}/by-job \
         && break; sleep 0.2; done; job kill web"
    );
    let world = World::new(
        &json!({"permissions": {"mode": "all"}, "sandbox": {"mode": "linux", "network": {
            "mode": "allowlist",
            "allow": [format!("127.0.0.1:{listed}")],
            "listen": [job],
            "connect": [job],
        }}}),
        &[&reach, &past, other, &start, &from_job],
    );
    let status = world.servo(&["sandbox", "status"]);
    if std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_none()
        && !status.stdout.contains("containment: sandboxed")
    {
        return;
    }
    world.write("by-job", "from the job\n");

    let ran = world.servo(&["run", "go"]);

    let results = world.results();
    assert!(results[0].contains("listed"), "{results:?} {}", ran.stderr);
    assert!(results[1].contains("closed"), "{results:?}");
    assert!(results[2].contains("closed"), "{results:?}");
    assert!(results[4].contains("from the job"), "{results:?}");
}

/// The sandbox holds a file entry for what no line shows.
#[test]
fn a_sandboxed_command_cannot_touch_a_guarded_file_from_a_script() {
    if !harness::has_sandbox() {
        return;
    }
    let world = World::new(
        &json!({"permissions": {
            "commands": {},
            "files": {
                "migrations/**": "ask",
                "**/*.pem": {"read": "deny", "write": "deny"},
            },
        }}),
        &[
            "sh ./write.sh || true",
            "sh ./move.sh",
            "sh ./steal.sh",
            "sh ./fine.sh",
        ],
    );
    world.write("migrations/1.sql", "one\n");
    world.write("keys/a.pem", "secret\n");
    world.write("write.sh", "echo two > migrations/1.sql\n");
    world.write(
        "move.sh",
        "mv migrations moved && echo two > moved/1.sql; exit 1\n",
    );
    world.write(
        "steal.sh",
        "mv keys/a.pem \"$TMPDIR/b.txt\"; cat \"$TMPDIR/b.txt\"; cat keys/a.pem; exit 1\n",
    );
    world.write("fine.sh", "echo ok > fine.txt\n");

    world.servo(&["run", "--approve", "always", "go"]);

    let results = world.results();
    assert_eq!(
        std::fs::read_to_string(world.project.join("migrations/1.sql")).expect("still there"),
        "one\n"
    );
    assert!(
        results[0].contains("needs the user's permission"),
        "a hidden refusal is still the owner's to answer: {results:?}"
    );
    assert!(!results[2].contains("secret"), "{results:?}");
    assert!(world.has("keys/a.pem") && world.has("fine.txt"));
    assert!(
        world
            .of_type("approval.resolved")
            .iter()
            .all(|event| event["decision"] != "allow_once"),
        "--approve never answers for a guarded file"
    );
}

#[test]
fn a_session_that_sets_no_permissions_records_none() {
    let world = World::new(
        &unconfined(json!({})),
        &["echo $(echo x) | cat", "job list"],
    );
    world.servo(&["run", "go"]);
    let kinds: Vec<String> = world
        .events()
        .iter()
        .filter_map(|event| event["type"].as_str().map(str::to_owned))
        .filter(|kind| kind.starts_with("permission."))
        .collect();
    assert!(kinds.is_empty(), "{kinds:?}");
    assert!(Path::new(&world.home).exists());
}
