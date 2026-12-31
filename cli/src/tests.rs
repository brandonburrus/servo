//! Whole command lines through [`super::dispatch`].
//!
//! Most verbs read the process environment for the servo home, and a test cannot
//! change its own environment without `unsafe`. So each command line runs in a
//! child of this test binary, started with an empty environment over a throwaway
//! home and project. The secrets plugin is the in-memory one under `cfg(test)`,
//! so no child can reach the Keychain.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode, Stdio};

use serde_json::{Value, json};
use servo_agent_sdk::{CommandLevel, SubmitWhileRunning, TranscriptVerbosity};

use super::args::Fail;

mod walks;

const ARGS: &str = "SERVO_CLI_TEST_ARGS";
const MARK: &str = "servo-cli-exit=";

/// The body of the child [`ThrowawayHome::servo`] starts; it does nothing in an
/// ordinary run.
#[test]
fn dispatched_child() {
    let Ok(args) = std::env::var(ARGS) else {
        return;
    };
    let code = super::dispatch("servo", args.split('\n').map(OsString::from));
    let mut stdout = std::io::stdout();
    writeln!(stdout, "\n{MARK}{code:?}").expect("stdout");
}

/// Any program of the same user could otherwise read a provider's key from `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn servo_closes_its_process_to_other_programs() {
    super::close_to_other_programs();
    assert!(!nix::sys::prctl::get_dumpable().expect("prctl"));
}

/// What one command line printed and exited with.
pub(crate) struct Ran {
    pub(crate) code: String,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Ran {
    #[track_caller]
    pub(crate) fn exits(self, code: u8) -> Self {
        assert_eq!(
            self.code,
            format!("{:?}", ExitCode::from(code)),
            "stdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self
    }

    /// The first JSON value on stdout.
    fn json(&self) -> Value {
        let start = self.stdout.find(['{', '[']).expect("JSON on stdout");
        serde_json::Deserializer::from_str(&self.stdout[start..])
            .into_iter::<Value>()
            .next()
            .expect("a value")
            .expect("valid JSON")
    }
}

/// A home and a project that exist only for one test.
pub(crate) struct ThrowawayHome {
    dir: tempfile::TempDir,
}

impl ThrowawayHome {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("home/.servo")).expect("home");
        std::fs::create_dir_all(dir.path().join("project/.git")).expect("project");
        Self { dir }
    }

