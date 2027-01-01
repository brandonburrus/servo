use std::process::Command;

use super::*;
use crate::by_hand;
use crate::suggest::{Because, Flow, Helper, Skill, Stands};

/// Run git in `root` as somebody, and give what it printed.
pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=Ada", "-c", "user.email=ada@example.com"];
    let done = Command::new("git")
        .args(who)
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let why = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(done.status.success(), "{args:?}: {why}");
    String::from_utf8(done.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// Make `root` a repository on `main` with what is in it.
pub(crate) fn repository(root: &Path) {
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    git(root, &["config", "user.name", "Ada"]);
    git(root, &["config", "user.email", "ada@example.com"]);
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
}

struct Here {
    _home: tempfile::TempDir,
    root: PathBuf,
    repository: Repository,
}

const AGENTS: &str = "# Rules\n\n- Be kind\n\nOne\nTwo\nThree\nFour\n";

fn here() -> Here {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("shop");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("AGENTS.md"), AGENTS).unwrap();
    repository(&root);
    Here {
        repository: Repository::at(&root, &home.path().join("commits"))
            .unwrap()
            .unwrap(),
        root,
        _home: home,
    }
}

impl Here {
    fn edit(&self, path: &str, old: Option<&str>, new: &str) -> Edit {
        Edit {
            file: self.root.join(path),
            old: old.map(str::to_owned),
            new: new.to_owned(),
        }
    }

    fn adds(&self, line: &str) -> Edit {
        self.edit("AGENTS.md", Some(AGENTS), &format!("{AGENTS}- {line}\n"))
    }

    /// The state of the checkout, which no branch changes.
    fn state(&self) -> String {
        git(&self.root, &["status", "--porcelain", "--branch"])
    }
}

#[test]
fn a_change_goes_to_a_new_branch_beside_the_open_files() {
    let here = here();
    fs::write(here.root.join("AGENTS.md"), "mine\n").unwrap();
    fs::write(here.root.join("staged"), "x").unwrap();
    git(&here.root, &["add", "staged"]);
    let before = here.state();
    let flow = here.edit(".servo/workflows/a/a.yaml", None, "steps\n");
    let edits = [here.adds("Use pnpm"), flow];
    let message = "Add a line\n\nUse pnpm";
    let added = here
        .repository
        .add(To::New, "Use pnpm, always!", &edits, message);
    let (branch, commit) = added.unwrap();
    assert_eq!(branch, "reflect/use-pnpm-always");
    assert_eq!(here.state(), before);
    assert_eq!(
        fs::read_to_string(here.root.join("AGENTS.md")).unwrap(),
        "mine\n"
    );
    assert!(!here.root.join(".servo").exists());
    let changed = git(&here.root, &["diff", "--name-only", "main", &branch]);
    assert_eq!(changed, ".servo/workflows/a/a.yaml\nAGENTS.md");
    let says = git(&here.root, &["log", "-1", "--format=%s|%b", &branch]);
    assert_eq!(says, "Add a line|Use pnpm");

    let again = here
        .repository
        .add(To::New, "Use pnpm, always!", &edits, message);
    assert_eq!(again.unwrap().0, "reflect/use-pnpm-always-2");
    let more = [here.edit("new.md", None, "x\n")];
    let more = here
        .repository
        .add(To::Last(&branch), "", &more, "More")
        .unwrap();
    assert_eq!(more.0, branch);
    assert_eq!(
        git(&here.root, &["rev-parse", &format!("{branch}^")]),
        commit
    );
}

#[test]
fn two_lines_for_the_same_place_both_go_to_the_last_branch() {
    let here = here();
    let own = &here.repository;
    let (branch, _) = own.add(To::New, "a", &[here.adds("a")], "m").unwrap();
    own.add(To::Last(&branch), "", &[here.adds("b")], "m")
        .unwrap();
    let says = git(&here.root, &["show", &format!("{branch}:AGENTS.md")]);
    assert_eq!(says, format!("{AGENTS}- a\n- b"));
    let changed = format!("{AGENTS}- c\n").replace("Four", "4");
    let changed = here.edit("AGENTS.md", Some(AGENTS), &changed);
    let why = own.add(To::Last(&branch), "", &[changed], "m").unwrap_err();
    assert!(why.ends_with("Use a new branch instead."), "{why}");
}

#[test]
fn a_new_branch_starts_from_what_github_has() {
    let here = here();
    let first = git(&here.root, &["rev-parse", "HEAD"]);
    git(
        &here.root,
        &["update-ref", "refs/remotes/origin/main", &first],
    );
    fs::write(here.root.join("AGENTS.md"), format!("New top\n{AGENTS}")).unwrap();
    git(&here.root, &["commit", "--quiet", "-am", "not pushed"]);
    let old = format!("New top\n{AGENTS}");
    let edit = here.edit("AGENTS.md", Some(&old), &format!("{old}- Use pnpm\n"));
    let added = here.repository.add(To::New, "a", &[edit], "m");
    let (branch, _) = added.unwrap();
    assert_eq!(
        git(&here.root, &["rev-parse", &format!("{branch}^")]),
        first
    );
    let says = git(&here.root, &["show", &format!("{branch}:AGENTS.md")]);
    assert_eq!(says, format!("{AGENTS}- Use pnpm"));
}

