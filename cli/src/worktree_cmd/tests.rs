use std::path::PathBuf;

use super::*;
use crate::bare_hooks::tests::configured;
use crate::worktree::testing::{git_in, repository};

fn entry(path: &str, main: bool) -> git::Entry {
    git::Entry {
        path: PathBuf::from(path),
        branch: None,
        head: None,
        main,
        bare: false,
        locked: None,
    }
}

fn entries() -> Vec<git::Entry> {
    vec![
        entry("/nowhere/repo", true),
        entry("/nowhere/trees/agents/quiet-otter", false),
        entry("/nowhere/elsewhere/quiet-otter", false),
        entry("/nowhere/elsewhere/twin", false),
        entry("/nowhere/other/twin", false),
    ]
}

fn under_trees(entry: &git::Entry) -> bool {
    entry.path.starts_with("/nowhere/trees")
}

fn picked(asked: &str) -> Result<PathBuf, String> {
    chosen(&entries(), Path::new("/nowhere"), asked, under_trees)
        .map(|entry| entry.path.clone())
        .map_err(|fail| fail.message())
}

#[test]
fn a_worktree_is_named_by_its_path_or_the_end_of_it() {
    let drawn = Ok(PathBuf::from("/nowhere/trees/agents/quiet-otter"));
    assert_eq!(picked("agents/quiet-otter"), drawn);
    assert_eq!(picked("/nowhere/trees/agents/quiet-otter"), drawn);
    // Servo's own wins over another checkout with the same folder name.
    assert_eq!(picked("quiet-otter"), drawn);
    assert_eq!(picked("repo"), Ok(PathBuf::from("/nowhere/repo")));
}

#[test]
fn a_name_that_fits_none_or_several_is_refused() {
    let none = picked("otter").expect_err("half a folder name is no name");
    assert!(none.contains("no worktree named otter"), "{none}");
    let several = picked("twin").expect_err("two fit");
    assert!(several.contains("more than one"), "{several}");
    assert!(several.contains("/nowhere/other/twin"), "{several}");
}

/// A repository `proj` with one commit, and one worktree Servo made in it on the
/// branch `agents/fix`.
struct Repository {
    _temp: tempfile::TempDir,
    base: PathBuf,
    made: PathBuf,
    context: Context,
}

fn repository_with_a_worktree() -> Repository {
    let temp = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let repo = base.join("proj");
    repository(&repo, false);
    let env = [("HOME".to_owned(), base.display().to_string())].into();
    let worktrees = Worktrees::read(&Default::default(), true, &env, Some(base.join("state")))
        .expect("settings");
    let made = worktrees
        .create(&repo, Some("fix"))
        .expect("created")
        .created
        .path;
    let context = Context {
        cwd: repo,
        home: Some(base.clone()),
        worktrees,
        store: SessionStore::new(base.join("state")),
        hooks: configured(&[]),
    };
    Repository {
        _temp: temp,
        base,
        made,
        context,
    }
}

impl Repository {
    fn listed(&self, json: bool) -> String {
        let mut out = Vec::new();
        assert_eq!(ls(&self.context, json, &mut out).expect("listed"), 0);
        String::from_utf8(out).expect("utf8")
    }

