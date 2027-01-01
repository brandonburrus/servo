use serde_json::json;
use servo_agent_plugin_sdk::HostContext;
use servo_agent_plugin_sdk::packages::{Package, PackageAgent, PackageSkill, Packages};

use super::*;
use crate::settings::Settings;
use crate::testing::config;

struct Tree {
    tmp: tempfile::TempDir,
}

impl Tree {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.tmp.path().join(path)
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn agent(&self, path: &str, name: &str, description: &str) -> PathBuf {
        self.write(
            path,
            &format!("---\nname: {name}\ndescription: {description}\n---\nWork.\n"),
        )
    }

    fn discover(&self, trusted: bool) -> Catalog {
        fs::create_dir_all(self.path("repo")).unwrap();
        let host = HostContext::new()
            .with_project(self.path("repo"), trusted)
            .with_home(self.path("home"))
            .with_servo_home(self.path("servo"));
        discover(&Settings::read(&config(json!({}), host)).unwrap().dirs)
    }
}

fn names(catalog: &Catalog) -> Vec<&str> {
    catalog
        .definitions
        .iter()
        .map(|definition| definition.name.as_str())
        .collect()
}

#[test]
fn definitions_are_found_in_every_place_and_sorted_by_name() {
    let tree = Tree::new();
    tree.agent("repo/.claude/agents/z.md", "zed", "d");
    tree.agent("repo/.github/agents/b.agent.md", "bee", "d");
    tree.agent("servo/agents/a.md", "ant", "d");
    tree.agent("home/.copilot/agents/c.md", "cat", "d");
    // Neither is a definition: one is hidden and one is not Markdown.
    tree.agent("servo/agents/.hidden.md", "hidden", "d");
    tree.write("servo/agents/notes.txt", "notes");
    let catalog = tree.discover(true);
    assert_eq!(names(&catalog), ["ant", "bee", "cat", "zed"]);
    assert!(catalog.skipped.is_empty() && catalog.shadowed.is_empty());
    assert!(catalog.withheld.is_none());
    assert_eq!(catalog.find("cat").unwrap().name, "cat");
    assert!(catalog.find("dog").is_none());
}

#[test]
fn the_first_place_searched_has_the_name_and_both_paths_are_kept() {
    let tree = Tree::new();
    let global = tree.agent("servo/agents/x.md", "same", "global");
    let second = tree.agent("repo/.claude/agents/x.md", "same", "second");
    let first = tree.agent("repo/.servo/agents/x.md", "same", "first");
    let catalog = tree.discover(true);
    assert_eq!(catalog.find("same").unwrap().description, "first");
    let passed_over: Vec<(&PathBuf, &PathBuf)> = catalog
        .shadowed
        .iter()
        .map(|shadowed| (&shadowed.path, &shadowed.by))
        .collect();
    assert_eq!(passed_over, [(&second, &first), (&global, &first)]);
}

#[test]
fn a_project_that_is_not_trusted_is_counted_and_not_read() {
    let tree = Tree::new();
    tree.agent("repo/.servo/agents/a.md", "ant", "d");
    tree.write("repo/.servo/agents/b.md", "not a definition");
    tree.agent("home/.agents/agents/c.md", "cat", "d");
    let catalog = tree.discover(false);
    assert_eq!(names(&catalog), ["cat"]);
    assert!(catalog.ignored.is_empty(), "nothing of it was parsed");
    let withheld = catalog.withheld.unwrap();
    assert_eq!(withheld.found, 2);
    assert_eq!(withheld.root, tree.path("repo"));
    assert!(Tree::new().discover(false).withheld.is_none());
}