    pub(crate) fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub(crate) fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    }

    /// `servo <args>` in the project directory.
    pub(crate) fn servo(&self, args: &[&str]) -> Ran {
        self.servo_with(args, &[], "")
    }

    pub(crate) fn servo_with(&self, args: &[&str], env: &[(&str, &str)], input: &str) -> Ran {
        self.start("servo", args, env, input)
    }

    /// This test binary running only `test`, with nothing in its environment but
    /// this home, in its project.
    fn command(&self, test: &str) -> Process {
        let mut command = Process::new(std::env::current_exe().expect("test binary"));
        command
            .args([test, "--exact", "--nocapture", "--test-threads=1"])
            .current_dir(self.path("project"))
            .env_clear()
            .env("HOME", self.path("home"))
            .env("SERVO_HOME", self.path("home/.servo"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // `git` for the verbs that run it, and the coverage runtime's output path.
        for name in ["PATH", "LLVM_PROFILE_FILE"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    pub(crate) fn start(
        &self,
        argv0: &str,
        args: &[&str],
        env: &[(&str, &str)],
        input: &str,
    ) -> Ran {
        let line: Vec<&str> = std::iter::once(argv0).chain(args.iter().copied()).collect();
        let mut command = self.command("tests::dispatched_child");
        command.env(ARGS, line.join("\n"));
        command.envs(env.iter().copied());
        let mut child = command.spawn().expect("the child starts");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("stdin is read or closed");
        let output = child.wait_with_output().expect("the child ends");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let (before, after) = stdout
            .split_once(MARK)
            .unwrap_or_else(|| panic!("the child did not finish:\n{stdout}\n{stderr}"));
        // The harness prints its own header before the command's output.
        let printed = before
            .split_once("test tests::dispatched_child ... ")
            .map_or(before, |(_, printed)| printed);
        Ran {
            code: after.lines().next().unwrap_or_default().to_owned(),
            stdout: printed.to_owned(),
            stderr,
        }
    }
}

/// Run `body` in a child of this test binary whose home is fresh, so code that
/// reads the process environment sees only what the test put there. `test` is the
/// calling test's own path; `body` is given the directory holding `home/` and
/// `project/`, the latter being the working directory.
pub(crate) fn in_throwaway_home(test: &str, env: &[(&str, &str)], body: impl FnOnce(&Path)) {
    const ROOT: &str = "SERVO_CLI_TEST_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        body(Path::new(&root));
        return;
    }
    let home = ThrowawayHome::new();
    let output = home
        .command(test)
        .env(ROOT, home.dir.path())
        .envs(env.iter().copied())
        .output()
        .expect("the child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // A misspelled path would run nothing and pass, so the count is checked too.
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn version_and_help_answer_without_reading_any_config() {
    let home = ThrowawayHome::new();
    home.write("home/.servo/config.json", "{not json");

    let version = home.servo(&["--version"]).exits(0);
    assert!(
        version.stdout.contains(&crate::version::line()),
        "{}",
        version.stdout
    );
    let help = home.servo(&["help"]).exits(0);
    assert!(help.stdout.contains("session"), "{}", help.stdout);
}

#[test]
fn an_unknown_argument_is_a_usage_error_on_stderr() {
    let home = ThrowawayHome::new();

    let ran = home.servo(&["--no-such-flag"]).exits(2);

    assert!(ran.stderr.contains("--no-such-flag"), "{}", ran.stderr);
}

#[test]
fn an_agent_shell_is_refused_secrets_and_a_config_override() {
    let home = ThrowawayHome::new();
    let agent = [("SERVO_BASH", "1")];

    let secret = home
        .servo_with(&["secret", "get", "x"], &agent, "")
        .exits(2);
    assert!(
        !secret.stderr.contains("not in the keychain"),
        "the store was asked: {}",
        secret.stderr
    );

    let override_ = home
        .servo_with(&["-c", "sandbox.mode=none", "doctor"], &agent, "")
        .exits(2);
    assert!(override_.stderr.contains("-c"), "{}", override_.stderr);
}

#[test]
fn a_command_that_writes_config_refuses_an_override() {
    let home = ThrowawayHome::new();

    let ran = home
        .servo(&["-c", "sandbox.mode=none", "plugin", "disable", "sandbox"])
        .exits(2);

    assert!(ran.stderr.contains("-c"), "{}", ran.stderr);
    assert!(!home.path("home/.servo/config.json").exists());
}

#[test]
fn trust_is_granted_reported_and_revoked_for_the_project() {
    let home = ThrowawayHome::new();

    let before = home.servo(&["trust", "status", "--json"]).exits(0);
    assert_eq!(before.json()["trusted"], false);
    home.servo(&["trust", "grant"]).exits(0);
    let granted = home.servo(&["trust", "status", "--json"]).exits(0);
    assert_eq!(granted.json()["trusted"], true);
    home.servo(&["trust", "revoke"]).exits(0);
    let revoked = home.servo(&["trust", "status", "--json"]).exits(0);
    assert_eq!(revoked.json()["trusted"], false);

    home.write("home/.servo/trust.json", "{nope");
    let broken = home.servo(&["trust", "grant"]).exits(2);
    assert!(broken.stderr.contains("trust"), "{}", broken.stderr);
}

#[test]
fn a_config_value_is_set_read_back_and_unset_in_the_user_file() {
    let home = ThrowawayHome::new();

    home.servo(&["config", "set", "tui.bash_verbosity", "output"])
        .exits(0);
    let read = home
        .servo(&["config", "get", "tui.bash_verbosity"])
        .exits(0);
    assert!(read.stdout.contains("output"), "{}", read.stdout);

    home.servo(&["config", "unset", "tui.bash_verbosity"])
        .exits(0);
    let file = std::fs::read_to_string(home.path("home/.servo/config.json")).expect("config");
    assert!(!file.contains("bash_verbosity"), "{file}");

    let unknown = home
        .servo(&["config", "set", "tui.no_such_key", "1"])
        .exits(2);
    assert!(unknown.stderr.contains("no_such_key"), "{}", unknown.stderr);
}

#[test]
fn a_plugin_is_disabled_listed_and_enabled_again() {
    let home = ThrowawayHome::new();
    let enabled = |home: &ThrowawayHome, id: &str| {
        let listed = home.servo(&["plugin", "ls", "--json"]).exits(0);
        listed
            .stdout
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("no {id} in {}", listed.stdout))["enabled"]
            .clone()
    };

    home.servo(&["plugin", "disable", "skills"]).exits(0);
    assert_eq!(enabled(&home, "skills"), json!(false));
    home.servo(&["plugin", "enable", "skills"]).exits(0);
    assert_eq!(enabled(&home, "skills"), json!(true));

    let required = home.servo(&["plugin", "disable", "core"]).exits(2);
    assert!(required.stderr.contains("core"), "{}", required.stderr);
    let unknown = home.servo(&["plugin", "enable", "nosuch"]).exits(2);
    assert!(unknown.stderr.contains("nosuch"), "{}", unknown.stderr);
}

#[test]
fn a_project_skill_is_listed_and_loaded_once_the_project_is_trusted() {
    let home = ThrowawayHome::new();
    home.write(
        "home/.servo/skills/release-notes/SKILL.md",
        "---\nname: release-notes\ndescription: Write the notes.\n---\nBODY-OF-THE-SKILL\n",
    );

    let listed = home.servo(&["skill", "ls"]).exits(0);
    assert!(listed.stdout.contains("release-notes"), "{}", listed.stdout);
    let loaded = home.servo(&["skill", "load", "release-notes"]).exits(0);
    assert!(
        loaded.stdout.contains("BODY-OF-THE-SKILL"),
        "{}",
        loaded.stdout
    );
    let missing = home.servo(&["skill", "load", "nope"]).exits(1);
    assert!(missing.stderr.contains("nope"), "{}", missing.stderr);
}

#[test]
fn a_skill_command_is_refused_while_the_skills_plugin_is_off() {
    let home = ThrowawayHome::new();
    home.write(
        "home/.servo/config.json",
        r#"{"skills": {"disabled": true}}"#,
    );

    let ran = home.servo(&["skill", "ls"]).exits(2);

    assert!(
        ran.stderr.contains("servo plugin enable skills"),
        "{}",
        ran.stderr
    );
}

#[test]
fn a_secret_name_list_is_empty_on_a_new_home() {
    let home = ThrowawayHome::new();

    let listed = home.servo(&["secret", "ls", "--json"]).exits(0);

    assert_eq!(listed.stdout.trim(), "");
    let missing = home.servo(&["secret", "get", "nope"]).exits(1);
    assert!(missing.stderr.contains("nope"), "{}", missing.stderr);
}

#[test]
fn a_secret_is_stored_from_stdin_and_never_printed_back_by_set() {
    let home = ThrowawayHome::new();

    let stored = home
        .servo_with(&["secret", "set", "token"], &[], "planted-value\n")
        .exits(0);
    assert!(stored.stdout.contains("Stored secret"), "{}", stored.stdout);
    assert!(
        !stored.stdout.contains("planted-value"),
        "{}",
        stored.stdout
    );

    let empty = home
        .servo_with(&["secret", "set", "token"], &[], "\n")
        .exits(2);
    assert!(empty.stderr.contains("empty"), "{}", empty.stderr);
    let removed = home.servo(&["secret", "rm", "token"]).exits(0);
    assert!(
        removed.stdout.contains("No secret named"),
        "{}",
        removed.stdout
    );
}

#[test]
fn sandbox_status_and_usage_report_on_a_new_home() {
    let home = ThrowawayHome::new();

    let status = home.servo(&["sandbox", "status", "--json"]).exits(0);
    assert!(
        status.json()["configured_mode"].is_string(),
        "{}",
        status.stdout
    );
    let usage = home.servo(&["usage", "--json"]).exits(0);
    assert!(usage.json().is_object(), "{}", usage.stdout);
    let unknown = home
        .servo(&["usage", "--session", "20260101-000000-none"])
        .exits(2);
    assert!(unknown.stderr.contains("20260101"), "{}", unknown.stderr);
}

#[test]
fn an_mcp_server_is_added_listed_and_removed() {
    let home = ThrowawayHome::new();

    home.servo(&["mcp", "add", "docs", "--", "docs-server", "--quiet"])
        .exits(0);
    let listed = home.servo(&["mcp", "ls"]).exits(0);
    assert!(listed.stdout.contains("docs"), "{}", listed.stdout);
    home.servo(&["mcp", "rm", "docs"]).exits(0);
    let gone = home.servo(&["mcp", "rm", "docs"]).exits(2);
    assert!(gone.stderr.contains("docs"), "{}", gone.stderr);
}

/// The content address of no bytes, for a system prompt that is empty.
const EMPTY_BLOB: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// A stored session with one finished turn, written the way the store writes it, in the
/// home of the throwaway directory `root`.
pub(crate) fn store_session(root: &Path, id: &str, cwd: &str) {
    let session = root.join("home/.servo/sessions").join(id);
    std::fs::create_dir_all(session.join("blobs")).expect("dirs");
    std::fs::write(session.join("blobs").join(EMPTY_BLOB), "").expect("write");
    let prompt = format!("sha256:{EMPTY_BLOB}");
    let records = [
        json!({"type": "session.created", "schema_version": 1, "session_id": id, "depth": 0,
            "cwd": cwd, "model": "scenario", "provider": "mock", "api": "chat_completions",
            "executor": "none", "servo_version": "0.0.0", "plugins": [],
            "system_prompt_sha256": EMPTY_BLOB, "system_prompt_blob": prompt}),
        json!({"type": "user.message", "msg_id": "msg_1",
            "content": [{"type": "text", "text": "tidy the shed"}]}),
        json!({"type": "turn.started", "turn_id": "turn_1"}),
        json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "completed"}),
    ];
    let mut text = String::new();
    for (index, mut record) in records.into_iter().enumerate() {
        record["seq"] = json!(index + 1);
        record["ts"] = json!("2026-12-18T10:00:00.000Z");
        text.push_str(&format!("{record}\n"));
    }
    std::fs::write(session.join("events.jsonl"), text).expect("write");
}

#[test]
fn a_stored_session_is_listed_renamed_and_forked() {
    let home = ThrowawayHome::new();
    let id = "20261218-100000-abcd";
    let project = std::fs::canonicalize(home.path("project")).expect("project");
    store_session(&home.path(""), id, project.to_str().expect("utf8"));
    store_session(&home.path(""), "20261218-100000-efab", "/somewhere/else");

    let here = home.servo(&["session", "ls"]).exits(0);
    assert!(here.stdout.contains(id), "{}", here.stdout);
    assert!(!here.stdout.contains("efab"), "{}", here.stdout);
    let all = home.servo(&["session", "ls", "--all", "--json"]).exits(0);
    let ids: Vec<Value> = all
        .stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|row| row["id"].clone())
        .collect();
    assert_eq!(ids.len(), 2, "{}", all.stdout);

    let renamed = home.servo(&["session", "rename", id, "shed work"]).exits(0);
    assert!(renamed.stdout.contains("shed work"), "{}", renamed.stdout);
    let listed = home.servo(&["session", "ls"]).exits(0);
    assert!(listed.stdout.contains("shed work"), "{}", listed.stdout);

    let forked = home.servo(&["session", "fork", id]).exits(0);
    assert!(
        forked.stdout.contains("Resume with: servo session resume "),
        "{}",
        forked.stdout
    );
    let again = home.servo(&["session", "fork", id, "--at", "9"]).exits(2);
    assert!(
        again.stderr.contains("turns are counted"),
        "{}",
        again.stderr
    );
    let unknown = home.servo(&["session", "rename", "zzz", "x"]).exits(2);
    assert!(
        unknown.stderr.contains("servo session ls"),
        "{}",
        unknown.stderr
    );
}

