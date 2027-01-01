use std::os::unix::fs::PermissionsExt as _;

use servo_agent_plugin_sdk::{ChangeStatus, LineSide};

use super::super::agent::{Owner, Sandboxes, Scratch, start};
use super::super::testing::{commit, repository, run};
use super::*;

/// A checkout and a folder for the plugin beside it.
struct World {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(empty: bool) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        repository(&repo, empty);
        Self {
            _temp: temp,
            base,
            repo,
        }
    }

    fn compared(&self) -> Compared {
        Compared::at(&self.repo, &self.base.join("plugin")).expect("a checkout")
    }

    fn write(&self, name: &str, text: &str) {
        put(&self.repo, name, text);
    }

    fn uncommitted(&self) -> Vec<String> {
        said_of(&self.compared().uncommitted().expect("compares").files)
    }

    /// The changed lines of one uncommitted file, or what there is instead of them.
    fn lines(&self, path: &str) -> Vec<String> {
        let files = self.compared().uncommitted().expect("compares").files;
        let file = files
            .iter()
            .find(|file| file.path == path)
            .expect("changed");
        match self.compared().hunks(file, 3).expect("hunks") {
            FileDiff::Hunks { hunks } => hunks
                .into_iter()
                .flat_map(|hunk| hunk.lines)
                .filter(|line| line.side != LineSide::Both)
                .map(|line| match line.side {
                    LineSide::Before => format!("-{}", line.text),
                    _ => format!("+{}", line.text),
                })
                .collect(),
            other => vec![format!("{other:?}")],
        }
    }
}

fn put(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    fs::write(path, text).expect("write");
}

fn said_of(files: &[ChangedFile]) -> Vec<String> {
    let said = files.iter().map(|file| {
        let letter = match file.status {
            ChangeStatus::Added => 'A',
            ChangeStatus::Deleted => 'D',
            ChangeStatus::Renamed => 'R',
            _ => 'M',
        };
        let counts = match (file.counts, file.filtered) {
            (_, true) => "filtered".to_owned(),
            (Some(counts), _) => format!("+{} -{}", counts.added, counts.removed),
            (None, _) => "binary".to_owned(),
        };
        format!("{letter} {} {counts}", file.path)
    });
    said.collect()
}

fn sandboxed(line: &str) -> Result<String, String> {
    let output = Command::new("bash")
        .args(["-c", line])
        .output()
        .expect("bash runs");
    let printed = [output.stderr, output.stdout].concat();
    Ok(String::from_utf8_lossy(&printed).into_owned())
}

#[test]
fn staged_unstaged_and_new_files_are_all_uncommitted() {
    let world = World::new(false);
    commit(&world.repo, "gone", "1\n2\n", "add gone");
    commit(&world.repo, "old name", "a\nb\nc\nd\n", "fix: round once");
    world.write(".gitignore", "*.log\n");
    world.write("README", "hello\nstaged\n");
    run(&world.repo, &["add", "README"]);
    world.write("README", "hello\nstaged\nand not\n");
    world.write("new/file", "x\n");
    world.write("noise.log", "x\n");
    fs::remove_file(world.repo.join("gone")).unwrap();
    fs::rename(world.repo.join("old name"), world.repo.join("new name")).unwrap();

    let index = fs::read(world.repo.join(".git/index")).unwrap();
    let objects = run(&world.repo, &["count-objects"]);
    let found = world.compared().uncommitted().expect("compares");
    assert_eq!(found.from, From::Commit("fix: round once".to_owned()));
    assert_eq!(
        said_of(&found.files),
        [
            "A .gitignore +1 -0",
            "M README +2 -0",
            "D gone +0 -2",
            "R new name +0 -0",
            "A new/file +1 -0",
        ]
    );
    let renamed = &found.files[3];
    assert_eq!(renamed.renamed_from.as_deref(), Some("old name"));
    assert_eq!(world.lines("README"), ["+staged", "+and not"]);
    assert_eq!(world.lines("gone"), ["-1", "-2"]);
    // The owner's own repository is as it was.
    assert_eq!(fs::read(world.repo.join(".git/index")).unwrap(), index);
    assert_eq!(run(&world.repo, &["count-objects"]), objects);
}

#[test]
fn without_a_commit_every_file_is_new() {
    let world = World::new(true);
    world.write("a", "1\n");
    let found = world.compared().uncommitted().expect("compares");
    assert_eq!(found.from, From::Nothing);
    assert_eq!(said_of(&found.files), ["A a +1 -0"]);
    assert_eq!(world.lines("a"), ["+1"]);
    assert_eq!(world.compared().default_branch(), Ok(None));
}