    /// `worktree rm <name>` with `answer` typed at the question, if there is a
    /// terminal to ask on.
    fn remove(&self, name: &str, yes: bool, answer: Option<&str>) -> Result<u8, String> {
        let mut typed = answer.map(|answer| {
            let answer = answer.to_owned();
            move |_: &str| Ok(answer.clone())
        });
        let ask = typed.as_mut().map(|ask| ask as Ask<'_>);
        rm(&self.context, name, yes, ask).map_err(|fail| fail.message())
    }
}

#[test]
fn a_listing_says_which_worktrees_servo_made_and_what_they_hold() {
    let repo = repository_with_a_worktree();
    fs::write(repo.made.join("new"), "text").expect("a file");

    let table = repo.listed(false);
    assert!(table.contains("~/proj (main)"), "{table}");
    let row = table.lines().find(|line| line.contains("agents/fix"));
    let words: Vec<&str> = row.expect("its row").split_whitespace().collect();
    assert_eq!(words[words.len() - 4..], ["yes", "-", "1", "0"], "{table}");

    let rows: serde_json::Value = serde_json::from_str(&repo.listed(true)).expect("json");
    assert_eq!(rows[0]["main"], true);
    assert_eq!(rows[0]["created_by_servo"], false);
    assert_eq!(rows[1]["created_by_servo"], true);
    assert_eq!(rows[1]["dirty"], 1);
    assert_eq!(rows[1]["session"], serde_json::Value::Null);
}

#[test]
fn a_folder_outside_git_has_no_worktrees() {
    let mut repo = repository_with_a_worktree();
    repo.context.cwd = repo.base.clone();

    let refused = ls(&repo.context, false, &mut Vec::new()).expect_err("no repository");

    assert!(!refused.message().is_empty());
}

#[test]
fn a_clean_worktree_goes_with_yes_or_an_answer_and_stays_without_one() {
    let repo = repository_with_a_worktree();
    let why = repo
        .remove("agents/fix", false, None)
        .expect_err("no terminal");
    assert!(why.contains("no terminal"), "{why}");
    assert_eq!(repo.remove("agents/fix", false, Some("n\n")), Ok(0));
    assert!(repo.made.exists(), "no was the answer");
    assert_eq!(repo.remove("agents/fix", false, Some("Yes\n")), Ok(0));
    assert!(!repo.made.exists());

    let repo = repository_with_a_worktree();
    assert_eq!(repo.remove("agents/fix", true, None), Ok(0));
    assert!(!repo.made.exists());
}

#[test]
fn uncommitted_work_goes_only_to_an_answer_and_only_as_it_was_read() {
    let repo = repository_with_a_worktree();
    fs::write(repo.made.join("new"), "text").expect("a file");
    let why = repo
        .remove("agents/fix", true, None)
        .expect_err("a flag cannot agree");
    assert!(why.contains("would delete"), "{why}");

    // A file made while the question waits is not one the person agreed to lose.
    let late = repo.made.join("late");
    let mut answer = |_: &str| {
        fs::write(&late, "text").expect("a file");
        Ok("y".to_owned())
    };
    let ask: Ask<'_> = &mut answer;
    let code = rm(&repo.context, "agents/fix", false, Some(ask)).map_err(|fail| fail.message());
    assert_eq!(code, Ok(1));
    assert!(late.exists());

    assert_eq!(repo.remove("agents/fix", false, Some("y")), Ok(0));
    assert!(!repo.made.exists());
}

#[test]
fn an_answer_that_cannot_be_read_removes_nothing() {
    let repo = repository_with_a_worktree();
    let mut broken = |_: &str| Err(io::Error::other("closed"));
    let ask: Ask<'_> = &mut broken;

    let why = rm(&repo.context, "agents/fix", false, Some(ask)).expect_err("unread");

    assert!(
        why.message().contains("could not be read"),
        "{}",
        why.message()
    );
    assert!(repo.made.exists());
}

#[test]
fn what_servo_does_not_remove_is_left_where_it_is() {
    let mut repo = repository_with_a_worktree();
    let theirs = repo.base.join("theirs");
    let made = repo.made.display().to_string();
    let project = repo.context.cwd.clone();
    let theirs_path = theirs.display().to_string();
    git_in(
        &project,
        &["worktree", "add", "--quiet", "-b", "mine", &theirs_path],
    );

    assert_eq!(repo.remove("proj", true, None), Ok(1), "the main checkout");
    assert_eq!(repo.remove("theirs", true, None), Ok(1), "not Servo's");

    git_in(
        &project,
        &["worktree", "lock", "--reason", "on a stick", &made],
    );
    assert_eq!(repo.remove("agents/fix", true, None), Ok(1), "locked");
    git_in(&project, &["worktree", "unlock", &made]);

    repo.context.cwd = repo.made.clone();
    let why = repo
        .remove("agents/fix", true, None)
        .expect_err("standing in it");
    assert!(why.contains("you are in"), "{why}");
    assert!(repo.made.exists());
    assert!(theirs.exists());
}

#[test]
fn a_hook_is_asked_after_the_answer_and_can_keep_the_worktree() {
    let mut repo = repository_with_a_worktree();
    let told = repo.base.join("told");
    let script = format!("cat > {}; echo in use >&2; exit 2", told.display());
    repo.context.hooks = configured(&[&script]);

    assert_eq!(repo.remove("agents/fix", false, Some("n")), Ok(0));
    assert!(!told.exists(), "no was the answer");
    assert_eq!(repo.remove("agents/fix", false, Some("y")), Ok(1));
    assert!(repo.made.exists());

    let told: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(told).expect("read")).expect("json");
    assert_eq!(told["hook_event_name"], "worktree_remove");
    assert_eq!(told["path"], repo.made.display().to_string());
    assert_eq!(told["branch"], "agents/fix");
    assert_eq!(told["cwd"], repo.context.cwd.display().to_string());
    assert!(told["root"].is_string(), "{told}");
    assert!(told.get("session_id").is_none(), "{told}");

    // One that fails has no say.
    repo.context.hooks = configured(&["exit 1", "exit 0"]);
    assert_eq!(repo.remove("agents/fix", true, None), Ok(0));
    assert!(!repo.made.exists());
}

#[test]
fn work_that_a_hook_leaves_in_the_worktree_is_not_deleted() {
    for force in [false, true] {
        let mut repo = repository_with_a_worktree();
        if force {
            fs::write(repo.made.join("new"), "text").expect("a file");
        }
        let late = repo.made.join("late");
        repo.context.hooks = configured(&[&format!("echo text > {}", late.display())]);

        assert_eq!(repo.remove("agents/fix", false, Some("y")), Ok(1));
        assert!(late.exists());
    }
}