/// The project of `home`, as a session records it.
fn project(home: &ThrowawayHome) -> String {
    let project = std::fs::canonicalize(home.path("project")).expect("project");
    project.to_str().expect("utf8").to_owned()
}

/// Both spellings of a resume in the terminal find the session the same way, and
/// say the same when no one session answers.
#[test]
fn words_that_name_no_one_session_are_refused_before_the_terminal_opens() {
    let home = ThrowawayHome::new();
    for id in ["01AAA1", "01AAA2"] {
        store_session(&home.path(""), id, &project(&home));
    }
    store_session(&home.path(""), "01BBB3", "/somewhere/else");

    for resume in [&["-r"][..], &["session", "resume"][..]] {
        let named = |words: &'static str| home.servo(&[resume, &[words]].concat()).exits(2);

        let several = named("the shed").stderr;
        assert!(
            several.contains("Error: \"the shed\" matches the titles of 2 sessions"),
            "{several}"
        );
        for id in ["01AAA1", "01AAA2"] {
            let row = format!("{}  tidy the shed  {id}", project(&home));
            assert!(several.contains(&row), "{several}");
        }
        assert!(!several.contains("01BBB3"), "another folder's: {several}");
        assert!(several.contains("Hint: resume one by its id"), "{several}");

        let none = named("kubernetes").stderr;
        assert!(
            none.contains("no session in this repository has a title that matches \"kubernetes\""),
            "{none}"
        );
        assert!(none.contains("servo session ls --all"), "{none}");

        let prefix = named("01AAA").stderr;
        assert!(prefix.contains("names more than one session"), "{prefix}");
        let unknown = named("01ZZZ9").stderr;
        assert!(unknown.contains("no session 01ZZZ9"), "{unknown}");
    }
}

