use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::git::testing::{commit, repository, run};

/// A checkout with one commit, a directory for the shadow beside it, and the
/// lookup of the user's global ignore file pointed at nothing.
struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    plugin_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::around(|root| repository(root, false))
    }

    /// The same, with the checkout's object format chosen.
    fn with_format(format: &str) -> Self {
        Self::around(|root| {
            fs::create_dir_all(root).expect("root");
            let format = format!("--object-format={format}");
            run(root, &["init", "--quiet", "--initial-branch=main", &format]);
            commit(root, "README", "hello\n", "first");
        })
    }

    fn around(checkout: impl FnOnce(&Path)) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let root = base.join("proj");
        checkout(&root);
        let plugin_dir = base.join("plugin");
        fs::create_dir_all(&plugin_dir).expect("plugin dir");
        Self {
            _temp: temp,
            base,
            root,
            plugin_dir,
        }
    }

    fn open(&self, max_history: usize) -> Shadow {
        self.try_open(&self.root, max_history)
            .expect("opens")
            .expect("a checkout")
    }

    fn try_open(&self, root: &Path, max_history: usize) -> Result<Option<Shadow>, Refusal> {
        self.try_open_with_global(root, max_history, Path::new("/dev/null"))
    }

    /// Open with `global` as the user's global git configuration.
    fn try_open_with_global(
        &self,
        root: &Path,
        max_history: usize,
        global: &Path,
    ) -> Result<Option<Shadow>, Refusal> {
        let settings = Settings {
            max_history,
            ..Settings::default()
        };
        self.try_open_settings(root, Some(&settings), global)
    }

    /// The shadow as a session with these settings opens it.
    fn open_settings(&self, settings: &Settings) -> Shadow {
        self.try_open_settings(&self.root, Some(settings), Path::new("/dev/null"))
            .expect("opens")
            .expect("a checkout")
    }

    /// The shadow as an opener with no settings of its own opens it.
    fn open_recorded(&self) -> Shadow {
        self.try_open_settings(&self.root, None, Path::new("/dev/null"))
            .expect("opens")
            .expect("a checkout")
    }

    fn try_open_settings(
        &self,
        root: &Path,
        settings: Option<&Settings>,
        global: &Path,
    ) -> Result<Option<Shadow>, Refusal> {
        Shadow::open_with(
            &self.plugin_dir,
            root,
            settings,
            &[
                ("GIT_CONFIG_GLOBAL", global),
                ("XDG_CONFIG_HOME", Path::new("")),
                ("HOME", &self.base),
            ],
        )
    }

    /// Run git against the shadow repository, to look at what it holds.
    fn shadow_git(&self, args: &[&str]) -> String {
        let repo = self.plugin_dir.join("repo");
        let mut all = vec!["--git-dir", repo.to_str().expect("utf8")];
        all.extend_from_slice(args);
        run(&self.base, &all)
    }

    /// The paths in the state `commit` holds.
    fn paths_in(&self, commit: &str) -> Vec<String> {
        self.shadow_git(&["ls-tree", "-r", "--name-only", commit])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, contents).expect("write");
}

/// A shadow that has its baseline: the checkout as it stands.
fn started(fx: &Fixture, max_history: usize) -> Shadow {
    let shadow = fx.open(max_history);
    let baseline = shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    assert_eq!(baseline, None, "the baseline is not a restore point");
    shadow
}

fn call(shadow: &Shadow, label: &str) -> Row {
    shadow
        .snapshot(Kind::Call, label, None, None)
        .expect("snapshots")
        .expect("something changed")
}

#[test]
fn a_root_without_a_git_entry_is_not_a_checkout() {
    let temp = tempfile::tempdir().expect("temp");
    let plugin_dir = tempfile::tempdir().expect("plugin dir");
    let opened = Shadow::open(plugin_dir.path(), temp.path(), None).expect("opens");
    assert!(opened.is_none());
}

#[test]
fn a_checkout_gets_a_shadow_repository_of_its_own() {
    let fx = Fixture::new();
    fx.open(100);
    let repo = fx.plugin_dir.join("repo");
    assert!(repo.join("HEAD").is_file());
    let config = fs::read_to_string(repo.join("config")).expect("config");
    for setting in [
        "logAllRefUpdates = false",
        "auto = 0",
        "hooksPath = /dev/null",
        "fsmonitor = false",
        "autocrlf = false",
        "safecrlf = false",
        "symlinks = true",
        "filemode = true",
    ] {
        assert!(config.contains(setting), "{setting} is in\n{config}");
    }
}

/// What git reads from the shadow's own config for `key`, one value a line.
fn configured(fx: &Fixture, key: &str) -> Vec<String> {
    let config = fx.plugin_dir.join("repo/config");
    let config = config.to_str().expect("a path");
    let values = run(&fx.root, &["config", "--file", config, "--get-all", key]);
    values.lines().map(str::to_owned).collect()
}

fn settings_with(patterns: &[&str]) -> Settings {
    Settings {
        max_history: 7,
        max_file_size: 4096,
        exclude: patterns
            .iter()
            .map(|pattern| (*pattern).to_owned())
            .collect(),
    }
}

/// A session's first message waits for it, and each process takes time to start.
#[test]
fn opening_a_shadow_takes_few_git_runs() {
    let fx = Fixture::new();
    let runs = |settings: &Settings| {
        let before = git::runs();
        Shadow::open(&fx.plugin_dir, &fx.root, Some(settings))
            .expect("opens")
            .expect("a checkout");
        git::runs() - before
    };
    // The object format, the repository, the person's ignore file, and a look for a state
    // that the new patterns apply to.
    assert_eq!(runs(&settings_with(&["a", "b", "c"])), 4);
    assert_eq!(runs(&settings_with(&["a", "b", "c"])), 1);
    assert_eq!(runs(&settings_with(&["d"])), 2);
}

#[test]
fn every_exclude_pattern_is_kept_as_it_was_written() {
    let fx = Fixture::new();
    let patterns = [
        "*.log",
        "with space/ ",
        "\\#hash",
        "a;b # c",
        "say \"hi\"",
        "[servo]",
        "tab\there",
        "-dash",
        "é",
    ];
    for patterns in [&patterns[..], &patterns[..2], &[]] {
        let settings = settings_with(patterns);
        Shadow::open(&fx.plugin_dir, &fx.root, Some(&settings)).expect("opens");

        let kept = Shadow::open(&fx.plugin_dir, &fx.root, None)
            .expect("opens")
            .expect("a checkout");

        assert_eq!(kept.exclude, settings.exclude);
        assert_eq!((kept.max_history, kept.max_file_size), (7, 4096));
    }
}

#[test]
fn a_shadow_that_was_configured_key_by_key_takes_the_new_settings() {
    let fx = Fixture::new();
    fx.open(100);
    let config = fx.plugin_dir.join("repo/config");
    let text = fs::read_to_string(&config).expect("config");
    let (made_by_git, _) = text.split_once(KEPT_BELOW).expect("what Servo writes");
    fs::write(
        &config,
        format!(
            "{made_by_git}[core]\n\tautocrlf = false\n[servo]\n\tconfigured = true\n\t\
             maxhistory = 3\n\tmaxfilesize = 9\n\texclude = old\n\texclude = older\n"
        ),
    )
    .expect("write");
    let kept = Shadow::open(&fx.plugin_dir, &fx.root, None)
        .expect("opens")
        .expect("a checkout");
    assert_eq!((kept.max_history, kept.max_file_size), (3, 9));
    assert_eq!(kept.exclude, ["old", "older"]);

    Shadow::open(&fx.plugin_dir, &fx.root, Some(&settings_with(&["new"]))).expect("opens");

    assert_eq!(configured(&fx, "servo.exclude"), ["new"]);
    let kept = Shadow::open(&fx.plugin_dir, &fx.root, None)
        .expect("opens")
        .expect("a checkout");
    assert_eq!((kept.max_history, kept.max_file_size), (7, 4096));
}

/// A Servo that died after `git init` leaves the config that git wrote.
#[test]
fn a_shadow_that_was_never_configured_is_configured_by_the_next_opener() {
    let fx = Fixture::new();
    fx.open(100);
    let config = fx.plugin_dir.join("repo/config");
    let text = fs::read_to_string(&config).expect("config");
    let (made_by_git, _) = text.split_once(KEPT_BELOW).expect("what Servo writes");
    fs::write(&config, made_by_git).expect("write");

    Shadow::open(&fx.plugin_dir, &fx.root, None).expect("opens");

    assert_eq!(
        configured(&fx, "core.hooksPath").last().map(String::as_str),
        Some("/dev/null")
    );
}

#[cfg(unix)]
#[test]
fn the_shadow_repository_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    fx.open(100);
    let mode = fs::metadata(fx.plugin_dir.join("repo"))
        .expect("repo")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn the_shadow_borrows_the_checkouts_objects() {
    let fx = Fixture::new();
    fx.open(100);
    let alternates =
        fs::read_to_string(fx.plugin_dir.join("repo/objects/info/alternates")).expect("alternates");
    assert_eq!(
        alternates,
        format!("{}\n", fx.root.join(".git/objects").display())
    );
}

/// The object format the shadow repository was made with.
fn shadow_format(fx: &Fixture) -> String {
    fx.shadow_git(&["rev-parse", "--show-object-format"])
        .trim()
        .to_owned()
}

/// How many blobs the shadow stores itself rather than borrows, counted from its
/// own loose objects.
fn own_blobs(fx: &Fixture) -> usize {
    let objects = fx.plugin_dir.join("repo/objects");
    fs::read_dir(objects)
        .expect("objects")
        .map(|entry| entry.expect("entry"))
        .filter(|entry| entry.file_name().len() == 2)
        .flat_map(|fan| {
            let prefix = fan.file_name().into_string().expect("hex");
            fs::read_dir(fan.path()).expect("fan").map(move |entry| {
                let rest = entry.expect("entry").file_name();
                format!("{prefix}{}", rest.to_str().expect("hex"))
            })
        })
        .filter(|id| fx.shadow_git(&["cat-file", "-t", id]).trim() == "blob")
        .count()
}

/// Commit five files, so a snapshot has something to borrow or to copy.
fn commit_five_files(root: &Path) {
    for n in 1..=5 {
        commit(root, &format!("f{n}.txt"), &format!("file {n}\n"), "add");
    }
}

#[test]
fn a_sha256_checkout_stores_no_blob_for_unchanged_files() {
    let fx = Fixture::with_format("sha256");
    commit_five_files(&fx.root);

    started(&fx, 100);

    assert_eq!(own_blobs(&fx), 0);
    assert_eq!(shadow_format(&fx), "sha256");
}

