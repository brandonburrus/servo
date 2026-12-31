use super::testing::{commit, git_in, repository};
use super::*;

/// A temporary directory holding a repository `proj` on `main`, with one
/// commit unless `empty`, and the places worktrees and trust go.
struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
    trust: TrustStore,
}

impl Fixture {
    fn new(empty: bool) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        repository(&repo, empty);
        let trust = TrustStore::at(base.join("home/trust.json"));
        Self {
            _temp: temp,
            base,
            repo,
            trust,
        }
    }

    fn root(&self) -> PathBuf {
        self.base.join("trees")
    }

    /// The plugin enabled, worktrees under [`Self::root`], `auto` as given.
    fn worktrees(&self, auto: bool) -> Worktrees {
        Worktrees {
            settings: Some(Settings {
                root: Some(self.root().to_string_lossy().into_owned()),
                auto,
                ..Settings::default()
            }),
            run_trust: None,
            home: Some(self.base.clone()),
            servo_home: self.base.join("home"),
            trust: self.trust.clone(),
            closed: Some(ClosedFiles::new(|file| file.ends_with("closed.local"))),
        }
    }

    fn trusted(&self, dir: &Path) -> bool {
        self.trust
            .status(&ProjectContent::resolve(dir).expect("content"))
            .expect("status")
    }
}

#[test]
fn a_worktree_is_created_under_the_root_on_a_branch_of_its_own() {
    let fixture = Fixture::new(false);
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    let path = fixture.root().join("proj/agents/fix");
    assert_eq!(made.created.path, path);
    assert_eq!(made.created.branch, "agents/fix");
    assert_eq!(git::branch_at(&path).as_deref(), Some("agents/fix"));
    let lines = made.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    for named in [path.to_string_lossy().as_ref(), "agents/fix", "main"] {
        assert!(lines[0].contains(named), "{named}: {lines:?}");
    }
    assert!(lines[0].contains(&made.created.base), "{lines:?}");
}

/// The person already decided to trust the project, so a checkout Servo made
/// of it on their behalf is not asked about again.
#[test]
fn a_worktree_of_a_trusted_project_is_trusted() {
    let fixture = Fixture::new(false);
    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    assert!(fixture.trusted(&made.created.path));
}

/// A worktree takes the trust of its checkout while every trust file it has is
/// that checkout's, whatever the checkout has besides, such as a skill inside an
/// ignored dependency.
#[test]
fn a_worktree_that_lacks_a_file_of_the_trusted_checkout_is_trusted() {
    let fixture = Fixture::new(false);
    let ignored = fixture.repo.join("node_modules/dependency");
    fs::create_dir_all(&ignored).expect("dirs");
    fs::write(ignored.join("SKILL.md"), "from a dependency").expect("skill");
    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    assert!(fixture.trusted(&made.created.path));
    assert_eq!(made.warnings, []);
}

/// The committed config is what the worktree gets, and the person trusted the
/// edited one in the checkout, so they are told which file differs.
#[test]
fn a_worktree_whose_trust_file_differs_is_not_trusted_and_says_why() {
    let fixture = Fixture::new(false);
    commit(&fixture.repo, ".servo.json", "{}");
    fs::write(fixture.repo.join(".servo.json"), r#"{"secrets": {}}"#).expect("edit");
    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    assert!(fixture.trusted(&fixture.repo));
    assert!(!fixture.trusted(&made.created.path));
    let warning = made.warnings.first().expect("a warning");
    assert!(
        warning.message.contains(".servo.json differs there"),
        "{warning:?}"
    );
    assert!(warning.hint.contains("servo trust grant"), "{warning:?}");
}

/// Inheritance reaches only from the main checkout, so a worktree made from a
/// worktree the person trusted gets a grant of its own.
#[test]
fn a_worktree_of_a_trusted_worktree_is_trusted_when_the_main_checkout_is_not() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let source = worktrees
        .create(&fixture.repo, Some("first"))
        .expect("created")
        .created
        .path;
    fixture
        .trust
        .grant(&ProjectContent::resolve(&source).expect("content"))
        .expect("grant");
    let made = worktrees.create(&source, Some("second")).expect("created");
    assert!(fixture.trusted(&made.created.path));
    assert!(!fixture.trusted(&fixture.repo));
}

