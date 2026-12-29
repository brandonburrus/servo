//! How the sources of one operation share one walk of the project, and when a review
//! they hold must not answer.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, SystemTime};

use super::*;
use crate::trust::{Standing, project_walks};

const GATED: &str = r#"{"hello": {"mine": 1}}"#;

impl Sources {
    /// These sources holding a review made before anything was read from them.
    pub(super) fn reviewed(mut self) -> Self {
        self.hold_review();
        self
    }
}

/// A main checkout and a linked worktree of it with the same trust files, both setting a
/// key only a trusted project may set, beside a home that trusts neither.
struct Checkouts(tempfile::TempDir);

impl Checkouts {
    fn untrusted() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let checkouts = Self(dir);
        let (main, worktree) = (checkouts.main(), checkouts.worktree());
        let admin = main.join(".git/worktrees/wt");
        fs::create_dir_all(&admin).expect("registry");
        fs::create_dir_all(&worktree).expect("worktree");
        fs::create_dir_all(checkouts.home()).expect("home");
        fs::write(checkouts.home().join("config.json"), "{}").expect("user config");
        fs::write(admin.join("commondir"), "../..\n").expect("common dir");
        let pointer = worktree.join(".git");
        fs::write(admin.join("gitdir"), pointer.display().to_string()).expect("back pointer");
        fs::write(pointer, format!("gitdir: {}\n", admin.display())).expect("git file");
        for root in [main, worktree] {
            fs::write(root.join(".servo.json"), GATED).expect("project config");
            fs::write(root.join("SKILL.md"), "a skill").expect("skill");
        }
        checkouts
    }

    /// [`Self::untrusted`], with the main checkout granted.
    fn trusted() -> Self {
        let checkouts = Self::untrusted();
        checkouts.grant(&checkouts.main());
        checkouts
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
        TrustStore::at(self.home().join(crate::trust::TRUST_FILE))
    }

    fn grant(&self, root: &Path) {
        let content = ProjectContent::resolve(root).expect("content");
        self.store().grant(&content).expect("grant");
    }

    /// Change the config the main checkout is trusted for.
    fn rewrite_config(&self) {
        let config = self.main().join(".servo.json");
        fs::write(config, r#"{"hello": {"mine": 2}}"#).expect("project config");
    }

    fn sources(&self, cwd: &Path) -> Sources {
        Sources::new(cwd)
            .with_user_config(self.home().join("config.json"))
            .with_env("SERVO_HOME", self.home().to_str().expect("utf8"))
    }

    /// How often `operation` walks the main checkout, and how often the worktree.
    fn walks<T>(&self, operation: impl FnOnce() -> T) -> ((usize, usize), T) {
        let count = || (project_walks(&self.main()), project_walks(&self.worktree()));
        let before = count();
        let done = operation();
        let after = count();
        ((after.0 - before.0, after.1 - before.1), done)
    }
}

