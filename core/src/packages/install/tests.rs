use serde_json::json;
use tempfile::TempDir;

use super::super::testing::{commit, write};
use super::super::{Address, Inside, PackagesConfig, State, installed, load, states};
use super::*;

struct World {
    dir: TempDir,
}

impl World {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn home(&self) -> PathBuf {
        self.at("home")
    }

    fn find(&self, source: &Source, name: Option<&str>) -> Result<Found, PackageError> {
        find(&self.home(), source, name)
    }

    fn candidate(&self, source: &Source, name: Option<&str>) -> Candidate {
        match self.find(source, name).unwrap() {
            Found::Package(candidate) => *candidate,
            Found::List(shelf) => panic!("a list of {:?}", shelf.names()),
        }
    }

    fn repository(&self, name: &str, files: &[(&str, &str)]) -> (Source, String) {
        write(&self.at(name), files);
        let commit = commit(&self.at(name));
        let address = Address::local(&self.at(name));
        (
            Source::Repository {
                address,
                at: Ref::Default,
            },
            commit,
        )
    }

    /// What is left in the folder of packages besides them and the record.
    fn left_over(&self) -> Vec<String> {
        let entries = fs::read_dir(self.home().join("packages")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.starts_with('.')).collect()
    }
}

const PLUGIN: &str = ".claude-plugin/plugin.json";
const DEMO: [(&str, &str); 2] = [
    (PLUGIN, r#"{"name":"demo","version":"1"}"#),
    ("skills/a/SKILL.md", "a"),
];

#[test]
fn a_package_is_installed_loaded_and_removed() {
    let world = World::new();
    let (source, commit) = world.repository("repo", &DEMO);
    let candidate = world.candidate(&source, None);
    assert_eq!(candidate.contents().name, "demo");
    assert!(candidate.date().is_some());
    assert!(candidate.folder().join(PLUGIN).exists());
    candidate.check_name().unwrap();
    assert!(
        installed(&world.home()).unwrap().is_empty(),
        "nothing is installed yet"
    );
    let done = candidate.install().unwrap();
    assert_eq!(done.commit(), Some(&*commit));
    assert!(
        matches!(&done.origin, Origin::Repository { at: At::Default(branch), listed: None, .. } if branch == "main")
    );
    assert_eq!(
        installed(&world.home()).unwrap(),
        std::slice::from_ref(&done)
    );
    assert!(world.left_over().is_empty());

    let config = PackagesConfig::default();
    let packages = load(&world.home(), &config, &world.at("work"));
    assert_eq!(packages.list[0].skills[0].name, "demo:a");
    assert_eq!(states(&world.home(), &config).unwrap()[0].state, State::On);

    let again = world.candidate(&source, None);
    assert!(
        again
            .check_name()
            .unwrap_err()
            .problem()
            .contains("already installed")
    );
    assert!(again.install().is_err());

    write(&world.home(), &[("packages-data/demo/login", "x")]);
    assert_eq!(
        data_folder(&world.home(), "demo"),
        Some(world.home().join("packages-data/demo"))
    );
    remove(&world.home(), "demo", false).unwrap();
    assert!(world.home().join("packages-data/demo/login").exists());
    // This process has loaded it, so the copy stays for its sessions.
    assert!(world.home().join("packages/demo").exists());
    // The same version again takes that copy.
    world.candidate(&source, None).install().unwrap();
    remove(&world.home(), "demo", false).unwrap();
    let copy = world
        .home()
        .join("packages/demo")
        .join(done.digest.as_str());
    write(&copy, &[("new", "")]);
    let error = world.candidate(&source, None).install().unwrap_err();
    assert!(error.problem().contains("still uses"), "{error}");
    let error = remove(&world.home(), "demo", true).unwrap_err();
    assert!(
        error.problem().contains("no Agent Plugin called demo"),
        "{error}"
    );
}

#[test]
fn a_copy_that_nothing_uses_goes_with_the_data() {
    let world = World::new();
    write(&world.at("demo"), &DEMO);
    let source = Source::Folder(world.at("demo"));
    world.candidate(&source, None).install().unwrap();
    write(&world.home(), &[("packages-data/demo/login", "x")]);
    let removed = remove(&world.home(), "demo", true).unwrap();
    assert!(matches!(removed.origin, Origin::Folder(folder) if folder.ends_with("demo")));
    assert!(!world.home().join("packages/demo").exists());
    assert_eq!(data_folder(&world.home(), "demo"), None);
    world.candidate(&source, None).install().unwrap();
}

#[test]
fn a_package_that_was_not_approved_leaves_nothing() {
    let world = World::new();
    write(&world.at("demo"), &DEMO);
    drop(world.candidate(&Source::Folder(world.at("demo")), None));
    assert!(world.left_over().is_empty());
    assert!(
        world
            .find(&Source::Folder(world.at("missing")), None)
            .is_err()
    );
    assert!(world.left_over().is_empty());
}

#[test]
fn what_an_install_that_was_cut_off_left_goes_with_the_next_change() {
    let world = World::new();
    write(&world.at("demo"), &DEMO);
    let source = Source::Folder(world.at("demo"));
    let long_ago = |folder: &Path, age: Duration| {
        let then = std::time::SystemTime::now() - age;
        File::open(folder).unwrap().set_modified(then).unwrap();
    };
    let packages = world.home().join("packages");
    let hour = Duration::from_secs(60 * 60);
    for (name, lock, age) in [
        (".new-ended", true, hour),
        (".new-starting", true, Duration::ZERO),
        (".new-older", false, 48 * hour),
        (".new-unknown", false, hour),
    ] {
        write(&packages.join(name), &[("copy/a", "")]);
        if lock {
            write(&packages.join(name), &[(SCRATCH_LOCK, "")]);
        }
        long_ago(&packages.join(name), age);
    }
    let working = world.candidate(&source, None);
    long_ago(&working.scratch.folder, 48 * hour);

    world.candidate(&source, None).install().unwrap();
    let mut left = world.left_over();
    left.sort();
    let own = working.scratch.folder.file_name().unwrap();
    let mut expected = [".new-starting", ".new-unknown", own.to_str().unwrap()];
    expected.sort_unstable();
    assert_eq!(left, expected);
}

#[test]
fn files_that_change_after_they_were_shown_are_not_installed() {
    let world = World::new();
    write(&world.at("demo"), &DEMO);
    let candidate = world.candidate(&Source::Folder(world.at("demo")), None);
    write(&candidate.folder(), &[("skills/a/SKILL.md", "other")]);
    let error = candidate.install().unwrap_err();
    assert!(
        error.problem().contains("changed after they were read"),
        "{error}"
    );
    assert!(installed(&world.home()).unwrap().is_empty());
}

#[test]
fn a_list_gives_its_names_and_each_kind_of_entry() {
    let world = World::new();
    let (_, elsewhere) = world.repository("other", &[("deep/skills/o/SKILL.md", "o")]);
    let list = json!({
        "metadata": { "pluginRoot": "./plugins" },
        "plugins": [
            { "name": "here", "source": "./here", "author": { "name": "Ada" },
              "description": "It is here" },
            { "name": "bare", "source": "bare" },
            { "name": "npm", "source": { "source": "npm", "package": "x" } },
            { "name": "short", "source": { "source": "github", "repo": "a/b", "sha": "abc1234" } },
            { "name": "out", "source": "./../x" },
            { "name": "gone", "source": "./gone" },
            { "name": "far", "source": { "source": "url", "url": "https://x.invalid/a/b" } },
            { "no": "name" },
        ],
    });
    let (source, commit) = world.repository(
        "list",
        &[
            (".claude-plugin/marketplace.json", &list.to_string()),
            ("here/skills/h/SKILL.md", "h"),
            ("plugins/bare/commands/b.md", "b"),
        ],
    );
    let Found::List(shelf) = world.find(&source, None).unwrap() else {
        panic!("it is a list");
    };
    assert_eq!(
        shelf.names(),
        ["bare", "far", "gone", "here", "npm", "out", "short"]
    );
    let offers = shelf.offers();
    let Inside::Read(contents) = &offers[0].inside else {
        panic!("{:?}", offers[0]);
    };
    assert_eq!(contents.commands[0].name, "bare:b");
    assert_eq!(
        offers[1].inside,
        Inside::Elsewhere("https://x.invalid/a/b".to_owned())
    );
    assert!(matches!(&offers[2].inside, Inside::Refused(why) if why.contains("no folder gone")));
    assert_eq!(
        (
            offers[3].author.as_deref(),
            offers[3].description.as_deref()
        ),
        (Some("Ada"), Some("It is here"))
    );
    assert_eq!(shelf.open("here").unwrap().contents().skills.len(), 1);

    let here = world.candidate(&source, Some("here"));
    assert_eq!(here.contents().skills[0].name, "here:h");
    let done = here.install().unwrap();
    assert_eq!(done.commit(), Some(&*commit));
    let packages = load(&world.home(), &PackagesConfig::default(), &world.at("work"));
    assert_eq!(
        packages.list[0].skills[0].name, "here:h",
        "the entry is read again"
    );
    assert_eq!(
        world.candidate(&source, Some("bare")).contents().commands[0].name,
        "bare:b"
    );
    for (name, problem) in [
        ("npm", "source npm"),
        ("short", "not a whole commit"),
        ("out", "leads out"),
        ("gone", "no folder gone"),
        ("nope", "no plugin called nope"),
        ("far", "could not be fetched"),
    ] {
        let error = world.find(&source, Some(name)).unwrap_err();
        assert!(error.problem().contains(problem), "{name}: {error}");
    }

    // An entry can only lead to https, which a test cannot serve, so its place is made here.
    let finding = Finding {
        places: Places::new(&world.home()),
        scratch: Scratch::at(world.home().join("packages/.new-x")).unwrap(),
        name: Some("o"),
        held: None,
    };
    let fetched = git::fetch(
        &finding.scratch.folder,
        &Address::local(&world.at("list")),
        &Ref::Default,
    )
    .unwrap();
    let place = super::super::list::Elsewhere {
        address: Address::local(&world.at("other")),
        at: Ref::Default,
        commit: Some(elsewhere.clone()),
        folder: "deep".to_owned(),
    };
    let origin = |listed| Origin::Repository {
        address: "https://x.org/a/list".to_owned(),
        at: At::Commit,
        commit: fetched.commit.clone(),
        listed,
    };
    let found = finding.elsewhere(&Map::new(), place, origin).unwrap();
    let Found::Package(candidate) = found else {
        panic!("it is a package");
    };
    assert_eq!(candidate.contents().skills[0].name, "other:o");
    let done = candidate.install().unwrap();
    assert_eq!(done.commit(), Some(&*elsewhere));
}

#[test]
fn a_list_for_copilot_is_read() {
    let world = World::new();
    let sha = "a".repeat(40);
    let list = json!({ "plugins": [
        { "name": "bare", "source": "plugins/bare" },
        { "name": "root", "source": "/plugins/bare" },
        { "name": "far", "source":
          { "source": "github", "repo": "a/b", "path": "tools/x", "sha": sha } },
    ] })
    .to_string();
    let bare = ("plugins/bare/skills/a/SKILL.md", "a");
    for place in [
        ".github/plugin/marketplace.json",
        ".plugin/marketplace.json",
        "marketplace.json",
    ] {
        let name = place.replace(['/', '.'], "-");
        let (source, _) = world.repository(&name, &[(place, &list), bare]);
        let found = world.candidate(&source, Some("bare"));
        assert_eq!(found.contents().skills[0].name, "bare:a", "{place}");
        let error = world.find(&source, Some("root")).unwrap_err();
        assert!(error.problem().contains("./"), "{error}");
    }
    let read = |path: &str| Ok((path == ".github/plugin/marketplace.json").then(|| list.clone()));
    let list = List::read(&read).unwrap().unwrap();
    let place = list.place(list.find("far").unwrap()).unwrap();
    let Place::Elsewhere(place) = place else {
        panic!("{place:?}");
    };
    assert_eq!(place.folder, "tools/x");
    assert_eq!(place.commit, Some(sha));
}

#[test]
fn a_list_can_be_a_link_to_another() {
    let world = World::new();
    let list = json!({ "plugins": [{ "name": "p", "source": "./p" }] }).to_string();
    let link = |name: &str, target: &str| {
        let folder = world.at(name);
        write(
            &folder,
            &[
                (".github/plugin/list.json", &list),
                ("p/skills/a/SKILL.md", "a"),
            ],
        );
        std::fs::create_dir_all(folder.join(".claude-plugin")).unwrap();
        let from = folder.join(".claude-plugin/marketplace.json");
        std::os::unix::fs::symlink(target, from).unwrap();
        world.repository(name, &[]).0
    };
    let source = link("linked", "./../.github/plugin/list.json");
    assert_eq!(world.candidate(&source, Some("p")).contents().name, "p");
    for (name, target, problem) in [
        ("out", "../../secret", "leads out of the repository"),
        ("absolute", "/etc/passwd", "leads out of the repository"),
        ("circle", "marketplace.json", "leads to more links"),
    ] {
        let source = link(name, target);
        let error = world.find(&source, Some("p")).unwrap_err();
        assert!(error.problem().contains(problem), "{error}");
    }
}

#[test]
fn a_list_in_a_folder_leads_only_to_what_is_in_it() {
    let world = World::new();
    let list = json!({ "plugins": [
        { "name": "in", "source": "./in" },
        { "name": "link", "source": "./link" },
        { "name": "far", "source": { "source": "github", "repo": "a/b" } },
    ] });
    write(
        &world.at("all"),
        &[
            (".agents/plugins/marketplace.json", &list.to_string()),
            ("in/skills/a/SKILL.md", "a"),
        ],
    );
    write(&world.at("secret"), &[("skills/a/SKILL.md", "a")]);
    std::os::unix::fs::symlink(world.at("secret"), world.at("all/link")).unwrap();
    let source = Source::Folder(world.at("all"));
    assert_eq!(world.candidate(&source, Some("in")).contents().name, "in");
    for (name, problem) in [
        ("link", "not in it"),
        ("far", "only lead to plugins in that folder"),
    ] {
        let error = world.find(&source, Some(name)).unwrap_err();
        assert!(error.problem().contains(problem), "{error}");
    }
    write(&world.at("demo"), &DEMO);
    let error = world
        .find(&Source::Folder(world.at("demo")), Some("x"))
        .unwrap_err();
    assert!(error.problem().contains("no list of plugins"), "{error}");
}

#[test]
fn a_broken_record_is_reported_and_loads_nothing() {
    let world = World::new();
    for (text, problem) in [
        ("{", "is broken"),
        ("{}", "has no version"),
        (r#"{"version":99}"#, "newer Servo"),
        (r#"{"version":1,"packages":[{}]}"#, "is broken"),
    ] {
        write(&world.home(), &[("packages/packages.json", text)]);
        assert!(
            installed(&world.home())
                .unwrap_err()
                .problem()
                .contains(problem),
            "{text}"
        );
        let packages = load(&world.home(), &PackagesConfig::default(), &world.at("work"));
        assert!(packages.list.is_empty());
        assert_eq!(packages.warnings.len(), 1);
    }
}