#[test]
fn a_command_runs_in_the_folder_it_is_given() {
    let home = ThrowawayHome::new();
    std::fs::create_dir_all(home.path("other/.git")).expect("another repository");
    let other = std::fs::canonicalize(home.path("other")).expect("other");
    store_session(&home.path(""), "01AAA1", &project(&home));
    store_session(&home.path(""), "01BBB3", other.to_str().expect("utf8"));

    let there = home.servo(&["--cwd", "../other", "session", "ls"]).exits(0);
    assert!(there.stdout.contains("01BBB3"), "{}", there.stdout);
    assert!(!there.stdout.contains("01AAA1"), "{}", there.stdout);
    home.servo(&["--cwd=../other", "trust", "grant"]).exits(0);
    let trusted = |args: &[&str]| {
        let status = home.servo(&[args, &["trust", "status", "--json"]].concat());
        status.exits(0).json()["trusted"].clone()
    };
    assert_eq!(trusted(&["--cwd", "../other"]), json!(true));
    assert_eq!(trusted(&[]), json!(false));
    // A page is the same from anywhere.
    home.servo(&["--cwd", "gone", "--help"]).exits(0);
}

/// Read from the other folder, a relative home would take config and trust out of the
/// project that folder holds.
#[test]
fn a_relative_servo_home_stays_with_the_caller() {
    let home = ThrowawayHome::new();
    std::fs::create_dir_all(home.path("other/.git")).expect("another repository");
    let other = std::fs::canonicalize(home.path("other")).expect("other");
    store_session(&home.path(""), "01BBB3", other.to_str().expect("utf8"));
    home.write(
        "project/user.json",
        r#"{"trust":{"deny_behavior":"no_config"}}"#,
    );
    let relative = [
        ("SERVO_HOME", "../home/.servo"),
        ("SERVO_CONFIG", "user.json"),
    ];

    let ls = ["--cwd", "../other", "session", "ls"];
    let there = home.servo_with(&ls, &relative, "").exits(0);
    assert!(there.stdout.contains("01BBB3"), "{}", there.stdout);
    let get = ["--cwd", "../other", "config", "get", "trust.deny_behavior"];
    let read = home.servo_with(&get, &relative, "").exits(0);
    assert!(read.stdout.contains("no_config"), "{}", read.stdout);

    // The folder is still judged, and what the caller typed is what is named.
    let gone = home.servo_with(&["--cwd", "gone", "doctor"], &relative, "");
    let gone = gone.exits(2);
    assert!(
        gone.stderr.contains("--cwd gone does not exist"),
        "{}",
        gone.stderr
    );
}