/// A grant an earlier worktree at the same path left behind is not inherited
/// by a worktree of a project the person never trusted.
#[test]
fn a_worktree_of_an_untrusted_project_replaces_a_stale_grant() {
    let fixture = Fixture::new(false);
    let path = fixture.root().join("proj/agents/fix");
    fs::create_dir_all(&path).expect("an earlier checkout");
    fixture
        .trust
        .grant(&ProjectContent::resolve(&path).expect("content"))
        .expect("grant");
    fs::remove_dir_all(&path).expect("removed outside servo");

    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    assert!(!fixture.trusted(&made.created.path));
    assert!(!fixture.trusted(&fixture.repo));
}

/// A trust write that fails after `git worktree add` succeeded discards the
/// worktree and its branch rather than leaving an orphaned checkout for the
/// next attempt to find and multiply beside.
#[test]
fn a_trust_failure_after_the_checkout_exists_discards_it() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new(false);
    // The directory exists and has no store yet, so reading it (the status
    // check `create` makes first) succeeds with "untrusted"; read-only
    // permissions only fail the write a grant or revoke makes after.
    let blocked = fixture.base.join("blocked-home");
    fs::create_dir_all(&blocked).expect("a directory");
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o500)).expect("read-only");
    let worktrees = Worktrees {
        trust: TrustStore::at(blocked.join("trust.json")),
        ..fixture.worktrees(false)
    };

    let fail = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect_err("the trust write fails");
    assert!(fail.to_string().contains("could not be trusted"), "{fail}");
    let path = fixture.root().join("proj/agents/fix");
    assert!(!path.exists(), "the worktree was discarded: {fail}");
    assert!(
        git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).is_empty(),
        "its branch went with it"
    );

    // A retry with a different trust store succeeds from a clean slate,
    // reusing the name the discarded attempt could not keep.
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("a clean retry");
    assert_eq!(made.created.path, path);

    // Writable again, so the temp directory can clean itself up.
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700))
        .expect("restore permissions");
}

/// What [`discard`] is for: cleaning up a worktree and its branch when a
/// later step fails, so a retry does not find it still there.
#[test]
fn discard_removes_a_clean_worktree_and_its_branch() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let made = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    worktrees.discard(&fixture.repo, &made.created);
    assert!(!made.created.path.exists());
    assert!(
        git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).is_empty(),
        "the branch went with the worktree"
    );
}

/// `discard` also revokes the trust it copied, so a different checkout made
/// at the same path later, by hand, does not inherit a grant nobody meant
/// for it.
#[test]
fn discard_revokes_the_trust_create_copied() {
    let fixture = Fixture::new(false);
    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let worktrees = fixture.worktrees(false);
    let made = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    assert!(fixture.trusted(&made.created.path));
    worktrees.discard(&fixture.repo, &made.created);
    let stored: Vec<PathBuf> = fixture
        .trust
        .roots()
        .expect("roots")
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    assert_eq!(
        stored,
        vec![fixture.repo.clone()],
        "only the source stays trusted; the discarded worktree's entry is gone"
    );
}

/// `discard` is the cleanup `git::remove` runs underneath, which never forces
/// a removal: a worktree a later step dirtied is left alone, branch included,
/// rather than losing whatever is in it.
#[test]
fn discard_never_forces_a_dirty_worktree_or_touches_its_branch() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let made = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created");
    fs::write(made.created.path.join("scratch"), "x").expect("a dirty file");
    worktrees.discard(&fixture.repo, &made.created);
    assert!(
        made.created.path.exists(),
        "a dirty worktree is not force-removed"
    );
    assert!(
        !git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).is_empty(),
        "its branch is kept since the worktree was not"
    );
}

/// A disabled plugin never creates a checkout, and the refusal says which
/// plugin and how to turn it back on.
#[test]
fn a_disabled_plugin_refuses_to_create_and_names_itself() {
    let fixture = Fixture::new(false);
    let worktrees = Worktrees {
        settings: None,
        ..fixture.worktrees(true)
    };
    let fail = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect_err("disabled");
    assert!(fail.to_string().contains("worktree plugin"), "{fail}");
    assert!(
        fail.message()
            .contains("turn it on with servo plugin enable worktree"),
        "{}",
        fail.message()
    );
    assert!(!fixture.root().exists(), "nothing was created");
}

