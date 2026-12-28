use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;

use super::super::testing::{commit, git, write};
use super::super::{Source, State, installed, load, states};
use super::*;

const PLUGIN: &str = ".claude-plugin/plugin.json";
const HOOKS: &str = "hooks/hooks.json";

struct World {
    dir: TempDir,
    config: PackagesConfig,
    now: Timestamp,
}

impl World {
    /// With `demo`, a repository, that is installed from its default branch.
    fn new() -> Self {
        let world = Self::empty();
        world.publish("1", &[("skills/a/SKILL.md", "a")]);
        world.install(&world.source(Ref::Default), None);
        world
    }

    fn empty() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            config: PackagesConfig {
                auto_update: true,
                ..PackagesConfig::default()
            },
            now: "2027-01-01T00:00:00Z".parse().unwrap(),
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn home(&self) -> PathBuf {
        self.at("home")
    }

    fn source(&self, at: Ref) -> Source {
        Source::Repository {
            address: Address::local(&self.at("demo")),
            at,
        }
    }

    fn publish(&self, version: &str, files: &[(&str, &str)]) -> String {
        let manifest = json!({ "name": "demo", "version": version }).to_string();
        write(&self.at("demo"), &[(PLUGIN, &manifest)]);
        write(&self.at("demo"), files);
        commit(&self.at("demo"))
    }

    fn install(&self, source: &Source, name: Option<&str>) -> Installed {
        match super::super::find(&self.home(), source, name).unwrap() {
            super::super::Found::Package(candidate) => candidate.install().unwrap(),
            super::super::Found::List(shelf) => panic!("a list of {:?}", shelf.names()),
        }
    }

    fn installed(&self) -> Installed {
        installed(&self.home()).unwrap().remove(0)
    }

    fn version(&self) -> String {
        self.installed().version.unwrap()
    }

    fn days_later(&mut self, days: i64) {
        self.now += SignedDuration::from_hours(24 * days);
    }

    fn try_look(&self, latest: bool) -> Result<Update, PackageError> {
        look(
            &self.home(),
            &self.config,
            &self.installed(),
            latest,
            self.now,
        )
    }

    fn look(&self) -> Update {
        self.try_look(false).unwrap()
    }

    fn newer(&self, latest: bool) -> Newer {
        match self.try_look(latest).unwrap() {
            Update::Ready(newer) => *newer,
            other => panic!("{other:?}"),
        }
    }

    fn by_itself(&self) -> Vec<ByItself> {
        update_by_itself(&self.home(), &self.config, self.now)
    }

    fn copies(&self) -> usize {
        fs::read_dir(self.home().join("packages/demo"))
            .unwrap()
            .count()
    }
}

fn hook(command: &str) -> String {
    json!({ "Stop": [{ "hooks": [{ "type": "command", "command": command }] }] }).to_string()
}

#[test]
fn a_version_is_taken_once_it_was_known_for_long_enough() {
    let mut world = World::new();
    assert!(matches!(world.look(), Update::Current));
    world.publish("2", &[]);
    let Update::TooYoung(from) = world.look() else {
        panic!("nobody has seen it for a week");
    };
    assert_eq!(from, world.now + SignedDuration::from_hours(24 * 7));
    world.days_later(6);
    world.publish("3", &[]);
    assert!(matches!(world.look(), Update::TooYoung(_)));
    world.days_later(1);
    let two = world.newer(false);
    assert_eq!(two.candidate().contents().version.as_deref(), Some("2"));
    let new = two.install().unwrap();
    assert_eq!(new.version.as_deref(), Some("2"));
    assert!(new.updated_at.is_some() && new.checked_at.is_some());
    assert!(matches!(
        new.origin,
        Origin::Repository {
            at: At::Default(_),
            ..
        }
    ));
    assert_eq!(world.copies(), 1, "the old one is gone");
    assert!(
        matches!(world.look(), Update::TooYoung(_)),
        "3 keeps its age"
    );
    world.days_later(6);
    world.newer(false).install().unwrap();
    assert_eq!(world.version(), "3");
    assert_eq!(
        load(&world.home(), &world.config, &world.home()).list.len(),
        1
    );
}

#[test]
fn the_newest_needs_no_age_when_the_owner_asks_for_it() {
    let world = World::new();
    world.publish("2", &[]);
    world.newer(true).install().unwrap();
    assert_eq!(world.version(), "2");
    let mut world = World::new();
    world.config.min_age_days = 0;
    world.publish("2", &[]);
    world.newer(false);
}

