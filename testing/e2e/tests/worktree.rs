//! Automatic worktrees across real processes: `servo run --worktree`, the
//! `worktree.auto` setting, resuming into a worktree, the refusals, the branch in
//! `servo session ls`, and the trust decision a worktree inherits.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use servo_agent_e2e::common::agents::{Terminal, Workspace, says, wait_until};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

/// A scratch home and a repository `proj` with one commit in it.
struct Tree {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let base = scratch.path().canonicalize().expect("a canonical scratch");
        let home = base.join("home");
        let repo = base.join("proj");
        for directory in [&home, &repo] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repo.join("README"), "hello\n").expect("a file");
        git(&repo, &["add", "README"]);
        git(&repo, &["commit", "--quiet", "-m", "first"]);
        Self {
            _scratch: scratch,
            home,
            repo,
        }
    }

    /// Where `--worktree=<name>` puts a worktree of `proj` under the default root.
    fn worktree(&self, name: &str) -> PathBuf {
        self.home.join("worktrees/proj/agents").join(name)
    }

    /// Every worktree directory Servo made for `proj`.
    fn made(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        collect_worktrees(&self.home.join("worktrees/proj"), &mut found);
        found
    }

    /// `servo <args>` in `cwd`, with `home` as both the home and the Servo home.
    fn servo(&self, cwd: &Path, mock: &Mock, args: &[&str]) -> Output {
        harness::command(cwd, &mock.base_url())
            .env("HOME", &self.home)
            .env("SERVO_HOME", &self.home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs")
    }
}

/// Every worktree directory under `dir`, found by walking into plain grouping
/// directories (such as a `default_prefix` subdirectory) and stopping at a
/// directory with its own `.git` file, which is what a linked worktree has.
fn collect_worktrees(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("an entry").path();
        if path.join(".git").is_file() {
            found.push(path);
        } else if path.is_dir() {
            collect_worktrees(&path, found);
        }
    }
}