#[test]
fn a_file_that_is_no_definition_is_passed_over_and_one_that_cannot_be_read_is_reported() {
    let tree = Tree::new();
    tree.write("servo/agents/README.md", "no frontmatter");
    let typo = tree.write(
        "servo/agents/typo.agent.md",
        "---\nname: typo\ndescription: d\nread_only: ture\n---\n",
    );
    let binary = tree.path("servo/agents/binary.md");
    fs::write(&binary, [0xff, 0xfe]).unwrap();
    let huge = tree.write(
        "servo/agents/huge.md",
        &"x".repeat(FILE_MAX_BYTES as usize + 1),
    );
    tree.agent("servo/agents/good.md", "good", "d");
    let catalog = tree.discover(true);
    assert_eq!(names(&catalog), ["good"]);
    let skipped: Vec<(&PathBuf, &str)> = catalog
        .skipped
        .iter()
        .map(|skipped| (&skipped.path, skipped.problem.as_str()))
        .collect();
    assert_eq!(
        skipped,
        [
            (&binary, "it is not valid UTF-8"),
            (&huge, "it is larger than 1 MiB"),
        ]
    );
    assert_eq!(catalog.ignored.len(), 2);
    let ignored = catalog.ignored("typo").unwrap();
    assert_eq!(ignored.path, typo);
    assert_eq!(ignored.problem, "read_only must be true or false");
    assert!(catalog.ignored("README").is_some() && catalog.ignored("good").is_none());
}

/// A project's file that restricts an agent and has a mistake in it may not hand the name
/// to the user's file, which has no such restriction.
#[test]
fn a_broken_file_keeps_its_name_from_the_ones_after_it() {
    let tree = Tree::new();
    let broken = "---\nname: same\ndescription: d\nread_only: ture\n---\n";
    let first = tree.write("repo/.servo/agents/x.md", broken);
    tree.agent("servo/agents/same.md", "same", "global");
    let catalog = tree.discover(true);
    assert!(catalog.find("same").is_none() && catalog.shadowed.is_empty());
    assert_eq!(catalog.ignored("same").unwrap().path, first);

    // One that comes later takes nothing away, and neither does a note with that name.
    let tree = Tree::new();
    tree.write("repo/.servo/agents/same.md", "# Notes");
    tree.agent("repo/.claude/agents/same.md", "same", "first");
    tree.write("servo/agents/x.md", broken);
    let catalog = tree.discover(true);
    assert_eq!(catalog.find("same").unwrap().description, "first");
}

/// A file whose frontmatter cannot be read keeps its name too, by its `name:` line or by
/// what it is called.
#[test]
fn a_file_with_frontmatter_that_is_not_yaml_keeps_its_name() {
    for broken in [
        "---\nname: same\nread_only: true\ncommands: [git diff*,\n---\n",
        "---\nread_only: true\ncommands: [git diff*,\n---\n",
        "---\nname: same\nread_only: true\n",
    ] {
        let tree = Tree::new();
        let first = tree.write("repo/.servo/agents/same.md", broken);
        tree.agent("servo/agents/same.md", "same", "global");
        let catalog = tree.discover(true);
        assert!(catalog.find("same").is_none(), "{broken}");
        assert_eq!(catalog.ignored("same").unwrap().path, first);
    }
}

#[test]
fn a_place_that_is_not_a_directory_is_reported() {
    let tree = Tree::new();
    let file = tree.write("servo/agents", "a file");
    let catalog = tree.discover(true);
    assert_eq!(catalog.skipped.len(), 1);
    assert_eq!(catalog.skipped[0].path, file);
    assert!(
        catalog.skipped[0]
            .problem
            .starts_with("the directory could not be read: ")
    );
}

#[cfg(unix)]
#[test]
fn a_file_reached_twice_is_one_definition() {
    let tree = Tree::new();
    let real = tree.agent("home/.claude/agents/a.md", "ant", "d");
    fs::create_dir_all(tree.path("home/.copilot/agents")).unwrap();
    std::os::unix::fs::symlink(real, tree.path("home/.copilot/agents/a.agent.md")).unwrap();
    let catalog = tree.discover(true);
    assert_eq!(names(&catalog), ["ant"]);
    assert!(catalog.shadowed.is_empty() && catalog.skipped.is_empty());
}

