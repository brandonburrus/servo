use std::os::unix::fs::symlink;

use super::*;

fn put(folder: &Path, file: &str, text: &str) {
    let at = folder.join(file);
    fs::create_dir_all(at.parent().expect("a folder")).expect("folders");
    fs::write(at, text).expect("a file");
}

fn workflow(shelf: &Path, name: &str, about: &str) {
    let text = format!("---\nname: {name}\ndescription: {about}\n---\n# Go\nGo on.\n");
    put(&shelf.join(name), FILE, &text);
}

fn shelves(root: &Path) -> Shelves {
    let root = fs::canonicalize(root).expect("a folder");
    Shelves {
        project: Some(root.join("project")),
        home: Some(root.join("home")),
        untrusted: None,
    }
}

#[test]
fn the_project_comes_before_the_owner() {
    let root = tempfile::tempdir().expect("a folder");
    let shelves = shelves(root.path());
    assert_eq!(shelves.list(), Listed::default());
    let project = root.path().join("project/.servo/workflows");
    let home = root.path().join("home/workflows");
    workflow(&project, "review", "Ours");
    workflow(&home, "review", "Mine");
    workflow(&home, "convert", "Mine");
    fs::create_dir(home.join("empty")).expect("a folder");
    put(&home, "notes/readme.md", "none");
    let listed = shelves.list();
    let names: Vec<_> = listed
        .found
        .iter()
        .map(|it| (&*it.name, it.scope))
        .collect();
    assert_eq!(
        names,
        [("convert", Scope::User), ("review", Scope::Project)]
    );
    assert_eq!(listed.shadowed.len(), 1);
    let found = shelves.find("review").expect("a workflow");
    assert_eq!(found.read.expect("it is right").description, "Ours");
    for name in ["other", "..", "../workflows/review", "/etc", ""] {
        assert_eq!(shelves.find(name), None, "{name}");
    }
}

#[test]
fn a_folder_has_the_name_of_its_workflow() {
    let root = tempfile::tempdir().expect("a folder");
    let home = root.path().join("home/workflows");
    workflow(&home, "one", "Mine");
    fs::rename(home.join("one"), home.join("two")).expect("a new name");
    let found = shelves(root.path()).find("two").expect("a folder");
    let problems = found.read.expect_err("another name");
    assert!(problems[0].text.contains("both have to be the same"));
}

#[test]
fn a_link_in_a_project_is_not_followed_and_the_owners_own_is() {
    let root = tempfile::tempdir().expect("a folder");
    let elsewhere = root.path().join("elsewhere");
    workflow(&elsewhere, "linked", "Far");
    for shelf in ["project/.servo/workflows", "home/workflows"] {
        fs::create_dir_all(root.path().join(shelf)).expect("a shelf");
        symlink(
            elsewhere.join("linked"),
            root.path().join(shelf).join("linked"),
        )
        .expect("a link");
    }
    let mut shelves = shelves(root.path());
    let found = shelves.find("linked").expect("something is there");
    let problems = found.read.expect_err("a link");
    assert!(problems[0].text.contains("is a link"), "{problems:?}");
    shelves.project = None;
    assert!(shelves.find("linked").expect("the owner's").read.is_ok());
}

#[test]
fn a_copy_has_every_file_and_nothing_that_tools_left() {
    let root = tempfile::tempdir().expect("a folder");
    let home = root.path().join("home/workflows");
    workflow(&home, "one", "Mine");
    put(&home, "one/scripts/run.py", "print(1)");
    put(&home, "one/scripts/__pycache__/run.pyc", "x");
    put(&home, "one/.DS_Store", "x");
    let found = shelves(root.path()).find("one").expect("a workflow");
    let to = root.path().join("copy");
    copy(&found.at, &Place::of_new(&to), &Closed::default()).expect("a copy");
    assert_eq!(
        fs::read_to_string(to.join("scripts/run.py")).expect("a script"),
        "print(1)"
    );
    assert!(to.join(FILE).is_file());
    assert!(!to.join(".DS_Store").exists() && !to.join("scripts/__pycache__").exists());
}

