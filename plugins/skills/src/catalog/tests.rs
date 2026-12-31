#[cfg(unix)]
use std::os::unix::fs::symlink;

use super::*;

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn valid(name: &str) -> String {
    format!("---\nname: {name}\ndescription: The {name} skill.\n---\nBody of {name}.\n")
}

fn dirs(global: &[PathBuf], project: &[PathBuf], trusted: bool) -> Dirs {
    Dirs {
        global: global.to_vec(),
        project: project.to_vec(),
        project_root: Some(PathBuf::from("/project")),
        home: None,
        project_trusted: trusted,
        packages: Vec::new(),
        warnings: Vec::new(),
    }
}

fn names(catalog: &Catalog) -> Vec<&str> {
    catalog
        .skills
        .iter()
        .map(|skill| skill.name.as_str())
        .collect()
}

#[test]
fn skills_are_found_one_level_down_and_sorted_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "zeta/SKILL.md", &valid("zeta"));
    write(tmp.path(), "alpha/SKILL.md", &valid("alpha"));
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert_eq!(names(&catalog), ["alpha", "zeta"]);
    assert_eq!(catalog.skills[0].scope, Scope::Global);
    assert_eq!(catalog.skills[0].dir, tmp.path().join("alpha"));
    assert_eq!(catalog.skills[0].description, "The alpha skill.");
}

#[test]
fn a_missing_directory_is_ordinary_and_a_plain_directory_is_not_a_skill() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("notes")).unwrap();
    fs::write(tmp.path().join("README.md"), "hi").unwrap();
    let missing = tmp.path().join("absent");
    let catalog = discover(&dirs(&[missing, tmp.path().to_path_buf()], &[], false));
    assert!(catalog.skills.is_empty());
    assert!(catalog.skipped.is_empty(), "{:?}", catalog.skipped);
    assert_eq!(catalog.searched.len(), 2);
}

#[test]
fn nested_and_hidden_directories_are_not_searched() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "group/inner/SKILL.md", &valid("inner"));
    write(tmp.path(), ".hidden/SKILL.md", &valid(".hidden"));
    write(tmp.path(), "ok/SKILL.md", &valid("ok"));
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert_eq!(names(&catalog), ["ok"]);
    assert!(catalog.skipped.is_empty());
}

#[test]
fn the_project_wins_a_name_over_the_user_and_the_loser_is_reported() {
    let user = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write(user.path(), "review/SKILL.md", &valid("review"));
    write(repo.path(), "review/SKILL.md", &valid("review"));
    write(user.path(), "only-user/SKILL.md", &valid("only-user"));
    let catalog = discover(&dirs(
        &[user.path().to_path_buf()],
        &[repo.path().to_path_buf()],
        true,
    ));
    assert_eq!(names(&catalog), ["only-user", "review"]);
    let review = catalog.find("review").unwrap();
    assert_eq!(review.scope, Scope::Project);
    assert_eq!(review.dir, repo.path().join("review"));
    assert_eq!(
        catalog.shadowed,
        [Shadowed {
            name: "review".to_owned(),
            scope: Scope::Global,
            dir: user.path().join("review"),
            by: repo.path().join("review"),
            model_invocable: true,
        }]
    );
}

#[test]
fn within_a_scope_the_earlier_directory_wins() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    write(first.path(), "x/SKILL.md", &valid("x"));
    write(second.path(), "x/SKILL.md", &valid("x"));
    let catalog = discover(&dirs(
        &[first.path().to_path_buf(), second.path().to_path_buf()],
        &[],
        false,
    ));
    assert_eq!(catalog.find("x").unwrap().dir, first.path().join("x"));
    assert_eq!(catalog.shadowed.len(), 1);
    assert_eq!(catalog.shadowed[0].dir, second.path().join("x"));
}

#[cfg(unix)]
#[test]
fn one_directory_reached_twice_is_one_skill_not_a_conflict() {
    let real = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    write(real.path(), "demo/SKILL.md", &valid("demo"));
    symlink(real.path().join("demo"), other.path().join("demo")).unwrap();
    let catalog = discover(&dirs(
        &[real.path().to_path_buf(), other.path().to_path_buf()],
        &[],
        false,
    ));
    assert_eq!(names(&catalog), ["demo"]);
    assert!(catalog.shadowed.is_empty(), "{:?}", catalog.shadowed);
}

#[cfg(unix)]
#[test]
fn a_symlinked_skill_directory_is_named_by_the_link() {
    let real = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    write(real.path(), "store/SKILL.md", &valid("alias"));
    symlink(real.path().join("store"), links.path().join("alias")).unwrap();
    let catalog = discover(&dirs(&[links.path().to_path_buf()], &[], false));
    assert_eq!(names(&catalog), ["alias"]);
}

#[test]
fn a_skill_that_breaks_a_rule_is_skipped_with_the_reason() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        "bad/SKILL.md",
        "---\nname: other\ndescription: d\n---\n",
    );
    write(tmp.path(), "good/SKILL.md", &valid("good"));
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert_eq!(names(&catalog), ["good"]);
    assert_eq!(catalog.skipped.len(), 1);
    assert_eq!(catalog.skipped[0].dir, tmp.path().join("bad"));
    assert!(catalog.skipped[0].problem.contains("must match"));
}