#[test]
fn a_load_and_the_decision_after_it_share_one_walk() {
    let checkouts = Checkouts::trusted();
    for (cwd, expected) in [(checkouts.main(), (1, 0)), (checkouts.worktree(), (1, 1))] {
        let (walks, trusted) = checkouts.walks(|| {
            let loaded = LoadedConfig::read(&checkouts.sources(&cwd)).expect("a trusted project");
            let review = loaded.sources().review().expect("a review");
            review.is_trusted()
        });

        assert!(trusted, "{}", cwd.display());
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

#[test]
fn an_untrusted_project_is_walked_once_however_its_config_is_treated() {
    let checkouts = Checkouts::untrusted();
    for policy in [
        ProjectConfigPolicy::SkipUntrusted,
        ProjectConfigPolicy::IgnoreUntrusted,
    ] {
        let sources = checkouts
            .sources(&checkouts.main())
            .with_project_config(policy);
        let (walks, review) = checkouts.walks(|| {
            let loaded = LoadedConfig::read(&sources).expect("a config without the project's");
            assert_eq!(loaded.skipped().len(), 1);
            loaded.sources().review().expect("a review")
        });

        assert_eq!(review.standing(), &Standing::Untrusted(None));
        assert_eq!(walks, (1, 0), "{policy:?}");
    }
}

#[test]
fn sources_given_a_review_walk_no_more_for_a_load_or_an_edit() {
    let checkouts = Checkouts::trusted();
    let (walks, sources) = checkouts.walks(|| checkouts.sources(&checkouts.worktree()).reviewed());
    assert_eq!(walks, (1, 1));

    let (walks, ()) = checkouts.walks(|| {
        let loaded = LoadedConfig::read(&sources).expect("a trusted project");
        assert!(loaded.sources().review().expect("a review").is_trusted());
        let edit = SettingEdit::new(
            "hello",
            vec!["mine".to_owned()],
            SettingChange::Set(Value::from(2)),
            ConfigScope::Project,
        );
        edit_plugin_setting(&sources, &edit).expect("an edit of a trusted project");
    });

    assert_eq!(walks, (0, 0));
}

#[test]
fn a_held_review_does_not_answer_for_another_root() {
    let checkouts = Checkouts::trusted();
    let other = checkouts.0.path().join("other");
    fs::create_dir_all(other.join(".git")).expect("another repository");
    fs::write(other.join(".servo.json"), GATED).expect("its config");
    let mut sources = checkouts.sources(&checkouts.main()).reviewed();
    assert!(sources.review().expect("a review").is_trusted());

    sources.cwd = other.clone();

    let review = sources.review().expect("a review");
    assert_eq!(
        review.content().root(),
        &ProjectRoot::resolve(&other).expect("root")
    );
    assert!(!review.is_trusted());
    let refused = LoadedConfig::read(&sources).expect_err("an untrusted project");
    assert!(refused.trust_gate().is_some(), "{refused}");
}

#[test]
fn a_held_review_does_not_answer_for_another_store() {
    let checkouts = Checkouts::trusted();
    let elsewhere = checkouts.0.path().join("elsewhere");
    let sources = checkouts
        .sources(&checkouts.main())
        .reviewed()
        .with_env("SERVO_HOME", elsewhere.to_str().expect("utf8"));

    assert!(!sources.review().expect("a review").is_trusted());

    let mut homeless = checkouts.sources(&checkouts.main()).reviewed();
    homeless.env.clear();
    homeless.review().expect_err("no store to ask");
}

#[test]
fn a_review_is_held_only_where_one_was_asked_for() {
    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    assert!(sources.review().expect("a review").is_trusted());

    fs::write(checkouts.main().join("SKILL.md"), "edited").expect("skill");

    assert!(!sources.review().expect("a review").is_trusted());
    let refused = LoadedConfig::read(&sources).expect_err("the project changed");
    assert!(refused.trust_gate().is_some(), "{refused}");
}

#[test]
fn a_reviewed_read_holds_a_review_whether_or_not_the_config_needed_one() {
    let checkouts = Checkouts::trusted();
    let plain = checkouts.0.path().join("plain");
    fs::create_dir_all(plain.join(".git")).expect("a repository without config");
    let mut sources = checkouts.sources(&plain);

    let loaded = LoadedConfig::read_reviewed(&mut sources).expect("no project config");
    let held = sources.review().expect("a review");
    let carried = loaded.sources().review().expect("a review");

    assert!(!held.is_trusted());
    assert!(Arc::ptr_eq(&held, &carried));
    assert_eq!(project_walks(&plain), 1);
}

#[test]
fn a_reviewed_read_that_is_refused_leaves_the_review_it_was_refused_on() {
    let checkouts = Checkouts::untrusted();
    let mut sources = checkouts.sources(&checkouts.main());

    let (walks, review) = checkouts.walks(|| {
        let refused = LoadedConfig::read_reviewed(&mut sources).expect_err("untrusted");
        assert!(refused.trust_gate().is_some(), "{refused}");
        sources.review().expect("a review")
    });

    assert_eq!(review.standing(), &Standing::Untrusted(None));
    assert_eq!(walks, (1, 0));
}

/// A review says nothing of a file that was written after it was made, so a read that is
/// acted on is decided by its own.
#[test]
fn a_reviewed_read_is_not_decided_by_a_review_made_before_it() {
    let checkouts = Checkouts::trusted();
    let mut sources = checkouts.sources(&checkouts.main()).reviewed();
    checkouts.rewrite_config();

    let refused = LoadedConfig::read_reviewed(&mut sources).expect_err("the project changed");

    assert!(refused.trust_gate().is_some(), "{refused}");
    assert!(!sources.review().expect("a review").is_trusted());
}

#[test]
fn a_diagnosis_is_decided_by_the_review_it_leaves_and_not_by_one_made_before_it() {
    let checkouts = Checkouts::trusted();
    let mut sources = checkouts.sources(&checkouts.main()).reviewed();
    checkouts.rewrite_config();

    let (walks, (diagnosis, review)) =
        checkouts.walks(|| (diagnose(&mut sources), sources.review().expect("a review")));

    assert_eq!(diagnosis.skipped.len(), 1, "{:?}", diagnosis.layers);
    assert!(!review.is_trusted());
    assert_eq!(walks, (1, 0));
}

#[test]
fn a_diagnosis_leaves_a_review_of_a_project_without_config() {
    let checkouts = Checkouts::trusted();
    let plain = checkouts.0.path().join("plain");
    fs::create_dir_all(plain.join(".git")).expect("a repository without config");
    let mut sources = checkouts.sources(&plain);

    diagnose(&mut sources);
    for _ in 0..2 {
        assert!(!sources.review().expect("a review").is_trusted());
    }

    assert_eq!(project_walks(&plain), 1);
}

#[test]
fn a_store_that_cannot_be_read_fails_every_question_from_one_walk() {
    let checkouts = Checkouts::trusted();
    fs::write(checkouts.store().path(), "{nope").expect("a damaged store");

    let (walks, sources) = checkouts.walks(|| {
        let sources = checkouts.sources(&checkouts.main()).reviewed();
        let refused = LoadedConfig::read(&sources).expect_err("trust cannot be decided");
        assert!(refused.trust_gate().is_none(), "{refused}");
        assert!(refused.problem().contains("is invalid"), "{refused}");
        sources
    });

    let error = sources.review().expect_err("a damaged store");
    assert_eq!(
        error.project(),
        Some(&ProjectRoot::resolve(&checkouts.main()).expect("root")),
        "the project was read, and only its trust was not"
    );
    assert_eq!(walks, (1, 0));
}

#[test]
fn a_project_that_cannot_be_read_fails_every_question_from_one_walk() {
    let checkouts = Checkouts::trusted();
    let skill = checkouts.main().join("SKILL.md");
    let mode = |mode| fs::set_permissions(&skill, fs::Permissions::from_mode(mode)).expect("mode");
    mode(0o000);

    let (walks, (first, second)) = checkouts.walks(|| {
        let sources = checkouts.sources(&checkouts.main()).reviewed();
        (sources.review(), LoadedConfig::read(&sources))
    });
    mode(0o644);

    let error = first.expect_err("content that cannot be read");
    assert!(error.problem().contains("SKILL.md"), "{error}");
    assert_eq!(error.project(), None);
    let refused = second.expect_err("trust cannot be decided");
    assert!(refused.trust_gate().is_none(), "{refused}");
    assert_eq!(walks, (1, 0));
}

#[test]
fn a_directory_that_does_not_exist_holds_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let later = dir.path().join("later");
    let sources = Sources::new(&later)
        .with_env("SERVO_HOME", dir.path().to_str().expect("utf8"))
        .reviewed();
    let error = sources.review().expect_err("no project there");
    assert_eq!(error.project(), None);

    fs::create_dir(&later).expect("the directory");

    assert!(!sources.review().expect("a review").is_trusted());
}

/// The walk of `cwd`'s project as another process gets it, which is as JSON.
fn handed(checkouts: &Checkouts, cwd: &Path) -> ProjectWalk {
    let walk = checkouts.sources(cwd).reviewed().walk();
    let json = serde_json::to_string(&walk).expect("JSON");
    serde_json::from_str(&json).expect("a walk")
}

/// Have what `walk` found decide a start in `cwd` as it is now: how often each checkout is
/// walked for that, and the review.
fn started(
    checkouts: &Checkouts,
    cwd: &Path,
    walk: ProjectWalk,
) -> ((usize, usize), Arc<TrustReview>) {
    let sources = checkouts
        .sources(cwd)
        .with_project_config(ProjectConfigPolicy::SkipUntrusted)
        .with_walk(walk);
    checkouts.walks(|| {
        let loaded = LoadedConfig::read(&sources).expect("a config");
        loaded.sources().review().expect("a review")
    })
}

#[test]
fn a_start_that_is_handed_a_walk_makes_none() {
    let checkouts = Checkouts::trusted();
    for cwd in [checkouts.main(), checkouts.worktree()] {
        let own = checkouts.sources(&cwd).review().expect("a review");
        let (walks, review) = started(&checkouts, &cwd, handed(&checkouts, &cwd));
        assert_eq!(walks, (0, 0), "{}", cwd.display());
        assert!(review.is_trusted());
        assert_eq!(review, own);
    }
}

/// A walk says where the files are and not what is in them.
#[test]
fn a_file_that_changed_since_the_walk_is_read_as_it_is() {
    let checkouts = Checkouts::trusted();
    let (main, worktree) = (checkouts.main(), checkouts.worktree());
    let (ours, theirs) = (handed(&checkouts, &main), handed(&checkouts, &worktree));

    checkouts.rewrite_config();

    let (walks, review) = started(&checkouts, &main, ours);
    assert_eq!(review.standing(), &Standing::Untrusted(None));
    assert_eq!(walks, (0, 0));
    // What the worktree takes its trust from is the main checkout as it is now too.
    let (walks, review) = started(&checkouts, &worktree, theirs);
    let Standing::Untrusted(Some(why)) = review.standing() else {
        panic!("it has nothing to inherit: {:?}", review.standing());
    };
    assert!(why.contains("has changed since it was trusted"), "{why}");
    assert_eq!(walks, (0, 0));
}

#[test]
fn a_file_that_is_gone_since_the_walk_has_the_project_walked_again() {
    let checkouts = Checkouts::trusted();
    let main = checkouts.main();
    let walk = handed(&checkouts, &main);
    fs::remove_file(main.join("SKILL.md")).expect("removed");

    let (walks, review) = started(&checkouts, &main, walk);

    assert_eq!(review.content().files(), [".servo.json"]);
    assert!(!review.is_trusted());
    assert_eq!(walks, (1, 0));
}

/// A session opens skills and agents wherever they are kept, and config down to the folder
/// it works in, so a new one there was never seen by whoever trusted the project.
#[test]
fn a_file_that_is_new_since_the_walk_has_the_project_walked_again() {
    for new in [
        ".servo/skills/new/SKILL.md",
        ".agents/skills/new/SKILL.md",
        ".CLAUDE/Skills/new/SKILL.md",
        ".agents/skills/old/scripts/deep/er/SKILL.md",
        ".github/agents/new.md",
        "deep/down/.servo.json",
        "deep/down/here/.servo.json",
    ] {
        let checkouts = Checkouts::trusted();
        let main = checkouts.main();
        let cwd = main.join("deep/down/here");
        fs::create_dir_all(&cwd).expect("a folder to work in");
        let old = main.join(".agents/skills/old");
        fs::create_dir_all(old.join("scripts")).expect("folders");
        fs::write(old.join("SKILL.md"), "a skill").expect("skill");
        fs::write(old.join("scripts/run.sh"), "a script").expect("script");
        checkouts.grant(&main);
        let long_ago = SystemTime::now() - Duration::from_secs(2);
        let walk = handed(&checkouts, &cwd).looked(long_ago, &cwd);
        let (walks, review) = started(&checkouts, &cwd, walk.clone());
        assert_eq!((walks, review.is_trusted()), ((0, 0), true));

        let path = main.join(new);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(path, "{}").expect("a new file");

        let (walks, review) = started(&checkouts, &cwd, walk);
        assert!(!review.is_trusted(), "{new}");
        assert_eq!(walks, (1, 0), "{new}");
    }
}

/// The process that begins a start looks for new files, and the one it hands that to goes by
/// it for a moment, only for the folder that was looked at, and never for what a file holds.
#[test]
fn a_look_for_new_files_counts_for_a_moment_and_for_one_folder() {
    let checkouts = Checkouts::trusted();
    let main = checkouts.main();
    let below = main.join("deep");
    fs::create_dir_all(&below).expect("a folder to work in");
    checkouts.grant(&main);
    let walk = handed(&checkouts, &main).looked(SystemTime::now(), &main);
    let ahead = SystemTime::now() + Duration::from_secs(60);
    let of_the_future = walk.clone().looked(ahead, &main);
    let in_below = walk.clone().looked(SystemTime::now(), &below);
    fs::write(below.join(".servo.json"), "{}").expect("a new config file");
    let (walks, review) = started(&checkouts, &below, in_below);
    assert_eq!(
        (walks, review.is_trusted()),
        ((1, 0), false),
        "it can name a hook"
    );
    fs::remove_file(below.join(".servo.json")).expect("removed");
    let added = main.join(".agents/skills/new/SKILL.md");
    fs::create_dir_all(added.parent().expect("a folder")).expect("folders");
    fs::write(added, "a skill").expect("a new file");

    let (walks, review) = started(&checkouts, &main, walk.clone());
    assert_eq!((walks, review.is_trusted()), ((0, 0), true));

    let (walks, review) = started(&checkouts, &below, walk.clone());
    assert_eq!((walks, review.is_trusted()), ((1, 0), false));
    // A clock that was set back says nothing of how old a look is.
    let (walks, review) = started(&checkouts, &main, of_the_future);
    assert_eq!((walks, review.is_trusted()), ((1, 0), false));

    checkouts.rewrite_config();
    let (_, review) = started(&checkouts, &main, walk);
    assert!(!review.is_trusted(), "what is in the files is always read");
}

/// Handing a look on doesn't make it newer.
#[test]
fn a_look_that_was_handed_on_keeps_its_time() {
    let checkouts = Checkouts::trusted();
    let main = checkouts.main();
    let at = SystemTime::now() - Duration::from_millis(300);
    let walk = handed(&checkouts, &main).looked(at, &main);

    let next = checkouts.sources(&main).with_walk(walk).reviewed().walk();

    assert_eq!(next.just_looked(&main), Some(at));
}

#[test]
fn a_walk_says_nothing_of_another_project_or_where_there_was_none() {
    let checkouts = Checkouts::trusted();
    let (main, worktree) = (checkouts.main(), checkouts.worktree());
    let (walks, review) = started(&checkouts, &worktree, handed(&checkouts, &main));
    assert!(review.is_trusted());
    assert_eq!(walks, (0, 1), "the main checkout's is of use to it");

    // Sources that hold no review walked nothing, and one that failed at the store says
    // nothing of the project.
    assert_eq!(checkouts.sources(&main).walk(), ProjectWalk::default());
    fs::write(checkouts.store().path(), "{nope").expect("a damaged store");
    let failed = checkouts.sources(&main).reviewed();
    assert_eq!(failed.walk(), ProjectWalk::default());
}

/// A project that cannot be walked is often one that takes long to walk, and what is refused
/// trusts nothing, so whoever is handed that has it refused too.
#[test]
fn a_walk_that_failed_is_not_made_again() {
    let checkouts = Checkouts::trusted();
    let main = checkouts.main();
    let ring = main.join("ring");
    std::os::unix::fs::symlink(&ring, &ring).expect("a link to itself");
    let refused = checkouts
        .sources(&main)
        .review()
        .expect_err("it cannot be walked");
    let walk = handed(&checkouts, &main);
    // Not even once it could be: the next start is the one to find that out.
    fs::remove_file(&ring).expect("removed");

    let sources = checkouts.sources(&main).with_walk(walk);
    let (walks, review) = checkouts.walks(|| sources.review());

    assert_eq!(review, Err(refused));
    assert_eq!(walks, (0, 0));
}