#[test]
fn a_sha1_checkout_stores_no_blob_for_unchanged_files() {
    let fx = Fixture::with_format("sha1");
    commit_five_files(&fx.root);

    started(&fx, 100);

    assert_eq!(own_blobs(&fx), 0);
    assert_eq!(shadow_format(&fx), "sha1");
}

#[test]
fn an_undo_restores_the_files_of_a_sha256_checkout() {
    let fx = Fixture::with_format("sha256");
    commit_five_files(&fx.root);
    let shadow = started(&fx, 100);
    write(&fx.root, "f1.txt", "changed\n");
    fs::remove_file(fx.root.join("f2.txt")).expect("remove");
    write(&fx.root, "new.txt", "new\n");
    let row = call(&shadow, "edit");

    let undone = shadow.undo(&row).expect("undoes");

    assert_eq!(row.before.len(), 64, "a SHA-256 commit id");
    assert_eq!(undone.changed_back, ["f1.txt"]);
    assert_eq!(undone.recreated, ["f2.txt"]);
    assert_eq!(undone.removed, ["new.txt"]);
    assert_eq!(read(&fx.root, "f1.txt"), "file 1\n");
    assert_eq!(read(&fx.root, "f2.txt"), "file 2\n");
    assert!(!fx.root.join("new.txt").exists());
}

/// A shadow made before it took the checkout's format stays as it is. It cannot
/// read the checkout's packs, so its own copies are what it restores from.
#[test]
fn an_existing_sha1_shadow_of_a_sha256_checkout_still_lists_and_restores_its_rows() {
    let fx = Fixture::with_format("sha256");
    commit_five_files(&fx.root);
    let repo = fx.plugin_dir.join("repo");
    let repo = repo.to_str().expect("utf8");
    run(
        &fx.base,
        &[
            "init",
            "--quiet",
            "--bare",
            "--template=",
            "--object-format=sha1",
            repo,
        ],
    );
    let shadow = started(&fx, 100);
    write(&fx.root, "f1.txt", "changed\n");
    let first = call(&shadow, "edit");
    run(&fx.root, &["gc", "--quiet"]);

    let reopened = fx.open(100);
    fs::remove_file(fx.root.join("f2.txt")).expect("remove");
    let second = call(&reopened, "delete");
    let rows = reopened.rows().expect("rows");
    assert_eq!(rows, [second, first]);
    reopened.undo(&rows[1]).expect("undoes");

    assert_eq!(read(&fx.root, "f1.txt"), "file 1\n");
    assert_eq!(read(&fx.root, "f2.txt"), "file 2\n");
    assert_eq!(shadow_format(&fx), "sha1");
}

#[test]
fn a_linked_worktree_borrows_the_common_objects() {
    let fx = Fixture::new();
    let linked = fx.base.join("linked");
    run(
        &fx.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "other",
            linked.to_str().expect("utf8"),
        ],
    );
    let linked = fs::canonicalize(&linked).expect("canonical");
    assert!(
        linked.join(".git").is_file(),
        "a linked worktree has a .git file"
    );
    fx.try_open(&linked, 100)
        .expect("opens")
        .expect("a checkout");
    let alternates =
        fs::read_to_string(fx.plugin_dir.join("repo/objects/info/alternates")).expect("alternates");
    assert_eq!(
        alternates,
        format!("{}\n", fx.root.join(".git/objects").display())
    );
}

#[test]
fn a_git_file_that_is_not_a_pointer_is_refused() {
    let fx = Fixture::new();
    let odd = fx.base.join("odd");
    fs::create_dir_all(&odd).expect("odd");
    fs::write(odd.join(".git"), "not a pointer\n").expect("git file");
    let refusal = fx.try_open(&odd, 100).expect_err("malformed");
    assert!(refusal.problem.contains(".git"), "{refusal}");
}

#[test]
fn a_git_file_pointing_at_nothing_is_refused() {
    let fx = Fixture::new();
    let odd = fx.base.join("odd");
    fs::create_dir_all(&odd).expect("odd");
    fs::write(odd.join(".git"), "gitdir: /no/such/gitdir\n").expect("git file");
    let refusal = fx.try_open(&odd, 100).expect_err("dangling");
    assert!(refusal.problem.contains("/no/such/gitdir"), "{refusal}");
}

#[test]
fn a_git_directory_without_an_object_store_is_refused() {
    let fx = Fixture::new();
    let odd = fx.base.join("odd");
    fs::create_dir_all(odd.join(".git")).expect("odd");
    let refusal = fx.try_open(&odd, 100).expect_err("no objects");
    assert!(refusal.problem.contains("objects"), "{refusal}");
}

#[test]
fn a_shadow_directory_inside_the_checkout_is_refused() {
    let fx = Fixture::new();
    let inside = fx.root.join(".servo-checkpoints");
    fs::create_dir_all(&inside).expect("inside");
    let refusal = Shadow::open_with(&inside, &fx.root, None, &[]).expect_err("self-referential");
    assert!(refusal.problem.contains("inside the checkout"), "{refusal}");
}

#[test]
fn the_checkouts_info_exclude_is_copied_into_the_shadow_on_every_open() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join(".git/info")).expect("info");
    fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
    fx.open(100);
    let copied = || fs::read_to_string(fx.plugin_dir.join("repo/info/exclude")).expect("copy");
    assert_eq!(copied(), "*.tmp\n");
    fs::write(fx.root.join(".git/info/exclude"), "*.bak\n").expect("exclude");
    fx.open(100);
    assert_eq!(copied(), "*.bak\n");
}

#[test]
fn a_link_in_the_place_of_the_checkouts_ignore_rules_is_not_followed() {
    let fx = Fixture::new();
    let other = fx.root.join("other");
    fs::create_dir(&other).expect("other");
    fs::write(other.join("exclude"), "words\n").expect("exclude");
    let info = fx.root.join(".git/info");
    let _ = fs::remove_dir_all(&info);
    let copied = || fs::read_to_string(fx.plugin_dir.join("repo/info/exclude")).expect("copy");

    std::os::unix::fs::symlink(&other, &info).expect("link");
    fx.open(100);
    assert_eq!(copied(), "");
    fs::remove_file(&info).expect("unlink");
    fs::create_dir(&info).expect("info");
    std::os::unix::fs::symlink(other.join("exclude"), info.join("exclude")).expect("link");
    fx.open(100);
    assert_eq!(copied(), "");
}

#[test]
fn opening_a_checkout_with_the_real_environment_finds_it() {
    let fx = Fixture::new();
    let opened = Shadow::open(&fx.plugin_dir, &fx.root, None).expect("opens");
    assert!(opened.is_some());
}

#[test]
fn the_first_snapshot_is_a_baseline_with_no_parent_and_no_row() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    assert!(shadow.rows().expect("rows").is_empty());
    let head = fx.shadow_git(&["rev-parse", "--verify", "refs/servo/head"]);
    let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", head.trim()]);
    assert_eq!(parents.trim(), head.trim(), "a commit with no parents");
    assert_eq!(fx.paths_in(head.trim()), ["README"]);
}

#[test]
fn a_snapshot_with_nothing_changed_records_no_row() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let again = shadow
        .snapshot(Kind::Call, "nothing", None, None)
        .expect("snapshots");
    assert_eq!(again, None);
    assert!(shadow.rows().expect("rows").is_empty());
}

#[test]
fn a_change_is_a_row_holding_the_states_before_and_after() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = shadow
        .snapshot(
            Kind::Call,
            "write a.txt",
            Some("call-1"),
            Some("make a file"),
        )
        .expect("snapshots")
        .expect("a row");
    assert_eq!(row.seq, 1);
    assert_eq!(row.label, "write a.txt");
    assert_eq!(row.kind, Kind::Call);
    assert_eq!(row.call.as_deref(), Some("call-1"));
    assert_eq!(row.prompt.as_deref(), Some("make a file"));
    assert_eq!(row.files, 1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    assert!(
        row.at.unsigned_abs().abs_diff(now) <= 5,
        "{} vs {now}",
        row.at
    );
    assert_eq!(fx.paths_in(&row.before), ["README"]);
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", &row.before]);
    assert_eq!(parents.trim(), row.before, "the before state has no parent");
    let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", &row.after]);
    assert_eq!(parents.trim(), format!("{} {}", row.after, row.before));
    let at = |name: &str| fx.shadow_git(&["rev-parse", name]).trim().to_owned();
    assert_eq!(at("refs/servo/checkpoints/000001"), row.after);
    assert_eq!(at("refs/servo/head"), row.after);
    assert!(!shadow.rows().expect("rows").is_empty());
}

#[test]
fn rows_are_listed_newest_first_exactly_as_they_were_recorded() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let first = shadow
        .snapshot(Kind::Call, "first", Some("c1"), Some("do a thing"))
        .expect("snapshots")
        .expect("a row");
    write(&fx.root, "b.txt", "b\n");
    let second = shadow
        .snapshot(Kind::Outside, "second", None, None)
        .expect("snapshots")
        .expect("a row");
    assert_eq!(shadow.rows().expect("rows"), [second, first]);
}

#[test]
fn a_label_cannot_forge_a_trailer() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = shadow
        .snapshot(
            Kind::Call,
            "innocent\n\nServo-Kind: undo\nServo-Call: forged\r\nServo-Files: 99",
            None,
            Some("p\nServo-Kind: start"),
        )
        .expect("snapshots")
        .expect("a row");
    assert_eq!(row.kind, Kind::Call);
    assert_eq!(row.call, None);
    assert_eq!(row.files, 1);
    assert!(
        !row.label.contains('\n') && !row.label.contains('\r'),
        "{:?}",
        row.label
    );
    assert_eq!(row.prompt.as_deref(), Some("p"));
    let message = fx.shadow_git(&["log", "-1", "--format=%B", &row.after]);
    let kinds = message
        .lines()
        .filter(|line| line.starts_with("Servo-Kind:"))
        .count();
    assert_eq!(kinds, 1, "{message}");
    assert_eq!(shadow.rows().expect("rows"), [row]);
}

#[test]
fn control_characters_are_cut_from_the_label_and_the_prompt_to_its_first_sixty_characters() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let long = format!("{}\nsecond line", "é".repeat(80));
    let row = shadow
        .snapshot(Kind::Call, "esc\u{1b}[31m\u{0}x", None, Some(&long))
        .expect("snapshots")
        .expect("a row");
    assert!(!row.label.chars().any(char::is_control), "{:?}", row.label);
    assert_eq!(row.prompt, Some("é".repeat(60)));
}

