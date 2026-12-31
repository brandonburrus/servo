use std::path::Path;

use super::*;
use crate::config::{LoadedConfig, Sources};

/// A trusted repository with config, an agent and a skill, and a linked worktree of it with
/// nothing of its own.
struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        let project = Self(tempfile::tempdir().expect("temp dir"));
        let (main, worktree) = (project.main(), project.worktree());
        let admin = main.join(".git/worktrees/wt");
        write(&admin.join("commondir"), "../..\n");
        let pointer = worktree.join(".git");
        write(&admin.join("gitdir"), &pointer.display().to_string());
        write(&pointer, &format!("gitdir: {}\n", admin.display()));
        write(&main.join(".servo.json"), "{}");
        write(&main.join("sub/.servo.json"), "{}");
        write(&main.join(".claude/agents/one.md"), "an agent");
        write(&main.join(".agents/skills/known/SKILL.md"), "a skill");
        write(&project.home().join("config.json"), "{}");
        project.grant();
        project
    }

    fn main(&self) -> PathBuf {
        self.0.path().join("main")
    }

    fn worktree(&self) -> PathBuf {
        self.0.path().join("wt")
    }

    fn home(&self) -> PathBuf {
        self.0.path().join("home")
    }

    fn store(&self) -> TrustStore {
        TrustStore::at(self.home().join(TRUST_FILE))
    }

    fn known(&self) -> KnownFiles {
        KnownFiles::beside(&self.store())
    }

    fn grant(&self) {
        let content = ProjectContent::resolve(&self.main()).expect("content");
        self.store().grant(&content).expect("granted");
    }

    /// Have an earlier start in `cwd` leave its list.
    fn list(&self, cwd: &Path) {
        self.slow(cwd).finish();
        assert!(self.has_list(cwd), "it made a list");
    }

    fn slow(&self, cwd: &Path) -> PendingSearch {
        PendingSearch::after_a_slow_start(self.store(), cwd).expect("a search")
    }

    fn sources(&self, cwd: &Path) -> Sources {
        Sources::new(cwd)
            .with_user_config(self.home().join("config.json"))
            .with_env("SERVO_HOME", self.home().to_str().expect("utf8"))
    }

    /// Start a terminal in `cwd`.
    fn start(&self, cwd: &Path) -> Start {
        self.read(self.sources(cwd).of_a_start())
    }

    fn read(&self, mut sources: Sources) -> Start {
        let roots = [self.main(), self.worktree()];
        let before = roots.each_ref().map(|root| project_walks(root));
        // A refusal is held as well.
        let _ = LoadedConfig::read_reviewed(&mut sources);
        let after = roots.each_ref().map(|root| project_walks(root));
        Start {
            searched: (after[0] - before[0], after[1] - before[1]),
            is_trusted: sources.review().expect("a review").is_trusted(),
            sources,
        }
    }

    /// Whether the next start in `cwd` would find a list that nobody uses.
    fn has_list(&self, cwd: &Path) -> bool {
        let root = ProjectRoot::resolve(cwd).expect("a root");
        let lists = self.known().read();
        let list = lists.projects.get(root.as_path());
        list.is_some_and(|list| matches!(list, List::Known(_)))
    }

    fn entry(&self, cwd: &Path) -> Option<List> {
        let root = ProjectRoot::resolve(cwd).expect("a root");
        self.known().read().projects.remove(root.as_path())
    }
}

struct Start {
    /// How often the main checkout and the worktree were searched in full.
    searched: (usize, usize),
    is_trusted: bool,
    sources: Sources,
}

impl Start {
    fn search(&self) -> PendingSearch {
        self.sources.pending_search().expect("a search to finish")
    }

    fn outcome(&self) -> ((usize, usize), bool) {
        (self.searched, self.is_trusted)
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, text).expect("written");
}

#[test]
fn a_start_with_a_list_searches_the_project_once_it_is_ready() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);

    let start = project.start(&main);
    assert_eq!(start.outcome(), ((0, 0), true));
    assert!(!project.has_list(&main), "it is in use");

    let before = project_walks(&main);
    start.search().finish();
    assert_eq!(project_walks(&main) - before, 1);
    assert!(project.has_list(&main));
    assert_eq!(project.start(&main).outcome(), ((0, 0), true));
}