#[test]
fn a_copy_brings_in_nothing_that_the_session_could_not_read() {
    let root = tempfile::tempdir().expect("a folder");
    let home = root.path().join("home/workflows");
    workflow(&home, "one", "Mine");
    put(&home, "one/assets/key", "secret");
    let found = shelves(root.path()).find("one").expect("a workflow");
    let denied = Closed::new(vec![found.at.path().join("assets")], None);
    let refused =
        copy(&found.at, &Place::of_new(&root.path().join("a")), &denied).expect_err("denied");
    assert!(refused.contains("may not read"), "{refused}");
    fs::remove_file(home.join("one/assets/key")).expect("gone");
    symlink("/etc/passwd", home.join("one/assets/key")).expect("a link");
    let refused = copy(
        &found.at,
        &Place::of_new(&root.path().join("b")),
        &Closed::default(),
    )
    .expect_err("a link");
    assert!(refused.contains("key is a link"), "{refused}");
}

#[test]
fn only_the_sessions_own_folder_is_named_by_a_path() {
    let root = tempfile::tempdir().expect("a folder");
    let tmp = root.path().join("tmp");
    workflow(&tmp.join("plans"), "one", "New");
    workflow(root.path(), "two", "Not here");
    let found =
        Found::written(&tmp.join("plans/one"), &tmp, &Shelves::default()).expect("a workflow");
    assert_eq!((found.scope, &*found.name), (Scope::Session, "one"));
    assert!(found.read.is_ok());
    symlink(root.path().join("two"), tmp.join("two")).expect("a link");
    for (at, why) in [
        (
            root.path().join("two"),
            "is not in this session's temporary folder",
        ),
        (tmp.join("two"), "is not in this session's temporary folder"),
        (tmp.clone(), "is not in this session's temporary folder"),
        (tmp.join("plans"), "has no WORKFLOW.md"),
        (tmp.join("none"), "cannot be read"),
    ] {
        let refused = Found::written(&at, &tmp, &Shelves::default()).expect_err("no workflow");
        assert!(refused.contains(why), "{refused}");
    }
}

#[test]
fn what_a_step_names_in_the_folder_has_to_be_there() {
    let root = tempfile::tempdir().expect("a folder");
    let text = "---\nname: a\ndescription: b\n---\n# All\n## Read\n[a](references/a.md) \
                [b](assets/../b.md)\n## Measure\n- run: measure.py --fast\n## Test\n- run: ./b.py\n";
    let workflow = parse(text).expect("a workflow");
    let problems = missing(&workflow, root.path());
    let texts: Vec<_> = problems.iter().map(|it| it.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "there is no `references/a.md` in its folder",
            "there is no `assets/../b.md` in its folder",
            "there is no `scripts/measure.py`"
        ]
    );
    put(root.path(), "references/a.md", "a");
    put(root.path(), "scripts/measure.py", "a");
    assert_eq!(missing(&workflow, root.path()).len(), 1);
}

#[test]
fn that_there_is_no_python_is_said_once() {
    let root = tempfile::tempdir().expect("a folder");
    let text = "---\nname: a\ndescription: b\nsetup: get.py\n---\n# Measure\n- run: measure.py\n\
                # Test\n- run: ./b.sh\n";
    let workflow = parse(text).expect("a workflow");
    put(root.path(), "scripts/get.py", "a");
    put(root.path(), "scripts/measure.py", "a");
    let problems = missing_with(&workflow, root.path(), false);
    let texts: Vec<_> = problems.iter().map(|it| it.text.as_str()).collect();
    let wanted = "`get.py` needs `python3`, and there is none on the PATH";
    assert_eq!(texts, [wanted]);
    assert!(missing_with(&workflow, root.path(), true).is_empty());
}

