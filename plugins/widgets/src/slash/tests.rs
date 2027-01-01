use super::*;
use crate::testing::{Does, Owner, Screen, World, until, widget};
use servo_agent_plugin_sdk::WidgetPlace;

const LINE: &str = r#","line":"top""#;
const TICKS: &str = r#"  [ "$method" = tick ] && show '{"line":["ticks"]}'"#;

async fn runs(world: &World, args: &str, screen: &Screen) {
    let command = WidgetsSlash(Arc::clone(&world.hub));
    command.run(args, screen, world.handle()).await.unwrap();
}

#[tokio::test]
async fn new_asks_the_model_and_lets_it_have_the_command() {
    let world = World::new();
    let screen = Screen::default();
    runs(&world, "new what this week cost", &screen).await;
    let sent = screen.sent.lock().unwrap().clone();
    let asked = (
        "what this week cost".to_owned(),
        "what this week cost".to_owned(),
    );
    assert_eq!(sent, [asked]);
    assert!(
        world
            .hub
            .room(&world.handle().id())
            .wished
            .load(Ordering::SeqCst)
    );
    assert!(screen.done.load(Ordering::SeqCst));
}

#[tokio::test]
async fn what_cannot_be_done_says_why() {
    let world = World::new();
    for (args, why) in [
        ("new", "Say what it should show"),
        ("off", "/widgets has no off"),
    ] {
        let screen = Screen::default();
        runs(&world, args, &screen).await;
        assert!(screen.all().contains(why), "{}", screen.all());
    }
    let world = World::new();
    *world.host.open.lock().unwrap() = Some("it is off here".to_owned());
    let screen = Screen::default();
    runs(&world, "new x", &screen).await;
    assert_eq!(
        screen.all(),
        "Widgets run only in a sandbox: it is off here"
    );
    let agent = World::at(1);
    let screen = Screen::default();
    runs(&agent, "", &screen).await;
    assert!(screen.all().contains("not for an agent's"));
}

#[tokio::test]
async fn new_is_offered() {
    let world = World::new();
    let command = WidgetsSlash(Arc::clone(&world.hub));
    let screen = Screen::default();
    assert_eq!(
        command
            .completions("n", &screen, world.handle())
            .await
            .len(),
        1
    );
    assert_eq!(
        command
            .completions("x", &screen, world.handle())
            .await
            .len(),
        0
    );
    assert_eq!(command.subcommands().len(), 1);
    assert_eq!(command.aliases(), ["widget"]);
    assert!(command.details().contains("sandbox"));
}

#[tokio::test]
async fn the_list_turns_off_moves_and_removes() {
    let world = World::new();
    let store = world.store();
    store.turn_on("clock", &widget(LINE, TICKS), false).unwrap();
    let screen = Screen::doing([
        Does::Act("move", "clock"),
        Does::Chooses(4),
        Does::Act("toggle", "clock"),
        Does::WaitsFor("0 on, 1 in all"),
        Does::Act("toggle", "clock"),
        Does::WaitsFor("1 on, 1 in all"),
        Does::Act("remove", "clock"),
        Does::Chooses(0),
        Does::Act("remove", "clock"),
        Does::Chooses(1),
        Does::GoesBack,
    ]);
    runs(&world, "", &screen).await;
    let first = screen.seen.pages.lock().unwrap()[0].clone();
    assert!(
        first.starts_with("Widgets | 1 on, 1 in all\n● clock  The time [Turn off, Move, Remove]"),
        "{first}"
    );
    assert!(
        first.contains("  Runs: sh main.sh, in the sandbox"),
        "{first}"
    );
    let moved = screen.seen.pages.lock().unwrap()[1].clone();
    assert!(
        moved.contains("Shows: A line at the very bottom"),
        "{moved}"
    );
    assert!(
        screen.page().contains("You have no widgets yet."),
        "{}",
        screen.page()
    );
    assert!(store.all().unwrap().is_empty());
    let questions = screen.seen.questions.lock().unwrap();
    assert_eq!(questions[0].choices[0].note, "now");
    assert_eq!(questions[1].title, "Remove clock and what it saved?");
}