/// The process that opens the session is handed the list, and claims nothing.
#[test]
fn the_process_of_the_session_uses_the_same_list() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let walk = project.start(&main).sources.walk();
    assert!(walk.is_kept());
    let json = serde_json::to_string(&walk).expect("JSON");
    let handed = || {
        project
            .sources(&main)
            .with_walk(serde_json::from_str(&json).expect("a walk"))
    };

    let there = project.read(handed());
    assert_eq!(there.outcome(), ((0, 0), true));
    assert!(there.sources.pending_search().is_none());

    // What the list cannot say yes to is searched there too.
    write(&main.join(".servo.json"), r#"{"tui": {}}"#);
    assert_eq!(project.read(handed()).outcome(), ((1, 0), false));
}

#[test]
fn a_worktree_claims_the_list_of_the_main_checkout_too() {
    let project = Project::new();
    let (main, worktree) = (project.main(), project.worktree());
    project.list(&worktree);
    assert!(project.has_list(&main), "both were searched");

    let start = project.start(&worktree);
    assert_eq!(start.outcome(), ((0, 0), true));
    assert!(!project.has_list(&main) && !project.has_list(&worktree));
    assert_eq!(project.start(&main).outcome(), ((1, 0), true));

    start.search().finish();
    assert!(project.has_list(&main) && project.has_list(&worktree));

    // With the main checkout's in use, the worktree's is of no use alone.
    let _in_use = project.start(&main);
    assert_eq!(project.start(&worktree).outcome(), ((1, 1), true));
    assert!(
        project.has_list(&worktree),
        "and it is not claimed for nothing"
    );
}