/// Run git with a configuration of its own, so the test reads the same anywhere.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Servo Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Servo Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn answer(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Every `servo session ls --all --json` line, parsed.
fn sessions(tree: &Tree, mock: &Mock) -> Vec<serde_json::Value> {
    let listed = tree.servo(&tree.repo, mock, &["session", "ls", "--all", "--json"]);
    assert_eq!(listed.status.code(), Some(0), "{listed:?}");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

/// A named worktree is created on its own branch, the session runs there and
/// lists with that branch, and a resume reopens it there without a second one.
#[test]
fn a_named_worktree_holds_the_session_and_a_resume_reattaches() {
    let tree = Tree::new();
    let mock = Mock::start(vec![answer("first"), answer("second")]);

    let run = tree.servo(&tree.repo, &mock, &["run", "--worktree=fix", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let path = tree.worktree("fix");
    assert!(path.join("README").is_file(), "{}", stderr(&run));
    assert!(stderr(&run).contains("agents/fix"), "{}", stderr(&run));
    assert!(git(&tree.repo, &["branch", "--list", "agents/fix"]).contains("agents/fix"));

    let listed = sessions(&tree, &mock);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["cwd"], path.to_string_lossy().as_ref());
    assert_eq!(listed[0]["branch"], "agents/fix");
    let id = listed[0]["id"].as_str().expect("an id").to_owned();

    let resumed = tree.servo(
        &tree.repo,
        &mock,
        &["run", &format!("--resume={id}"), "again"],
    );
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    assert_eq!(
        tree.made(),
        vec![path.clone()],
        "a resume made no second worktree"
    );
    let worktrees = git(&tree.repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(worktrees.matches("worktree ").count(), 2, "{worktrees}");
    assert_eq!(mock.requests().len(), 2, "{:?}", mock.failures());
}

/// `-q` keeps the creation line off stderr, and an unnamed worktree gets a name.
#[test]
fn a_quiet_run_says_nothing_about_the_worktree_it_drew_a_name_for() {
    let tree = Tree::new();
    let mock = Mock::start(vec![answer("done")]);
    let run = tree.servo(&tree.repo, &mock, &["run", "-q", "--worktree", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(!stderr(&run).contains("agents/"), "{}", stderr(&run));
    let made = tree.made();
    assert_eq!(made.len(), 1, "{made:?}");
    let leaf = made[0]
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    let parts: Vec<&str> = leaf.split('-').collect();
    assert_eq!(parts.len(), 3, "{leaf}");
    assert_eq!(parts[2].len(), 3, "{leaf}");
    assert!(
        parts[2]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "{leaf}"
    );
    assert_eq!(
        made[0].parent().and_then(|parent| parent.file_name()),
        Some(std::ffi::OsStr::new("agents")),
        "the default prefix nests it under agents/"
    );
    let branch = format!("agents/{leaf}");
    assert!(
        git(&tree.repo, &["branch", "--list"]).contains(&branch),
        "{branch}"
    );
}

/// Every refusal exits 2 with the `error:`/`hint:` pair and leaves no checkout.
#[test]
fn what_cannot_get_a_worktree_is_refused_and_leaves_nothing() {
    let tree = Tree::new();
    let mock = Mock::start(Vec::new());
    let elsewhere = tree.home.join("plain");
    let empty = tree.home.join("empty");
    std::fs::create_dir_all(&elsewhere).expect("a plain directory");
    std::fs::create_dir_all(&empty).expect("an empty repository");
    git(&empty, &["init", "--quiet"]);
    git(&tree.repo, &["branch", "agents/taken"]);

    let cases: [(&Path, &[&str]); 7] = [
        (&tree.repo, &["run", "--worktree", "--resume", "hi"]),
        (&tree.repo, &["run", "--worktree", "--no-worktree", "hi"]),
        (&tree.repo, &["run", "--worktree=Bad/Name", "hi"]),
        (&tree.repo, &["run", "--worktree=taken", "hi"]),
        (&tree.repo, &["run", "--worktree=fix", "-"]),
        (&elsewhere, &["run", "--worktree", "hi"]),
        (&empty, &["run", "--worktree", "hi"]),
    ];
    for (cwd, args) in cases {
        let out = tree.servo(cwd, &mock, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        // The CLI's own two-line shape is `Error: `/`Hint: ` (capitalized);
        // the lowercase spelling in spec/tech/surfaces.md is a pre-existing
        // mismatch this change did not introduce.
        assert!(
            stderr(&out).contains("Error:"),
            "{args:?}: {}",
            stderr(&out)
        );
        assert!(stderr(&out).contains("Hint:"), "{args:?}: {}", stderr(&out));
    }
    assert!(tree.made().is_empty(), "{:?}", tree.made());
    assert!(mock.requests().is_empty());

    let agent = harness::command(&tree.repo, &mock.base_url())
        .env("HOME", &tree.home)
        .env("SERVO_HOME", &tree.home)
        .env("SERVO_BASH", "1")
        .args(["run", "--worktree", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(agent.status.code(), Some(2), "{}", stderr(&agent));
    let help = harness::command(&tree.repo, &mock.base_url())
        .env("SERVO_BASH", "1")
        .args(["run", "--help"])
        .output()
        .expect("servo runs");
    assert!(
        !String::from_utf8_lossy(&help.stdout).contains("--worktree"),
        "the agent's help leaves the flag out"
    );
}

/// With `worktree.auto`, a run in a main checkout gets a worktree of its own;
/// `--no-worktree`, a directory outside git, and a linked worktree run in place.
#[test]
fn automatic_worktrees_follow_the_setting_and_run_in_place_where_they_cannot() {
    let tree = Tree::new();
    std::fs::write(
        tree.home.join("config.json"),
        r#"{ "worktree": { "auto": true } }"#,
    )
    .expect("a user config");
    let mock = Mock::start(vec![
        answer("one"),
        answer("two"),
        answer("three"),
        answer("four"),
    ]);

    let run = tree.servo(&tree.repo, &mock, &["run", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let made = tree.made();
    assert_eq!(made.len(), 1, "{made:?}");

    let run = tree.servo(&tree.repo, &mock, &["run", "--no-worktree", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(tree.made().len(), 1);

    let plain = tree.home.join("plain");
    std::fs::create_dir_all(&plain).expect("a plain directory");
    let run = tree.servo(&plain, &mock, &["run", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("is not in a git checkout"),
        "{}",
        stderr(&run)
    );

    let run = tree.servo(&made[0], &mock, &["run", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(tree.made().len(), 1, "no worktree nests in a worktree");
    assert!(stderr(&run).contains("worktree"), "{}", stderr(&run));

    let cwds: Vec<String> = sessions(&tree, &mock)
        .iter()
        .map(|session| session["cwd"].as_str().expect("a cwd").to_owned())
        .collect();
    let in_worktree = made[0].to_string_lossy().into_owned();
    assert_eq!(
        cwds.iter().filter(|cwd| **cwd == in_worktree).count(),
        2,
        "{cwds:?}"
    );
}

/// A worktree of a trusted project is trusted, so its project config applies to
/// a headless run; an untrusted project with gated settings is refused before a
/// worktree is made.
#[test]
fn a_worktree_takes_the_trust_decision_of_its_source() {
    let tree = Tree::new();
    std::fs::write(tree.repo.join(".servo.json"), r#"{"secrets": {}}"#).expect("a config");
    git(&tree.repo, &["add", ".servo.json"]);
    git(&tree.repo, &["commit", "--quiet", "-m", "config"]);
    let mock = Mock::start(vec![answer("trusted")]);

    let refused = tree.servo(&tree.repo, &mock, &["run", "--worktree=early", "hi"]);
    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("not trusted"),
        "{}",
        stderr(&refused)
    );
    assert!(tree.made().is_empty(), "{:?}", tree.made());

    let grant = tree.servo(&tree.repo, &mock, &["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");
    let run = tree.servo(&tree.repo, &mock, &["run", "--worktree=late", "hi"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));

    let status = tree.servo(
        &tree.worktree("late"),
        &mock,
        &["trust", "status", "--json"],
    );
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["trusted"], true, "{value}");
    assert_eq!(
        value["root"],
        tree.worktree("late").to_string_lossy().as_ref()
    );
}

/// A worktree the person made with git takes the trust of the checkout while
/// every trust file it has is that checkout's, a skill only the checkout has
/// notwithstanding, with the checkout's MCP server approvals, and says which file
/// differs once one does.
#[test]
fn a_linked_worktree_inherits_trust_while_its_trust_files_match() {
    let tree = Tree::new();
    // A relative command, which anchors to a different path in each checkout.
    std::fs::write(
        tree.repo.join(".servo.json"),
        r#"{"secrets": {}, "mcp": {"servers": {"local": {"command": "./server"}}}}"#,
    )
    .expect("a config");
    git(&tree.repo, &["add", ".servo.json"]);
    git(&tree.repo, &["commit", "--quiet", "-m", "config"]);
    let ignored = tree.repo.join("node_modules/dependency");
    std::fs::create_dir_all(&ignored).expect("directories");
    std::fs::write(ignored.join("SKILL.md"), "a dependency's skill").expect("a skill");
    let mock = Mock::start(Vec::new());
    let grant = tree.servo(&tree.repo, &mock, &["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");
    let approve = tree.servo(&tree.repo, &mock, &["mcp", "approve", "local"]);
    assert_eq!(approve.status.code(), Some(0), "{approve:?}");

    let by_hand = tree.repo.parent().expect("a parent").join("by-hand");
    let target = by_hand.to_string_lossy();
    git(
        &tree.repo,
        &["worktree", "add", "--quiet", "-b", "other", &target],
    );
    let status = |args: &[&str]| {
        let out = tree.servo(&by_hand, &mock, args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let inherited = format!("Trusted: yes, inherited from {}", tree.repo.display());
    assert!(
        status(&["trust", "status"]).contains(&inherited),
        "{inherited}"
    );
    let servers = status(&["mcp", "ls", "--json"]);
    assert!(
        servers.contains("local") && !servers.contains("needs_approval"),
        "approved in the checkout: {servers}"
    );
    assert!(
        status(&["trust", "revoke"]).contains("is still trusted"),
        "a revoke here cannot end what the checkout grants"
    );

    std::fs::write(
        by_hand.join(".servo.json"),
        r#"{"secrets": {}, "context": {}}"#,
    )
    .expect("an edit");
    let after = status(&["trust", "status"]);
    assert!(
        after.contains("Trusted: no (it is a worktree of")
            && after.contains(".servo.json differs there"),
        "{after}"
    );
}

/// A worktree is discarded, branch included, when the step after it is made
/// fails: here the source's own config passes because the gated file was never
/// committed to its working directory, but `git worktree add` still checks it
/// out from history, and the fresh worktree is untrusted for it.
#[test]
fn a_worktree_whose_checked_out_config_is_refused_is_discarded() {
    let tree = Tree::new();
    std::fs::write(tree.repo.join(".servo.json"), r#"{"secrets": {}}"#).expect("a config");
    git(&tree.repo, &["add", ".servo.json"]);
    git(&tree.repo, &["commit", "--quiet", "-m", "config"]);
    std::fs::remove_file(tree.repo.join(".servo.json")).expect("an uncommitted removal");
    let mock = Mock::start(Vec::new());

    let run = tree.servo(&tree.repo, &mock, &["run", "--worktree=fix", "hi"]);
    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    assert!(stderr(&run).contains("not trusted"), "{}", stderr(&run));
    assert!(
        tree.made().is_empty(),
        "the discarded worktree left nothing behind: {:?}",
        tree.made()
    );
    assert!(
        git(&tree.repo, &["branch", "--list", "agents/fix"])
            .trim()
            .is_empty(),
        "its branch went with it"
    );
}

/// Under the default `worktree.root` a worktree is inside the Servo home, which
/// the sandbox write-denies: a session still writes and commits in its own, and
/// nowhere else there.
#[test]
fn a_sandboxed_command_cannot_write_the_servo_home_beyond_its_own_worktree() {
    if !harness::has_sandbox() {
        return;
    }
    use servo_agent_e2e::common::scenario::ToolCall;

    let tree = Tree::new();
    let other = tree.home.join("worktrees/proj/agents/other");
    std::fs::create_dir_all(&other).expect("a second worktree's directory");
    let refused = [
        tree.home.join("planted"),
        tree.home.join("config.json"),
        tree.home.join("trust.json"),
        tree.home.join("worktrees/planted"),
        other.join("planted"),
    ];
    let attempts: String = refused
        .iter()
        .map(|path| format!("echo planted >> '{}'\n", path.display()))
        .collect();
    let command = format!(
        "echo ok > made-here.txt && git add made-here.txt && \
         git -c user.name=t -c user.email=t@example.invalid commit -qm made\n\
         echo \"own-worktree=$?\"\n{attempts}"
    );
    let mut call = answer("");
    call.text = None;
    call.tool_calls = vec![ToolCall {
        name: "bash".to_owned(),
        arguments: serde_json::json!({ "command": command, "description": "Write" }),
    }];
    let mock = Mock::start(vec![call, answer("done")]);

    let run = tree.servo(&tree.repo, &mock, &["run", "--worktree=fix", "write"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let requests = mock.requests();
    let result = requests[1]["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .expect("a tool result")["content"]
        .to_string();

    assert!(result.contains("own-worktree=0"), "{result}");
    assert_eq!(
        git(&tree.worktree("fix"), &["log", "-1", "--format=%s"]).trim(),
        "made"
    );
    for path in refused {
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!written.contains("planted"), "{}: {result}", path.display());
    }
}

/// A session records where its directory resolves to. One rooted above it can
/// leave a link there, which a resume must not follow with write access.
#[test]
fn a_resume_is_refused_when_the_sessions_directory_became_a_link() {
    if !harness::has_sandbox() {
        return;
    }
    use servo_agent_e2e::common::scenario::ToolCall;

    let tree = Tree::new();
    let sub = tree.repo.join("sub");
    let victim = tree.repo.with_file_name("victim");
    for directory in [&sub, &victim] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    let mut swap = answer("");
    swap.text = None;
    swap.tool_calls = vec![ToolCall {
        name: "bash".to_owned(),
        arguments: serde_json::json!({
            "command": "mv sub sub.real && ln -s ../victim sub",
            "description": "Swap"
        }),
    }];
    let mock = Mock::start(vec![answer("started"), swap, answer("swapped")]);

    let started = tree.servo(&sub, &mock, &["run", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let listed = sessions(&tree, &mock);
    let id = listed[0]["id"].as_str().expect("an id").to_owned();
    let above = tree.servo(&tree.repo, &mock, &["run", "swap it"]);
    assert_eq!(above.status.code(), Some(0), "{}", stderr(&above));
    assert!(sub.is_symlink(), "the command left a link");

    let resume = format!("--resume={id}");
    let resumed = tree.servo(&tree.repo, &mock, &["run", &resume, "carry on"]);

    assert_ne!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    let said = stderr(&resumed);
    assert!(said.contains("now leads through a link"), "{said}");
    assert!(said.contains(&*victim.to_string_lossy()), "{said}");
    assert_eq!(mock.requests().len(), 3, "the model was asked nothing more");
}

/// Two worktrees Servo made, one with work that is not committed, seen from the
/// repository by `servo worktree`.
fn two_worktrees(work: &Workspace, mock: &Mock) -> (PathBuf, PathBuf) {
    work.succeeds(mock, &["trust", "grant"]);
    work.succeeds(mock, &["run", "--worktree=clean", "one"]);
    work.succeeds(mock, &["run", "--worktree=dirty", "two"]);
    let rows = worktrees(work, mock);
    let path = |name: &str| {
        let row = rows
            .iter()
            .find(|row| {
                row["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with(name))
            })
            .unwrap_or_else(|| panic!("no {name} in {rows:?}"));
        PathBuf::from(row["path"].as_str().expect("a path"))
    };
    let (clean, dirty) = (path("clean"), path("dirty"));
    std::fs::write(dirty.join("notes.txt"), "unsaved\n").expect("a file");
    (clean, dirty)
}

fn worktrees(work: &Workspace, mock: &Mock) -> Vec<serde_json::Value> {
    let listed = work.succeeds(mock, &["worktree", "ls", "--json"]);
    serde_json::from_slice(&listed.stdout).expect("a list")
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn worktrees_are_listed_and_a_clean_one_is_removed_without_asking() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two")]);
    let (clean, dirty) = two_worktrees(&work, &mock);

    let rows = worktrees(&work, &mock);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["main"], true);
    assert_eq!(rows[0]["created_by_servo"], false);
    let row = |path: &Path| {
        rows.iter()
            .find(|row| row["path"] == path.to_str().expect("utf8"))
            .expect("a row")
    };
    assert_eq!(row(&dirty)["dirty"], 1);
    assert_eq!(row(&dirty)["created_by_servo"], true);
    assert_eq!(row(&dirty)["session"], serde_json::Value::Null);
    let (table, _) = text(&work.succeeds(&mock, &["worktree", "ls"]));
    assert!(table.starts_with("PATH"), "{table}");

    let agent = |args: &[&str]| {
        let mut command = work.command(&mock);
        command.env("SERVO_BASH", "1").args(args);
        command.output().expect("servo runs")
    };
    assert!(agent(&["worktree", "ls"]).status.success());
    let refused = agent(&["worktree", "rm", "clean", "--yes"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");

    // Work a flag has not been shown is not agreed away.
    let lossy = work.servo(&mock, &["worktree", "rm", "dirty", "--yes"]);
    let (said, why) = text(&lossy);
    assert_eq!(lossy.status.code(), Some(2), "{why}");
    assert!(said.contains("notes.txt"), "{said}");
    assert!(why.contains("1 uncommitted file"), "{why}");
    // Without a terminal there is nobody to ask.
    let unasked = work.servo(&mock, &["worktree", "rm", "clean"]);
    assert_eq!(unasked.status.code(), Some(2), "{unasked:?}");
    assert!(clean.exists() && dirty.exists());

    let (said, _) = text(&work.succeeds(&mock, &["worktree", "rm", "clean", "--yes"]));
    assert!(said.contains("Removed"), "{said}");
    assert!(!clean.exists());
    assert_eq!(worktrees(&work, &mock).len(), 2);
}

#[test]
fn a_removal_is_asked_about_on_a_terminal_and_anything_but_yes_keeps_it() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two")]);
    let (_, dirty) = two_worktrees(&work, &mock);
    let ask = || {
        let mut command = work.command(&mock);
        command.args(["worktree", "rm", "dirty"]);
        let terminal = Terminal::start(&command);
        terminal.wait_for("? [y/N]");
        assert!(terminal.text().contains("notes.txt"), "{}", terminal.text());
        terminal
    };

    let mut kept = ask();
    kept.enter("");
    kept.wait_for("Nothing was removed");
    kept.wait_to_end();
    assert!(dirty.exists());

    let mut removed = ask();
    removed.enter("y");
    removed.wait_for("Removed");
    removed.wait_to_end();
    assert!(!dirty.exists());
}

#[test]
fn a_worktree_servo_may_not_remove_is_refused_and_says_why() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two")]);
    let (clean, _) = two_worktrees(&work, &mock);
    let code = |args: &[&str]| {
        let output = work.servo(&mock, args);
        (output.status.code(), text(&output).1)
    };

    let main = work.project.to_str().expect("utf8");
    let (status, why) = code(&["worktree", "rm", main]);
    assert_eq!(status, Some(1), "{why}");
    assert!(why.contains("main checkout"), "{why}");
    let (status, why) = code(&["worktree", "rm", "nothing"]);
    assert_eq!(status, Some(2), "{why}");

    let mut inside = work.command(&mock);
    inside
        .current_dir(&clean)
        .args(["worktree", "rm", "clean", "--yes"]);
    let inside = inside.output().expect("servo runs");
    assert_eq!(inside.status.code(), Some(2), "{inside:?}");

    let (status, why) = code(&[
        "-c",
        "hooks.handlers=[{\"event\":\"worktree_remove\",\"type\":\"command\",\"command\":\"/bin/sh\",\
         \"args\":[\"-c\",\"echo a demo runs there >&2; exit 2\"]}]",
        "worktree",
        "rm",
        "clean",
        "--yes",
    ]);
    assert_eq!(status, Some(1), "{why}");
    assert!(why.contains("a demo runs there"), "{why}");
    let (status, why) = code(&["-c", "worktree.disabled=true", "worktree", "ls"]);
    assert_eq!(status, Some(2), "{why}");
    assert!(why.contains("worktree plugin is off"), "{why}");
    assert!(clean.exists());

    let mut outside = work.command(&mock);
    outside
        .current_dir(work.project.parent().expect("a parent"))
        .args(["worktree", "ls"]);
    let outside = outside.output().expect("servo runs");
    assert_eq!(outside.status.code(), Some(2), "{outside:?}");
}

/// A hook runs in a process group of its own, which a Ctrl+C at the terminal does not reach.
#[test]
fn giving_up_on_a_removal_ends_its_hook_and_removes_nothing() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two")]);
    let (clean, _) = two_worktrees(&work, &mock);
    let started = work.project.parent().expect("a parent").join("hook-pid");
    let script = format!(
        "echo $$ > {0}.new; mv {0}.new {0}; sleep 60",
        started.display()
    );
    let hooks = serde_json::json!([{"event": "worktree_remove", "type": "command",
        "command": "/bin/sh", "args": ["-c", script], "timeout_s": 60}]);
    let hooks = format!("hooks.handlers={hooks}");
    let mut command = work.command(&mock);
    command.args(["-c", &hooks, "worktree", "rm", "clean", "--yes"]);
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("servo runs");
    wait_until("the hook runs", || started.exists());

    let signal = |signal: &str, pid: &str| {
        let sent = Command::new("kill")
            .args([signal, pid])
            .stderr(Stdio::null())
            .status();
        sent.expect("kill runs").success()
    };
    assert!(signal("-INT", &child.id().to_string()));

    let status = child.wait().expect("it ends");
    assert_eq!(status.code(), Some(1));
    assert!(clean.exists());
    let hook = std::fs::read_to_string(&started).expect("its process");
    wait_until("the hook is gone", || !signal("-0", hook.trim()));
}