#[test]
fn a_folder_that_cannot_be_entered_is_named() {
    let home = ThrowawayHome::new();
    home.write("project/notes", "");
    for (folder, why) in [
        ("gone", "--cwd gone does not exist"),
        ("notes", "--cwd notes is not a folder"),
    ] {
        for line in [
            &["--cwd", folder, "doctor"][..],
            &["run", "--cwd", folder, "x"][..],
        ] {
            let ran = home.servo(line).exits(2);
            assert!(ran.stderr.contains(why), "{line:?}: {}", ran.stderr);
            assert!(ran.stderr.contains("Hint: "), "{}", ran.stderr);
        }
    }
}

/// The session a person cannot find may be the one that could not be read.
#[test]
fn a_session_that_could_not_be_searched_is_named_with_the_refusal() {
    let home = ThrowawayHome::new();
    store_session(&home.path(""), "01AAA1", &project(&home));
    home.write(
        "home/.servo/sessions/01DEAD/events.jsonl",
        "not a record\nnot a record\n",
    );

    let none = home.servo(&["-r", "kubernetes"]).exits(2);

    assert!(none.stderr.contains("skipped 01DEAD"), "{}", none.stderr);
}

#[test]
fn an_unreadable_session_is_a_warning_and_the_listing_goes_on() {
    let home = ThrowawayHome::new();
    let project = std::fs::canonicalize(home.path("project")).expect("project");
    store_session(
        &home.path(""),
        "20261218-100000-abcd",
        project.to_str().expect("utf8"),
    );
    home.write(
        "home/.servo/sessions/20261218-100000-dead/events.jsonl",
        "not a record\nnot a record\n",
    );

    let listed = home.servo(&["session", "ls", "--all"]).exits(0);

    assert!(listed.stdout.contains("abcd"), "{}", listed.stdout);
    assert!(listed.stderr.contains("skipped"), "{}", listed.stderr);
}