/// git's own reason reaches the person as the problem, with its hint, and no
/// trust entry is written for a checkout that was never made.
#[test]
fn a_directory_outside_any_repository_is_refused_with_the_reason() {
    let fixture = Fixture::new(false);
    let outside = fixture.base.join("plain");
    fs::create_dir_all(&outside).expect("dir");
    let fail = fixture
        .worktrees(false)
        .create(&outside, Some("fix"))
        .expect_err("not a checkout");
    assert!(
        fail.to_string().contains("is not in a git checkout"),
        "{fail}"
    );
    assert!(
        fail.message().contains("without a worktree"),
        "{}",
        fail.message()
    );
    assert!(fixture.trust.roots().expect("roots").is_empty());
}

/// A name whose path or branch is already taken is refused rather than
/// reused: the checkout there belongs to someone else.
#[test]
fn a_taken_name_is_refused() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    worktrees.create(&fixture.repo, Some("fix")).expect("first");
    let fail = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect_err("taken");
    assert!(fail.to_string().contains("already exists"), "{fail}");
}

/// Changes that were never committed do not travel into the new checkout,
/// and the person is told they stayed behind.
#[test]
fn uncommitted_changes_left_behind_are_a_second_line() {
    let fixture = Fixture::new(false);
    fs::write(fixture.repo.join("README"), "changed\n").expect("edit");
    let made = fixture
        .worktrees(false)
        .create(&fixture.repo, None)
        .expect("created");
    let lines = made.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("Uncommitted changes"), "{lines:?}");
    assert_eq!(
        fs::read_to_string(made.created.path.join("README")).expect("read"),
        "hello\n",
        "the worktree starts from the commit"
    );
}

fn settings(entry: serde_json::Value) -> PluginSettings {
    let serde_json::Value::Object(entry) = entry else {
        panic!("an entry is an object");
    };
    PluginSettings::from([("worktree".to_owned(), entry)])
}

fn env(home: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([("HOME".to_owned(), home.to_string_lossy().into_owned())])
}

/// The entry is read the way the plugin reads it: the keys the host owns are
/// not the plugin's, and an entry that sets none of its own means the
/// default root under Servo's home with `auto` off.
#[test]
fn settings_are_read_from_the_entry_without_the_host_keys() {
    let home = Path::new("/home/me");
    let read = Worktrees::read(
        &settings(serde_json::json!({"disabled": false, "hook_timeout_s": 5, "auto": true})),
        true,
        &env(home),
        Some(PathBuf::from("/state")),
    )
    .expect("read");
    assert!(read.auto());
    assert_eq!(
        read.root().expect("root"),
        PathBuf::from("/state/worktrees")
    );

    let defaults = Worktrees::read(
        &PluginSettings::new(),
        true,
        &env(home),
        Some(PathBuf::from("/state")),
    )
    .expect("read");
    assert!(!defaults.auto());

    let tilde = Worktrees::read(
        &settings(serde_json::json!({"root": "~/trees"})),
        true,
        &env(home),
        Some(PathBuf::from("/state")),
    )
    .expect("read");
    assert_eq!(tilde.root().expect("root"), PathBuf::from("/home/me/trees"));
}

/// A relative root is refused naming the key, so the person knows which line
/// of the config to fix.
#[test]
fn a_relative_root_is_refused_naming_the_key() {
    let fail = Worktrees::read(
        &settings(serde_json::json!({"root": "trees"})),
        true,
        &env(Path::new("/home/me")),
        Some(PathBuf::from("/state")),
    )
    .expect_err("relative");
    assert!(fail.to_string().contains("worktree.root"), "{fail}");
}

/// A disabled plugin's entry is not read at all, so a setting it would refuse
/// cannot fail a run that never uses it; the setting has no effect either.
#[test]
fn a_disabled_plugin_is_not_read_and_turns_auto_off() {
    let read = Worktrees::read(
        &settings(serde_json::json!({"disabled": true, "auto": true, "root": "trees"})),
        false,
        &env(Path::new("/home/me")),
        Some(PathBuf::from("/state")),
    )
    .expect("a disabled entry is not validated");
    assert!(!read.auto());
    assert!(read.root().is_err());
}