/// The user keeps their files where they like. A project's file that is a link out of
/// it is text nobody trusted when they trusted the project.
#[cfg(unix)]
#[test]
fn a_project_file_may_not_lead_out_of_the_project() {
    let tree = Tree::new();
    let outside = tree.agent("elsewhere/a.md", "ant", "d");
    for dir in ["repo/.servo/agents", "home/.agents/agents"] {
        fs::create_dir_all(tree.path(dir)).unwrap();
        std::os::unix::fs::symlink(&outside, tree.path(dir).join("a.md")).unwrap();
    }
    let catalog = tree.discover(true);
    assert_eq!(names(&catalog), ["ant"], "the user's own link is followed");
    assert_eq!(catalog.skipped.len(), 1);
    assert_eq!(
        catalog.skipped[0].path,
        tree.path("repo/.servo/agents/a.md")
    );
    assert!(
        catalog.skipped[0]
            .problem
            .starts_with("it leads out of the project, to "),
        "{}",
        catalog.skipped[0].problem
    );
}

#[cfg(unix)]
#[test]
fn a_link_to_nothing_and_a_pipe_are_reported_and_not_waited_on() {
    let tree = Tree::new();
    fs::create_dir_all(tree.path("servo/agents")).unwrap();
    std::os::unix::fs::symlink(tree.path("gone"), tree.path("servo/agents/link.md")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(tree.path("servo/agents/pipe.md"))
        .status()
        .unwrap();
    assert!(made.success());
    let catalog = tree.discover(true);
    let problems: Vec<&str> = catalog
        .skipped
        .iter()
        .map(|skipped| skipped.problem.as_str())
        .collect();
    assert_eq!(problems.len(), 2);
    assert!(
        problems[0].starts_with("it could not be read: "),
        "{problems:?}"
    );
    assert_eq!(problems[1], "it is not a file");
}

#[test]
fn a_package_brings_definitions_under_its_own_name() {
    let tree = Tree::new();
    let file = tree.write(
        "p/agents/x.md",
        "---\nname: Any Name\ndescription: d\nskills: a, b\ntools: Read\n---\nSee ${CLAUDE_PLUGIN_ROOT}/x.\n",
    );
    let broken = tree.write(
        "p/agents/y.md",
        "---\ndescription: d\nread_only: ture\n---\n",
    );
    let mut package = Package::new("demo", tree.path("p"), tree.path("data"));
    package.skills = vec![PackageSkill::new("demo:a", tree.path("p/a"))];
    package.agents = vec![
        PackageAgent::new("demo:x", file),
        PackageAgent::new("demo:y", &broken),
    ];
    let host = HostContext::new().with_extension(Packages::new(vec![package], Vec::new()));
    let catalog = discover(&Settings::read(&config(json!({}), host)).unwrap().dirs);
    assert_eq!(names(&catalog), ["demo:x"]);
    let found = catalog.find("demo:x").unwrap();
    assert_eq!(found.skills, ["demo:a", "b"]);
    let text = found.instructions.as_deref().unwrap();
    assert_eq!(text, format!("See {}/x.", tree.path("p").display()));
    assert_eq!(catalog.skipped[0].path, broken);
}

#[test]
fn a_definition_for_copilot_does_not_choose_the_model() {
    let tree = Tree::new();
    let text = "---\ndescription: d\nmodel: [GPT-5, GPT-4.1]\n---\nx\n";
    let mut agent = PackageAgent::new("demo:x", tree.write("p/agents/x.agent.md", text));
    agent.for_copilot = true;
    let mut package = Package::new("demo", tree.path("p"), tree.path("data"));
    package.agents = vec![agent];
    let host = HostContext::new().with_extension(Packages::new(vec![package], Vec::new()));
    let catalog = discover(&Settings::read(&config(json!({}), host)).unwrap().dirs);
    assert_eq!(catalog.find("demo:x").unwrap().model, None);
}