/// Every command that reads the whole store says it once, and one flag names them.
#[test]
fn sessions_of_a_newer_servo_are_one_warning_and_can_be_listed() {
    let home = ThrowawayHome::new();
    store_session(&home.path(""), "01AAA1", &project(&home));
    for id in ["01NEW1", "01NEW2", "01NEW3"] {
        let header = json!({"seq": 1, "ts": "2026-12-18T10:00:00.000Z",
            "type": "session.created", "schema_version": 9999, "servo_version": "99.0.0"});
        home.write(
            &format!("home/.servo/sessions/{id}/events.jsonl"),
            &format!("{header}\n"),
        );
    }

    for line in [
        &["session", "ls"][..],
        &["session", "ls", "--all"],
        &["session", "search", "shed"],
        &["usage"],
    ] {
        let ran = home.servo(line).exits(0);
        let warned = ran.stderr.matches("warning:").count();
        assert_eq!(warned, 1, "{line:?}: {}", ran.stderr);
        let said = "skipped 3 sessions written by a newer Servo (99.0.0); ";
        assert!(ran.stderr.contains(said), "{line:?}: {}", ran.stderr);
    }

    let listed = home.servo(&["session", "ls", "--unreadable"]).exits(0);
    assert!(listed.stderr.is_empty(), "{}", listed.stderr);
    for id in ["01NEW1", "01NEW2", "01NEW3", "a newer Servo (99.0.0)"] {
        assert!(listed.stdout.contains(id), "{}", listed.stdout);
    }
    assert!(!listed.stdout.contains("01AAA1"), "{}", listed.stdout);

    let json = home
        .servo(&["session", "ls", "--unreadable", "--json", "--limit", "1"])
        .exits(0);
    let row: Value = serde_json::from_str(json.stdout.trim()).expect("one object");
    assert_eq!(row["id"], "01NEW3");
    let reason = row["reason"].as_str().expect("a reason");
    assert!(reason.contains("newer Servo"), "{reason}");
}