#[test]
fn a_changed_main_checkout_ends_the_trust_of_its_worktree() {
    let project = Project::new();
    project.list(&project.worktree());
    write(&project.main().join("sub/.servo.json"), r#"{"tui": {}}"#);
    let start = project.start(&project.worktree());
    assert_eq!(start.outcome(), ((1, 1), false));
}

/// What this start opens, or was trusted by its content, is asked about before it opens.
#[test]
fn what_changed_where_a_start_looks_is_asked_about_at_once() {
    for (path, text) in [
        (".servo.json", Some(r#"{"tui": {}}"#)),
        ("sub/.servo.json", Some(r#"{"tui": {}}"#)),
        ("sub/.servo.json", None),
        (".claude/agents/one.md", Some("another agent")),
        (".claude/agents/two.md", Some("a new agent")),
        (".agents/skills/new/SKILL.md", Some("a new skill")),
        ("deep/.servo.json", Some("{}")),
    ] {
        let project = Project::new();
        let cwd = project.main().join("deep");
        fs::create_dir_all(&cwd).expect("a folder to work in");
        project.list(&cwd);
        let path = project.main().join(path);
        match text {
            Some(text) => write(&path, text),
            None => fs::remove_file(&path).expect("removed"),
        }
        let start = project.start(&cwd);
        assert_eq!(start.outcome(), ((1, 0), false), "{}", path.display());
        assert!(start.sources.pending_search().is_none());
        assert!(!project.has_list(&cwd));
    }
}

/// A walk leaves out a link to a folder above it, and finds the skill where that is.
#[test]
fn a_new_skill_that_is_opened_through_a_link_upwards_is_asked_about_at_once() {
    let project = Project::new();
    let main = project.main();
    std::os::unix::fs::symlink("..", main.join(".claude/skills")).expect("a link");
    write(&main.join("tools/SKILL.md"), "a skill");
    project.grant();
    project.list(&main);
    let start = project.start(&main);
    assert_eq!(start.outcome(), ((0, 0), true), "the one there is known");
    start.search().finish();

    write(&main.join("more/SKILL.md"), "a skill");

    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}

#[test]
fn a_changed_skill_that_is_trusted_by_name_needs_no_search() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    write(&main.join(".agents/skills/known/SKILL.md"), "edited");
    assert_eq!(project.start(&main).outcome(), ((0, 0), true));
}

/// A new workflow leaves the project trusted, so the list may not hide that it is new: whoever
/// starts it is asked.
#[test]
fn a_new_workflow_has_the_start_search_and_is_not_trusted_yet() {
    let project = Project::new();
    let main = project.main();
    write(
        &main.join(".servo/workflows/known/WORKFLOW.md"),
        "a workflow",
    );
    project.grant();
    project.list(&main);
    write(
        &main.join(".servo/workflows/known/WORKFLOW.md"),
        "edited, and trusted by name",
    );
    write(&main.join(".servo/workflows/new/WORKFLOW.md"), "another");

    let start = project.start(&main);

    assert_eq!(start.outcome(), ((1, 0), true));
    let review = start.sources.review().expect("a review");
    let trusted: Vec<_> = review.workflows().iter().collect();
    assert_eq!(trusted, ["known"]);
}

/// A start with a list says the same of the workflows as one that searches.
#[test]
fn a_start_with_a_list_knows_the_trusted_workflows() {
    let project = Project::new();
    let main = project.main();
    write(
        &main.join(".servo/workflows/known/WORKFLOW.md"),
        "a workflow",
    );
    project.grant();
    project.list(&main);

    let start = project.start(&main);

    assert_eq!(start.outcome(), ((0, 0), true));
    let review = start.sources.review().expect("a review");
    assert!(review.workflows().contains("known"));
}

#[test]
fn a_new_file_elsewhere_is_asked_about_by_the_next_start() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    write(&main.join("other/.servo.json"), "{}");

    let start = project.start(&main);
    assert_eq!(start.outcome(), ((0, 0), true));
    start.search().finish();

    assert!(project.entry(&main).is_none(), "the list is gone");
    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}

/// Quitting early, or a crash, can put the question off by one start and no more.
#[test]
fn a_search_that_never_ended_has_the_next_start_search() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    write(&main.join("other/.servo.json"), "{}");
    assert!(project.start(&main).is_trusted);
    for _ in 0..2 {
        assert_eq!(project.start(&main).outcome(), ((1, 0), false));
    }
}

#[test]
fn a_crash_after_any_write_leaves_no_list_to_use() {
    let project = Project::new();
    let main = project.main();
    let root = ProjectRoot::resolve(&main).expect("a root");
    // After the claim of a first search, with no list there yet.
    let claim = project.known().claim_anew(vec![root.clone()]);
    assert!(claim.is_some() && !project.has_list(&main));
    assert_eq!(project.start(&main).searched, (1, 0));
    // After the claim of a start, and of the search that replaced it.
    project.list(&main);
    assert!(project.known().claim(&root).is_some());
    assert_eq!(project.start(&main).searched, (1, 0));
    assert!(project.known().claim_anew(vec![root]).is_some());
    assert_eq!(project.start(&main).searched, (1, 0));
    // After the write that ends one, which is a list as whole as any.
    project.list(&main);
    assert_eq!(project.start(&main).searched, (0, 0));
}

/// Every start of a project that is quick to search would search it, for want of a list that
/// no search of it ever makes.
#[test]
fn a_quick_start_that_could_not_use_a_list_lets_go_of_it() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    // What the list cannot say yes to has the start search.
    write(&main.join(".servo.json"), r#"{"tui": {}}"#);
    assert_eq!(project.start(&main).searched, (1, 0));
    assert!(project.entry(&main).is_none());
}

#[test]
fn a_search_with_nothing_of_its_own_leaves_the_file_of_another_version() {
    let project = Project::new();
    let main = project.main();
    let known = project.known();
    let root = ProjectRoot::resolve(&main).expect("a root");
    let claim = known.claim_anew(vec![root]).expect("claimed");
    let other = r#"{"servo":"0.0.1","projects":{}}"#;
    fs::write(&known.path, other).expect("written");
    known.settle(&claim, None);
    assert_eq!(fs::read_to_string(&known.path).expect("there"), other);
}

/// The slow search read a folder before the new file was in it, and ends last.
#[test]
fn a_search_that_was_overtaken_leaves_no_list() {
    for has_list in [true, false] {
        let project = Project::new();
        let main = project.main();
        let known = project.known();
        if has_list {
            project.list(&main);
        }
        let root = ProjectRoot::resolve(&main).expect("a root");
        let slow = known.claim_anew(vec![root]).expect("claimed");
        let content = ProjectContent::resolve(&main).expect("content");
        let old = project.store().review(content).expect("a review");
        write(&main.join("other/.servo.json"), "{}");

        PendingSearch::anew(project.store(), old.content.root.clone(), old.roots()).finish();
        assert!(project.entry(&main).is_none(), "it is not trusted any more");
        known.settle(&slow, Some(&old));

        assert!(project.entry(&main).is_none(), "{has_list}");
        assert_eq!(project.start(&main).outcome(), ((1, 0), false));
    }
}

/// The same between a start that uses the list and a search that began after it.
#[test]
fn a_start_that_lost_its_claim_changes_nothing() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let first = project.start(&main);
    let second = project.slow(&main);
    let claim = project
        .known()
        .claim_anew(first_roots(&second))
        .expect("claimed");

    first.search().finish();

    let entry = project.entry(&main).expect("still claimed");
    assert_eq!(entry.mark(), Some(&claim.mark));
}

fn first_roots(search: &PendingSearch) -> Vec<ProjectRoot> {
    match &search.claimed {
        Claimed::Not(roots) => roots.clone(),
        Claimed::Already(claim) => claim.roots.clone(),
    }
}

#[test]
fn a_claim_that_cannot_be_written_has_the_start_search() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let lock = lock_beside(&project.home().join(TRUST_FILES_FILE));
    let held = fs::File::open(&lock).expect("the lock");
    let held = lock_exclusive(held, Duration::ZERO).expect("locked");
    assert_eq!(project.start(&main).outcome(), ((1, 0), true));
    drop(held);
    assert!(project.has_list(&main), "it was not touched");
}