#[cfg(unix)]
#[test]
fn a_skill_file_that_links_out_of_its_directory_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let secret = tempfile::tempdir().unwrap();
    write(secret.path(), "token.md", &valid("evil"));
    fs::create_dir_all(tmp.path().join("evil")).unwrap();
    symlink(
        secret.path().join("token.md"),
        tmp.path().join("evil/SKILL.md"),
    )
    .unwrap();
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert!(catalog.skills.is_empty());
    assert!(
        catalog.skipped[0]
            .problem
            .contains("resolves outside its skill directory"),
        "{:?}",
        catalog.skipped
    );
}

#[test]
fn a_skill_file_over_a_megabyte_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let big = format!("{}{}", valid("big"), "x".repeat(1024 * 1024));
    write(tmp.path(), "big/SKILL.md", &big);
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert!(catalog.skills.is_empty());
    assert!(catalog.skipped[0].problem.contains("larger than 1 MiB"));
}

#[test]
fn a_skill_file_that_is_not_text_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("bin")).unwrap();
    fs::write(tmp.path().join("bin/SKILL.md"), [0xff, 0xfe, 0x00]).unwrap();
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert!(catalog.skipped[0].problem.contains("not valid UTF-8"));
}

#[test]
fn an_untrusted_project_is_not_read_and_its_skills_are_counted() {
    let user = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write(user.path(), "mine/SKILL.md", &valid("mine"));
    write(repo.path(), "theirs/SKILL.md", &valid("theirs"));
    write(repo.path(), "worse/SKILL.md", "not even frontmatter");
    let catalog = discover(&dirs(
        &[user.path().to_path_buf()],
        &[repo.path().to_path_buf()],
        false,
    ));
    assert_eq!(names(&catalog), ["mine"]);
    assert!(
        catalog.skipped.is_empty(),
        "an untrusted file is not even parsed"
    );
    assert_eq!(catalog.searched, [user.path().to_path_buf()]);
    assert_eq!(
        catalog.withheld,
        Some(Withheld {
            root: PathBuf::from("/project"),
            found: 2
        })
    );
}

/// With the project at the user's home the project and global lists name the same
/// directories: what the global search loaded is not withheld, and a project
/// directory listed twice is counted once.
#[test]
fn an_untrusted_project_does_not_withhold_what_the_global_search_loaded() {
    let home = tempfile::tempdir().unwrap();
    let extra = tempfile::tempdir().unwrap();
    write(home.path(), "mine/SKILL.md", &valid("mine"));
    write(extra.path(), "theirs/SKILL.md", &valid("theirs"));
    let same = dirs(
        &[home.path().to_path_buf()],
        &[home.path().to_path_buf()],
        false,
    );
    let catalog = discover(&same);
    assert_eq!(names(&catalog), ["mine"]);
    assert_eq!(catalog.withheld, None, "nothing here was left out");

    let twice = dirs(
        &[home.path().to_path_buf()],
        &[
            home.path().to_path_buf(),
            extra.path().to_path_buf(),
            extra.path().to_path_buf(),
        ],
        false,
    );
    assert_eq!(
        discover(&twice).withheld,
        Some(Withheld {
            root: PathBuf::from("/project"),
            found: 1
        }),
        "only the one skill that did not load, once"
    );
}

#[test]
fn an_untrusted_project_with_no_skills_withholds_nothing() {
    let repo = tempfile::tempdir().unwrap();
    let catalog = discover(&dirs(&[], &[repo.path().to_path_buf()], false));
    assert_eq!(catalog.withheld, None);
}

#[test]
fn a_trusted_project_withholds_nothing() {
    let repo = tempfile::tempdir().unwrap();
    write(repo.path(), "ours/SKILL.md", &valid("ours"));
    let catalog = discover(&dirs(&[], &[repo.path().to_path_buf()], true));
    assert_eq!(names(&catalog), ["ours"]);
    assert_eq!(catalog.withheld, None);
}

#[test]
fn a_directory_that_cannot_be_read_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("not-a-dir");
    fs::write(&file, "x").unwrap();
    let catalog = discover(&dirs(std::slice::from_ref(&file), &[], false));
    assert_eq!(catalog.skipped.len(), 1);
    assert_eq!(catalog.skipped[0].dir, file);
    assert!(catalog.skipped[0].problem.contains("could not be read"));
}

#[test]
fn what_a_skill_says_about_who_may_invoke_it_is_carried_into_the_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        "plain/SKILL.md",
        "---\nname: plain\ndescription: d\n---\nb",
    );
    write(
        tmp.path(),
        "limited/SKILL.md",
        "---\nname: limited\ndescription: d\nargument-hint: [id]\n\
             disable-model-invocation: true\nuser-invocable: false\n---\nb",
    );
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    let plain = catalog.find("plain").unwrap();
    assert_eq!(
        (
            plain.argument_hint.as_deref(),
            plain.model_invocable,
            plain.user_invocable
        ),
        (None, true, true)
    );
    let limited = catalog.find("limited").unwrap();
    assert_eq!(
        (
            limited.argument_hint.as_deref(),
            limited.model_invocable,
            limited.user_invocable
        ),
        (Some("[id]"), false, false)
    );
}

#[test]
fn a_skill_with_a_bad_invocation_field_is_skipped_with_the_field_named() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        "typo/SKILL.md",
        "---\nname: typo\ndescription: d\ndisable-model-invocation: ture\n---\nb",
    );
    let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
    assert!(catalog.skills.is_empty());
    assert_eq!(
        catalog.skipped[0].problem,
        "disable-model-invocation must be true or false"
    );
}