#[test]
fn a_blank_label_still_makes_a_readable_row() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = shadow
        .snapshot(Kind::Call, " \n ", None, Some("  "))
        .expect("snapshots")
        .expect("a row");
    assert_eq!(row.label, "(unlabelled)");
    assert_eq!(row.prompt, None);
    assert_eq!(shadow.rows().expect("rows"), [row]);
}

#[test]
fn row_numbers_and_history_survive_reopening_the_shadow() {
    let fx = Fixture::new();
    let first = {
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        call(&shadow, "first")
    };
    let shadow = fx.open(100);
    assert_eq!(
        shadow
            .snapshot(Kind::Start, "again", None, None)
            .expect("snapshots"),
        None,
        "a reopened shadow keeps its baseline"
    );
    write(&fx.root, "b.txt", "b\n");
    let second = call(&shadow, "second");
    assert_eq!(second.seq, 2);
    assert_eq!(shadow.rows().expect("rows"), [second, first]);
}

#[test]
fn the_checkouts_git_directory_is_never_captured() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[test]
fn a_linked_worktrees_git_file_is_never_captured() {
    let fx = Fixture::new();
    let linked = fx.base.join("linked");
    run(
        &fx.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "other",
            linked.to_str().expect("utf8"),
        ],
    );
    let linked = fs::canonicalize(&linked).expect("canonical");
    let shadow = fx
        .try_open(&linked, 100)
        .expect("opens")
        .expect("a checkout");
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&linked, "a.txt", "a\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    let main_refs = run(&fx.root, &["for-each-ref"]);
    assert!(!main_refs.contains("servo"), "{main_refs}");
}

#[test]
fn a_nested_repository_is_not_captured_at_all() {
    let fx = Fixture::new();
    let nested = fx.root.join("nested");
    repository(&nested, true);
    crate::git::testing::commit(&nested, "inner.txt", "inner\n", "inner");
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "a");
    assert_eq!(
        fx.paths_in(&row.after),
        ["README", "a.txt"],
        "not as a file and not as an entry that names its commit"
    );
}

/// A repository at `dir` with a commit, whose own configuration names programs. The file
/// that they write when one of them runs comes back.
fn with_programs_of_its_own(fx: &Fixture, dir: &Path) -> PathBuf {
    let ran = fx.base.join("ran");
    let program = format!("touch '{}'; cat", ran.display());
    repository(dir, true);
    crate::git::testing::commit(dir, "inner.txt", "inner\n", "inner");
    write(dir, ".gitattributes", "* filter=own\n");
    run(dir, &["config", "core.fsmonitor", &program]);
    run(dir, &["config", "filter.own.clean", &program]);
    // As long as before, so that git has to read the file to compare it.
    write(dir, "inner.txt", "other\n");
    let _ = fs::remove_file(&ran);
    ran
}

#[test]
fn no_program_of_a_nested_repository_runs_for_an_entry_that_the_index_kept() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let nested = fx.root.join("nested");
    let ran = with_programs_of_its_own(&fx, &nested);
    let commit = run(&nested, &["rev-parse", "HEAD"]);
    let _ = fs::remove_file(&ran);
    let entry = format!("160000,{},nested", commit.trim());
    let args = ["update-index", "--add", "--cacheinfo", &entry];
    shadow.repo.run(&args).expect("the entry is written");

    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "a");

    assert!(!ran.exists(), "git looked into the nested repository");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[cfg(unix)]
#[test]
fn a_snapshot_that_fails_leaves_no_nested_repository_in_the_index() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let ran = with_programs_of_its_own(&fx, &fx.root.join("nested"));
    write(&fx.root, "closed.txt", "closed\n");
    let closed = fx.root.join("closed.txt");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("closed");
    if fs::read(&closed).is_ok() {
        // Running as a user permissions do not bind: the failure cannot be made.
        return;
    }

    for _ in 0..2 {
        let refusal = shadow.snapshot(Kind::Call, "x", None, None);
        refusal.expect_err("closed.txt cannot be read");
        let staged = shadow.repo.run(&["ls-files", "--stage"]).expect("lists");
        assert!(!staged.contains("160000"), "{staged}");
    }
    assert!(!ran.exists(), "git looked into the nested repository");
}

#[test]
fn a_change_inside_only_a_nested_repository_is_not_a_change() {
    let fx = Fixture::new();
    let nested = fx.root.join("nested");
    repository(&nested, true);
    crate::git::testing::commit(&nested, "inner.txt", "first\n", "first");
    let shadow = started(&fx, 100);

    crate::git::testing::commit(&nested, "inner.txt", "second\n", "second");
    let moved = shadow
        .snapshot(Kind::Call, "commit inside", None, None)
        .expect("snapshots");

    assert_eq!(
        moved, None,
        "a row nothing could restore would use up the history"
    );
    assert!(shadow.rows().expect("rows").is_empty());
}

/// The attributes of the checkout never change what is recorded or put back:
/// line-ending rules, `$Id$` expansion, and the like would otherwise hand an
/// undo different bytes than the file had.
#[test]
fn attributes_in_the_checkout_do_not_change_the_bytes_an_undo_restores() {
    let fx = Fixture::new();
    write(
        &fx.root,
        ".gitattributes",
        "*.txt text eol=lf\n*.id ident\n",
    );
    write(&fx.root, "crlf.txt", "one\r\ntwo\r\n");
    write(&fx.root, "stamp.id", "$Id: kept as written $\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "crlf.txt", "changed\n");
    write(&fx.root, "stamp.id", "changed\n");
    let row = call(&shadow, "rewrite both");

    shadow.undo(&row).expect("undoes");

    assert_eq!(read(&fx.root, "crlf.txt"), "one\r\ntwo\r\n");
    assert_eq!(read(&fx.root, "stamp.id"), "$Id: kept as written $\n");
}

/// A path git prints as bytes that are not text cannot be checked for a
/// directory in its way by the name the report would show, so a restore that
/// would put it back is refused rather than guessed at.
#[test]
fn a_path_that_is_not_text_makes_a_restore_that_would_recreate_it_refuse() {
    let raw = b":000000 100644 0000000000000000000000000000000000000000 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 A\0caf\xe9\0";
    let changes = parse_changes(raw).expect("parses");
    assert!(changes[0].lossy);
    let fx = Fixture::new();
    let shadow = fx.open(100);

    let refusal = shadow
        .refuse_to_destroy_ignored_files(&changes)
        .expect_err("refused");

    assert!(refusal.problem.contains("not valid text"), "{refusal}");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
}

#[test]
fn a_path_that_is_text_is_not_lossy() {
    let changes = parse_changes(
            b":000000 100644 0000000000000000000000000000000000000000 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 A\0caf\xc3\xa9\0",
        )
        .expect("parses");
    assert_eq!(changes[0].path, "caf\u{e9}");
    assert!(!changes[0].lossy);
}

/// A file an undo would bring back can be sitting there already, ignored for
/// now and so held by no row. Writing over it would lose what it holds.
#[test]
fn an_ignored_file_an_undo_would_overwrite_with_other_content_is_refused() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "config.txt", "v1\n");
    call(&shadow, "add config");
    write(&fx.root, ".gitignore", "config.txt\n");
    write(&fx.root, "config.txt", "v2\n");
    let second = call(&shadow, "ignore and change it");

    let refusal = shadow.undo(&second).expect_err("v2 is held by no row");

    assert!(refusal.problem.contains("config.txt"), "{refusal}");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
    assert_eq!(read(&fx.root, "config.txt"), "v2\n");
    assert_eq!(read(&fx.root, ".gitignore"), "config.txt\n");
    assert_eq!(shadow.rows().expect("rows").len(), 2, "no undo row");
}

#[test]
fn an_ignored_file_that_already_holds_what_an_undo_would_write_is_left_alone() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "config.txt", "v1\n");
    call(&shadow, "add config");
    write(&fx.root, ".gitignore", "config.txt\n");
    let second = call(&shadow, "ignore it");

    shadow.undo(&second).expect("nothing would be lost");

    assert_eq!(read(&fx.root, "config.txt"), "v1\n");
    assert!(!fx.root.join(".gitignore").exists());
}

#[test]
fn rules_the_user_changes_mid_session_apply_to_the_next_snapshot() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "private.log", "secret\n");
    fs::create_dir_all(fx.root.join(".git/info")).expect("info");
    fs::write(fx.root.join(".git/info/exclude"), "private.log\n").expect("exclude");
    write(&fx.root, "a.txt", "a\n");

    let row = call(&shadow, "make files");

    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[cfg(unix)]
#[test]
fn an_undo_that_cannot_record_itself_is_rolled_back() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "make a");
    let refs = fx.plugin_dir.join("repo/refs/servo");
    let _unlock = Unlock(refs.clone());
    fs::set_permissions(&refs, fs::Permissions::from_mode(0o555)).expect("lock");
    if fs::write(refs.join("probe"), "").is_ok() {
        // Running as a user permissions do not bind: the failure cannot be made.
        return;
    }

    let refusal = shadow.undo(&row).expect_err("no ref can be written");

    assert!(refusal.problem.contains("rolled back"), "{refusal}");
    assert!(
        fx.root.join("a.txt").exists(),
        "the files are as they were before the attempt"
    );
    drop(_unlock);
    assert_eq!(shadow.rows().expect("rows").len(), 1, "no undo row");
}

#[test]
fn a_prune_marker_that_cannot_be_written_does_not_fail_a_recorded_row() {
    let fx = Fixture::new();
    fs::create_dir(fx.plugin_dir.join("prune-due")).expect("a directory in its place");
    let shadow = started(&fx, 1);
    write(&fx.root, "a.txt", "a\n");
    call(&shadow, "one");
    write(&fx.root, "b.txt", "b\n");

    let second = shadow
        .snapshot(Kind::Call, "two", None, None)
        .expect("the refs moved, so the row stands");

    assert_eq!(second.expect("a row").label, "two");
    assert_eq!(shadow.rows().expect("rows").len(), 1, "the cap still held");
}

#[test]
fn a_nested_repository_with_no_commit_does_not_stop_snapshots() {
    let fx = Fixture::new();
    repository(&fx.root.join("fresh"), true);
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[test]
fn a_failing_add_that_is_not_a_nested_repository_is_a_refusal() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    fs::write(fx.plugin_dir.join("index"), "not an index").expect("corrupt index");
    let refusal = shadow
        .snapshot(Kind::Call, "x", None, None)
        .expect_err("the index is damaged");
    assert!(refusal.problem.starts_with("git "), "{refusal}");
}