#[test]
fn a_line_that_is_only_in_the_open_files_does_not_go_along() {
    let here = here();
    let own = format!("{AGENTS}- Mine alone\n");
    for (place, new) in [
        ("after it", format!("{own}- Use pnpm\n")),
        ("before it", format!("{AGENTS}- Use pnpm\n- Mine alone\n")),
    ] {
        let edit = here.edit("AGENTS.md", Some(&own), &new);
        let (branch, _) = here.repository.add(To::New, "a", &[edit], "m").unwrap();
        let says = git(&here.root, &["show", &format!("{branch}:AGENTS.md")]);
        assert_eq!(says, format!("{AGENTS}- Use pnpm"), "{place}");
    }
}

#[test]
fn another_name_for_a_branch_is_left_alone() {
    let here = here();
    let own = &here.repository;
    let (branch, commit) = own.add(To::New, "a", &[here.adds("a")], "m").unwrap();
    git(&here.root, &["update-ref", "refs/heads/mine", &commit]);
    let named = format!("refs/heads/{branch}");
    git(&here.root, &["symbolic-ref", &named, "refs/heads/mine"]);
    assert!(!own.takes_more(&branch));
    let why = own.take_back(&branch, &commit, true).unwrap_err();
    assert_eq!(why, format!("{branch} is another branch now"));
    assert_eq!(git(&here.root, &["rev-parse", "mine"]), commit);
}