#[test]
fn inspecting_a_session_that_does_not_exist_is_refused() {
    let home = ThrowawayHome::new();

    for part in ["request", "response"] {
        let ran = home
            .servo(&["session", "inspect", part, "nope", "1"])
            .exits(2);
        assert!(ran.stderr.contains("nope"), "{}", ran.stderr);
    }
}

#[test]
fn the_system_prompt_is_inspected_as_text_and_as_json() {
    let home = ThrowawayHome::new();
    home.write(
        "home/.servo/config.json",
        r#"{"model": {"default": "local/m"}, "providers": {"local":
            {"base_url": "http://127.0.0.1:9", "api": "chat_completions",
             "api_key_env": "UNSET_KEY"}}}"#,
    );

    let text = home
        .servo(&["session", "inspect", "--system-prompt"])
        .exits(0);
    assert!(text.stdout.contains("bash"), "{}", text.stdout);
    let report = home
        .servo(&["session", "inspect", "--system-prompt", "--json"])
        .exits(0);
    let report = report.json();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["tools"][0]["name"], "bash");
}

#[cfg(unix)]
#[test]
fn a_command_shim_that_cannot_reach_its_session_exits_69() {
    use std::os::unix::fs::PermissionsExt as _;

    let home = ThrowawayHome::new();
    home.write("S1/bin/job", "");
    let shim = home.path("S1/bin/job");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o700)).expect("mode");
    let shim = shim.to_str().expect("utf8");
    let bin = home.path("S1/bin");
    let session = [
        ("SERVO_SOCKET", "/nonexistent/servo.sock"),
        ("SERVO_SESSION_ID", "S1"),
        ("PATH", bin.to_str().expect("utf8")),
    ];

    let untrusted = home
        .start(shim, &["ls"], &session, "")
        .exits(crate::shim::UNREACHABLE);
    assert!(
        untrusted.stderr.contains("SERVO_TOKEN is not set"),
        "{}",
        untrusted.stderr
    );

    let with_token: Vec<_> = session.into_iter().chain([("SERVO_TOKEN", "t")]).collect();
    let unreachable = home
        .start(shim, &["ls"], &with_token, "")
        .exits(crate::shim::UNREACHABLE);
    assert!(
        !unreachable.stderr.contains("is not set"),
        "{}",
        unreachable.stderr
    );
}

/// The project of a throwaway home, trusted for a config that shows commands' output.
fn trusted_project(root: &Path) -> PathBuf {
    let project = root.join("project");
    crate::checkouts::write(
        &project.join(".servo.json"),
        r#"{"tui": {"bash_verbosity": "output"}}"#,
    );
    let content = servo_agent_core::ProjectContent::resolve(&project).expect("content");
    let store = root.join("home/.servo").join(servo_agent_core::TRUST_FILE);
    servo_agent_core::TrustStore::at(store)
        .grant(&content)
        .expect("grant");
    project
}

fn terminal_frontend(
    overrides: &[&str],
) -> Result<(super::plugins::Surface, servo_agent_core::TuiConfig), Fail> {
    let overrides: Vec<_> = overrides
        .iter()
        .map(|item| servo_agent_core::ConfigOverride::parse(item).expect("an override"))
        .collect();
    let needs = super::args::parse_invocation([])
        .expect("servo alone")
        .needs();
    super::frontend_for(
        "tui",
        Fail::new("no frontend", "link one"),
        needs,
        &overrides.into(),
    )
}

/// Every start of a surface deletes what a crashed run that was not to be saved left, one
/// that ends before any frontend is up included.
#[test]
fn a_start_with_no_frontend_still_deletes_a_run_that_was_not_saved() {
    in_throwaway_home(
        "tests::a_start_with_no_frontend_still_deletes_a_run_that_was_not_saved",
        &[],
        |root| {
            let id = "20261219-100000-beef";
            store_session(root, id, root.to_str().expect("utf8"));
            let session = root.join("home/.servo/sessions").join(id);
            std::fs::write(
                session.join(servo_agent_sdk::UNSAVED_FILE),
                format!("{id}\n"),
            )
            .expect("the mark");
            let needs = super::args::parse_invocation([])
                .expect("servo alone")
                .needs();

            super::surface(
                "nothing",
                super::TerminalArgs::default(),
                Fail::new("no frontend", "link one"),
                needs,
                Vec::new(),
            );

            assert!(!session.exists());
        },
    );
}