#[test]
fn the_files_are_shown_and_no_link_is_followed() {
    let root = tempfile::tempdir().expect("a folder");
    let shelves = shelves(root.path());
    let shelf = root.path().join("project/.servo/workflows");
    workflow(&shelf, "review", "Ours");
    put(&shelf, "review/scripts/list.py", "print(1)\n");
    put(&shelf, "review/AGENTS.md", "Read it");
    put(&shelf, "review/.DS_Store", "none");
    put(root.path(), "secret", "a key");
    symlink(root.path().join("secret"), shelf.join("review/key")).expect("a link");
    fs::write(shelf.join("review/picture"), [0, 1, 2]).expect("a file");
    fs::write(shelf.join("review/large"), vec![b'a'; 1024 * 1024 + 1]).expect("a file");
    let found = shelves.find("review").expect("a workflow");
    let (files, left_out) = shown(&found.at).expect("its files");
    let said: Vec<(&str, Result<&str, &str>)> = files
        .iter()
        .map(|file| {
            (
                file.name.as_str(),
                file.text.as_deref().map_err(String::as_str),
            )
        })
        .collect();
    assert!(said[0].1.is_ok_and(|text| text.contains("Ours")));
    assert_eq!(said[0].0, FILE);
    assert_eq!(
        said[1..],
        [
            ("AGENTS.md", Ok("Read it")),
            ("key", Err("key is a link, which is not followed")),
            ("large", Err("It is too large to show here.")),
            ("picture", Err("It is not text.")),
            ("scripts/list.py", Ok("print(1)\n")),
        ]
    );
    assert_eq!(left_out, 0);
}

#[test]
fn a_file_from_elsewhere_is_called_as_a_person_writes_it() {
    let root = Path::new("/work/repo");
    let shelves = Shelves {
        project: Some(root.to_path_buf()),
        home: Some(PathBuf::from("/home/kim/.servo")),
        untrusted: None,
    };
    for (path, called) in [
        (
            "/work/repo/.servo/agents/judge.md",
            ".servo/agents/judge.md",
        ),
        (
            "/home/kim/.agents/skills/tidy/SKILL.md",
            "~/.agents/skills/tidy/SKILL.md",
        ),
        ("/opt/judge.md", "/opt/judge.md"),
    ] {
        assert_eq!(shelves.called(Path::new(path)), called);
    }
}

#[test]
fn a_session_reads_its_own_temporary_folder_and_not_what_is_closed_in_it() {
    let root = tempfile::tempdir().expect("a folder");
    let home = fs::canonicalize(root.path()).expect("a folder");
    let own = home.join("sessions/one/tmp");
    fs::create_dir_all(own.join("keys")).expect("folders");
    let denied = vec![home.join("sessions"), own.join("keys")];
    let closed = Closed::new(denied, Some(&own));
    assert!(!closed.has(&own.join("fix/WORKFLOW.md")));
    assert!(closed.has(&own.join("keys/fix")));
    assert!(closed.has(&home.join("sessions/one/events.jsonl")));
    assert!(closed.has(&home.join("sessions/two/tmp/fix")));
}

#[test]
fn a_project_that_is_not_trusted_holds_its_workflows_back() {
    let root = tempfile::tempdir().expect("a folder");
    workflow(&root.path().join("project/.servo/workflows"), "one", "Ours");
    let mut shelves = shelves(root.path());
    assert!(!shelves.holds_back("one"));
    shelves.untrusted = shelves.project.take();
    assert!(shelves.holds_back("one") && shelves.find("one").is_none());
    assert!(!shelves.holds_back("two") && !shelves.holds_back("../workflows/one"));
}

#[test]
fn a_name_is_replaced_wherever_yaml_has_it() {
    let rest = "---\n\n# Go\nname: stays\n";
    for (front, new) in [
        (
            "name: old\ndescription: x\n",
            Some("name: new\ndescription: x\n"),
        ),
        ("name : old\ndescription: x\n", Some("name: new\n")),
        ("description: x\n\"name\": old\n", Some("\"name\": new\n")),
        ("  name: old\n  description: x\n", Some("  name: new\n")),
        (
            "inputs:\n  name (text): a\nname: old\ndescription: x\n",
            Some("name (text): a\nname: new\n"),
        ),
        ("{ name: old, description: x }\n", None),
        ("name: >\n  old\ndescription: x\n", None),
    ] {
        let text = named(&format!("---\n{front}{rest}"), "new").unwrap();
        assert!(text.ends_with(rest), "{text}");
        assert!(new.is_none_or(|new| text.contains(new)), "{text}");
        assert_eq!(parse(&text).unwrap().name, "new", "{text}");
    }
}