/// Without a home there is nowhere to keep sessions either, so this is said
/// once, the way the store says it.
#[test]
fn no_servo_home_is_refused() {
    let fail = Worktrees::read(
        &PluginSettings::new(),
        true,
        &env(Path::new("/home/me")),
        None,
    )
    .expect_err("no home");
    assert!(fail.message().contains("SERVO_HOME"), "{}", fail.message());
}

/// A prepared session's config is read for its settings, and its plugin set
/// says whether the plugin is on.
#[test]
fn a_prepared_session_is_read_with_its_plugin_set() {
    let dir = tempfile::tempdir().expect("temp");
    let mut prepared = crate::assemble::tests::prepared(dir.path());
    let read = Worktrees::of(&prepared).expect("read");
    assert!(!read.auto());
    assert_eq!(
        read.root().expect("root"),
        dir.path().join("home/worktrees")
    );

    prepared.plugins = crate::blocking::block_on(servo_agent_core::PluginSet::load(
        &crate::plugins::builtins(),
        &settings(serde_json::json!({"disabled": true})),
        crate::plugins::REQUIRED,
        "servo",
    ))
    .expect("the build loads");
    let off = Worktrees::of(&prepared).expect("read");
    assert!(off.root().is_err(), "a disabled plugin makes no worktree");
}

fn kept(placement: Placement) -> Option<String> {
    match placement {
        Placement::Kept(note) => note,
        Placement::Made(made) => panic!("expected the session kept, got {made:?}"),
    }
}

fn made(placement: Placement) -> Made {
    match placement {
        Placement::Made(made) => made,
        Placement::Kept(note) => panic!("expected a worktree, got kept: {note:?}"),
    }
}

/// A named worktree is made under its name whatever the setting says, and with
/// the setting on a session is placed in one of its own.
#[test]
fn a_session_gets_the_worktree_it_names_or_the_setting_asks_for() {
    let fixture = Fixture::new(false);
    let named = fixture
        .worktrees(false)
        .create(&fixture.repo, Some("fix"))
        .expect("made");
    assert_eq!(named.created.path, fixture.root().join("proj/agents/fix"));

    let automatic = made(
        fixture
            .worktrees(true)
            .place(&fixture.repo)
            .expect("placed"),
    );
    assert_ne!(automatic.created.path, named.created.path);
}

/// A refusal of a named worktree is a failure, not a quiet session in place.
#[test]
fn a_named_worktree_that_is_refused_fails() {
    let fixture = Fixture::new(true);
    let fail = fixture
        .worktrees(false)
        .create(&fixture.repo, None)
        .expect_err("no commit");
    assert!(fail.to_string().contains(NO_COMMIT), "{fail}");
}

/// Nobody works in the worktree.
fn unheld(_: &Path) -> Result<Option<(SessionId, u32)>, Fail> {
    Ok(None)
}

/// A trusted project's worktree with nothing on its branch: removing it
/// takes the checkout, the merged branch, and the trust grant with it.
#[test]
fn a_clean_worktree_is_removed_with_its_merged_branch_and_its_trust() {
    let fixture = Fixture::new(false);
    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    assert!(fixture.trusted(&path));

    let removed = worktrees.remove(&path, false, unheld).expect("removed");
    assert_eq!(
        removed,
        WorktreeRemoved::new(path.clone())
            .with_branch(Some("agents/fix".to_owned()))
            .with_branch_deleted(true)
    );
    assert!(!path.exists());
    assert!(
        !git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).contains("agents/fix"),
        "the merged branch is gone"
    );
    let stored: Vec<PathBuf> = fixture
        .trust
        .roots()
        .expect("roots")
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    assert_eq!(
        stored,
        vec![fixture.repo.clone()],
        "only the source stays trusted"
    );
}

/// `git branch -d` refuses a branch with commits nothing else reaches, so the
/// branch is kept and git's reason is handed back.
#[test]
fn an_unmerged_branch_is_kept_and_the_reason_named() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    commit(&path, "WORK", "work\n");

    let removed = worktrees.remove(&path, false, unheld).expect("removed");
    assert!(!path.exists());
    assert!(!removed.branch_deleted);
    let why = removed.kept_because.expect("a reason");
    assert!(why.contains("agents/fix"), "{why}");
    assert!(
        git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).contains("agents/fix"),
        "the commit is still reachable"
    );
}

