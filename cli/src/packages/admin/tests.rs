use std::path::Path;

use serde_json::json;
use servo_agent_plugin_sdk::packages::{
    PackageAdmin as _, PackageAnswers, PackageFound, PackageGrant, PackageInside, PackageOffer,
    PackageSetting, PackageState, PackageUpdate,
};

use super::super::tests::{MANIFEST, SERVERS, SKILL, World, own};
use super::Owned;

/// The `demo` of `world`, as the page shows it before it is installed.
async fn offered(owned: &Owned, cwd: &Path) -> Box<dyn PackageOffer> {
    match owned.find_package("./demo", None, cwd).await.unwrap() {
        PackageFound::One(offer) => offer,
        found => panic!("{found:?}"),
    }
}

#[tokio::test]
async fn a_package_is_shown_installed_changed_and_removed() {
    let mut world = World::new(&[SKILL, SERVERS]);
    world.env = vec![("TOKEN", "t")];
    let owned = Owned::new(world.context().sources);
    let offer = offered(&owned, world.root()).await;

    let about = offer.about();
    assert_eq!(about.name, "demo");
    assert_eq!(about.runs[0].line, "npx -y db \"a b\" ${TOKEN} ${MODE:-x}");
    assert_eq!(about.runs[0].command.as_deref(), Some("mcp-demo-db"));
    assert_eq!(about.runs[1].notes[0], "It is on another computer.");
    assert_eq!(about.skills[0].name, "demo:a");
    let token = about.variables.iter().find(|it| it.name == "TOKEN");
    assert!(token.unwrap().in_environment, "{about:?}");
    assert!(owned.packages().await.unwrap().is_empty(), "only shown");

    let mut answers = PackageAnswers::default();
    answers.variables = vec!["TOKEN".to_owned()];
    offer.install(answers).await.unwrap();

    let listed = owned.packages().await.unwrap().remove(0);
    assert_eq!(listed.state, PackageState::On);
    assert_eq!(listed.missing, ["GONE"]);
    assert!(!listed.follows, "a folder has no new versions of its own");
    let given = listed.about.variables.iter().find(|it| it.name == "TOKEN");
    assert_eq!(
        given.unwrap().given,
        Some(PackageGrant::Environment("TOKEN".to_owned()))
    );

    let secret = PackageGrant::Secret("tracker".to_owned());
    for setting in [
        PackageSetting::Enabled(false),
        PackageSetting::UpdatesByItself(true),
        PackageSetting::WaitDays(3),
        PackageSetting::Variable {
            name: "TOKEN".to_owned(),
            from: None,
        },
        PackageSetting::Variable {
            name: "GONE".to_owned(),
            from: Some(secret),
        },
    ] {
        owned.change_package("demo", setting).await.unwrap();
    }
    let written = &world.config()["packages"]["overrides"]["demo"];
    assert_eq!(written["env"], json!({ "GONE": { "secret": "tracker" } }));
    assert_eq!(written["disabled"], json!(true));
    let listed = owned.packages().await.unwrap().remove(0);
    assert_eq!(listed.state, PackageState::Off);
    assert_eq!((listed.updates_by_itself, listed.wait_days), (true, 3));

    world.write("home/packages-data/demo/login/token", "12345");
    assert_eq!(owned.packages().await.unwrap()[0].saved, 5);
    owned.remove_package("demo", true).await.unwrap();
    assert!(owned.packages().await.unwrap().is_empty());
    assert!(!world.root().join("home/packages-data/demo").exists());
    // Some settings can be under `experimental`, and none may be left for another `demo`.
    assert!(!world.config().to_string().contains("demo"));
}

