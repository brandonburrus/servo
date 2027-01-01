use std::os::unix::fs::symlink;
use std::sync::Arc;

use servo_agent_plugin_sdk::packages::{Package, PackageCommand, PackageText};
use tempfile::TempDir;

use super::*;
use crate::catalog;

struct World {
    dir: TempDir,
    dirs: Dirs,
}

impl World {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (home, project) = (dir.path().join("home"), dir.path().join("project"));
        let mut dirs = Dirs::only(home.join(".claude/skills"));
        dirs.home = Some(home);
        dirs.project = vec![project.join(".claude/skills")];
        dirs.project_root = Some(project);
        dirs.project_trusted = true;
        let world = Self { dir, dirs };
        for (path, text) in files {
            world.write(path, text);
        }
        world
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn find(&self) -> CommandFiles {
        catalog::discover(&self.dirs).commands
    }

    /// `path` without what is before the home and the project.
    fn short(&self, path: &Path) -> String {
        let path = path.strip_prefix(self.dir.path()).unwrap();
        path.display().to_string()
    }
}

fn names(files: &CommandFiles) -> Vec<&str> {
    files.found.iter().map(|it| it.name.as_str()).collect()
}

#[test]
fn a_file_is_a_command_and_a_folder_a_part_of_its_name() {
    let world = World::new(&[
        (
            "project/.claude/commands/Fix_Issue.md",
            "---\nargument-hint: [issue]\ndescription: Fix it\n---\nFix $1",
        ),
        (
            "project/.claude/commands/db/big one/migrate.v2.md",
            "# Migrate\n\nNow",
        ),
        ("project/.claude/commands/notes.txt", "no"),
        ("project/.claude/commands/.hidden/a.md", "no"),
        ("home/.claude/commands/mine.md", "Mine"),
    ]);
    let files = world.find();
    assert_eq!(
        names(&files),
        ["db:big-one:migrate.v2", "fix-issue", "mine"]
    );
    let fix = &files.found[1];
    assert_eq!(fix.description, "Fix it");
    assert_eq!(fix.argument_hint.as_deref(), Some("[issue]"));
    assert_eq!(files.found[0].description, "Migrate");
    assert!(files.shadowed.is_empty() && files.skipped.is_empty());
}

#[test]
fn a_skill_a_package_and_an_earlier_file_have_the_name() {
    let skill = "---\nname: ship\ndescription: d\n---\nShip";
    let held = "---\nname: held\ndescription: d\nuser-invocable: false\n---\nHeld";
    let mut world = World::new(&[
        ("home/.claude/skills/ship/SKILL.md", skill),
        ("home/.claude/skills/held/SKILL.md", held),
        ("project/.claude/commands/ship.md", "a"),
        ("project/.claude/commands/held.md", "a"),
        ("project/.claude/commands/demo/go.md", "a"),
        ("project/.claude/commands/both.md", "project"),
        ("home/.claude/commands/both.md", "home"),
    ]);
    let mut package = Package::new("demo", "/p/demo", "/d/demo");
    let go = PackageCommand::new("demo:go", PackageText::Inline("x".to_owned()), None, None);
    package.commands = vec![go];
    world.dirs.packages = vec![Arc::new(package)];
    let files = world.find();
    assert_eq!(names(&files), ["both", "held"]);
    assert_eq!(files.found[0].description, "project");
    let lost: Vec<_> = files.shadowed.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(lost, ["demo:go", "ship", "both"]);
    assert_eq!(files.shadowed[0].by, Path::new("/p/demo"));
    assert_eq!(
        world.short(&files.shadowed[1].by),
        "home/.claude/skills/ship"
    );
    let by = world.short(&files.shadowed[2].by);
    assert_eq!(by, "project/.claude/commands/both.md");
}

#[test]
fn the_files_of_a_project_wait_for_trust() {
    let mut world = World::new(&[
        ("project/.claude/commands/a.md", "a"),
        ("project/.claude/commands/b/c.md", "a"),
        ("home/.claude/commands/mine.md", "Mine"),
    ]);
    world.dirs.project_trusted = false;
    let files = world.find();
    assert_eq!((names(&files), files.withheld), (vec!["mine"], 2));

    // The home is its own project, and its commands are the owner's all the same.
    world.dirs.project_root = world.dirs.home.clone();
    let files = world.find();
    assert_eq!((names(&files), files.withheld), (vec!["mine"], 0));
}

#[test]
fn a_file_that_cannot_be_used_says_why() {
    let long = "x".repeat(catalog::FILE_MAX_BYTES as usize + 1);
    let world = World::new(&[
        ("outside/secret.md", "secret"),
        ("project/.claude/commands/1st.md", "a"),
        ("project/.claude/commands/long.md", &long),
        ("project/.claude/commands/open.md", "---\nname: x"),
        ("project/docs/inside.md", "inside"),
    ]);
    let commands = world.dir.path().join("project/.claude/commands");
    symlink("../../docs/inside.md", commands.join("inside.md")).unwrap();
    symlink("../../../outside/secret.md", commands.join("secret.md")).unwrap();
    symlink("../../../outside", commands.join("folder")).unwrap();
    symlink("..", commands.join("circle")).unwrap();
    let files = world.find();
    assert_eq!(names(&files), ["inside"]);
    let said = files.skipped.iter().map(|it| {
        let name = it.dir.file_name().unwrap().to_string_lossy();
        format!("{name}: {}", it.problem)
    });
    let said: Vec<String> = said.collect();
    assert_eq!(said.len(), 4, "{said:?}");
    assert!(said[0].starts_with("1st.md: its name cannot be typed"));
    assert_eq!(said[1], "long.md: it is larger than 1 MiB");
    assert!(said[2].starts_with("open.md: the frontmatter is not closed"));
    assert!(said[3].starts_with("secret.md: it resolves outside its project, to "));
}