#[test]
fn a_version_that_was_taken_back_is_never_installed() {
    let mut world = World::new();
    let first = git(&world.at("demo"), &["rev-parse", "HEAD"]);
    world.publish("2", &[]);
    world.look();
    // Undone by another commit: what is there now is what is installed.
    world.publish("1", &[]);
    world.days_later(8);
    assert!(matches!(world.look(), Update::Current));
    // Taken out of the branch.
    world.publish("3", &[]);
    world.look();
    git(&world.at("demo"), &["reset", "--quiet", "--hard", &first]);
    world.publish("4", &[]);
    world.days_later(8);
    assert!(matches!(world.look(), Update::TooYoung(_)));
    world.days_later(7);
    assert_eq!(world.by_itself(), [ByItself::Updated("demo".to_owned())]);
    assert_eq!(world.version(), "4");
}

#[test]
fn a_pinned_package_keeps_its_version() {
    let world = World::empty();
    let first = world.publish("1", &[("skills/a/SKILL.md", "a")]);
    git(&world.at("demo"), &["tag", "v1"]);
    world.install(&world.source(Ref::Named("v1".to_owned())), None);
    world.publish("2", &[]);
    assert!(matches!(world.try_look(true).unwrap(), Update::Pinned));
    super::super::remove(&world.home(), "demo", true).unwrap();
    world.install(&world.source(Ref::Commit(first)), None);
    assert!(matches!(world.try_look(true).unwrap(), Update::Pinned));
}

#[test]
fn a_tag_with_the_name_of_the_branch_does_not_take_its_place() {
    let world = World::empty();
    world.publish("1", &[("skills/a/SKILL.md", "a")]);
    git(&world.at("demo"), &["branch", "stable"]);
    world.install(&world.source(Ref::Named("stable".to_owned())), None);
    world.publish("2", &[]);
    git(&world.at("demo"), &["tag", "stable"]);
    assert!(matches!(world.try_look(true).unwrap(), Update::Current));
}

#[test]
fn what_changes_what_runs_waits_for_the_owner() {
    let server = |command: &str| json!({ "s": { "command": command } }).to_string();
    let steps: [(&[(&str, &str)], bool); 8] = [
        (&[("skills/b/SKILL.md", "b"), ("commands/c.md", "c")], false),
        (&[(HOOKS, &hook("one"))], true),
        (&[("scripts/run.sh", "changed")], false),
        (&[(HOOKS, &hook("two"))], true),
        (&[(".mcp.json", &server("x"))], true),
        (&[(".mcp.json", &server("x ${KEY}"))], true),
        (&[("bin/tool*", "#!")], true),
        (&[("bin/tool*", "#! changed")], false),
    ];
    let mut world = World::new();
    world.config.min_age_days = 0;
    for (step, (files, waits)) in steps.into_iter().enumerate() {
        world.publish(&format!("1.{step}"), files);
        let newer = world.newer(false);
        assert_eq!(newer.needs_owner(), waits, "step {step}");
        drop(newer);
        let done = match waits {
            true => ByItself::Waits("demo".to_owned()),
            false => ByItself::Updated("demo".to_owned()),
        };
        assert_eq!(world.by_itself(), [done]);
        assert_eq!(world.installed().waits(), waits);
        if waits {
            world.newer(false).install().unwrap();
        }
        assert!(!world.installed().waits());
        let state = states(&world.home(), &world.config)
            .unwrap()
            .remove(0)
            .state;
        assert_eq!(state, State::On, "everything it has was approved");
    }
}

#[test]
fn nothing_updates_by_itself_unless_it_may() {
    let mut world = World::new();
    world.config.min_age_days = 0;
    world.publish("2", &[]);
    world.config.auto_update = false;
    assert_eq!(world.by_itself(), []);
    world.config.auto_update = true;
    let off = super::super::PackageOverride {
        disabled: true,
        ..Default::default()
    };
    world.config.overrides.insert("demo".to_owned(), off);
    assert_eq!(world.by_itself(), []);
    assert_eq!(world.version(), "1");
    world.config.overrides.clear();
    fs::rename(world.at("demo"), world.at("gone")).unwrap();
    assert_eq!(world.by_itself(), [], "a failure says nothing");
}

#[test]
fn changed_files_are_put_back() {
    let world = World::new();
    world.publish("2", &[]);
    let installed = world.installed();
    let copy = Places::new(&world.home()).copy("demo", &installed.digest);
    write(&copy, &[("skills/a/SKILL.md", "changed"), ("new", "")]);
    assert_eq!(world.by_itself(), [], "the owner should hear of that");
    let newer = world.newer(false);
    assert!(newer.restores() && newer.needs_owner());
    assert_eq!(newer.files().changed, ["skills/a/SKILL.md"]);
    assert_eq!(newer.files().removed, ["new"]);
    let back = newer.install().unwrap();
    assert_eq!(
        (&back.digest, &back.origin),
        (&installed.digest, &installed.origin)
    );
    assert_eq!(
        fs::read_to_string(copy.join("skills/a/SKILL.md")).unwrap(),
        "a"
    );
    fs::remove_dir_all(&copy).unwrap();
    world.newer(false).install().unwrap();
    assert!(copy.is_dir());
}