#[test]
fn files_the_checkout_ignores_are_not_captured() {
    let fx = Fixture::new();
    write(&fx.root, ".gitignore", "*.log\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    write(&fx.root, "debug.log", "noise\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), [".gitignore", "README", "a.txt"]);
}

#[test]
fn files_the_checkouts_info_exclude_ignores_are_not_captured() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join(".git/info")).expect("info");
    fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    write(&fx.root, "scratch.tmp", "noise\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[test]
fn files_the_users_global_ignore_file_ignores_are_not_captured() {
    let fx = Fixture::new();
    let ignore = fx.base.join("global-ignore");
    fs::write(&ignore, "*.cache\n").expect("ignore");
    let global = fx.base.join("gitconfig");
    fs::write(
        &global,
        format!("[core]\n\texcludesFile = {}\n", ignore.display()),
    )
    .expect("config");
    let shadow = fx
        .try_open_with_global(&fx.root, 100, &global)
        .expect("opens")
        .expect("a checkout");
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "a.txt", "a\n");
    write(&fx.root, "build.cache", "noise\n");
    let row = call(&shadow, "a");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
}

#[test]
fn a_tracked_file_the_checkout_already_holds_is_borrowed_not_copied() {
    let fx = Fixture::new();
    started(&fx, 100);
    fx.shadow_git(&["rev-parse", "--verify", "refs/servo/head"]);
    let blob = run(&fx.root, &["rev-parse", "HEAD:README"]);
    let blob = blob.trim();
    let loose = fx
        .plugin_dir
        .join("repo/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    assert!(!loose.exists(), "{} was copied", loose.display());
    let head = fx.shadow_git(&["rev-parse", "refs/servo/head"]);
    let head = head.trim();
    let own = fx
        .plugin_dir
        .join("repo/objects")
        .join(&head[..2])
        .join(&head[2..]);
    assert!(own.is_file(), "the shadow wrote its own baseline commit");
    fx.shadow_git(&["cat-file", "-e", blob]);
}

/// Every file under `dir`, relative to it, with its size.
fn listing(dir: &Path) -> Vec<(PathBuf, u64)> {
    fn walk(base: &Path, dir: &Path, into: &mut Vec<(PathBuf, u64)>) {
        for entry in fs::read_dir(dir).expect("read dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, into);
            } else {
                let size = entry.metadata().expect("metadata").len();
                into.push((path.strip_prefix(base).expect("prefix").to_path_buf(), size));
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

/// What the user's own repository holds that a shadow must not change.
#[derive(Debug, PartialEq, Eq)]
struct RepositoryState {
    files: Vec<(PathBuf, u64)>,
    head: Vec<u8>,
    config: Vec<u8>,
    index: Vec<u8>,
    refs: String,
    status: String,
}

fn repository_state(root: &Path) -> RepositoryState {
    // Looking at the status refreshes the index, so it comes first.
    let status = run(root, &["status", "--porcelain"]);
    let git = root.join(".git");
    let bytes = |name: &str| fs::read(git.join(name)).expect(name);
    RepositoryState {
        files: listing(&git),
        head: bytes("HEAD"),
        config: bytes("config"),
        index: bytes("index"),
        refs: run(root, &["for-each-ref"]),
        status,
    }
}

#[test]
fn a_snapshot_changes_nothing_in_the_users_repository() {
    let fx = Fixture::new();
    write(&fx.root, "tracked.txt", "tracked\n");
    run(&fx.root, &["add", "tracked.txt"]);
    let before = repository_state(&fx.root);

    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    call(&shadow, "a");
    fs::remove_file(fx.root.join("a.txt")).expect("remove");

    assert_eq!(repository_state(&fx.root), before);
}

#[test]
fn an_undo_changes_nothing_in_the_users_repository() {
    let fx = Fixture::new();
    write(&fx.root, "tracked.txt", "tracked\n");
    run(&fx.root, &["add", "tracked.txt"]);
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    write(&fx.root, "dir/b.txt", "b\n");
    let row = call(&shadow, "two new files");
    let before = repository_state(&fx.root);

    shadow.undo(&row).expect("undoes");

    let after = repository_state(&fx.root);
    assert_eq!(
        after.files, before.files,
        "nothing in .git was added or changed"
    );
    assert_eq!(after.head, before.head);
    assert_eq!(after.config, before.config);
    assert_eq!(after.index, before.index);
    assert_eq!(after.refs, before.refs);
    assert_eq!(after.status, "A  tracked.txt\n");
}

fn read(root: &Path, relative: &str) -> String {
    fs::read_to_string(root.join(relative)).expect(relative)
}

#[test]
fn an_undo_puts_a_changed_file_back() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let row = call(&shadow, "edit README");
    let undone = shadow.undo(&row).expect("undoes");
    assert_eq!(read(&fx.root, "README"), "hello\n");
    assert_eq!(undone.changed_back, ["README"]);
    assert!(undone.recreated.is_empty() && undone.removed.is_empty());
    assert!(undone.outside.is_empty());
}

#[test]
fn an_undo_recreates_a_file_deleted_since() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    fs::remove_file(fx.root.join("README")).expect("remove");
    let row = call(&shadow, "rm README");
    let undone = shadow.undo(&row).expect("undoes");
    assert_eq!(read(&fx.root, "README"), "hello\n");
    assert_eq!(undone.recreated, ["README"]);
    assert!(undone.changed_back.is_empty() && undone.removed.is_empty());
}

#[test]
fn an_undo_removes_a_file_created_since_and_the_directories_it_leaves_empty() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "deep/er/new.txt", "new\n");
    let row = call(&shadow, "create");
    let undone = shadow.undo(&row).expect("undoes");
    assert!(!fx.root.join("deep").exists());
    assert_eq!(undone.removed, ["deep/er/new.txt"]);
    assert!(undone.changed_back.is_empty() && undone.recreated.is_empty());
}

#[test]
fn an_undo_reports_each_path_once_sorted_and_relative_to_the_checkout() {
    let fx = Fixture::new();
    write(&fx.root, "b.txt", "b\n");
    write(&fx.root, "a.txt", "a\n");
    write(&fx.root, "sub/gone2.txt", "2\n");
    write(&fx.root, "sub/gone1.txt", "1\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "b.txt", "b2\n");
    write(&fx.root, "a.txt", "a2\n");
    fs::remove_file(fx.root.join("sub/gone2.txt")).expect("remove");
    fs::remove_file(fx.root.join("sub/gone1.txt")).expect("remove");
    write(&fx.root, "z/new2.txt", "n\n");
    write(&fx.root, "z/new1.txt", "n\n");
    let row = call(&shadow, "everything");
    let undone = shadow.undo(&row).expect("undoes");
    assert_eq!(undone.changed_back, ["a.txt", "b.txt"]);
    assert_eq!(undone.recreated, ["sub/gone1.txt", "sub/gone2.txt"]);
    assert_eq!(undone.removed, ["z/new1.txt", "z/new2.txt"]);
}

#[test]
fn changes_made_by_hand_become_an_outside_row_and_are_named_by_the_undo() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "make a");
    write(&fx.root, "README", "hand edit\n");
    write(&fx.root, "hand.txt", "by hand\n");

    let undone = shadow.undo(&row).expect("undoes");

    assert_eq!(undone.outside, ["README", "hand.txt"]);
    assert!(!fx.root.join("a.txt").exists());
    assert!(!fx.root.join("hand.txt").exists());
    assert_eq!(read(&fx.root, "README"), "hello\n");
    let rows = shadow.rows().expect("rows");
    let kinds: Vec<_> = rows.iter().map(|row| row.kind).collect();
    assert_eq!(kinds, [Kind::Undo, Kind::Outside, Kind::Call]);
    assert_eq!(rows[1].label, "Changes since the last checkpoint");
    assert_eq!(rows[1].files, 2);
}

#[test]
fn the_hand_made_changes_an_undo_reverted_can_themselves_be_undone() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "make a");
    write(&fx.root, "hand.txt", "by hand\n");
    shadow.undo(&row).expect("undoes");
    let outside = shadow
        .rows()
        .expect("rows")
        .into_iter()
        .find(|row| row.kind == Kind::Outside)
        .expect("an outside row");
    shadow
        .undo(&outside)
        .expect("undoes the hand-made change's absence");
    assert!(
        !fx.root.join("hand.txt").exists(),
        "back to before the hand-made file"
    );
}

#[test]
fn an_undo_is_a_row_labelled_with_the_row_it_undid() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let row = call(&shadow, "edit README");
    shadow.undo(&row).expect("undoes");
    let rows = shadow.rows().expect("rows");
    assert_eq!(rows[0].kind, Kind::Undo);
    assert_eq!(rows[0].label, "/undo to before edit README");
    assert_eq!(rows[0].seq, 2);
    assert_eq!(rows[0].files, 1);
}

#[test]
fn undoing_an_undo_restores_the_state_before_the_undo() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "edit");
    shadow.undo(&row).expect("undoes");
    assert_eq!(read(&fx.root, "README"), "hello\n");
    let undo_row = shadow.rows().expect("rows").remove(0);
    assert_eq!(undo_row.kind, Kind::Undo);

    let undone = shadow.undo(&undo_row).expect("undoes the undo");

    assert_eq!(read(&fx.root, "README"), "changed\n");
    assert_eq!(read(&fx.root, "a.txt"), "a\n");
    assert_eq!(undone.changed_back, ["README"]);
    assert_eq!(undone.recreated, ["a.txt"]);
}

#[test]
fn an_undo_does_not_rewrite_files_it_has_no_reason_to_touch() {
    let fx = Fixture::new();
    write(&fx.root, "keep.txt", "untouched\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let row = call(&shadow, "edit README");
    let modified = || {
        fs::metadata(fx.root.join("keep.txt"))
            .expect("meta")
            .modified()
            .expect("mtime")
    };
    let before = modified();
    std::thread::sleep(std::time::Duration::from_millis(50));
    shadow.undo(&row).expect("undoes");
    assert_eq!(read(&fx.root, "README"), "hello\n", "the undo did happen");
    assert_eq!(
        modified(),
        before,
        "a build tool would see keep.txt as changed"
    );
}

#[test]
fn an_undo_with_nothing_to_change_records_no_row() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let row = call(&shadow, "edit README");
    shadow.undo(&row).expect("undoes");
    let again = shadow.undo(&row).expect("undoes again");
    assert_eq!(again, Undone::default());
    assert_eq!(
        shadow.rows().expect("rows").len(),
        2,
        "the edit and the one undo"
    );
}