/// A widget whose files changed is off until the owner says yes to them.
#[tokio::test]
async fn one_that_changed_is_asked_about_again() {
    let world = World::new();
    let store = world.store();
    store.turn_on("clock", &widget(LINE, TICKS), false).unwrap();
    store.move_to("clock", WidgetPlace::Bottom).unwrap();
    let more = r#"  [ "$method" = tick ] && show '{"line":["more"]}'"#;
    widget(LINE, more).write(&store.folder("clock")).unwrap();
    assert!(store.on().unwrap().is_empty());
    world.owner([Owner::Chooses("Keep it off"), Owner::Chooses("Turn it on")]);
    let screen = Screen::doing([Does::Act("toggle", "clock")]);
    runs(&world, "", &screen).await;
    assert!(
        screen.page().contains("▲ clock  Off, its files changed"),
        "{}",
        screen.page()
    );
    assert!(store.on().unwrap().is_empty());
    let screen = Screen::doing([Does::Act("toggle", "clock")]);
    runs(&world, "", &screen).await;
    assert_eq!(screen.all(), "clock is on. /widgets turns it off");
    assert_eq!(store.on().unwrap()[0].kept.place, WidgetPlace::Bottom);
}

#[tokio::test]
async fn one_that_cannot_run_is_not_asked_about() {
    let world = World::new();
    let store = world.store();
    widget(LINE, "  exit 7")
        .write(&store.folder("bad"))
        .unwrap();
    std::fs::create_dir_all(store.folder("empty")).unwrap();
    let screen = Screen::doing([Does::Act("toggle", "bad")]);
    runs(&world, "", &screen).await;
    assert_eq!(
        screen.all(),
        "bad can't be turned on: it stopped with exit code 7"
    );
    assert!(
        screen
            .page()
            .contains("✕ empty  Its files can't be used [Remove]"),
        "{}",
        screen.page()
    );
    let plain = Screen {
        plain: true,
        ..Screen::default()
    };
    runs(&world, "", &plain).await;
    assert_eq!(
        plain.all(),
        "- `bad` Off\n- `empty` Its files can't be used"
    );
}

/// The command and the page of a widget itself.
#[tokio::test]
async fn a_widget_answers_its_command_and_keeps_its_page_up() {
    let world = World::new();
    let more = r#","page":"Last turn","command":{"name":"last-turn","about":"Look at it"}"#;
    let does = r#"  case $method in
    slash.run) show '{"page":{"summary":"2 files","rows":[
      {"id":"a","row":["a.rs",{"text":" +1","color":"green"}],"detail":["let x"],"button":{"button":"Ask","fill":"Why sk-secret?"}},
      {"id":"b","row":["b.rs"],"button":{"button":"Skip","press":"b"}}]}}' | tr -d '\n'; echo
      printf '{"id":%s,"result":{"text":"Here"}}\n' "$id"; id= ;;
    press) printf '{"id":%s,"result":{"text":"Skipped"}}\n' "$id"; id= ;;
  esac"#;
    world
        .store()
        .turn_on("last-turn", &widget(more, does), false)
        .unwrap();
    let id = world.handle().id();
    until("it runs", || {
        crate::hub::Shown(Arc::clone(&world.hub)).shows_nothing(&world);
        world.hub.shows(&id, "last-turn").is_some()
    })
    .await;
    let entry = world.hub.commands().remove(0);
    let command = entry.command();
    assert_eq!(
        (command.name(), command.summary()),
        ("last-turn", "Look at it")
    );
    assert!(command.opens());
    let screen = Screen::doing([
        Does::WaitsFor("2 files"),
        Does::Act("press", "b"),
        Does::Act("press", "a"),
    ]);
    command.run("", &screen, world.handle()).await.unwrap();
    assert_eq!(screen.all(), "Here");
    assert_eq!(*screen.seen.told.lock().unwrap(), ["Skipped"]);
    assert_eq!(*screen.pasted.lock().unwrap(), ["Why [redacted]?"]);
    assert!(
        screen
            .page()
            .contains("Last turn | 2 files · last-turn, a widget"),
        "{}",
        screen.page()
    );
    assert!(
        screen.page().contains("a.rs  +1 [Ask]\n  let x"),
        "{}",
        screen.page()
    );
}

impl crate::hub::Shown {
    /// Look at it, as a surface does. It has a page and nothing on the screen.
    fn shows_nothing(&self, world: &World) {
        for shown in servo_agent_plugin_sdk::Widgets::shown(self, &world.handle()) {
            assert!(shown.page.is_some() && shown.line.is_empty() && shown.entry.is_empty());
        }
    }
}
