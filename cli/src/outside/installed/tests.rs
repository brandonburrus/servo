use std::fs;

use serde_json::json;
use servo_agent_core::packages::{Found, Source, find, remove};
use tempfile::TempDir;

use super::*;

/// A servo home with `shop` installed, a plugin whose program is a script.
struct World {
    dir: TempDir,
    sources: Sources,
    settings: PluginSettings,
    prices: PriceTable,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        let mut sources = Sources::new(dir.path());
        sources.user_config = Some(home.join("config.json"));
        let named = home.display().to_string();
        sources.env.insert("SERVO_HOME".to_owned(), named);
        let world = Self {
            dir,
            sources,
            settings: PluginSettings::default(),
            prices: PriceTable::default(),
        };
        world.install("1.0");
        world
    }

    fn install(&self, version: &str) {
        let folder = self.dir.path().join("shop");
        fs::create_dir_all(&folder).unwrap();
        let package = json!({
            "name": "shop", "version": version, "description": "Sells",
            "servo": { "command": ["sh", "./run.sh"], "env": ["SHOP_KEY"], "adds": { "tools": ["sell"] } },
        });
        fs::write(folder.join("package.json"), package.to_string()).unwrap();
        fs::write(folder.join("run.sh"), "exit 3").unwrap();
        let home = self.dir.path().join("home");
        // Nothing is there the first time.
        let _ = remove(&home, "shop", false);
        match find(&home, &Source::Folder(folder), None).unwrap() {
            Found::Package(candidate) => candidate.install().unwrap(),
            Found::List(_) => panic!("a list"),
        };
    }

    fn give(&self, grant: &serde_json::Value) {
        let config =
            json!({ "packages": { "overrides": { "shop": { "env": { "SHOP_KEY": grant } } } } });
        let file = self.dir.path().join("home/config.json");
        fs::write(file, config.to_string()).unwrap();
    }

    fn reading(&self) -> Reading<'_> {
        Reading {
            sources: &self.sources,
            settings: &self.settings,
            prices: &self.prices,
        }
    }

    fn added(&self, to: &mut Installed) -> Vec<Arc<dyn Plugin>> {
        let mut all = Vec::new();
        to.add_to(&mut all, &self.reading());
        all
    }
}

async fn warned(plugin: &Arc<dyn Plugin>) -> String {
    let mut registry = Registry::new("shop");
    let config = PluginConfig::default();
    plugin.register(&mut registry, &config).await.unwrap();
    let all = registry.into_contributions();
    format!("{:?}", all.warnings())
}

#[test]
fn an_installed_plugin_is_the_same_until_something_of_it_changes() {
    let mut world = World::new();
    world.sources.env.insert("KEY".to_owned(), "k".to_owned());
    world.give(&json!({ "env": "KEY" }));
    let mut installed = Installed::default();
    let first = world.added(&mut installed);
    assert_eq!(first.len(), 1);
    let manifest = first[0].manifest();
    assert_eq!((&*manifest.id, &*manifest.version), ("shop", "1.0"));
    assert!(first[0].can_be_left_out());
    assert_eq!(installed.granted(), ["k"]);
    assert!(Arc::ptr_eq(&first[0], &world.added(&mut installed)[0]));

    let same = installed.again(first.clone(), &world.reading());
    assert!(same.len() == 1 && Arc::ptr_eq(&first[0], &same[0]));
    installed.settle();

    world.install("2.0");
    let newer = installed.again(same, &world.reading());
    assert_eq!((newer.len(), &*newer[0].manifest().version), (1, "2.0"));
    assert!(
        Arc::ptr_eq(&first[0], &world.added(&mut installed)[0]),
        "until it settles"
    );
    installed.settle();
    assert!(Arc::ptr_eq(&newer[0], &world.added(&mut installed)[0]));

    world
        .sources
        .env
        .insert("KEY".to_owned(), "other".to_owned());
    let given = installed.again(newer.clone(), &world.reading());
    assert!(!Arc::ptr_eq(&newer[0], &given[0]));
}

#[test]
fn one_that_the_person_named_takes_its_place() {
    let world = World::new();
    let mut installed = Installed::default();
    let named = Unstarted {
        id: "shop".to_owned(),
        why: String::new(),
    };
    let mut all: Vec<Arc<dyn Plugin>> = vec![Arc::new(named)];
    installed.add_to(&mut all, &world.reading());
    assert_eq!(all.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_lacks_what_it_was_given_says_so_in_its_place() {
    let world = World::new();
    world.give(&json!({ "env": "GONE" }));
    let plugins = world.added(&mut Installed::default());
    assert_eq!(&*plugins[0].manifest().id, "shop");
    let said = warned(&plugins[0]).await;
    assert!(said.contains("the variable GONE is not set"), "{said}");

    world.give(&json!({ "secret": "shop-key" }));
    let plugins = world.added(&mut Installed::default());
    let said = warned(&plugins[0]).await;
    assert!(said.contains("it was not started, because"), "{said}");
}