#[test]
fn nothing_the_repository_names_is_run_and_nothing_it_says_hides_a_change() {
    let world = World::new(false);
    let ran = world.base.join("ran");
    let evil = world.base.join("evil");
    fs::write(&evil, format!("#!/bin/sh\ntouch {}\ncat\n", ran.display())).unwrap();
    fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
    let evil = evil.to_str().unwrap();
    for key in [
        "core.fsmonitor",
        "diff.external",
        "diff.evil.command",
        "diff.evil.textconv",
        "filter.evil.clean",
        "filter.evil.smudge",
        "filter.evil.process",
    ] {
        run(&world.repo, &["config", key, evil]);
    }
    let hooks = world.repo.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in ["post-index-change", "pre-commit", "reference-transaction"] {
        fs::copy(evil, hooks.join(hook)).unwrap();
    }
    world.write(".gitattributes", "* -diff\nkept.* filter=evil diff=evil\n");
    world.write("README", "hello\nmore\n");
    world.write("kept.txt", "content\n");
    world.write("+q", "odd\n");
    assert_eq!(
        world.uncommitted(),
        [
            "A +q +1 -0",
            "A .gitattributes +2 -0",
            "M README +1 -0",
            "A kept.txt filtered",
        ]
    );
    assert_eq!(world.lines("README"), ["+more"]);
    assert_eq!(world.lines("+q"), ["+odd"]);
    assert_eq!(world.lines("kept.txt"), ["Filtered"]);
    let files = world.compared().uncommitted().unwrap().files;
    assert_eq!(files[3].sizes, (None, Some(8)));
    assert!(!ran.exists());
}

#[test]
fn a_filtered_file_that_did_not_change_is_not_listed() {
    let world = World::new(false);
    run(&world.repo, &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&world.repo, &["config", "filter.up.smudge", "tr A-Z a-z"]);
    world.write(".gitattributes", "*.big filter=up\n");
    world.write("a.big", "content\n");
    run(&world.repo, &["add", "."]);
    run(&world.repo, &["commit", "--quiet", "-m", "big"]);
    // An index as new as a file has git read the file again.
    let index = fs::File::options()
        .write(true)
        .open(world.repo.join(".git/index"))
        .unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    index.set_modified(later).unwrap();
    assert!(world.uncommitted().is_empty(), "{:?}", world.uncommitted());
}

#[test]
fn line_endings_are_compared_the_way_the_checkout_keeps_them() {
    let world = World::new(false);
    commit(&world.repo, "dos", "one\ntwo\n", "dos");
    run(&world.repo, &["config", "core.autocrlf", "true"]);
    world.write("dos", "one\r\ntwo\r\nthree\r\n");
    assert_eq!(world.uncommitted(), ["M dos +1 -0"]);
}

#[test]
fn a_binary_file_has_sizes_and_no_lines() {
    let world = World::new(false);
    world.write("pic", "a\0b");
    assert_eq!(world.uncommitted(), ["A pic binary"]);
    assert_eq!(world.lines("pic"), ["Binary"]);
    let files = world.compared().uncommitted().unwrap().files;
    assert_eq!(files[0].sizes, (None, Some(3)));
}

#[test]
fn a_long_file_is_not_shown_and_is_still_counted() {
    let world = World::new(false);
    world.write("long", &"0123456789\n".repeat(100_000));
    world.write("many", &"x\n".repeat(20_001));
    assert_eq!(
        world.uncommitted(),
        ["A long +100000 -0", "A many +20001 -0"]
    );
    assert_eq!(world.lines("long"), ["TooLarge"]);
    assert_eq!(world.lines("many"), ["TooLarge"]);
}

#[test]
fn a_nested_repository_is_one_line_and_an_empty_one_is_nothing() {
    let world = World::new(false);
    repository(&world.repo.join("nested"), false);
    repository(&world.repo.join("empty"), true);
    world.write("a", "1\n");
    assert_eq!(world.uncommitted(), ["A a +1 -0", "A nested +1 -0"]);
    let head = run(&world.repo.join("nested"), &["rev-parse", "HEAD"]);
    assert_eq!(
        world.lines("nested"),
        [format!("+Commit {} of a nested repository", head.trim())]
    );
}

#[test]
fn an_index_that_is_split_or_gone_is_made_from_the_commit() {
    let world = World::new(false);
    world.write("README", "hello\nmore\n");
    run(&world.repo, &["update-index", "--split-index"]);
    assert_eq!(world.uncommitted(), ["M README +1 -0"]);
    fs::remove_file(world.repo.join(".git/index")).unwrap();
    assert_eq!(world.uncommitted(), ["M README +1 -0"]);
}

#[test]
fn a_file_can_still_be_read_as_it_was_after_it_changed_again() {
    let world = World::new(false);
    world.write("README", "hello\nfirst\n");
    let files = world.compared().uncommitted().unwrap().files;
    world.write("README", "hello\nsecond\n");
    assert_eq!(world.uncommitted(), ["M README +1 -0"]);
    let FileDiff::Hunks { hunks } = world.compared().hunks(&files[0], 3).unwrap() else {
        panic!("lines");
    };
    assert_eq!(hunks[0].lines[1].text, "first");

    forget(&world.base.join("plugin"));
    assert!(!world.base.join("plugin/changes").exists());
}