/// A worktree from before branches were marked is still Servo's by its branch.
#[test]
fn a_branch_under_the_old_prefix_is_still_deleted() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    git_in(&path, &["switch", "--quiet", "-c", "servo/older"]);

    let removed = worktrees.remove(&path, false, unheld).expect("removed");
    assert!(removed.branch_deleted, "{removed:?}");
}

/// A branch the person switched the worktree to is theirs, not Servo's.
#[test]
fn a_branch_servo_did_not_create_is_kept() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    git_in(&path, &["switch", "--quiet", "-c", "feature"]);

    let removed = worktrees.remove(&path, false, unheld).expect("removed");
    assert_eq!(removed.branch.as_deref(), Some("feature"));
    assert!(!removed.branch_deleted);
    assert!(removed.kept_because.is_some());
    assert!(git_in(&fixture.repo, &["branch", "--list", "feature"]).contains("feature"));
}

/// Only what Servo created is Servo's to remove: a worktree elsewhere, a
/// main checkout under the root, and a path that is not there are refused
/// and left as they are.
#[test]
fn a_worktree_servo_did_not_create_is_refused() {
    let fixture = Fixture::new(false);
    let elsewhere = fixture.base.join("elsewhere");
    git_in(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "other",
            &elsewhere.to_string_lossy(),
        ],
    );
    let fail = fixture
        .worktrees(false)
        .remove(&elsewhere, false, unheld)
        .expect_err("outside the root");
    assert!(
        fail.to_string().contains("not under the worktree root"),
        "{fail}"
    );
    assert!(elsewhere.exists());

    let everything = Worktrees {
        settings: Some(Settings {
            root: Some(fixture.base.to_string_lossy().into_owned()),
            auto: false,
            ..Settings::default()
        }),
        ..fixture.worktrees(false)
    };
    let fail = everything
        .remove(&fixture.repo, false, unheld)
        .expect_err("a main checkout");
    assert!(fail.to_string().contains("main checkout"), "{fail}");
    assert!(fixture.repo.join("README").exists());

    let fail = fixture
        .worktrees(false)
        .remove(&fixture.root().join("proj/gone"), false, unheld)
        .expect_err("not there");
    assert!(fail.to_string().contains("proj/gone"), "{fail}");
}

/// A worktree a live session works in is refused, naming the session and
/// its process so the person knows which one to close.
#[test]
fn a_worktree_a_session_holds_is_refused() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    let asked = std::cell::RefCell::new(None);
    let fail = worktrees
        .remove(&path, true, |held: &Path| {
            *asked.borrow_mut() = Some(held.to_path_buf());
            Ok(Some((SessionId::from("01JHELD".to_owned()), 4242)))
        })
        .expect_err("held");
    assert!(fail.to_string().contains("01JHELD"), "{fail}");
    assert!(fail.to_string().contains("4242"), "{fail}");
    assert_eq!(
        asked.into_inner(),
        Some(path.clone()),
        "asked about the checkout"
    );
    assert!(path.exists());
}

/// Forced after a person agreed, the changes go with the checkout; the branch
/// is still deleted only when git agrees it is merged, and locked still refuses.
#[test]
fn a_forced_removal_takes_uncommitted_work_and_keeps_an_unmerged_branch() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    commit(&path, "WORK", "work\n");
    fs::write(path.join("scratch"), "x").expect("a dirty file");

    let removed = worktrees.remove(&path, true, unheld).expect("removed");
    assert!(!path.exists());
    assert!(!removed.branch_deleted, "{removed:?}");
    assert!(
        git_in(&fixture.repo, &["branch", "--list", "agents/fix"]).contains("agents/fix"),
        "its commit is still reachable"
    );
}

/// git would refuse a dirty worktree anyway; the refusal names the files,
/// at most twenty, so a long list does not bury the problem.
#[test]
fn a_dirty_worktree_is_refused_naming_its_files() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(false);
    let path = worktrees
        .create(&fixture.repo, Some("fix"))
        .expect("created")
        .created
        .path;
    for index in 0..25 {
        fs::write(path.join(format!("new-{index:02}")), "x").expect("write");
    }
    let fail = worktrees.remove(&path, false, unheld).expect_err("dirty");
    let text = fail.to_string();
    assert!(text.contains("new-00"), "{text}");
    assert!(text.contains("new-19"), "{text}");
    assert!(!text.contains("new-20"), "{text}");
    assert!(text.contains("5 more"), "{text}");
    assert!(path.exists());
}