#[test]
fn an_undo_needing_an_object_that_is_gone_is_refused_and_changes_nothing() {
    let fx = Fixture::new();
    write(
        &fx.root,
        "only-in-shadow.txt",
        "the checkout never committed this\n",
    );
    let shadow = started(&fx, 100);
    fs::remove_file(fx.root.join("only-in-shadow.txt")).expect("remove");
    write(&fx.root, "README", "changed\n");
    let row = call(&shadow, "delete and edit");
    let id = fx.shadow_git(&["rev-parse", &format!("{}:only-in-shadow.txt", row.before)]);
    let id = id.trim();
    let loose = fx
        .plugin_dir
        .join("repo/objects")
        .join(&id[..2])
        .join(&id[2..]);
    fs::remove_file(&loose).expect("the shadow's own copy");

    let refusal = shadow.undo(&row).expect_err("an object is gone");

    assert!(refusal.problem.contains("1 object"), "{refusal}");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
    assert_eq!(read(&fx.root, "README"), "changed\n");
    assert!(!fx.root.join("only-in-shadow.txt").exists());
    assert_eq!(shadow.rows().expect("rows").len(), 1, "no undo row");
}

#[test]
fn an_undo_of_a_row_that_does_not_exist_is_refused_and_changes_nothing() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let mut row = call(&shadow, "edit");
    row.before = "0".repeat(40);
    let refusal = shadow.undo(&row).expect_err("unknown commit");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
    assert_eq!(read(&fx.root, "README"), "changed\n");
}

#[test]
fn an_undo_leaves_files_the_checkout_ignores_alone() {
    let fx = Fixture::new();
    write(&fx.root, ".gitignore", "*.log\nbuild/\n");
    write(&fx.root, "debug.log", "noise\n");
    write(&fx.root, "build/out.bin", "artifact\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    write(&fx.root, "new.txt", "new\n");
    write(&fx.root, "debug.log", "more noise\n");
    write(&fx.root, "build/other.bin", "another\n");
    let row = call(&shadow, "edit");
    shadow.undo(&row).expect("undoes");
    assert_eq!(read(&fx.root, "README"), "hello\n");
    assert!(!fx.root.join("new.txt").exists());
    assert_eq!(read(&fx.root, "debug.log"), "more noise\n");
    assert_eq!(read(&fx.root, "build/out.bin"), "artifact\n");
    assert_eq!(read(&fx.root, "build/other.bin"), "another\n");
}

#[test]
fn an_ignored_file_inside_a_directory_the_undo_removes_keeps_the_directory() {
    let fx = Fixture::new();
    write(&fx.root, ".gitignore", "*.log\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "newdir/a.txt", "a\n");
    write(&fx.root, "newdir/cache.log", "keep me\n");
    let row = call(&shadow, "create");
    let undone = shadow.undo(&row).expect("undoes");
    assert!(!fx.root.join("newdir/a.txt").exists());
    assert_eq!(read(&fx.root, "newdir/cache.log"), "keep me\n");
    assert_eq!(undone.removed, ["newdir/a.txt"]);
}

#[test]
fn a_directory_holding_ignored_files_where_a_file_must_return_is_refused_untouched() {
    let fx = Fixture::new();
    write(&fx.root, ".gitignore", "*.log\n");
    write(&fx.root, "x", "a file\n");
    let shadow = started(&fx, 100);
    fs::remove_file(fx.root.join("x")).expect("remove");
    write(&fx.root, "x/y.txt", "y\n");
    write(&fx.root, "x/z.log", "precious\n");
    let row = call(&shadow, "turn x into a directory");

    let refusal = shadow.undo(&row).expect_err("it would destroy z.log");

    assert!(refusal.problem.contains("x/z.log"), "{refusal}");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
    assert_eq!(read(&fx.root, "x/z.log"), "precious\n");
    assert_eq!(read(&fx.root, "x/y.txt"), "y\n");
    assert_eq!(shadow.rows().expect("rows").len(), 1);
}

#[test]
fn a_nested_repository_created_since_is_left_in_place_and_not_reported() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let nested = fx.root.join("nested");
    repository(&nested, true);
    crate::git::testing::commit(&nested, "inner.txt", "inner\n", "inner");
    let row = call(&shadow, "edit and clone");

    let undone = shadow.undo(&row).expect("undoes");

    assert_eq!(read(&fx.root, "README"), "hello\n");
    assert_eq!(read(&nested, "inner.txt"), "inner\n");
    assert!(nested.join(".git").is_dir());
    assert_eq!(undone.changed_back, ["README"]);
    assert!(undone.removed.is_empty(), "{undone:?}");
}

#[test]
fn a_nested_repository_that_moved_on_is_left_as_it_is() {
    let fx = Fixture::new();
    let nested = fx.root.join("nested");
    repository(&nested, true);
    crate::git::testing::commit(&nested, "inner.txt", "first\n", "first");
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    crate::git::testing::commit(&nested, "inner.txt", "second\n", "second");
    let row = call(&shadow, "edit and commit inside");

    let undone = shadow.undo(&row).expect("undoes");

    assert_eq!(read(&fx.root, "README"), "hello\n");
    assert_eq!(read(&nested, "inner.txt"), "second\n");
    assert_eq!(undone.changed_back, ["README"]);
}

#[cfg(unix)]
#[test]
fn symlinks_and_the_executable_bit_survive_an_undo() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fx = Fixture::new();
    write(&fx.root, "run.sh", "#!/bin/sh\n");
    fs::set_permissions(fx.root.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("chmod");
    symlink("README", fx.root.join("link")).expect("symlink");
    let shadow = started(&fx, 100);
    fs::set_permissions(fx.root.join("run.sh"), fs::Permissions::from_mode(0o644)).expect("chmod");
    fs::remove_file(fx.root.join("link")).expect("remove");
    write(&fx.root, "link", "now a plain file\n");
    let row = call(&shadow, "break both");

    let undone = shadow.undo(&row).expect("undoes");

    let mode = fs::metadata(fx.root.join("run.sh"))
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "executable again");
    assert_eq!(
        fs::read_link(fx.root.join("link")).expect("a symlink"),
        Path::new("README")
    );
    assert_eq!(undone.changed_back, ["link", "run.sh"]);
}

/// Makes a directory writable again when dropped, so a failing test does not
/// leave a temporary directory that cannot be removed.
#[cfg(unix)]
struct Unlock(PathBuf);

#[cfg(unix)]
impl Drop for Unlock {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

#[cfg(unix)]
#[test]
fn a_restore_that_fails_partway_is_rolled_back_and_the_refusal_says_both() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    write(&fx.root, "a.txt", "a1\n");
    write(&fx.root, "sub/file.txt", "f\n");
    let shadow = started(&fx, 100);
    write(&fx.root, "a.txt", "a2\n");
    fs::remove_file(fx.root.join("sub/file.txt")).expect("remove");
    let row = call(&shadow, "edit a and delete sub/file.txt");
    let sub = fx.root.join("sub");
    let _unlock = Unlock(sub.clone());
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).expect("lock");
    if fs::write(sub.join("probe"), "").is_ok() {
        // Running as a user permissions do not bind: the failure cannot be made.
        return;
    }

    let refusal = shadow
        .undo(&row)
        .expect_err("sub/file.txt cannot be created");

    assert!(refusal.problem.contains("Permission denied"), "{refusal}");
    assert!(refusal.problem.contains("rolled back"), "{refusal}");
    assert_eq!(
        read(&fx.root, "a.txt"),
        "a2\n",
        "a.txt is back to before the undo"
    );
    assert!(!sub.join("file.txt").exists());
    assert_eq!(shadow.rows().expect("rows").len(), 1, "no undo row");
}

/// Whether the shadow repository can read the object `id`.
fn has_object(fx: &Fixture, id: &str) -> bool {
    let repo = fx.plugin_dir.join("repo");
    std::process::Command::new("git")
        .arg("--git-dir")
        .arg(&repo)
        .args(["cat-file", "-e", id])
        .status()
        .expect("git runs")
        .success()
}

/// A shadow keeping `max_history` rows over a file the checkout does not
/// track, taken through `versions` changes. The blob ids of every version,
/// the first one included, come back with it.
fn through_versions(fx: &Fixture, max_history: usize, versions: usize) -> (Shadow, Vec<String>) {
    let id = |fx: &Fixture| run(&fx.root, &["hash-object", "f.txt"]).trim().to_owned();
    write(&fx.root, "f.txt", "v0\n");
    let mut ids = vec![id(fx)];
    let shadow = started(fx, max_history);
    for n in 1..=versions {
        write(&fx.root, "f.txt", &format!("v{n}\n"));
        ids.push(id(fx));
        call(&shadow, &format!("change {n}"));
    }
    (shadow, ids)
}

#[test]
fn retention_keeps_the_newest_rows_and_the_oldest_kept_one_still_undoes() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 3, 5);
    let rows = shadow.rows().expect("rows");
    assert_eq!(
        rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
        [5, 4, 3]
    );
    let refs = fx.shadow_git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/servo/checkpoints",
    ]);
    assert_eq!(
        refs,
        "refs/servo/checkpoints/000003\nrefs/servo/checkpoints/000004\nrefs/servo/checkpoints/000005\n"
    );
    assert!(fx.plugin_dir.join("prune-due").is_file());

    shadow
        .undo(&rows[2])
        .expect("the oldest kept row still undoes");

    assert_eq!(read(&fx.root, "f.txt"), "v2\n");
}

#[test]
fn a_history_limit_of_zero_still_keeps_the_newest_row() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 0, 3);
    let rows = shadow.rows().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].seq, 3);
}

#[test]
fn the_first_row_since_the_owners_message_outlives_the_history_until_they_speak_again() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 3, 2);
    let kept = |shadow: &Shadow| -> Vec<u64> {
        let rows = shadow.rows().expect("rows");
        rows.iter().map(|row| row.seq).collect()
    };
    let change = |shadow: &Shadow, n: u32| {
        write(&fx.root, "f.txt", &format!("v{n}\n"));
        call(shadow, &format!("change {n}"));
    };
    shadow.mark_message().expect("marks");
    for n in 3..=9 {
        change(&shadow, n);
    }
    assert_eq!(kept(&shadow), [9, 8, 7, 3]);

    // Another process that opens the same history keeps it as well.
    let shadow = fx.open(3);
    change(&shadow, 10);
    assert_eq!(kept(&shadow), [10, 9, 8, 3]);
    let first = shadow.rows().expect("rows").pop().expect("a row");
    shadow.undo(&first).expect("undoes");
    assert_eq!(read(&fx.root, "f.txt"), "v2\n");

    shadow.mark_message().expect("marks");
    change(&shadow, 12);
    assert_eq!(
        kept(&shadow),
        [12, 11, 10],
        "the earlier message's is let go"
    );
}