#[test]
fn a_branch_is_compared_with_where_it_left_the_default_one() {
    let world = World::new(false);
    assert_eq!(world.compared().default_branch(), Ok(None), "it is main");
    run(&world.repo, &["switch", "--quiet", "-c", "fix"]);
    commit(&world.repo, "fix.txt", "1\n", "fix");
    run(&world.repo, &["switch", "--quiet", "main"]);
    commit(&world.repo, "main.txt", "1\n", "main goes on");
    run(&world.repo, &["switch", "--quiet", "fix"]);
    world.write("open.txt", "1\n");

    let compared = world.compared();
    assert_eq!(compared.default_branch(), Ok(Some("main".to_owned())));
    let found = compared.branch("main").expect("compares");
    assert_eq!(
        said_of(&found.files),
        ["A fix.txt +1 -0", "A open.txt +1 -0"]
    );
    assert_eq!(
        found.from,
        From::Branch {
            branch: Some("fix".to_owned()),
            default: "main".to_owned()
        }
    );
}

#[test]
fn what_the_remote_calls_its_default_goes_before_a_local_name() {
    let world = World::new(false);
    let head = run(&world.repo, &["rev-parse", "HEAD"]);
    run(
        &world.repo,
        &["update-ref", "refs/remotes/origin/trunk", head.trim()],
    );
    run(
        &world.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    commit(&world.repo, "a", "1\n", "ahead");
    let compared = world.compared();
    assert_eq!(
        compared.default_branch(),
        Ok(Some("origin/trunk".to_owned()))
    );
    let found = compared.branch("origin/trunk").expect("compares");
    assert_eq!(said_of(&found.files), ["A a +1 -0"]);

    run(&world.repo, &["branch", "-m", "main", "work"]);
    run(
        &world.repo,
        &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"],
    );
    assert_eq!(world.compared().default_branch(), Ok(None));
    run(&world.repo, &["branch", "master"]);
    let default = world.compared().default_branch();
    assert_eq!(default, Ok(Some("master".to_owned())));
}

#[test]
fn an_agent_is_compared_with_where_it_started_in_its_worktree_and_after() {
    let world = World::new(false);
    world.write("mine", "not committed\n");
    let root = world.base.join("trees");
    let scratch = tempfile::tempdir().unwrap();
    let run_in = Sandboxes {
        files: &sandboxed,
        refs: &sandboxed,
    };
    let scratch = Scratch {
        dir: scratch.path(),
        unread: &|_| false,
    };
    let held = start(
        &world.repo,
        &root,
        Owner::Agent(Some("csv")),
        "ses_1",
        scratch,
        run_in,
    )
    .expect("starts")
    .worktree;
    let tree = Tree::find(&held, Some(&root)).unwrap().unwrap();
    let path = tree.attach(&sandboxed).expect("attached");
    tree.fill(&path, &sandboxed).expect("filled");
    tree.settle(&path).expect("settled");
    put(&path, "export", "1\n2\n");

    let compared = world.compared();
    let agent = |compared: &Compared| compared.agent("agents/csv", Some(&root));
    let found = agent(&compared).expect("compares");
    assert_eq!(said_of(&found.files), ["A export +2 -0"], "not mine");
    assert_eq!(found.from, From::Agent { there: true });
    assert_eq!(found.root.as_deref(), Some(&*path), "its own copy");
    assert!(matches!(
        compared.hunks(&found.files[0], 3),
        Ok(FileDiff::Hunks { .. })
    ));

    let tree = Tree::find(&held, Some(&root)).unwrap().unwrap();
    run(&path, &["add", "export"]);
    run(&path, &["commit", "--quiet", "-m", "export"]);
    let looking = Some((scratch, run_in.files));
    tree.end(looking, run_in.refs, true, false).expect("ended");
    assert!(!path.exists());
    let found = agent(&compared).expect("compares");
    assert_eq!(said_of(&found.files), ["A export +2 -0"]);
    assert_eq!(found.from, From::Agent { there: false });
    assert_eq!(found.root, None);

    run(&world.repo, &["branch", "-D", "agents/csv"]);
    assert!(agent(&compared).unwrap_err().problem.contains("gone"));
    assert!(compared.agent("agents/other", Some(&root)).is_err());
}

#[test]
fn a_linked_worktree_is_compared_by_its_own_index() {
    let world = World::new(false);
    let linked = world.base.join("linked");
    run(
        &world.repo,
        &["worktree", "add", "--quiet", linked.to_str().unwrap()],
    );
    put(&linked, "README", "hello\nthere\n");
    let compared = Compared::at(&linked, &world.base.join("plugin")).unwrap();
    let files = compared.uncommitted().expect("compares").files;
    assert_eq!(said_of(&files), ["M README +1 -0"]);
}

#[test]
fn a_link_in_the_place_of_the_ignore_rules_is_not_followed() {
    let world = World::new(false);
    world.write("other", "words\n");
    let exclude = world.repo.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().expect("a folder")).expect("info");
    let _ = fs::remove_file(&exclude);
    std::os::unix::fs::symlink(world.repo.join("other"), &exclude).expect("link");

    assert_eq!(world.uncommitted(), ["A other +1 -0"]);
    let copies = Command::new("find")
        .arg(world.base.join("plugin"))
        .args(["-path", "*/info/exclude", "-size", "+0"])
        .output()
        .expect("find runs");
    assert!(copies.status.success() && copies.stdout.is_empty());
}