#[test]
fn a_list_that_no_search_can_have_made_is_not_used() {
    let project = Project::new();
    let main = project.main();
    let root = ProjectRoot::resolve(&main).expect("a root");
    let path = project.home().join(TRUST_FILES_FILE);
    let list = |files: &str, version: &str| {
        let root = root.as_path().display();
        format!(
            r#"{{"servo": "{version}", "projects": {{"{root}": {{"files": {files}, "checkout": null, "mark": null}}}}}}"#
        )
    };
    let now = env!("CARGO_PKG_VERSION");
    for text in [
        "{nope".to_owned(),
        list("[]", "0.0.1"),
        list(r#"["../other/.servo.json"]"#, now),
        list(r#"["/etc/passwd"]"#, now),
        // Without the config and the agent it was trusted with, or a skill it opens.
        list("[]", now),
        list(
            r#"[".claude/agents/one.md", ".servo.json", "sub/.servo.json"]"#,
            now,
        ),
        list(
            r#"[".agents/skills/known/SKILL.md", ".claude/agents/one.md", ".servo.json"]"#,
            now,
        ),
    ] {
        fs::write(&path, &text).expect("a list");
        assert_eq!(project.start(&main).outcome(), ((1, 0), true), "{text}");
    }
}

#[test]
fn a_known_file_that_is_a_pipe_now_does_not_hold_the_start() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let config = main.join("sub/.servo.json");
    fs::remove_file(&config).expect("removed");
    nix::unistd::mkfifo(&config, nix::sys::stat::Mode::S_IRWXU).expect("a pipe");
    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}

#[test]
fn config_that_has_a_plugin_look_elsewhere_has_every_start_search() {
    let dirs = r#"{"skills": {"project_dirs": ["tools"]}}"#;
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let handed = project.start(&main).sources.walk();
    project.list(&main);

    write(&project.home().join("config.json"), dirs);
    let start = project.start(&main);
    assert_eq!(start.outcome(), ((1, 0), true));
    assert!(start.sources.pending_search().is_none());
    let there = project.sources(&main).with_walk(handed);
    assert_eq!(project.read(there).searched, (1, 0));

    write(&project.home().join("config.json"), "{}");
    let named = crate::config::Override {
        key: vec!["agents".to_owned(), "project_dirs".to_owned()],
        value: serde_json::json!(["tools"]),
    };
    let sources = project.sources(&main).with_override(named).of_a_start();
    assert_eq!(project.read(sources).searched, (1, 0));

    write(&main.join(".servo.json"), dirs);
    project.grant();
    project.list(&main);
    assert_eq!(project.start(&main).outcome(), ((1, 0), true));
    assert!(project.has_list(&main), "none of them claimed it");
}

/// Folders that a plugin looks in anyway leave nothing for a search to find.
#[test]
fn config_that_names_the_default_folders_uses_the_list() {
    let project = Project::new();
    let main = project.main();
    let config = project.home().join("config.json");
    for (plugin, dirs, searches) in [
        ("skills", r#"[".claude/skills", ".github/skills"]"#, 0),
        ("agents", r#"[".servo/agents"]"#, 0),
        ("skills", "[]", 0),
        // Not a folder that this plugin looks in, or not spelled as the default is.
        ("skills", r#"[".claude/skills", "tools"]"#, 1),
        ("skills", r#"[".claude/agents"]"#, 1),
        ("skills", r#"["./.claude/skills"]"#, 1),
        ("skills", r#"[".Claude/skills"]"#, 1),
        ("agents", r#"["sub/.claude/agents"]"#, 1),
        ("other", r#"[".claude/skills"]"#, 1),
    ] {
        write(&config, "{}");
        project.list(&main);
        write(
            &config,
            &format!(r#"{{"{plugin}": {{"project_dirs": {dirs}}}}}"#),
        );
        let start = project.start(&main);
        assert_eq!(start.outcome(), ((searches, 0), true), "{plugin} {dirs}");
    }

    // One that is new there is still asked about before anything loads.
    write(
        &config,
        r#"{"skills": {"project_dirs": [".claude/skills"]}}"#,
    );
    project.list(&main);
    let skill = "---\nname: new\ndescription: new\n---\n";
    write(&main.join(".claude/skills/new/SKILL.md"), skill);
    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}

/// An answer to the trust question, and every read that is not of a start.
#[test]
fn only_a_start_uses_a_list() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let answered = project.sources(&main).of_a_start().searched_in_full();
    for sources in [project.sources(&main), answered] {
        assert_eq!(project.read(sources).outcome(), ((1, 0), true));
        assert!(project.has_list(&main));
    }
}

#[test]
fn a_list_without_its_project_is_dropped() {
    let project = Project::new();
    project.list(&project.main());
    let gone = PathBuf::from("/no/such/project");
    project
        .known()
        .change(START_PATIENCE, atomic_write, |lists| {
            lists
                .projects
                .insert(gone.clone(), List::Searching(String::new()));
            Some(())
        });
    project.list(&project.main());
    assert!(!project.known().read().projects.contains_key(&gone));
}

/// Once a start has asked, so does the next one, whatever had the first search in full.
#[test]
fn a_start_that_asks_leaves_no_list() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    write(&main.join("other/.servo.json"), "{}");
    let dirs = crate::config::Override {
        key: vec!["skills".to_owned(), "project_dirs".to_owned()],
        value: serde_json::json!(["tools"]),
    };
    let elsewhere = project.sources(&main).with_override(dirs).of_a_start();
    assert_eq!(project.read(elsewhere).outcome(), ((1, 0), false));
    assert!(project.entry(&main).is_none());
    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}

/// The search of the first start passed the folder before the file was there, and ends after
/// the second start has asked about it.
#[test]
fn a_search_under_way_leaves_no_list_once_a_start_has_asked() {
    let project = Project::new();
    let main = project.main();
    project.list(&main);
    let first = project.start(&main);
    let Claimed::Already(claim) = first.search().claimed else {
        panic!("it claimed the list");
    };
    let content = ProjectContent::resolve(&main).expect("content");
    let old = project.store().review(content).expect("a review");
    write(&main.join("other/.servo.json"), "{}");

    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
    project.known().settle(&claim, Some(&old));

    assert!(project.entry(&main).is_none());
    assert_eq!(project.start(&main).outcome(), ((1, 0), false));
}