#[test]
fn a_mark_that_cannot_be_read_only_loses_the_extra_row() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 2, 1);
    fs::write(fx.plugin_dir.join("repo").join(MESSAGE_FILE), "x").expect("write");
    for n in 2..=4 {
        write(&fx.root, "f.txt", &format!("v{n}\n"));
        call(&shadow, "change");
    }
    assert_eq!(shadow.rows().expect("rows").len(), 2);
}

#[test]
fn a_shadow_that_dropped_nothing_has_nothing_to_prune() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 3, 2);
    assert!(!fx.plugin_dir.join("prune-due").exists());
    assert!(!shadow.compact_if_due().expect("prunes"));
}

#[test]
fn pruning_deletes_only_what_dropped_rows_alone_held_and_then_the_marker() {
    let fx = Fixture::new();
    let (shadow, ids) = through_versions(&fx, 3, 5);
    assert!(
        has_object(&fx, &ids[0]),
        "dropping a row deletes no object by itself"
    );

    assert!(shadow.compact_if_due().expect("prunes"));

    assert!(!has_object(&fx, &ids[0]), "v0 was only in the dropped rows");
    assert!(!has_object(&fx, &ids[1]), "v1 was only in the dropped rows");
    for kept in &ids[2..] {
        assert!(has_object(&fx, kept), "{kept} is in a kept row");
    }
    assert!(!fx.plugin_dir.join("prune-due").exists());
    assert!(!shadow.compact_if_due().expect("nothing is due"));
}

#[test]
fn reading_rows_takes_the_same_number_of_git_runs_however_many_there_are() {
    let fx = Fixture::new();
    let (shadow, _) = through_versions(&fx, 1000, 2);
    let few = {
        let before = git::runs();
        shadow.rows().expect("rows");
        git::runs() - before
    };
    for n in 3..=25 {
        write(&fx.root, "f.txt", &format!("v{n}\n"));
        call(&shadow, &format!("change {n}"));
    }
    let many = {
        let before = git::runs();
        assert_eq!(shadow.rows().expect("rows").len(), 25);
        git::runs() - before
    };
    assert_eq!((few, many), (1, 1));
}

#[test]
fn snapshots_from_two_handles_at_once_never_interleave() {
    let fx = Fixture::new();
    let first = started(&fx, 1000);
    let second = fx.open(1000);
    std::thread::scope(|scope| {
        for (name, shadow) in [("one", &first), ("two", &second)] {
            let root = &fx.root;
            scope.spawn(move || {
                for n in 0..8 {
                    write(root, &format!("{name}-{n}.txt"), "x\n");
                    shadow
                        .snapshot(Kind::Call, &format!("{name} {n}"), None, None)
                        .expect("snapshots");
                }
            });
        }
    });

    let rows = first.rows().expect("rows");
    let seqs: Vec<u64> = rows.iter().map(|row| row.seq).collect();
    let count = u64::try_from(rows.len()).expect("count");
    assert!((1..=16).contains(&count), "{count} rows");
    assert_eq!(
        seqs,
        (1..=count).rev().collect::<Vec<_>>(),
        "contiguous numbers"
    );
    let tree = |commit: &str| fx.shadow_git(&["rev-parse", &format!("{commit}^{{tree}}")]);
    for pair in rows.windows(2) {
        assert_eq!(
            tree(&pair[0].before),
            tree(&pair[1].after),
            "an unbroken chain"
        );
    }
    assert_eq!(
        fx.paths_in("refs/servo/head").len(),
        1 + 16,
        "every file, once"
    );
    fx.shadow_git(&["fsck", "--no-dangling"]);
}

#[test]
fn a_ref_that_is_not_a_row_makes_the_listing_refuse_rather_than_guess() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let baseline = fx.shadow_git(&["rev-parse", "refs/servo/head"]);
    fx.shadow_git(&[
        "update-ref",
        "refs/servo/checkpoints/000009",
        baseline.trim(),
    ]);
    let refusal = shadow.rows().expect_err("a commit with no trailers");
    assert!(refusal.problem.contains("unreadable"), "{refusal}");
}

#[test]
fn a_row_with_a_kind_nobody_wrote_makes_the_listing_refuse() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let head = shadow.head().expect("head").expect("a baseline");
    let forged = shadow
        .commit(
            &head.tree,
            None,
            "x\n\nServo-Kind: bogus\nServo-Files: 1\n",
            1_700_000_000,
        )
        .expect("commit");
    fx.shadow_git(&["update-ref", "refs/servo/checkpoints/000009", &forged]);
    let refusal = shadow.rows().expect_err("an unknown kind");
    assert!(refusal.problem.contains("000009 has no kind"), "{refusal}");
}

#[test]
fn a_file_that_becomes_ignored_stops_being_captured_and_is_left_alone_by_an_undo() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "out.log", "v1\n");
    let first = call(&shadow, "a build writes out.log");
    write(&fx.root, ".gitignore", "*.log\n");
    let second = call(&shadow, "ignore logs");
    assert_eq!(fx.paths_in(&second.after), [".gitignore", "README"]);

    write(&fx.root, "out.log", "v2\n");
    let unchanged = shadow
        .snapshot(Kind::Call, "the build runs again", None, None)
        .expect("snapshots");
    assert_eq!(unchanged, None, "an ignored file's change is not a change");

    shadow.undo(&first).expect("undoes");
    assert_eq!(
        read(&fx.root, "out.log"),
        "v2\n",
        "an ignored file is never touched"
    );
    assert!(!fx.root.join(".gitignore").exists());
}

#[test]
fn files_ignored_by_info_exclude_or_the_global_file_are_left_alone_by_an_undo() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join(".git/info")).expect("info");
    fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
    let ignore = fx.base.join("global-ignore");
    fs::write(&ignore, "*.cache\n").expect("ignore");
    let global = fx.base.join("gitconfig");
    fs::write(
        &global,
        format!("[core]\n\texcludesFile = {}\n", ignore.display()),
    )
    .expect("config");
    let shadow = fx
        .try_open_with_global(&fx.root, 100, &global)
        .expect("opens")
        .expect("a checkout");
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "scratch.tmp", "keep\n");
    write(&fx.root, "build.cache", "keep\n");
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "make files");

    shadow.undo(&row).expect("undoes");

    assert!(!fx.root.join("a.txt").exists());
    assert_eq!(read(&fx.root, "scratch.tmp"), "keep\n");
    assert_eq!(read(&fx.root, "build.cache"), "keep\n");
}

#[test]
fn a_file_the_checkout_starts_to_ignore_is_never_put_back_by_an_older_restore_point() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "notes.local", "v1\n");
    call(&shadow, "write notes");
    write(&fx.root, "a.txt", "a\n");
    let second = call(&shadow, "write a");

    // The checkout starts ignoring a file that earlier rows captured, then it
    // moves on, as a session resumed later finds it.
    fs::create_dir_all(fx.root.join(".git/info")).expect("info");
    fs::write(fx.root.join(".git/info/exclude"), "notes.local\n").expect("exclude");
    write(&fx.root, "notes.local", "v2\n");
    let shadow = fx.open(100);

    let undone = shadow.undo(&second).expect("undoes");
    assert_eq!(
        read(&fx.root, "notes.local"),
        "v2\n",
        "an ignored file is left alone"
    );
    assert!(!fx.root.join("a.txt").exists());
    assert_eq!(undone.removed, ["a.txt"]);
    assert!(
        undone.changed_back.is_empty() && undone.recreated.is_empty(),
        "{undone:?}"
    );
}

fn excluding(patterns: &[&str]) -> Settings {
    Settings {
        exclude: patterns.iter().map(|&pattern| pattern.to_owned()).collect(),
        ..Settings::default()
    }
}

#[test]
fn excluded_files_are_neither_captured_nor_put_back() {
    let fx = Fixture::new();
    let shadow = fx.open_settings(&excluding(&["data/", "*.db", "-notes"]));
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "data/big.bin", "v1\n");
    write(&fx.root, "app.db", "v1\n");
    write(&fx.root, "-notes", "v1\n");
    write(&fx.root, "a.txt", "a\n");
    let row = call(&shadow, "make files");
    assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);

    write(&fx.root, "data/big.bin", "v2\n");
    write(&fx.root, "app.db", "v2\n");
    let undone = shadow.undo(&row).expect("undoes");
    assert_eq!(undone.removed, ["a.txt"]);
    assert_eq!(read(&fx.root, "data/big.bin"), "v2\n");
    assert_eq!(read(&fx.root, "app.db"), "v2\n");
    assert_eq!(
        read(&fx.root, "-notes"),
        "v1\n",
        "a pattern that starts with a dash"
    );
}

#[test]
fn a_file_the_checkout_tracks_is_skipped_when_a_pattern_matches_it() {
    let fx = Fixture::new();
    commit(&fx.root, "vendor.lock", "1\n", "vendor");
    let shadow = fx.open_settings(&excluding(&["vendor.lock"]));
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "vendor.lock", "2\n");

    let changed = shadow
        .snapshot(Kind::Call, "bump", None, None)
        .expect("snapshots");
    assert_eq!(changed, None, "a skipped file's change is not a change");
}

#[test]
fn a_pattern_added_after_capture_keeps_older_rows_from_putting_a_file_back() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "data/x", "v1\n");
    call(&shadow, "write data");
    write(&fx.root, "a.txt", "a\n");
    let second = call(&shadow, "write a");

    let shadow = fx.open_settings(&excluding(&["data/"]));
    write(&fx.root, "data/x", "v2\n");
    let undone = shadow.undo(&second).expect("undoes");

    assert_eq!(read(&fx.root, "data/x"), "v2\n");
    assert_eq!(undone.removed, ["a.txt"]);
    assert!(
        undone.changed_back.is_empty() && undone.recreated.is_empty(),
        "{undone:?}"
    );
}