#[test]
fn a_folder_is_copied_again_by_hand_alone() {
    let world = World::empty();
    let folder = world.at("folder");
    write(
        &folder,
        &[(PLUGIN, r#"{"name":"demo"}"#), ("skills/a/SKILL.md", "a")],
    );
    world.install(&Source::Folder(folder.clone()), None);
    assert!(matches!(world.look(), Update::Current));
    write(&folder, &[("skills/a/SKILL.md", "b")]);
    assert_eq!(world.by_itself(), []);
    let newer = world.newer(false);
    assert_eq!(newer.files().changed, ["skills/a/SKILL.md"]);
    newer.install().unwrap();
    assert!(matches!(world.look(), Update::Current));
    write(&folder, &[(PLUGIN, r#"{"name":"other"}"#)]);
    let error = world.newer(false).install().unwrap_err();
    assert!(error.problem().contains("is called other now"), "{error}");
}

#[test]
fn a_list_can_lead_to_another_repository() {
    let mut world = World::empty();
    let list = |source: &str| {
        json!({ "name": "l", "owner": { "name": "o" }, "plugins": [{ "name": "demo", "source": source }] })
            .to_string()
    };
    let listed = ".claude-plugin/marketplace.json";
    for folder in ["one", "two"] {
        write(
            &world.at("demo"),
            &[(&format!("{folder}/skills/a/SKILL.md"), "a")],
        );
    }
    write(&world.at("demo"), &[(listed, &list("./one"))]);
    commit(&world.at("demo"));
    world.install(&world.source(Ref::Default), Some("demo"));
    write(&world.at("demo"), &[("README.md", "of the list")]);
    commit(&world.at("demo"));
    assert!(matches!(world.try_look(true).unwrap(), Update::Current));
    write(&world.at("demo"), &[(listed, &list("./two"))]);
    commit(&world.at("demo"));
    world.config.min_age_days = 0;
    let newer = world.newer(false);
    assert!(newer.needs_owner(), "it is another folder now");
    newer.install().unwrap();
    assert!(matches!(world.look(), Update::Current));
}

#[test]
fn an_update_that_somebody_came_before_is_not_installed() {
    let world = World::new();
    world.publish("2", &[]);
    let (first, second) = (world.newer(true), world.newer(true));
    first.install().unwrap();
    let error = second.install().unwrap_err();
    assert!(error.problem().contains("meanwhile"), "{error}");
}

#[test]
fn npm_packages_are_kept_while_the_same_are_needed() {
    let files = |version: &str, wanted: &str| {
        let manifest = json!({ "name": "x", "version": version, "dependencies": { "d": wanted } });
        let lock = json!({
            "name": "x", "version": version, "lockfileVersion": 3,
            "packages": {
                "": { "name": "x", "version": version, "dependencies": { "d": wanted } },
                "node_modules/d": {
                    "version": wanted, "resolved": "https://registry.npmjs.org/d.tgz",
                    "integrity": "sha512-x",
                },
            },
        });
        (manifest.to_string(), lock.to_string())
    };
    let publish = |world: &World, version: &str, wanted: &str| {
        let (manifest, lock) = files(version, wanted);
        let files = [("package.json", &*manifest), ("package-lock.json", &*lock)];
        world.publish(version, &files);
    };
    let world = World::empty();
    write(&world.at("demo"), &[("skills/a/SKILL.md", "a")]);
    publish(&world, "1", "1.0.0");
    let installed = world.install(&world.source(Ref::Default), None);
    assert_eq!(installed.dependencies_installed, Some(false));

    publish(&world, "2", "1.0.0");
    let newer = world.newer(true);
    assert!(
        newer.needs_packages() && !newer.needs_owner(),
        "they were left out before"
    );
    let installed = newer.install().unwrap();
    assert_eq!(installed.dependencies_installed, Some(false));

    let copy = |installed: &Installed| Places::new(&world.home()).copy("demo", &installed.digest);
    write(&copy(&installed), &[("node_modules/d/index.js", "d")]);
    std::os::unix::fs::symlink("d", copy(&installed).join("node_modules/link")).unwrap();
    let places = Places::new(&world.home());
    record::change(&places, |packages| {
        packages[0].dependencies_installed = Some(true);
        Ok(())
    })
    .unwrap();
    publish(&world, "3", "1.0.0");
    let newer = world.newer(true);
    assert!(!newer.needs_packages() && !newer.needs_owner());
    let installed = newer.install().unwrap();
    assert_eq!(installed.dependencies_installed, Some(true));
    let link = fs::read_link(copy(&installed).join("node_modules/link")).unwrap();
    assert_eq!(link, Path::new("d"));

    publish(&world, "4", "1.0.1");
    let newer = world.newer(true);
    assert!(newer.needs_packages() && newer.needs_owner());
}