/// A frontend is on screen before anyone knows what the project holds, however large it
/// is and whatever is wrong with it.
#[test]
fn a_frontend_is_started_without_a_look_at_the_project() {
    in_throwaway_home(
        "tests::a_frontend_is_started_without_a_look_at_the_project",
        &[],
        |root| {
            crate::checkouts::write(
                &root.join("home/.servo/config.json"),
                r#"{"tui": {"submit_while_running": "queue", "editing_mode": "vim", "diff_tint": false}}"#,
            );
            let project = trusted_project(root);
            let before = servo_agent_core::project_walks(&project);

            let (chosen, tui) = terminal_frontend(&["tui.transcript_verbosity=full"])
                .expect("the person's own config is enough");

            assert_eq!(chosen.frontend.id(), "tui");
            let offers = |name: &str| chosen.commands.iter().any(|entry| entry.name() == name);
            assert!(
                offers("help") && offers("model"),
                "a line typed early has a menu"
            );
            let shown = super::manager::presentation_of(&tui);
            assert_eq!(shown.submit_while_running, SubmitWhileRunning::Queue);
            assert_eq!(shown.editing_mode, servo_agent_sdk::EditingMode::Vim);
            assert!(!shown.diff_tint);
            assert_eq!(shown.transcript, TranscriptVerbosity::Full);
            assert_ne!(
                shown.commands,
                CommandLevel::Output,
                "that is the project's"
            );
            assert_eq!(servo_agent_core::project_walks(&project), before);

            crate::checkouts::write(&project.join(".servo.json"), "{nope");
            terminal_frontend(&[]).expect("nothing has read the project's");
        },
    );
}

/// What is wrong with the person's own config is all there is to say, so nothing is drawn.
#[test]
fn a_frontend_the_persons_config_does_not_give_is_said_in_two_lines() {
    let home = ThrowawayHome::new();
    let said = |ran: Ran, lines: [&str; 2]| {
        let ran = ran.exits(2);
        assert_eq!(ran.stdout.trim(), "", "nothing was drawn");
        let said: Vec<&str> = ran.stderr.lines().collect();
        assert!(said.len() == 2, "{}", ran.stderr);
        for (said, wanted) in said.iter().zip(lines) {
            assert!(said.contains(wanted), "{}", ran.stderr);
        }
    };
    for command in [&[] as &[&str], &["session", "resume"]] {
        let off = [&["-c", "tui.disabled=true"], command].concat();
        said(
            home.servo(&off),
            [
                "the tui frontend is off: the tui plugin is disabled",
                "servo plugin enable tui",
            ],
        );
        home.write("home/.servo/config.json", "{nope");
        said(home.servo(command), ["config.json", "Hint:"]);
        home.write("home/.servo/config.json", "{}");
    }
}

#[test]
fn the_files_of_one_line_are_limited_together() {
    let file = |name: &str| servo_agent_core::Attachment::new(name, vec![0; 32 << 20]);
    let four: Vec<_> = ["1.png", "2.png", "3.png", "4.png"].map(file).into();
    super::fits_one_line(&four).expect("128 MiB fit");
    let more = [four, vec![file("5.png")]].concat();
    let refused = super::fits_one_line(&more).expect_err("too much");
    assert!(
        refused.to_string().contains("5.png would put"),
        "{refused:?}"
    );
}

#[test]
fn a_simple_start_keeps_the_plugin_that_another_option_uses() {
    let needed = |uses| super::needed(uses);
    let worktree = servo_agent_plugin_worktree::ID;
    let workflows = servo_agent_plugin_workflows::ID;
    assert!(needed(super::Uses::default()).is_empty());
    let fork = super::Uses {
        fork: true,
        ..super::Uses::default()
    };
    assert_eq!(needed(fork), [worktree]);
    let workflow = super::Uses {
        workflow: true,
        ..super::Uses::default()
    };
    assert_eq!(needed(workflow), [workflows]);
}