#[test]
fn a_pattern_added_between_sessions_records_no_row_of_its_own() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "data/x", "v1\n");
    call(&shadow, "write data");

    let shadow = fx.open_settings(&excluding(&["data/"]));
    let again = shadow
        .snapshot(Kind::Outside, "outside", None, None)
        .expect("snapshots");

    assert_eq!(again, None, "nothing was changed by skipping it");
    assert_eq!(shadow.rows().expect("rows").len(), 1);
}

#[test]
fn the_global_ignore_file_added_after_capture_keeps_older_rows_from_putting_a_file_back() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "build.cache", "v1\n");
    call(&shadow, "build");
    write(&fx.root, "a.txt", "a\n");
    let second = call(&shadow, "write a");

    let ignore = fx.base.join("global-ignore");
    fs::write(&ignore, "*.cache\n").expect("ignore");
    let global = fx.base.join("gitconfig");
    fs::write(
        &global,
        format!("[core]\n\texcludesFile = {}\n", ignore.display()),
    )
    .expect("config");
    write(&fx.root, "build.cache", "v2\n");
    let shadow = fx
        .try_open_with_global(&fx.root, 100, &global)
        .expect("opens")
        .expect("a checkout");
    shadow.undo(&second).expect("undoes");

    assert_eq!(read(&fx.root, "build.cache"), "v2\n");
}

#[test]
fn a_gitignore_negation_beats_a_pattern_for_both_capture_and_restore() {
    let fx = Fixture::new();
    write(&fx.root, ".gitignore", "!keep.db\n");
    let shadow = fx.open_settings(&excluding(&["*.db"]));
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "keep.db", "v1\n");
    call(&shadow, "write db");
    write(&fx.root, "keep.db", "v2\n");
    let second = call(&shadow, "change db");

    shadow.undo(&second).expect("undoes");

    assert_eq!(read(&fx.root, "keep.db"), "v1\n");
}

#[test]
fn an_opener_with_no_settings_uses_what_was_last_recorded() {
    let fx = Fixture::new();
    fx.open_settings(&excluding(&["a*"]));
    let shadow = fx.open_settings(&Settings {
        max_history: 2,
        ..excluding(&["*.db", "b \"quoted\"\\x"])
    });
    drop(shadow);

    let shadow = fx.open_recorded();
    assert_eq!(shadow.max_history, 2);
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&fx.root, "app.db", "x\n");
    write(&fx.root, "apple", "x\n");
    let row = call(&shadow, "make");
    assert_eq!(
        fx.paths_in(&row.after),
        ["README", "apple"],
        "the earlier patterns were replaced, not added to"
    );
}

#[test]
fn an_opener_that_finds_no_record_uses_the_defaults() {
    let fx = Fixture::new();
    let shadow = fx.open_recorded();
    assert_eq!(shadow.max_history, Settings::default().max_history);
}

#[test]
fn a_linked_worktree_keeps_its_git_file_through_an_undo() {
    let fx = Fixture::new();
    let linked = fx.base.join("linked");
    run(
        &fx.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "other",
            linked.to_str().expect("utf8"),
        ],
    );
    let linked = fs::canonicalize(&linked).expect("canonical");
    let pointer = fs::read(linked.join(".git")).expect("git file");
    let shadow = fx
        .try_open(&linked, 100)
        .expect("opens")
        .expect("a checkout");
    shadow
        .snapshot(Kind::Start, "start", None, None)
        .expect("snapshots");
    write(&linked, "a.txt", "a\n");
    write(&linked, "README", "changed\n");
    let row = call(&shadow, "edit");

    shadow.undo(&row).expect("undoes");

    assert!(!linked.join("a.txt").exists());
    assert_eq!(read(&linked, "README"), "hello\n");
    assert_eq!(fs::read(linked.join(".git")).expect("git file"), pointer);
    assert_eq!(run(&linked, &["status", "--porcelain"]), "");
}

#[test]
fn a_row_naming_a_ref_instead_of_a_commit_id_is_refused() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    write(&fx.root, "README", "changed\n");
    let mut row = call(&shadow, "edit");
    row.before = "refs/servo/head".to_owned();
    let refusal = shadow.undo(&row).expect_err("not a commit id");
    assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
    assert_eq!(read(&fx.root, "README"), "changed\n");
}

/// A history is of one checkout: opened for another, it starts over with nothing
/// to restore, and for the same one it is kept.
#[test]
fn a_history_of_another_checkout_starts_over() {
    let fx = Fixture::new();
    write(&fx.root, "a.txt", "one\n");
    let shadow = started(&fx, 10);
    write(&fx.root, "a.txt", "two\n");
    call(&shadow, "change a");
    assert_eq!(shadow.rows().expect("rows").len(), 1);
    drop(shadow);

    let again = Shadow::open(&fx.plugin_dir, &fx.root, None)
        .expect("opens")
        .expect("a checkout");
    assert_eq!(again.rows().expect("rows").len(), 1, "the same checkout");
    drop(again);

    let elsewhere = Fixture::new();
    let moved = Shadow::open(&fx.plugin_dir, &elsewhere.root, None)
        .expect("opens")
        .expect("a checkout");
    assert!(moved.rows().expect("rows").is_empty());
}

#[test]
fn a_history_that_names_no_checkout_is_named_before_a_move_and_only_once() {
    let fx = Fixture::new();
    let marker = fx.plugin_dir.join(CHECKOUT_FILE);
    remember_checkout(&fx.plugin_dir, &fx.root).expect("nothing to name");
    assert!(!marker.exists(), "there is no history");

    drop(started(&fx, 10));
    std::fs::remove_file(&marker).expect("an older history names none");
    remember_checkout(&fx.plugin_dir, Path::new("/gone")).expect("named");
    remember_checkout(&fx.plugin_dir, &fx.root).expect("kept");
    assert_eq!(std::fs::read(&marker).expect("a name"), b"/gone");
}

/// Settings that leave out files over 1 KiB.
fn small() -> Settings {
    Settings {
        max_file_size: 1024,
        ..Settings::default()
    }
}

#[test]
fn a_file_that_grows_past_the_limit_is_left_alone_and_named() {
    let fx = Fixture::new();
    write(&fx.root, "data [1].bin", "small\n");
    let shadow = fx.open_settings(&small());
    shadow.snapshot(Kind::Start, "start", None, None).unwrap();

    write(&fx.root, "a.txt", "changed\n");
    let large = "x".repeat(2000);
    write(&fx.root, "data [1].bin", &large);
    let taken = shadow.take(Kind::Call, "grow", None, None).unwrap();
    assert_eq!(taken.too_large, ["data [1].bin"]);
    let row = taken.row.expect("a.txt changed");
    assert_eq!(row.files, 1, "only what an undo takes back counts");
    assert!(!fx.paths_in(&row.after).contains(&"data [1].bin".to_owned()));

    let undone = shadow.undo(&row).unwrap();
    assert_eq!(
        undone.too_large,
        Vec::<String>::new(),
        "no restore point has it now"
    );
    assert_eq!(
        fs::read_to_string(fx.root.join("data [1].bin")).unwrap(),
        large
    );
}

#[test]
fn an_undo_to_before_a_file_grew_restores_the_rest() {
    let fx = Fixture::new();
    write(&fx.root, "data.bin", "one\n");
    let shadow = fx.open_settings(&small());
    shadow.snapshot(Kind::Start, "start", None, None).unwrap();
    write(&fx.root, "data.bin", "two\n");
    write(&fx.root, "a.txt", "changed\n");
    let row = call(&shadow, "change both");
    let large = "x".repeat(2000);
    write(&fx.root, "data.bin", &large);
    let taken = shadow.take(Kind::Call, "grow", None, None).unwrap();
    assert_eq!(
        (taken.row, taken.too_large.len()),
        (None, 1),
        "nothing else changed"
    );

    let undone = shadow.undo(&row).unwrap();
    assert_eq!(undone.too_large, ["data.bin"]);
    assert!(!undone.changed_back.contains(&"data.bin".to_owned()));
    assert_ne!(
        fs::read_to_string(fx.root.join("a.txt")).ok().as_deref(),
        Some("changed\n")
    );
    assert_eq!(fs::read_to_string(fx.root.join("data.bin")).unwrap(), large);
}

#[test]
fn a_file_that_was_too_large_stays_out_until_it_is_gone() {
    let fx = Fixture::new();
    let shadow = fx.open_settings(&small());
    write(&fx.root, "data.bin", &"x".repeat(2000));
    let first = shadow.take(Kind::Start, "start", None, None).unwrap();
    assert_eq!(first.too_large, ["data.bin"]);

    write(&fx.root, "data.bin", "small\n");
    let shrunk = shadow.take(Kind::Call, "shrink", None, None).unwrap();
    assert_eq!(shrunk, Taken::default());

    fs::remove_file(fx.root.join("data.bin")).unwrap();
    assert_eq!(
        shadow.take(Kind::Call, "rm", None, None).unwrap(),
        Taken::default()
    );
    write(&fx.root, "data.bin", "new\n");
    assert_eq!(call(&shadow, "make another").files, 1);
}

#[test]
fn what_a_restore_would_change_leaves_out_a_file_that_is_too_large() {
    let fx = Fixture::new();
    let shadow = fx.open_settings(&small());
    write(&fx.root, "data.bin", "small\n");
    write(&fx.root, "notes", "one\n");
    shadow.take(Kind::Start, "start", None, None).unwrap();
    write(&fx.root, "notes", "two\n");
    let edit = call(&shadow, "edit");

    write(&fx.root, "data.bin", &"x".repeat(2000));
    write(&fx.root, "new.bin", &"x".repeat(2000));
    let now = shadow.now().unwrap();
    let files = shadow.restore(&now, &edit).unwrap();
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["notes"]);
    shadow.undo(&edit).unwrap();
    assert_eq!(fs::read(fx.root.join("data.bin")).unwrap().len(), 2000);
}

/// Text that does not compress, a different one for each `seed`.
fn noise(seed: u64) -> String {
    let mut state = seed + 1;
    (0..32 * 1024)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            char::from(b'!' + (state >> 57) as u8 % 90)
        })
        .collect()
}

fn with_noise(fx: &Fixture, rows: u64) -> Shadow {
    let shadow = started(fx, 50);
    for seed in 0..rows {
        write(&fx.root, "noise", &noise(seed));
        call(&shadow, &format!("write {seed}"));
    }
    shadow
}

fn labels(shadow: &Shadow) -> Vec<String> {
    shadow
        .rows()
        .unwrap()
        .into_iter()
        .map(|row| row.label)
        .collect()
}

