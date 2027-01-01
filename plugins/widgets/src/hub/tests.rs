use super::*;
use crate::testing::{World, until, widget};
use servo_agent_plugin_sdk::WidgetPlace;

const LINE: &str = r#","line":"top""#;
const TICKS: &str = r#"  [ "$method" = tick ] && show '{"line":["ticks sk-secret"]}'"#;

impl World {
    fn on(&self, name: &str, more: &str, does: &str) {
        self.store()
            .turn_on(name, &widget(more, does), false)
            .unwrap();
        self.hub.look_again();
    }

    /// What the surface would draw now.
    fn shown(&self) -> Vec<(String, String)> {
        let shown = Shown(Arc::clone(&self.hub)).shown(&self.handle());
        let text = shown.iter().map(|shown| {
            let rows = shown.line.iter().chain([&shown.entry]);
            let rows: String = rows.map(crate::rows::plain).collect();
            (shown.name.clone(), rows)
        });
        text.collect()
    }

    async fn shows(&self, text: &str) {
        until(text, || self.shown().iter().any(|(_, shown)| shown == text)).await;
    }
}

#[tokio::test]
async fn a_widget_runs_only_while_somebody_looks() {
    let world = World::new();
    world.on("clock", LINE, TICKS);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(world.host.started.lock().unwrap().is_empty());
    world.shows("ticks sk-secret").await;
    let run = world.host.started.lock().unwrap()[0].clone();
    assert_eq!(run.project, None);
    assert!(run.sites.is_empty());
    assert!(run.files.starts_with(world.store().whole("clock")));
    // Nobody looks any more.
    let room = world.hub.room(&world.handle().id());
    until("it ends", || {
        room.poke.notify_one();
        lock(&room.live).is_empty()
    })
    .await;
    world.shows("ticks sk-secret").await;
    assert_eq!(world.host.started.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_agent_has_no_widgets_and_neither_has_an_open_sandbox() {
    let world = World::at(1);
    world.on("clock", LINE, TICKS);
    assert!(world.shown().is_empty());
    assert!(lock(&world.hub.rooms).is_empty());

    let world = World::new();
    *world.host.open.lock().unwrap() = Some("the sandbox is off".to_owned());
    world.on("clock", LINE, TICKS);
    for _ in 0..40 {
        world.shown();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(world.host.started.lock().unwrap().is_empty());
}

/// Its own process goes on when it is only moved, and it ends when its files change.
#[tokio::test]
async fn it_follows_what_is_on() {
    let world = World::new();
    world.on("clock", LINE, TICKS);
    world.shows("ticks sk-secret").await;
    let store = world.store();
    store.move_to("clock", WidgetPlace::Bottom).unwrap();
    world.hub.look_again();
    until("it moved", || {
        let shown = Shown(Arc::clone(&world.hub)).shown(&world.handle());
        shown.iter().any(|shown| shown.place == WidgetPlace::Bottom)
    })
    .await;
    assert_eq!(world.host.started.lock().unwrap().len(), 1);
    std::fs::write(store.folder("clock").join("main.sh"), "exit 0").unwrap();
    world.hub.look_again();
    until("it is off", || world.shown().is_empty()).await;
    assert_eq!(world.host.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn one_that_fails_three_times_is_off_until_a_reload() {
    let world = World::new();
    world.on("bad", LINE, "  echo 'no sk-secret' >&2; exit 1");
    until("it is off", || {
        world.shown();
        !world.session.warned.lock().unwrap().is_empty()
    })
    .await;
    let warned = world.session.warned.lock().unwrap()[0].clone();
    assert_eq!(
        warned.message,
        "The widget bad failed 3 times and is off until /reload: it stopped with no [redacted]"
    );
    assert_eq!(world.host.started.lock().unwrap().len(), 3);
    let id = world.handle().id();
    assert!(world.hub.failed(&id)["bad"].is_off());
    let asked = world.hub.ask(&id, "bad", "press", json!({})).await;
    assert!(
        asked
            .unwrap_err()
            .starts_with("bad is off until /reload: it stopped")
    );
    world.hub.set_up(ServiceHandle::default());
    until("it starts again", || {
        world.shown();
        world.host.started.lock().unwrap().len() > 3
    })
    .await;
}

#[tokio::test]
async fn one_that_takes_too_much_memory_is_ended() {
    let world = World::new();
    world.host.memory.store(300 * 1024 * 1024, Ordering::SeqCst);
    world.on("big", LINE, "");
    until("it failed", || {
        world.shown();
        let failed = world.hub.failed(&world.handle().id());
        failed
            .get("big")
            .is_some_and(|it| it.why.contains("256 MB"))
    })
    .await;
}

/// It gets what it reads and nothing else, and what is said to be secret is left out.
#[tokio::test]
async fn it_is_told_what_it_reads() {
    let world = World::new();
    let does = r#"  case $method in initialize|tick|shutdown) ;; *)
    said=$(printf %s "$line" | sed 's/[\\"]/'"'"'/g'); show "{\"line\":[\"$said\"]}" ;; esac"#;
    world.on("all", r#","line":"top","reads":["commands"]"#, does);
    world.on("more", r#","line":"top","reads":["output"]"#, does);
    until("both run", || {
        world.shown();
        lock(&world.hub.room(&world.handle().id()).live).len() == 2
    })
    .await;
    let room = world.hub.room(&world.handle().id());
    room.tell("message", &json!({"text": "no"}), None);
    let output = json!({"output": "secret"});
    room.tell("command.ended", &json!({"name": "ls"}), Some(&output));
    until("both heard", || world.shown().len() == 2).await;
    let shown = world.shown();
    assert!(
        shown[0].1.contains("'ls'") && !shown[0].1.contains("secret"),
        "{shown:?}"
    );
    assert!(shown[1].1.contains("secret"), "{shown:?}");
    assert!(!format!("{shown:?}").contains("message"), "{shown:?}");
}

#[tokio::test]
async fn a_press_is_answered_and_cleaned() {
    let world = World::new();
    let does = r#"  [ "$method" = tick ] && show '{"line":["up"]}'
  if [ "$method" = press ]; then
    printf '{"id":%s,"result":{"text":"sk-secret","fill":"a sk-secret"}}\n' "$id"; id=
  fi"#;
    world.on("ci", LINE, does);
    let shown = Shown(Arc::clone(&world.hub));
    let early = shown.press(world.handle(), "ci", "x").await.unwrap_err();
    assert!(early.message().contains("not running yet"), "{early}");
    world.shows("up").await;
    let answer = shown.press(world.handle(), "ci", "x").await.unwrap();
    assert_eq!(answer.text.as_deref(), Some("[redacted]"));
    assert_eq!(answer.fill.as_deref(), Some("a [redacted]"));
}

#[tokio::test]
async fn a_page_is_told_of_and_read_apart() {
    let world = World::new();
    let more = r#","page":"Last turn","command":{"name":"last-turn","about":"x"}"#;
    let does = r#"  [ "$method" = tick ] && show '{"page":{"summary":"sk-secret","rows":[
    {"id":"a","row":["src"],"detail":[["sk-secret"]],"button":{"button":"Ask","fill":"sk-secret"}}]}}'"#;
    let does = does.replace("\n   ", "");
    world.on("last", more, &does);
    world.on("clock", LINE, TICKS);
    let shown = Shown(Arc::clone(&world.hub));
    let tab = || {
        let all = shown.shown(&world.handle());
        all.into_iter()
            .find(|it| it.name == "last")
            .and_then(|it| it.page)
    };
    until("it has a page", || tab().is_some_and(|tab| tab.version > 0)).await;
    let first = tab().unwrap();
    assert_eq!(
        (first.title.as_str(), first.command.as_str()),
        ("Last turn", "last-turn")
    );
    // The same page again is no other one.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert_eq!(tab().unwrap(), first);

    let session = world.handle();
    let page = shown.page(&*session, "last").unwrap();
    assert_eq!(page.summary, "[redacted]");
    assert_eq!(page.rows[0].id, "a");
    assert!(!format!("{page:?}").contains("sk-secret"), "{page:?}");
    assert!(shown.page(&*session, "clock").is_err(), "it has none");
    assert!(shown.page(&*session, "other").is_err());
}

/// Those that ask for facts get them without waiting for a turn.
#[tokio::test]
async fn costs_usage_and_files_are_told_at_the_start() {
    let world = World::new();
    let does = r#"  case $method in costs|usage.changed|files.changed) echo "$line" >> "$PWD/../tmp/told" ;; esac
  [ "$method" = usage.changed ] && show '{"line":["told"]}'"#;
    world.on(
        "facts",
        r#","line":"top","reads":["costs","usage","files","pull_request"]"#,
        does,
    );
    world.shows("told").await;
    let told = std::fs::read_to_string(world.store().writable("facts").join("told")).unwrap();
    assert!(told.contains(r#""today_usd":1.5"#), "{told}");
    assert!(told.contains(r#""month_usd":null"#), "{told}");
    assert!(told.contains("usage.changed"), "{told}");
}

#[tokio::test]
async fn one_that_reads_the_project_is_told_where_it_is() {
    let world = World::new();
    std::fs::write(world.project().join(".env"), "KEY=1").unwrap();
    let does = r#"  [ "$method" = tick ] && show '{"line":["up"]}'"#;
    world.on("tree", r#","line":"top","reads":["project"]"#, does);
    world.shows("up").await;
    let run = world.host.started.lock().unwrap()[0].clone();
    assert_eq!(run.project, Some(world.project()));
    assert_eq!(run.closed, [world.project().join(".env")]);
}

#[tokio::test]
async fn the_widgets_of_a_session_that_is_over_end() {
    let world = World::new();
    world.on("clock", LINE, TICKS);
    world.shows("ticks sk-secret").await;
    let room = world.hub.room(&world.handle().id());
    world.hub.forget(&world.handle().id());
    until("they end", || !room.is_attended.load(Ordering::SeqCst)).await;
    assert!(lock(&room.live).is_empty());
}

#[tokio::test]
async fn a_command_stays_the_same_until_it_changes() {
    let world = World::new();
    let command = r#","command":{"name":"clock","about":"Look at the time"}"#;
    world.on("clock", command, "");
    let before = world.hub.commands();
    assert_eq!(before.len(), 1);
    let on = world.store().on().unwrap();
    let same = world.hub.set_commands(&on);
    assert!(Arc::ptr_eq(&before[0], &same[0]));
    let other = command.replace("the time", "the clock");
    world.on("clock", &other, "");
    let changed = world.hub.set_commands(&world.store().on().unwrap());
    assert!(!Arc::ptr_eq(&before[0], &changed[0]));
}