/// With `auto` on, a session in a main checkout with a commit gets a worktree
/// of its own, named at random.
#[test]
fn auto_moves_a_session_in_a_main_checkout_into_a_new_worktree() {
    let fixture = Fixture::new(false);
    match fixture
        .worktrees(true)
        .place(&fixture.repo)
        .expect("placed")
    {
        Placement::Made(made) => {
            assert!(made.created.path.starts_with(fixture.root().join("proj")));
            assert!(made.created.branch.starts_with("agents/"));
        }
        Placement::Kept(note) => panic!("kept: {note:?}"),
    }
}

/// Nobody asked for checkouts, so nothing is made and nothing is said.
#[test]
fn auto_off_or_a_disabled_plugin_keeps_the_session_without_a_word() {
    let fixture = Fixture::new(false);
    assert_eq!(
        kept(
            fixture
                .worktrees(false)
                .place(&fixture.repo)
                .expect("placed")
        ),
        None
    );
    let disabled = Worktrees {
        settings: None,
        ..fixture.worktrees(true)
    };
    assert_eq!(kept(disabled.place(&fixture.repo).expect("placed")), None);
    assert!(!fixture.root().exists(), "nothing was created");
}

/// The three places a worktree cannot come from run the session in place and
/// say why, rather than failing a session the person did not ask to move.
#[test]
fn auto_runs_in_place_with_a_note_where_no_worktree_can_branch() {
    let fixture = Fixture::new(false);
    let worktrees = fixture.worktrees(true);

    let plain = fixture.base.join("plain");
    fs::create_dir_all(&plain).expect("dir");
    let note = kept(worktrees.place(&plain).expect("placed")).expect("a note");
    assert!(note.contains("not in a git checkout"), "{note}");

    let linked = worktrees
        .create(&fixture.repo, Some("first"))
        .expect("created")
        .created
        .path;
    let note = kept(worktrees.place(&linked).expect("placed")).expect("a note");
    assert!(note.contains("already a worktree"), "{note}");

    let empty = Fixture::new(true);
    let note = kept(empty.worktrees(true).place(&empty.repo).expect("placed")).expect("a note");
    assert!(note.contains("has no commit to branch from"), "{note}");
    assert!(!empty.root().exists(), "nothing was created");
}

/// Anything else that stops git is a failure to report, not a reason to
/// quietly run in the main checkout the person wanted kept clean.
#[test]
fn auto_reports_any_other_failure() {
    let fixture = Fixture::new(false);
    fs::write(fixture.root(), "a file where the root should be").expect("block the root");
    let fail = fixture
        .worktrees(true)
        .place(&fixture.repo)
        .expect_err("the root is a file");
    assert!(fail.to_string().contains("could not create"), "{fail}");
}

/// The copies are there before the trust is settled, which covers a config that git ignores.
#[test]
fn a_new_worktree_of_a_trusted_project_gets_the_ignored_files_that_are_named() {
    let fixture = Fixture::new(false);
    commit(&fixture.repo, ".gitignore", "*.local\n.servo.json\n");
    commit(&fixture.repo, ".worktreeinclude", "*.local\n.servo.json\n");
    for name in ["a.local", "closed.local"] {
        fs::write(fixture.repo.join(name), name).expect("file");
    }
    fs::write(fixture.repo.join(".servo.json"), r#"{"secrets": {}}"#).expect("config");
    let make = |name| fixture.worktrees(false).create(&fixture.repo, Some(name));

    let made = make("before").expect("created");
    assert!(!made.created.path.join("a.local").exists());
    assert_eq!(made.lines().len(), 1, "{:?}", made.lines());

    fixture
        .trust
        .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
        .expect("grant");
    let made = make("after").expect("created");
    assert_eq!(
        made.lines()[1],
        "Copied .servo.json and a.local, which git ignores and .worktreeinclude names"
    );
    assert!(!made.created.path.join("closed.local").exists());
    assert!(fixture.trusted(&made.created.path));
    assert_eq!(made.warnings, []);
    // One made from a worktree has those of the main checkout.
    let worktrees = fixture.worktrees(false);
    let below = worktrees.create(&made.created.path, Some("below"));
    assert_eq!(below.expect("created").included, made.included);
}