#[test]
fn a_default_branch_that_was_renamed_is_not_used() {
    let here = here();
    let head = ["symbolic-ref", "refs/remotes/origin/HEAD"];
    git(&here.root, &[head[0], head[1], "refs/remotes/origin/gone"]);
    assert_eq!(here.repository.default_branch(), None);
    git(
        &here.root,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    assert_eq!(here.repository.default_branch().as_deref(), Some("main"));
}

#[test]
fn what_does_not_fit_the_branch_is_refused() {
    let here = here();
    let add = |edit: Edit| here.repository.add(To::New, "a", &[edit], "m").unwrap_err();
    let other = "Accept it into your open files instead.";
    assert_eq!(
        add(here.edit("AGENTS.md", None, "x\n")),
        format!("main has another file AGENTS.md already. {other}")
    );
    assert_eq!(
        add(here.edit("gone.md", Some("a\n"), "x\n")),
        format!("main has no file gone.md. {other}")
    );
    assert_eq!(
        add(here.edit("AGENTS.md", Some("- Be fast\n"), "- Be slow\n")),
        format!("AGENTS.md says something else there on main. {other}")
    );
    let same = here.edit("AGENTS.md", Some(AGENTS), AGENTS);
    assert_eq!(add(same), "main has it already");
    let mut outside = here.adds("x");
    outside.file = "/elsewhere/AGENTS.md".into();
    assert!(add(outside).ends_with("is not in the project"));
    assert_eq!(
        git(&here.root, &["branch", "--format=%(refname:short)"]),
        "main"
    );
}

#[test]
fn a_branch_that_is_open_or_gone_takes_no_more() {
    let here = here();
    let (branch, commit) = here
        .repository
        .add(To::New, "a", &[here.adds("a")], "m")
        .unwrap();
    assert!(here.repository.takes_more(&branch));
    git(&here.root, &["switch", "--quiet", &branch]);
    assert_eq!(here.repository.open().as_deref(), Some(&*branch));
    assert!(!here.repository.takes_more(&branch));
    let more = here
        .repository
        .add(To::Last(&branch), "", &[here.adds("b")], "m");
    assert!(more.unwrap_err().contains("or it is open somewhere"));
    let why = here
        .repository
        .take_back(&branch, &commit, true)
        .unwrap_err();
    assert_eq!(why, format!("{branch} is open somewhere"));
    assert!(!here.repository.takes_more("reflect/none"));
    assert!(!here.repository.takes_more("--all"));
}

#[test]
fn a_commit_is_taken_back_until_something_follows_it() {
    let here = here();
    let own = &here.repository;
    let (branch, one) = own.add(To::New, "a", &[here.adds("a")], "m").unwrap();
    let more = [here.edit("new.md", None, "x\n")];
    let (_, two) = own.add(To::Last(&branch), "", &more, "m").unwrap();
    let why = own.take_back(&branch, &one, false).unwrap_err();
    assert_eq!(why, format!("{branch} has later commits"));
    own.take_back(&branch, &two, false).unwrap();
    assert_eq!(git(&here.root, &["rev-parse", &branch]), one);
    own.is_pushed(&branch, &one);
    let why = own.take_back(&branch, &one, true).unwrap_err();
    assert_eq!(why, format!("{branch} is pushed already"));
    git(
        &here.root,
        &["update-ref", "-d", &format!("refs/remotes/origin/{branch}")],
    );
    own.take_back(&branch, &one, true).unwrap();
    let why = own.take_back(&branch, &one, true).unwrap_err();
    assert_eq!(why, format!("The branch {branch} is gone"));
}

#[test]
fn a_commit_is_read_as_it_is_made_again() {
    let here = here();
    let own = &here.repository;
    let base = git(&here.root, &["rev-parse", "HEAD"]);
    git(
        &here.root,
        &["update-ref", "refs/remotes/origin/main", &base],
    );
    let edits = [here.adds("Use pnpm")];
    let (branch, commit) = own.add(To::New, "a", &edits, "Add it\n\nWhy\n").unwrap();
    assert_eq!(own.tip(&branch).unwrap(), commit);
    let commits = own.to_push(&commit, std::slice::from_ref(&commit)).unwrap();
    let [read] = &commits[..] else {
        panic!("{commits:?}");
    };
    assert_eq!((&read.id, &read.parent), (&commit, &base));
    assert_eq!(
        (&*read.message, &*read.added),
        ("Add it\n\nWhy", "- Use pnpm\n")
    );
    // The variables of whoever runs the tests win over the configuration.
    let who = git(&here.root, &["var", "GIT_AUTHOR_IDENT"]);
    let author = format!("{} <{}> ", read.author.name, read.author.email);
    assert!(who.starts_with(&author), "{who}");
    let text = Some(edits[0].new.clone());
    assert_eq!(read.files, [("AGENTS.md".into(), "100644".into(), text)]);

    git(&here.root, &["switch", "--quiet", &branch]);
    git(&here.root, &["rm", "--quiet", "AGENTS.md"]);
    git(
        &here.root,
        &[
            "-c",
            "user.name=Bob",
            "commit",
            "--quiet",
            "-m",
            "by hand",
            "--date=2026-01-01T00:00:00+02:00",
        ],
    );
    let tip = own.tip(&branch).unwrap();
    let why = own
        .to_push(&tip, std::slice::from_ref(&commit))
        .unwrap_err();
    assert!(why.contains("that you did not accept here"), "{why}");
    let why = own.to_push(&tip, &[commit, tip.clone()]).unwrap_err();
    assert!(why.starts_with("Servo did not make the commit"), "{why}");
}

#[test]
fn a_commit_says_what_it_does() {
    let root = Path::new("/shop");
    let edits = [Edit {
        file: "/shop/web/AGENTS.md".into(),
        old: None,
        new: String::new(),
    }];
    let stands = || Stands {
        path: "AGENTS.md".to_owned(),
        line: "Use npm".to_owned(),
    };
    let line = |instead_of| Does::Line {
        line: "Use pnpm".to_owned(),
        folder: None,
        instead_of,
    };
    let remove = Does::Remove {
        from: stands(),
        because: Because::Same(Stands {
            path: "CLAUDE.md".to_owned(),
            line: "No yarn".to_owned(),
        }),
    };
    let flow = Does::Workflow(Flow {
        name: "ship".to_owned(),
        about: "Ships it".to_owned(),
        text: String::new(),
        old: None,
        outline: Vec::new(),
        limits: String::new(),
    });
    let agent = Does::Agent(Helper {
        name: "reader".to_owned(),
        about: "Reads".to_owned(),
        text: String::new(),
        old: Some(String::new()),
        file: PathBuf::new(),
        read_only: true,
    });
    let skill = Does::Skill(Skill {
        name: "deploy".to_owned(),
        about: "Deploys".to_owned(),
        text: String::new(),
        old: None,
        file: PathBuf::new(),
    });
    let rule = Does::Rule {
        pattern: "git push".to_owned(),
        denies: false,
    };
    let cases = [
        (line(None), "Add a line to web/AGENTS.md", "Use pnpm"),
        (
            line(Some(stands())),
            "Correct a line in web/AGENTS.md",
            "Use pnpm",
        ),
        (
            remove,
            "Take an old line out of web/AGENTS.md",
            "Use npm\n\nCLAUDE.md says the same:\n\nNo yarn",
        ),
        (flow, "Add the workflow ship", "Ships it"),
        (agent, "Change the agent reader", "Reads"),
        (skill, "Add the skill deploy", "Deploys"),
        (rule, "Ask before git push", ""),
    ];
    for (does, says, more) in cases {
        assert_eq!(
            (&*subject(&does, &edits, root), &*body(&does)),
            (says, more)
        );
    }
    assert_eq!(
        subject(&line(None), &[], root),
        "Add a line to the instructions"
    );
    assert!(by_hand::file_of("ship").starts_with(".servo"));
}

#[test]
fn a_branch_is_called_after_what_it_has() {
    assert_eq!(slug("Use `pnpm`, not npm"), "use-pnpm-not-npm");
    assert_eq!(slug("\u{1f980}"), "suggestion");
    let long = slug(&"word ".repeat(40));
    assert!(long.len() <= SLUG && long.ends_with("word"), "{long}");
}
