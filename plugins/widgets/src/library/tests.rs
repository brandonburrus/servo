use std::fs;

use servo_agent_plugin_sdk::WidgetPlace;
use servo_agent_plugin_sdk::protocol::QuestionLine;

use super::*;
use crate::testing::{World, widget};

const LINE: &str = r#","line":"top""#;
const TICKS: &str = r#"  [ "$method" = tick ] && show '{"line":["ticks"]}'"#;

impl World {
    fn library(&self) -> Library {
        Library(Arc::clone(&self.hub))
    }

    fn has(&self, name: &str, more: &str, does: &str) {
        let at = self.store().folder(name);
        widget(more, does).write(&at).unwrap();
    }
}

fn names(lines: &[QuestionLine]) -> Vec<&str> {
    let names = lines.iter().filter_map(|line| match line {
        QuestionLine::Field { name, .. } => Some(name.as_str()),
        _ => None,
    });
    names.collect()
}

#[tokio::test]
async fn a_widget_is_on_only_with_the_files_that_were_looked_at() {
    let world = World::new();
    let library = world.library();
    world.has("clock", LINE, TICKS);
    let listed = library.list().await.unwrap();
    let clock = &listed.widgets[0];
    assert_eq!(
        (clock.state, clock.place, clock.about.as_str()),
        (OwnWidgetState::New, None, "The time")
    );
    assert_eq!(names(&clock.facts), ["Shows", "Reads", "Reaches", "Runs"]);
    let set = SetWidget::new("clock").with_on(Some(true));
    let why = library.set(set.clone()).await.unwrap_err();
    assert!(why.message().contains("Look at the files"), "{why}");

    let offer = library.look("clock").await.unwrap();
    assert_eq!(offer.title, "Turn on clock?");
    assert!(matches!(&offer.lines[0], QuestionLine::Row { .. }));
    assert_eq!(offer.sections.len(), 2);
    assert!(!offer.is_changed && !offer.is_private);

    fs::write(world.store().folder("clock").join("main.sh"), "exit 1").unwrap();
    let asked = TurnOnWidget::new("clock", &offer.digest);
    let why = library.turn_on(asked.clone()).await.unwrap_err();
    assert!(why.message().contains("changed since you looked"), "{why}");
    let why = library.look("clock").await.unwrap_err();
    assert!(why.message().contains("can't be turned on"), "{why}");

    world.has("clock", LINE, TICKS);
    library.turn_on(asked).await.unwrap();
    let off = SetWidget::new("clock")
        .with_on(Some(false))
        .with_place(Some(WidgetPlace::Bottom));
    library.set(off).await.unwrap();
    let clock = library.list().await.unwrap().widgets.remove(0);
    assert_eq!(
        (clock.state, clock.place),
        (OwnWidgetState::Off, Some(WidgetPlace::Bottom))
    );
    library.set(set.clone()).await.unwrap();

    // Others than those have to be looked at again, and it is said what is different.
    world.has("clock", r#","line":"top","reads":["messages"]"#, TICKS);
    let listed = library.list().await.unwrap();
    assert_eq!(listed.widgets[0].state, OwnWidgetState::Changed);
    assert!(library.set(set).await.is_err());
    let offer = library.look("clock").await.unwrap();
    assert!(offer.is_changed && offer.is_private);
    assert_eq!(offer.title, "Turn on clock again?");
    assert_eq!(offer.sections[0].title, "widget.json");

    library.remove("clock".to_owned()).await.unwrap();
    assert_eq!(library.list().await.unwrap().widgets, []);
}

#[tokio::test]
async fn what_cannot_be_looked_at_says_why() {
    let world = World::new();
    let library = world.library();
    let failed = |why: Error| why.message().to_owned();
    let why = failed(library.look("../x").await.unwrap_err());
    assert!(why.contains("cannot be the name"), "{why}");
    let why = failed(library.look("clock").await.unwrap_err());
    assert!(why.contains("There is no widget clock"), "{why}");
    let folder = world.store().folder("clock");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("widget.json"), "{").unwrap();
    let broken = library.list().await.unwrap().widgets.remove(0);
    assert_eq!(broken.state, OwnWidgetState::Broken);
    assert!(broken.problem.is_some());

    // One that can't show what it does without a project can still be on.
    world.has("lives", r#","line":"top","reads":["project"]"#, "exit 1");
    let offer = library.look("lives").await.unwrap();
    assert_eq!(names(&offer.lines).len(), 4);

    let world = World::new();
    *world.host.open.lock().unwrap() = Some("the sandbox is off".to_owned());
    let library = world.library();
    let unavailable = library.list().await.unwrap().unavailable;
    assert_eq!(unavailable.as_deref(), Some("the sandbox is off"));
    let why = failed(library.look("clock").await.unwrap_err());
    assert!(why.contains("only in a sandbox"), "{why}");
}