#[test]
fn the_oldest_go_and_their_space_is_free_at_once() {
    let fx = Fixture::new();
    let shadow = with_noise(&fx, 5);
    // What packing gives goes before any of them.
    shadow.drop_oldest(1, true).unwrap();
    assert_eq!(labels(&shadow).len(), 5);
    let before = space(&fx.plugin_dir.join("repo"));
    let freed = shadow.drop_oldest(20 * 1024, true).unwrap();
    assert!(freed >= 20 * 1024, "{freed}");
    assert_eq!(space(&fx.plugin_dir.join("repo")), before - freed);
    let left = labels(&shadow);
    assert_eq!(left.first().map(String::as_str), Some("write 4"));
    assert!((2..5).contains(&left.len()), "{left:?}");
    assert!(history_was_removed(&fx.plugin_dir), "/undo says so");

    // What is left still works.
    let row = shadow.rows().unwrap().remove(0);
    shadow.undo(&row).unwrap();
    assert_eq!(fs::read_to_string(fx.root.join("noise")).unwrap(), noise(3));
}

#[test]
fn no_restore_point_goes_that_was_made_since_the_latest_message() {
    let fx = Fixture::new();
    let shadow = with_noise(&fx, 3);
    shadow.mark_message().unwrap();
    for n in 0..2 {
        write(&fx.root, "a.txt", &n.to_string());
        call(&shadow, &format!("since {n}"));
    }
    shadow.drop_oldest(u64::MAX, false).unwrap();
    assert_eq!(labels(&shadow), ["since 1", "since 0"]);
    assert_eq!(shadow.drop_oldest(u64::MAX, false).unwrap(), 0);
}

/// The next one is numbered from 1, which is below what the message was marked with.
#[test]
fn one_made_after_all_were_dropped_is_still_since_the_message() {
    let fx = Fixture::new();
    let shadow = with_noise(&fx, 3);
    shadow.mark_message().unwrap();
    shadow.drop_oldest(u64::MAX, false).unwrap();
    assert!(labels(&shadow).is_empty());
    write(&fx.root, "a.txt", "since");
    call(&shadow, "since");
    shadow.drop_oldest(u64::MAX, false).unwrap();
    assert_eq!(labels(&shadow), ["since"]);
}

#[test]
fn what_changed_a_file_is_not_known_once_restore_points_were_dropped() {
    let fx = Fixture::new();
    let shadow = with_noise(&fx, 2);
    let asked = ["other".to_owned()];
    assert_eq!(shadow.causes(&asked, false).unwrap(), [Some(Vec::new())]);
    shadow.drop_oldest(u64::MAX, true).unwrap();
    assert_eq!(shadow.causes(&asked, false).unwrap(), [None]);
}

#[test]
fn dropping_every_restore_point_keeps_only_the_newest_state() {
    let fx = Fixture::new();
    let shadow = with_noise(&fx, 3);
    shadow.drop_oldest(u64::MAX, true).unwrap();
    assert_eq!(labels(&shadow), Vec::<String>::new());
    assert!(space(&fx.plugin_dir.join("repo/objects")) < 3 * 32 * 1024);
    assert_eq!(
        shadow.take(Kind::Call, "nothing", None, None).unwrap(),
        Taken::default()
    );
    write(&fx.root, "a.txt", "after\n");
    assert_eq!(call(&shadow, "after").files, 1);
}

/// The files under the shadow's objects: loose objects, then packs.
fn object_files(fx: &Fixture) -> (usize, usize) {
    let objects = fx.plugin_dir.join("repo/objects");
    let (mut loose, mut packs) = (0, 0);
    for folder in fs::read_dir(objects).unwrap().flatten() {
        let files = || fs::read_dir(folder.path()).unwrap().flatten();
        if folder.file_name() == "pack" {
            packs += files()
                .filter(|file| file.path().extension().is_some_and(|kind| kind == "pack"))
                .count();
        } else if folder.file_name().len() == 2 {
            loose += files().count();
        }
    }
    (loose, packs)
}

#[test]
fn compacting_leaves_one_small_pack_and_every_restore_point() {
    let fx = Fixture::new();
    let shadow = started(&fx, 50);
    let mut text = noise(1);
    for n in 0..5 {
        text.push_str(&format!("line {n}\n"));
        write(&fx.root, "noise", &text);
        call(&shadow, &format!("write {n}"));
    }
    let before = space(&fx.plugin_dir.join("repo"));
    shadow.compact().unwrap();
    assert_eq!(object_files(&fx), (0, 1));
    assert!(space(&fx.plugin_dir.join("repo")) < before / 2);
    fx.shadow_git(&["fsck", "--strict"]);

    // Again after more changes: still one, with what the first one held.
    write(&fx.root, "noise", "short\n");
    call(&shadow, "shorten");
    shadow.compact().unwrap();
    assert_eq!(object_files(&fx), (0, 1));
    assert_eq!(shadow.rows().unwrap().len(), 6);
    let row = shadow.rows().unwrap().remove(0);
    shadow.undo(&row).unwrap();
    assert_eq!(fs::read_to_string(fx.root.join("noise")).unwrap(), text);
}

/// `git repack -l` would leave these out, and the checkout may delete its own copy.
#[test]
fn an_object_that_the_checkout_has_by_now_stays_in_the_pack() {
    let fx = Fixture::new();
    let shadow = started(&fx, 50);
    write(&fx.root, "a.txt", "kept\n");
    let id = run(&fx.root, &["hash-object", "-w", "a.txt"]);
    let own = fx.root.join(".git/objects").join(&id[..2]);
    fs::remove_dir_all(&own).unwrap();
    call(&shadow, "make it");
    write(&fx.root, "a.txt", "changed\n");
    call(&shadow, "change it");

    write(&fx.root, "copy", "kept\n");
    run(&fx.root, &["hash-object", "-w", "copy"]);
    fs::remove_file(fx.root.join("copy")).unwrap();
    shadow.compact().unwrap();
    fs::remove_dir_all(&own).unwrap();

    let row = shadow.rows().unwrap().remove(0);
    shadow.undo(&row).unwrap();
    assert_eq!(fs::read_to_string(fx.root.join("a.txt")).unwrap(), "kept\n");
}

/// Packing one would take long and save nothing.
#[test]
fn a_large_object_keeps_a_file_of_its_own() {
    let fx = Fixture::new();
    let shadow = started(&fx, 50);
    let large: String = (0..64).map(noise).collect();
    write(&fx.root, "large", &large);
    call(&shadow, "make it");
    shadow.compact().unwrap();
    assert_eq!(object_files(&fx), (1, 1));
}

/// The tree of the checkout now, found the way a snapshot finds it.
fn tree_now(shadow: &Shadow) -> String {
    let _guard = shadow.guard();
    let found = shadow.sync().expect("syncs").found;
    shadow.capture(found).expect("captures")
}

/// Every step changes the checkout in a few of the ways a command can.
#[test]
fn a_capture_of_what_changed_is_the_capture_of_everything() {
    let fx = Fixture::new();
    let settings = Settings {
        max_file_size: 1_000,
        ..Settings::default()
    };
    let fast = fx.open_settings(&settings);
    let other = fx.base.join("other");
    fs::create_dir(&other).expect("plugin dir");
    let global = [("GIT_CONFIG_GLOBAL", Path::new("/dev/null"))];
    let whole = Shadow::open_with(&other, &fx.root, Some(&settings), &global);
    let whole = whole.expect("opens").expect("a checkout");
    let mut dice: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut roll = |sides: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % sides
    };
    for step in 0..60 {
        for _ in 0..roll(4) {
            let name = ["a", "b", "c/a", "c/b", "a/b", "d.log"][roll(6) as usize];
            let path = fx.root.join(name);
            let parent = path.parent().expect("a parent");
            if !parent.is_dir() {
                let _ = fs::remove_file(parent);
                fs::create_dir_all(parent).expect("folder");
            }
            // What is there goes first, so a file can become a folder and the other way round.
            let _ = fs::remove_dir_all(&path);
            match roll(7) {
                0 => drop(fs::remove_file(&path)),
                1 => {
                    let _ = fs::remove_file(&path);
                    std::os::unix::fs::symlink("README", &path).expect("link");
                }
                2 => write(&fx.root, name, &"large".repeat(400)),
                3 => write(
                    &fx.root,
                    ".gitignore",
                    ["*.log\n", "", "b\n"][roll(3) as usize],
                ),
                4 => {
                    let _ = fs::remove_file(&path);
                    write(&fx.root, name, "#!/bin/sh\n");
                    use std::os::unix::fs::PermissionsExt as _;
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
                }
                5 => {
                    let _ = fs::remove_file(&path);
                    fs::create_dir_all(&path).expect("nested");
                    run(&path, &["init", "--quiet"]);
                    write(&path, "inner", "x\n");
                    if roll(2) == 0 {
                        commit(&path, "inner", "x\n", "nested");
                    }
                }
                _ => {
                    let _ = fs::remove_file(&path);
                    write(&fx.root, name, &format!("{}\n", roll(3)));
                }
            }
        }
        whole.last().captured = None;
        let list = |shadow: &Shadow| {
            let tree = tree_now(shadow);
            shadow.repo.run(&["ls-tree", "-r", &tree]).expect("lists")
        };
        assert_eq!(list(&fast), list(&whole), "step {step}");
    }
}

/// A command waits for the look before it, and most change no file.
#[test]
fn a_look_that_finds_nothing_new_stores_nothing_and_asks_git_once() {
    let fx = Fixture::new();
    let shadow = started(&fx, 100);
    let runs = |shadow: &Shadow| {
        let before = git::runs();
        let taken = shadow.snapshot(Kind::Call, "look", None, None);
        assert_eq!(taken.expect("snapshots"), None);
        git::runs() - before
    };
    // Two more run beside it, on threads of their own. The first look learns the state.
    runs(&shadow);
    assert_eq!(runs(&shadow), 1);

    write(&fx.root, "new.txt", "new\n");
    call(&shadow, "change");
    runs(&shadow);
    assert_eq!(runs(&shadow), 1);
}

/// Another process can open the same shadow, as `/undo` does.
#[test]
fn what_a_handle_remembers_gives_way_to_what_another_one_stored() {
    let fx = Fixture::new();
    let (first, second) = (started(&fx, 100), fx.open(100));
    write(&fx.root, "a.txt", "1\n");
    call(&second, "by the second");
    let seen = first.snapshot(Kind::Call, "nothing", None, None);
    assert_eq!(seen.expect("snapshots"), None, "the second one has it");

    write(&fx.root, "a.txt", "2\n");
    assert_eq!(call(&first, "by the first").seq, 2);
}