#[tokio::test]
async fn an_update_says_what_differs_and_waits_for_a_yes() {
    let world = World::new(&[SKILL]);
    let owned = Owned::new(world.context().sources);
    let offer = offered(&owned, world.root()).await;
    offer.install(PackageAnswers::default()).await.unwrap();
    let same = owned.find_update("demo", false).await.unwrap();
    assert!(matches!(same, PackageUpdate::Current), "{same:?}");

    let manifest = MANIFEST.replace("1.0", "1.1");
    world.write("demo/.claude-plugin/plugin.json", &manifest);
    world.write("demo/skills/b/SKILL.md", "b");
    let update = owned.find_update("demo", false).await.unwrap();
    let PackageUpdate::Ready(offer, difference) = update else {
        panic!("{update:?}");
    };
    assert_eq!(offer.about().version.as_deref(), Some("1.1"));
    assert_eq!(difference.before.version.as_deref(), Some("1.0"));
    assert_eq!(difference.before.skills.len(), 1);
    let files: Vec<_> = difference.files.iter().map(|it| &*it.file.path).collect();
    assert_eq!(files, [".claude-plugin/plugin.json", "skills/b/SKILL.md"]);
    assert!(!difference.restores);
    let version = || async { owned.packages().await.unwrap()[0].about.version.clone() };
    assert_eq!(version().await.as_deref(), Some("1.0"));
    offer.install(PackageAnswers::default()).await.unwrap();
    assert_eq!(version().await.as_deref(), Some("1.1"));
}

#[tokio::test]
async fn a_list_is_looked_through_and_one_of_it_opened() {
    let world = World::new(&[]);
    world.write(
        "all/.claude-plugin/marketplace.json",
        r#"{"plugins":[{"name":"a","source":"./a","author":{"name":"Ada"}},
            {"name":"away","source":{"source":"url","url":"https://x.invalid/a/b.git"}},
            {"name":"gone","source":"./gone"}]}"#,
    );
    world.write(
        "all/a/skills/s/SKILL.md",
        "---\ndescription: Does it.\n---\n",
    );
    let owned = Owned::new(world.context().sources);
    let found = owned.find_package("./all", None, world.root()).await;
    let PackageFound::Several(shelf) = found.unwrap() else {
        panic!("it is a list");
    };
    let listed = shelf.packages();
    assert!(matches!(listed[0].inside, PackageInside::Read));
    assert_eq!(listed[0].about.author.as_deref(), Some("Ada"));
    assert_eq!(
        listed[0].about.skills[0].description.as_deref(),
        Some("Does it.")
    );
    assert!(matches!(listed[1].inside, PackageInside::Unread));
    assert_eq!(listed[1].about.from, "x.invalid/a/b");
    assert!(matches!(listed[2].inside, PackageInside::Refused(_)));
    assert!(shelf.open("gone").await.is_err());
    assert_eq!(shelf.open("a").await.unwrap().about().name, "a");
}

#[tokio::test]
async fn what_cannot_be_done_says_so_without_a_command_to_type() {
    let world = World::new(&[]);
    let owned = Owned::new(world.context().sources);
    let error = owned.remove_package("demo", false).await.unwrap_err();
    assert!(!error.to_string().contains("servo plugin"), "{error}");
    let manifest = MANIFEST.replace("\"demo\"", "\"tui\"");
    world.write("demo/.claude-plugin/plugin.json", &manifest);
    world.write("demo/skills/a/SKILL.md", "a");
    let found = owned.find_package("./demo", None, world.root()).await;
    let error = found.unwrap_err().to_string();
    assert!(error.contains("part of Servo"), "{error}");
}

#[tokio::test]
async fn a_plugin_for_servo_itself_is_shown_with_what_it_can_do() {
    let world = own();
    let owned = Owned::new(world.context().sources);
    let found = owned.find_package("./deploys", None, world.root()).await;
    let PackageFound::One(offer) = found.unwrap() else {
        panic!("it is one")
    };
    let harness = offer.about().harness.clone().unwrap();
    assert_eq!(harness.line, "node plugin.ts");
    assert_eq!(
        (harness.tools, harness.canvases),
        (vec!["deploys".to_owned()], vec!["Releases".to_owned()])
    );
    assert_eq!(harness.can.len(), 2);
    offer.install(PackageAnswers::default()).await.unwrap();
    let listed = owned.packages().await.unwrap().remove(0);
    assert!(listed.about.harness.is_some());
    assert_eq!(listed.missing, ["DEPLOYS_TOKEN"]);
}
